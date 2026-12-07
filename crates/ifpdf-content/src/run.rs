//! Прогон страницы: свой стек областей вместо рекурсии Rust, лексемы, стек операндов,
//! встроенные изображения, вход и выход из областей.
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_cos::lexer::{Lexer, Token, TokenKind};
use ifpdf_model::{Annotation, Error, ErrorKind, ObjId, Object, Page, Rect, Value, Warning};

use crate::census::Feature;
use crate::color::ColorSpace;
use crate::content::Content;
use crate::events::{Caller, Flow, Operator, Paint, PaintKind, Scope, Sink, Span};
use crate::font::{Font, Glyph};
use crate::force::Dropped;
use crate::inks::Registrar;
use crate::matrix::Matrix;
use crate::memo::{Memo, limit};
use crate::state::{Clip, FillRule, GState, Group, Path, Segment, SoftMask};
use crate::{Inks, Interpreter, Outcome, Spent};

/// Наибольшее число операндов на стеке: хватает `scn` с 64 красками и именем.
pub(crate) const OPERANDS: usize = 128;

/// Вложенность форм, с которой gs отказывает (П1): 511 рисует, 512 — нет.
const GS_FORMS: usize = 512;

/// Отрезок байтов потока кадра.
#[derive(Clone, Copy, Debug)]
pub(crate) struct At {
    pub(crate) from: usize,
    pub(crate) to: usize,
}

/// Уровень области.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Level {
    Page,
    Form,
    Pattern,
    Glyph,
    Mask,
    Annotation,
}

/// Режим исполнения, наследуется вложенными областями.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Mode {
    /// Внутри группы мягкой маски: плашки не регистрируются (§11.6.5.2).
    pub(crate) mask: bool,
    /// Глиф `d1`: цвет не действует (§9.6.5).
    pub(crate) d1: bool,
    /// Ячейка неокрашенного паттерна: цвет не действует (§8.6.8).
    pub(crate) uncolored: bool,
    /// Рисования нет (Г: SG9).
    pub(crate) paint_off: bool,
}

/// Данные области для `enter` и `leave`.
pub(crate) enum ScopeData<'d> {
    Page {
        group: Option<Group>,
    },
    Form {
        form: Value,
        matrix: Matrix,
        bbox: Rect,
        group: Option<Group>,
        caller: Box<Caller>,
    },
    Pattern {
        pattern: Value,
        matrix: Matrix,
        tile: Option<crate::events::TileAt>,
    },
    Glyph {
        font: Value,
        code: u32,
        render: u8,
    },
    SoftMask {
        mask: Arc<SoftMask>,
        matrix: Matrix,
        bbox: Rect,
        clip: Arc<Clip>,
        group: Option<Group>,
    },
    Annotation {
        annotation: Box<Annotation>,
        matrix: Matrix,
        _page: std::marker::PhantomData<&'d ()>,
    },
}

impl ScopeData<'_> {
    fn view(&self) -> Scope<'_> {
        match self {
            ScopeData::Page { group } => Scope::Page {
                group: group.as_ref(),
            },
            ScopeData::Form {
                form,
                matrix,
                bbox,
                group,
                caller,
            } => Scope::Form {
                form,
                matrix: *matrix,
                bbox: *bbox,
                group: group.as_ref(),
                caller,
            },
            ScopeData::Pattern {
                pattern,
                matrix,
                tile,
            } => Scope::Pattern {
                pattern,
                matrix: *matrix,
                tile: *tile,
            },
            ScopeData::Glyph { font, code, render } => Scope::Glyph {
                font,
                code: *code,
                render: *render,
            },
            ScopeData::SoftMask {
                mask,
                matrix,
                bbox,
                clip,
                group,
            } => Scope::SoftMask {
                mask,
                matrix: *matrix,
                bbox: *bbox,
                clip,
                group: group.as_ref(),
            },
            ScopeData::Annotation {
                annotation, matrix, ..
            } => Scope::Annotation {
                annotation,
                matrix: *matrix,
            },
        }
    }
}

/// Текущий путь: числа операндов, span своих операторов (решение 5).
#[derive(Default)]
pub(crate) struct PathBuild {
    pub(crate) path: Path,
    pub(crate) current: Option<(f64, f64)>,
    pub(crate) start: Option<(f64, f64)>,
    pub(crate) clip: Option<FillRule>,
    pub(crate) spans: Vec<Span>,
    /// Повторы `W`/`W*` в этом пути: каждый — сегмент, иначе span растут без предела
    /// (ревью диффа S1-12, п. 6).
    pub(crate) repeats: usize,
}

impl PathBuild {
    /// Идёт ли построение: есть сегменты или ждёт обтравка.
    pub(crate) fn open(&self) -> bool {
        !self.path.segments.is_empty() || self.clip.is_some()
    }
}

/// Глифы текстовой обтравки до `ET`: кусками не больше `CHUNK`, без удвоения всего
/// списка; узел `Clip::Text` собирается из кусков без второй полной копии (бомбы A6:
/// 2^22 глифов — 470 МБ, пик не вдвое больше). Кусок растёт обычным `push`: заранее
/// выделенная ёмкость стоила около 7 МБ на каждый текстовый объект с глифом обтравки
/// (финальная перепроверка ревью диффа, Б2).
#[derive(Default)]
pub(crate) struct ClipGlyphs {
    chunks: Vec<Vec<(Arc<Font>, Glyph)>>,
    len: usize,
}

/// Глифов в куске.
const CHUNK: usize = 65_536;

impl ClipGlyphs {
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn push(&mut self, entry: (Arc<Font>, Glyph)) {
        match self.chunks.last_mut() {
            Some(chunk) if chunk.len() < CHUNK => chunk.push(entry),
            _ => self.chunks.push(vec![entry]),
        }
        self.len += 1;
    }

    /// Узел обтравки: `Arc` нужной длины заполняется по одному элементу, а прочитанные
    /// куски освобождаются по ходу (итератор точной длины).
    pub(crate) fn into_arc(self) -> Arc<[(Arc<Font>, Glyph)]> {
        let len = self.len;
        let mut source = self.chunks.into_iter().flatten();
        let filler = source.next();
        let Some(first) = filler else {
            return Arc::from(Vec::new());
        };
        let spare = first.clone();
        let mut first = Some(first);
        (0..len)
            .map(|_| {
                first
                    .take()
                    .or_else(|| source.next())
                    .unwrap_or_else(|| spare.clone())
            })
            .collect()
    }
}

/// Текстовый объект `BT … ET`.
#[derive(Default)]
pub(crate) struct TextObject {
    /// Глифы текстовой обтравки до `ET`.
    pub(crate) clip: ClipGlyphs,
    /// Ставился ли обтравочный режим `Tr` 4–7 в этом объекте.
    pub(crate) clipping: bool,
    /// Показан видимый глиф шрифта не Type 3: смена `Tr` 4–7 → 0–3 после него — жалоба
    /// gs (З2 брифа S1-18).
    pub(crate) shown: bool,
    /// Пункты стандарта, по которым положение текста ушло от положения gs со времени
    /// последней установки Tm от Tlm: следующий видимый глиф стоит не там, где у gs
    /// (бриф S1-18, шаг 5; все пункты, а не последний — ревью диффа шага 5, п. 3).
    pub(crate) moved: crate::text::Clauses,
}

/// Продолжение после вложенной области.
pub(crate) enum Cont<'d> {
    /// Показ текста: элементы, позиция, оператор для события в конце.
    Show(Box<crate::text::Show>),
    /// Ячейки паттернов после рисования.
    Cells(Vec<crate::ops::Cell<'d>>),
    /// Обводка `B`, `b` после плиток заливки узором-плиткой.
    Late(Box<crate::ops::LateStroke>),
    /// Печатные аннотации после содержимого страницы.
    Annotations(usize),
}

/// The key of skipping a repeat in `inks` (decision 9). It is opened opaque: the event sink builds
/// it with [`ScopeKey::call`]; the print pass of `ifpdf-inks` takes the same key as the census
/// (repeated review of the edits of part 1a of S1-44, Zh1).
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ScopeKey {
    pub(crate) level: Level,
    pub(crate) object: ObjId,
    pub(crate) code: u32,
    /// A frame without its own `/Resources`: the context of the frame and the gs context if it is
    /// not the page (part Ts6 of S1-50): F2 from F1 and from F1′ with different resources are
    /// different keys, otherwise the skip would carry away the Ts6 count and the finds at the
    /// callers.
    pub(crate) inherited: Option<(usize, Option<usize>)>,
    pub(crate) visible: bool,
    pub(crate) mode: Mode,
    pub(crate) fill: Option<(Option<ObjId>, usize)>,
    pub(crate) stroke: Option<(Option<ObjId>, usize)>,
    pub(crate) font: Option<usize>,
    pub(crate) size: bool,
    pub(crate) scale: bool,
    /// Beyond decision 9, what the features and the warnings of a repeat depend on: the colour
    /// families, the `Tr` mode, the degeneracy of the CTM.
    pub(crate) spaces: (&'static str, &'static str),
    pub(crate) render: u8,
    pub(crate) singular: bool,
    /// Only for the census ([`Repeats::Census`]; brief S1-9, R2): what else the facts of the repeat
    /// events depend on. For `inks` and `run` it is `None`: the `inks` key by content stays as
    /// before. On the heap: for `inks` and `separate` the field takes one pointer (diff review
    /// S1-9, item 3).
    pub(crate) census: Option<Box<CensusKey>>,
    /// The starts of the patterns of the fill and stroke colour, recursively ([`starts`]): the cell
    /// of such a colour is built from the start of the pattern, not from the drawing state (brief
    /// S1-73 P1, T5). `None` means there are no patterns with a start in the colour.
    pub(crate) starts: Option<Box<[StartKey]>>,
}

/// Поля ключа повтора, которые [`ScopeKey::of`] читает из состояния, — для начала узора
/// цвета (бриф S1-73 П1, Т5): номер и контекст узоров, семейства пространств, адрес
/// шрифта, `size`, `scale`, `Tr`, вырожденность CTM. Значений цвета нет, как в
/// [`ScopeKey`].
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct StartKey {
    fill: Option<(Option<ObjId>, usize)>,
    stroke: Option<(Option<ObjId>, usize)>,
    font: Option<usize>,
    size: bool,
    scale: bool,
    spaces: (&'static str, &'static str),
    render: u8,
    singular: bool,
}

/// Номер и контекст узора цвета: поле ключа повтора.
fn pattern_field(color: &crate::color::Color<'_>) -> Option<(Option<ObjId>, usize)> {
    color
        .pattern
        .as_ref()
        .map(|pattern| (pattern.id, pattern.context))
}

impl StartKey {
    fn of(state: &GState<'_>) -> StartKey {
        StartKey {
            fill: pattern_field(&state.fill),
            stroke: pattern_field(&state.stroke),
            font: state
                .text
                .font
                .as_ref()
                .map(|font| Arc::as_ptr(font) as usize),
            size: state.text.size != 0.0,
            scale: state.text.scale != 0.0,
            spaces: (state.fill.space.family(), state.stroke.space.family()),
            render: state.text.render,
            singular: state.ctm.singular(),
        }
    }
}

/// Начала узоров цвета заливки и обводки `state` и, рекурсивно, узоров цвета в этих
/// началах — без повторов по адресу, в порядке обхода (бриф S1-73 П1, Т5). Начало узора —
/// начало кадра, который ещё на стеке прогона: их не больше глубины прогона.
pub(crate) fn starts<'a, 'd>(state: &'a GState<'d>) -> Vec<&'a GState<'d>> {
    let mut out: Vec<&'a GState<'d>> = Vec::new();
    // Частый случай — цвет без узора: без выделения (ревью диффа П1, находка 6).
    if state.fill.pattern.is_none() && state.stroke.pattern.is_none() {
        return out;
    }
    let mut seen = BTreeSet::new();
    let mut stack = vec![state];
    while let Some(current) = stack.pop() {
        for color in [&current.fill, &current.stroke] {
            if let Some(pattern) = &color.pattern {
                let start: &'a GState<'d> = &pattern.start;
                if seen.insert(std::ptr::from_ref(start) as usize) {
                    out.push(start);
                    stack.push(start);
                }
            }
        }
    }
    out
}

impl ScopeKey {
    /// The fields of the key by the state `state` of the calling frame (decision 9 and beyond it),
    /// without the census field: one place for the key of the run ([`Run::key_for`], a mask group)
    /// and the key of the sink ([`ScopeKey::call`]).
    pub(crate) fn of(
        level: Level,
        object: ObjId,
        code: u32,
        inherited: Option<usize>,
        visible: bool,
        mode: Mode,
        state: &GState<'_>,
    ) -> ScopeKey {
        let pattern = pattern_field;
        let starts = starts(state);
        ScopeKey {
            level,
            object,
            code,
            inherited: inherited.map(|context| (context, None)),
            visible,
            mode,
            fill: pattern(&state.fill),
            stroke: pattern(&state.stroke),
            font: state
                .text
                .font
                .as_ref()
                .map(|font| Arc::as_ptr(font) as usize),
            size: state.text.size != 0.0,
            scale: state.text.scale != 0.0,
            spaces: (state.fill.space.family(), state.stroke.space.family()),
            render: state.text.render,
            singular: state.ctm.singular(),
            census: None,
            starts: (!starts.is_empty()).then(|| starts.into_iter().map(StartKey::of).collect()),
        }
    }

    /// The key of the repeat of a form for the event sink by the `Do` operator: `state` and
    /// `visible` of the event, `mask` is a call inside a soft mask group (`Mode::mask`). The fields
    /// are the same as in the key of the run of the form ([`ScopeKey::of`]); the form object and
    /// the chain of the caller are not yet known at `Do`: the sink holds them (here object 0, no
    /// chain). The numbers of the colour patterns and the address of the font are within the run of
    /// one page.
    pub fn call(state: &GState<'_>, visible: bool, mask: bool) -> ScopeKey {
        let mode = Mode {
            mask,
            ..Mode::default()
        };
        ScopeKey::of(Level::Form, ObjId::new(0, 0), 0, None, visible, mode, state)
    }

    /// An estimate of the bytes of the key in `never` and `done` for `held`: the entry of the set
    /// (`3 × ENTRY`), but not less than the key itself and its [`CensusKey`] on the heap (diff
    /// review S1-9, item 3). For `inks` the key is smaller than the entry, the estimate is as
    /// before.
    fn held(&self) -> usize {
        let census = self.census.as_ref().map_or(0, |census| {
            std::mem::size_of::<CensusKey>()
                + census.starts.len() * std::mem::size_of::<(Signature, Signature)>()
        });
        let starts = self
            .starts
            .as_ref()
            .map_or(0, |starts| starts.len() * std::mem::size_of::<StartKey>());
        (std::mem::size_of::<ScopeKey>() + census + starts).max(3 * crate::memo::ENTRY)
    }
}

/// Режим пропуска повторов прогона (бриф S1-9, Р2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Repeats {
    /// Полный прогон: повторы исполняются.
    Run,
    /// Краски: пропуск по ключу решения 9.
    Inks,
    /// Перепись: пропуск по ключу решения 9 и [`CensusKey`].
    Census,
}

/// Поля ключа переписи (бриф S1-9, Р2): подпись пространства заливки и обводки, корень
/// области, «внутри глифа Type 3, показанного в `Tr 3`/`Tr 7`».
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct CensusKey {
    pub(crate) fill: Signature,
    pub(crate) stroke: Signature,
    /// Корень области — аннотация, а не страница.
    pub(crate) annotation: bool,
    /// Вызывающий кадр — внутри глифа Type 3, показанного в `Tr 3`/`Tr 7`.
    pub(crate) glyph_hidden: bool,
    /// Подписи пространств заливки и обводки начал узоров цвета, в порядке [`starts`]
    /// (бриф S1-73 П1, Т5).
    pub(crate) starts: Vec<(Signature, Signature)>,
}

/// Подпись пространства цвета для ключа переписи: сравнение — O(1), без обхода имён
/// (повторное ревью брифа S1-9, п. 2).
#[derive(Clone, Debug)]
pub(crate) enum Signature {
    /// Пространство без имён красок: семейство и число компонент (`/N` у ICCBased), у
    /// Indexed и Pattern — ещё семейство и число компонент конечной базы.
    Fields {
        family: &'static str,
        components: usize,
        base: Option<(&'static str, usize)>,
    },
    /// Separation, DeviceN и Indexed или Pattern с такой базой — адрес `Arc`
    /// пространства: память по месту даёт один `Arc` на объект за прогон, а ключ держит
    /// `Arc`, так что адрес не переиспользуется.
    Named(Arc<ColorSpace>),
}

impl Signature {
    pub(crate) fn of(space: &Arc<ColorSpace>) -> Signature {
        let mut leaf: &ColorSpace = space;
        loop {
            match leaf {
                ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => {
                    return Signature::Named(space.clone());
                }
                ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                    leaf = base;
                }
                _ => break,
            }
        }
        let base = (!std::ptr::eq(leaf, &**space)).then(|| (leaf.family(), leaf.components()));
        Signature::Fields {
            family: space.family(),
            components: space.components(),
            base,
        }
    }

    fn rank(&self) -> Rank {
        match self {
            Signature::Fields {
                family,
                components,
                base,
            } => (0, family, *components, *base, 0),
            Signature::Named(space) => (1, "", 0, None, Arc::as_ptr(space) as usize),
        }
    }
}

/// Порядок подписи: вид, поля, адрес `Arc`.
type Rank = (
    u8,
    &'static str,
    usize,
    Option<(&'static str, usize)>,
    usize,
);

impl PartialEq for Signature {
    fn eq(&self, other: &Signature) -> bool {
        self.rank() == other.rank()
    }
}

impl Eq for Signature {}

impl PartialOrd for Signature {
    fn partial_cmp(&self, other: &Signature) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Signature {
    fn cmp(&self, other: &Signature) -> std::cmp::Ordering {
        self.rank().cmp(&other.rank())
    }
}

/// Кадр исполнения одного потока.
pub(crate) struct Frame<'d> {
    pub(crate) scope: ScopeData<'d>,
    pub(crate) level: Level,
    pub(crate) content: Arc<Content>,
    pub(crate) pos: usize,
    pub(crate) context: usize,
    /// Контекст по правилу gs (посадка Ц6 S1-50): свой словарь; у формы без своих
    /// `/Resources` — контекст gs вызывающего кадра; у привязанного кадра без своих —
    /// страница. Его читают модель gs (цепочка `/Default*`) и счёт Ц6.
    pub(crate) gs_context: usize,
    /// Ресурсы унаследованы: `Some(true)` — от страницы.
    pub(crate) inherited: Option<bool>,
    pub(crate) state: GState<'d>,
    pub(crate) saved: Vec<GState<'d>>,
    pub(crate) path: PathBuild,
    pub(crate) text: Option<TextObject>,
    pub(crate) operands: Vec<Object>,
    pub(crate) first: Option<usize>,
    pub(crate) dropped: bool,
    pub(crate) poisoned: bool,
    pub(crate) compat: usize,
    pub(crate) mode: Mode,
    pub(crate) cont: Option<Cont<'d>>,
    pub(crate) object: Option<ObjId>,
    pub(crate) key: Option<ScopeKey>,
    pub(crate) marks_at: (usize, u64),
    /// Операторов в кадре: `d0`/`d1` — первым в глифе.
    pub(crate) executed: u64,
    /// Номер кадра в прогоне: по нему шаг узнаёт свой кадр после исполнения.
    pub(crate) id: u64,
    /// Сегменты и узлы цепочки обтравки, с которыми кадр начался: своё — сверх них
    /// (учёт сегментов прогона, ревью диффа S1-12, п. 8).
    pub(crate) clip_base: (usize, usize),
    /// Вес операндов на стеке (`items` значений `ifpdf-cos`): сверх
    /// `operands.value_items` и 128 старшие отбрасываются (ревью диффа S1-12, п. 5;
    /// перепроверка, Н8).
    pub(crate) weight: usize,
    /// Оценка байтов операндов на стеке (`Spent::memory`).
    pub(crate) bytes: usize,
    /// Отброшены операнды сверх веса.
    pub(crate) heavy: bool,
    /// Состояние начала кадра: с ним сравнивается первая копия `q`; его же берёт узор,
    /// поставленный цветом в этом кадре ([`crate::PatternRef::start`]; бриф S1-73 П1, Т1).
    pub(crate) origin: Arc<GState<'d>>,
    /// Свои части состояния вызывающего кадра на входе в этот (`GState::own`: числа
    /// пунктира и байты): пока этот кадр исполняется, они в `Run::saved_dash` и
    /// `Run::below_state`.
    pub(crate) caller_state: (usize, usize),
    /// Начало исполняемого оператора (первый операнд): место его предупреждений.
    pub(crate) current: usize,
    /// Пространства `cs`/`CS` в ячейке неокрашенного паттерна: цвет не действует, но
    /// `scn` паттерна-шейдинга регистрирует его пространство, как gs (Р: В1).
    pub(crate) shadow: [Option<Arc<crate::color::ColorSpace>>; 2],
    /// «Брал у вызывающих» (S1-22, правка 4): поиск имени этого кадра или кадра над ним
    /// ушёл к вызывающим потокам — итог кадра зависит от вызывающих, а `ScopeKey` их не
    /// знает. При выходе ключ кадра — в `Run::never`, признак — вызывающему кадру, если
    /// тот не страница: по одному шагу на выход, без обхода кадров на каждом поиске.
    pub(crate) borrowed: bool,
    /// Кадр — глиф Type 3, показанный в `Tr 3`/`Tr 7`, или внутри такого (бриф S1-9,
    /// Р2): ставится в [`Run::enter`], наследуется вниз; поле ключа переписи.
    pub(crate) glyph_hidden: bool,
    /// `/Default*` по цепочке gs для этого кадра, по ключу (`DefaultKey::index`; бриф
    /// S1-34, Р10; ревью диффа С2): `None` — ещё не считан; считается при первом выборе
    /// Device-пространства в кадре или над ним и держится до выхода (`Run::gs_default`).
    pub(crate) gs_default: [Option<crate::space::GsDefault>; 3],
}

impl Frame<'_> {
    /// Сегменты, которые держит кадр сверх начала: открытый путь, повторы `W`, глифы
    /// текстовой обтравки и своя часть цепочки обтравки.
    fn segments(&self) -> usize {
        let text = self.text.as_ref().map_or(0, |text| text.clip.len());
        self.path.path.segments.len()
            + self.path.repeats
            + text
            + self.state.clip_segments.saturating_sub(self.clip_base.0)
    }

    /// Узлы своей части цепочки обтравки.
    fn nodes(&self) -> usize {
        self.state.clip_nodes.saturating_sub(self.clip_base.1)
    }

    /// Очистить стек операндов.
    pub(crate) fn clear_operands(&mut self) {
        self.operands.clear();
        self.weight = 0;
        self.bytes = 0;
        self.first = None;
    }

    /// Пунктир и компоненты цвета начала кадра: с ними сравнивается первая копия `q`.
    pub(crate) fn origin(&self) -> &GState<'_> {
        self.saved.last().unwrap_or(&*self.origin)
    }
}

/// Запись стека marked content.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark {
    pub(crate) hides: bool,
    pub(crate) serial: u64,
}

/// Новый кадр.
pub(crate) struct NewFrame<'d> {
    pub(crate) scope: ScopeData<'d>,
    pub(crate) level: Level,
    pub(crate) content: Arc<Content>,
    pub(crate) context: usize,
    pub(crate) inherited: Option<bool>,
    pub(crate) state: GState<'d>,
    pub(crate) mode: Mode,
    pub(crate) object: Option<ObjId>,
    pub(crate) key: Option<ScopeKey>,
}

pub(crate) struct Run<'i, 'd> {
    pub(crate) it: &'i Interpreter<'d>,
    pub(crate) page: &'i Page<'d>,
    pub(crate) sink: &'i mut dyn Sink,
    /// Исполнений ячеек по плиткам приёмника на странице (предел `tiles`).
    pub(crate) tiles: u64,
    pub(crate) skip_repeats: bool,
    /// The forced painting rules of this run ([`crate::Force`]); the counting passes
    /// drop nothing.
    pub(crate) force: crate::Force,
    /// Перепись: ключ повтора с [`CensusKey`] (бриф S1-9, Р2).
    pub(crate) census: bool,
    pub(crate) memo: Memo<'d>,
    pub(crate) inks: Registrar,
    pub(crate) frames: Vec<Frame<'d>>,
    pub(crate) marks: Vec<Mark>,
    /// Ёмкость пометок уровней у gs (`research/29` §2.4; замер З1 `nest_*`, `bmc*`): 100,
    /// растёт на 100, когда скрытый `BDC` уходит глубже; `EMC` глубже неё — жалоба gs,
    /// скрытый `BDC` глубже и после роста — gs падает. Предел реализации gs: рисуем по
    /// стандарту с `pdf.gs_limit` (решение 2026-11-27 о пределах gs).
    pub(crate) gs_marks: usize,
    pub(crate) serial: u64,
    pub(crate) hidden: usize,
    pub(crate) saves: usize,
    pub(crate) stopped: bool,
    pub(crate) forms: usize,
    pub(crate) done: BTreeSet<ScopeKey>,
    pub(crate) never: BTreeSet<ScopeKey>,
    pub(crate) page_context: usize,
    pub(crate) cache: crate::ops::Caches<'d>,
    /// Сколько кадров создано за прогон.
    pub(crate) made: u64,
    /// Сегменты кадров ниже верхнего: предел сегментов — на прогон, а не на кадр (ревью
    /// диффа S1-12, п. 8). Кадр ниже верхнего не меняется, пока не станет верхним.
    pub(crate) below: usize,
    /// Узлы обтравки кадров ниже верхнего (`Spent::memory`).
    pub(crate) below_nodes: usize,
    /// Вес и оценка байтов операндов отложенных показов (`Cont::Show`) кадров ниже
    /// верхнего: в пределе одного стека операндов (перепроверка ревью диффа, Н3).
    pub(crate) deferred: (usize, usize),
    /// Числа пунктира и оценка байтов копий в стеках `q` всех кадров: пунктиров — в
    /// пределе одного стека операндов (перепроверка ревью диффа, Н7).
    pub(crate) saved_dash: usize,
    pub(crate) saved_bytes: usize,
    /// Байты склейки частей `/Contents` (`Spent::memory`).
    pub(crate) joined: usize,
    /// Временная память последнего отказавшего разбора операнда (оценка
    /// [`crate::read::bound`]); входит в одну сверку памяти и обнуляется.
    pub(crate) transient: usize,
    /// Свои части текущих состояний кадров ниже верхнего (оценка памяти).
    pub(crate) below_state: usize,
    /// Пункты `pdf.by_standard` чтения текста, уже сказанные на странице.
    pub(crate) said: crate::text::Clauses,
    /// Пустой буфер операндов с ёмкостью от прошлого оператора: стек операндов кадра
    /// не выделяется заново на каждый оператор (бриф S1-37, Р8). В оценку памяти не
    /// входит, как и прежде: она считает операнды, а не ёмкость.
    pub(crate) spare: Vec<Object>,
    /// Покраски, где пространство по `/Default*` у gs другое (бриф S1-34, Р10; бриф S1-49,
    /// посадка 2).
    pub(crate) default_gs_differs: u64,
    /// Ячейки узора внутри ячейки того же объекта с другим началом ([`Outcome::pattern_nested`]).
    pub(crate) pattern_nested: u64,
    /// `gs` inside a text object whose `TK` differs from the current value and is ignored
    /// ([`crate::Outcome::tk_in_text`]).
    pub(crate) tk_in_text: u64,
    /// Счёт Ц6 (посадка Ц6 S1-50): поиски в форме без своих `/Resources` или в потоке над
    /// ней, где цепочка gs даёт не то, что по стандарту ([`crate::Outcome::form_resources_differs`]).
    pub(crate) form_resources_differs: u64,
    /// Кадров в стеке, чей контекст gs — не их контекст: проба Ц6 идёт, только если их
    /// больше нуля (ревью диффа Ц6, п. 1).
    pub(crate) gs_split: usize,
    /// Заменённые `/DefaultGray` и `/DefaultCMYK` с профилем (ICCBased, CalGray), раз на
    /// пространство: заметка `render.default_applied` (бриф S1-49, посадка 2).
    pub(crate) default_applied: Vec<(crate::space::DefaultKey, Arc<ColorSpace>)>,
    /// The ICCBased check of the census ([`crate::Interpreter::inks_measured_icc`]): `true` —
    /// the profile is not processed, its `/Alternate` registers plates (S1-50 C7).
    pub(crate) icc: Option<&'i mut dyn FnMut(&ColorSpace) -> bool>,
    /// The page group colour space ([`crate::Outcome::page_cs`]).
    pub(crate) page_cs: Option<Arc<ColorSpace>>,
}

/// The text of `pdf.by_standard` for `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` (brief S1-34,
/// R10; brief S1-49, part 2). The name is as before: the S1-34 tests rely on it.
pub const DEFAULT_RGB_BY_STANDARD: &str = "by the standard (ISO 32000-2 §8.6.5.6: /DefaultGray, /DefaultRGB, /DefaultCMYK are taken from the resources of the current stream; in a soft mask group /DefaultGray and /DefaultCMYK do not replace), gs differs: it looks for them along the chain of streams up to the page, skipping a Device space, an unfit one and the resources of a Type 3 glyph";

/// Байты имени для текстов: до 64 байт.
pub(crate) fn quoted(bytes: &[u8]) -> String {
    ifpdf_cos::quote(bytes)
}

impl<'i, 'd> Run<'i, 'd> {
    pub(crate) fn new(
        it: &'i Interpreter<'d>,
        page: &'i Page<'d>,
        sink: &'i mut dyn Sink,
        repeats: Repeats,
    ) -> Self {
        Run {
            it,
            page,
            sink,
            tiles: 0,
            // Режим gs: `/Default*` формы зависит от вызывающих (цепочка gs, бриф S1-34,
            // Р10; бриф S1-49, посадка 2) — повтор не пропускается.
            skip_repeats: repeats != Repeats::Run && !it.gs_mode,
            force: if repeats == Repeats::Run {
                it.force
            } else {
                it.force.counting()
            },
            census: repeats == Repeats::Census,
            memo: Memo::new(it.doc, it.options.limits),
            inks: Registrar::default(),
            frames: Vec::new(),
            marks: Vec::new(),
            gs_marks: 100,
            serial: 0,
            hidden: 0,
            saves: 0,
            stopped: false,
            forms: 0,
            done: BTreeSet::new(),
            never: BTreeSet::new(),
            page_context: 0,
            cache: crate::ops::Caches::default(),
            made: 0,
            below: 0,
            below_nodes: 0,
            deferred: (0, 0),
            saved_dash: 0,
            saved_bytes: 0,
            joined: 0,
            transient: 0,
            below_state: 0,
            said: crate::text::Clauses::default(),
            spare: Vec::new(),
            default_gs_differs: 0,
            pattern_nested: 0,
            tk_in_text: 0,
            form_resources_differs: 0,
            gs_split: 0,
            default_applied: Vec::new(),
            icc: None,
            page_cs: None,
        }
    }

    /// The ICCBased check of the census ([`Run::icc`]).
    pub(crate) fn with_icc(mut self, icc: &'i mut dyn FnMut(&ColorSpace) -> bool) -> Self {
        self.icc = Some(icc);
        self
    }

    /// Числа пунктира, которые держит сохранённое состояние (копия `q` или состояние
    /// вызывающего потока), — в пределе `operands.value_items` и 128 на прогон: иначе
    /// `[N чисел] 0 d q` × K держит K пунктиров (перепроверка ревью диффа, Н7).
    pub(crate) fn hold_dash(&mut self, dash: usize, place: Option<ObjId>) -> Result<(), Error> {
        self.saved_dash += dash;
        let cap = self.it.options.limits.operands.value_items + OPERANDS;
        if self.saved_dash > cap {
            return Err(limit(
                format!(
                    "page limit on dashes in saved states exceeded (q stacks and calling streams): more than {cap} numbers"
                ),
                place,
            ));
        }
        Ok(())
    }

    /// Прогон и работа — в том числе при отказе.
    pub(crate) fn execute(mut self) -> (Result<Outcome, Error>, Spent) {
        let result = self.drive();
        self.measure();
        let spent = self.memo.spent;
        match result {
            Ok(()) => (Ok(self.outcome()), spent),
            Err(error) => (Err(error), spent),
        }
    }

    fn drive(&mut self) -> Result<(), Error> {
        self.start()?;
        while !self.stopped && !self.frames.is_empty() {
            self.step()?;
        }
        Ok(())
    }

    /// Оценка памяти прогона сейчас: удержанное, прочитанные объекты, склейка и живые
    /// структуры; наибольшая — в `Spent::memory`.
    pub(crate) fn measure(&mut self) {
        let segment = 2 * (std::mem::size_of::<Segment>() + std::mem::size_of::<Span>());
        let node =
            2 * crate::memo::ENTRY + std::mem::size_of::<Clip>() + std::mem::size_of::<Path>();
        let frame = std::mem::size_of::<Frame<'_>>() + 2 * crate::memo::ENTRY;
        let (segments, nodes, operands, state) = match self.frames.last() {
            Some(top) => (
                top.segments(),
                top.nodes(),
                top.bytes,
                top.state.own(top.origin()).1,
            ),
            None => (0, 0, 0, 0),
        };
        let live = (self.below + segments) * segment
            + (self.below_nodes + nodes) * node
            + self.frames.len() * frame
            + self.marks.len() * std::mem::size_of::<Mark>()
            + self.saved_bytes
            + self.deferred.1
            + operands
            + self.joined
            + state
            + self.below_state
            + std::mem::take(&mut self.transient);
        let memory = self.memo.spent.held + self.memo.objects + live;
        if memory > self.memo.spent.memory {
            self.memo.spent.memory = memory;
        }
    }

    fn outcome(self) -> Outcome {
        let mut memo = self.memo;
        if self.default_gs_differs > 0 {
            // Раз на страницу (бриф S1-34, Р10): по стандарту `/Default*` — из ресурсов
            // текущего потока; gs ищет его по цепочке потоков к странице (замер Ш0.6).
            memo.notes.push(Warning {
                code: crate::BY_STANDARD,
                text: DEFAULT_RGB_BY_STANDARD.into(),
                object: self.page.id(),
                offset: None,
            });
        }
        memo.notes.finish();
        Outcome {
            warnings: memo.notes.warnings,
            repairs: memo.notes.repairs,
            features: memo.features,
            spent: memo.spent,
            default_gs_differs: self.default_gs_differs,
            pattern_nested: self.pattern_nested,
            tk_in_text: self.tk_in_text,
            form_resources_differs: self.form_resources_differs,
            default_applied: self.default_applied,
            page_cs: self.page_cs,
            inks: Inks {
                spots: self.inks.spots,
                dropped: self.inks.dropped,
                all: self.inks.all,
                capacity: self.inks.capacity,
                first: self.inks.first,
            },
        }
    }

    /// Кадр страницы: части `/Contents` одним потоком.
    fn start(&mut self) -> Result<(), Error> {
        let page = self.page;
        self.memo.page(page)?;
        for warning in page.warnings() {
            self.memo.notes.push(warning.clone());
        }
        self.page_context = self.memo.page_context(page)?;
        let read = page.contents()?;
        let parts = self.memo.absorb(read);
        let page_id = page.id().unwrap_or(ObjId::new(0, 0));
        let mut decoded = Vec::with_capacity(parts.len());
        // Склейка частей — копия: повторы одной части в `/Contents` памяти распаковки
        // не тратят, а склейку растят (ревью безопасности S1-12, п. 1). Её длина с
        // повторами — в пределах `decoded`.
        let mut joined = 0usize;
        for (index, part) in parts.iter().enumerate() {
            let bytes = self.memo.decode(part)?;
            if parts.len() > 1 {
                joined = joined.saturating_add(bytes.len()).saturating_add(1);
                if joined > self.it.options.limits.decoded {
                    return Err(limit(
                        "decompression limit exceeded: joining the /Contents parts with repeats",
                        page.id(),
                    ));
                }
            }
            let id = part.id().unwrap_or_else(|| part.holder());
            decoded.push((
                bytes,
                crate::events::StreamRef::Contents {
                    part: index as u32,
                    id,
                },
            ));
        }
        if parts.len() > 1 {
            self.joined = joined;
        }
        let content = Arc::new(Content::joined(
            decoded,
            crate::events::StreamRef::Object(page_id),
        ));
        let read = page.group()?;
        let mut inks = None;
        // `Force::opaque`: the page group is not announced.
        let group = match self.memo.absorb(read) {
            Some(value) if !self.force.opaque => {
                self.memo.hold(&value)?;
                let mut group = self.group(&value)?;
                if let Some(group) = &mut group {
                    inks = self.group_select(group, true, 0)?;
                }
                if let Some(group) = &group
                    && group.transparency
                {
                    self.memo.feature(Feature::PageGroup);
                    self.group_features(group, true);
                    self.page_cs = group.space.clone().or_else(|| group.color_space.clone());
                }
                group
            }
            _ => None,
        };
        let start = Matrix::start(self.it.options.device);
        let frame = NewFrame {
            scope: ScopeData::Page { group },
            level: Level::Page,
            content,
            context: self.page_context,
            inherited: None,
            state: GState::new(start),
            mode: Mode::default(),
            object: None,
            key: None,
        };
        self.enter(frame)?;
        if let Some(inks) = inks {
            self.register(&inks, 0)?;
        }
        Ok(())
    }

    /// Словарь `/Group` (Р3 п. 1 брифа S1-20): группа для любого словаря, признак
    /// `/S /Transparency` и пространства из `/CS` и `/ColorSpace` — отдельно. Признаки
    /// переписи ставит вызывающий ([`Run::group_features`]).
    pub(crate) fn group(&mut self, value: &Value) -> Result<Option<Group>, Error> {
        if value.dict().is_none() {
            return Ok(None);
        }
        let get = |memo: &mut Memo<'d>, key: &[u8]| -> Result<Option<Value>, Error> {
            match value.key(key) {
                Some(child) => crate::read::resolve(memo, child),
                None => Ok(None),
            }
        };
        let subtype = get(&mut self.memo, b"S")?;
        let transparency = subtype
            .as_ref()
            .and_then(Value::object)
            .and_then(Object::as_name)
            == Some(b"Transparency".as_slice());
        let flag = |found: Option<Value>| {
            found
                .as_ref()
                .and_then(Value::object)
                .is_some_and(|object| matches!(object, Object::Bool(true)))
        };
        let isolated = flag(get(&mut self.memo, b"I")?);
        let knockout = flag(get(&mut self.memo, b"K")?);
        let space = match get(&mut self.memo, b"CS")? {
            Some(found) => self.space_of(found)?.ok(),
            None => None,
        };
        let color_space = match get(&mut self.memo, b"ColorSpace")? {
            Some(found) => self.space_of(found)?.ok(),
            None => None,
        };
        Ok(Some(Group {
            value: value.clone(),
            transparency,
            isolated,
            knockout,
            space,
            color_space,
        }))
    }

    /// Признаки группы прозрачности страницы или формы: `/I`, `/K`, а у изолированной
    /// (группа страницы изолирована всегда, §11.4.7) — пространство без модели
    /// (`group_space`, решение координатора S1-20: CalRGB, CalGray, Lab, DeviceN и
    /// прочие, кроме DeviceGray, DeviceRGB, DeviceCMYK и ICCBased).
    pub(crate) fn group_features(&mut self, group: &Group, page: bool) {
        if group.isolated {
            self.memo.feature(Feature::GroupIsolated);
        }
        if group.knockout {
            self.memo.feature(Feature::GroupKnockout);
        }
        if page || group.isolated {
            let modeled = |space: &Option<Arc<ColorSpace>>| {
                space.as_deref().is_none_or(|space| {
                    matches!(
                        space,
                        ColorSpace::DeviceGray
                            | ColorSpace::DeviceRGB
                            | ColorSpace::DeviceCMYK
                            | ColorSpace::IccBased { .. }
                    )
                })
            };
            if !modeled(&group.space) || !modeled(&group.color_space) {
                self.memo.feature(Feature::GroupSpace);
            }
        }
    }

    pub(crate) fn frame(&self) -> Option<&Frame<'d>> {
        self.frames.last()
    }

    pub(crate) fn frame_mut(&mut self) -> Option<&mut Frame<'d>> {
        self.frames.last_mut()
    }

    /// Видно ли сейчас: стек marked content без скрывающих записей.
    pub(crate) fn visible(&self) -> bool {
        self.hidden == 0
    }

    /// Войти в область. Пропуск повтора в `inks` и ответ приёмника `Skip` — область не
    /// исполняется, `leave` приходит сразу. `Ok(true)` — кадр положен.
    pub(crate) fn enter(&mut self, new: NewFrame<'d>) -> Result<bool, Error> {
        if new.level != Level::Page && self.frames.len() > self.it.options.limits.depth {
            return Err(limit("page region nesting limit exceeded", new.object));
        }
        // Группы масок `inks` исполняет, как формы, с пропуском повторов: их признаки —
        // в переписи (Р3 п. 7 брифа S1-20), плашек они не дают (`Mode::mask`).
        let internal_skip = self.skip_repeats
            && new
                .key
                .as_ref()
                .is_some_and(|key| self.done.contains(key) && !self.never.contains(key));
        if internal_skip {
            return Ok(false);
        }

        match self.sink.enter(&new.scope.view()) {
            Flow::Continue => {}
            Flow::Skip => {
                self.sink.leave(&new.scope.view());
                return Ok(false);
            }
            Flow::Stop => {
                self.stopped = true;
                return Ok(false);
            }
        }
        // Ни область аннотации, ни её вид уровнем вложенности форм у gs не считаются:
        // вид с цепочкой из 511 форм рисуется, из 512 — нет, как цепочка в содержимом
        // страницы (Н4 ревью диффа S1-21, части 2; `z2_forms.py`).
        if new.level == Level::Form {
            self.forms += 1;
            if self.forms >= GS_FORMS {
                let at = self.place_of(new.object);
                self.memo.notes.push(Warning {
                    code: "pdf.gs_limit",
                    text: format!(
                        "no gs reference: form nesting of {GS_FORMS} and more: Ghostscript does not draw the page (P1); executed by the standard"
                    ),
                    object: at.0,
                    offset: at.1,
                });
            }
        }
        let top = self.marks.last().map_or(0, |mark| mark.serial);
        // Своя часть цепочки обтравки — сверх общей с вызывающим кадром; у кадра с новым
        // состоянием (группа мягкой маски, ячейка) общей части нет, кроме начальной.
        let (clip_base, caller_state) = match self.frames.last() {
            Some(parent) => {
                self.below += parent.segments();
                self.below_nodes += parent.nodes();
                (
                    (
                        new.state.clip_segments.min(parent.state.clip_segments),
                        new.state.clip_nodes.min(parent.state.clip_nodes),
                    ),
                    parent.state.own(parent.origin()),
                )
            }
            None => ((0, 0), (0, 0)),
        };
        // Состояние вызывающего кадра ждёт возврата, как копия `q`: его пунктир — в том
        // же пределе (перепроверка ревью диффа, Н7).
        self.below_state += caller_state.1;
        let place = self.place_of(new.object).0;
        self.hold_dash(caller_state.0, place)?;
        let glyph_hidden = self.frames.last().is_some_and(|parent| parent.glyph_hidden)
            || matches!(new.scope, ScopeData::Glyph { render: 3 | 7, .. });
        let origin = Arc::new(new.state.clone());
        // `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` потока разбираются при входе, как у
        // gs (бриф S1-34, Р10; замер Ш0.9; S1-49 §5): у глифа Type 3 и ячейки узора — нет.
        let entered = (!matches!(new.level, Level::Glyph | Level::Pattern)).then_some(new.context);
        // Контекст gs (посадка Ц6 S1-50): форма без своих `/Resources` — контекст gs
        // вызывающего, прочие — свой контекст кадра.
        let gs_context = if new.level == Level::Form && new.inherited.is_some() {
            self.caller_gs_context()
        } else {
            new.context
        };
        if gs_context != new.context {
            self.gs_split += 1;
        }
        self.frames.push(Frame {
            scope: new.scope,
            level: new.level,
            content: new.content,
            pos: 0,
            context: new.context,
            gs_context,
            inherited: new.inherited,
            state: new.state,
            saved: Vec::new(),
            path: PathBuild::default(),
            text: None,
            operands: Vec::new(),
            first: None,
            dropped: false,
            poisoned: false,
            compat: 0,
            mode: new.mode,
            cont: None,
            object: new.object,
            key: new.key,
            marks_at: (self.marks.len(), top),
            executed: 0,
            id: self.made,
            clip_base,
            caller_state,
            weight: 0,
            bytes: 0,
            heavy: false,
            origin,
            current: 0,
            shadow: [None, None],
            borrowed: false,
            glyph_hidden,
            gs_default: [None, None, None],
        });
        self.made += 1;
        self.measure();
        if let Some(context) = entered {
            self.entered_defaults(context)?;
        }
        Ok(true)
    }

    /// Поля ключа переписи по состоянию `state` новой области; вызывающий — верхний кадр.
    /// Корень — аннотация, если над кадром страницы лежит кадр аннотации: он всегда
    /// второй снизу (`Cont::Annotations`).
    pub(crate) fn census_key(&self, state: &GState<'d>) -> Option<Box<CensusKey>> {
        self.census.then(|| {
            Box::new(CensusKey {
                fill: Signature::of(&state.fill.space),
                stroke: Signature::of(&state.stroke.space),
                annotation: self
                    .frames
                    .get(1)
                    .is_some_and(|frame| frame.level == Level::Annotation),
                glyph_hidden: self.frame().is_some_and(|frame| frame.glyph_hidden),
                starts: starts(state)
                    .into_iter()
                    .map(|start| {
                        (
                            Signature::of(&start.fill.space),
                            Signature::of(&start.stroke.space),
                        )
                    })
                    .collect(),
            })
        })
    }

    fn place_of(&self, object: Option<ObjId>) -> (Option<ObjId>, Option<usize>) {
        match self.frame() {
            Some(frame) => {
                let pos = frame.content.pos(frame.current);
                (Some(pos.stream.id()), Some(pos.offset as usize))
            }
            None => (object, None),
        }
    }

    /// Предупреждение в месте `at` текущего кадра.
    pub(crate) fn note(&mut self, code: &'static str, text: impl Into<String>, at: usize) {
        let (object, offset) = match self.frame() {
            Some(frame) => {
                let pos = frame.content.pos(at);
                (Some(pos.stream.id()), Some(pos.offset as usize))
            }
            None => (self.page.id(), None),
        };
        if code == "pdf.gs_repair" {
            self.memo.feature(Feature::GsRepair);
        }
        self.memo.notes.push(Warning {
            code,
            text: text.into(),
            object,
            offset,
        });
    }

    /// Класс 2 и А: `pdf.content`.
    pub(crate) fn content(&mut self, text: impl Into<String>, at: usize) {
        self.note("pdf.content", text, at);
    }

    /// Класс Г: `pdf.gs_repair`, оператор пропускается.
    pub(crate) fn repair(&mut self, text: impl Into<String>, at: usize) {
        self.note("pdf.gs_repair", text, at);
    }

    /// Класс Гп: `pdf.gs_accepted` — починка gs, принятая решением Ильи по виду
    /// (решение 2026-11-28): читаем как gs, запись — в `warnings`, страница не отказывает.
    pub(crate) fn accepted(&mut self, text: impl Into<String>, at: usize) {
        self.note("pdf.gs_accepted", text, at);
    }

    /// Класс 1≠: `pdf.gs_reading`.
    pub(crate) fn reading(&mut self, text: impl Into<String>, at: usize) {
        self.note("pdf.gs_reading", text, at);
    }

    /// Один шаг: продолжение или лексема верхнего кадра.
    ///
    /// Байты, которые шаг провёл через лексер (пробелы, комментарии, лексема, значение
    /// операнда, данные встроенного изображения), идут в `spent.bytes`: повтор формы
    /// стоит пропорционально её размеру (ревью безопасности S1-12, п. 3).
    fn step(&mut self) -> Result<(), Error> {
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        if let Some(cont) = frame.cont.take() {
            return self.resume(cont);
        }
        let (id, from, len) = (frame.id, frame.pos, frame.content.len());
        let index = self.frames.len() - 1;
        self.token()?;
        // Кадр шага снимается только в конце своего потока; новые кладутся сверху.
        let to = match self.frames.get(index) {
            Some(frame) if frame.id == id => frame.pos,
            _ => len,
        };
        self.lexed(to.saturating_sub(from))
    }

    /// Учёт байтов лексера.
    pub(crate) fn lexed(&mut self, bytes: usize) -> Result<(), Error> {
        let spent = &mut self.memo.spent;
        spent.bytes = spent.bytes.saturating_add(bytes as u64);
        if spent.bytes > self.it.options.limits.bytes {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(frame.pos).stream.id());
            return Err(limit("page lexer byte limit exceeded", place));
        }
        Ok(())
    }

    /// Учёт показанного глифа.
    pub(crate) fn glyph(&mut self) -> Result<(), Error> {
        let spent = &mut self.memo.spent;
        spent.glyphs += 1;
        if spent.glyphs > self.it.options.limits.glyphs {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(frame.pos).stream.id());
            return Err(limit("page glyph limit exceeded", place));
        }
        Ok(())
    }

    /// Лексема верхнего кадра.
    fn token(&mut self) -> Result<(), Error> {
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        let content = frame.content.clone();
        let bytes: &[u8] = &content.bytes;
        let mut lexer = Lexer::new(bytes, frame.pos);
        let token = match lexer.next() {
            Ok(Some(token)) => token,
            Ok(None) => {
                frame.pos = bytes.len();
                return self.finish();
            }
            Err(error) => {
                // Незакрытая строка: до конца потока.
                let at = error.offset.unwrap_or(frame.pos);
                frame.pos = bytes.len();
                frame.clear_operands();
                if content.in_last_part(at) {
                    self.content(
                        "unclosed string at the end of the stream dropped (class 2)",
                        at,
                    );
                } else {
                    self.repair("string cut by a boundary of the /Contents parts", at);
                }
                return Ok(());
            }
        };
        match token.kind {
            TokenKind::Word => {
                let word = token.bytes(bytes);
                match word {
                    b"true" | b"false" | b"null" => self.operand(&content, lexer, token),
                    b"BI" => {
                        if let Some(frame) = self.frames.last_mut() {
                            frame.pos = token.span.end;
                            frame.current = token.span.start;
                        }
                        self.inline_image(&content, token.span.start)
                    }
                    _ => {
                        if let Some(frame) = self.frames.last_mut() {
                            frame.pos = token.span.end;
                        }
                        self.operator(word, token.span.start, token.span.end)
                    }
                }
            }
            TokenKind::Number
            | TokenKind::Name
            | TokenKind::LiteralString
            | TokenKind::HexString
            | TokenKind::ArrayOpen
            | TokenKind::DictOpen => self.operand(&content, lexer, token),
            TokenKind::ArrayClose
            | TokenKind::DictClose
            | TokenKind::BraceOpen
            | TokenKind::BraceClose => {
                if let Some(frame) = self.frames.last_mut() {
                    frame.pos = token.span.end;
                }
                self.operator(token.bytes(bytes), token.span.start, token.span.end)
            }
        }
    }

    /// Операнд на стек: правила значений `ifpdf-cos`, последние 128.
    fn operand(
        &mut self,
        content: &Arc<Content>,
        mut lexer: Lexer<'_>,
        token: Token,
    ) -> Result<(), Error> {
        let start = token.span.start;
        let string = matches!(token.kind, TokenKind::LiteralString | TokenKind::HexString);
        let token_end = token.span.end;
        let limits = self.it.options.limits.operands;
        let result = ifpdf_cos::operand(&mut lexer, token, &limits);
        let end = lexer.position();
        if result.is_err() {
            // Отказавший разбор успел построить часть значения: элементов не больше
            // предела и не больше прочитанных байтов.
            let items = limits.value_items.min(end.saturating_sub(start) + 1);
            self.transient = self.transient.max(crate::read::bound(items));
        }
        match result {
            Ok((object, warnings)) => {
                for warning in warnings {
                    let at = warning.offset.unwrap_or(start);
                    self.note(warning.code, warning.text, at);
                }
                if string && content.crosses(start, token_end) {
                    self.repair("string cut by a boundary of the /Contents parts", start);
                    if let Some(frame) = self.frames.last_mut() {
                        frame.poisoned = true;
                    }
                }
                let Some(frame) = self.frames.last_mut() else {
                    return Ok(());
                };
                frame.pos = end;
                if frame.first.is_none() {
                    frame.first = Some(start);
                }
                // Новый операнд разобран, пока старые ещё на стеке: наибольшее до
                // отбрасывания идёт в сверку памяти, даже если отброшенного оператор не
                // увидит.
                let (items, bytes) = crate::read::measure(&object);
                let peak = frame.bytes + bytes;
                if frame.operands.len() >= OPERANDS {
                    let old = frame.operands.remove(0);
                    let (items, bytes) = crate::read::measure(&old);
                    frame.weight = frame.weight.saturating_sub(items);
                    frame.bytes = frame.bytes.saturating_sub(bytes);
                    frame.dropped = true;
                }
                // Вес стека — в пределах одного операнда и 128 скаляров: K операндов по
                // `value_items` иначе держали бы K × предел (ревью диффа S1-12, п. 5), а
                // операнд после самого большого допустимого массива не сбрасывает его
                // (перепроверка, Н8).
                frame.weight += items;
                frame.bytes += bytes;
                frame.operands.push(object);
                while frame.weight > limits.value_items + OPERANDS && frame.operands.len() > 1 {
                    let old = frame.operands.remove(0);
                    let (items, bytes) = crate::read::measure(&old);
                    frame.weight = frame.weight.saturating_sub(items);
                    frame.bytes = frame.bytes.saturating_sub(bytes);
                    frame.heavy = true;
                }
                self.transient = self.transient.max(peak);
                Ok(())
            }
            Err(error) if error.kind == ErrorKind::Limit => {
                let pos = content.pos(error.offset.unwrap_or(start));
                Err(Error {
                    object: Some(pos.stream.id()),
                    offset: Some(pos.offset as usize),
                    ..error
                })
            }
            Err(error) => {
                let at = error.offset.unwrap_or(start);
                let at_end = end >= content.len();
                if let Some(frame) = self.frames.last_mut() {
                    frame.pos = end.max(token_end);
                }
                if at_end && content.in_last_part(start) {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.clear_operands();
                    }
                    self.content(
                        "unclosed array or dictionary at the end of the stream dropped (class 2)",
                        start,
                    );
                } else {
                    self.repair(format!("operand not parsed: {}", error.message), at);
                    if let Some(frame) = self.frames.last_mut() {
                        frame.poisoned = true;
                    }
                }
                Ok(())
            }
        }
    }

    /// Оператор: счёт, операнды, исполнение.
    fn operator(&mut self, name: &[u8], from: usize, to: usize) -> Result<(), Error> {
        let limits = self.it.options.limits;
        self.memo.spent.operators += 1;
        if self.memo.spent.operators > limits.operators {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(from).stream.id());
            return Err(limit("page operator limit exceeded", place));
        }
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        let mut operands = std::mem::replace(&mut frame.operands, std::mem::take(&mut self.spare));
        let operand_bytes = frame.bytes;
        frame.weight = 0;
        frame.bytes = 0;
        let first = frame.first.take().unwrap_or(from);
        let dropped = std::mem::replace(&mut frame.dropped, false);
        let heavy = std::mem::replace(&mut frame.heavy, false);
        let poisoned = std::mem::replace(&mut frame.poisoned, false);
        frame.executed += 1;
        frame.current = first;
        let at = At { from: first, to };
        if poisoned {
            self.repair(
                format!("operator {} skipped: operand not parsed", quoted(name)),
                from,
            );
            return Ok(());
        }
        if dropped {
            self.content(
                format!(
                    "more than {OPERANDS} operands before {}: the earliest dropped (class 2)",
                    quoted(name)
                ),
                from,
            );
        }
        if heavy {
            self.content(
                format!(
                    "operands before {} exceed {} elements together: the earliest dropped (class 2)",
                    quoted(name),
                    self.it.options.limits.operands.value_items + OPERANDS
                ),
                from,
            );
        }
        // Операнды живут, пока оператор исполняется: сверка после него их видит.
        self.transient = self.transient.max(operand_bytes);
        let result = self.dispatch(name, &mut operands, at);
        operands.clear();
        self.spare = operands;
        self.measure();
        result
    }

    /// Событие оператора с состоянием верхнего кадра.
    pub(crate) fn emit(&mut self, name: &[u8], operands: &[Object], at: At) {
        let visible = self.visible();
        let Some(frame) = self.frames.last() else {
            return;
        };
        let span = frame.content.span(at.from, at.to);
        let flow = self.sink.operator(&Operator {
            name,
            operands,
            span,
            state: &frame.state,
            visible,
            compat: frame.compat > 0,
        });
        if flow == Flow::Stop {
            self.stopped = true;
        }
    }

    /// Whether the drop rules of [`crate::Force`] take the operator `what` of the top
    /// frame. Inside a tiling pattern cell nothing is dropped.
    pub(crate) fn drops(&self, what: Dropped) -> bool {
        let force = self.force;
        if !(force.drop_vector || force.drop_image || force.drop_text) {
            return false;
        }
        if self
            .frames
            .iter()
            .any(|frame| frame.level == Level::Pattern)
        {
            return false;
        }
        match what {
            Dropped::Vector => force.drop_vector,
            Dropped::Image => force.drop_image,
            Dropped::TextClip => force.drop_text,
            Dropped::Text { type3 } => {
                force.drop_text
                    || (force.drop_vector
                        && !type3
                        && self
                            .frame()
                            .is_some_and(|frame| matches!(frame.state.text.render, 1 | 2 | 5 | 6)))
            }
        }
    }

    /// Событие рисования. `false` — the operator is dropped by [`crate::Force`]: it
    /// paints nothing and no tiling cell runs for it; a dropped path with a clip still
    /// reaches the sink, as a path that paints nothing.
    pub(crate) fn paint(&mut self, kind: PaintKind<'_>, spans: &[Span]) -> bool {
        let (kind, painted) = match kind {
            PaintKind::Path {
                path,
                fill,
                stroke,
                clip,
            } if (fill.is_some() || stroke) && self.drops(Dropped::Vector) => {
                if clip.is_none() {
                    return false;
                }
                let kept = PaintKind::Path {
                    path,
                    fill: None,
                    stroke: false,
                    clip,
                };
                (kept, false)
            }
            PaintKind::Shading { .. } if self.drops(Dropped::Vector) => return false,
            PaintKind::Image(_) if self.drops(Dropped::Image) => return false,
            PaintKind::Text { font, .. }
                if self.drops(Dropped::Text {
                    type3: font.type3.is_some(),
                }) =>
            {
                return false;
            }
            kind => (kind, true),
        };
        let visible = self.visible() && !self.frame().is_some_and(|frame| frame.mode.paint_off);
        let Some(frame) = self.frames.last() else {
            return painted;
        };
        let Some(resources) = self.memo.resources(frame.context) else {
            return painted;
        };
        let flow = self.sink.paint(&Paint {
            kind,
            state: &frame.state,
            visible,
            spans,
            resources,
        });
        if flow == Flow::Stop {
            self.stopped = true;
        }
        painted
    }

    /// Span отрезка верхнего кадра.
    pub(crate) fn span(&self, at: At) -> Option<Span> {
        self.frame().map(|frame| frame.content.span(at.from, at.to))
    }

    /// Конец потока верхнего кадра.
    fn finish(&mut self) -> Result<(), Error> {
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        let end = frame.content.len();
        let level = frame.level;
        let page = level == Level::Page;
        let open_path = frame.path.open();
        let open_text = frame.text.is_some();
        let unbalanced = !frame.saved.is_empty();
        let leftover = !frame.operands.is_empty();
        frame.clear_operands();
        let compat = frame.compat;
        let open_marks = self.marks.len() > frame.marks_at.0;
        if leftover {
            self.content(
                "operands without an operator at the end of the stream (class 2)",
                end,
            );
        }
        if open_path {
            self.content(
                "unclosed path at the end of the stream is not drawn (class 2)",
                end,
            );
        }
        if compat > 0 {
            self.content("BX without EX (class 2)", end);
        }
        if open_marks && cached(level, frame_d1(&self.frames)) {
            self.repair(
                "BMC/BDC without EMC in a pattern cell, a d1 glyph or a soft mask group: in gs the result depends on the cache (measurement Z1 item 14; diff review of part 1, item 2; as the decision of 2026-11-28 on search below the frame)",
                end,
            );
        }
        if open_marks {
            if page {
                self.content(
                    "BMC/BDC without EMC at the end of the page content: in effect to the end of the page, and on annotations (§14.6, class 2)",
                    end,
                );
            } else {
                self.content(
                    "BMC/BDC without EMC at the end of the region stream: in effect further in the calling stream (§14.6, class 2)",
                    end,
                );
            }
        }
        if open_text {
            if page {
                self.content(
                    "BT without ET at the end of the page content (class A): as with ET",
                    end,
                );
            } else {
                self.repair("BT without ET at the end of the region stream", end);
            }
            crate::text::close_text(self, end)?;
        }
        if unbalanced {
            if page {
                self.content(
                    "q without Q at the end of the page content (class A): the picture does not depend on the repair",
                    end,
                );
            } else {
                self.repair("q without Q at the end of the region stream", end);
            }
        }
        if page && self.it.options.annotations {
            // Печатные аннотации — после содержимого страницы, в том же кадре.
            if let Some(frame) = self.frames.last_mut()
                && frame.level == Level::Page
                && !matches!(frame.cont, Some(Cont::Annotations(_)))
            {
                frame.cont = Some(Cont::Annotations(0));
                frame.path = PathBuild::default();
                frame.text = None;
                return Ok(());
            }
        }
        self.leave()
    }

    /// Выйти из верхней области.
    pub(crate) fn leave(&mut self) -> Result<(), Error> {
        let Some(frame) = self.frames.pop() else {
            return Ok(());
        };
        if let Some(top) = self.frames.last() {
            self.below = self.below.saturating_sub(top.segments());
            self.below_nodes = self.below_nodes.saturating_sub(top.nodes());
        }
        self.saved_dash = self.saved_dash.saturating_sub(frame.caller_state.0);
        self.below_state = self.below_state.saturating_sub(frame.caller_state.1);
        for state in &frame.saved {
            self.saved_dash = self.saved_dash.saturating_sub(state.saved_dash);
            self.saved_bytes = self.saved_bytes.saturating_sub(state.saved_bytes);
        }
        self.saves = self.saves.saturating_sub(frame.saved.len());
        if frame.level == Level::Form {
            self.forms = self.forms.saturating_sub(1);
        }
        if frame.gs_context != frame.context {
            self.gs_split = self.gs_split.saturating_sub(1);
        }
        let top = self.marks.last().map_or(0, |mark| mark.serial);
        self.sink.leave(&frame.scope.view());
        // Итог кадра зависит от вызывающих — и итог вызывающего кадра (S1-22, правка 4).
        if frame.borrowed
            && let Some(caller) = self.frames.last_mut()
            && caller.level != Level::Page
        {
            caller.borrowed = true;
        }
        // Ключи пропуска повтора — в счёт удержанного: их столько, сколько разных
        // входов в области, а это ограничено лишь операторами.
        if let Some(key) = frame.key {
            let marks = (self.marks.len(), top) != frame.marks_at;
            let held = key.held();
            if (marks || frame.borrowed) && self.never.insert(key.clone()) {
                self.memo.retain(held, frame.object)?;
            }
            if self.done.insert(key) {
                self.memo.retain(held, frame.object)?;
            }
        }
        Ok(())
    }

    /// Продолжение верхнего кадра.
    fn resume(&mut self, cont: Cont<'d>) -> Result<(), Error> {
        match cont {
            Cont::Show(show) => {
                let (items, bytes) = show.weight();
                self.deferred.0 = self.deferred.0.saturating_sub(items);
                self.deferred.1 = self.deferred.1.saturating_sub(bytes);
                crate::text::resume(self, *show)
            }
            Cont::Cells(cells) => crate::ops::cells(self, cells),
            Cont::Late(late) => crate::ops::late_stroke(self, *late),
            Cont::Annotations(next) => self.annotation(next),
        }
    }

    /// Аннотация `next` и продолжение со следующей.
    fn annotation(&mut self, next: usize) -> Result<(), Error> {
        let list = self.memo.annotations(self.page)?;
        let Some(annotation) = list.get(next) else {
            return self.leave();
        };
        if let Some(frame) = self.frames.last_mut() {
            frame.cont = Some(Cont::Annotations(next + 1));
        }
        crate::ops::annotation(self, annotation.clone(), next)
    }

    /// Встроенное изображение `BI … ID … EI` (§8.9.7).
    fn inline_image(&mut self, content: &Arc<Content>, bi: usize) -> Result<(), Error> {
        crate::ops::inline_image(self, content, bi)
    }

    /// Учёт сегментов: путь, цепочка обтравки и глифы текстовой обтравки.
    pub(crate) fn segments(&mut self) -> Result<(), Error> {
        self.segments_with(0)
    }

    /// Учёт сегментов с `extra` ещё не добавленными: все кадры прогона вместе.
    pub(crate) fn segments_with(&mut self, extra: usize) -> Result<(), Error> {
        let Some(frame) = self.frames.last() else {
            return Ok(());
        };
        let count = self
            .below
            .saturating_add(frame.segments())
            .saturating_add(extra);
        if count > self.memo.spent.segments {
            self.memo.spent.segments = count;
        }
        if count > self.it.options.limits.segments {
            let place = frame.content.pos(frame.pos).stream.id();
            return Err(limit("page segment limit exceeded", Some(place)));
        }
        Ok(())
    }

    /// Добавить узел обтравки к состоянию верхнего кадра.
    pub(crate) fn push_clip(&mut self, clip: Clip, segments: usize) -> Result<(), Error> {
        let mut nodes = 0;
        let mut place = None;
        if let Some(frame) = self.frames.last_mut() {
            frame.state.clip = Arc::new(clip);
            frame.state.clip_segments += segments;
            frame.state.clip_nodes += 1;
            nodes = frame.nodes();
            place = Some(frame.content.pos(frame.pos).stream.id());
        }
        self.memo.feature(Feature::ClipPath);
        // Узел без сегментов (текстовая обтравка без глифов) предел сегментов не
        // держит: `BT 7 Tr ET` × N — N узлов. Узлы всех кадров — в том же пределе
        // отдельным счётом (перепроверка ревью диффа, к Н5).
        if self.below_nodes.saturating_add(nodes) > self.it.options.limits.segments {
            return Err(limit("page clip node limit exceeded", place));
        }
        self.segments()
    }

    /// Прямоугольник BBox как путь.
    pub(crate) fn rect_path(rect: &Rect) -> Path {
        Path {
            segments: vec![Segment::Rect(
                rect.left,
                rect.bottom,
                rect.right - rect.left,
                rect.top - rect.bottom,
            )],
        }
    }
}

/// Кадр, чьё содержимое gs исполняет не на месте: ячейка узора и глиф `d1` берутся из
/// кеша при повторе (`research/29` §2.6; замер З1 п. 14 — `pattern_leak`,
/// `type3_leak_d1`), группа мягкой маски — при `gs` (ревью диффа части 1, п. 2: у gs
/// первое рисование после `gs` видно). Протечка marked content из него — починка gs.
pub(crate) fn cached(level: Level, d1: bool) -> bool {
    matches!(level, Level::Pattern | Level::Mask) || (level == Level::Glyph && d1)
}

/// Глиф `d1` в верхнем кадре.
pub(crate) fn frame_d1(frames: &[Frame<'_>]) -> bool {
    frames.last().is_some_and(|frame| frame.mode.d1)
}
