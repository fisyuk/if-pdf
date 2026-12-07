//! Обводка в устройстве (бриф S1-24, Р1, Р7–Р9, Р11–Р14): `S`, `s`, `B`, `B*`, `b`, `b*`
//! по `research/22` §2 — обводчиком `ifpdf-raster`, цветом `state.stroke` через перевод
//! S1-15 (`Op::Stroke`, флаг `OP`), обтравкой момента рисования. Каждый кусок и тонкий
//! отрезок красится сразу: краска непрозрачна, итог — объединение (§12).
//!
//! Под компоновщиком S1-20 (шаг 5в) обводка — один объект: объединение кусков и тонких
//! отрезков ([`ifpdf_raster::stroke_area`]) составляется один раз (ISO 32000-1 §11.6.2).
//!
//! Память распознавателя «градиента из штрихов» (§5.4) живёт у устройства страницы
//! (Р8): обводки пишут и стирают её по §5.4; заливка, изображение и показ текста на
//! странице без прозрачности её не стирают (замер Б72, З4 `measurements.md` §2.6) —
//! устройство отмечает их [`Gradient::event`] для счётчика риска. Под флагом
//! «компоновщик» — [`Gradient::forget`].

use std::sync::Arc;

use ifpdf_color::{Op, Painted};
use ifpdf_content::{ColorSpace, Feature, GState, PaintKind};
use ifpdf_raster::{Cap, Dash, Gradient, Join, PixelRect, Runs, Stroke, StrokeLimits, StrokeWork};

use super::{Device, compose, raster_path};
use crate::geometry::Layout;
use crate::{Error, Options};

/// Обводка страницы: память распознавателя, счёт и пределы за страницу, умолчания
/// состояния.
pub(super) struct Strokes {
    /// Память распознавателя §5.4 (Р8): новая страница — пустая.
    gradient: Gradient,
    /// Флаг «компоновщик» (Р8): gs включает компоновщик прозрачности по ресурсам
    /// страницы (`research/27` §1), и тогда заливка, начало изображения и показа текста
    /// стирают память (S1-20, шаг 5в: обводка под компоновщиком составляется).
    compositor: bool,
    /// Счёт обводок страницы (Р14): пределы — по накопленному.
    work: StrokeWork,
    limits: StrokeLimits,
    /// Stroke adjust gs, если `/SA` не задан: разрешение ниже 150 dpi (`research/22` §1,
    /// `research/20` §3.1) — для счёта расхождения и режима gs. Свой по умолчанию —
    /// `false` (ISO 32000-1, табл. 52; ответ координатора 2026-11-29, `review.md`).
    gs_adjust: bool,
    /// Режим gs ([`Options::gs_mode`]): правила gs там, где обводка по стандарту с ним
    /// расходится.
    gs: bool,
    /// Глубина глифов Type 3: в глифе ненулевая толщина, тонкая для gs, — тонким путём,
    /// как у gs (ISO 32000-1 §10.6.4, последний абзац; ревью диффа шагов 4–5, п. 3).
    glyphs: u32,
    /// R₀ — отражение матрицы устройства по умолчанию: `xy·yx > xx·yy` (§3; Р9). У
    /// `tiffsep` и `psdcmyk16` истинен всегда.
    reflected: bool,
    /// Пунктир последней обводки во `f32` — копия на `d` и множитель длин, а не на
    /// обводку: тот же `Arc` состояния при том же множителе — тот же массив.
    dash: Option<(Arc<ifpdf_content::Dash>, u64, Vec<f32>)>,
    /// Обводок пути глифа, где правило ISO 32000-1 §9.3.6 заменило правило gs (перо и
    /// пунктир в пространстве пользователя, заливка и обводка по глифу): в счёт
    /// расхождений и свой текст `pdf.by_standard` (бриф S1-18, шаг 5).
    pub(super) text_differs: u64,
}

/// Перо обводки пути глифа (бриф S1-18, шаг 5; `research/25` §11.1; ISO 32000-1 §9.3.6):
/// матрица пера — в пути ([`ifpdf_raster::Path::with_pen`]), здесь толщина и множитель
/// пунктира.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pen {
    /// |w| для обводчика: полутолщина — f32(width/2) (`research/22` §1).
    pub(super) width: f32,
    /// Делитель длин и фазы пунктира (масштаб s Trm подобия); 1 — как в состоянии.
    pub(super) dash_divisor: f64,
    /// Правило стандарта заменило правило gs у этой обводки: перо или пунктир (§9.3.6).
    pub(super) differs: bool,
}

impl Strokes {
    pub(super) fn new(layout: &Layout, options: &Options, compositor: bool) -> Strokes {
        let [xx, xy, yx, yy, ..] = layout.geometry.default;
        Strokes {
            gradient: Gradient::default(),
            compositor,
            work: StrokeWork::default(),
            limits: StrokeLimits {
                segments: options.limits.stroke_segments,
                edges: options.limits.stroke_edges,
                thin_pixels: options.limits.stroke_thin_pixels,
            },
            // Stroke adjust gs по умолчанию (`research/20` §3.1; бриф S1-78 П2а, п. 1, замер):
            // включён, если min(rx, ry) < 150.
            gs_adjust: {
                let [rx, ry] = options.axes();
                rx.min(ry) < 150.0
            },
            gs: options.gs_mode,
            glyphs: 0,
            reflected: xy * yx > xx * yy,
            dash: None,
            text_differs: 0,
        }
    }

    /// Вход в глиф Type 3 (`Scope::Glyph`, бриф S1-18 Р10) — и при пропуске глифа.
    pub(super) fn enter_glyph(&mut self) {
        self.glyphs += 1;
    }

    /// Выход из глифа Type 3.
    pub(super) fn leave_glyph(&mut self) {
        self.glyphs = self.glyphs.saturating_sub(1);
    }

    /// Событие рисования для памяти распознавателя (Р8): заливка (в том числе заливка
    /// `B`, `b` перед их обводкой), изображение, показ текста. `sh` — не событие (З4).
    pub(super) fn mark(&mut self, kind: &PaintKind<'_>) {
        let event = match kind {
            PaintKind::Path { fill, .. } => fill.is_some(),
            PaintKind::Text { .. } | PaintKind::Image(_) => true,
            PaintKind::Shading { .. } => false,
        };
        if !event {
            return;
        }
        if self.compositor {
            self.gradient.forget();
        } else {
            self.gradient.event();
        }
    }

    /// Байтов копии пунктира — в оценку памяти обводки.
    fn dash_memory(&self) -> u64 {
        self.dash.as_ref().map_or(0, |(_, _, array)| {
            (array.capacity() as u64).saturating_mul(4)
        })
    }
}

/// Код конца линии состояния (0…3; интерпретатор иных не пропускает, Р10).
fn cap(code: u8) -> Cap {
    match code {
        0 => Cap::Butt,
        1 => Cap::Round,
        2 => Cap::Square,
        _ => Cap::Triangle,
    }
}

/// Код стыка состояния (0…4).
fn join(code: u8) -> Join {
    match code {
        0 => Join::Miter,
        1 => Join::Round,
        2 => Join::Bevel,
        3 => Join::None,
        _ => Join::Triangle,
    }
}

/// Что делать с обводкой по её цвету.
enum Draw {
    /// Красить значениями и маской `ink`, `mask` устройства.
    Paint,
    /// `Separation /None` (и DeviceN из одних `None`): обводка проходит без покраски —
    /// пишет и стирает память распознавателя, как у gs (замер З7).
    Trace,
    /// Оверпринт без рисуемых плоскостей — у gs обводка не идёт вовсе, память не
    /// трогается (замер З7); неготовое или жалоба gs — страница отказывает списком, в
    /// «черновике» — пропуск.
    Skip,
}

/// Пространство, которое никогда не красит (ISO 32000-2 §8.6.6.4; S1-50 Ц5а): `Separation
/// /None`, DeviceN из одних `None` ([`ifpdf_content::no_ink`]). Пустое имя, `N`, `No`, `Non`
/// красят свою пластину; событие вида Ц5 считает перевод цвета при рисовании.
fn never_marks(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { name, .. } => ifpdf_content::no_ink(name.as_bytes()),
        ColorSpace::DeviceN { names, .. } => names
            .iter()
            .all(|name| ifpdf_content::no_ink(name.as_bytes())),
        _ => false,
    }
}

impl Device<'_> {
    /// Есть ли обводка за рабочим диапазоном gs (Р13): `pdf.gs_limit`.
    pub(crate) fn stroke_beyond_gs(&self) -> bool {
        self.strokes.work.beyond_gs
    }

    /// Перевод цвета обводки (Р11): значения и маска — в `ink`, `mask`.
    fn stroke_color(&mut self, state: &GState<'_>) -> Result<Draw, Error> {
        let color = &state.stroke;
        if let ColorSpace::Pattern { .. } = &*color.space {
            // Обводка пути и текста узором идёт областью обводки мимо перевода цвета
            // (`stroke`, `compose_stroke_shading`, `paint_outlines`; бриф S1-19, S1-49,
            // S1-73 П2, Т1, Т4); сюда — мимо них: защита [`Device::refuse_pattern_aside`].
            self.refuse_pattern_aside(Feature::StrokePattern);
            return Ok(Draw::Skip);
        }
        let Some(converter) = self.converter.as_mut() else {
            return Ok(Draw::Skip);
        };
        match converter.paint(color, state, Op::Stroke, &mut self.ink)? {
            Painted::Ink => {}
            Painted::Nothing if never_marks(&color.space) => return Ok(Draw::Trace),
            Painted::Nothing => return Ok(Draw::Skip),
            Painted::Cancelled | Painted::Refused => return Ok(Draw::Skip),
            Painted::Unready => {
                self.unready.insert(super::space_feature(&color.space));
                return Ok(Draw::Skip);
            }
        }
        let mut any = false;
        for (plane, slot) in self.mask.iter_mut().enumerate() {
            *slot = self.ink.is_drawn(plane);
            any |= *slot;
        }
        Ok(if any { Draw::Paint } else { Draw::Skip })
    }

    /// Обводка пути `path` в состоянии `state` (§2): параметры линии (Р9), обтравка
    /// момента рисования, память распознавателя страницы (Р8), пределы и счёт за
    /// страницу (Р14). Работа заливок кусков — в работу страницы S1-14.
    pub(super) fn stroke(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        // Обводка узором-плиткой (бриф S1-49, посадка 3): область обводки (как у
        // узора-шейдинга) — в очередь до плиток интерпретатора.
        if super::tiling_color(&state.stroke) {
            let id = state.stroke.pattern.as_ref().and_then(|p| p.id);
            let runs = self
                .stroke_pass(path, state, Pass::Shading)?
                .unwrap_or_default();
            self.tiling_region(true, id, runs, state);
            return Ok(());
        }
        // Обводка паттерном-шейдингом (бриф S1-19, дополнение координатора 2026-11-28):
        // область обводки (`stroke_area` S1-24) — область паттерна (§3.4), флаг `OP`.
        if let Some(pattern) = shading_pattern(state) {
            if let Some(runs) = self.stroke_pass(path, state, Pass::Shading)? {
                crate::shading::pattern_area(self, runs, state, &pattern, true)?;
            }
            return Ok(());
        }
        // Глиф `d1` в кэше (бриф S1-34, Р3): обводка — часть формы глифа, красится цветом
        // заливки текста и флагом `op` (ISO 32000-1 табл. 113; замер Ш0.2), как под
        // компоновщиком (`compose_path`). Толщина, стыки, пунктир — из состояния глифа.
        if self.in_cached_glyph() {
            if self.color(state)? {
                self.stroke_pass(path, state, Pass::Paint)?;
            }
            return Ok(());
        }
        let pass = match self.stroke_color(state)? {
            Draw::Skip => return Ok(()),
            Draw::Paint => Pass::Paint,
            Draw::Trace => Pass::Trace,
        };
        self.stroke_pass(path, state, pass).map(|_| ())
    }

    /// Обводка пути узором-шейдингом под компоновщиком (бриф S1-73 П2, Т4): область — та,
    /// что у обводки сплошным цветом (объект, `in_b` — часть `B`, `b`), её красит шейдинг
    /// одним объектом с `CA` и `OP`.
    pub(super) fn compose_stroke_shading(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
        pattern: &ifpdf_content::PatternRef<'_>,
        in_b: bool,
    ) -> Result<(), Error> {
        self.in_fill_stroke = in_b;
        let runs = self.stroke_area_of(path, state);
        self.in_fill_stroke = false;
        crate::shading::pattern_area(self, runs?, state, pattern, true)
    }

    /// Проход обводчика по пути `path` ([`Device::stroke_on`] без пера пути глифа).
    fn stroke_pass(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
        pass: Pass,
    ) -> Result<Option<Runs>, Error> {
        let raster = raster_path(&path.segments, state.ctm.gs, self.offset());
        self.stroke_on(&raster, state, pass, None)
            .map(|(_, runs)| runs)
    }

    /// Цвет обводки для пути глифа (бриф S1-18, шаг 5): `Some(true)` — красить значениями
    /// `ink`, `mask`; `Some(false)` — без покраски (память распознавателя); `None` —
    /// обводки нет.
    pub(super) fn text_stroke_color(&mut self, state: &GState<'_>) -> Result<Option<bool>, Error> {
        Ok(match self.stroke_color(state)? {
            Draw::Paint => Some(true),
            Draw::Trace => Some(false),
            Draw::Skip => None,
        })
    }

    /// Заливка пути глифа задела обводку предыдущего глифа строки при разных цветах
    /// (ISO 32000-1 §9.3.6: заливка и обводка по глифу; gs — вся строка заливкой, затем
    /// обводкой): в счёт расхождений (бриф S1-18, шаг 5).
    pub(super) fn count_text_differs(&mut self) {
        if self.strokes.gs {
            return;
        }
        self.strokes.text_differs = self.strokes.text_differs.saturating_add(1);
        self.strokes.work.gs_differs = self.strokes.work.gs_differs.saturating_add(1);
        self.spent.text_stroke_gs_differs = self.strokes.text_differs;
        self.spent.stroke_gs_differs = self.strokes.work.gs_differs;
    }

    /// Режим gs ([`Options::gs_mode`]).
    pub(super) fn gs_mode(&self) -> bool {
        self.strokes.gs
    }

    /// Обводка пути устройства `raster` (его матрица — перо) значениями `ink`, `mask`
    /// (`paint`) или без покраски. `pen` — толщина и пунктир пути глифа, иначе — из
    /// состояния.
    /// Итог — рамка закрашенных пикселей (у обводки без покраски — тех, что закрасила
    /// бы).
    pub(super) fn stroke_raster(
        &mut self,
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        paint: bool,
        pen: Option<&Pen>,
    ) -> Result<Option<PixelRect>, Error> {
        let pass = if paint { Pass::Paint } else { Pass::Trace };
        self.stroke_on(raster, state, pass, pen)
            .map(|(painted, _)| painted)
    }

    /// Проход обводчика по пути устройства `raster` (его матрица — перо): покраска
    /// каждого куска (`Pass::Paint`), только память и счёт (`Pass::Trace`) или
    /// объединение кусков и тонких отрезков (`Pass::Area`, компоновщик S1-20: обводка —
    /// один объект). `pen` — толщина и пунктир пути глифа, иначе — из состояния. Итог —
    /// рамка закрашенных пикселей (у прохода без покраски — тех, что закрасил бы) и у
    /// `Pass::Area` — объединение.
    fn stroke_on(
        &mut self,
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        pass: Pass,
        pen: Option<&Pen>,
    ) -> Result<(Option<PixelRect>, Option<Runs>), Error> {
        let paint = matches!(pass, Pass::Paint);
        // В глифе Type 3 — и рамкой кэша `d1`, как заливка (замер шага 5 S1-18:
        // Т-d1-stroke-*).
        let area = self.area(&state.clip)?;
        let area = self.glyph_cut(area);
        let line = &state.line;
        let divisor = pen.map_or(1.0, |pen| pen.dash_divisor);
        let collecting = self.glyph_collecting();
        // Вариант закраски кусков и тонкой линии — по состоянию в компоновщике (замер шага
        // 5в); в глифе Type 3 с кэшем (`d1`) — без него, в `d0` и при отказе кэша — по
        // состоянию (`research/27` §17.11 пп. 2–3); путь глифа (`pen`, режимы 1, 2, 5, 6) —
        // правилом глифа.
        let variant = if matches!(pass, Pass::Area) && !collecting {
            let op = if self.in_fill_stroke {
                compose::Op::StrokeOfB
            } else {
                compose::Op::Stroke
            };
            if pen.is_some() {
                self.glyph_variant(state, op)
            } else {
                self.paint_variant(state, op)
            }
        } else {
            ifpdf_raster::Variant::Opaque
        };
        let strokes = &mut self.strokes;
        if !strokes.dash.as_ref().is_some_and(|(arc, bits, _)| {
            Arc::ptr_eq(arc, &line.dash) && *bits == divisor.to_bits()
        }) {
            // Элементы — уже f32 по чтению gs (Р3): перевод точен. Пунктир пути глифа в
            // пространстве пользователя при Trm подобия — длины / s во f32, как gs
            // прочёл бы их из файла (бриф S1-18, шаг 5).
            let array = line
                .dash
                .array
                .iter()
                .map(|&v| (v / divisor) as f32)
                .collect();
            strokes.dash = Some((Arc::clone(&line.dash), divisor.to_bits(), array));
        }
        let dash_memory = strokes.dash_memory();
        let memory_now = self.memory_now().saturating_add(dash_memory);
        let mut fill_limits = self.raster_limits();
        fill_limits.memory = self.limits.memory.saturating_sub(memory_now);
        let Strokes {
            gradient,
            work,
            limits,
            gs_adjust,
            gs,
            glyphs,
            reflected,
            dash,
            ..
        } = &mut self.strokes;
        let dash = dash
            .as_ref()
            .map(|(_, _, array)| array.as_slice())
            .filter(|array| !array.is_empty())
            .map(|array| Dash {
                array,
                phase: line.dash.phase / divisor,
            });
        let s = Stroke {
            width: pen.map_or(line.width.abs() as f32, |pen| pen.width),
            cap: cap(line.cap),
            join: join(line.join),
            miter: line.miter as f32,
            dash,
            // Незаданный `/SA` — `false` (табл. 52); в режиме gs — подгонка gs.
            adjust: state.stroke_adjust.unwrap_or(*gs && *gs_adjust),
            gs_adjust: state.stroke_adjust.unwrap_or(*gs_adjust),
            gs: *gs,
            glyph: *glyphs > 0,
            flatness: state.flatness,
            variant,
            reflected: *reflected,
            clip: &area,
            frame: &self.frame,
            fill_limits: &fill_limits,
            limits,
        };
        let before = work.fill.total();
        let double_before = work.fill.double;
        let mut pending: Option<Error> = None;
        let counted = work.gs_differs;
        let mut painted: Option<PixelRect> = None;
        let mut out = None;
        let result = if matches!(pass, Pass::Area | Pass::Shading) {
            ifpdf_raster::stroke_area(raster, &s, gradient, work).map(|runs| {
                painted = runs.bounds();
                out = Some(runs);
            })
        } else {
            // Покраска — общая с заливкой и текстом ([`super::Painter`]): предел пикселей,
            // плоскости, снятие «плавного цвета» (S1-17).
            let mut painter = super::Painter {
                target: &mut self.target,
                values: &self.ink.values,
                mask: &self.mask,
                pixels: &mut self.spent.pixels,
                limit: self.limits.pixels,
            };
            ifpdf_raster::stroke(raster, &s, gradient, work, &mut |runs| {
                if let Some(b) = runs.bounds() {
                    painted = Some(match painted {
                        Some(r) => PixelRect {
                            x0: r.x0.min(b.x0),
                            y0: r.y0.min(b.y0),
                            x1: r.x1.max(b.x1),
                            y1: r.y1.max(b.y1),
                        },
                        None => b,
                    });
                }
                if !paint {
                    return Ok(());
                }
                painter.put(runs).map_err(|error| {
                    // Отказ покраски — ошибка страницы (`pending`, она и уходит наверх);
                    // растру — только знак остановки.
                    pending = Some(error);
                    ifpdf_raster::Error::Limit {
                        what: "pixels",
                        need: 0,
                        limit: 0,
                    }
                })
            })
        };
        // Перо или пунктир пути глифа по стандарту там, где gs иначе (§9.3.6): обводка в
        // счёт расхождений один раз, вместе с правилами обводчика; не нарисовавшая ничего
        // — не в счёт (ревью диффа шага 5, п. 2).
        if pen.is_some_and(|pen| pen.differs) && !self.strokes.gs && painted.is_some() {
            self.strokes.text_differs = self.strokes.text_differs.saturating_add(1);
            if self.strokes.work.gs_differs == counted {
                self.strokes.work.gs_differs = counted.saturating_add(1);
            }
        }
        // Счёт обводки — в счёт страницы, и при отказе.
        let work = self.strokes.work;
        self.double = if matches!(pass, Pass::Area) {
            work.fill.double.saturating_sub(double_before)
        } else {
            0
        };
        self.spent.text_stroke_gs_differs = self.strokes.text_differs;
        self.spent.strokes = self.spent.strokes.saturating_add(1);
        self.spent.stroke_segments = work.segments;
        self.spent.stroke_edges = work.edges;
        self.spent.stroke_thin_pixels = work.thin_pixels;
        self.spent.gradient_after = work.gradient_after;
        self.spent.stroke_gs_differs = work.gs_differs;
        self.spent.work = self
            .spent
            .work
            .saturating_add(work.fill.total().saturating_sub(before));
        self.spent.memory = self.spent.memory.max(
            memory_now
                .saturating_add(work.fill.memory)
                .saturating_add(work.memory),
        );
        if let Some(error) = pending {
            return Err(error);
        }
        result.map_err(|error| match error {
            // Пределы обводки — числа обводчика (за страницу, Р14).
            ifpdf_raster::Error::Limit { what, need, limit } if what.starts_with("stroke_") => {
                Error::Limit { what, need, limit }
            }
            other => self.raster_error(other),
        })?;
        if self.spent.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
        }
        Ok((painted, out))
    }

    /// Путь под компоновщиком (бриф S1-20, шаг 5в; `measurements.md` «Шаг 5в»): заливка
    /// (`f`), обводка (`S`) или обе одним оператором (`B`, `b`, ISO 32000-1 §11.7.4.4).
    /// Обводка — объединение кусков, составленное один раз (§11.6.2). В глифе Type 3 с
    /// кэшем (`d1`) обводка — часть глифа: идёт в его объединение и красится цветом
    /// заливки текста (замер З1–З3).
    pub(super) fn compose_path(
        &mut self,
        path: &ifpdf_content::Path,
        fill: Option<ifpdf_content::FillRule>,
        stroke: bool,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if self.glyph_collecting() {
            if let Some(rule) = fill
                && self.color(state)?
            {
                self.fill(path, rule, state)?;
            }
            // Глиф с кэшем растрируется в маску кэша без прозрачности: тонкая линия — по
            // непрозрачному правилу.
            if stroke && self.color(state)? {
                let runs = self.stroke_area_of(path, state)?;
                self.compose_marks(runs, state)?;
            }
            return Ok(());
        }
        if !stroke {
            if let Some(rule) = fill
                && self.color(state)?
            {
                self.fill(path, rule, state)?;
            }
            return Ok(());
        }
        let Some(rule) = fill else {
            return match self.stroke_color(state)? {
                Draw::Skip => Ok(()),
                Draw::Trace => self.stroke_pass(path, state, Pass::Trace).map(|_| ()),
                Draw::Paint => {
                    let runs = self.stroke_area_of(path, state)?;
                    self.compose_stroke(&runs, state)
                }
            };
        };
        // `B`, `b`: обе части растрируются до нанесения — неявная группа §11.7.4.4 и
        // временная группа маски (§7.2) накрывают обе.
        self.in_fill_stroke = true;
        let parts = self.fill_stroke_parts(path, rule, state, &By::Solid, &By::Solid);
        self.in_fill_stroke = false;
        let (fill_part, stroke_part, _) = parts?;
        let empty = |look: compose::Look| compose::Part {
            runs: Runs::default(),
            ink: ifpdf_color::Ink::default(),
            opm1: false,
            look,
            double: 0,
        };
        let (fill_part, stroke_part) = match (fill_part, stroke_part) {
            (None, None) => return Ok(()),
            (Some(f), Some(s)) => (f, s),
            (Some(f), None) => (f, empty(compose::Look::stroke(state))),
            (None, Some(s)) => (empty(compose::Look::of(state)), s),
        };
        let frame = fill_stroke_frame(path, state, self.width, self.height);
        self.compose_fill_stroke(fill_part, stroke_part, state, frame)
    }

    /// `B`, `b` with a pattern in the fill and/or the stroke under transparency (brief S1-85,
    /// R1–R3): the implicit group of the solid `B` ([`Device::compose_path`]: its kind, frame
    /// and mask rule); a shading part is the single object of its pattern on the part's area,
    /// painted with the part's inner look ([`compose::Look::part_state`]); a tiling part's
    /// area goes to the queue with that look, its cell paints it, and the group stays open
    /// until then.
    pub(super) fn compose_pattern_path(
        &mut self,
        path: &ifpdf_content::Path,
        rule: ifpdf_content::FillRule,
        state: &GState<'_>,
        fill_by: By<'_, '_>,
        stroke_by: By<'_, '_>,
    ) -> Result<(), Error> {
        self.in_fill_stroke = true;
        let parts = self.fill_stroke_parts(path, rule, state, &fill_by, &stroke_by);
        self.in_fill_stroke = false;
        let (fill_part, stroke_part, fill_frame) = parts?;
        let empty = |look: compose::Look| compose::Part {
            runs: Runs::default(),
            ink: ifpdf_color::Ink::default(),
            opm1: false,
            look,
            double: 0,
        };
        let tiled = matches!(fill_by, By::Tiling) || matches!(stroke_by, By::Tiling);
        let (mut fill_part, mut stroke_part) = match (fill_part, stroke_part) {
            (None, None) => return Ok(()),
            (Some(f), Some(s)) => (f, s),
            (Some(f), None) => (f, empty(compose::Look::stroke(state))),
            (None, Some(s)) => (empty(compose::Look::of(state)), s),
        };
        let frame = fill_stroke_frame(path, state, self.width, self.height);
        if !tiled {
            let mut paint =
                |dev: &mut Self, part: &mut compose::Part, look: &compose::Look, stroke: bool| {
                    let by = if stroke { &stroke_by } else { &fill_by };
                    dev.paint_part(part, look, state, stroke, by, fill_frame)
                };
            return self.compose_fill_stroke_by(fill_part, stroke_part, state, frame, &mut paint);
        }
        let drawn = match &state.soft_mask {
            Some(_) => compose::cover_of(
                &compose::rect_of(&fill_part.runs),
                &compose::rect_of(&stroke_part.runs),
            ),
            None => frame,
        };
        let spec = compose::FsSpec::of(state, frame, drawn);
        let overlap = [&fill_part.runs, &stroke_part.runs];
        let Some(group) = self.fill_stroke_open(&spec, Some(&overlap))? else {
            return Ok(());
        };
        let (fill_look, stroke_look) = (group.fill.clone(), group.stroke.clone());
        // Open until the cells of its tiling parts (R3): the path's own `operator` event and
        // its cells come after this paint.
        self.fs_push(group, true, true);
        self.paint_part(
            &mut fill_part,
            &fill_look,
            state,
            false,
            &fill_by,
            fill_frame,
        )?;
        self.paint_part(
            &mut stroke_part,
            &stroke_look,
            state,
            true,
            &stroke_by,
            None,
        )
    }

    /// A part of `B`, `b` inside its implicit group with the inner look `look`: solid, by a
    /// shading pattern (its frame `fill_frame` for the fill), or a tiling area to the queue.
    fn paint_part(
        &mut self,
        part: &mut compose::Part,
        look: &compose::Look,
        state: &GState<'_>,
        stroke: bool,
        by: &By<'_, '_>,
        fill_frame: Option<PixelRect>,
    ) -> Result<(), Error> {
        match by {
            By::Solid => self.compose_part(part, look),
            By::Shading(pattern) => {
                let inner = look.part_state(state, stroke);
                let runs = std::mem::take(&mut part.runs);
                if stroke {
                    crate::shading::pattern_area(self, runs, &inner, pattern, true)
                } else {
                    crate::shading::pattern_fill_on(self, runs, &inner, pattern, fill_frame)
                }
            }
            By::Tiling => {
                let color = if stroke { &state.stroke } else { &state.fill };
                let id = color.pattern.as_ref().and_then(|p| p.id);
                let runs = std::mem::take(&mut part.runs);
                self.tiling_region(stroke, id, runs, state);
                Ok(())
            }
        }
    }

    /// The late stroke of `B`, `b` with a tiling fill (`late_stroke` of `ifpdf-content`) inside
    /// the open implicit group (brief S1-85, R3): the stroke part of [`Device::compose_path`]
    /// with the group's inner look.
    pub(super) fn compose_late_stroke(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let Some(look) = self.fs_stroking().map(|g| g.stroke.clone()) else {
            return self.compose_path_stroke(path, state);
        };
        let pattern = shading_pattern(state);
        let by = match pattern.as_deref() {
            _ if super::tiling_color(&state.stroke) => By::Tiling,
            Some(pattern) => By::Shading(pattern),
            None => By::Solid,
        };
        let draw = match by {
            By::Solid => self.stroke_color(state)?,
            _ => Draw::Paint,
        };
        let runs = match draw {
            Draw::Skip => return Ok(()),
            Draw::Trace => return self.stroke_pass(path, state, Pass::Trace).map(|_| ()),
            Draw::Paint => {
                self.in_fill_stroke = true;
                let runs = self.stroke_area_of(path, state);
                self.in_fill_stroke = false;
                runs?
            }
        };
        self.fs_stroke_part(&runs)?;
        let (ink, opm1, double) = match by {
            By::Solid => (
                self.ink.clone(),
                self.converter.as_ref().is_some_and(|c| c.opm1()),
                std::mem::take(&mut self.double),
            ),
            _ => (ifpdf_color::Ink::default(), false, 0),
        };
        let mut part = compose::Part {
            runs,
            ink,
            opm1,
            look: compose::Look::stroke(state),
            double,
        };
        self.paint_part(&mut part, &look, state, true, &by, None)
    }

    /// Части `B`, `b` до нанесения: заливка и обводка (`None` — часть не рисуется). A part
    /// by a shading pattern (`fill_pattern`, `stroke_pattern`; brief S1-85, R2) takes the
    /// area of its single object and no colour; the third value is the shading group frame
    /// of the fill pattern ([`crate::shading::pattern_fill_area`]).
    fn fill_stroke_parts(
        &mut self,
        path: &ifpdf_content::Path,
        rule: ifpdf_content::FillRule,
        state: &GState<'_>,
        fill_by: &By<'_, '_>,
        stroke_by: &By<'_, '_>,
    ) -> Result<FillStrokeParts, Error> {
        let pattern_part = |runs: Runs, look: compose::Look| compose::Part {
            runs,
            ink: ifpdf_color::Ink::default(),
            opm1: false,
            look,
            double: 0,
        };
        let mut fill_frame = None;
        let fill_part = if let By::Shading(_) = fill_by {
            crate::shading::pattern_fill_area(self, path, rule, state)?.map(|(runs, frame)| {
                fill_frame = frame;
                pattern_part(runs, compose::Look::of(state))
            })
        } else if let By::Tiling = fill_by {
            // A tiling part: the area a solid fill would paint (S1-49 rule 1).
            let runs = self.fill_runs(path, rule, state)?;
            Some(pattern_part(runs, compose::Look::of(state)))
        } else if self.color(state)? {
            // Части `B` — вне Р4 S1-39: `fill_runs` списка `twice` не даёт.
            let runs = self.fill_runs(path, rule, state)?;
            Some(compose::Part {
                runs,
                ink: self.ink.clone(),
                opm1: self.converter.as_ref().is_some_and(|c| c.opm1()),
                look: compose::Look::of(state),
                double: std::mem::take(&mut self.double),
            })
        } else {
            None
        };
        let stroke_part = if !matches!(stroke_by, By::Solid) {
            let runs = self.stroke_area_of(path, state)?;
            return Ok((
                fill_part,
                Some(pattern_part(runs, compose::Look::stroke(state))),
                fill_frame,
            ));
        } else {
            self.stroke_color(state)?
        };
        let stroke_part = match stroke_part {
            Draw::Skip => None,
            Draw::Trace => {
                self.stroke_pass(path, state, Pass::Trace)?;
                None
            }
            Draw::Paint => {
                let runs = self.stroke_area_of(path, state)?;
                Some(compose::Part {
                    runs,
                    ink: self.ink.clone(),
                    opm1: self.converter.as_ref().is_some_and(|c| c.opm1()),
                    look: compose::Look::stroke(state),
                    double: std::mem::take(&mut self.double),
                })
            }
        };
        Ok((fill_part, stroke_part, fill_frame))
    }

    /// Объединение кусков и тонких отрезков обводки (компоновщик); вариант закраски — по
    /// состоянию ([`compose::variant`]). Под мягкой маской (`research/27` §17.5) рамка
    /// временной группы у gs — рамка контура обводки (куски, контуры «под стыком»,
    /// многоугольники тонких отрезков; `StrokeWork::thin_frame`, ⌊⌋/⌈⌉): тонкая линия без
    /// признака вне её пропадает, куски она не режет (ревью диффа шага 5в, п. 2); память
    /// распознавателя «градиента из штрихов» перед обводкой стирается.
    fn stroke_area_of(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Result<Runs, Error> {
        let masked = state.soft_mask.is_some() && !self.glyph_collecting();
        if masked {
            self.strokes.gradient.forget();
        }
        let runs = self
            .stroke_pass(path, state, Pass::Area)?
            .unwrap_or_default();
        Ok(self.masked_thin_cut(runs, masked))
    }

    /// Объединение обводки пути глифа `raster` (его матрица — перо `pen`; режимы 1, 2, 5,
    /// 6 под компоновщиком), как [`Device::stroke_area_of`]; `in_b` — часть заливки с
    /// обводкой (режимы 2, 6: вариант части `B`).
    pub(super) fn glyph_stroke_area(
        &mut self,
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        pen: &Pen,
        in_b: bool,
    ) -> Result<Runs, Error> {
        let masked = state.soft_mask.is_some() && !self.glyph_collecting();
        if masked {
            self.strokes.gradient.forget();
        }
        self.in_fill_stroke = in_b;
        let result = self.stroke_on(raster, state, Pass::Area, Some(pen));
        self.in_fill_stroke = false;
        let runs = result?.1.unwrap_or_default();
        Ok(self.masked_thin_cut(runs, masked))
    }

    /// Область обводки пути глифа `raster` (его матрица — перо `pen`) узором вне
    /// компоновщика (бриф S1-73 П2, Т1): та, что отметил бы сплошной цвет, как у обводки
    /// пути узором (`Pass::Shading`).
    pub(super) fn glyph_stroke_region(
        &mut self,
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        pen: &Pen,
    ) -> Result<Runs, Error> {
        let result = self.stroke_on(raster, state, Pass::Shading, Some(pen));
        Ok(result?.1.unwrap_or_default())
    }

    /// Под мягкой маской (`masked`) — обрезка рамкой многоугольников тонких отрезков
    /// последней обводки (`research/27` §17.5), если они были.
    fn masked_thin_cut(&self, runs: Runs, masked: bool) -> Runs {
        if masked && let Some([x0, y0, x1, y1]) = self.strokes.work.thin_frame {
            let ceil = |v: i64| -(-v).div_euclid(256);
            let px = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            return runs.clip_rect(&ifpdf_raster::PixelRect {
                x0: px(x0.div_euclid(256)),
                y0: px(y0.div_euclid(256)),
                x1: px(ceil(x1)),
                y1: px(ceil(y1)),
            });
        }
        runs
    }
}

/// How a part of `B`, `b` paints (brief S1-85, R2): a solid colour, a shading pattern, a
/// tiling pattern.
pub(super) enum By<'a, 'd> {
    Solid,
    Shading(&'a ifpdf_content::PatternRef<'d>),
    Tiling,
}

/// Parts of `B`, `b` before painting and the shading group frame of a fill pattern
/// ([`Device::fill_stroke_parts`]).
type FillStrokeParts = (
    Option<compose::Part>,
    Option<compose::Part>,
    Option<PixelRect>,
);

/// Как идёт проход обводчика ([`Device::stroke_pass`]).
#[derive(Clone, Copy)]
enum Pass {
    Paint,
    Trace,
    Area,
    /// Область обводки паттерном-шейдингом без компоновщика (бриф S1-19): объединение
    /// кусков, как у `Area`, без варианта закраски и счёта двойного нанесения.
    Shading,
}

/// Рамка неявной группы `B` у gs (замер шага 5в, Д1 против Д15, Ж7–Ж38): рамка точек
/// пути в устройстве (с опорными точками кривых), расширенная по оси на `hw · k` — `k`,
/// как в правиле З7 обводчика S1-24 (конец √2 у квадратного, стык `M` у острого, 2 у
/// треугольного, иначе 1; стык не расширяет путь из одного отрезка и путь из замкнутых
/// подпутей с осевыми отрезками), — без запаса +0,5 px: ⌊⌋/⌈⌉ и пересечение со
/// страницей (§2.3). Пиксель «потолка» обводки с целой границей она режет.
pub(super) fn fill_stroke_frame(
    path: &ifpdf_content::Path,
    state: &GState<'_>,
    width: u32,
    height: u32,
) -> ifpdf_blend::Rect {
    let page = ifpdf_blend::Rect::new(0, 0, width, height);
    let m = state.ctm.gs;
    if m.iter().any(|v| !v.is_finite()) {
        return page;
    }
    let point = |x: f64, y: f64| ifpdf_raster::device_point(&m, x, y);
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    let mut add = |p: (f64, f64)| {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    };
    // Подпути — как у пути устройства `ifpdf-raster`: `m` открывает подпуть первым
    // рисующим оператором, `h` после `m` — подпуть из точки, `re` — замкнутый.
    let mut subpaths = 0usize;
    let mut lines_in_single = 0usize;
    let mut open_single = true;
    let mut rectilinear = true;
    let mut moved: Option<(f64, f64)> = None;
    let mut current: Option<(f64, f64)> = None;
    let mut start = (0.0, 0.0);
    let mut open = false;
    for segment in &path.segments {
        match *segment {
            ifpdf_content::Segment::Move(x, y) => {
                if open {
                    rectilinear = false;
                }
                open = false;
                moved = Some(point(x, y));
            }
            ifpdf_content::Segment::Line(x, y) | ifpdf_content::Segment::Curve(.., x, y) => {
                if !open {
                    let Some(p) = moved.or(current) else {
                        continue;
                    };
                    subpaths += 1;
                    start = p;
                    current = Some(p);
                    add(p);
                    open = true;
                    moved = None;
                }
                let q = point(x, y);
                if let ifpdf_content::Segment::Curve(ax, ay, bx, by, ..) = *segment {
                    add(point(ax, ay));
                    add(point(bx, by));
                    rectilinear = false;
                    lines_in_single = usize::MAX;
                } else {
                    let last = current.unwrap_or(start);
                    rectilinear &= q.0 == last.0 || q.1 == last.1;
                    lines_in_single = lines_in_single.saturating_add(1);
                }
                add(q);
                current = Some(q);
            }
            ifpdf_content::Segment::Rect(x, y, w, h) => {
                if open {
                    rectilinear = false;
                }
                let [xx, xy, yx, yy, ..] = m.map(f64::from);
                let p0 = point(x, y);
                let step = |p: (f64, f64), d: f64, cx: f64, cy: f64| {
                    let mut q = p;
                    if cx != 0.0 {
                        q.0 += d * cx;
                    }
                    if cy != 0.0 {
                        q.1 += d * cy;
                    }
                    q
                };
                let p1 = step(p0, w, xx, xy);
                let p2 = step(p1, h, yx, yy);
                let p3 = step(p2, -w, xx, xy);
                for p in [p0, p1, p2, p3] {
                    add(p);
                }
                rectilinear &= (p1.0 == p0.0 || p1.1 == p0.1)
                    && (p2.0 == p1.0 || p2.1 == p1.1)
                    && (p3.0 == p2.0 || p3.1 == p2.1);
                subpaths += 1;
                open_single = false;
                open = false;
                moved = None;
                current = Some(p0);
            }
            ifpdf_content::Segment::Close => {
                if !open {
                    if let Some(p) = moved.take() {
                        subpaths += 1;
                        add(p);
                        start = p;
                    } else {
                        continue;
                    }
                }
                open = false;
                if subpaths == 1 {
                    open_single = false;
                }
                current = Some(start);
            }
        }
    }
    if open {
        rectilinear = false;
    }
    if subpaths == 0 || !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return ifpdf_blend::Rect::default();
    }
    let single = subpaths == 1 && open_single && lines_in_single == 1;
    let line = &state.line;
    let hw = f64::from((f64::from(line.width.abs() as f32) / 2.0) as f32);
    let cap = if line.cap == 2 {
        std::f64::consts::SQRT_2
    } else {
        1.0
    };
    let join = match line.join {
        _ if single || rectilinear => 1.0,
        0 => f64::from((line.miter as f32).max(1.0)),
        4 => 2.0,
        _ => 1.0,
    };
    let k = hw * cap.max(join);
    let axis = |a: f32, b: f32| (f64::from(a) * f64::from(a) + f64::from(b) * f64::from(b)).sqrt();
    let (ex, ey) = (k * axis(m[0], m[2]), k * axis(m[1], m[3]));
    if !(ex.is_finite() && ey.is_finite()) {
        return page;
    }
    let clamp = |v: f64, hi: u32| v.clamp(0.0, f64::from(hi)) as u32;
    ifpdf_blend::Rect::new(
        clamp((x0 - ex).floor(), width),
        clamp((y0 - ey).floor(), height),
        clamp((x1 + ex).ceil(), width),
        clamp((y1 + ey).ceil(), height),
    )
}

/// Метка отказа защиты узора (бриф S1-73 П2, Т1): узор, дошедший до перевода цвета мимо
/// области рисования ([`Device::refuse_pattern_aside`]). До П2 — «R9 обводка текста»:
/// обводка текста узором.
pub(crate) const TEXT_STROKE_SHADING: &str = "R9 shading pattern";

/// Паттерн-шейдинг цвета обводки, если он есть.
pub(super) fn shading_pattern<'a>(
    state: &GState<'a>,
) -> Option<Arc<ifpdf_content::PatternRef<'a>>> {
    match &*state.stroke.space {
        ColorSpace::Pattern { .. } => state
            .stroke
            .pattern
            .as_ref()
            .filter(|p| p.shading.is_some())
            .cloned(),
        _ => None,
    }
}
