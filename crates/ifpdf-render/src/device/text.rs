//! Текст на устройстве (бриф S1-18, Р5, Р8–Р11; `docs/research/25_gs_text_rules.md`):
//! глиф FreeType по FAPI — битмап в целом начале (§3, §6–§7) или контур §8 с заливкой
//! «центр»; режимы `Tr` 0, 3, 4, 7 и текстовая обтравка (§11); Type 3 — обрезка рамкой
//! кэша `d1` (§14); отказы шрифтов — список после прохода (Р11).
//!
//! Цвет — переводом S1-15 (`Converter::paint(…, Op::Fill)`), как у путей: своего пути
//! покраски у текста нет. Регистрация плашек — по `cs`/`CS`, как у путей: у текста она
//! не своя (строка очереди R7–R9).

use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_content::{Feature, Font, FontKind, GState, Glyph, Paint};
use ifpdf_font::{Fonts, GlyphImage, Refusal, Seg};
use ifpdf_raster::clip::{clip, clip_with};
use ifpdf_raster::{Area, Coverage, Fill, Path, PixelRect, Rule, Runs};

use super::Device;
use super::compose::Look;
use crate::census::Refused;
use crate::{Error, SUBSTITUTE_CJK, SUBSTITUTE_CJK_BLANK};

/// Матрица пути в пикселях устройства: точки приходят уже в устройстве.
const DEVICE: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Оценка сверху байтов пути устройства на сегмент глифа текстовой обтравки (ревью
/// диффа шага 4, Н1): элемент пути — до трёх точек `f64` и метка, 56 байт; запас ×2 —
/// рост `Vec` элементов подпутя.
const CLIP_SEGMENT: u64 = 2 * (3 * 16 + 8);

/// Добавка к [`CLIP_SEGMENT`] на каждый `Move` (короткое повторное ревью, Н1): подпуть
/// (48 байт, запас ×2 — рост `Vec` подпутей) и первый буфер его элементов (4 × 56).
/// Глиф из одноточечных контуров — один `Move` на сегмент.
const CLIP_MOVE: u64 = 2 * 48 + 4 * 56;

/// Глиф Type 3 на время его области (§14): целое начало, неокруглённое начало и
/// обрезка рамкой кэша `d1`.
struct Type3Frame {
    /// Целое начало (ox, oy) и неокруглённое в пикселях — у известной позиции.
    origin: Option<([i32; 2], [f64; 2])>,
    /// Обрезка рисунка глифа: рамка кэша или обтравка рамкой `d1` (кэш отказал).
    cut: Option<Arc<Area>>,
    /// Компоновщик, глиф в кэше (`d1`, кэш не отказал): заливки глифа копятся и
    /// наносятся одним объектом — объединением в конце глифа (замер S1-20, шаг 5б, Т2).
    collect: Option<Collect>,
    /// Глиф `d1` в кэше (`would_cache`, с компоновщиком и без): его обводка — часть формы
    /// глифа и красится цветом заливки текста с флагом `op` (ISO 32000-1 табл. 113; замер
    /// S1-34 Ш0.2). При отказе кэша gs красит обводку цветом обводки — так и остаётся.
    cached: bool,
}

/// Заливки глифа Type 3 с кэшем до его конца и вид первой из них.
#[derive(Default)]
struct Collect {
    parts: Vec<Runs>,
    look: Option<Look>,
    /// Глубина стека компоновщика у `d1`: копятся только заливки этого уровня (группа
    /// или маска внутри глифа — свой уровень; ревью диффа шагов 5а и 5б, п. 9).
    depth: usize,
}

/// Через сколько частей заливки глифа сливаются в одну (ревью диффа шагов 5а и 5б,
/// п. 3): размер объединения ограничен рамкой кэша, число частей — этим порогом.
const MERGE_PARTS: usize = 256;

/// Со сколькими предыдущими глифами показа сверяется перекрытие в режимах 1, 2, 5, 6 под
/// компоновщиком (запись `pdf.by_standard`; память и работа — ограничены).
const OVERLAP_GLYPHS: usize = 64;

/// Какое перекрытие глифов показа сверять ([`Device::text_glyphs_may_differ`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Watch {
    Off,
    /// Любое: глифы составляются друг с другом.
    Any,
    /// Заливка глифа поверх обводки предыдущего (разная краска).
    FillOverStroke,
}

/// Глиф показа для сверки перекрытий: рамка, заливка, обводка и их байты (в
/// [`Device::memory_now`] через [`Text::held`]; ревью диффа шага 5г, п. 1).
pub(super) struct Seen {
    bounds: PixelRect,
    fill: Runs,
    stroke: Runs,
    bytes: u64,
}

/// Покраска путей глифов показа в режимах 1, 2, 5, 6 под компоновщиком: цвет заливки
/// (режимы 2, 6) и обводки (`true` — красить, `false` — только память распознавателя), их
/// OPM 1, перо пути глифа.
struct Outlines<'p> {
    fill: Option<(ifpdf_color::Ink, bool)>,
    stroke: Option<(ifpdf_color::Ink, bool, bool)>,
    /// Узор-шейдинг заливки и обводки (бриф S1-73 П2, Т4) и рамка раскладки `R` показа (по
    /// стандарту — глиф объектом; в режиме gs показ — один объект, `None`).
    fill_shading: Option<Shaded<'p>>,
    stroke_shading: Option<Shaded<'p>>,
    /// Режимы 2 и 6: заливка и обводка — один объект (ISO 32000-1 §11.7.4.4).
    both: bool,
    pen_matrix: [f32; 6],
    pen: super::stroke::Pen,
}

/// Узор-шейдинг пути глифа под компоновщиком и рамка раскладки `R` (`None` — рамка
/// области).
type Shaded<'p> = (Arc<ifpdf_content::PatternRef<'p>>, Option<PixelRect>);

impl Collect {
    /// Часть в объединение; набралось [`MERGE_PARTS`] — части отдаются на слияние.
    fn add(&mut self, runs: Runs) -> Option<Vec<Runs>> {
        self.parts.push(runs);
        (self.parts.len() >= MERGE_PARTS).then(|| std::mem::take(&mut self.parts))
    }
}

/// Цена [`union`]: обход битмапа общей рамки (пиксели рамки и отрезков) и его байты.
fn union_cost(parts: &[Runs]) -> (u64, u64) {
    let bounds: Vec<PixelRect> = parts.iter().filter_map(Runs::bounds).collect();
    let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
        bounds.iter().map(|b| b.x0).min(),
        bounds.iter().map(|b| b.y0).min(),
        bounds.iter().map(|b| b.x1).max(),
        bounds.iter().map(|b| b.y1).max(),
    ) else {
        return (0, 0);
    };
    let width = (i64::from(x1) - i64::from(x0)) as u64;
    let rows = (i64::from(y1) - i64::from(y0)) as u64;
    let covered: u64 = parts.iter().map(Runs::count).sum();
    (
        width.saturating_mul(rows).saturating_add(covered),
        width.div_ceil(8).saturating_mul(rows),
    )
}

/// Объединение множеств `parts` (через битмап их общей рамки). Цена — [`union_cost`]:
/// звать через [`Device::union_counted`].
fn union(parts: &[Runs]) -> Runs {
    let bounds: Vec<PixelRect> = parts.iter().filter_map(Runs::bounds).collect();
    let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
        bounds.iter().map(|b| b.x0).min(),
        bounds.iter().map(|b| b.y0).min(),
        bounds.iter().map(|b| b.x1).max(),
        bounds.iter().map(|b| b.y1).max(),
    ) else {
        return Runs::default();
    };
    if let [only] = parts {
        return only.clone();
    }
    let width = (i64::from(x1) - i64::from(x0)) as u64;
    let rows = (i64::from(y1) - i64::from(y0)) as u64;
    let pitch = width.div_ceil(8);
    let mut bits = vec![0u8; (pitch * rows) as usize];
    for part in parts {
        for (row, spans) in part.rows() {
            let r = (i64::from(row) - i64::from(y0)) as u64;
            for &[a, b] in spans {
                for c in (i64::from(a) - i64::from(x0))..(i64::from(b) - i64::from(x0)) {
                    let c = c as u64;
                    if let Some(byte) = bits.get_mut((r * pitch + c / 8) as usize) {
                        *byte |= 0x80 >> (c % 8);
                    }
                }
            }
        }
    }
    Runs::from_bitmap(x0, y0, width as u32, rows as u32, pitch as u32, &bits)
}

/// Разных предупреждений класса 2 о шрифтах на страницу (подстановка, тип не по ключу):
/// сверх — только счёт (ревью диффа шага 5, п. 6: 10⁶ словарей шрифтов — не 10⁶ записей).
const FONT_NOTES: usize = 100;

/// Текст страницы: шрифты рендера страницы, разрешение, отказы и предупреждения.
pub(crate) struct Text<'d> {
    fonts: Fonts<'d, 'd>,
    /// Разрешение по осям (бриф S1-78 П2а, п. 1).
    res: ifpdf_font::Resolution,
    /// Отказы без повторов (ревью диффа шага 4, Н6: множество, а не поиск в списке).
    refused: BTreeSet<Refused>,
    warnings: Vec<ifpdf_model::Warning>,
    /// Шрифты (по адресу `Arc`), о которых уже сказано: подстановка, тип не по ключу.
    told: BTreeSet<usize>,
    /// Тексты `pdf.by_standard`, уже сказанные на странице: запись — раз на страницу, а не
    /// на событие (ревью безопасности шага 5: 10⁶ пустых обтравок — одна запись).
    said: BTreeSet<&'static str>,
    /// Тексты предупреждений о шрифтах, уже сказанные: повтор сливается; их не больше
    /// [`FONT_NOTES`], прочие — в счёт `unnoted`.
    noted: BTreeSet<String>,
    unnoted: u64,
    /// Подставленные CID-шрифты страницы (адрес `Arc`, имя) и число знаков, нарисованных
    /// пусто (бриф S1-41, Р7): запись — в конце страницы.
    blank: Vec<(usize, String, u64)>,
    /// Начало последнего глифа Type 3 из показа: его берёт область глифа.
    pending: Option<Option<[i64; 2]>>,
    frames: Vec<Type3Frame>,
    /// Байты пути показа (режимы 1, 2, 5, 6 под компоновщиком, режим gs), пока его
    /// заливают и обводят: в [`Device::memory_now`] (ревью безопасности f2d1bce6).
    held: u64,
    /// Байты глифов показа, с которыми сверяется перекрытие (режимы 1, 2, 5, 6 под
    /// компоновщиком, по стандарту): в [`Device::memory_now`] (ревью диффа шага 5г, п. 1).
    watched: u64,
}

impl<'d> Text<'d> {
    pub(crate) fn new(fonts: Fonts<'d, 'd>, axes: [f64; 2]) -> Text<'d> {
        Text {
            fonts,
            res: ifpdf_font::Resolution(axes),
            refused: BTreeSet::new(),
            warnings: Vec::new(),
            told: BTreeSet::new(),
            said: BTreeSet::new(),
            noted: BTreeSet::new(),
            unnoted: 0,
            blank: Vec::new(),
            pending: None,
            frames: Vec::new(),
            held: 0,
            watched: 0,
        }
    }

    /// Байты пути показа, который сейчас растрируется, и глифов сверки перекрытий.
    pub(crate) fn held(&self) -> u64 {
        self.held.saturating_add(self.watched)
    }

    pub(crate) fn spent(&self) -> ifpdf_font::Spent {
        self.fonts.spent()
    }

    /// `pdf.by_standard` с текстом `text` — раз на страницу.
    fn by_standard(&mut self, text: &'static str) {
        if self.said.insert(text) {
            self.warnings
                .push(crate::warning(ifpdf_content::BY_STANDARD, text.into()));
        }
    }

    /// Предупреждение класса 2 о шрифте: тот же текст — одна запись, разных — не больше
    /// [`FONT_NOTES`].
    fn font_note(&mut self, text: String) {
        if self.noted.contains(&text) {
            return;
        }
        if self.noted.len() >= FONT_NOTES {
            self.unnoted = self.unnoted.saturating_add(1);
            return;
        }
        self.noted.insert(text.clone());
        self.warnings.push(crate::warning("pdf.content", text));
    }

    /// Отказы по порядку метки, признака и вида.
    pub(crate) fn refused(&self) -> Vec<Refused> {
        self.refused.iter().cloned().collect()
    }

    /// Предупреждения текста; выбор глифа по стандарту там, где у gs глиф другой, — одно
    /// `pdf.by_standard` на страницу с пунктами (бриф S1-18, шаг 5).
    pub(crate) fn take_warnings(&mut self) -> Vec<ifpdf_model::Warning> {
        if self.unnoted > 0 {
            self.warnings.push(crate::warning(
                "pdf.content",
                format!(
                    "{} more font warnings (class 2) not shown: limit {FONT_NOTES} different per page",
                    self.unnoted
                ),
            ));
            self.unnoted = 0;
        }
        for (_, name, n) in std::mem::take(&mut self.blank) {
            if n > 0 {
                self.warnings.push(crate::warning(
                    "pdf.content",
                    format!("CID font /{name}: {n} {SUBSTITUTE_CJK_BLANK}"),
                ));
            }
        }
        let clauses = self.fonts.by_standard();
        if !clauses.is_empty() {
            self.warnings.push(crate::warning(
                ifpdf_content::BY_STANDARD,
                format!("by the standard, gs differs: {}", clauses.join("; ")),
            ));
        }
        std::mem::take(&mut self.warnings)
    }

    /// Ширина кода из программы (`Sink::width`, Р7): отказ шрифта — нет ответа, предел —
    /// ошибка устройства.
    pub(crate) fn width(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<f64>, Error> {
        match self.fonts.metrics(font, code) {
            Ok(m) => Ok(Some(m.advance)),
            Err(Refusal::Limit { what, limit }) => Err(self.limit(what, limit)),
            Err(Refusal::Pdf(e)) => Err(Error::Pdf(e)),
            Err(_) => Ok(None),
        }
    }

    /// FontMatrix·(1, 0) программы Type 1 или CFF простого шрифта (`Sink::font_matrix`):
    /// у TrueType и при отказе — `None`.
    pub(crate) fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let program = self.fonts.program(font).ok()?;
        match program.format {
            ifpdf_font::Format::Type1 | ifpdf_font::Format::Cff if !program.cid => {
                Some([program.matrix[0] as f32, program.matrix[1] as f32])
            }
            _ => None,
        }
    }

    /// Матрица M = FD × CIDFont глифа CIDFontType0 (`Sink::cid_matrix`, `research/25`
    /// §25.1): у CIDFontType2, не CFF и при отказе — `None`.
    pub(crate) fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.fonts.cid_matrix(font, code).ok().flatten()
    }

    /// Предел `ifpdf-font` — в числах страницы.
    fn limit(&self, what: &'static str, limit: u64) -> Error {
        let spent = self.fonts.spent();
        let (what, need) = match what {
            "loads" => ("font_loads", spent.loads),
            "sizes" => ("font_sizes", spent.sizes),
            "programs" => ("font_programs", spent.programs),
            "held" => ("font_held", spent.memory as u64),
            "program_bytes" => ("font_program_bytes", limit.saturating_add(1)),
            "llp64" => ("font_llp64", limit.saturating_add(1)),
            _ => ("font_freetype", spent.memory as u64),
        };
        Error::Limit {
            what,
            need: need.max(limit.saturating_add(1)),
            limit,
        }
    }

    /// Отказ шрифта: вид в список (Р11) или ошибка (предел, модель).
    fn refuse(&mut self, font: &Font, refusal: Refusal) -> Result<(), Error> {
        let feature = font_feature(font);
        let (task, feature, kind) = match refusal {
            Refusal::Limit { what, limit } => return Err(self.limit(what, limit)),
            Refusal::Pdf(e) => return Err(Error::Pdf(e)),
            Refusal::Unmapped(_) => {
                let text = refusal.to_string();
                let kind = text.strip_prefix("Ilya: ").unwrap_or(&text).to_string();
                ("Ilya", Feature::TextUnembedded, kind)
            }
            Refusal::Broken(_) => {
                let text = refusal.to_string();
                let kind = text.strip_prefix("Ilya: ").unwrap_or(&text).to_string();
                ("Ilya", feature, kind)
            }
            Refusal::GsOnly(why) => ("gs draws, we do not", feature, why.to_string()),
            Refusal::CMap(why) => ("gs draws, we do not", feature, why),
            Refusal::Later(why) => ("R8+", feature, why.to_string()),
        };
        let refused = Refused {
            task,
            feature,
            kind,
        };
        self.refused.insert(refused);
        Ok(())
    }

    /// Коды показа CID-шрифта — в выбор глифа до рисования (бриф S1-41, Р2, Р7: глиф CID по
    /// первому коду на странице); у подстановки — счёт знаков, нарисованных пусто.
    pub(crate) fn codes<'g>(
        &mut self,
        font: &Arc<Font>,
        glyphs: impl IntoIterator<Item = &'g Glyph>,
    ) -> Result<(), Error> {
        if font.kind != FontKind::Type0 {
            return Ok(());
        }
        let mut blank = 0u64;
        for glyph in glyphs {
            match self.fonts.cid_code(font, glyph.code, glyph.raw, glyph.len) {
                Ok(true) => blank += 1,
                Ok(false) => {}
                Err(refusal) => {
                    self.refuse(font, refusal)?;
                    return Ok(());
                }
            }
        }
        if font.substitute == Some(ifpdf_content::Substitute::Cjk) {
            let key = Arc::as_ptr(font) as *const () as usize;
            match self.blank.iter_mut().find(|(k, _, _)| *k == key) {
                Some((_, _, n)) => *n = n.saturating_add(blank),
                None => {
                    let name = self.fonts.base_font(font).unwrap_or_default();
                    self.blank.push((key, name, blank));
                }
            }
        }
        Ok(())
    }

    /// Программа шрифта готова: предупреждения класса 2 — раз на шрифт (Р5). `Ok(false)`
    /// — отказ записан, глифы шрифта не рисуются.
    fn ready(&mut self, font: &Arc<Font>) -> Result<bool, Error> {
        let program = match self.fonts.program(font) {
            Ok(program) => program,
            Err(refusal) => {
                self.refuse(font, refusal)?;
                return Ok(false);
            }
        };
        let key = Arc::as_ptr(font) as *const () as usize;
        if self.told.insert(key) {
            let name = self.fonts.base_font(font).unwrap_or_default();
            if program.how == Some(ifpdf_content::Substitute::Cjk) {
                // Невстроенный CID-шрифт (бриф S1-41, Р7): класс «по решению».
                self.font_note(format!(
                    "CID font /{name} is not embedded: {SUBSTITUTE_CJK}"
                ));
            } else if let Some(file) = program.substitute {
                // Вне карты (бриф S1-41, Р6): по флагам с подгонкой ширины или псевдоним gs.
                let how = match program.how {
                    Some(ifpdf_content::Substitute::Flags(_)) => crate::SUBSTITUTE_FLAGS,
                    Some(ifpdf_content::Substitute::Alias(_)) => crate::SUBSTITUTE_ALIAS,
                    _ => "",
                };
                let fit = program
                    .fit
                    .map_or(String::new(), |k| format!(", width fitting ×{k:.4}"));
                self.font_note(format!(
                    "font /{name} is not embedded: substituted with {file}{how}{fit} (class 2)"
                ));
            }
            if program.mismatch {
                self.font_note(format!(
                    "font program /{name} is not of the type of the descriptor key: by bytes, as gs does (class 2)"
                ));
            }
        }
        Ok(true)
    }
}

/// Признак переписи вида шрифта.
fn font_feature(font: &Font) -> Feature {
    match font.kind {
        FontKind::Type1 => Feature::TextType1,
        FontKind::MMType1 => Feature::TextMMType1,
        FontKind::TrueType => Feature::TextTrueType,
        FontKind::Type3 => Feature::TextType3,
        FontKind::Type0 => match font.cmap {
            Some(ifpdf_content::CMapKind::IdentityV) => Feature::TextType0Vertical,
            Some(ifpdf_content::CMapKind::Predefined(_)) => Feature::TextType0Predefined,
            Some(ifpdf_content::CMapKind::Stream) => Feature::TextType0Stream,
            _ => Feature::TextType0Identity,
        },
    }
}

/// Целое начало §3: (c + 128) >> 8 по каждой оси, насыщенно в `i32`.
/// Положение глифа со сдвигом плитки узора на целое число пикселей (бриф S1-49, посадка 3,
/// правило 3): начало в 24.8 — на 256·сдвиг, точно.
/// Краска пути глифа (режимы 1, 2, 5, 6): сплошной цвет `T` или узор-шейдинг (бриф S1-73
/// П2, Т1).
enum GlyphInk<'a, T> {
    Ink(T),
    Shading(Arc<ifpdf_content::PatternRef<'a>>),
}

impl<'a, T> GlyphInk<'a, T> {
    fn of(ink: Option<T>, shading: Option<Arc<ifpdf_content::PatternRef<'a>>>) -> Option<Self> {
        match (shading, ink) {
            (Some(pattern), _) => Some(GlyphInk::Shading(pattern)),
            (None, Some(ink)) => Some(GlyphInk::Ink(ink)),
            (None, None) => None,
        }
    }
}

fn shifted(gs: ifpdf_content::GlyphGs, offset: (i32, i32)) -> ifpdf_content::GlyphGs {
    ifpdf_content::GlyphGs {
        origin: [
            gs.origin[0].saturating_add(256 * i64::from(offset.0)),
            gs.origin[1].saturating_add(256 * i64::from(offset.1)),
        ],
        ..gs
    }
}

fn integral(origin: [i64; 2]) -> [i32; 2] {
    origin.map(|c| {
        let v = c.saturating_add(128) >> 8;
        v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    })
}

/// Путь устройства из сегментов 24.8 (ось y вниз) со сдвигом `shift` (24.8): контуры
/// FreeType замкнуты (§8).
fn device_path(segments: &[Seg], shift: [i64; 2], path: &mut Path) {
    let px = |p: [i64; 2]| {
        (
            p[0].saturating_add(shift[0]) as f64 / 256.0,
            p[1].saturating_add(shift[1]) as f64 / 256.0,
        )
    };
    let mut open = false;
    for seg in segments {
        match *seg {
            Seg::Move(p) => {
                if open {
                    path.close();
                }
                let (x, y) = px(p);
                path.move_to(x, y);
                open = true;
            }
            Seg::Line(p) => {
                let (x, y) = px(p);
                path.line_to(x, y);
            }
            Seg::Cubic(a, b, c) => {
                let (a, b, c) = (px(a), px(b), px(c));
                path.curve_to(a.0, a.1, b.0, b.1, c.0, c.1);
            }
        }
    }
    if open {
        path.close();
    }
}

/// Допуск спрямления контурного глифа (§8 п. 6, §20.2): 0,001 · наименьший ненулевой модуль
/// элементов Trm × CTM, не больше flatness состояния; меньше 0,2 — 0, зажим растеризатора
/// поднимает до 0,2: итог max(0,2; min(0,001·m; φ)).
fn char_flatness(show: [f32; 6], state: f64) -> f64 {
    let least = show[..4]
        .iter()
        .map(|v| f64::from(v.abs()))
        .filter(|v| *v != 0.0)
        .fold(f64::INFINITY, f64::min);
    let f = if least.is_finite() {
        0.001 * least
    } else {
        0.0
    };
    let f = f.min(state);
    if f < 0.2 { 0.0 } else { f }
}

/// Пересечение двух областей.
fn meet(a: &Area, b: &Area) -> Area {
    match (a, b) {
        (Area::Rect(x), Area::Rect(y)) => Area::Rect(x.intersect(y)),
        (Area::Rect(r), Area::Runs(runs)) | (Area::Runs(runs), Area::Rect(r)) => {
            Area::Runs(runs.clip_rect(r))
        }
        (Area::Runs(x), Area::Runs(y)) => Area::Runs(x.intersect(y)),
    }
}

impl Device<'_> {
    /// Показ текста (Р8–Р10). Невидимый — ничего; Type 3 рисует своя область.
    pub(super) fn paint_text(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[Glyph],
    ) -> Result<(), Error> {
        if !paint.visible {
            return Ok(());
        }
        if self.text.is_none() {
            // Перепись текста не дала (защита): рисовать нечем.
            self.unexpected.insert(font_feature(font));
            return Ok(());
        }
        let render = paint.state.text.render;
        // Компоновщик: группа текста `TK` открывается первым рисующим показом (§10).
        if self.composing() && !glyphs.is_empty() && !matches!(render, 3 | 7) {
            self.compose_text_show(paint.state, render)?;
        }
        if let Some(type3) = &font.type3 {
            if type3.substituted {
                if let Some(text) = self.text.as_mut() {
                    let refused = Refused {
                        task: "Ilya",
                        feature: Feature::TextType3,
                        kind: "font outside the map: Type 3 without /Encoding or /FontBBox, gs substitutes its own"
                            .into(),
                    };
                    text.refused.insert(refused);
                }
                return Ok(());
            }
            // Область глифа идёт сразу за пачкой: её начало — последний глиф.
            let offset = self.offset();
            if let (Some(text), Some(last)) = (self.text.as_mut(), glyphs.last()) {
                text.pending = Some(last.gs.map(|gs| shifted(gs, offset).origin));
            }
            return Ok(());
        }
        match render {
            3 | 7 => return Ok(()),
            1 | 2 | 5 | 6 => return self.paint_outlines(paint, font, glyphs, render),
            _ => {}
        }
        let ready = match self.text.as_mut() {
            Some(text) => text.ready(font)? && text.codes(font, glyphs).map(|()| true)?,
            None => false,
        };
        // Заливка узором-плиткой (бриф S1-49, посадка 3, правило 1): область — то, что
        // закрасила бы обычная заливка глифов; плитки — ячейками интерпретатора после
        // пачки (под компоновщиком — в группе правила 2).
        let tiled = super::tiling_color(&paint.state.fill);
        // Заливка узором-шейдингом (бриф S1-73 П2, Т1): область — то, что закрасила бы
        // обычная заливка глифов (сбор, как у плитки), её красит шейдинг (флаг `op`). Глиф
        // `d1` — мимо (защита в [`Device::color`]).
        let shading = if self.in_cached_glyph() {
            None
        } else {
            super::shading_fill_pattern(paint.state)
        };
        if let Some(pattern) = shading {
            if !ready {
                return Ok(());
            }
            // Рамка раскладки `R` заливки `Tr` 0, 4 — глифа (замер gs, `measurements.md`,
            // «П2, шаг 1»).
            for glyph in glyphs {
                self.tiling_collect_begin();
                let result = self.fill_glyphs(paint, font, std::slice::from_ref(glyph));
                let taken = self.tiling_collect_take();
                let runs = result.and(taken)?;
                crate::shading::pattern_area(self, runs, paint.state, &pattern, false)?;
            }
            return Ok(());
        }
        if !ready {
            if tiled {
                self.tiling_collect_begin();
                return self.tiling_collect_end(super::fill_pattern(paint.state), paint.state);
            }
            return Ok(());
        }
        if tiled {
            self.tiling_collect_begin();
            let result = self.fill_glyphs(paint, font, glyphs);
            let region = self.tiling_collect_take();
            let region = result.and(region)?;
            let pattern = super::fill_pattern(paint.state);
            // `Tr` 2, 6, заливка пачки отдельно от обводки (Т3): задела обводку узором-плиткой
            // предыдущих глифов показа — в счёт расхождений.
            self.fill_meets_tiled_stroke(&region, Some(pattern));
            // Under transparency the group a late stroke may follow (brief S1-85, R1, R3): a
            // frame holding both parts, the fill's area grown by a bound of the pen.
            if self.composing() && super::compose::fill_stroke_grouped(paint.state) {
                let rect = super::compose::rect_of(&region);
                let frame = if rect.is_empty() {
                    ifpdf_blend::Rect::new(0, 0, self.width, self.height)
                } else {
                    let reach = pen_reach(paint.state, glyphs, self.gs_mode());
                    super::compose::grown(&rect, reach, self.width, self.height)
                };
                self.fs_next = Some(super::compose::FsSpec::of(paint.state, frame, frame));
            }
            self.tiling_region(false, pattern, region, paint.state);
            self.fs_next = None;
            return Ok(());
        }
        if !self.color(paint.state)? {
            return Ok(());
        }
        self.fill_glyphs(paint, font, glyphs)
    }

    /// Глифы пачки заливкой (режимы 0 и 4) — в обтравке состояния.
    fn fill_glyphs(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[Glyph],
    ) -> Result<(), Error> {
        let area = self.area(&paint.state.clip)?;
        let area = self.glyph_cut(area);
        if area.is_empty() {
            return Ok(());
        }
        for glyph in glyphs {
            let Some(gs) = glyph.gs else {
                // Позиция неизвестна (ширины нет): глиф не ставится (Р7).
                let refusal = Refusal::Later("glyph position is unknown: no width");
                if let Some(text) = self.text.as_mut() {
                    text.refuse(font, refusal)?;
                }
                continue;
            };
            let outcome = self.fill_glyph(font, glyph.code, gs, paint.state, &area);
            match outcome {
                Ok(()) => {}
                Err(Fail::Refusal(refusal)) => {
                    if let Some(text) = self.text.as_mut() {
                        text.refuse(font, refusal)?;
                    }
                }
                Err(Fail::Error(error)) => return Err(error),
            }
        }
        Ok(())
    }

    /// Режим 0 и заливка режима 4: битмап в целом начале (§7) или контур §8 с заливкой
    /// «центр».
    fn fill_glyph(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        gs: ifpdf_content::GlyphGs,
        state: &GState<'_>,
        area: &Area,
    ) -> Result<(), Fail> {
        let gs = shifted(gs, self.offset());
        let Some(text) = self.text.as_mut() else {
            return Ok(());
        };
        // Компоновщик (замер S1-20, шаг 5б, правило Т1): глиф — контур в целом начале
        // с заливкой «центр», без битмапа кэша. Буфер устройства RGB или серого — всегда
        // битмап, как без компоновщика ([`Compose::glyph_outline`], S1-71 П2а).
        if let Some(compose) = self.compose.as_mut() {
            compose.next_glyph();
        }
        if self
            .compose
            .as_ref()
            .is_some_and(|compose| compose.glyph_outline())
        {
            let [ox, oy] = integral(gs.origin);
            let origin = [i64::from(ox) * 256, i64::from(oy) * 256];
            let segments = text
                .fonts
                .charpath(font, code, gs.matrix, text.res, origin)?;
            let mut path = Path::new(DEVICE);
            device_path(&segments, [0, 0], &mut path);
            let flatness = char_flatness(gs.matrix, state.flatness);
            return self
                .fill_device(&path, Coverage::Center, flatness, area, state)
                .map_err(Fail::Error);
        }
        let image = text.fonts.glyph(font, code, gs.matrix, text.res)?;
        let [ox, oy] = integral(gs.origin);
        match image {
            GlyphImage::Empty => Ok(()),
            GlyphImage::Bitmap(b) => {
                // §7.1; некэшированный — причуда §7.3: край n ≤ −1 сдвигается на +1.
                let quirk = |n: i64| if !b.cached && n <= -1 { n + 1 } else { n };
                let left = quirk(i64::from(ox) + i64::from(b.x));
                let top = quirk(i64::from(oy) + i64::from(b.y));
                let (Ok(left), Ok(top)) = (i32::try_from(left), i32::try_from(top)) else {
                    return Ok(());
                };
                let runs = Runs::from_bitmap(left, top, b.width, b.rows, b.pitch, &b.bits);
                let runs = area.cut(&runs);
                self.put_text_runs(&runs, state).map_err(Fail::Error)
            }
            GlyphImage::Outline(segments) => {
                let shift = [i64::from(ox) * 256, i64::from(oy) * 256];
                let mut path = Path::new(DEVICE);
                device_path(&segments, shift, &mut path);
                let flatness = char_flatness(gs.matrix, state.flatness);
                self.fill_device(&path, Coverage::Center, flatness, area, state)
                    .map_err(Fail::Error)
            }
        }
    }

    /// Путь глифа в точном начале (§11.1) — путь устройства; `None` — отказ шрифта
    /// записан.
    fn outline_path(&mut self, font: &Arc<Font>, glyph: &Glyph) -> Result<Option<Path>, Error> {
        let offset = self.offset();
        let Some(text) = self.text.as_mut() else {
            return Ok(None);
        };
        let Some(gs) = glyph.gs else {
            // Позиция неизвестна (ширины нет): глиф не ставится (Р7).
            text.refuse(font, Refusal::Later("glyph position is unknown: no width"))?;
            return Ok(None);
        };
        let gs = shifted(gs, offset);
        match text
            .fonts
            .charpath(font, glyph.code, gs.matrix, text.res, gs.origin)
        {
            Ok(segments) => {
                let mut path = Path::new(DEVICE);
                device_path(&segments, [0, 0], &mut path);
                Ok(Some(path))
            }
            Err(refusal) => {
                text.refuse(font, refusal)?;
                Ok(None)
            }
        }
    }

    /// Режимы 1, 2, 5, 6 (`research/25` §11.1; ISO 32000-1 §9.3.6; бриф S1-18, шаг 5):
    /// путь глифа в точном начале — заливка «любой частью» цветом заливки (2, 6) и
    /// обводка обводчиком S1-24 цветом обводки. Обтравка 5 и 6 — у `ET`, как у 4 и 7.
    ///
    /// Порядок — по глифу: заливка, затем обводка (§9.3.6: «filling and stroking them one
    /// at a time … rather than first filling and then stroking them all at once»). gs
    /// заливает всю строку, затем обводит её (замер шага 5, `measurements.md`): при равных
    /// цветах порядок не виден; при разных и перекрытии заливки глифа с обводкой
    /// предыдущих — расхождение со счётом. Режим gs — порядок gs. Под компоновщиком —
    /// [`Device::compose_outlines`].
    ///
    /// Обводка узором-плиткой (бриф S1-73 П2, Т1, Т3): область обводки пачки — в очередь
    /// до плиток, ровно одна на рисование, пустая тоже: после него интерпретатор отдаёт
    /// ячейку обводки.
    fn paint_outlines(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        render: u8,
    ) -> Result<(), Error> {
        let state = paint.state;
        let region = self.outlines(paint, font, glyphs, render)?;
        if super::tiling_color(&state.stroke) {
            let id = state.stroke.pattern.as_ref().and_then(|p| p.id);
            self.tiling_region(true, id, region, state);
        }
        Ok(())
    }

    /// Рисование режимов 1, 2, 5, 6 ([`Device::paint_outlines`]); итог — область обводки
    /// узором-плиткой (без неё — пустая).
    fn outlines(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        render: u8,
    ) -> Result<Runs, Error> {
        let state = paint.state;
        let ready = match self.text.as_mut() {
            Some(text) => text.ready(font)? && text.codes(font, glyphs).map(|()| true)?,
            None => false,
        };
        if !ready || glyphs.is_empty() {
            return Ok(Runs::default());
        }
        let opm1 = |device: &Self| device.converter.as_ref().is_some_and(|c| c.opm1());
        // Узор-шейдинг заливки и обводки (бриф S1-73 П2, Т1): область — та, что отметил бы
        // сплошной цвет, мимо перевода цвета. Глиф `d1` — мимо (защита); под
        // компоновщиком — объектом (Т4).
        let aside = self.in_cached_glyph();
        let fill_shading = (matches!(render, 2 | 6) && !aside)
            .then(|| super::shading_fill_pattern(state))
            .flatten();
        let stroke_shading = (!aside)
            .then(|| super::stroke::shading_pattern(state))
            .flatten();
        // Обводка узором-плиткой (Т1): область — та, что отметил бы сплошной цвет, её
        // красят плитки ячейки интерпретатора после рисования. Глиф `d1` — мимо (защита).
        let stroke_tiled = !aside && super::tiling_color(&state.stroke);
        let fill = if matches!(render, 2 | 6) && fill_shading.is_none() && self.color(state)? {
            Some((self.ink.clone(), self.mask.clone()))
        } else {
            None
        };
        let fill_opm1 = opm1(self);
        let stroke = match stroke_shading {
            Some(_) => None,
            None if stroke_tiled => None,
            None => self
                .text_stroke_color(state)?
                .map(|painted| (self.ink.clone(), self.mask.clone(), painted)),
        };
        let stroke_opm1 = opm1(self);
        if fill.is_none()
            && stroke.is_none()
            && fill_shading.is_none()
            && stroke_shading.is_none()
            && !stroke_tiled
        {
            return Ok(Runs::default());
        }
        let area = self.area(&state.clip)?;
        let area = self.glyph_cut(area);
        let Some(show) = glyphs.iter().find_map(|g| g.gs).map(|g| g.matrix) else {
            for glyph in glyphs {
                self.outline_path(font, glyph)?;
            }
            return Ok(Runs::default());
        };
        let (pen_matrix, pen) = text_pen(state, show, self.gs_mode());
        if self.composing() && self.glyph_collecting() {
            // В глифе Type 3 с кэшем (`d1`) текст — часть глифа: кэш — маска без
            // прозрачности, её красит цвет внешнего текста (ревью диффа шага 5г, п. 3; как
            // путь в глифе, [`Device::compose_path`]). Заливка и обводка путей глифов — в
            // объединение глифа; обводка без заливки — без модели.
            if fill.is_none() && matches!(stroke, Some((_, _, true))) {
                self.unmodeled_kind(super::compose::GLYPH_TEXT_STROKE.into());
                return Ok(Runs::default());
            }
            for glyph in glyphs {
                let Some(path) = self.outline_path(font, glyph)? else {
                    continue;
                };
                if let Some(ink) = &fill {
                    self.fill_outline(&path, ink, &area, state)?;
                }
                if matches!(stroke, Some((_, _, true))) {
                    let raster = path.with_pen(pen_matrix);
                    let runs = self.glyph_stroke_area(&raster, state, &pen, false)?;
                    self.compose_marks(runs, state)?;
                }
            }
            return Ok(Runs::default());
        }
        if self.composing() {
            // Обводка узором-плиткой (Т4): заливка режимов 2, 6 — объектом, обводка —
            // областью показа (пачки) и группой плиток с `CA`, как у обводки пути.
            // Рамка раскладки `R` узора-шейдинга — показа, как вне компоновщика (обводка;
            // заливка режимов 2, 6); в режиме gs показ — один объект.
            let laid = !self.gs_mode();
            let fill_layout = match &fill_shading {
                Some(_) if laid => Some(self.show_layout(font, glyphs, &area, state, None)?),
                _ => None,
            };
            let stroke_layout = match &stroke_shading {
                Some(_) if laid => {
                    Some(self.show_layout(font, glyphs, &area, state, Some((pen_matrix, &pen)))?)
                }
                _ => None,
            };
            let outlines = Outlines {
                fill: fill.map(|(ink, _)| (ink, fill_opm1)),
                stroke: stroke.map(|(ink, _, painted)| (ink, painted, stroke_opm1)),
                fill_shading: fill_shading.map(|p| (p, fill_layout)),
                stroke_shading: stroke_shading.map(|p| (p, stroke_layout)),
                both: matches!(render, 2 | 6),
                pen_matrix,
                pen,
            };
            if !stroke_tiled {
                self.compose_outlines(font, glyphs, &outlines, &area, state)?;
                return Ok(Runs::default());
            }
            // `Tr` 2, 6 under transparency (brief S1-85, R1–R4): one implicit group per paint
            // (a glyph by the standard, the show in gs mode: the interpreter's batches) holds
            // the fill and the stroke's area; it stays open until the stroke's cell.
            if outlines.both && super::compose::fill_stroke_grouped(state) {
                let (runs, _) = self.tiled_stroke_region(font, glyphs, state, pen_matrix, &pen)?;
                self.fs_want = Some(runs.clone());
                let painted = if outlines.fill.is_some() || outlines.fill_shading.is_some() {
                    self.compose_outlines(font, glyphs, &outlines, &area, state)
                } else {
                    Ok(())
                };
                let want = self.fs_want.take();
                painted?;
                if let Some(want) = want {
                    let rect = super::compose::rect_of(&want);
                    let spec = super::compose::FsSpec::of(state, rect, rect);
                    if let Some(group) = self.fill_stroke_open(&spec, Some(&[&want]))? {
                        self.fs_push(group, false, true);
                    }
                }
                return Ok(runs);
            }
            if outlines.fill.is_some() || outlines.fill_shading.is_some() {
                self.compose_outlines(font, glyphs, &outlines, &area, state)?;
            }
            let (runs, _) = self.tiled_stroke_region(font, glyphs, state, pen_matrix, &pen)?;
            return Ok(runs);
        }
        // Равные цвета (или обводка без покраски) — порядок не виден; узор-шейдинг при
        // заливке и обводке — разные краски (бриф S1-73 П2, Т2).
        let has_fill = fill.is_some() || fill_shading.is_some();
        let has_stroke = matches!(stroke, Some((_, _, true))) || stroke_shading.is_some();
        let same = match (&fill, &stroke) {
            _ if fill_shading.is_some() || stroke_shading.is_some() => !(has_fill && has_stroke),
            (Some((fi, fm)), Some((si, sm, true))) => {
                fm == sm
                    && fm
                        .iter()
                        .enumerate()
                        .all(|(k, on)| !on || fi.values.get(k) == si.values.get(k))
            }
            _ => true,
        };
        let fill = GlyphInk::of(fill, fill_shading);
        let stroke = GlyphInk::of(stroke.map(|(i, m, p)| ((i, m), p)), stroke_shading);
        // Обводка узором-шейдингом: раскладка шейдинга (`R`, §3.2) у gs — по области
        // обводки всего показа (замер `measurements.md`, «П2, шаг 1»). Без заливки —
        // одна область; с заливкой (режимы 2, 6) — покраска по глифу (Т2) с `R` показа.
        // Заливка узором-шейдингом в режимах 2, 6: `R` у gs — по области заливки всего
        // показа (путь показа заливается целиком; тот же замер).
        let mut fill_layout = None;
        if let Some(GlyphInk::Shading(_)) = &fill {
            let mut layout: Option<PixelRect> = None;
            for glyph in glyphs {
                if let Some(path) = self.outline_path(font, glyph)? {
                    let runs =
                        self.outline_runs(&path, &area, state, ifpdf_raster::Variant::Opaque)?;
                    if let Some(b) = runs.bounds() {
                        layout = Some(layout.map_or(b, |r| union_rect(&r, &b)));
                    }
                }
            }
            fill_layout = Some(layout.unwrap_or(PixelRect {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            }));
        }
        let mut stroke_layout = None;
        if let Some(GlyphInk::Shading(pattern)) = &stroke {
            let mut parts = Vec::new();
            let mut layout: Option<PixelRect> = None;
            for glyph in glyphs {
                if let Some(path) = self.outline_path(font, glyph)? {
                    self.far |= path.beyond_fixed();
                    let raster = path.with_pen(pen_matrix);
                    let runs = self.glyph_stroke_region(&raster, state, &pen)?;
                    if let Some(b) = runs.bounds() {
                        layout = Some(layout.map_or(b, |r| union_rect(&r, &b)));
                    }
                    if fill.is_none() {
                        parts.push(runs);
                    }
                }
            }
            if fill.is_none() {
                let runs = self.union_counted(&parts)?;
                crate::shading::pattern_area(self, runs, state, pattern, true)?;
                return Ok(Runs::default());
            }
            // Обводка ничего не отмечает — пустые области, рамка не нужна.
            stroke_layout = Some(layout.unwrap_or(PixelRect {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            }));
        }
        if stroke_tiled {
            // Заливка пачки, затем область её обводки — плитки после рисования: по
            // стандарту пачка — глиф (Т3), в режиме gs — показ (порядок gs). Заливка,
            // задевшая обводку предыдущих глифов показа, — в счёт расхождений, как у
            // сплошного цвета (Т2).
            for glyph in glyphs {
                if let (Some(ink), Some(path)) = (&fill, self.outline_path(font, glyph)?) {
                    let runs = self.glyph_fill(&path, ink, fill_layout, &area, state)?;
                    self.fill_meets_tiled_stroke(&runs, None);
                }
            }
            let (runs, stroked) =
                self.tiled_stroke_region(font, glyphs, state, pen_matrix, &pen)?;
            self.tiled_stroke_done(stroked, state.stroke.pattern.as_ref().and_then(|p| p.id));
            return Ok(runs);
        }
        if self.gs_mode() && !same {
            // Порядок gs: вся строка заливкой, затем обводкой.
            for glyph in glyphs {
                if let (Some(ink), Some(path)) = (&fill, self.outline_path(font, glyph)?) {
                    self.glyph_fill(&path, ink, fill_layout, &area, state)?;
                }
            }
            for glyph in glyphs {
                if let (Some(ink), Some(path)) = (&stroke, self.outline_path(font, glyph)?) {
                    self.glyph_stroke(path, pen_matrix, &pen, ink, stroke_layout, state)?;
                }
            }
            return Ok(Runs::default());
        }
        // Рамка закрашенного обводками предыдущих глифов строки: заливка, задевшая её при
        // разных цветах, у gs обводку не перекрыла бы (оценка сверху).
        let mut stroked: Option<PixelRect> = None;
        for glyph in glyphs {
            let Some(path) = self.outline_path(font, glyph)? else {
                continue;
            };
            if let Some(ink) = &fill {
                let runs = self.glyph_fill(&path, ink, fill_layout, &area, state)?;
                if !same
                    && let (Some(drawn), Some(before)) = (runs.bounds(), stroked)
                    && !drawn.intersect(&before).is_empty()
                {
                    self.count_text_differs();
                }
            }
            if let Some(ink) = &stroke
                && let Some(b) =
                    self.glyph_stroke(path, pen_matrix, &pen, ink, stroke_layout, state)?
            {
                stroked = Some(match stroked {
                    Some(r) => union_rect(&r, &b),
                    None => b,
                });
            }
        }
        Ok(Runs::default())
    }

    /// Область обводки пачки узором-плиткой — та, что отметил бы сплошной цвет (как у
    /// обводки пути узором, `Pass::Shading`), и её рамка.
    fn tiled_stroke_region(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        state: &GState<'_>,
        pen_matrix: [f32; 6],
        pen: &super::stroke::Pen,
    ) -> Result<(Runs, Option<PixelRect>), Error> {
        let mut parts = Vec::new();
        let mut frame: Option<PixelRect> = None;
        for glyph in glyphs {
            let Some(path) = self.outline_path(font, glyph)? else {
                continue;
            };
            self.far |= path.beyond_fixed();
            let raster = path.with_pen(pen_matrix);
            let runs = self.glyph_stroke_region(&raster, state, pen)?;
            if let Some(b) = runs.bounds() {
                frame = Some(frame.map_or(b, |r| union_rect(&r, &b)));
            }
            parts.push(runs);
        }
        Ok((self.union_counted(&parts)?, frame))
    }

    /// Обводка пачки узором-плиткой по стандарту вне компоновщика: её рамка — к рамке
    /// обводок предыдущих глифов показа ([`Device::fill_meets_tiled_stroke`]).
    fn tiled_stroke_done(
        &mut self,
        stroked: Option<PixelRect>,
        pattern: Option<ifpdf_model::ObjId>,
    ) {
        if self.gs_mode() || self.composing() {
            return;
        }
        let depth = self.tilings_depth();
        let before = self
            .text_stroked
            .filter(|(d, ..)| *d == depth)
            .map(|(_, r, _)| r);
        if let Some(b) = stroked {
            let rect = before.map_or(b, |r| union_rect(&r, &b));
            self.text_stroked = Some((depth, rect, pattern));
        }
    }

    /// Заливка глифа `runs` задела обводку узором-плиткой предыдущих глифов показа (по
    /// стандарту — по глифу; gs — вся строка заливкой, затем обводкой, §9.3.6): в счёт
    /// расхождений, как у сплошного цвета. `fill` — узор-плитка заливки (`Some`), тот же,
    /// что у обводки, — порядок не виден.
    fn fill_meets_tiled_stroke(&mut self, runs: &Runs, fill: Option<Option<ifpdf_model::ObjId>>) {
        let Some((depth, before, stroke)) = self.text_stroked else {
            return;
        };
        if depth != self.tilings_depth() || fill == Some(stroke) {
            return;
        }
        if let Some(drawn) = runs.bounds()
            && !drawn.intersect(&before).is_empty()
        {
            self.count_text_differs();
        }
    }

    /// Заливка пути глифа (режимы 2 и 6) краской `ink`: сплошным цветом —
    /// [`Device::fill_outline`], узором-шейдингом — та же область, её красит шейдинг
    /// (флаг `op`; бриф S1-73 П2, Т1) с рамкой раскладки `layout` (`R` показа); итог —
    /// закрашенное множество.
    fn glyph_fill(
        &mut self,
        path: &Path,
        ink: &GlyphInk<'_, (ifpdf_color::Ink, Vec<bool>)>,
        layout: Option<PixelRect>,
        area: &Area,
        state: &GState<'_>,
    ) -> Result<Runs, Error> {
        match ink {
            GlyphInk::Ink(ink) => self.fill_outline(path, ink, area, state),
            GlyphInk::Shading(pattern) => {
                let runs = self.outline_runs(path, area, state, ifpdf_raster::Variant::Opaque)?;
                let part = runs.clone();
                match layout {
                    Some(layout) => crate::shading::pattern_area_laid(
                        self, part, state, pattern, false, layout,
                    )?,
                    None => crate::shading::pattern_area(self, part, state, pattern, false)?,
                }
                Ok(runs)
            }
        }
    }

    /// Обводка пути глифа (режимы 1, 2, 5, 6) краской `ink`: сплошным цветом —
    /// [`Device::stroke_outline`], узором-шейдингом — область обводки, её красит шейдинг
    /// (флаг `OP`; бриф S1-73 П2, Т1) с рамкой раскладки `layout` (`R` показа); итог —
    /// рамка закрашенного.
    fn glyph_stroke(
        &mut self,
        path: Path,
        matrix: [f32; 6],
        pen: &super::stroke::Pen,
        ink: &GlyphInk<'_, ((ifpdf_color::Ink, Vec<bool>), bool)>,
        layout: Option<PixelRect>,
        state: &GState<'_>,
    ) -> Result<Option<PixelRect>, Error> {
        match ink {
            GlyphInk::Ink(((values, mask), painted)) => {
                let ink = (values.clone(), mask.clone(), *painted);
                self.stroke_outline(path, matrix, pen, &ink, state)
            }
            GlyphInk::Shading(pattern) => {
                self.far |= path.beyond_fixed();
                let raster = path.with_pen(matrix);
                let runs = self.glyph_stroke_region(&raster, state, pen)?;
                let bounds = runs.bounds();
                match layout {
                    Some(layout) => {
                        crate::shading::pattern_area_laid(self, runs, state, pattern, true, layout)?
                    }
                    None => crate::shading::pattern_area(self, runs, state, pattern, true)?,
                }
                Ok(bounds)
            }
        }
    }

    /// Заливка пути глифа «любой частью» (режимы 2 и 6, §11.1) значениями `ink`; итог —
    /// закрашенное множество.
    fn fill_outline(
        &mut self,
        path: &Path,
        ink: &(ifpdf_color::Ink, Vec<bool>),
        area: &Area,
        state: &GState<'_>,
    ) -> Result<Runs, Error> {
        self.ink.clone_from(&ink.0);
        self.mask.clone_from(&ink.1);
        let runs = self.outline_runs(path, area, state, ifpdf_raster::Variant::Opaque)?;
        self.put_text_runs(&runs, state)?;
        Ok(runs)
    }

    /// Множество заливки пути глифа «любой частью» (§11.1) вариантом `variant`, со
    /// счётом работы; пиксели, закрашенные растром дважды, — в `double` устройства.
    fn outline_runs(
        &mut self,
        path: &Path,
        area: &Area,
        state: &GState<'_>,
        variant: ifpdf_raster::Variant,
    ) -> Result<Runs, Error> {
        if path.is_empty() {
            return Ok(Runs::default());
        }
        self.far |= path.beyond_fixed();
        let limits = self.raster_limits();
        let fill = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::AnyPart,
            variant,
            flatness: state.flatness,
            clip: area,
            frame: &self.frame,
            limits: &limits,
        };
        let (runs, work) = ifpdf_raster::fill(path, &fill).map_err(|e| self.raster_error(e))?;
        self.account(&work)?;
        self.double = work.double;
        Ok(runs)
    }

    /// The end of a show painted for a tiling part in the implicit group, or of the page: the
    /// watch's glyphs of its paints go, and their bytes leave `Text::watched` (diff review П1
    /// of S1-85, item 1).
    pub(crate) fn fs_seen_drop(&mut self) {
        let freed = self
            .fs_seen
            .drain(..)
            .fold(0u64, |sum, gone| sum.saturating_add(gone.bytes));
        if let Some(text) = self.text.as_mut() {
            text.watched = text.watched.saturating_sub(freed);
        }
    }

    /// Режимы 1, 2, 5, 6 под компоновщиком (бриф S1-20, шаг 5г; `research/27` §17.11 п. 4).
    /// По стандарту глиф — свой объект (ISO 32000-1 §9.3.8: при `TK` false глифы
    /// составляются друг с другом; §9.3.6 — заливка и обводка по глифу): обводка (1, 5) —
    /// объект обводки, режимы 2 и 6 — заливка и обводка одним объектом (§11.7.4.4: неявная
    /// группа, как у `B`). gs строит путь всего показа и обводит его (или заливает и
    /// обводит одним `B`) один раз (замер шага 5г, `method/m_tstroke.py`): перекрытие глифов
    /// показа у него составляется один раз, а обводка лежит поверх заливок всех глифов.
    /// Где перекрытие это меняет — запись `pdf.by_standard`; режим gs — весь показ одним
    /// объектом.
    fn compose_outlines(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        outlines: &Outlines,
        area: &Area,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if self.gs_mode() {
            // Режим gs: путь всего показа (charpath) — заливка и обводка один раз.
            if let Some(compose) = self.compose.as_mut() {
                compose.next_glyph();
            }
            let Some((path, bytes)) = self.show_path(font, glyphs)? else {
                return Ok(());
            };
            // Путь показа живёт, пока его заливают и обводят: его байты — в памяти
            // страницы, растру — остаток.
            self.hold_path(bytes)?;
            let parts = self.outline_parts(path, outlines, area, state);
            if let Some(text) = self.text.as_mut() {
                text.held = 0;
            }
            let (fill, fill_double, stroke, stroke_double) = parts?;
            return self.compose_outline(outlines, fill, stroke, fill_double, stroke_double, state);
        }
        // Перекрытие глифов меняет итог: следим за ним только тогда (ISO 32000-1 §9.3.8) и
        // только до первой записи на странице — она одна (ревью диффа шага 5г, п. 1).
        let mut watch = self.text_glyphs_may_differ(outlines, state);
        if self.text_glyphs_noted() {
            watch = Watch::Off;
        }
        let mut seen: std::collections::VecDeque<Seen> = std::collections::VecDeque::new();
        // A show the interpreter paints glyph by glyph for a tiling part in the implicit group
        // (brief S1-85, R4): the watch keeps its glyphs across the show's paints, as one
        // paint of the solid show does.
        let stroking = self.fs_stroking().is_some();
        let shared = self.fs_want.is_some() || stroking;
        if shared {
            seen = std::mem::take(&mut self.fs_seen);
            // The watch of the solid show ([`Device::text_glyphs_may_differ`] with both parts;
            // the other one paints at its cell): the group under the implicit group decides
            // (at the late stroke the implicit group is on top), and a tiling part is a paint
            // other than the other part's, as a shading part (T2).
            let knockout = if stroking {
                self.fs_stroking_knockout()
            } else {
                self.compose
                    .as_ref()
                    .is_some_and(super::compose::Compose::top_knockout)
            };
            watch = if self.text_glyphs_noted() || state.soft_mask.is_some() {
                Watch::Off
            } else if super::compose::text_repeat_changes(state, true, true) && !knockout {
                Watch::Any
            } else {
                Watch::FillOverStroke
            };
        }
        let result =
            self.compose_glyph_outlines(font, glyphs, outlines, area, state, watch, &mut seen);
        if shared {
            self.fs_seen = seen;
        } else if let Some(text) = self.text.as_mut() {
            text.watched = 0;
        }
        result
    }

    /// Глифы показа по одному ([`Device::compose_outlines`] по стандарту); `seen` — глифы
    /// сверки перекрытий, их байты — в `Text::watched`.
    #[allow(clippy::too_many_arguments)]
    fn compose_glyph_outlines(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        outlines: &Outlines,
        area: &Area,
        state: &GState<'_>,
        mut watch: Watch,
        seen: &mut std::collections::VecDeque<Seen>,
    ) -> Result<(), Error> {
        for glyph in glyphs {
            if let Some(compose) = self.compose.as_mut() {
                compose.next_glyph();
            }
            let Some(path) = self.outline_path(font, glyph)? else {
                continue;
            };
            let (fill, fill_double, stroke, stroke_double) =
                self.outline_parts(path, outlines, area, state)?;
            if watch != Watch::Off {
                // The part a tiling cell paints: the stroke's area of this paint, or the
                // fill's area of the open group (brief S1-85, R4).
                let (want, own_fill) = (self.fs_want.clone(), self.fs_stroking_fill());
                let stroke_seen = want
                    .as_ref()
                    .filter(|_| stroke.is_empty())
                    .unwrap_or(&stroke);
                let fill_seen = own_fill
                    .as_ref()
                    .filter(|_| fill.is_empty())
                    .unwrap_or(&fill);
                self.watch_glyph(watch, seen, fill_seen, stroke_seen)?;
                if self.text_glyphs_noted() {
                    watch = Watch::Off;
                    seen.clear();
                    if let Some(text) = self.text.as_mut() {
                        text.watched = 0;
                    }
                }
            }
            self.compose_outline(outlines, fill, stroke, fill_double, stroke_double, state)?;
        }
        Ok(())
    }

    /// Заливка (режимы 2, 6) и обводка пути глифа или показа `path` до нанесения: множества
    /// и пиксели, закрашенные растром дважды. Обводка без покраски — только проход памяти
    /// распознавателя.
    fn outline_parts(
        &mut self,
        path: Path,
        outlines: &Outlines,
        area: &Area,
        state: &GState<'_>,
    ) -> Result<(Runs, u64, Runs, u64), Error> {
        let (fill, fill_double) = match &outlines.fill {
            _ if outlines.fill_shading.is_some() => {
                let op = super::compose::Op::Fill;
                let variant = super::compose::text_variant(state, op);
                let runs = self.outline_runs(&path, area, state, variant)?;
                (runs, std::mem::take(&mut self.double))
            }
            Some((ink, _)) => {
                self.ink.clone_from(ink);
                let op = if outlines.both {
                    super::compose::Op::FillOfB
                } else {
                    super::compose::Op::Fill
                };
                let variant = self.glyph_variant(state, op);
                let runs = self.outline_runs(&path, area, state, variant)?;
                (runs, std::mem::take(&mut self.double))
            }
            None => (Runs::default(), 0),
        };
        let (stroke, stroke_double) = match &outlines.stroke {
            _ if outlines.stroke_shading.is_some() => {
                let raster = path.with_pen(outlines.pen_matrix);
                let runs = self.glyph_stroke_area(&raster, state, &outlines.pen, outlines.both)?;
                (runs, std::mem::take(&mut self.double))
            }
            Some((ink, true, _)) => {
                self.ink.clone_from(ink);
                let raster = path.with_pen(outlines.pen_matrix);
                let runs = self.glyph_stroke_area(&raster, state, &outlines.pen, outlines.both)?;
                (runs, std::mem::take(&mut self.double))
            }
            Some((_, false, _)) => {
                let raster = path.with_pen(outlines.pen_matrix);
                self.stroke_raster(&raster, state, false, Some(&outlines.pen))?;
                (Runs::default(), 0)
            }
            None => (Runs::default(), 0),
        };
        Ok((fill, fill_double, stroke, stroke_double))
    }

    /// Путь всего показа в точном начале (charpath, §11.1) — режим gs под компоновщиком
    /// (`research/27` §17.11 п. 4). Сегменты и оценка памяти пути сверяются с пределами по
    /// ходу, до записи (как у текстовой обтравки). Глиф с отказом шрифта не входит; пустой
    /// путь — `None`; иначе путь и оценка его байтов.
    fn show_path(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[Glyph],
    ) -> Result<Option<(Path, u64)>, Error> {
        let limits = self.raster_limits();
        let (now, page_memory) = (self.memory_now(), self.limits.memory);
        let (mut segments_total, mut moves_total, mut bytes): (u64, u64, u64) = (0, 0, 0);
        let mut path = Path::new(DEVICE);
        let offset = self.offset();
        for glyph in glyphs {
            let Some(text) = self.text.as_mut() else {
                return Ok(None);
            };
            let Some(gs) = glyph.gs else {
                text.refuse(font, Refusal::Later("glyph position is unknown: no width"))?;
                continue;
            };
            let gs = shifted(gs, offset);
            let segments = match text
                .fonts
                .charpath(font, glyph.code, gs.matrix, text.res, gs.origin)
            {
                Ok(segments) => segments,
                Err(refusal) => {
                    text.refuse(font, refusal)?;
                    continue;
                }
            };
            segments_total = segments_total.saturating_add(segments.len() as u64);
            if segments_total > limits.edges as u64 {
                return Err(Error::Limit {
                    what: "edges",
                    need: segments_total,
                    limit: limits.edges as u64,
                });
            }
            let moves = segments.iter().filter(|s| matches!(s, Seg::Move(_)));
            moves_total = moves_total.saturating_add(moves.count() as u64);
            bytes = segments_total
                .saturating_mul(CLIP_SEGMENT)
                .saturating_add(moves_total.saturating_mul(CLIP_MOVE));
            if bytes > limits.memory {
                return Err(Error::Limit {
                    what: "memory",
                    need: now.saturating_add(bytes),
                    limit: page_memory,
                });
            }
            device_path(&segments, [0, 0], &mut path);
        }
        Ok((!path.is_empty()).then_some((path, bytes)))
    }

    /// Путь показа в `bytes` байт держится до конца растра: в память страницы (пик — в
    /// `spent.memory`), сверх предела — `Limit` (ревью безопасности f2d1bce6).
    fn hold_path(&mut self, bytes: u64) -> Result<(), Error> {
        let now = self.memory_now();
        let total = now.saturating_add(bytes);
        if total > self.limits.memory {
            self.spent.memory = self.spent.memory.max(now);
            return Err(Error::Limit {
                what: "memory",
                need: total,
                limit: self.limits.memory,
            });
        }
        self.spent.memory = self.spent.memory.max(total);
        if let Some(text) = self.text.as_mut() {
            text.held = bytes;
        }
        Ok(())
    }

    /// Объект глифа (или показа в режиме gs): обводка — [`Device::compose_stroke`],
    /// режимы 2 и 6 — [`Device::compose_fill_stroke`] с рамкой нарисованного.
    fn compose_outline(
        &mut self,
        outlines: &Outlines,
        fill: Runs,
        stroke: Runs,
        fill_double: u64,
        stroke_double: u64,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        // The late stroke of an open implicit group (brief S1-85, R3): its inner look.
        if !outlines.both
            && let Some(look) = self.fs_stroking().map(|g| g.stroke.clone())
        {
            self.fs_stroke_part(&stroke)?;
            if outlines.stroke_shading.is_some() {
                let inner = look.part_state(state, true);
                return self.compose_shaded_outline(outlines, fill, stroke, fill_double, &inner);
            }
            let Some((ink, true, _)) = &outlines.stroke else {
                return Ok(());
            };
            self.ink.clone_from(ink);
            self.double = stroke_double;
            return self.compose_look(&stroke, &look);
        }
        if outlines.fill_shading.is_some() || outlines.stroke_shading.is_some() {
            if outlines.both && super::compose::fill_stroke_grouped(state) {
                return self.compose_shaded_outline_grouped(
                    outlines,
                    fill,
                    stroke,
                    fill_double,
                    stroke_double,
                    state,
                );
            }
            return self.compose_shaded_outline(outlines, fill, stroke, fill_double, state);
        }
        if !outlines.both {
            let Some((ink, true, _)) = &outlines.stroke else {
                return Ok(());
            };
            self.ink.clone_from(ink);
            self.double = stroke_double;
            return self.compose_stroke(&stroke, state);
        }
        if fill.is_empty() && stroke.is_empty() {
            return Ok(());
        }
        if !stroke.is_empty() {
            self.text_overprint_group(state);
        }
        let frame = super::compose::drawn_frame(&fill, &stroke);
        let part = |runs: Runs, ink: Option<&(ifpdf_color::Ink, bool)>, look, double| {
            super::compose::Part {
                runs,
                ink: ink.map(|(ink, _)| ink.clone()).unwrap_or_default(),
                opm1: ink.is_some_and(|(_, opm1)| *opm1),
                look,
                double,
            }
        };
        let stroke_ink = match &outlines.stroke {
            Some((ink, true, opm1)) => Some((ink.clone(), *opm1)),
            _ => None,
        };
        let fill_part = part(fill, outlines.fill.as_ref(), Look::of(state), fill_double);
        let stroke_part = part(
            stroke,
            stroke_ink.as_ref(),
            Look::stroke(state),
            stroke_double,
        );
        self.compose_fill_stroke(fill_part, stroke_part, state, frame)
    }

    /// Text `Tr` 2, 6 with a shading pattern in the fill and/or the stroke under
    /// transparency (brief S1-85, R1, R2, R4): the implicit group of the solid glyph (of the
    /// show in gs mode), its kind, mask rule and records, with the frame of what is drawn; a
    /// pattern part is the single object of its pattern on the part's area, painted with
    /// the part's inner look ([`Look::part_state`]).
    fn compose_shaded_outline_grouped(
        &mut self,
        outlines: &Outlines,
        fill: Runs,
        stroke: Runs,
        fill_double: u64,
        stroke_double: u64,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if fill.is_empty() && stroke.is_empty() {
            return Ok(());
        }
        if !stroke.is_empty() {
            self.text_overprint_group(state);
        }
        let frame = super::compose::drawn_frame(&fill, &stroke);
        let fill_ink = match (&outlines.fill_shading, &outlines.fill) {
            (None, Some((ink, opm1))) => Some((ink.clone(), *opm1, fill_double)),
            _ => None,
        };
        let stroke_ink = match (&outlines.stroke_shading, &outlines.stroke) {
            (None, Some((ink, true, opm1))) => Some((ink.clone(), *opm1, stroke_double)),
            _ => None,
        };
        let part = |runs: Runs, ink: Option<(ifpdf_color::Ink, bool, u64)>, look| {
            let (ink, opm1, double) = ink.unwrap_or_default();
            super::compose::Part {
                runs,
                ink,
                opm1,
                look,
                double,
            }
        };
        let fill_part = part(fill, fill_ink, Look::of(state));
        let stroke_part = part(stroke, stroke_ink, Look::stroke(state));
        let mut paint = |dev: &mut Self, part: &mut super::compose::Part, look: &Look, stroke| {
            let shaded = if stroke {
                &outlines.stroke_shading
            } else {
                &outlines.fill_shading
            };
            let Some((pattern, layout)) = shaded else {
                return dev.compose_part(part, look);
            };
            let inner = look.part_state(state, stroke);
            let runs = std::mem::take(&mut part.runs);
            dev.shade_runs(runs, &inner, pattern, stroke, *layout)
        };
        self.compose_fill_stroke_by(fill_part, stroke_part, state, frame, &mut paint)
    }

    /// A glyph (or show) object with a shading pattern in the fill or the stroke (brief S1-73
    /// П2, Т4, Т5): modes 1, 5 — the stroke by the shading object; 2, 6 without the implicit
    /// group (§11.7.4.4; with it — [`Device::compose_shaded_outline_grouped`]) — the fill
    /// object (solid colour or shading), then the stroke.
    fn compose_shaded_outline(
        &mut self,
        outlines: &Outlines,
        fill: Runs,
        stroke: Runs,
        fill_double: u64,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if outlines.both {
            match (&outlines.fill_shading, &outlines.fill) {
                (Some((pattern, layout)), _) => {
                    self.shade_runs(fill, state, pattern, false, *layout)?
                }
                (None, Some((ink, _))) if !fill.is_empty() => {
                    self.ink.clone_from(ink);
                    self.double = fill_double;
                    self.compose_look(&fill, &Look::of(state))?;
                }
                _ => {}
            }
        }
        match (&outlines.stroke_shading, &outlines.stroke) {
            (Some((pattern, layout)), _) => self.shade_runs(stroke, state, pattern, true, *layout),
            (None, Some((ink, true, _))) if !stroke.is_empty() => {
                self.ink.clone_from(ink);
                self.compose_look(&stroke, &Look::stroke(state))
            }
            _ => Ok(()),
        }
    }

    /// Область `runs` красит узор-шейдинг (`stroke` — обводка) с рамкой раскладки `layout`.
    fn shade_runs(
        &mut self,
        runs: Runs,
        state: &GState<'_>,
        pattern: &ifpdf_content::PatternRef<'_>,
        stroke: bool,
        layout: Option<PixelRect>,
    ) -> Result<(), Error> {
        match layout {
            Some(layout) => {
                crate::shading::pattern_area_laid(self, runs, state, pattern, stroke, layout)
            }
            None => crate::shading::pattern_area(self, runs, state, pattern, stroke),
        }
    }

    /// Рамка раскладки `R` узора-шейдинга показа (бриф S1-73 П2, замер «П2, шаг 1»):
    /// объединение рамок области заливки глифов (`pen` — `None`) или их обводки; пусто —
    /// нулевая рамка.
    fn show_layout(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        area: &Area,
        state: &GState<'_>,
        pen: Option<([f32; 6], &super::stroke::Pen)>,
    ) -> Result<PixelRect, Error> {
        let mut layout: Option<PixelRect> = None;
        for glyph in glyphs {
            let Some(path) = self.outline_path(font, glyph)? else {
                continue;
            };
            let runs = match pen {
                None => self.outline_runs(&path, area, state, ifpdf_raster::Variant::Opaque)?,
                Some((matrix, pen)) => {
                    self.far |= path.beyond_fixed();
                    let raster = path.with_pen(matrix);
                    self.glyph_stroke_region(&raster, state, pen)?
                }
            };
            if let Some(b) = runs.bounds() {
                layout = Some(layout.map_or(b, |r| union_rect(&r, &b)));
            }
        }
        Ok(layout.unwrap_or(PixelRect {
            x0: 0,
            y0: 0,
            x1: 0,
            y1: 0,
        }))
    }

    /// Какое перекрытие глифов показа даёт итог, иной, чем у gs (показ — один объект, его
    /// обводка поверх заливок): повторное нанесение меняет итог вне выбивающей группы — любое
    /// (ISO 32000-1 §9.3.8: при `TK` false глифы составляются друг с другом); иначе при
    /// разной краске заливки и обводки (режимы 2, 6) — заливка глифа поверх обводки
    /// предыдущего (§9.3.6). Под мягкой маской — своя проверка (`text_overlap`).
    fn text_glyphs_may_differ(&self, outlines: &Outlines, state: &GState<'_>) -> Watch {
        if state.soft_mask.is_some() {
            return Watch::Off;
        }
        let Some(compose) = self.compose.as_ref() else {
            return Watch::Off;
        };
        let stroke =
            matches!(outlines.stroke, Some((_, true, _))) || outlines.stroke_shading.is_some();
        let fill = outlines.fill.is_some() || outlines.fill_shading.is_some();
        if super::compose::text_repeat_changes(state, fill, stroke) && !compose.top_knockout() {
            return Watch::Any;
        }
        if let (Some((fill_ink, _)), Some((stroke_ink, true, _))) =
            (&outlines.fill, &outlines.stroke)
        {
            let same = fill_ink == stroke_ink
                && state.alpha.fill.to_bits() == state.alpha.stroke.to_bits()
                && state.overprint.fill == state.overprint.stroke;
            if !same {
                return Watch::FillOverStroke;
            }
        }
        // Узор-шейдинг в заливке или обводке — краски разные (Т2).
        let shaded = outlines.fill_shading.is_some() || outlines.stroke_shading.is_some();
        if shaded && outlines.both && fill && stroke {
            return Watch::FillOverStroke;
        }
        Watch::Off
    }

    /// Перекрывает ли глиф (заливка `fill` и обводка `stroke`) предыдущие глифы показа
    /// (последние [`OVERLAP_GLYPHS`]) так, как велит `watch`: да — запись
    /// `pdf.by_standard` ([`Device::text_glyphs_differ`]). Пересечения — в работе
    /// страницы до них, копии глифа — в памяти до выделения (ревью диффа шага 5г, п. 1).
    fn watch_glyph(
        &mut self,
        watch: Watch,
        seen: &mut std::collections::VecDeque<Seen>,
        fill: &Runs,
        stroke: &Runs,
    ) -> Result<(), Error> {
        let bounds = match (fill.bounds(), stroke.bounds()) {
            (Some(a), Some(b)) => union_rect(&a, &b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => return Ok(()),
        };
        let own = (fill.spans() + stroke.spans()) as u64 + rect_rows(&bounds);
        let work: u64 = seen
            .iter()
            .filter(|before| !before.bounds.intersect(&bounds).is_empty())
            .map(|before| {
                let theirs = (before.fill.spans() + before.stroke.spans()) as u64
                    + rect_rows(&before.bounds);
                2 * (own + theirs)
            })
            .fold(0, u64::saturating_add);
        self.spent.work = self.spent.work.saturating_add(work);
        if self.spent.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
        }
        let meets =
            |a: &Runs, b: &Runs| !a.is_empty() && !b.is_empty() && !a.intersect(b).is_empty();
        let hit = seen.iter().any(|before| {
            if before.bounds.intersect(&bounds).is_empty() {
                return false;
            }
            match watch {
                Watch::Any => {
                    meets(&before.fill, fill)
                        || meets(&before.fill, stroke)
                        || meets(&before.stroke, fill)
                        || meets(&before.stroke, stroke)
                }
                // Заливка поверх обводки предыдущего, не накрытая своей обводкой.
                _ => {
                    let under = before.stroke.intersect(fill);
                    under.count() > under.intersect(stroke).count()
                }
            }
        });
        if hit {
            self.text_glyphs_differ();
            if self.text_glyphs_noted() {
                return Ok(());
            }
        }
        let freed = if seen.len() == OVERLAP_GLYPHS {
            seen.pop_front().map_or(0, |gone| gone.bytes)
        } else {
            0
        };
        if let Some(text) = self.text.as_mut() {
            text.watched = text.watched.saturating_sub(freed);
        }
        let bytes = fill.memory().saturating_add(stroke.memory());
        let now = self.memory_now();
        let total = now.saturating_add(bytes);
        if total > self.limits.memory {
            self.spent.memory = self.spent.memory.max(now);
            return Err(Error::Limit {
                what: "memory",
                need: total,
                limit: self.limits.memory,
            });
        }
        self.spent.memory = self.spent.memory.max(total);
        if let Some(text) = self.text.as_mut() {
            text.watched = text.watched.saturating_add(bytes);
        }
        seen.push_back(Seen {
            bounds,
            fill: fill.clone(),
            stroke: stroke.clone(),
            bytes,
        });
        Ok(())
    }

    /// Обводка пути глифа пером `pen` (матрица `matrix`) значениями `ink`; итог — рамка
    /// закрашенного.
    fn stroke_outline(
        &mut self,
        path: Path,
        matrix: [f32; 6],
        pen: &super::stroke::Pen,
        ink: &(ifpdf_color::Ink, Vec<bool>, bool),
        state: &GState<'_>,
    ) -> Result<Option<PixelRect>, Error> {
        self.ink.clone_from(&ink.0);
        self.mask.clone_from(&ink.1);
        self.far |= path.beyond_fixed();
        let raster = path.with_pen(matrix);
        self.stroke_raster(&raster, state, ink.2, Some(pen))
    }

    /// Заливка пути устройства правилом ненулевого числа оборотов внутри `area`.
    fn fill_device(
        &mut self,
        path: &Path,
        coverage: Coverage,
        flatness: f64,
        area: &Area,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if path.is_empty() {
            return Ok(());
        }
        self.far |= path.beyond_fixed();
        let limits = self.raster_limits();
        let composed = self.composing() && !self.glyph_collecting();
        let fill = Fill {
            rule: Rule::NonZero,
            coverage,
            variant: if composed {
                self.glyph_variant(state, super::compose::Op::Fill)
            } else {
                ifpdf_raster::Variant::Opaque
            },
            flatness,
            clip: area,
            frame: &self.frame,
            limits: &limits,
        };
        let (runs, work) = ifpdf_raster::fill(path, &fill).map_err(|e| self.raster_error(e))?;
        self.account(&work)?;
        self.double = if composed { work.double } else { 0 };
        self.put_text_runs(&runs, state)
    }

    /// Покраска множества глифов. В компоновщике глиф — объект, как заливка (бриф S1-20,
    /// шаг 5; `research/27` §10); иначе — общий [`super::Painter`] устройства: предел
    /// пикселей, плоскости, снятие «плавного цвета» (бриф S1-17, Р14; сведение S1-24).
    fn put_text_runs(&mut self, runs: &Runs, state: &GState<'_>) -> Result<(), Error> {
        // Заливка текста узором-плиткой (бриф S1-49, посадка 3): область — в сбор.
        if self.tiling_collecting() {
            return self.tiling_part(runs.clone());
        }
        if self.composing() {
            return self.compose_marks(runs.clone(), state);
        }
        self.put_runs(runs)
    }

    /// Область текстовой обтравки (§11.1): объединение путей глифов в точном начале,
    /// ненулевое правило, покрытие «центр», внутри `parent`. Без глифов (неявный `ET` при
    /// смене `Tr`, как gs) — обрезано всё; глифы без контура — обтравки нет (ISO 32000-1
    /// §9.3.6), а у неявного `ET` (`implicit`, битый вход) — обрезано всё, как gs (ревью
    /// диффа шага 4, Н10); глиф с отказом шрифта — обрезано всё (Р11: под обтравкой с
    /// пропущенным глифом не рисуется ничего).
    pub(super) fn text_clip_area(
        &mut self,
        parent: &Area,
        glyphs: &[(Arc<Font>, Glyph)],
        flatness: f64,
        implicit: bool,
    ) -> Result<Area, Error> {
        let empty = Area::Runs(Runs::default());
        if glyphs.is_empty() || self.text.is_none() {
            if self.text.is_none() {
                self.unexpected.insert(Feature::TextClip);
            }
            return Ok(empty);
        }
        // Путь копится до растра: его сегменты и оценка памяти сверяются с пределами
        // одной области (`edges`, остаток `memory`) по ходу, до записи в путь (Н1).
        // Сегмент — не меньше ребра после спрямления, так что предел `edges` растра
        // наступил бы и сам, но после выделения всего пути.
        let limits = self.raster_limits();
        let (now, page_memory) = (self.memory_now(), self.limits.memory);
        let (mut segments_total, mut moves_total): (u64, u64) = (0, 0);
        let mut path = Path::new(DEVICE);
        let mut refused = false;
        let offset = self.offset();
        for (font, glyph) in glyphs {
            let Some(text) = self.text.as_mut() else {
                return Ok(empty);
            };
            if !text.ready(font)? {
                refused = true;
                continue;
            }
            text.codes(font, std::iter::once(glyph))?;
            let Some(gs) = glyph.gs else {
                text.refuse(font, Refusal::Later("glyph position is unknown: no width"))?;
                refused = true;
                continue;
            };
            let gs = shifted(gs, offset);
            match text
                .fonts
                .charpath(font, glyph.code, gs.matrix, text.res, gs.origin)
            {
                Ok(segments) => {
                    segments_total = segments_total.saturating_add(segments.len() as u64);
                    if segments_total > limits.edges as u64 {
                        return Err(Error::Limit {
                            what: "edges",
                            need: segments_total,
                            limit: limits.edges as u64,
                        });
                    }
                    let moves = segments.iter().filter(|s| matches!(s, Seg::Move(_)));
                    moves_total = moves_total.saturating_add(moves.count() as u64);
                    let bytes = segments_total
                        .saturating_mul(CLIP_SEGMENT)
                        .saturating_add(moves_total.saturating_mul(CLIP_MOVE));
                    if bytes > limits.memory {
                        return Err(Error::Limit {
                            what: "memory",
                            need: now.saturating_add(bytes),
                            limit: page_memory,
                        });
                    }
                    device_path(&segments, [0, 0], &mut path);
                }
                Err(refusal) => {
                    text.refuse(font, refusal)?;
                    refused = true;
                }
            }
        }
        if refused {
            return Ok(empty);
        }
        if path.is_empty() {
            // Глифы без контура (пробелы): ISO 32000-1 §9.3.6 — «no clipping shall
            // occur»; gs обтравливает всё (`research/25` §11.1), стандарт сильнее gs.
            // Неявный `ET` при смене `Tr` — битый вход: как gs.
            if implicit {
                return Ok(empty);
            }
            if let Some(text) = self.text.as_mut() {
                // Тот же текст, что у обтравки без глифов чтения: повторы сливает
                // `render`.
                text.by_standard(ifpdf_content::CLIP_NO_GLYPHS);
            }
            return Ok(parent.clone());
        }
        self.far |= path.beyond_fixed();
        let limits = self.raster_limits();
        let result = clip_with(
            parent,
            &path,
            Rule::NonZero,
            Coverage::Center,
            flatness,
            &self.frame,
            &limits,
        )
        .map_err(|e| self.raster_error(e))?;
        match result {
            Some((area, work)) => {
                self.account(&work)?;
                Ok(area)
            }
            None => Ok(empty),
        }
    }

    /// Вход в глиф Type 3 (§14, §11.3): в режиме 3 — пропуск. Запись глифа ставится и
    /// при пропуске: `leave` приходит всегда.
    pub(super) fn enter_glyph(&mut self, render: u8) -> bool {
        if let Some(compose) = self.compose.as_mut() {
            compose.next_glyph();
        }
        let origin = self
            .text
            .as_mut()
            .and_then(|text| text.pending.take())
            .flatten()
            .map(|o| (integral(o), [o[0] as f64 / 256.0, o[1] as f64 / 256.0]));
        if let Some(text) = self.text.as_mut() {
            text.frames.push(Type3Frame {
                origin,
                cut: None,
                collect: None,
                cached: false,
            });
        }
        render != 3
    }

    /// Конец глифа Type 3: накопленные заливки глифа с кэшем — одним объектом (во
    /// внешний глиф с кэшем, если он копит, — его частью).
    pub(super) fn leave_glyph(&mut self) -> Result<(), Error> {
        let Some(frame) = self.text.as_mut().and_then(|text| text.frames.pop()) else {
            return Ok(());
        };
        let finish = self.finish_glyph(frame);
        if let Some(compose) = self.compose.as_mut() {
            compose.next_glyph();
        }
        finish
    }

    /// Накопленные заливки глифа с кэшем — одним объектом.
    fn finish_glyph(&mut self, frame: Type3Frame) -> Result<(), Error> {
        let Some(Collect {
            parts,
            look: Some(look),
            ..
        }) = frame.collect
        else {
            return Ok(());
        };
        let runs = self.union_counted(&parts)?;
        if runs.is_empty() {
            return Ok(());
        }
        if self.collecting().is_some() {
            self.collect_add(runs)?;
            if let Some(outer) = self.collecting() {
                outer.look.get_or_insert(look);
            }
            return Ok(());
        }
        self.compose_look(&runs, &look)
    }

    /// Часть в объединение глифа с кэшем; через [`MERGE_PARTS`] частей — слияние.
    fn collect_add(&mut self, runs: Runs) -> Result<(), Error> {
        let Some(full) = self.collecting().and_then(|c| c.add(runs)) else {
            return Ok(());
        };
        let merged = self.union_counted(&full)?;
        if let Some(collect) = self.collecting() {
            collect.parts.push(merged);
        }
        Ok(())
    }

    /// [`union`] со счётом (ревью безопасности 9bb13c1c): обход битмапа общей рамки — в
    /// работу страницы, его байты — в память, проверка пределов до выделения. Рамка у
    /// глифа с кэшем ограничена рамкой кэша (`would_cache`), так что цена — порядка
    /// растра глифа.
    pub(super) fn union_counted(&mut self, parts: &[Runs]) -> Result<Runs, Error> {
        if let [only] = parts {
            return Ok(only.clone());
        }
        let (work, bytes) = union_cost(parts);
        let memory = self.memory_now().saturating_add(bytes);
        if memory > self.limits.memory {
            return Err(Error::Limit {
                what: "memory",
                need: memory,
                limit: self.limits.memory,
            });
        }
        self.spent.work = self.spent.work.saturating_add(work);
        if self.spent.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
        }
        self.spent.memory = self.spent.memory.max(memory);
        Ok(union(parts))
    }

    /// Глиф Type 3 с кэшем, который копит заливки (компоновщик), — на уровне стека
    /// своего `d1`.
    fn collecting(&mut self) -> Option<&mut Collect> {
        let depth = self.compose.as_ref().map_or(0, |c| c.stack_depth());
        self.text
            .as_mut()
            .and_then(|text| text.frames.last_mut())
            .and_then(|frame| frame.collect.as_mut())
            .filter(|collect| collect.depth == depth)
    }

    /// Внутри глифа `d1` в кэше (самый внутренний глиф Type 3).
    pub(crate) fn in_cached_glyph(&self) -> bool {
        self.text
            .as_ref()
            .and_then(|text| text.frames.last())
            .is_some_and(|frame| frame.cached)
    }

    /// Внутри глифа Type 3.
    pub(crate) fn in_glyph(&self) -> bool {
        self.text
            .as_ref()
            .is_some_and(|text| !text.frames.is_empty())
    }

    /// Глиф Type 3 с кэшем копит заливки (компоновщик) на текущем уровне стека.
    pub(crate) fn glyph_collecting(&self) -> bool {
        let depth = self.compose.as_ref().map_or(0, |c| c.stack_depth());
        self.text
            .as_ref()
            .and_then(|text| text.frames.last())
            .and_then(|frame| frame.collect.as_ref())
            .is_some_and(|collect| collect.depth == depth)
    }

    /// Заливка в компоновщике: в глифе Type 3 с кэшем — в его объединение, иначе — объект.
    pub(crate) fn compose_marks(&mut self, runs: Runs, state: &GState<'_>) -> Result<(), Error> {
        if self.glyph_collecting() {
            // Кэш глифа — маска без прозрачности: дважды закрашенных нет.
            self.double = 0;
        }
        if let Some(collect) = self.collecting() {
            if !runs.is_empty() {
                if collect.look.is_none() {
                    collect.look = Some(Look::of(state));
                }
                self.collect_add(runs)?;
            }
            return Ok(());
        }
        self.compose_fill(&runs, state)
    }

    /// `d1` в глифе Type 3 (§14): рамка кэша относительно целого начала — сдвиг
    /// ⌈−min⌉ + 1, размер trunc(max − min) + 3; кэш отказал (§9) — обтравка рамкой
    /// `d1` в неокруглённом начале (не замерено: семейство Т).
    pub(super) fn glyph_d1(
        &mut self,
        operands: &[ifpdf_model::Object],
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let numbers: Vec<f64> = operands.iter().filter_map(number).collect();
        let [_, _, llx, lly, urx, ury] = numbers[..] else {
            return Ok(());
        };
        let res = match &self.text {
            Some(text) => text.res,
            None => return Ok(()),
        };
        let Some(Some(([ox, oy], exact))) = self
            .text
            .as_ref()
            .and_then(|t| t.frames.last())
            .map(|f| f.origin)
        else {
            return Ok(());
        };
        // Рамка `d1` относительно целого начала: линейная часть матрицы глифа цепочки gs
        // (`f32`), углы — в фикс. 24.8 с усечением к нулю (замер §19-120 при 72–600 dpi и
        // §19-127 при 150, 300: 300 × 0,040000003 = 12,0000008 даёт 12, 300 × 0,5833333 =
        // 174,99999 даёт 174).
        let m = state.ctm.gs.map(f64::from);
        let fixed = |v: f64| (v * 256.0).trunc() / 256.0;
        let corners = [[llx, lly], [llx, ury], [urx, lly], [urx, ury]];
        let rel = corners.map(|[x, y]| [fixed(m[0] * x + m[2] * y), fixed(m[1] * x + m[3] * y)]);
        let extent = |axis: fn(&[f64; 2]) -> f64| {
            let lo = rel.iter().map(axis).fold(f64::INFINITY, f64::min);
            let hi = rel.iter().map(axis).fold(f64::NEG_INFINITY, f64::max);
            (lo, hi)
        };
        let ((x_lo, x_hi), (y_lo, y_hi)) = (extent(|p| p[0]), extent(|p| p[1]));
        if ![x_lo, x_hi, y_lo, y_hi].iter().all(|v| v.is_finite()) {
            return Ok(());
        }
        let cdim = [x_hi - x_lo, y_hi - y_lo];
        // Рамка кэша: сдвиг ⌈−min⌉ + 1, размер trunc(max − min) + 3 (§14).
        let shift = [(-x_lo).ceil() + 1.0, (-y_lo).ceil() + 1.0];
        let size = [(x_hi - x_lo).trunc() + 3.0, (y_hi - y_lo).trunc() + 3.0];
        let cut = if ifpdf_font::would_cache(cdim, res) {
            let to = |v: f64| v.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
            let x0 = f64::from(ox) - shift[0];
            let y0 = f64::from(oy) - shift[1];
            Area::Rect(PixelRect {
                x0: to(x0),
                y0: to(y0),
                x1: to(x0 + size[0]),
                y1: to(y0 + size[1]),
            })
        } else {
            // Кэш отказал (§9): обтравка «любой частью» прямоугольником от угла рамки `d1`
            // в неокруглённом начале размером рамки кэша, без сдвига (замер §19-127 при
            // 600 dpi — одна точка, семейство Т).
            let x0 = exact[0] + x_lo;
            let y0 = exact[1] + y_lo;
            let mut path = Path::new(DEVICE);
            path.rect(x0, y0, size[0], size[1]);
            let base = Arc::clone(&self.base);
            let limits = self.raster_limits();
            match clip(
                &base,
                &path,
                Rule::NonZero,
                state.flatness,
                &self.frame,
                &limits,
            )
            .map_err(|e| self.raster_error(e))?
            {
                Some((area, work)) => {
                    self.account(&work)?;
                    area
                }
                None => return Ok(()),
            }
        };
        let cached = ifpdf_font::would_cache(cdim, res);
        let collect = self.composing() && cached;
        let depth = self.compose.as_ref().map_or(0, |c| c.stack_depth());
        if let Some(frame) = self.text.as_mut().and_then(|t| t.frames.last_mut()) {
            frame.cut = Some(Arc::new(cut));
            frame.cached = cached;
            if collect {
                frame.collect = Some(Collect {
                    depth,
                    ..Collect::default()
                });
            }
        }
        Ok(())
    }

    /// Область рисования внутри глифов Type 3: обрезка рамками кэша всех открытых
    /// глифов (вложенный рисуется в кэш внешнего). Заливки, глифы и изображения (Н3).
    pub(crate) fn glyph_cut(&self, area: Arc<Area>) -> Arc<Area> {
        let Some(text) = &self.text else {
            return area;
        };
        let mut area = area;
        for frame in &text.frames {
            if let Some(cut) = &frame.cut {
                area = Arc::new(meet(&area, cut));
            }
        }
        area
    }
}

/// A bound in pixels of how far the stroke of the glyphs `glyphs` reaches beyond their
/// outlines (brief S1-85, R1: the frame of a group opened before the stroke's area exists):
/// half the pen through its matrix, times the miter limit (at least 2), plus 2 pixels.
fn pen_reach(state: &GState<'_>, glyphs: &[Glyph], gs: bool) -> u32 {
    let Some(show) = glyphs.iter().find_map(|g| g.gs).map(|g| g.matrix) else {
        return u32::MAX;
    };
    let (m, pen) = text_pen(state, show, gs);
    let scale = m[..4]
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum::<f64>()
        .sqrt();
    let k = if state.line.join == 0 {
        state.line.miter.max(2.0)
    } else {
        2.0
    };
    let reach = f64::from(pen.width) / 2.0 * scale * k + 2.0;
    if reach.is_finite() && reach < f64::from(u32::MAX) {
        reach.ceil() as u32
    } else {
        u32::MAX
    }
}

/// Перо пути глифа (`research/25` §11.1; ISO 32000-1 §9.3.6; бриф S1-18, шаг 5):
/// матрица пера и толщина с пунктиром.
///
/// gs: матрица пера — Trm × CTM (`show`), полутолщина h' = |Trm⁻¹·(hw, 0)|, пунктир — в
/// пространстве текста (замер шага 5: `[0.06 0.06] 0 d` при 150 pt — штрихи по 9 pt,
/// `[6 6]` — сплошная). По стандарту параметры линии — в пространстве пользователя. При
/// Trm подобия (поворот, отражение, равный масштаб s) перо gs то же самое, а пунктир
/// пространства пользователя — длины / s в пространстве текста: арифметика gs, правило
/// стандарта. Иначе (`Tz` ≠ 100, неравные или косые Tm) перо gs — эллипс: по стандарту
/// перо — CTM с толщиной состояния. Режим gs — правило gs.
fn text_pen(state: &GState<'_>, show: [f32; 6], gs: bool) -> ([f32; 6], super::stroke::Pen) {
    let text = &state.text;
    let th = text.gs.scale / 100.0;
    let params = ifpdf_content::Matrix {
        exact: [0.0; 6],
        gs: [text.gs.size * th, 0.0, 0.0, text.gs.size, 0.0, text.gs.rise],
    };
    let [a, b, c, d, ..] = params.then(&text.matrix).gs;
    let hw = (state.line.width.abs() / 2.0) as f32;
    let dashed = !state.line.dash.array.is_empty();
    // h' = |Trm⁻¹·(hw, 0)|: обратный перенос вектора (hw, 0) строкой на [a b; c d].
    let (a64, b64, c64, d64) = (f64::from(a), f64::from(b), f64::from(c), f64::from(d));
    let det = a64 * d64 - b64 * c64;
    let h = f64::from(hw);
    let inverse = if det != 0.0 && det.is_finite() {
        let (x, y) = (d64 * h / det, -b64 * h / det);
        (x * x + y * y).sqrt() as f32
    } else {
        0.0
    };
    let similar = (a == d && b == -c) || (a == -d && b == c);
    let gs_pen = super::stroke::Pen {
        width: 2.0 * inverse,
        dash_divisor: 1.0,
        differs: false,
    };
    // Перо gs за пределом f32 (крошечная Trm): правила gs нет — ветка стандарта
    // (ревью диффа шага 5, п. 4).
    let finite = gs_pen.width.is_finite();
    if gs && finite {
        return (show, gs_pen);
    }
    if similar && finite {
        let s = (a64 * a64 + b64 * b64).sqrt();
        let divisor = if dashed && s.is_finite() && s > 0.0 {
            s
        } else {
            1.0
        };
        return (
            show,
            super::stroke::Pen {
                dash_divisor: divisor,
                differs: divisor != 1.0,
                ..gs_pen
            },
        );
    }
    (
        state.ctm.gs,
        super::stroke::Pen {
            width: state.line.width.abs() as f32,
            dash_divisor: 1.0,
            differs: hw > 0.0 || dashed,
        },
    )
}

/// Объединяющая рамка.
/// Строк в рамке (цена прохода по строкам множества).
fn rect_rows(rect: &PixelRect) -> u64 {
    (i64::from(rect.y1) - i64::from(rect.y0)).max(0) as u64
}

fn union_rect(a: &PixelRect, b: &PixelRect) -> PixelRect {
    PixelRect {
        x0: a.x0.min(b.x0),
        y0: a.y0.min(b.y0),
        x1: a.x1.max(b.x1),
        y1: a.y1.max(b.y1),
    }
}

/// Число операнда по чтению gs (`research/21` §1.1).
fn number(object: &ifpdf_model::Object) -> Option<f64> {
    match object {
        ifpdf_model::Object::Int(v) => Some(*v as f64),
        ifpdf_model::Object::Real(v) => Some(f64::from(v.gs().0)),
        _ => None,
    }
}

/// Неудача глифа: отказ шрифта (в список) или ошибка страницы.
enum Fail {
    Refusal(Refusal),
    Error(Error),
}

impl From<Refusal> for Fail {
    fn from(refusal: Refusal) -> Self {
        Fail::Refusal(refusal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §3: (c + 128) >> 8 — округление половины вверх, и у отрицательных.
    #[test]
    fn integral_origin_rounds_half_up() {
        assert_eq!(integral([10 * 256 + 128, 50 * 256 + 127]), [11, 50]);
        assert_eq!(integral([-3 * 256 - 77, -128]), [-3, 0]);
        assert_eq!(integral([i64::MAX, i64::MIN]), [i32::MAX, i32::MIN]);
    }

    /// §8 п. 6: 0,001 · наименьший ненулевой модуль, не больше flatness, < 0,2 — 0.
    #[test]
    fn char_flatness_rule() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
        assert!(near(
            char_flatness([300.0, 0.0, 0.0, -300.0, 5.0, 5.0], 1.0),
            0.3
        ));
        assert!(near(
            char_flatness([1500.0, 0.0, 0.0, -2000.0, 0.0, 0.0], 1.0),
            1.0
        ));
        assert!(near(
            char_flatness([1500.0, 0.0, 0.0, -2000.0, 0.0, 0.0], 0.5),
            0.5
        ));
        assert_eq!(char_flatness([100.0, 0.0, 0.0, -100.0, 0.0, 0.0], 1.0), 0.0);
        assert!(near(
            char_flatness([0.0, 900.0, -400.0, 0.0, 0.0, 0.0], 1.0),
            0.4
        ));
    }
}
