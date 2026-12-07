//! Проход и сбор (бриф S1-55, Р4): один прогон интерпретатора на страницу; места
//! операторов текста, матрицы глифов M = Trm × CTM⁻¹, исполненные потоки, отказы П1.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use ifpdf_content::edit::{OpRecord, OpTarget, each_operator};
use ifpdf_content::{
    Flow, Font, FontKind, GState, Lookup, Operator, Paint, PaintKind, Scope, Segment, Sink, Span,
    StreamRef,
};
use ifpdf_font::{Fonts, Format, Outline, Refusal};
use ifpdf_model::{Body, Category, Document, ObjId, Object};

use crate::{Error, Invisible, Place, Report, TextPaths, Unembedded, codes};

/// Оператор рисования пути: заливка (режимы 0, 4), обводка (1, 5; 2, 6 при det(M) = 0
/// или глифе из одних точек), заливка и обводка (2, 6; Т4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Op {
    Fill,
    Stroke,
    FillStroke,
}

/// Что рисует глиф на месте показа.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Piece {
    /// Байты как есть (операнды `"` и `TD`).
    Bytes(Vec<u8>),
    /// Форма глифа: индекс формы и M.
    Form(usize, [f64; 6]),
    /// Форма обводки: индекс формы и сдвиг M (Р6, Т3).
    Stroke(usize, [f64; 2]),
    /// Путь на месте: контур, Outline::matrix × M, оператор; при обводке — и точки
    /// контура (Т19).
    Path(Arc<Outline>, [f64; 6], Op),
    /// Обтравка на месте `ET`: контуры с Outline::matrix × M, затем `W n`.
    Clip(Vec<(Arc<Outline>, [f64; 6])>),
}

/// Замена места: куски и наибольший модуль CTM места (Т10).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Site {
    pub pieces: Vec<Piece>,
    pub ctm: f64,
}

/// Форма обводки (Р6): контур × Outline::matrix × L, точки, оператор.
#[derive(Clone, Debug)]
pub(crate) struct Stroke {
    pub outline: Arc<Outline>,
    /// L — линейная часть M первого вызова.
    pub linear: [f64; 4],
    pub op: Op,
    /// Наибольший модуль CTM по вызовам (Т10).
    pub ctm: f64,
    /// Наибольшее по вызовам w/2 · max(предел среза, √2): запас `/BBox`.
    pub reach: f64,
}

/// Новая форма: глифа (П1), обводки (П2) или глифа Type 3 (П3).
#[derive(Clone, Debug)]
pub(crate) enum Form {
    Glyph(Arc<Outline>),
    Stroke(Stroke),
    Type3(Type3Form),
}

/// Ключ формы: глифа — `Outline::key`; обводки — ещё L в 10 знаках (предел знаков `cm`,
/// Т10) и оператор; Type 3 — шрифт и поток `CharProcs` (бриф П3, п. 4).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FormKey {
    Glyph(ifpdf_font::OutlineKey),
    Stroke(ifpdf_font::OutlineKey, [i64; 4], Op),
    Type3(T3Key, ObjId),
}

/// Шрифт Type 3 (бриф П3, п. 4): номер словаря; у прямого словаря — держатель и имя.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum T3Key {
    Object(ObjId),
    Direct(ObjId, Vec<u8>),
}

/// Лексический проход потока `CharProcs` (бриф П3, пп. 4–9): рамка `d1` (нормализованная;
/// `None` — `d0`) и отрезки потока, которые в форму не пишутся (первый оператор, п. 7).
#[derive(Clone, Debug)]
pub(crate) struct Lex {
    pub d1: Option<[f64; 4]>,
    pub cut: Vec<(u64, u64)>,
}

/// Форма глифа Type 3 (бриф П3, пп. 4–6).
#[derive(Clone, Debug)]
pub(crate) struct Type3Form {
    pub font: T3Key,
    pub proc: ObjId,
    /// `FontMatrix` шрифта как есть.
    pub matrix: Object,
    /// `/Resources` шрифта: ссылка, прямой словарь (один новый объект на шрифт) или нет.
    pub resources: Option<Object>,
    pub lex: Lex,
}

/// Собранное по документу.
#[derive(Default)]
pub(crate) struct Collected {
    /// Поток → место → варианты замены (по вызовам, без повторов).
    pub sites: BTreeMap<ObjId, BTreeMap<Span, Vec<Site>>>,
    /// Формы по первому вхождению.
    pub forms: Vec<Form>,
    pub form_index: BTreeMap<FormKey, usize>,
    /// Потоки, где пишется `Do`, → формы (для словарей ресурсов, Р6).
    pub uses: BTreeMap<ObjId, BTreeSet<usize>>,
    /// Потоки, исполненные проходом.
    pub executed: BTreeSet<ObjId>,
    /// Потоки частей `/Contents` → страницы (с 1).
    pub contents: BTreeMap<ObjId, BTreeSet<usize>>,
    /// Исполненные потоки → страницы (с 1), на которых проход их исполнял.
    pub pages: BTreeMap<ObjId, BTreeSet<usize>>,
    pub memory: usize,
    pub segments: usize,
    /// Потоки `CharProcs`, рисовавшие хоть в одном вызове режимов 0, 1, 2, 4, 5, 6.
    pub t3_drew: BTreeSet<ObjId>,
    /// Рамка рисования потока `CharProcs` в пространстве глифа по всем вызовам этих
    /// режимов (рамка `d0`, п. 6).
    pub t3_ext: BTreeMap<ObjId, [f64; 4]>,
    /// Лексический проход по (шрифт, поток `CharProcs`).
    pub t3_lex: BTreeMap<(T3Key, ObjId), Lex>,
    /// Словари шрифтов Type 3, показы которых переведены: их `/Resources` — по Р7.
    pub type3_fonts: BTreeSet<ObjId>,
}

pub(crate) struct Pass<'d, 'l, 'c> {
    pub doc: &'d Document,
    pub fonts: Fonts<'d, 'l>,
    pub plan: &'c TextPaths,
    pub limits: &'c crate::Limits,
    pub page: usize,
    pub out: &'c mut Collected,
    pub report: &'c mut Report,
    pub error: Option<Error>,
    /// Рисования незаконченного показа: куски строятся на событии его оператора, по
    /// истинному режиму (бриф П2, п. 1).
    draws: Vec<Draw>,
    /// Глифов в `draws`.
    drawn: usize,
    outlines: HashMap<(usize, u32), Option<Arc<Outline>>>,
    /// Есть ли у потока свои `/Resources`; нет (форма, ячейка, вид без них) — путь на
    /// месте вместо `Do` (Т3).
    own: BTreeMap<ObjId, bool>,
    /// Открытый текстовый объект: условие Р12, Т17, обтравка.
    text: Option<TextObject>,
    xobject: Option<ObjId>,
    extgstate: Option<ObjId>,
    substituted: BTreeSet<usize>,
    pub objects: Vec<(ObjId, u64, u64)>,
    open: Option<(ObjId, u64)>,
    /// Состояние потоков-вызывающих (`enter` — сохранить, `leave` — вернуть): рисования
    /// незаконченного показа и открытый текстовый объект принадлежат своему потоку.
    /// Ячейку узора-плитки интерпретатор исполняет посреди показа, после пачки глифов
    /// (S1-49, посадка 3), и её операторы не должны забирать рисования показа.
    callers: Vec<Caller>,
    /// Глифов и контуров обтравки в `callers` — тоже в пределе памяти сбора (`hold`).
    held_below: usize,
    /// Имя последнего найденного шрифта (`Tf`): ключ прямого словаря Type 3.
    font_name: Vec<u8>,
    /// Вход в глиф Type 3 после рисования показа: CTM⁻¹ глифа и поток `CharProcs`.
    pending: Option<(Option<[f64; 6]>, Option<ObjId>)>,
    /// Открытые вызовы глифов Type 3.
    glyph_calls: Vec<Call>,
}

/// Вызов глифа Type 3: CTM⁻¹ на входе, поток `CharProcs`, режим показа.
struct Call {
    inverse: Option<[f64; 6]>,
    proc: Option<ObjId>,
    render: u8,
}

/// Состояние потока на время вложенной области (`Sink::enter`).
struct Caller {
    draws: Vec<Draw>,
    drawn: usize,
    text: Option<TextObject>,
    open: Option<(ObjId, u64)>,
}

/// Рисование показа (событие `paint`) до события его оператора: режим рисования и всё
/// состояние, которое нужно куску.
struct Draw {
    mode: u8,
    font: Arc<Font>,
    glyphs: Vec<ifpdf_content::Glyph>,
    span: Option<Span>,
    visible: bool,
    ctm: [f64; 6],
    inverse: Option<[f64; 6]>,
    /// Узор у цвета заливки.
    fill_pattern: bool,
    /// Узор у цвета обводки: `Some(плиточный)`.
    stroke_pattern: Option<bool>,
    /// У потока свои `/Resources`.
    own: bool,
    /// Прозрачность заливки и обводки нетривиальна (правило рендера, Р12).
    see_fill: bool,
    see_stroke: bool,
    tk: bool,
    width: f64,
    miter: f64,
    join: u8,
    /// Ключ шрифта Type 3.
    t3: Option<T3Key>,
}

/// Глиф обтравки: контур, M и CTM глифа.
struct ClipGlyph {
    outline: Arc<Outline>,
    m: [f64; 6],
    ctm: [f64; 6],
}

/// Text object: `TK` true at `BT` or at a drawing show (the latter only through an invalid
/// `Q` inside `BT`…`ET`: `TK` set by `gs` inside a text object is ignored, ISO 32000-2
/// §9.3.8, brief S1-73-P3 D3), non-trivial transparency of a drawing glyph, glyph drawing
/// boxes in device space: the R12 condition. Mode and "shown glyph": T17; clip outlines: p. 3.
struct TextObject {
    place: Place,
    tk: bool,
    transparent: bool,
    boxes: Vec<[f64; 4]>,
    mode: u8,
    shown: bool,
    clip: Vec<ClipGlyph>,
    clip_degenerate: u64,
}

/// Сравнений рамок при поиске пересечения — не больше; сверх — как пересечение (отказ, а
/// не половина).
const BOX_PAIRS: usize = 1 << 24;

/// Байтов памяти сбора на кусок замены (оценка, `Limits::memory`).
const PIECE: usize = 64;

/// Глифов и контуров обтравки — в оценке памяти сбора на штуку.
const RECORD: usize = std::mem::size_of::<ifpdf_content::Glyph>();

/// Нетривиальная прозрачность заливки и обводки — тем же правилом, что рендер открывает
/// группу `TK` (`compose_text_show`): `ca` (у обводки — `CA`) ≠ 1, мягкая маска, `BM`
/// не `Normal`/`Compatible` (Р12).
fn see(st: &GState<'_>) -> (bool, bool) {
    let blend = match st.blend.as_ref() {
        Object::Name(n) => Some(n.as_bytes()),
        Object::Array(a) => a.first().and_then(Object::as_name),
        _ => None,
    };
    let common = st.soft_mask.is_some() || !matches!(blend, None | Some(b"Normal" | b"Compatible"));
    (
        common || st.alpha.fill.clamp(0.0, 1.0) != 1.0,
        common || st.alpha.stroke.clamp(0.0, 1.0) != 1.0,
    )
}

/// Сверка пар (бриф П2, п. 1): истинный режим 2 или 6, а рисования — в режимах 0 и 1
/// (заливка узором-плиткой): каждое рисование режима 1 повторяет предыдущее рисование
/// режима 0 (`same`: коды и M по порядку) и отбрасывается. Иначе — рисования только в
/// истинном режиме. Нарушение — текст отказа.
fn pairs<T>(
    draws: Vec<T>,
    mode: u8,
    mode_of: impl Fn(&T) -> u8,
    same: impl Fn(&T, &T) -> bool,
) -> Result<Vec<T>, String> {
    let mut out: Vec<T> = Vec::with_capacity(draws.len());
    let mut open = false;
    for d in draws {
        match mode_of(&d) {
            m if m == mode && !open => out.push(d),
            0 if matches!(mode, 2 | 6) && !open => {
                out.push(d);
                open = true;
            }
            1 if open => {
                if !out.last().is_some_and(|z| same(z, &d)) {
                    return Err(format!(
                        "mode {mode}: stroke painting does not repeat fill painting"
                    ));
                }
                open = false;
            }
            m => {
                return Err(format!(
                    "mode {mode}: painting in mode {m} is out of the 'fill, stroke' order"
                ));
            }
        }
    }
    if open {
        return Err(format!("mode {mode}: fill painting without stroke"));
    }
    Ok(out)
}

/// Пересекаются ли две рамки из `boxes` (сортировка по x0 и проход; сравнений — не больше
/// [`BOX_PAIRS`], сверх — да).
fn overlap(boxes: &mut [[f64; 4]]) -> bool {
    boxes.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut pairs = 0usize;
    for (i, a) in boxes.iter().enumerate() {
        for b in boxes.iter().skip(i + 1) {
            if b[0] > a[2] {
                break;
            }
            pairs += 1;
            if pairs > BOX_PAIRS || (b[1] <= a[3] && a[1] <= b[3]) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn mul(a: &[f64; 6], b: &[f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn font_kind(fonts: &mut Fonts<'_, '_>, font: &Arc<Font>) -> String {
    match (font.kind, fonts.program(font).map(|p| p.format)) {
        (FontKind::Type3, _) => "Type3".into(),
        (FontKind::Type0, Ok(Format::TrueType)) => "CIDTrueType".into(),
        (FontKind::Type0, _) => "CIDCFF".into(),
        (_, Ok(Format::TrueType)) => "TrueType".into(),
        (_, Ok(Format::Type1)) => "Type1".into(),
        _ => "CFF".into(),
    }
}

/// Байты операнда-числа как в исходнике.
pub(crate) fn lexeme(o: &Object) -> Option<Vec<u8>> {
    match o {
        Object::Int(i) => Some(i.to_string().into_bytes()),
        Object::Real(r) => Some(r.lexeme().to_vec()),
        _ => None,
    }
}

/// Тот же операнд со сменой знака, цифры — байтами исходника.
fn negated(o: &Object) -> Option<Vec<u8>> {
    let l = lexeme(o)?;
    if l.iter().all(|b| matches!(b, b'0' | b'.' | b'-' | b'+')) {
        return Some(b"0".to_vec());
    }
    Some(match l.split_first() {
        Some((b'-', rest)) => rest.to_vec(),
        Some((b'+', rest)) => [b"-".as_slice(), rest].concat(),
        _ => [b"-".as_slice(), &l].concat(),
    })
}

/// Число операнда.
fn number(o: &Object) -> Option<f64> {
    match o {
        Object::Int(i) => Some(*i as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// Цветовое пространство `cs`/`CS`, `/CS` или `/ColorSpace` в `BI` — имя ресурса (бриф
/// П3, п. 5; §8.9.7, табл. 91): не `Device*`, `G`, `RGB`, `CMYK`, `Pattern`.
fn res_space(o: &Object) -> bool {
    o.as_name().is_some_and(|n| {
        !n.starts_with(b"Device") && !matches!(n, b"G" | b"RGB" | b"CMYK" | b"Pattern")
    })
}

/// Обратная матрица; вырожденная — `None`.
fn invert(m: &[f64; 6]) -> Option<[f64; 6]> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    Some([
        m[3] / det,
        -m[1] / det,
        -m[2] / det,
        m[0] / det,
        (m[2] * m[5] - m[3] * m[4]) / det,
        (m[1] * m[4] - m[0] * m[5]) / det,
    ])
}

/// Рамка `b` после матрицы `m`.
fn boxed(b: [f64; 4], m: &[f64; 6]) -> [f64; 4] {
    let pts = [[b[0], b[1]], [b[0], b[3]], [b[2], b[1]], [b[2], b[3]]]
        .map(|[x, y]| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]);
    let mut r = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for [x, y] in pts {
        r = [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)];
    }
    r
}

fn union(a: Option<[f64; 4]>, b: [f64; 4]) -> [f64; 4] {
    a.map_or(b, |a| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// Отказ места показа Type 3 (бриф П3, п. 9, по порядку): Р12, узор в цвете, поток без
/// своих `/Resources`. Зовут и `record` (до лексического прохода глифа), и `build_type3`.
fn t3_refusal(knockout: bool, pattern: bool, own: bool) -> Option<&'static str> {
    if knockout {
        Some("text knockout (TK) with non-trivial transparency (R12)")
    } else if pattern {
        Some(
            "pattern in the fill or stroke colour: the colour is chosen by the glyph, the pattern in the form is not checked (T3)",
        )
    } else if !own {
        Some("showing stream has no /Resources of its own: the form cannot be named (T3)")
    } else {
        None
    }
}

/// Флаг `true` в словаре встроенного изображения.
fn inline_flag(o: &OpRecord, key: &[u8]) -> bool {
    o.inline
        .as_ref()
        .and_then(|i| i.dict.as_ref())
        .and_then(|d| d.get(key))
        .is_some_and(|v| matches!(v, Object::Bool(true)))
}

impl<'d, 'l, 'c> Pass<'d, 'l, 'c> {
    pub fn new(
        doc: &'d Document,
        fonts: Fonts<'d, 'l>,
        plan: &'c TextPaths,
        limits: &'c crate::Limits,
        page: usize,
        out: &'c mut Collected,
        report: &'c mut Report,
    ) -> Self {
        Pass {
            doc,
            fonts,
            plan,
            limits,
            page,
            out,
            report,
            error: None,
            draws: Vec::new(),
            drawn: 0,
            outlines: HashMap::new(),
            own: BTreeMap::new(),
            text: None,
            xobject: None,
            extgstate: None,
            substituted: BTreeSet::new(),
            objects: Vec::new(),
            open: None,
            callers: Vec::new(),
            held_below: 0,
            font_name: Vec::new(),
            pending: None,
            glyph_calls: Vec::new(),
        }
    }

    fn place(&self, span: &Span, op: &[u8]) -> Place {
        Place {
            page: self.page,
            stream: Some(span.from.stream.id()),
            offset: Some(span.from.offset),
            operator: Some(String::from_utf8_lossy(op).into_owned()),
        }
    }

    fn fail(&mut self, e: Error) -> Flow {
        if self.error.is_none() {
            self.error = Some(e);
        }
        Flow::Stop
    }

    fn site(&mut self, span: Span, pieces: Vec<Piece>, ctm: f64) -> Result<(), Error> {
        let stream = span.from.stream.id();
        let site = Site { pieces, ctm };
        let variants = self
            .out
            .sites
            .entry(stream)
            .or_default()
            .entry(span)
            .or_default();
        if !variants.contains(&site) {
            // Вес куска: обтравка держит по контуру на глиф, прочие — один (решение 3
            // второй остановки П2); проверка — до сохранения места.
            let weight = site.pieces.iter().fold(1usize, |n, p| {
                n.saturating_add(match p {
                    Piece::Clip(v) => v.len().max(1),
                    _ => 1,
                })
            });
            self.out.memory = self.out.memory.saturating_add(PIECE.saturating_mul(weight));
            if self.out.memory > self.limits.memory {
                return Err(Error::limit("memory", self.limits.memory as u64));
            }
            variants.push(site);
        }
        Ok(())
    }

    /// Есть ли у потока показа свои `/Resources` (части `/Contents` — ресурсы страницы).
    fn own_resources(&mut self, stream: Option<StreamRef>) -> bool {
        let Some(stream) = stream else {
            return true;
        };
        if matches!(stream, StreamRef::Contents { .. }) {
            return true;
        }
        let doc = self.doc;
        *self
            .own
            .entry(stream.id())
            .or_insert_with(|| match doc.get(stream.id()) {
                Ok(Some(p)) => match &p.body {
                    Body::Stream(s) => s.dict.contains_key(b"Resources"),
                    Body::Object(_) => true,
                },
                _ => true,
            })
    }

    /// Рисования показа копятся до его оператора, контуры обтравки — до `ET`: их память —
    /// в пределе сбора уже по ходу, иначе показ в 2^28 глифов или 10^6 коротких показов
    /// режима 7 съели бы память до первой проверки.
    fn hold(&self) -> Result<(), Error> {
        let clip = self.text.as_ref().map_or(0, |t| t.clip.len());
        let held = RECORD.saturating_mul(self.drawn + clip + self.held_below + 1);
        if self.out.memory.saturating_add(held) > self.limits.memory {
            return Err(Error::limit("memory", self.limits.memory as u64));
        }
        Ok(())
    }

    fn outline(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<Arc<Outline>>, Error> {
        let key = (Arc::as_ptr(font) as *const () as usize, code);
        if let Some(o) = self.outlines.get(&key) {
            return Ok(o.clone());
        }
        let o = match self.fonts.outline(font, code) {
            Ok(o) => o.map(Arc::new),
            Err(Refusal::Limit { what, limit }) => return Err(Error::limit(what, limit)),
            Err(r) => {
                let text = r.to_string();
                return Err(Error::new(codes::FONT, text));
            }
        };
        // Точки контура (`Outline::points`) — в том же пределе: контур в кэше держит их,
        // даже если показ их не пишет.
        if let Some(o) = &o {
            self.out.segments += o.segments.len() + o.points.len();
            if self.out.segments > self.limits.segments {
                return Err(Error::limit("segments", self.limits.segments as u64));
            }
        }
        self.outlines.insert(key, o.clone());
        Ok(o)
    }

    /// Счёт глифов показа по виду шрифта и режиму, скрытых — отдельно.
    fn tally(&mut self, font: &Arc<Font>, mode: u8, n: u64, visible: bool) {
        let kind = font_kind(&mut self.fonts, font);
        *self.report.glyphs.entry((kind, mode)).or_default() += n;
        if !visible {
            self.report.hidden_glyphs += n;
        }
    }

    /// Имя прямого словаря шрифта `font` в `/Font` его держателя — по равенству словаря
    /// (ревью диффа П3, 3): последний `Tf` по `Q` не восстанавливается. Равные словари дают
    /// равные `/Resources`, склейка их ключей безвредна. `None` — не нашли.
    fn direct_name(&self, font: &Font) -> Option<Vec<u8>> {
        let doc = self.doc;
        let want = font.value.dict()?;
        let holder = crate::write::get_dict(doc, &Object::Ref(font.value.holder()))?;
        let fonts_of =
            |d: &ifpdf_model::Dict| d.get(b"Font").and_then(|f| crate::write::get_dict(doc, f));
        let res = holder
            .get(b"Resources")
            .and_then(|r| crate::write::get_dict(doc, r));
        [
            res.as_ref().and_then(fonts_of),
            fonts_of(&holder),
            Some(holder.clone()),
        ]
        .iter()
        .flatten()
        .find_map(|m| {
            m.iter().find_map(|(k, v)| {
                matches!(v, Object::Dict(d) if d == want).then(|| k.as_bytes().to_vec())
            })
        })
    }

    /// Лексический проход потока `CharProcs` `proc` шрифта `font` (бриф П3, пп. 4–9):
    /// первый оператор, имена без `/Resources`, `sh` без `/BBox` в `d0`, вырезаемое и
    /// отказы `d1`, текст, `BI` с именем ресурса. Записи — по одной (`each_operator`): память
    /// не растёт с числом операторов, а `PIECE` за проход и за каждый вырезаемый отрезок
    /// идёт в `Limits::memory` по ходу (ревью диффа П3, 1). `d0` или `d1` не первым — отказ
    /// (табл. 110; ревью диффа П3, 6); `Tf` — отказ п. 8, как `BT` (ревью диффа П3, 4).
    fn lex(&mut self, font: &Font, proc: ObjId) -> Result<Lex, Error> {
        let doc = self.doc;
        let page = self.page;
        let limit = self.limits.memory;
        let res_obj = font.value.dict().and_then(|d| d.get(b"Resources"));
        let res = res_obj.and_then(|r| crate::write::get_dict(doc, r));
        let lookup = |cat: &[u8], o: &OpRecord| {
            let name = o.operands.first().and_then(Object::as_name)?;
            res.as_ref()
                .and_then(|r| r.get(cat))
                .and_then(|c| crate::write::get_dict(doc, c))
                .and_then(|c| c.get(name).and_then(|x| crate::write::get_dict(doc, x)))
        };
        let at = |o: Option<&OpRecord>, why: &str| {
            Error::at(
                codes::NOT_READY,
                format!("Type 3 glyph: {why}"),
                Place {
                    page,
                    stream: Some(proc),
                    offset: Some(o.map_or(0, |o| o.span.from.offset)),
                    operator: o.map(|o| String::from_utf8_lossy(&o.name).into_owned()),
                },
            )
        };
        // `None` — первого оператора ещё не было; `Some(None)` — `d0`.
        let mut d1: Option<Option<[f64; 4]>> = None;
        let mut cut: Vec<(u64, u64)> = Vec::new();
        let mut memory = self.out.memory.saturating_add(PIECE);
        let mut piece = |cut: &mut Vec<(u64, u64)>, span: (u64, u64)| {
            cut.push(span);
            memory = memory.saturating_add(PIECE);
            if memory > limit {
                return Err(Error::limit("memory", limit as u64));
            }
            Ok(())
        };
        let mut step = |o: &OpRecord| -> Result<(), Error> {
            let n = o.name.as_slice();
            let span = (o.span.from.offset, o.span.to.offset);
            let Some(frame) = d1 else {
                d1 = Some(match n {
                    b"d0" => None,
                    b"d1" => {
                        let v: Vec<f64> = o.operands.iter().filter_map(number).collect();
                        let &[_, _, x0, y0, x1, y1] = v.as_slice() else {
                            return Err(at(Some(o), "d1 operands"));
                        };
                        Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
                    }
                    _ => {
                        return Err(at(
                            Some(o),
                            "first operator is not d0 and not d1 (Table 110: 'as its first operator')",
                        ));
                    }
                });
                return piece(&mut cut, span);
            };
            if matches!(n, b"d0" | b"d1") {
                return Err(at(
                    Some(o),
                    "d0 or d1 is not the first operator (Table 110: only the first)",
                ));
            }
            let bi_space = n == b"BI"
                && o.inline
                    .as_ref()
                    .and_then(|i| i.dict.as_ref())
                    .and_then(|d| d.get(b"CS").or_else(|| d.get(b"ColorSpace")))
                    .is_some_and(res_space);
            let calls = match n {
                b"Do" | b"gs" | b"sh" | b"Tf" => o.operands.iter().any(|x| x.as_name().is_some()),
                b"scn" | b"SCN" => o.operands.last().is_some_and(|x| x.as_name().is_some()),
                b"BDC" | b"DP" => o.operands.get(1).is_some_and(|x| x.as_name().is_some()),
                b"cs" | b"CS" => o.operands.first().is_some_and(res_space),
                _ => bi_space,
            };
            if matches!(n, b"BT" | b"Tf") {
                return Err(at(
                    Some(o),
                    &format!(
                        "text inside a glyph ({}): it inherits the showing state, and the form is one",
                        String::from_utf8_lossy(n)
                    ),
                ));
            }
            if bi_space {
                return Err(at(Some(o), "BI with a colour space resource name"));
            }
            if calls && res_obj.is_none() {
                return Err(at(
                    Some(o),
                    "font has no /Resources, and the glyph calls a resource name (Table 110)",
                ));
            }
            if frame.is_some() {
                match n {
                    b"gs" | b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*" => {
                        return Err(at(Some(o), "d1: gs or stroke (§8.6.8; T6)"));
                    }
                    b"CS" | b"cs" | b"SC" | b"SCN" | b"sc" | b"scn" | b"G" | b"g" | b"RG"
                    | b"rg" | b"K" | b"k" | b"ri" | b"sh" => {
                        piece(&mut cut, span)?;
                    }
                    b"BI" if !inline_flag(o, b"IM") && !inline_flag(o, b"ImageMask") => {
                        piece(&mut cut, span)?;
                    }
                    b"Do" => match lookup(b"XObject", o) {
                        Some(x) if x.get(b"Subtype").and_then(Object::as_name) == Some(b"Form") => {
                            return Err(at(Some(o), "d1: Do of a form"));
                        }
                        Some(x) if matches!(x.get(b"ImageMask"), Some(Object::Bool(true))) => {}
                        _ => {
                            piece(&mut cut, span)?;
                        }
                    },
                    _ => {}
                }
            } else if n == b"sh" && lookup(b"Shading", o).is_none_or(|d| !d.contains_key(b"BBox")) {
                return Err(at(
                    Some(o),
                    "d0: sh without the shading /BBox: the form bounding box cannot be found",
                ));
            }
            Ok(())
        };
        let mut failed: Option<Error> = None;
        let pass = each_operator(doc, OpTarget::Stream(proc), &mut |o| match step(&o) {
            Ok(()) => true,
            Err(e) => {
                failed = Some(e);
                false
            }
        });
        if let Some(e) = failed {
            return Err(e);
        }
        pass.map_err(|e| Error::model(&e))?;
        let Some(d1) = d1 else {
            return Err(at(
                None,
                "first operator is not d0 and not d1 (Table 110: 'as its first operator')",
            ));
        };
        self.out.memory = memory;
        Ok(Lex { d1, cut })
    }

    /// Рисование внутри глифа Type 3 (бриф П3, п. 6): признак «рисует» и рамка в
    /// пространстве глифа — путь по опорным точкам с запасом обводки w/2·max(предел среза,
    /// √2), изображение — единичный квадрат, `sh` — `/BBox` шейдинга.
    fn glyph_paint(&mut self, paint: &Paint<'_>) {
        let Some(call) = self.glyph_calls.last() else {
            return;
        };
        if matches!(call.render, 3 | 7) {
            return;
        }
        let st = paint.state;
        let user = match &paint.kind {
            PaintKind::Path {
                path, fill, stroke, ..
            } => {
                if fill.is_none() && !*stroke {
                    return;
                }
                let mut b: Option<[f64; 4]> = None;
                for seg in &path.segments {
                    let pts: &[(f64, f64)] = &match *seg {
                        Segment::Move(x, y) | Segment::Line(x, y) => [(x, y); 3],
                        Segment::Curve(a, b, c, d, e, f) => [(a, b), (c, d), (e, f)],
                        Segment::Rect(x, y, w, h) => [(x, y), (x + w, y + h), (x, y)],
                        Segment::Close => continue,
                    };
                    for &(x, y) in pts {
                        b = Some(union(b, [x, y, x, y]));
                    }
                }
                let pad = if *stroke {
                    st.line.width / 2.0 * st.line.miter.max(std::f64::consts::SQRT_2)
                } else {
                    0.0
                };
                b.map(|b| [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad])
            }
            PaintKind::Image(_) => Some([0.0, 0.0, 1.0, 1.0]),
            PaintKind::Shading { shading, .. } => {
                shading.dict().and_then(|d| match d.get(b"BBox") {
                    Some(Object::Array(a)) => {
                        let v: Vec<f64> = a.iter().filter_map(number).collect();
                        match *v.as_slice() {
                            [x0, y0, x1, y1] => {
                                Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                })
            }
            PaintKind::Text { .. } => None,
        };
        let Some(proc) = call.proc else {
            return;
        };
        self.out.t3_drew.insert(proc);
        if let (Some(u), Some(inv)) = (user, call.inverse) {
            let e = boxed(u, &mul(&st.ctm.exact, &inv));
            if e.iter().all(|v| v.is_finite()) {
                let old = self.out.t3_ext.get(&proc).copied();
                self.out.t3_ext.insert(proc, union(old, e));
            }
        }
    }

    /// Рисование показа (событие `paint`): запись до события оператора.
    fn record(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[ifpdf_content::Glyph],
    ) -> Result<(), Error> {
        let st = paint.state;
        let span = paint.spans.first().copied();
        let (see_fill, see_stroke) = see(st);
        let own = self.own_resources(span.map(|s| s.from.stream));
        self.drawn += glyphs.len();
        self.hold()?;
        // Type 3: отказы места показа (бриф П3, п. 9, по порядку — до глифа), лексический
        // проход глифов показа в рисующих режимах (до входа в глиф) и вход в глиф.
        let t3 = match (font.kind, font.type3.as_ref()) {
            (FontKind::Type3, Some(t)) => {
                let key = match font.value.id() {
                    Some(id) => T3Key::Object(id),
                    None => T3Key::Direct(
                        font.value.holder(),
                        self.direct_name(font)
                            .unwrap_or_else(|| self.font_name.clone()),
                    ),
                };
                if paint.visible {
                    if !matches!(st.text.render, 3 | 7)
                        && let Some(why) = t3_refusal(
                            st.text_knockout && (see_fill || see_stroke),
                            st.fill.pattern.is_some() || st.stroke.pattern.is_some(),
                            own,
                        )
                    {
                        return Err(Error::at(
                            codes::NOT_READY,
                            format!("Type 3: {why}"),
                            Place {
                                page: self.page,
                                stream: span.map(|s| s.from.stream.id()),
                                offset: span.map(|s| s.from.offset),
                                operator: None,
                            },
                        ));
                    }
                    for g in glyphs.iter().filter(|_| !matches!(st.text.render, 3 | 7)) {
                        let Some(proc) = t.procs.get(&g.code).and_then(|v| v.id()) else {
                            continue;
                        };
                        if t.broken.contains(&g.code)
                            || self.out.t3_lex.contains_key(&(key.clone(), proc))
                        {
                            continue;
                        }
                        let lex = self.lex(font, proc)?;
                        self.out.t3_lex.insert((key.clone(), proc), lex);
                    }
                    self.pending = glyphs.last().map(|g| {
                        let inverse = g.matrix.and_then(|trm| invert(&mul(&t.matrix, &trm.exact)));
                        (inverse, t.procs.get(&g.code).and_then(|v| v.id()))
                    });
                }
                Some(key)
            }
            _ => None,
        };
        self.draws.push(Draw {
            mode: st.text.render,
            font: font.clone(),
            glyphs: glyphs.to_vec(),
            span,
            visible: paint.visible,
            ctm: st.ctm.exact,
            inverse: st.ctm.inverse(),
            fill_pattern: st.fill.pattern.is_some(),
            stroke_pattern: st.stroke.pattern.as_ref().map(|p| p.tiling),
            own,
            see_fill,
            see_stroke,
            tk: st.text_knockout,
            width: st.line.width,
            miter: st.line.miter.max(1.0),
            join: st.line.join,
            t3,
        });
        Ok(())
    }

    /// Форма по ключу: найденная или новая (`make`), в пределе `Limits::forms`.
    fn form(&mut self, key: FormKey, make: impl FnOnce() -> Form) -> Result<usize, Error> {
        if let Some(&i) = self.out.form_index.get(&key) {
            return Ok(i);
        }
        let i = self.out.forms.len();
        if i >= self.limits.forms {
            return Err(Error::limit("forms", self.limits.forms as u64));
        }
        self.out.form_index.insert(key, i);
        self.out.forms.push(make());
        Ok(i)
    }

    /// Куски рисования `d` в истинном режиме `mode` (бриф П2, пп. 1–4); наибольший модуль
    /// CTM — в `ctm_max`.
    fn build(
        &mut self,
        d: Draw,
        mode: u8,
        pieces: &mut Vec<Piece>,
        ctm_max: &mut f64,
    ) -> Result<(), Error> {
        let span = d.span;
        let page = self.page;
        let place = move || Place {
            page,
            stream: span.map(|s| s.from.stream.id()),
            offset: span.map(|s| s.from.offset),
            operator: None,
        };
        let font = &d.font;
        let n = d.glyphs.len() as u64;
        // Показанный глиф — как у интерпретатора: видимый, не Type 3 (Т17).
        if let Some(t) = self.text.as_mut() {
            t.shown |= n > 0 && d.visible && font.kind != FontKind::Type3;
        }
        if font.kind == FontKind::Type3 {
            return self.build_type3(d, mode, pieces, ctm_max);
        }
        if mode == 3 && self.plan.invisible.is_none() {
            return Err(Error::at(
                codes::INVISIBLE,
                "invisible text (mode 3), the invisible field is not set",
                place(),
            ));
        }
        // Невидимый текст удаляется раньше проверки встроенности: его контуры не нужны,
        // отказа `unembedded` и предупреждения о подстановке у него нет.
        if mode == 3 {
            debug_assert_eq!(self.plan.invisible, Some(Invisible::Drop));
            self.tally(font, mode, n, d.visible);
            self.report.dropped += n;
            return Ok(());
        }
        let fkey = Arc::as_ptr(font) as *const () as usize;
        if !font.embedded {
            match self.plan.unembedded {
                None => {
                    return Err(Error::at(
                        codes::UNEMBEDDED,
                        "non-embedded font, the unembedded field is not set",
                        place(),
                    ));
                }
                Some(Unembedded::Substitute) => {
                    if self.substituted.insert(fkey) {
                        let name = self.fonts.base_font(font).unwrap_or_default();
                        self.report.warnings.push(ifpdf_model::Warning {
                            code: codes::SUBSTITUTED,
                            text: format!("non-embedded /{name}: substitution outlines"),
                            object: font.value.id(),
                            offset: None,
                        });
                    }
                }
            }
        }
        self.tally(font, mode, n, d.visible);
        let fill = matches!(mode, 0 | 2 | 4 | 6);
        let stroke = matches!(mode, 1 | 2 | 5 | 6);
        let clip = mode >= 4;
        // Интерпретатор для текста исполняет только ячейку заливки (бриф П2, п. 4).
        if stroke && d.stroke_pattern == Some(true) {
            return Err(Error::at(
                codes::NOT_READY,
                format!("mode {mode}: stroke colour is a tiling pattern"),
                place(),
            ));
        }
        let Some(inv) = d.inverse else {
            self.report.degenerate += n;
            return Ok(());
        };
        let ctm = d.ctm;
        *ctm_max = ctm[..4].iter().fold(*ctm_max, |m, v| m.max(v.abs()));
        let see = (fill && d.see_fill) || (stroke && d.see_stroke);
        if mode != 7
            && let Some(t) = self.text.as_mut()
        {
            t.tk |= d.tk;
        }
        // Рамка обводящего глифа шире на r = w/2, при `j` 0 — w/2 × предел среза
        // (§8.4.3.5), в устройстве — по x на r·√(a² + c²), по y на r·√(b² + d²) (Р12).
        let r = if stroke {
            d.width / 2.0 * if d.join == 0 { d.miter } else { 1.0 }
        } else {
            0.0
        };
        let grow = [
            r * (ctm[0] * ctm[0] + ctm[2] * ctm[2]).sqrt(),
            r * (ctm[1] * ctm[1] + ctm[3] * ctm[3]).sqrt(),
        ];
        // Запас `/BBox` формы обводки: w/2 · max(предел среза, √2) (Р6).
        let reach = d.width / 2.0 * d.miter.max(std::f64::consts::SQRT_2);
        let fill_in_place = d.fill_pattern || !d.own;
        let stroke_in_place = d.stroke_pattern.is_some() || !d.own;
        let stream = span.map(|s| s.from.stream.id());
        for g in &d.glyphs {
            let Some(trm) = g.matrix else {
                return Err(Error::at(
                    codes::POSITION,
                    "glyph position is unknown",
                    place(),
                ));
            };
            let m = mul(&trm.exact, &inv);
            // Вырожденная матрица глифа при обратимой CTM (вырожденная `Tm`; показ при
            // `0 Tf` и `0 Tz` интерпретатор пропускает с починкой): заливка и обтравка —
            // выброс, `cm` с вырожденной матрицей не пишется; обводка — путь на месте:
            // сжатый контур имеет длину, `S` его рисует (бриф П2, п. 2).
            let degenerate = m[0] * m[3] - m[1] * m[2] == 0.0;
            if degenerate && !stroke && !clip {
                self.report.degenerate += 1;
                continue;
            }
            let Some(outline) = self.outline(font, g.code)? else {
                continue;
            };
            let segments = !outline.segments.is_empty();
            let points = !outline.points.is_empty();
            // Заливка и обводка глифа — одна группа с выбиванием (§11.7.4.4): отдельный `S`
            // точек лёг бы вторым объектом.
            if !degenerate && matches!(mode, 2 | 6) && points && (d.see_fill || d.see_stroke) {
                return Err(Error::at(
                    codes::NOT_READY,
                    format!("mode {mode}: glyph points under transparency"),
                    place(),
                ));
            }
            // Вырожденная обводка рисуется — она в Р12 наравне с прочими; заливка
            // вырожденного глифа выброшена, её краска не ложится.
            let draws = if degenerate {
                stroke && (segments || points)
            } else {
                (fill && segments) || (stroke && (segments || points))
            };
            if draws && let Some(t) = self.text.as_mut() {
                t.transparent |= if degenerate { d.see_stroke } else { see };
                if t.tk || d.tk {
                    let dm = mul(&outline.matrix, &trm.exact);
                    let b = outline.bbox;
                    let corners =
                        [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]].map(|p| {
                            [
                                dm[0] * p[0] + dm[2] * p[1] + dm[4],
                                dm[1] * p[0] + dm[3] * p[1] + dm[5],
                            ]
                        });
                    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                    for [x, y] in corners {
                        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                    }
                    t.boxes
                        .push([x0 - grow[0], y0 - grow[1], x1 + grow[0], y1 + grow[1]]);
                    self.out.memory += 32;
                    if self.out.memory > self.limits.memory {
                        return Err(Error::limit("memory", self.limits.memory as u64));
                    }
                }
            }
            if degenerate {
                // В обтравку глиф дал бы только контуры (§9.3.6, «if any»): глиф без них
                // в счёт вырожденных обтравки не идёт — в любом режиме 4–7.
                if clip && segments {
                    self.report.degenerate += 1;
                    if let Some(t) = self.text.as_mut() {
                        t.clip_degenerate += 1;
                    }
                }
                if draws {
                    self.report.in_place += 1;
                    let om = mul(&outline.matrix, &m);
                    pieces.push(Piece::Path(outline, om, Op::Stroke));
                }
                continue;
            }
            if clip
                && segments
                && let Some(t) = self.text.as_mut()
            {
                t.clip.push(ClipGlyph {
                    outline: outline.clone(),
                    m,
                    ctm,
                });
                self.hold()?;
            }
            let op = match mode {
                0 | 4 if segments => Op::Fill,
                1 | 5 if segments || points => Op::Stroke,
                2 | 6 if segments => Op::FillStroke,
                2 | 6 if points => Op::Stroke,
                _ => continue,
            };
            let in_place = match op {
                Op::Fill => fill_in_place,
                Op::Stroke => stroke_in_place,
                Op::FillStroke => fill_in_place || stroke_in_place,
            };
            if in_place {
                self.report.in_place += 1;
                let om = mul(&outline.matrix, &m);
                pieces.push(Piece::Path(outline, om, op));
                continue;
            }
            let index = if op == Op::Fill {
                let o = outline.clone();
                self.form(FormKey::Glyph(outline.key.clone()), move || Form::Glyph(o))?
            } else {
                let linear = [m[0], m[1], m[2], m[3]];
                let key = FormKey::Stroke(
                    outline.key.clone(),
                    linear.map(|v| (v * 1e10).round() as i64),
                    op,
                );
                let o = outline.clone();
                let i = self.form(key, move || {
                    Form::Stroke(Stroke {
                        outline: o,
                        linear,
                        op,
                        ctm: 0.0,
                        reach: 0.0,
                    })
                })?;
                if let Some(Form::Stroke(s)) = self.out.forms.get_mut(i) {
                    s.ctm = ctm[..4].iter().fold(s.ctm, |a, v| a.max(v.abs()));
                    s.reach = s.reach.max(reach);
                }
                i
            };
            if let Some(stream) = stream {
                self.out.uses.entry(stream).or_default().insert(index);
            }
            pieces.push(if op == Op::Fill {
                Piece::Form(index, m)
            } else {
                Piece::Stroke(index, [m[4], m[5]])
            });
        }
        Ok(())
    }

    /// Куски показа Type 3 в истинном режиме `mode` (бриф П3, пп. 3, 9): на глиф, который
    /// рисует, — `q M cm /Имя Do Q`; режим 3 — выброс; режим 7 — ничего, в обтравку не идёт
    /// ничего (§9.3.6).
    fn build_type3(
        &mut self,
        d: Draw,
        mode: u8,
        pieces: &mut Vec<Piece>,
        ctm_max: &mut f64,
    ) -> Result<(), Error> {
        let span = d.span;
        let page = self.page;
        let place = move || Place {
            page,
            stream: span.map(|s| s.from.stream.id()),
            offset: span.map(|s| s.from.offset),
            operator: None,
        };
        let refuse = |why: &str| Error::at(codes::NOT_READY, format!("Type 3: {why}"), place());
        let font = &d.font;
        let n = d.glyphs.len() as u64;
        if !d.visible {
            return Err(refuse(
                "showing is hidden (visible = false): the interpreter does not enter the glyph (T16)",
            ));
        }
        if mode == 3 {
            if self.plan.invisible.is_none() {
                return Err(Error::at(
                    codes::INVISIBLE,
                    "invisible text (mode 3), the invisible field is not set",
                    place(),
                ));
            }
            self.tally(font, mode, n, d.visible);
            self.report.dropped += n;
            return Ok(());
        }
        self.tally(font, mode, n, d.visible);
        if mode == 7 {
            return Ok(());
        }
        if let Some(why) = t3_refusal(
            d.tk && (d.see_fill || d.see_stroke),
            d.fill_pattern || d.stroke_pattern.is_some(),
            d.own,
        ) {
            return Err(refuse(why));
        }
        let (Some(t), Some(key)) = (font.type3.as_ref(), d.t3.clone()) else {
            return Ok(());
        };
        let Some(inv) = d.inverse else {
            self.report.degenerate += n;
            return Ok(());
        };
        let ctm = d.ctm;
        *ctm_max = ctm[..4].iter().fold(*ctm_max, |m, v| m.max(v.abs()));
        if let Some(tx) = self.text.as_mut() {
            tx.transparent |= d.see_fill || d.see_stroke;
            tx.tk |= d.tk;
        }
        if let Some(id) = font.value.id() {
            self.out.type3_fonts.insert(id);
        }
        let dict = font.value.dict();
        let matrix = match dict.and_then(|d| d.get(b"FontMatrix")) {
            Some(Object::Ref(r)) => ifpdf_content::edit::resolve(self.doc, &Object::Ref(*r))
                .map_err(|e| Error::model(&e))?,
            o => o.cloned(),
        };
        let resources = dict.and_then(|d| d.get(b"Resources")).cloned();
        let stream = span.map(|s| s.from.stream.id());
        for g in &d.glyphs {
            let Some(trm) = g.matrix else {
                return Err(Error::at(
                    codes::POSITION,
                    "glyph position is unknown",
                    place(),
                ));
            };
            let Some(proc) = t.procs.get(&g.code).and_then(|v| v.id()) else {
                continue;
            };
            if t.broken.contains(&g.code) || !self.out.t3_drew.contains(&proc) {
                continue;
            }
            let m = mul(&trm.exact, &inv);
            if m[0] * m[3] - m[1] * m[2] == 0.0 {
                self.report.degenerate += 1;
                continue;
            }
            let Some(lex) = self.out.t3_lex.get(&(key.clone(), proc)).cloned() else {
                continue;
            };
            let Some(matrix) = matrix.clone() else {
                return Err(refuse("no /FontMatrix"));
            };
            let (font_key, res) = (key.clone(), resources.clone());
            let index = self.form(FormKey::Type3(key.clone(), proc), move || {
                Form::Type3(Type3Form {
                    font: font_key,
                    proc,
                    matrix,
                    resources: res,
                    lex,
                })
            })?;
            if let Some(stream) = stream {
                self.out.uses.entry(stream).or_default().insert(index);
            }
            pieces.push(Piece::Form(index, m));
        }
        Ok(())
    }

    /// Т17: смена `Tr` 4–7 → 0–3 внутри `BT` без показанного глифа — у интерпретатора
    /// без починки (неявные `ET`, `BT`) — отказ; с показанным — починка, `text_repair`.
    fn operator_text(&mut self, op: &Operator<'_>) -> Result<(), Error> {
        if op.name == b"Tr"
            && let Some(t) = &self.text
            && t.mode >= 4
            && op.state.text.render < 4
            && !t.shown
        {
            return Err(Error::at(
                codes::NOT_READY,
                format!(
                    "Tr {} → {} inside a text object without a shown glyph (T17)",
                    t.mode, op.state.text.render
                ),
                self.place(&op.span, op.name),
            ));
        }
        Ok(())
    }

    /// Обтравка на месте `ET` (бриф П2, п. 3): контуры глифов режимов 4–7 одним путём,
    /// `W n`. Нет контуров или CTM(ET) вырождена — ничего; все глифы обтравки вырождены —
    /// отказ (Т18); CTM(ET) ≠ CTM глифа — отказ.
    fn clip(&mut self, op: &Operator<'_>, t: TextObject) -> Result<(Vec<Piece>, f64), Error> {
        if t.clip.is_empty() {
            if t.clip_degenerate > 0 {
                return Err(Error::at(
                    codes::NOT_READY,
                    "all clipping glyphs have a degenerate matrix (T18)",
                    self.place(&op.span, op.name),
                ));
            }
            return Ok((Vec::new(), 0.0));
        }
        if op.state.ctm.inverse().is_none() {
            return Ok((Vec::new(), 0.0));
        }
        let ctm = op.state.ctm.exact;
        if t.clip.iter().any(|c| c.ctm != ctm) {
            return Err(Error::at(
                codes::NOT_READY,
                "CTM at ET is not equal to the CTM of the clipping glyph (Q inside BT)",
                self.place(&op.span, op.name),
            ));
        }
        self.report.clips += 1;
        let m = ctm[..4].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let paths = t
            .clip
            .into_iter()
            .map(|c| {
                let om = mul(&c.outline.matrix, &c.m);
                (c.outline, om)
            })
            .collect();
        Ok((vec![Piece::Clip(paths)], m))
    }

    fn operator_inner(&mut self, op: &Operator<'_>) -> Result<(), Error> {
        let stream = op.span.from.stream.id();
        self.out.executed.insert(stream);
        self.out.pages.entry(stream).or_default().insert(self.page);
        if let ifpdf_content::StreamRef::Contents { id, .. } = op.span.from.stream {
            self.out.contents.entry(id).or_default().insert(self.page);
        }
        let result = self.operator_text(op);
        // Режим объекта — после каждого оператора (`Tr`, `Q` внутри `BT`), для Т17.
        if let Some(t) = self.text.as_mut() {
            t.mode = op.state.text.render;
        }
        result?;
        match op.name {
            b"BT" => {
                self.report.text_objects += 1;
                self.open = Some((stream, op.span.from.offset));
                self.text = Some(TextObject {
                    place: self.place(&op.span, op.name),
                    tk: op.state.text_knockout,
                    transparent: false,
                    boxes: Vec::new(),
                    mode: op.state.text.render,
                    shown: false,
                    clip: Vec::new(),
                    clip_degenerate: 0,
                });
                self.site(op.span, Vec::new(), 0.0)?;
            }
            b"ET" => {
                if let Some((s, from)) = self.open.take() {
                    self.objects.push((s, from, op.span.to.offset));
                }
                let mut t = self.text.take();
                if let Some(t) = t.as_mut()
                    && t.transparent
                    && t.tk
                    && overlap(&mut t.boxes)
                {
                    let why = "text knockout (TK, transparency, glyphs overlap): queue line 10";
                    return Err(Error::at(codes::NOT_READY, why, t.place.clone()));
                }
                let (pieces, ctm) = match t {
                    Some(t) => self.clip(op, t)?,
                    None => (Vec::new(), 0.0),
                };
                self.site(op.span, pieces, ctm)?;
            }
            b"Td" | b"Tm" | b"T*" | b"Tf" => self.site(op.span, Vec::new(), 0.0)?,
            b"TD" => {
                let ty = op.operands.get(1).and_then(negated).ok_or_else(|| {
                    Error::at(
                        codes::NOT_READY,
                        "TD operand",
                        self.place(&op.span, op.name),
                    )
                })?;
                self.site(
                    op.span,
                    vec![Piece::Bytes([ty, b" TL\n".to_vec()].concat())],
                    0.0,
                )?;
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                self.report.shows += 1;
                let mut pieces = Vec::new();
                if op.name == b"\"" {
                    let (Some(aw), Some(ac)) = (
                        op.operands.first().and_then(lexeme),
                        op.operands.get(1).and_then(lexeme),
                    ) else {
                        return Err(Error::at(
                            codes::NOT_READY,
                            "\" operands",
                            self.place(&op.span, op.name),
                        ));
                    };
                    pieces.push(Piece::Bytes(
                        [aw, b" Tw ".to_vec(), ac, b" Tc\n".to_vec()].concat(),
                    ));
                }
                let draws = std::mem::take(&mut self.draws);
                self.drawn = 0;
                let mode = op.state.text.render;
                let draws = pairs(
                    draws,
                    mode,
                    |d| d.mode,
                    |a, b| {
                        a.ctm == b.ctm
                            && a.glyphs.len() == b.glyphs.len()
                            && a.glyphs.iter().zip(&b.glyphs).all(|(x, y)| {
                                x.code == y.code
                                    && x.matrix.map(|m| m.exact) == y.matrix.map(|m| m.exact)
                            })
                    },
                )
                .map_err(|why| Error::at(codes::NOT_READY, why, self.place(&op.span, op.name)))?;
                let mut ctm = 0.0;
                for d in draws {
                    self.build(d, mode, &mut pieces, &mut ctm)?;
                }
                self.site(op.span, pieces, ctm)?;
            }
            b"Do" if !op.visible => {
                if let Some(id) = self.xobject
                    && crate::shows_text_deep(self.doc, id, self.limits.holders)?
                {
                    return Err(Error::at(
                        codes::NOT_READY,
                        "hidden form with text (queue line 9)",
                        self.place(&op.span, op.name),
                    ));
                }
            }
            b"gs" => {
                if let Some(id) = self.extgstate
                    && let Ok(Some(p)) = self.doc.get(id)
                    && let Body::Object(Object::Dict(d)) = &p.body
                    && d.contains_key(b"Font")
                {
                    return Err(Error::at(
                        codes::NOT_READY,
                        "/Font in ExtGState (queue line 12)",
                        self.place(&op.span, op.name),
                    ));
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl Sink for Pass<'_, '_, '_> {
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        match self.operator_inner(op) {
            Ok(()) => Flow::Continue,
            Err(e) => self.fail(e),
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if !self.glyph_calls.is_empty() {
            self.glyph_paint(paint);
        }
        let PaintKind::Text { font, glyphs } = &paint.kind else {
            return Flow::Continue;
        };
        match self.record(paint, font, glyphs) {
            Ok(()) => Flow::Continue,
            Err(e) => self.fail(e),
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Glyph { render, .. } = scope {
            let (inverse, proc) = self.pending.take().unwrap_or((None, None));
            self.glyph_calls.push(Call {
                inverse,
                proc,
                render: *render,
            });
        }
        let clip = self.text.as_ref().map_or(0, |t| t.clip.len());
        self.held_below += self.drawn + clip;
        self.callers.push(Caller {
            draws: std::mem::take(&mut self.draws),
            drawn: std::mem::replace(&mut self.drawn, 0),
            text: self.text.take(),
            open: self.open.take(),
        });
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if matches!(scope, Scope::Glyph { .. }) {
            self.glyph_calls.pop();
        }
        if let Some(c) = self.callers.pop() {
            let clip = c.text.as_ref().map_or(0, |t| t.clip.len());
            self.held_below -= c.drawn + clip;
            self.draws = c.draws;
            self.drawn = c.drawn;
            self.text = c.text;
            self.open = c.open;
        }
    }

    fn lookup(&mut self, l: &Lookup<'_>) {
        let found = l.found.and_then(|(v, _)| match v.object() {
            Some(Object::Ref(r)) => Some(*r),
            _ => v.id(),
        });
        match l.category {
            Category::XObject => self.xobject = found,
            Category::ExtGState => self.extgstate = found,
            Category::Font => self.font_name = l.name.to_vec(),
            _ => {}
        }
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        match self.fonts.metrics(font, code) {
            Ok(m) => Some(m.advance),
            Err(Refusal::Limit { what, limit }) => {
                self.error.get_or_insert(Error::limit(what, limit));
                None
            }
            Err(Refusal::Pdf(e)) if !hidden => {
                self.error.get_or_insert(Error::model(&e));
                None
            }
            Err(_) => None,
        }
    }

    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let p = self.fonts.program(font).ok()?;
        match p.format {
            Format::Type1 | Format::Cff if !p.cid => Some([p.matrix[0] as f32, p.matrix[1] as f32]),
            _ => None,
        }
    }

    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.fonts.cid_matrix(font, code).ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::pairs;

    /// Сверка пар: обводка повторяет заливку — одна запись; не повторяет, заливка без
    /// обводки, иной режим — отказ.
    #[test]
    fn pairs_check_strokes_repeat_fills() {
        let run = |d: Vec<(u8, u32)>, mode| pairs(d, mode, |d| d.0, |a, b| a.1 == b.1);
        assert_eq!(
            run(vec![(0, 1), (1, 1), (0, 2), (1, 2)], 6),
            Ok(vec![(0, 1), (0, 2)])
        );
        assert_eq!(run(vec![(2, 1), (2, 2)], 2), Ok(vec![(2, 1), (2, 2)]));
        assert!(run(vec![(0, 1), (1, 2)], 2).is_err());
        assert!(run(vec![(0, 1)], 2).is_err());
        assert!(run(vec![(1, 1)], 2).is_err());
        assert!(run(vec![(0, 1), (1, 1)], 1).is_err());
    }
}
