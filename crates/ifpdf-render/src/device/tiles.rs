//! Узоры-плитки на устройстве (бриф S1-49, посадка 3, правила 1, 3, 4, 8). Рисование узором
//! кладёт свою область (путь ∩ обтравка, область обводки) в очередь; интерпретатор, исполняя
//! ячейку, спрашивает число плиток ([`Device::tiles_begin`]) и затем каждую
//! ([`Device::tile_at`]). Решётка — [`crate::tiling`] (осевая M) или точные сдвиги через M
//! (поворот и наклон). Плитка исполняется с базовой областью «область ∩ рамка плитки» и целым
//! сдвигом путей и изображений ([`Device::offset`]); вложенный узор — следующий уровень стека,
//! его рамка — рамка плитки внешнего.

use std::sync::Arc;

use ifpdf_content::{CellTransparency, GState, Matrix, Tile, Tiling};
use ifpdf_model::ObjId;
use ifpdf_raster::{Area, PixelRect, Runs};

use super::Device;
use super::compose::{self, FsGroup, FsSpec, TilesGroup, TilesPaint};
use crate::list::{Periodic, Record, Target};
use crate::tiling::{self, Axis, AxisIn, MAX_LINES, Mode};
use crate::{Bits, Error};

/// Частей области текста или трафарета до слияния (как у объединения глифа с кэшем).
const MERGE: usize = 64;

/// Отрезков трафарета до части области (12 байт каждый).
const SPANS: usize = 1 << 16;

/// Рамка отрезков [y, x0, x1].
fn spans_bounds(spans: &[[i32; 3]]) -> Option<PixelRect> {
    let x0 = spans.iter().map(|&[_, a, _]| a).min()?;
    let x1 = spans.iter().map(|&[_, _, b]| b).max()?;
    let y0 = spans.iter().map(|&[y, _, _]| y).min()?;
    let y1 = spans.iter().map(|&[y, _, _]| y).max()?.checked_add(1)?;
    Some(PixelRect { x0, y0, x1, y1 })
}

/// Область рисования узором-плиткой, ждущая плиток интерпретатора.
pub(super) struct Pending {
    stroke: bool,
    pattern: Option<ObjId>,
    region: Arc<Area>,
    /// Под компоновщиком — параметры состояния рисования (правило 2).
    paint: Option<TilesPaint>,
    /// Область — трафарет (`ImageMask`; запись [`TILING_STENCIL16_ALPHA`]).
    stencil: bool,
    /// A fill under transparency: the implicit group it opens if a late stroke follows
    /// (`Tiling::then_stroke`; brief S1-85, R3), and the fill's area under a mask.
    fs: Option<Box<(FsSpec, Option<Runs>)>>,
}

/// The implicit group of `B`, `b`, `Tr` 2, 6 with a tiling part, open across events (brief
/// S1-85, R3): the fill cell, the late stroke (`late_stroke` of `ifpdf-content`) and the
/// stroke cell paint inside it. The interpreter sends a part's events in this order: the
/// paint, the path operator's own `operator` event, the fill cell (`tiles` with
/// `then_stroke`), the late stroke's paint, the stroke cell. Any other event at the
/// operator's depth of tiling cells (`operator`, `paint`, `tiles`, `enter`, `leave`), the
/// end of the last part's cell, or the end of the page closes it.
pub(crate) struct FsOpen {
    group: FsGroup,
    /// Depth of tiling cells of the operator.
    depth: usize,
    /// The path operator's own `operator` event is still to come.
    own_op: bool,
    /// The late stroke's paint is still to come.
    late: bool,
    /// The paint that opened it runs: its objects paint inside it.
    filling: bool,
    /// The late stroke's paint runs.
    stroking: bool,
    /// Areas of the group queued for their cells, cells not begun.
    cells: usize,
    /// A cell of the group runs its tiles.
    tiles: bool,
    /// The fill's area under a mask, to check with the stroke's against the glyphs of the
    /// show ([`Device::fill_stroke_overlap`]).
    overlap: Option<Runs>,
    /// The fill's area of a late stroke's group: the glyph's fill for the overlap watch of
    /// the show (R4).
    fill: Option<Runs>,
    /// The group under it is a knockout group (the show's `TK` group): the overlap watch of
    /// the solid show (R4).
    knockout: bool,
}

/// Узор, чьи плитки исполняются (стек: узор в ячейке узора).
pub(super) struct Active {
    region: Arc<Area>,
    grid: Grid,
    count: usize,
    /// Сдвиг рамки рисования узором: у узора в ячейке — сдвиг плитки внешнего.
    frame: (i64, i64),
    /// Длина очереди областей при начале: области ячейки, не взятые плитками, снимаются.
    queue: usize,
    /// База и сдвиг до узора — возвращаются после последней плитки.
    base: Arc<Area>,
    offset: (i32, i32),
    /// База и сдвиг плитки из [`Device::tile_at`] — для входа в неё.
    current: Option<(Arc<Area>, (i32, i32))>,
    /// Рамка текущей плитки осевой решётки (и образца) на устройстве — растр ячейки gs
    /// (С3 ревью диффа посадки 3: шейдинг в ячейке строится в нём, а не в области).
    cell: Option<PixelRect>,
    /// Группа правила 2 на всю область (под компоновщиком).
    group: Option<TilesGroup>,
    /// Правило режима gs (запись `tiling_overlap_alpha`, откат `tiling_group_per_tile`):
    /// группа на каждую плитку с этими параметрами; открытая — `tile_group`.
    per_tile: Option<TilesPaint>,
    tile_group: Option<TilesGroup>,
    /// Начальные `ca`, `CA` ячейки (правило режима gs; иначе 1).
    cell_alpha: Option<(f64, f64)>,
    /// Образец ускорения (правило 7): единственная «плитка» — ячейка в рамке плитки.
    probe: Option<Probe>,
    /// Плиток по одной после образца, который не подошёл ([`Device::tiles_again`]).
    again: Option<usize>,
}

/// Образец ячейки (бриф S1-49, посадка 3, правило 7): ячейка исполняется один раз в рамке
/// плитки — [0, `x.clip`) × [0, `y.clip`), сдвиг 0, — её запись идёт в [`Record`], а не в
/// список. Годится — одна команда «периодическая заливка»; нет — плитки по одной.
pub(super) struct Probe {
    /// Число плиток по одной; `None` — сверх остатка `Limits::tiles`.
    fallback: Option<usize>,
    /// Цель записи устройства на время образца.
    saved: Option<Target>,
}

/// Номера по одной оси в порядке рисования.
#[derive(Clone, Copy, Debug)]
struct Line {
    first: i64,
    last: i64,
    ascending: bool,
}

impl Line {
    fn len(&self) -> i64 {
        self.last - self.first + 1
    }

    fn at(&self, n: i64) -> i64 {
        if self.ascending {
            self.first + n
        } else {
            self.last - n
        }
    }
}

/// Столбец неосевой решётки: внешний номер и внутренние в порядке рисования.
#[derive(Clone, Copy, Debug)]
struct Column {
    outer: i64,
    inner: Line,
    /// Номер первой плитки столбца.
    start: usize,
}

/// Столбцы неосевой решётки — по одному, без хранения (С2 ревью диффа посадки 3: список
/// столбцов рос до 2²⁶ × 40 байт вне `Limits::memory`): плитка по номеру — курсором от
/// текущего столбца вперёд (плитки исполняются по порядку), номер меньше начала столбца —
/// с первого столбца.
struct Walk {
    /// Внешние номера [lo, hi]; столбец n — lo + n или hi − n (`outer_rising`).
    lo: i64,
    hi: i64,
    outer_rising: bool,
    inner_rising: bool,
    /// Шаг внешнего и внутреннего номера на устройстве, прямоугольник сдвигов (`free`).
    o: (f64, f64),
    w: (f64, f64),
    q: (f64, f64, f64, f64),
    /// Текущий столбец и номер n следующего за ним.
    current: Option<Column>,
    next: i64,
}

impl Walk {
    /// Пустая решётка.
    fn empty() -> Walk {
        Walk {
            lo: 0,
            hi: -1,
            outer_rising: true,
            inner_rising: true,
            o: (1.0, 0.0),
            w: (0.0, 1.0),
            q: (0.0, 0.0, 0.0, 0.0),
            current: None,
            next: 0,
        }
    }

    /// Столбец n: внешний номер и внутренние; пусто — `Ok(None)`.
    fn column(&self, n: i64) -> Result<Option<(i64, Line)>, Over> {
        let outer = if self.outer_rising {
            self.lo + n
        } else {
            self.hi - n
        };
        Ok(
            inner_range(outer as f64, self.o, self.w, self.q)?.map(|(first, last)| {
                (
                    outer,
                    Line {
                        first,
                        last,
                        ascending: self.inner_rising,
                    },
                )
            }),
        )
    }

    /// Плитка `index`: номера (внешний, внутренний).
    fn at(&mut self, index: usize) -> Option<(i64, i64)> {
        if self.current.is_some_and(|c| index < c.start) {
            self.current = None;
            self.next = 0;
        }
        loop {
            let start = match self.current {
                Some(c) => {
                    let len = usize::try_from(c.inner.len()).ok()?;
                    if index < c.start.checked_add(len)? {
                        let n = i64::try_from(index - c.start).ok()?;
                        return Some((c.outer, c.inner.at(n)));
                    }
                    c.start.checked_add(len)?
                }
                None => 0,
            };
            let found = loop {
                if self.next > self.hi - self.lo {
                    return None;
                }
                let n = self.next;
                self.next += 1;
                if let Some(found) = self.column(n).ok()? {
                    break found;
                }
            };
            self.current = Some(Column {
                outer: found.0,
                inner: found.1,
                start,
            });
        }
    }
}

enum Grid {
    /// Осевая M: по оси x устройства — столбцы, по оси y — плитки в столбце. `swap` —
    /// поворот на 90° (xx = yy = 0): ось x устройства — `YStep` узора, ось y — `XStep`.
    Axial {
        x: Axis,
        y: Axis,
        ks: Line,
        ls: Line,
        swap: bool,
    },
    /// Поворот и наклон: плитка (i, j) — точный сдвиг i·`XStep`, j·`YStep` через M.
    Free {
        matrix: Matrix,
        xstep: f64,
        ystep: f64,
        /// Внешний цикл — по i (`XStep`), иначе по j.
        by_i: bool,
        walk: Walk,
        /// Пикселей рамки ячейки на устройстве (с запасом в пиксель).
        pixels: u64,
    },
}

impl Grid {
    /// Пикселей рамки плитки на устройстве: обтравка плитки у осевой, рамка `BBox` у
    /// неосевой.
    fn tile_pixels(&self) -> u64 {
        match self {
            Grid::Axial { x, y, .. } => u64::try_from(x.clip.max(0))
                .unwrap_or(0)
                .saturating_mul(u64::try_from(y.clip.max(0)).unwrap_or(0)),
            Grid::Free { pixels, .. } => *pixels,
        }
    }
}

/// Запись `pdf.by_standard` вида `tiling_tt1_spacing` (бриф S1-49, посадка 3; флаг отката того
/// же имени).
pub(crate) const TILING_TT1_SPACING: &str = "tiling pattern TilingType 1 or 3 with a BBox that differs from the step by more than 0.5 pixel: by the standard (ISO 32000-1 §8.7.3.1, Table 75: the step is constant and a multiple of a pixel) tiles are placed at round(step) pixels, gs places them at ⌊k·step⌋";

/// Запись `pdf.by_standard` вида `tiling_overlap_alpha` (бриф S1-49, посадка 3; решение
/// координатора В2): ресурсы узора без прозрачности (класс A) или только с `/BM` (класс C);
/// режим наложения рисования не Normal — замер шага 10 (`measurements.md`).
pub(crate) const TILING_OVERLAP_ALPHA: &str = "tiling pattern under transparency, pattern resources without ca, CA and /SMask: by the standard (ISO 32000-2 §11.6.7, §8.7.3.1) all tiles are one implicit group with ca or CA and the painting blend mode, gs composes each tile separately (for resources with /BM, with the ca of the first painting with this pattern)";

/// Запись `pdf.by_standard` вида `tiling_inherit_alpha` (бриф S1-49, посадка 3): в ресурсах
/// узора есть прозрачность (класс B); режим наложения рисования не Normal — замер шага 10
/// (`measurements.md`).
pub(crate) const TILING_INHERIT_ALPHA: &str = "tiling pattern under transparency, ca, CA or /SMask in the pattern resources: by the standard (ISO 32000-2 §11.6.7) a cell starts with ca = CA = 1, tiles are composed with the painting blend mode; gs starts a cell with the ca and CA of the first painting with this pattern and composes tiles in Normal mode";

/// Запись `pdf.by_standard` без правила режима gs (бриф S1-49, посадка 3, шаг 10; решение
/// координатора на шаге 9, п. 2): узор PaintType 2 с прозрачностью в ресурсах (класс B).
/// ISO 32000-2 §11.6.7 (последний абзац) запрета на параметры прозрачности в состоянии
/// ячейки бесцветного узора не ставит; gs 10.08 без компоновщика такую заливку не рисует,
/// под компоновщиком рисует иначе (замер шага 10, `measurements.md`).
pub(crate) const TILING_UNCOLORED_ALPHA: &str = "tiling pattern PaintType 2, ca, CA or /SMask in the pattern resources: by the standard (ISO 32000-2 §11.6.7, §8.7.3.3) a cell of an uncoloured pattern is drawn with this transparency, gs does not draw such a fill or draws it differently (there is no gs mode rule)";

/// Запись `pdf.by_standard` без правила режима gs (бриф S1-49, посадка 3, шаг 10; решение
/// координатора на шаге 9, п. 2): трафарет (`ImageMask`), закрашенный узором-плиткой с
/// прозрачностью в ресурсах (класс B), на 16 битах. Формулы составления (ISO 32000-2 §11.3,
/// §11.6.7) от разрядности не зависят; gs 10.08 на 8 битах (`tiffsep`) им следует, а на 16
/// битах (`psdcmyk16`) даёт иное — |Δ| до 0,5 шкалы (замер шага 10, `measurements.md`).
pub(crate) const TILING_STENCIL16_ALPHA: &str = "stencil mask painted with a tiling pattern with ca, CA or /SMask in the pattern resources, 16 bits: by the standard (ISO 32000-2 §11.3, §11.6.7) the same formulas as on 8 bits, gs composes differently on 16 bits (there is no gs mode rule)";

/// Что делает gs с плитками под компоновщиком, где стандарт велит одну группу с ячейкой
/// при `ca` = `CA` = 1 (шаг 0, п. 4: `measurements.md`, «Предикат»).
#[derive(Clone, Copy, Debug, PartialEq)]
enum GsTiles {
    /// Как стандарт (или итог не отличим).
    Same,
    /// Класс A с перекрытием плиток: группа на каждую плитку.
    PerTile,
    /// Класс B: ячейка с (`ca`, `CA`) первого рисования, затем одна группа.
    Inherit((f64, f64)),
    /// Класс B, режим наложения рисования не Normal: как [`GsTiles::Inherit`], а группа
    /// плиток составляется в режиме Normal.
    InheritNormal((f64, f64)),
    /// Класс C: ячейка с `ca` первого рисования, плитки — без группы.
    Baked((f64, f64)),
}

/// Ответ о числе плиток: сколько, или предел превышен (решётка — в куче: курсор неосевой
/// решётки велик рядом с `Over`).
enum Count {
    Tiles(Box<Grid>, usize),
    Over,
}

impl Device<'_> {
    /// Сдвиг текущей плитки, целые пиксели: ко всем путям и размещениям изображений.
    pub(crate) fn offset(&self) -> (i32, i32) {
        self.offset
    }

    /// Глубина вложенных ячеек узоров-плиток.
    pub(crate) fn tilings_depth(&self) -> usize {
        self.tilings.len()
    }

    /// Идёт ячейка узора-плитки (изображения в ней — по правилу накопителя паттерна).
    pub(crate) fn in_tile(&self) -> bool {
        !self.tilings.is_empty()
    }

    /// Рамка текущей плитки осевой решётки на устройстве (растр ячейки: начало —
    /// [`Device::offset`]); у неосевой и вне ячейки — `None`.
    pub(crate) fn tile_cell(&self) -> Option<PixelRect> {
        self.tilings.last().and_then(|a| a.cell)
    }

    /// Запись «по стандарту, gs иначе» узоров-плиток — раз на страницу.
    fn tiling_note(&mut self, text: &str) {
        if !self.tiling_standard.iter().any(|t| t == text) {
            self.tiling_standard.push(text.into());
        }
    }

    /// Область рисования узором-плиткой `region` (заливки или обводки) в состоянии
    /// `state` — в очередь до плиток. Пустая тоже: интерпретатор спросит плитки и получит 0.
    pub(super) fn tiling_region(
        &mut self,
        stroke: bool,
        pattern: Option<ObjId>,
        region: Runs,
        state: &GState<'_>,
    ) {
        let mut paint = self.composing().then(|| TilesPaint::of(state, stroke));
        let next = self.fs_next.take();
        let mut fs = None;
        let mut overlap = None;
        let depth = self.tilings_depth();
        match self.fs_open.last_mut() {
            // A part of an open implicit group (brief S1-85, R2): its inner look.
            Some(open) if open.depth == depth && (open.filling || open.stroking) => {
                let look = if stroke {
                    &open.group.stroke
                } else {
                    &open.group.fill
                };
                paint = paint.map(|p| p.inner(look, stroke));
                open.cells += 1;
                if stroke && open.stroking {
                    overlap = open.overlap.take();
                }
            }
            _ => {
                if let Some(spec) = next.filter(|_| !stroke && paint.is_some()) {
                    let spec = spec.with_drawn(&compose::rect_of(&region));
                    fs = Some(Box::new((spec, Some(region.clone()))));
                }
            }
        }
        if let Some(fill) = overlap
            && let Err(error) = self.fill_stroke_overlap(&[&fill, &region])
        {
            self.error.get_or_insert(error);
        }
        let region = match region.as_rect() {
            Some(rect) => Area::Rect(rect),
            None => Area::Runs(region),
        };
        self.tiling_queue.push(Pending {
            stroke,
            pattern,
            region: Arc::new(region),
            paint,
            stencil: false,
            fs,
        });
    }

    /// The open implicit group at this depth of tiling cells (brief S1-85, R3).
    fn fs_here(&mut self) -> Option<&mut FsOpen> {
        let depth = self.tilings_depth();
        self.fs_open.last_mut().filter(|o| o.depth == depth)
    }

    /// The group the running paint opened: its objects paint inside it.
    pub(crate) fn fs_painting(&mut self) -> Option<&FsGroup> {
        self.fs_here().filter(|o| o.filling).map(|o| &o.group)
    }

    /// The open group while its late stroke paints.
    pub(crate) fn fs_stroking(&mut self) -> Option<&FsGroup> {
        self.fs_here().filter(|o| o.stroking).map(|o| &o.group)
    }

    /// The group of the running paint, opened (`own_op` — at a path's paint, its own
    /// `operator` event still to come; `filling` — the paint's objects paint inside it).
    pub(crate) fn fs_push(&mut self, group: FsGroup, own_op: bool, filling: bool) {
        self.fs_open.push(FsOpen {
            group,
            depth: self.tilings_depth(),
            own_op,
            late: false,
            filling,
            stroking: false,
            cells: 0,
            tiles: false,
            overlap: None,
            fill: None,
            knockout: false,
        });
    }

    /// The fill's area of the open group whose late stroke paints.
    pub(crate) fn fs_stroking_fill(&mut self) -> Option<Runs> {
        self.fs_here()
            .filter(|o| o.stroking)
            .and_then(|o| o.fill.clone())
    }

    /// The group whose late stroke paints lies in a knockout group.
    pub(crate) fn fs_stroking_knockout(&mut self) -> bool {
        self.fs_here()
            .filter(|o| o.stroking)
            .is_some_and(|o| o.knockout)
    }

    /// The stroke part `runs` of the open group's late stroke: checked with the fill's area
    /// against the glyphs of the show under a mask.
    pub(crate) fn fs_stroke_part(&mut self, runs: &Runs) -> Result<(), Error> {
        let Some(fill) = self
            .fs_here()
            .filter(|o| o.stroking)
            .and_then(|o| o.overlap.take())
        else {
            return Ok(());
        };
        self.fill_stroke_overlap(&[&fill, runs])
    }

    /// Close the group on top. After an error the run stops: nothing more is composed.
    pub(crate) fn fs_close(&mut self) {
        let Some(open) = self.fs_open.pop() else {
            return;
        };
        if self.error.is_some() {
            return;
        }
        let result = match &open.overlap {
            Some(fill) => self.fill_stroke_overlap(&[fill]),
            None => Ok(()),
        };
        if let Err(error) = result.and_then(|()| self.fill_stroke_close(open.group)) {
            self.error = Some(error);
        }
    }

    /// Close every open group (the end of the page).
    pub(crate) fn fs_close_all(&mut self) {
        while !self.fs_open.is_empty() {
            self.fs_close();
        }
    }

    /// An event at the group's depth that is none of its parts (`enter`, `leave`): an empty
    /// region or a cell the interpreter did not send — the group closes.
    pub(crate) fn fs_event(&mut self) {
        if self.fs_here().is_some() {
            self.fs_close();
        }
    }

    /// The `operator` event: a path's own one belongs to its group.
    pub(crate) fn fs_operator(&mut self) {
        match self.fs_here() {
            Some(open) if open.own_op => open.own_op = false,
            Some(_) => self.fs_close(),
            None => {}
        }
    }

    /// The `paint` event: `true` — the late stroke of the open group, painted inside it
    /// (ended by [`Device::fs_paint_done`]).
    pub(crate) fn fs_paint(&mut self) -> bool {
        match self.fs_here() {
            Some(open) if open.late => {
                open.late = false;
                open.stroking = true;
                true
            }
            Some(_) => {
                self.fs_close();
                false
            }
            None => false,
        }
    }

    /// The end of a paint: the group closes when no part of it is to come.
    pub(crate) fn fs_paint_done(&mut self) {
        let Some(open) = self.fs_here() else {
            return;
        };
        open.filling = false;
        open.stroking = false;
        if !open.late && open.cells == 0 && !open.tiles {
            self.fs_close();
        }
    }

    /// The `tiles` event: `true` — a cell of the open group; any other closes it.
    pub(crate) fn fs_tiles(&mut self) -> bool {
        match self.fs_here() {
            Some(open) if open.cells > 0 => {
                open.cells -= 1;
                true
            }
            Some(_) => {
                self.fs_close();
                false
            }
            None => false,
        }
    }

    /// The group's cell began at depth `depth`: its tiles run (the group closes at their
    /// end, [`Device::tile_done`]), or there are none.
    pub(crate) fn fs_tiles_begun(&mut self, depth: usize) {
        if self.tilings_depth() > depth {
            if let Some(open) = self.fs_open.last_mut().filter(|o| o.depth == depth) {
                open.tiles = true;
            }
            return;
        }
        if let Some(open) = self.fs_here()
            && !open.late
            && open.cells == 0
            && !open.tiles
        {
            self.fs_close();
        }
    }

    /// Последняя область очереди — трафарет (`ImageMask`, закрашенный узором-плиткой).
    pub(crate) fn tiling_region_stencil(&mut self) {
        if let Some(pending) = self.tiling_queue.last_mut() {
            pending.stencil = true;
        }
    }

    /// Начало сбора области текста или трафарета узором-плиткой (правило 1: область —
    /// то, что закрасила бы обычная заливка; бриф S1-49, посадка 3): покраска частей
    /// ([`Device::tiling_part`]) уходит в сбор, конец — [`Device::tiling_collect_end`].
    pub(crate) fn tiling_collect_begin(&mut self) {
        self.tiling_parts = Some(Vec::new());
    }

    /// Идёт сбор области узора-плитки.
    pub(crate) fn tiling_collecting(&self) -> bool {
        self.tiling_parts.is_some()
    }

    /// Часть области в сбор; через [`MERGE`] частей — слияние со счётом.
    pub(crate) fn tiling_part(&mut self, runs: Runs) -> Result<(), Error> {
        let Some(parts) = self.tiling_parts.as_mut() else {
            return Ok(());
        };
        if runs.is_empty() {
            return Ok(());
        }
        parts.push(runs);
        if parts.len() < MERGE {
            return Ok(());
        }
        let full = std::mem::take(parts);
        let merged = self.union_counted(&full)?;
        if let Some(parts) = self.tiling_parts.as_mut() {
            parts.push(merged);
        }
        Ok(())
    }

    /// Отрезок [x0, x1) строки `y` в сбор (трафарет): копятся по [`SPANS`], затем — часть
    /// области через битмап их рамки.
    pub(crate) fn tiling_span(&mut self, y: i32, x0: i32, x1: i32) -> Result<(), Error> {
        if x0 >= x1 || self.tiling_parts.is_none() {
            return Ok(());
        }
        self.tiling_spans.push([y, x0, x1]);
        if self.tiling_spans.len() < SPANS {
            return Ok(());
        }
        self.tiling_spans_flush()
    }

    /// Накопленные отрезки — частью области.
    fn tiling_spans_flush(&mut self) -> Result<(), Error> {
        let spans = std::mem::take(&mut self.tiling_spans);
        let Some(bounds) = spans_bounds(&spans) else {
            return Ok(());
        };
        let width = (i64::from(bounds.x1) - i64::from(bounds.x0)) as u64;
        let rows = (i64::from(bounds.y1) - i64::from(bounds.y0)) as u64;
        let pitch = width.div_ceil(8);
        let bytes = pitch.saturating_mul(rows);
        let memory = self.memory_now().saturating_add(bytes);
        if memory > self.limits.memory {
            return Err(Error::Limit {
                what: "memory",
                need: memory,
                limit: self.limits.memory,
            });
        }
        self.spent.memory = self.spent.memory.max(memory);
        let covered: u64 = spans
            .iter()
            .map(|[_, a, b]| (i64::from(*b) - i64::from(*a)) as u64)
            .sum();
        self.spent.work = self
            .spent
            .work
            .saturating_add(width.saturating_mul(rows))
            .saturating_add(covered);
        if self.spent.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
        }
        let Ok(len) = usize::try_from(bytes) else {
            return Err(Error::Limit {
                what: "memory",
                need: bytes,
                limit: self.limits.memory,
            });
        };
        let mut bits = vec![0u8; len];
        for [y, a, b] in spans {
            let r = (i64::from(y) - i64::from(bounds.y0)) as u64;
            for c in (i64::from(a) - i64::from(bounds.x0))..(i64::from(b) - i64::from(bounds.x0)) {
                let c = c as u64;
                if let Some(byte) = bits.get_mut((r * pitch + c / 8) as usize) {
                    *byte |= 0x80 >> (c % 8);
                }
            }
        }
        let runs = Runs::from_bitmap(
            bounds.x0,
            bounds.y0,
            width as u32,
            rows as u32,
            pitch as u32,
            &bits,
        );
        self.tiling_part(runs)
    }

    /// Конец сбора: область — в очередь до плиток (и пустая: интерпретатор спросит
    /// плитки и получит 0).
    pub(crate) fn tiling_collect_end(
        &mut self,
        pattern: Option<ObjId>,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let region = self.tiling_collect_take()?;
        self.tiling_region(false, pattern, region, state);
        Ok(())
    }

    /// Конец сбора без очереди плиток: объединение частей — область заливки текста
    /// узором-шейдингом (бриф S1-73 П2, Т1).
    pub(crate) fn tiling_collect_take(&mut self) -> Result<Runs, Error> {
        let flushed = self.tiling_spans_flush();
        let parts = self.tiling_parts.take().unwrap_or_default();
        flushed?;
        match parts.as_slice() {
            [] => Ok(Runs::default()),
            _ => self.union_counted(&parts),
        }
    }

    /// Число плиток рисования узором `tiling` в порядке правила 4 (и в «черновике»: готовые
    /// плитки он рисует). Сверх остатка `Limits::tiles` — отказ `render.limit` (`tiles`) до
    /// исполнения плиток и без построения решётки: ошибка устройства, плиток 0, прогон
    /// останавливается на следующем событии (решение координатора на шаге 8, п. 2).
    pub(super) fn tiles_begin(&mut self, tiling: &Tiling<'_>) -> Option<usize> {
        let id = tiling.pattern.id();
        let Some(at) = self
            .tiling_queue
            .iter()
            .rposition(|p| p.stroke == tiling.stroke && p.pattern == id)
        else {
            return Some(0);
        };
        let mut pending = self.tiling_queue.remove(at);
        // `B`, `b`, `Tr` 2, 6 under transparency with a tiling-pattern fill: the fill and the
        // stroke are one implicit group (ISO 32000-2 §11.7.4.4; brief S1-85, R1–R3). It opens
        // before the fill's tiles (also for an empty region or no tiles: the stroke is to come)
        // and stays open until the late stroke and its cell.
        if tiling.then_stroke
            && !tiling.stroke
            && pending.paint.as_ref().is_some_and(|p| p.grouped)
            && let Some(fs) = pending.fs.take()
        {
            let (spec, fill) = *fs;
            let knockout = self
                .compose
                .as_ref()
                .is_some_and(compose::Compose::top_knockout);
            match self.fill_stroke_open(&spec, None) {
                Ok(Some(group)) => {
                    pending.paint = pending.paint.map(|p| p.inner(&group.fill, false));
                    self.fs_push(group, false, false);
                    if let Some(open) = self.fs_open.last_mut() {
                        open.late = true;
                        open.knockout = knockout;
                        if open.group.masked() {
                            open.overlap = fill.clone();
                        }
                        open.fill = fill;
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    self.error.get_or_insert(error);
                    return Some(0);
                }
            }
        }
        let region = pending.region;
        if region.is_empty() {
            return Some(0);
        }
        let frame = self
            .tilings
            .last()
            .and_then(|a| a.current.as_ref())
            .map_or((0, 0), |(_, o)| (i64::from(o.0), i64::from(o.1)));
        let outer = region.outer();
        let bounds = PixelRect {
            x0: outer.x0.saturating_sub(frame.0 as i32),
            y0: outer.y0.saturating_sub(frame.1 as i32),
            x1: outer.x1.saturating_sub(frame.0 as i32),
            y1: outer.y1.saturating_sub(frame.1 as i32),
        };
        let remaining = self.limits.tiles.saturating_sub(self.spent.tiles);
        // Режим gs и откат `tiling_tt1_spacing` — ⌊k·s⌋ gs у TT 1/3 вне режима постоянного шага.
        let floor = self.rollback.tiling_tt1_spacing || self.gs_mode();
        let nested = !self.tilings.is_empty();
        // Сначала признак ускорения (правило 8, Ж1): число плиток осевой решётки — без
        // предела, образец считается одним исполнением; предел — только плиткам по одной.
        // Неосевой образец не подходит — её счёт до остатка (С2 ревью диффа посадки 3).
        let (grid, count) = match grid(tiling, &bounds, remaining, floor, nested) {
            Count::Tiles(grid, count) => (*grid, count),
            // Сверх предела без полного счёта: нужно не меньше остатка + 1.
            Count::Over => {
                self.tiles_over(remaining.saturating_add(1));
                return Some(0);
            }
        };
        let over = count as u64 > remaining;
        let probe = count > 0 && pending.paint.is_none() && self.sample_fits(tiling, &grid, nested);
        if over && !probe {
            self.tiles_over(count as u64);
            return Some(0);
        }
        // Запись `tiling_tt1_spacing`: TT 1/3 вне режима постоянного шага при дробном шаге
        // на устройстве — постоянный шаг по стандарту там, где gs ставит ⌊k·s⌋.
        if count > 0
            && let Grid::Axial { x, y, .. } = &grid
            && [x, y]
                .iter()
                .any(|a| matches!(a.step, tiling::Step::Period(_)) && a.fractional)
            && tiling.tiling_type != 2
            && !floor
            && !x.constant
        {
            self.tiling_note(TILING_TT1_SPACING);
        }
        if probe {
            self.spent.tiles = self.spent.tiles.saturating_add(1);
            self.tilings.push(Active {
                region,
                grid,
                count: 1,
                frame,
                queue: self.tiling_queue.len(),
                base: Arc::clone(&self.base),
                offset: self.offset,
                current: None,
                cell: None,
                group: None,
                per_tile: None,
                tile_group: None,
                cell_alpha: None,
                probe: Some(Probe {
                    fallback: (!over).then_some(count),
                    saved: None,
                }),
                again: None,
            });
            return Some(1);
        }
        self.spent.tiles = self.spent.tiles.saturating_add(count as u64);
        if count == 0 {
            return Some(0);
        }
        // Пиксели плиток по одной — в работу страницы до исполнения (Ср3 ревью диффа
        // посадки 3): плитка пишет до своей рамки на устройстве, перекрытие (`BBox` больше
        // шага) множит запись; сверх `Limits::work` — `render.limit` (`work`).
        let work = (count as u64).saturating_mul(grid.tile_pixels());
        self.spent.work = self.spent.work.saturating_add(work);
        if self.spent.work > self.limits.work {
            self.error.get_or_insert(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
            return Some(0);
        }
        if tiling.uncolored && tiling.transparency == CellTransparency::Alpha {
            self.tiling_note(TILING_UNCOLORED_ALPHA);
        }
        if pending.stencil
            && self.bits == Bits::Sixteen
            && tiling.transparency == CellTransparency::Alpha
        {
            self.tiling_note(TILING_STENCIL16_ALPHA);
        }
        // Под компоновщиком (правило 2): одна неявная группа на область; правила режима gs
        // и откаты — записи `tiling_overlap_alpha`, `tiling_inherit_alpha`.
        let (mut group, mut per_tile, mut cell_alpha) = (None, None, None);
        if let Some(paint) = pending.paint {
            let gs = self.gs_tiles(tiling, &grid, &paint);
            let gs_rule = self.gs_mode()
                || match gs {
                    GsTiles::Same => false,
                    GsTiles::PerTile | GsTiles::Baked(_) => self.rollback.tiling_overlap_alpha,
                    GsTiles::Inherit(_) | GsTiles::InheritNormal(_) => {
                        self.rollback.tiling_inherit_alpha
                    }
                };
            let rule = if gs_rule { gs } else { GsTiles::Same };
            match gs {
                GsTiles::Same => {}
                _ if gs_rule => {}
                GsTiles::PerTile | GsTiles::Baked(_) => self.tiling_note(TILING_OVERLAP_ALPHA),
                GsTiles::Inherit(_) | GsTiles::InheritNormal(_) => {
                    self.tiling_note(TILING_INHERIT_ALPHA)
                }
            }
            match rule {
                _ if self.rollback.tiling_group_per_tile => per_tile = Some(paint),
                GsTiles::PerTile => per_tile = Some(paint),
                GsTiles::Baked(first) => cell_alpha = Some(first),
                GsTiles::Same | GsTiles::Inherit(_) | GsTiles::InheritNormal(_) => {
                    if let GsTiles::Inherit(first) | GsTiles::InheritNormal(first) = rule {
                        cell_alpha = Some(first);
                    }
                    let paint = match rule {
                        GsTiles::InheritNormal(_) => paint.normal_mode(),
                        _ => paint,
                    };
                    match self.tiles_group_open(&region.outer(), &paint) {
                        Ok(open) => group = open,
                        Err(error) => {
                            self.error = Some(error);
                            return Some(0);
                        }
                    }
                }
            }
        }
        self.tilings.push(Active {
            region,
            grid,
            count,
            frame,
            queue: self.tiling_queue.len(),
            base: Arc::clone(&self.base),
            offset: self.offset,
            current: None,
            cell: None,
            group,
            per_tile,
            tile_group: None,
            cell_alpha,
            probe: None,
            again: None,
        });
        Some(count)
    }

    /// Ускорение растром образца годится по решётке (правило 7): верхний узор без
    /// компоновщика, ресурсы ячейки без прозрачности, осевая M, плитки — тот же растр со
    /// сдвигом (обтравка — без клетки решётки), растр образца в пределе
    /// `Limits::tile_raster`; не откат `tiling_raster_off` и не режим gs. Годится ли запись
    /// ячейки — после образца ([`Device::tile_leave`]).
    fn sample_fits(&self, tiling: &Tiling<'_>, grid: &Grid, nested: bool) -> bool {
        if nested
            || self.rollback.tiling_raster_off
            || self.gs_mode()
            || self.composing()
            || tiling.transparency != CellTransparency::None
            || matches!(self.target, Target::Record(_))
        {
            return false;
        }
        let Grid::Axial { x, y, .. } = grid else {
            return false;
        };
        if x.cell || y.cell || x.clip <= 0 || y.clip <= 0 {
            return false;
        }
        let planes = self.target.planes() as u64;
        // Значение (2 байта) и «записано» на плоскость, покрытие — на пиксель образца.
        let bytes = (x.clip as u64)
            .saturating_mul(y.clip as u64)
            .saturating_mul(planes.saturating_mul(3).saturating_add(1));
        bytes <= self.limits.tile_raster
    }

    /// Отказ предела плиток страницы: нужно ещё `more` плиток сверх истраченных.
    fn tiles_over(&mut self, more: u64) {
        self.error.get_or_insert(Error::Limit {
            what: "tiles",
            need: self.spent.tiles.saturating_add(more),
            limit: self.limits.tiles,
        });
    }

    /// Ещё плиток ячейки после образца, который не подошёл.
    pub(super) fn tiles_again_answer(&mut self) -> Option<usize> {
        self.tilings.last_mut().and_then(|a| a.again.take())
    }

    /// Что сделал бы gs с плитками этой области под компоновщиком (шаг 0, п. 4) — и
    /// запоминание `ca`, `CA` первого рисования узором по ключу (узор, M на устройстве).
    fn gs_tiles(&mut self, tiling: &Tiling<'_>, grid: &Grid, paint: &TilesPaint) -> GsTiles {
        let key = (tiling.pattern.id(), tiling.matrix.gs.map(f32::to_bits));
        let first = *self.tiling_first.entry(key).or_insert(paint.state_alpha);
        // Маска состояния: gs — одна группа (C127 во всех классах).
        if paint.mask.is_some() {
            return GsTiles::Same;
        }
        // Режим наложения не Normal (замер шага 10: Multiply, Screen, Multiply с `ca 0.5`):
        // класс A с перекрытием — каждая плитка отдельно в режиме рисования (и при `ca` 1);
        // класс B — ячейка с `ca`, `CA` первого рисования, группа плиток — в режиме Normal;
        // класс C — не замерен (правила gs нет).
        if !paint.normal {
            return match tiling.transparency {
                CellTransparency::None if overlaps(grid, tiling) => GsTiles::PerTile,
                CellTransparency::Alpha => GsTiles::InheritNormal(first),
                _ => GsTiles::Same,
            };
        }
        match tiling.transparency {
            CellTransparency::None => {
                if paint.alpha != 1.0 && overlaps(grid, tiling) {
                    GsTiles::PerTile
                } else {
                    GsTiles::Same
                }
            }
            CellTransparency::Alpha => {
                if first == (1.0, 1.0) {
                    GsTiles::Same
                } else {
                    GsTiles::Inherit(first)
                }
            }
            CellTransparency::Blend => {
                let cell = (first.0, first.1);
                // Ячейка с `ca` первого рисования без группы: = одной группе с `ca`
                // рисования, если плитки не перекрываются, это заливка и `ca` тот же.
                let same = first.0 == 1.0 && paint.alpha == 1.0
                    || (!tiling.stroke
                        && unit32(first.0) == paint.alpha
                        && !overlaps(grid, tiling));
                if same {
                    GsTiles::Same
                } else {
                    GsTiles::Baked(cell)
                }
            }
        }
    }

    /// Плитка `index` верхнего узора: CTM ячейки и сдвиг; база плитки — для входа.
    pub(super) fn tile_at(&mut self, index: usize) -> Option<Tile> {
        let active = self.tilings.last_mut()?;
        let tile = tile_of(active, index);
        if tile.is_none() && index + 1 >= active.count {
            // Последняя плитка не исполняется: выхода из неё не будет.
            self.tile_done();
        }
        tile
    }

    /// Вход в плитку: база «область ∩ рамка плитки», сдвиг; области ячейки прошлой плитки,
    /// не взятые интерпретатором, — из очереди.
    pub(super) fn tile_enter(&mut self) {
        let Some(active) = self.tilings.last() else {
            return;
        };
        let queue = active.queue;
        let per_tile = active.per_tile.clone();
        let current = active.current.clone();
        let probing = active.probe.is_some();
        if probing {
            let record = Target::Record(Record::new(self.target.planes(), self.target.bits()));
            let saved = std::mem::replace(&mut self.target, record);
            if let Some(Probe { saved: slot, .. }) =
                self.tilings.last_mut().and_then(|a| a.probe.as_mut())
            {
                *slot = Some(saved);
            }
        }
        // Правило режима gs: группа на плитку — в рамке плитки (до её базы).
        if let Some(paint) = per_tile
            && let Some((base, _)) = &current
        {
            let frame = base.outer();
            match self.tiles_group_open(&frame, &paint) {
                Ok(open) => {
                    if let Some(active) = self.tilings.last_mut() {
                        active.tile_group = open;
                    }
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some((base, offset)) = current {
            self.base = base;
            self.offset = offset;
        }
        self.tiling_queue.truncate(queue);
    }

    /// Выход из плитки `index` из `count`: после последней — база и сдвиг до узора.
    pub(super) fn tile_leave(&mut self, index: usize, count: usize) {
        if self.tilings.last().is_some_and(|a| a.probe.is_some()) {
            self.probe_leave();
            return;
        }
        let mut close = None;
        if let Some(active) = self.tilings.last_mut() {
            close = active.tile_group.take();
            let queue = active.queue;
            self.tiling_queue.truncate(queue);
        }
        if let Some(group) = close
            && let Err(error) = self.tiles_group_close(group)
            && self.error.is_none()
        {
            self.error = Some(error);
        }
        if index + 1 >= count {
            self.tile_done();
        }
    }

    /// Конец образца: запись годится (только множества `put`) и работа периодической
    /// заливки — в остатке `Limits::work` — команда «периодическая заливка» вместо плиток;
    /// нет — плитки по одной ответом [`Device::tiles_again`].
    fn probe_leave(&mut self) {
        let Some(active) = self.tilings.last_mut() else {
            return;
        };
        let Some(probe) = active.probe.take() else {
            return;
        };
        let queue = active.queue;
        self.tiling_queue.truncate(queue);
        let record = match probe.saved {
            Some(saved) => std::mem::replace(&mut self.target, saved),
            None => return,
        };
        let Target::Record(record) = record else {
            return;
        };
        if record.other {
            self.probe_fallback(probe.fallback);
            return;
        }
        let Some(active) = self.tilings.last() else {
            return;
        };
        let Grid::Axial { x, y, ks, ls, .. } = &active.grid else {
            self.tile_done();
            return;
        };
        let (x, y, ks, ls) = (*x, *y, *ks, *ls);
        let (frame, region) = (active.frame, Arc::clone(&active.region));
        let pixels = match &*region {
            Area::Rect(r) => {
                u64::try_from(i64::from(r.x1 - r.x0).max(0) * i64::from(r.y1 - r.y0).max(0))
                    .unwrap_or(u64::MAX)
            }
            Area::Runs(runs) => runs.count(),
        };
        let planes = self.target.planes() as u64;
        // Работа периодической заливки (решение координатора по проверке безопасности,
        // п. 1) — до постройки и до команды: перебор плиток по осям для начал, затем
        // пиксели области × плоскости × смещения образца по x × по y (поиск плитки,
        // нарисованной последней). Сверх остатка `Limits::work` — плитки по одной, где
        // действует предел `Limits::tiles`.
        let left = self.limits.work.saturating_sub(self.spent.work);
        let walk = u64::try_from(ks.len())
            .unwrap_or(u64::MAX)
            .saturating_add(u64::try_from(ls.len()).unwrap_or(u64::MAX));
        if walk > left {
            self.probe_fallback(probe.fallback);
            return;
        }
        // Память: растр образца строит каждая полоса — растр × потоки (правило 7); начала
        // плиток — одни на команду, не больше плиток оси и пикселей рамки области с
        // обтравкой плитки. В оценке фазы Б — до постройки.
        let outer = region.outer();
        let most = |len: i64, extent: i32, clip: i64| {
            u64::try_from(
                len.min(
                    i64::from(extent)
                        .max(0)
                        .saturating_add(clip)
                        .saturating_add(1),
                ),
            )
            .unwrap_or(u64::MAX)
            .saturating_mul(std::mem::size_of::<i64>() as u64)
        };
        // Строка полосы (`band.rs`, `periodic`): окно начал (24 байта), отсчёт (2) и
        // «найдено» (1) на пиксель строки области — на поток.
        let row = u64::try_from(i64::from(outer.x1) - i64::from(outer.x0))
            .unwrap_or(0)
            .saturating_mul(std::mem::size_of::<(i64, &[i64])>() as u64 + 3);
        let sample = (x.clip as u64)
            .saturating_mul(y.clip as u64)
            .saturating_mul(planes.saturating_mul(3).saturating_add(1))
            .saturating_add(row)
            .saturating_mul(self.list.threads.max(1) as u64)
            .saturating_add(most(ks.len(), outer.x1 - outer.x0, x.clip))
            .saturating_add(most(ls.len(), outer.y1 - outer.y0, y.clip));
        let held = self.sample_memory;
        if sample > held {
            self.sample_memory = sample;
            let now = self.memory_now();
            if now > self.limits.memory {
                self.tile_done();
                self.error.get_or_insert(Error::Limit {
                    what: "memory",
                    need: now,
                    limit: self.limits.memory,
                });
                return;
            }
        }
        let starts = match (
            tiling::Starts::new(&x, ks.first, ks.last),
            tiling::Starts::new(&y, ls.first, ls.last),
        ) {
            (Some(sx), Some(sy)) => (sx, sy),
            _ => {
                self.tile_done();
                self.error.get_or_insert(Error::Limit {
                    what: "memory",
                    need: self.memory_now(),
                    limit: self.limits.memory,
                });
                return;
            }
        };
        let work = pixels
            .saturating_mul(planes)
            .saturating_mul(starts.0.widest(x.clip))
            .saturating_mul(starts.1.widest(y.clip))
            .saturating_add(walk);
        if work > left {
            self.sample_memory = held;
            self.probe_fallback(probe.fallback);
            return;
        }
        self.spent.work = self.spent.work.saturating_add(work);
        self.tile_done();
        let pixels = self.spent.pixels.saturating_add(pixels);
        if pixels > self.limits.pixels {
            self.error.get_or_insert(Error::Limit {
                what: "pixels",
                need: pixels,
                limit: self.limits.pixels,
            });
            return;
        }
        self.spent.pixels = pixels;
        let periodic = Periodic {
            cells: record.cells,
            x,
            y,
            frame,
            region,
            starts,
        };
        if let Err(error) = self.target.periodic(periodic) {
            self.error.get_or_insert(error);
        }
    }

    /// Образец не подошёл: плитки по одной ответом [`Device::tiles_again`] — решётка та же,
    /// число `fallback` уже в остатке `Limits::tiles`; `None` — сверх него: отказ
    /// `render.limit`.
    fn probe_fallback(&mut self, fallback: Option<usize>) {
        let Some(n) = fallback else {
            let count = match self.tilings.last().map(|a| &a.grid) {
                Some(Grid::Axial { ks, ls, .. }) => u64::try_from(ks.len())
                    .unwrap_or(u64::MAX)
                    .saturating_mul(u64::try_from(ls.len()).unwrap_or(u64::MAX)),
                _ => u64::MAX,
            };
            self.tile_done();
            self.tiles_over(count);
            return;
        };
        // Пиксели плиток по одной — в работу страницы (Ср3 ревью диффа посадки 3).
        let Some(work) = self
            .tilings
            .last()
            .map(|a| (n as u64).saturating_mul(a.grid.tile_pixels()))
        else {
            return;
        };
        let need = self.spent.work.saturating_add(work);
        if need > self.limits.work {
            self.tile_done();
            self.error.get_or_insert(Error::Limit {
                what: "work",
                need,
                limit: self.limits.work,
            });
            return;
        }
        self.spent.work = need;
        let Some(active) = self.tilings.last_mut() else {
            return;
        };
        active.count = n;
        active.again = Some(n);
        active.current = None;
        active.cell = None;
        self.base = Arc::clone(&active.base);
        self.offset = active.offset;
        self.spent.tiles = self.spent.tiles.saturating_add(n as u64);
    }

    fn tile_done(&mut self) {
        if let Some(mut active) = self.tilings.pop() {
            self.base = active.base;
            self.offset = active.offset;
            self.tiling_queue.truncate(active.queue);
            for group in [active.tile_group.take(), active.group.take()]
                .into_iter()
                .flatten()
            {
                if let Err(error) = self.tiles_group_close(group)
                    && self.error.is_none()
                {
                    self.error = Some(error);
                }
            }
        }
        // The last tiles of an open implicit group's cell (brief S1-85, R3).
        if let Some(open) = self.fs_here().filter(|o| o.tiles) {
            open.tiles = false;
            if !open.late && open.cells == 0 {
                self.fs_close();
            }
        }
    }
}

/// Плитка `index` и её база: у осевой — область ∩ рамка плитки, сдвиг рамки; у неосевой —
/// область, сдвиг рамки узора (обтравку `BBox` ставит интерпретатор).
fn tile_of(active: &mut Active, index: usize) -> Option<Tile> {
    if index >= active.count {
        return None;
    }
    let frame = active.frame;
    if active.probe.is_some()
        && let Grid::Axial { x, y, swap, .. } = &active.grid
    {
        // Образец: рамка плитки [0, clip) по осям, сдвиг 0.
        let ctm = if *swap {
            [0.0, y.scale, x.scale, 0.0, x.origin, y.origin]
        } else {
            [x.scale, 0.0, 0.0, y.scale, x.origin, y.origin]
        };
        let rect = PixelRect {
            x0: 0,
            y0: 0,
            x1: i32::try_from(x.clip).ok()?,
            y1: i32::try_from(y.clip).ok()?,
        };
        let tile = Tile {
            ctm: Matrix::new(ctm),
            offset: (0, 0),
            bbox_clip: false,
            alpha: None,
        };
        active.current = Some((Arc::new(Area::Rect(rect)), (0, 0)));
        active.cell = Some(rect);
        return Some(tile);
    }
    let (tile, base) = match &mut active.grid {
        Grid::Axial { x, y, ks, ls, swap } => {
            let per = ls.len();
            let n = i64::try_from(index).ok()?;
            let (k, l) = (ks.at(n / per), ls.at(n % per));
            let (x0, x1) = x.span(k);
            let (y0, y1) = y.span(l);
            let ox = frame.0.checked_add(x.start)?.checked_add(x.offset(k))?;
            let oy = frame.1.checked_add(y.start)?.checked_add(y.offset(l))?;
            let offset = (i32::try_from(ox).ok()?, i32::try_from(oy).ok()?);
            let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            let rect = PixelRect {
                x0: clamp(frame.0.saturating_add(x0)),
                y0: clamp(frame.1.saturating_add(y0)),
                x1: clamp(frame.0.saturating_add(x1)),
                y1: clamp(frame.1.saturating_add(y1)),
            };
            let base = match &*active.region {
                Area::Rect(r) => Area::Rect(r.intersect(&rect)),
                Area::Runs(runs) => Area::Runs(runs.clip_rect(&rect)),
            };
            let ctm = if *swap {
                [0.0, y.scale, x.scale, 0.0, x.origin, y.origin]
            } else {
                [x.scale, 0.0, 0.0, y.scale, x.origin, y.origin]
            };
            let tile = Tile {
                ctm: Matrix::new(ctm),
                offset,
                bbox_clip: false,
                alpha: active.cell_alpha,
            };
            active.cell = Some(rect);
            (tile, Arc::new(base))
        }
        Grid::Free {
            matrix,
            xstep,
            ystep,
            by_i,
            walk,
            ..
        } => {
            let (outer, inner) = walk.at(index)?;
            let (i, j) = if *by_i {
                (outer, inner)
            } else {
                (inner, outer)
            };
            let shift = Matrix::new([1.0, 0.0, 0.0, 1.0, i as f64 * *xstep, j as f64 * *ystep]);
            let offset = (i32::try_from(frame.0).ok()?, i32::try_from(frame.1).ok()?);
            let tile = Tile {
                ctm: shift.then(matrix),
                offset,
                bbox_clip: true,
                alpha: active.cell_alpha,
            };
            active.cell = None;
            (tile, Arc::clone(&active.region))
        }
    };
    active.current = Some((base, tile.offset));
    Some(tile)
}

/// `ca` как его видит компоновщик (`f32`).
fn unit32(value: f64) -> f32 {
    value.clamp(0.0, 1.0) as f32
}

/// Плитки перекрываются на устройстве: у осевой решётки — обтравка плитки длиннее
/// наименьшего шага хоть по одной оси, где плиток больше одной (клетка решётки не
/// перекрывается); у неосевой — `BBox` больше шага в пространстве узора.
fn overlaps(grid: &Grid, tiling: &Tiling<'_>) -> bool {
    match grid {
        Grid::Axial { x, y, ks, ls, .. } => [(x, ks), (y, ls)].iter().any(|(axis, line)| {
            let least = match axis.step {
                tiling::Step::Period(p) => p,
                tiling::Step::Floor(s) => s.abs().floor() as i64,
            };
            line.len() > 1 && !axis.cell && axis.clip > least
        }),
        Grid::Free { .. } => {
            let b = &tiling.bbox;
            (b.right - b.left) > tiling.xstep.abs() || (b.top - b.bottom) > tiling.ystep.abs()
        }
    }
}

/// Решётка узора над рамкой области `bounds` (в рамке рисования узором) и число плиток.
/// Неосевая сверх `remaining` — [`Count::Over`]; осевая — без предела (признак ускорения,
/// правило 8), сверх [`MAX_LINES`] линий — [`Count::Over`].
fn grid(
    tiling: &Tiling<'_>,
    bounds: &PixelRect,
    remaining: u64,
    floor: bool,
    nested: bool,
) -> Count {
    let empty = Count::Tiles(
        Box::new(Grid::Free {
            matrix: tiling.matrix,
            xstep: tiling.xstep,
            ystep: tiling.ystep,
            by_i: true,
            walk: Walk::empty(),
            pixels: 0,
        }),
        0,
    );
    if bounds.is_empty() {
        return empty;
    }
    let m = tiling.matrix.gs;
    if m[1] == 0.0 && m[2] == 0.0 {
        return axial(tiling, bounds, u64::MAX, floor, nested, false).unwrap_or(empty);
    }
    if m[0] == 0.0 && m[3] == 0.0 {
        return axial(tiling, bounds, u64::MAX, floor, nested, true).unwrap_or(empty);
    }
    free(tiling, bounds, remaining).unwrap_or(empty)
}

/// Осевая M: оси x и y по модели шага 0 (`crate::tiling`); `None` — ячейка ничего не
/// рисует (нулевой `BBox` или шаг).
fn axial(
    tiling: &Tiling<'_>,
    bounds: &PixelRect,
    remaining: u64,
    floor: bool,
    nested: bool,
    swap: bool,
) -> Option<Count> {
    let m = tiling.matrix.gs;
    let b = &tiling.bbox;
    // Ось узора u (`XStep`, ширина `BBox`) и v (`YStep`, высота) — на ось устройства x и
    // y; при повороте на 90° — наоборот.
    let u = |xx: f32, tx: f32| AxisIn {
        xx,
        tx,
        step: tiling.xstep,
        b0: b.left,
        b1: b.right,
    };
    let v = |xx: f32, tx: f32| AxisIn {
        xx,
        tx,
        step: tiling.ystep,
        b0: b.bottom,
        b1: b.top,
    };
    let (xin, yin) = if swap {
        (v(m[2], m[4]), u(m[1], m[5]))
    } else {
        (u(m[0], m[4]), v(m[3], m[5]))
    };
    let mode = Mode {
        tiling_type: tiling.tiling_type,
        transparent: tiling.transparency == CellTransparency::Alpha,
        // Движок по стандарту (табл. 75): постоянный шаг TT 1/3 вне режима; откат и режим
        // gs — ⌊k·s⌋ gs.
        by_standard: !floor,
        nested,
    };
    let constant = tiling::constant(tiling.tiling_type, &xin, &yin);
    // Пустая ось — ячейка ничего не рисует; решётка дальше 2³¹ px (С1 ревью диффа посадки
    // 3) — предел без перебора. Обе — до целых начал осей: в режиме постоянного шага они
    // переполняли `i64` (Н1 повторного ревью).
    if tiling::empty(&xin) || tiling::empty(&yin) {
        return None;
    }
    if tiling::far(&xin) || tiling::far(&yin) {
        return Some(Count::Over);
    }
    let x = tiling::axis(&xin, mode, constant)?;
    let y = tiling::axis(&yin, mode, constant)?;
    // Линий решётки над рамкой: грубо по шагу; сверх [`MAX_LINES`] — предел без перебора.
    for (axis, lo, hi) in [(&x, bounds.x0, bounds.x1), (&y, bounds.y0, bounds.y1)] {
        let per = match axis.step {
            tiling::Step::Period(p) => p as f64,
            tiling::Step::Floor(s) => s.abs(),
        };
        let lines = (f64::from(hi) - f64::from(lo) + axis.clip as f64) / per;
        if !below(lines, MAX_LINES as f64) {
            return Some(Count::Over);
        }
    }
    let (k0, k1) = x.tiles(i64::from(bounds.x0), i64::from(bounds.x1))?;
    let (l0, l1) = y.tiles(i64::from(bounds.y0), i64::from(bounds.y1))?;
    let rising = |axis: &Axis| match axis.step {
        tiling::Step::Period(_) => true,
        tiling::Step::Floor(s) => s > 0.0,
    };
    let ks = Line {
        first: k0,
        last: k1,
        ascending: rising(&x),
    };
    let ls = Line {
        first: l0,
        last: l1,
        ascending: rising(&y),
    };
    let count = u64::try_from(ks.len())
        .ok()?
        .checked_mul(u64::try_from(ls.len()).ok()?)?;
    if count > remaining {
        return Some(Count::Over);
    }
    let count = usize::try_from(count).ok()?;
    Some(Count::Tiles(
        Box::new(Grid::Axial { x, y, ks, ls, swap }),
        count,
    ))
}

/// Поворот и наклон (правило 3, последний пункт; порядок — шаг 0, п. 3): плитки, чья
/// рамка на устройстве (с запасом в пиксель) задевает рамку области; внешний цикл — по i,
/// если xx ≠ 0 и yy ≠ 0 у M, иначе по j; внешний — в сторону роста x плитки на
/// устройстве, внутренний — роста y.
///
/// Решётка, счёт и порядок — в пространстве устройства (в рамке рисования узором):
/// матрица узор → устройство — цепочка gs (`Matrix::gs`, начата от матрицы устройства;
/// ею же рисуется ячейка плитки), а не точная `Matrix::exact` — та начата от
/// пользовательского пространства страницы, и счёт плиток рос бы как dpi².
fn free(tiling: &Tiling<'_>, bounds: &PixelRect, remaining: u64) -> Option<Count> {
    let [a, b, c, d, e, f] = tiling.matrix.gs.map(f64::from);
    let bb = &tiling.bbox;
    let corners = [
        (bb.left, bb.bottom),
        (bb.right, bb.bottom),
        (bb.right, bb.top),
        (bb.left, bb.top),
    ]
    .map(|(u, v)| (a * u + c * v + e, b * u + d * v + f));
    let (mut bx0, mut bx1, mut by0, mut by1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for (x, y) in corners {
        bx0 = bx0.min(x);
        bx1 = bx1.max(x);
        by0 = by0.min(y);
        by1 = by1.max(y);
    }
    if !(bx1 > bx0 && by1 > by0) || !(bx0.is_finite() && by0.is_finite()) {
        return None;
    }
    let side = |lo: f64, hi: f64| (hi.ceil() - lo.floor() + 1.0).min(u64::MAX as f64) as u64;
    let pixels = side(bx0, bx1).saturating_mul(side(by0, by1));
    // Сдвиг плитки (i, j) на устройстве — i·u + j·v; плитка задевает рамку, если сдвиг —
    // в открытом прямоугольнике q.
    let u = (tiling.xstep * a, tiling.xstep * b);
    let v = (tiling.ystep * c, tiling.ystep * d);
    let q = (
        f64::from(bounds.x0) - 1.0 - bx1,
        f64::from(bounds.x1) + 1.0 - bx0,
        f64::from(bounds.y0) - 1.0 - by1,
        f64::from(bounds.y1) + 1.0 - by0,
    );
    let by_i = tiling.matrix.gs[0] != 0.0 && tiling.matrix.gs[3] != 0.0;
    let (o, w) = if by_i { (u, v) } else { (v, u) };
    let det = o.0 * w.1 - o.1 * w.0;
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let outer_of = |dx: f64, dy: f64| (w.1 * dx - w.0 * dy) / det;
    let outs = [(q.0, q.2), (q.1, q.2), (q.1, q.3), (q.0, q.3)].map(|(x, y)| outer_of(x, y));
    let lo = outs.iter().copied().fold(f64::MAX, f64::min).floor();
    let hi = outs.iter().copied().fold(f64::MIN, f64::max).ceil();
    if !below(hi - lo, MAX_LINES as f64) {
        return Some(Count::Over);
    }
    let walk = Walk {
        lo: lo as i64,
        hi: hi as i64,
        outer_rising: o.0 > 0.0 || (o.0 == 0.0 && o.1 >= 0.0),
        inner_rising: w.1 > 0.0 || (w.1 == 0.0 && w.0 >= 0.0),
        o,
        w,
        q,
        current: None,
        next: 0,
    };
    // Счёт плиток — проходом по столбцам без хранения; сверх `remaining` — предел.
    let mut count: u64 = 0;
    for n in 0..=(walk.hi - walk.lo) {
        let Some((_, inner)) = (match walk.column(n) {
            Ok(found) => found,
            Err(Over) => return Some(Count::Over),
        }) else {
            continue;
        };
        count = count.checked_add(u64::try_from(inner.len()).ok()?)?;
        if count > remaining {
            return Some(Count::Over);
        }
    }
    let count = usize::try_from(count).ok()?;
    Some(Count::Tiles(
        Box::new(Grid::Free {
            matrix: tiling.matrix,
            xstep: tiling.xstep,
            ystep: tiling.ystep,
            by_i,
            walk,
            pixels,
        }),
        count,
    ))
}

/// Столбец длиннее [`MAX_LINES`]: предел без перебора.
struct Over;

/// Внутренние номера w столбца `outer`: outer·o + w·w' — в открытом прямоугольнике q.
fn inner_range(
    outer: f64,
    o: (f64, f64),
    w: (f64, f64),
    q: (f64, f64, f64, f64),
) -> Result<Option<(i64, i64)>, Over> {
    let mut lo = f64::MIN;
    let mut hi = f64::MAX;
    for (base, step, from, to) in [(outer * o.0, w.0, q.0, q.1), (outer * o.1, w.1, q.2, q.3)] {
        if step == 0.0 {
            if !(base > from && base < to) {
                return Ok(None);
            }
            continue;
        }
        let (p, r) = ((from - base) / step, (to - base) / step);
        lo = lo.max(p.min(r));
        hi = hi.min(p.max(r));
    }
    let first = lo.floor() + 1.0;
    let last = hi.ceil() - 1.0;
    if !matches!(
        first.partial_cmp(&last),
        Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
    ) {
        return Ok(None);
    }
    if !below(last - first, MAX_LINES as f64) {
        return Err(Over);
    }
    Ok(Some((first as i64, last as i64)))
}

/// `value < limit`; `NaN` — нет (решётка без конечных чисел — предел или пусто).
fn below(value: f64, limit: f64) -> bool {
    value.partial_cmp(&limit) == Some(std::cmp::Ordering::Less)
}
