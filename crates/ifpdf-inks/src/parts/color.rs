//! Цвет сторон для правки цвета (бриф S1-68, П2; `design.md` §6а): записи операторов
//! цвета по span, связь `Arc` пространства с оператором выбора, определения имён
//! Separation, разобранные в проходе, значение цвета стороны для равенства и байты
//! возврата прежнего цвета.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{Color, ColorSpace, Lookup, Operator, Span};
use ifpdf_model::filter::Work;
use ifpdf_model::{Category, Document, ObjId, Object, Resources, Value};

use super::pass::NODE;
use super::plus_zero;
use crate::Error;

/// Биты ключей `/Default*` словаря места.
pub(crate) const DEFAULT_GRAY: u8 = 1;
pub(crate) const DEFAULT_RGB: u8 = 2;
pub(crate) const DEFAULT_CMYK: u8 = 4;

const DEFAULTS: [(&[u8], u8); 3] = [
    (b"DefaultGray", DEFAULT_GRAY),
    (b"DefaultRGB", DEFAULT_RGB),
    (b"DefaultCMYK", DEFAULT_CMYK),
];

/// Распаковка потока функции или профиля при сравнении определений — не больше; канон
/// одного определения — не длиннее.
const DECODED: usize = 1 << 24;

/// Распаковка всех потоков определений плана — не больше (один бюджет на план).
const DECODED_PLAN: usize = 1 << 27;

/// Канон: общий бюджет распаковки плана, узлы канона по содержимому и канон косвенных
/// объектов по номеру (ссылка раскрывается один раз). Составной объект в каноне — номер
/// узла: равные по содержимому объекты дают один узел, байты потомков не повторяются.
/// Память канона — против остатка `Limits::edit_memory` до каждой вставки.
#[derive(Debug)]
pub(crate) struct Canon {
    work: Work,
    /// Косвенный объект → его канон: скаляр или номер узла.
    memo: BTreeMap<ObjId, Box<[u8]>>,
    /// Содержимое узла (потомки — номерами узлов) → номер узла.
    nodes: BTreeMap<Box<[u8]>, u32>,
    /// Рост памяти с прошлого счёта.
    grown: usize,
    /// Рост памяти за весь план: копится там же, где `grown`, `start` его не сбрасывает
    /// (бриф S1-76 П2, п. 3).
    total: usize,
    /// Остаток предела памяти прохода на этот счёт.
    room: usize,
}

impl Default for Canon {
    fn default() -> Canon {
        Canon {
            work: Work::new(DECODED_PLAN),
            memo: BTreeMap::new(),
            nodes: BTreeMap::new(),
            grown: 0,
            total: 0,
            room: usize::MAX,
        }
    }
}

impl Canon {
    /// Новый счёт памяти с остатком предела `room`.
    fn start(&mut self, room: usize) {
        self.room = room;
        self.grown = 0;
    }

    /// Рост на `bytes` поместится в остаток предела — иначе `pdf.limit` до роста.
    fn fits(&self, bytes: usize) -> Result<(), Error> {
        if self.grown.saturating_add(bytes) > self.room {
            return Err(Error::new(
                "pdf.limit",
                format!(
                    "parts edit: the memory of colour definitions exceeds the remainder of the Limits::edit_memory limit ({} bytes)",
                    self.room
                ),
            ));
        }
        Ok(())
    }

    /// Учесть рост на `bytes`: сверх остатка предела — `pdf.limit` до роста.
    fn reserve(&mut self, bytes: usize) -> Result<(), Error> {
        self.fits(bytes)?;
        self.grown += bytes;
        self.total += bytes;
        Ok(())
    }

    /// Номер узла с содержимым `content` — в `out`.
    fn node(&mut self, content: Vec<u8>, out: &mut Vec<u8>) -> Result<(), Error> {
        if content.len() > DECODED {
            return Err(too_long());
        }
        let id = match self.nodes.get(content.as_slice()) {
            Some(id) => *id,
            None => {
                self.reserve(content.len() + super::pass::entry::<Box<[u8]>, u32>())?;
                let id = u32::try_from(self.nodes.len()).map_err(|_| too_long())?;
                self.nodes.insert(content.into(), id);
                id
            }
        };
        out.push(b'N');
        out.extend_from_slice(&id.to_be_bytes());
        Ok(())
    }
}

fn too_long() -> Error {
    Error::new(
        "pdf.limit",
        format!(
            "Separation definition: the entry node for comparison is longer than {DECODED} bytes"
        ),
    )
}

/// Глубина разыменования при сравнении определений.
const DEPTH: usize = 32;

/// Записи нового определения в `Defs::ids`, `input` и `first` по распределителю (бриф
/// S1-76 П3, шаг 3; `docs/tasks/S1-76/measurements.md` §9).
const DEF_ENTRIES: usize = super::pass::entry::<(Vec<u8>, Vec<u8>), u32>()
    + super::pass::entry::<Vec<u8>, Vec<u32>>()
    + super::pass::entry::<Vec<u8>, u32>();

/// Значение цвета стороны для равенства (`design.md` §6а): компоненты — биты f32 после
/// −0 → +0; `Sep::def` — номер определения (имя и значения запасного и функции).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ColorVal {
    Gray(u32),
    Cmyk([u32; 4]),
    Sep {
        def: u32,
        tint: u32,
    },
    /// Прочее: целевым цветом не бывает.
    Other,
}

/// Цвет стороны в исполнении места.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SideColor {
    pub val: ColorVal,
    /// Тон части для `Tint::Same`: Separation и DeviceN с одним именем.
    pub tone: Option<u32>,
    /// Пространство — DeviceGray без замены: серый для `CmykFromGray`.
    pub gray: Option<u32>,
    /// Ключи `/Default*` словаря места (биты `DEFAULT_*`).
    pub defaults: u8,
    /// Байты возврата прежнего цвета или причина, по которой его не вернуть.
    pub restore: Result<Box<[u8]>, &'static str>,
    /// Заливка узором-шейдингом со своим `/ExtGState` (Т18).
    pub pattern_gs: bool,
    /// Оператор цвета (`set_by`): по нему часть глифа `d0` отличает цвет из глифа.
    pub set_by: Option<(ObjId, u64)>,
}

/// Оператор цвета файла.
#[derive(Debug)]
pub(crate) struct ColorOp {
    name: Box<[u8]>,
    /// Операнды, как в файле, каждый с пробелом после.
    operands: Box<[u8]>,
    /// Числа операндов: лексема `Real` — `parse::<f32>()`, целое — его значение.
    comps: Box<[u32]>,
    /// Поиски имён перед оператором: категория, имя, найденное значение.
    lookups: Vec<(Category, Box<[u8]>, Option<Value>)>,
    /// Выбор Device-семейства: ключ `/Default*` и заменено ли пространство.
    device: Option<(&'static [u8], bool)>,
}

/// Источник определения для записи.
#[derive(Clone, Debug)]
pub(crate) enum DefSrc {
    /// Весь косвенный объект — ссылка на него.
    Whole(ObjId),
    /// Прямой массив — новый косвенный объект с копией.
    Direct(Object),
    /// Новое определение `New`.
    New(Object),
}

/// Определение Separation.
#[derive(Clone, Debug)]
pub(crate) struct Def {
    /// Источник первого появления (у `New` без равного во входе — новый массив).
    pub src: DefSrc,
}

/// Определения имён: разобранные в проходе (`design.md` §6а) и `New` правил.
#[derive(Debug, Default)]
pub(crate) struct Defs {
    pub list: Vec<Def>,
    ids: BTreeMap<(Vec<u8>, Vec<u8>), u32>,
    /// Первое разобранное определение имени (`Existing`, Т19).
    pub first: BTreeMap<Vec<u8>, u32>,
    /// Определения имени во входе, с записями `/Colorants`, по первому появлению.
    pub input: BTreeMap<Vec<u8>, Vec<u32>>,
    /// Канон значений определений.
    canon: Canon,
}

impl Defs {
    fn intern(&mut self, name: &[u8], key: Vec<u8>, src: DefSrc) -> (u32, bool) {
        let entry = (name.to_vec(), key);
        if let Some(id) = self.ids.get(&entry) {
            return (*id, false);
        }
        let id = self.list.len() as u32;
        self.list.push(Def { src });
        self.ids.insert(entry, id);
        (id, true)
    }

    /// Замер Т17 и Т19 (бриф П2, Проверка 5): номер разобранного определения имени `name`
    /// с тем же значением запасного и функции, если такое есть. Канон — тот же, что у
    /// прохода (номера узлов общие), память не ограничена: только для замера.
    pub(crate) fn parsed(
        &mut self,
        doc: &Document,
        name: &[u8],
        alternate: &Object,
        function: &Object,
    ) -> Result<Option<u32>, Error> {
        let mut key = Vec::new();
        self.canon.start(usize::MAX);
        canon(Some(doc), alternate, &mut key, 0, &mut self.canon)?;
        canon(Some(doc), function, &mut key, 0, &mut self.canon)?;
        self.canon.start(usize::MAX);
        Ok(self.ids.get(&(name.to_vec(), key)).copied())
    }

    /// Начислено через канон за весь план (`Canon::total`).
    pub(crate) fn held(&self) -> usize {
        self.canon.total
    }

    /// Номер определения `New`: равное во входе — его номер. Отдаёт и рост памяти: канон
    /// нового массива и запись нового определения (как в `def_of`).
    pub(crate) fn new_def(&mut self, name: &[u8], alternate: [f32; 4]) -> (Option<u32>, usize) {
        let Some(array) = new_array(name, alternate) else {
            return (None, 0);
        };
        let Object::Array(items) = &array else {
            return (None, 0);
        };
        let (Some(alternate), Some(function)) = (items.get(2), items.get(3)) else {
            return (None, 0);
        };
        let mut key = Vec::new();
        // Новый массив ссылок не держит: канон без документа; память — в счёте `decide`.
        self.canon.start(usize::MAX);
        let parsed = canon(None, alternate, &mut key, 0, &mut self.canon).is_ok()
            && canon(None, function, &mut key, 0, &mut self.canon).is_ok();
        let grown = std::mem::take(&mut self.canon.grown);
        self.canon.start(usize::MAX);
        if !parsed {
            return (None, grown);
        }
        let cost = key.len() + 2 * name.len() + DEF_ENTRIES;
        let (id, new) = self.intern(name, key, DefSrc::New(array));
        (Some(id), grown + if new { cost } else { 0 })
    }
}

/// Число записи: `function::number`, обратное чтение (`parse::<f32>()`) — те же биты.
pub(crate) fn number(v: u32) -> Option<String> {
    let value = f32::from_bits(v);
    let text = crate::function::number(value)?;
    let back = text.parse::<f32>().ok()?;
    (plus_zero(back).to_bits() == plus_zero(value).to_bits()).then_some(text)
}

/// Число записи как число файла: целое или `Real`.
fn file_number(text: &str) -> Option<Object> {
    if text.contains('.') {
        Some(Object::Real(
            ifpdf_model::Real::new(text.parse::<f64>().ok()?).ok()?,
        ))
    } else {
        Some(Object::Int(text.parse().ok()?))
    }
}

/// `[/Separation /имя /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [c m
/// y k] /N 1 >>]` (Т17); число не пишется точно — `None`.
fn new_array(name: &[u8], alternate: [f32; 4]) -> Option<Object> {
    use ifpdf_model::{Dict, Name};
    let mut c1 = Vec::with_capacity(4);
    for v in alternate {
        c1.push(file_number(&number(plus_zero(v).to_bits())?)?);
    }
    let mut function = Dict::default();
    function.insert(Name::new("FunctionType"), Object::Int(2));
    function.insert(
        Name::new("Domain"),
        Object::Array(vec![Object::Int(0), Object::Int(1)]),
    );
    function.insert(Name::new("C0"), Object::Array(vec![Object::Int(0); 4]));
    function.insert(Name::new("C1"), Object::Array(c1));
    function.insert(Name::new("N"), Object::Int(1));
    Some(Object::Array(vec![
        Object::Name(Name::new("Separation")),
        Object::Name(Name::new(name.to_vec())),
        Object::Name(Name::new("DeviceCMYK")),
        Object::Dict(function),
    ]))
}

fn num(out: &mut Vec<u8>, v: f64) {
    let v = if v == 0.0 { 0.0 } else { v };
    out.push(b'n');
    out.extend_from_slice(&v.to_bits().to_be_bytes());
}

fn bytes(out: &mut Vec<u8>, tag: u8, data: &[u8]) {
    out.push(tag);
    out.extend_from_slice(&(data.len() as u64).to_be_bytes());
    out.extend_from_slice(data);
}

/// Канон объекта без ссылок (ссылка — её номер; у нового массива их нет).
fn canon_plain(object: &Object, out: &mut Vec<u8>, work: &mut usize) {
    *work += 1;
    match object {
        Object::Null => out.push(b'0'),
        Object::Bool(b) => out.extend_from_slice(if *b { b"t" } else { b"f" }),
        Object::Int(i) => num(out, *i as f64),
        Object::Real(r) => num(out, r.value()),
        Object::Str(s) => bytes(out, b's', s),
        Object::Name(n) => bytes(out, b'/', n.as_bytes()),
        Object::Array(items) => {
            out.push(b'[');
            items.iter().for_each(|i| canon_plain(i, out, work));
            out.push(b']');
        }
        Object::Dict(dict) => {
            let mut entries: Vec<_> = dict.iter().collect();
            entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            out.push(b'<');
            for (key, value) in entries {
                bytes(out, b'/', key.as_bytes());
                canon_plain(value, out, work);
            }
            out.push(b'>');
        }
        Object::Ref(id) => out.extend_from_slice(format!("R{} {}", id.num, id.r#gen).as_bytes()),
    }
}

/// Канон значения после разыменования (`design.md` §6а): объекты PDF по содержимому,
/// прямой или косвенный и сжатие потока не различаются, числа — по `f64`. Без документа
/// (новый массив) ссылок нет.
fn canon(
    doc: Option<&Document>,
    object: &Object,
    out: &mut Vec<u8>,
    depth: usize,
    state: &mut Canon,
) -> Result<(), Error> {
    if depth > DEPTH {
        return Err(Error::new(
            "pdf.limit",
            format!("Separation definition: nesting deeper than {DEPTH}"),
        ));
    }
    match (object, doc) {
        (Object::Ref(id), Some(doc)) => {
            if let Some(known) = state.memo.get(id) {
                out.extend_from_slice(known);
                return Ok(());
            }
            let mut own = Vec::new();
            match doc.value(*id)? {
                None => own.push(b'0'),
                Some(value) => canon_value(doc, &value, &mut own, depth + 1, state)?,
            }
            state.reserve(own.len() + super::pass::entry::<ObjId, Box<[u8]>>())?;
            out.extend_from_slice(&own);
            state.memo.insert(*id, own.into());
        }
        (Object::Array(items), _) => {
            let mut own = vec![b'['];
            for item in items {
                canon(doc, item, &mut own, depth + 1, state)?;
            }
            own.push(b']');
            state.node(own, out)?;
        }
        (Object::Dict(dict), _) => {
            let mut own = Vec::new();
            canon_dict(doc, dict, &[], &mut own, depth, state)?;
            state.node(own, out)?;
        }
        (other, _) => canon_plain(other, out, &mut 0),
    }
    Ok(())
}

fn canon_dict(
    doc: Option<&Document>,
    dict: &ifpdf_model::Dict,
    skip: &[&[u8]],
    out: &mut Vec<u8>,
    depth: usize,
    state: &mut Canon,
) -> Result<(), Error> {
    let mut entries: Vec<_> = dict
        .iter()
        .filter(|(k, _)| !skip.contains(&k.as_bytes()))
        .collect();
    entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    out.push(b'<');
    for (key, value) in entries {
        bytes(out, b'/', key.as_bytes());
        canon(doc, value, out, depth + 1, state)?;
    }
    out.push(b'>');
    Ok(())
}

fn canon_value(
    doc: &Document,
    value: &Value,
    out: &mut Vec<u8>,
    depth: usize,
    state: &mut Canon,
) -> Result<(), Error> {
    if let Some(stream) = value.stream() {
        let mut own = Vec::new();
        canon_dict(
            Some(doc),
            &stream.dict,
            &[b"Length", b"Filter", b"DecodeParms", b"DL"],
            &mut own,
            depth,
            state,
        )?;
        // Распаковка — не больше остатка предела памяти: копия в `own` ещё до `fits`.
        let limit = DECODED.min(state.room.saturating_sub(state.grown));
        let mut data = Vec::new();
        let decoded = doc.decode(stream, limit, &mut state.work, |block| {
            data.extend_from_slice(block)
        });
        if let Err(error) = decoded {
            // Поток упёрся в остаток памяти, а не в свой или общий бюджет распаковки —
            // отказ по `edit_memory`.
            if limit < DECODED && error.code() == "pdf.limit" && state.work.left() > 0 {
                state.fits(limit.saturating_add(1))?;
            }
            return Err(error.into());
        }
        if own.len() + data.len() > DECODED {
            return Err(too_long());
        }
        state.fits(own.len() + data.len())?;
        bytes(&mut own, b'd', &data);
        return state.node(own, out);
    }
    match value.object() {
        Some(object) => canon(Some(doc), object, out, depth, state),
        None => {
            out.push(b'0');
            Ok(())
        }
    }
}

fn same_value(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.holder() == b.holder() && a.id() == b.id() && a.object() == b.object()
        }
        _ => false,
    }
}

fn found(resources: &Resources<'_>, category: Category, name: &[u8]) -> Option<Value> {
    resources.lookup(category, name).ok().and_then(|r| r.value)
}

/// Оператор под сторону: `cs`/`CS`, `g`/`G` и т. д.
fn cased(name: &[u8], stroke: bool) -> Vec<u8> {
    match stroke {
        true => name.to_ascii_uppercase(),
        false => name.to_ascii_lowercase(),
    }
}

fn span_key(span: &Span) -> (ObjId, u64) {
    (span.from.stream.id(), span.from.offset)
}

/// Выбор пространства: `Arc` (держится, чтобы адрес не занял другой), первый оператор,
/// который его поставил, номер определения Separation.
type Select = (Arc<ColorSpace>, Arc<ColorOp>, Option<u32>);

/// Учёт цвета прохода.
#[derive(Debug, Default)]
pub(crate) struct Colors {
    /// Есть правило с `color`: иначе учёт цвета не ведётся.
    pub on: bool,
    ops: BTreeMap<(ObjId, u64), Arc<ColorOp>>,
    /// `Arc` пространства (адрес — только ключ) → первый оператор выбора, определение.
    selects: BTreeMap<usize, Select>,
    lookups: Vec<(Category, Box<[u8]>, Option<Value>)>,
    pub defs: Defs,
    /// Разобранные значения пространств → разобраны ли как выбор (`existing`): значение,
    /// встреченное сперва только в `/Colorants`, при выборе разбирается ещё раз (`first`).
    seen: BTreeMap<(ObjId, Option<ObjId>, Vec<u8>), bool>,
    pub table: Vec<SideColor>,
    ids: BTreeMap<SideColor, u32>,
    own: BTreeMap<ObjId, bool>,
    /// Рост `own` с прошлого `take_own` (бриф S1-76 П1, п. 3).
    own_grown: usize,
}

impl Colors {
    pub(crate) fn new(on: bool) -> Colors {
        Colors {
            on,
            ..Colors::default()
        }
    }

    /// Новая страница: связь `Arc` — на прогон.
    pub(crate) fn page(&mut self) -> usize {
        let freed = self.selects.len() * (NODE + 32);
        self.selects.clear();
        self.lookups.clear();
        freed
    }

    /// Поиск ресурса: имена перед оператором и определения имён. Отдаёт рост памяти;
    /// рост сверх остатка предела `room` — `pdf.limit` до роста.
    pub(crate) fn lookup(
        &mut self,
        doc: &Document,
        lookup: &Lookup<'_>,
        room: usize,
    ) -> Result<usize, Error> {
        self.defs.canon.start(room);
        let value = lookup.found.map(|(value, _)| value);
        if matches!(lookup.category, Category::ColorSpace | Category::Pattern) {
            self.lookups
                .push((lookup.category, lookup.name.into(), value.cloned()));
        }
        let Some(value) = value else {
            return Ok(0);
        };
        match lookup.category {
            Category::ColorSpace => self.space_defs(doc, value, true, 0)?,
            Category::XObject | Category::Shading | Category::Pattern => {
                let Some(resolved) = deref(doc, value)? else {
                    return Ok(0);
                };
                let Some(dict) = resolved.dict() else {
                    return Ok(0);
                };
                let target = match lookup.category {
                    Category::Pattern => {
                        if !matches!(dict.get(b"PatternType"), Some(Object::Int(2))) {
                            return Ok(0);
                        }
                        let Some(shading) = resolved.key(b"Shading") else {
                            return Ok(0);
                        };
                        let Some(shading) = deref(doc, &shading)? else {
                            return Ok(0);
                        };
                        shading.key(b"ColorSpace")
                    }
                    Category::XObject => {
                        if dict.get(b"Subtype").and_then(Object::as_name)
                            != Some(b"Image".as_slice())
                        {
                            return Ok(0);
                        }
                        resolved.key(b"ColorSpace")
                    }
                    _ => resolved.key(b"ColorSpace"),
                };
                if let Some(space) = target {
                    self.space_defs(doc, &space, true, 0)?;
                }
            }
            _ => {}
        }
        Ok(std::mem::take(&mut self.defs.canon.grown))
    }

    /// Определения в значении пространства: сам массив, база `Indexed` или `Pattern`,
    /// записи `/Colorants` DeviceN (только для `New`). Рост памяти — в счёт канона.
    fn space_defs(
        &mut self,
        doc: &Document,
        value: &Value,
        existing: bool,
        depth: usize,
    ) -> Result<(), Error> {
        if depth > 2 {
            return Ok(());
        }
        let seen = match value.object() {
            Some(Object::Ref(id)) => (*id, None, Vec::new()),
            Some(object) => {
                let mut key = Vec::new();
                canon_plain(object, &mut key, &mut 0);
                (value.holder(), value.id(), key)
            }
            None => (value.holder(), value.id(), Vec::new()),
        };
        match self.seen.get(&seen) {
            Some(&done) if done || !existing => return Ok(()),
            Some(_) => {}
            // Запись — по распределителю, с ёмкостью `Vec` ключа (S1-76 П2, постановление
            // 2026-12-06; замер — `method/leaf.rs`).
            None => self.defs.canon.reserve(
                super::pass::entry::<(ObjId, Option<ObjId>, Vec<u8>), bool>() + seen.2.capacity(),
            )?,
        }
        self.seen.insert(seen, existing);
        let Some(array) = deref(doc, value)? else {
            return Ok(());
        };
        let Some(Object::Array(items)) = array.object() else {
            return Ok(());
        };
        let family = items.first().and_then(Object::as_name).map(<[u8]>::to_vec);
        match family.as_deref() {
            Some(b"Separation") => {
                let Some(name) = items.get(1).and_then(Object::as_name) else {
                    return Ok(());
                };
                let (Some(alternate), Some(function)) = (items.get(2), items.get(3)) else {
                    return Ok(());
                };
                let mut key = Vec::new();
                canon(Some(doc), alternate, &mut key, 0, &mut self.defs.canon)?;
                canon(Some(doc), function, &mut key, 0, &mut self.defs.canon)?;
                let src = match array.id() {
                    Some(id) => DefSrc::Whole(id),
                    None => DefSrc::Direct(Object::Array(items.clone())),
                };
                self.defs
                    .canon
                    .reserve(key.len() + 2 * name.len() + DEF_ENTRIES)?;
                let (id, _) = self.defs.intern(name, key, src);
                let list = self.defs.input.entry(name.to_vec()).or_default();
                if !list.contains(&id) {
                    list.push(id);
                }
                if existing {
                    self.defs.first.entry(name.to_vec()).or_insert(id);
                }
            }
            Some(b"Indexed") | Some(b"Pattern") => {
                if let Some(base) = array.item(1) {
                    self.space_defs(doc, &base, existing, depth + 1)?;
                }
            }
            Some(b"DeviceN") | Some(b"NChannel") => {
                let colorants = array
                    .item(4)
                    .map(|a| deref(doc, &a))
                    .transpose()?
                    .flatten()
                    .and_then(|a| a.key(b"Colorants"))
                    .map(|c| deref(doc, &c))
                    .transpose()?
                    .flatten();
                if let Some(colorants) = colorants {
                    let keys: Vec<Vec<u8>> = colorants
                        .dict()
                        .map(|d| d.iter().map(|(k, _)| k.as_bytes().to_vec()).collect())
                        .unwrap_or_default();
                    for key in keys {
                        if let Some(space) = colorants.key(&key) {
                            self.space_defs(doc, &space, false, depth + 1)?;
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Оператор: запись оператора цвета и связь `Arc` → оператор выбора. Отдаёт рост
    /// памяти; рост канона сверх остатка предела `room` — `pdf.limit` до роста.
    pub(crate) fn operator(
        &mut self,
        doc: &Document,
        op: &Operator<'_>,
        room: usize,
    ) -> Result<usize, Error> {
        self.defs.canon.start(room);
        let lookups = std::mem::take(&mut self.lookups);
        let stroke = match op.name {
            b"g" | b"rg" | b"k" | b"cs" | b"sc" | b"scn" => false,
            b"G" | b"RG" | b"K" | b"CS" | b"SC" | b"SCN" => true,
            _ => return Ok(0),
        };
        let key = span_key(&op.span);
        let color = match stroke {
            true => &op.state.stroke,
            false => &op.state.fill,
        };
        let space = &color.space;
        let lower = op.name.to_ascii_lowercase();
        let family_name = match op.operands.first() {
            Some(Object::Name(n)) if lower == b"cs" => Some(n.as_bytes()),
            _ => None,
        };
        let device_key: Option<&'static [u8]> = match (lower.as_slice(), family_name) {
            (b"g", _) | (_, Some(b"DeviceGray")) => Some(b"DefaultGray"),
            (b"rg", _) | (_, Some(b"DeviceRGB")) => Some(b"DefaultRGB"),
            (b"k", _) | (_, Some(b"DeviceCMYK")) => Some(b"DefaultCMYK"),
            _ => None,
        };
        let plain = matches!(
            **space,
            ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
        );
        let mut grow = 0;
        let record = match self.ops.get(&key) {
            Some(record) => record.clone(),
            None => {
                let mut operands = Vec::new();
                let mut comps = Vec::new();
                for operand in op.operands {
                    ifpdf_cos::write::object(&mut operands, operand)
                        .map_err(|e| Error::new("pdf.malformed", e.message))?;
                    operands.push(b' ');
                    let value = match operand {
                        Object::Int(i) => Some(*i as f32),
                        Object::Real(r) => Some(
                            std::str::from_utf8(r.lexeme())
                                .ok()
                                .and_then(|t| t.parse::<f32>().ok())
                                .unwrap_or(r.value() as f32),
                        ),
                        _ => None,
                    };
                    comps.extend(value.map(|v| plus_zero(v).to_bits()));
                }
                let record = Arc::new(ColorOp {
                    name: op.name.into(),
                    operands: operands.into(),
                    comps: comps.into(),
                    lookups,
                    device: device_key.map(|k| (k, !plain)),
                });
                grow += super::pass::entry::<(ObjId, u64), Arc<ColorOp>>()
                    + 16
                    + std::mem::size_of::<ColorOp>()
                    + record.name.len()
                    + record.operands.len()
                    + 4 * record.comps.len()
                    + record.lookups.capacity()
                        * std::mem::size_of::<(Category, Box<[u8]>, Option<Value>)>()
                    + record.lookups.iter().map(|l| l.1.len() + 96).sum::<usize>();
                self.ops.insert(key, record.clone());
                record
            }
        };
        // Связь с выбором: `cs`/`CS` с именем ресурса, заменённое Device-семейство.
        let selects = match lower.as_slice() {
            b"cs" => {
                !matches!(
                    family_name,
                    Some(b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern")
                ) || !plain && device_key.is_some()
            }
            b"g" | b"rg" | b"k" => !plain,
            _ => false,
        };
        let ptr = Arc::as_ptr(space) as *const u8 as usize;
        if selects && !self.selects.contains_key(&ptr) {
            let def = match (&**space, op.operands.first()) {
                (ColorSpace::Separation { .. }, Some(Object::Name(name))) => record
                    .lookups
                    .iter()
                    .find(|(c, n, _)| *c == Category::ColorSpace && **n == *name.as_bytes())
                    .and_then(|(_, _, v)| v.clone())
                    .map(|v| self.def_of(doc, &v))
                    .transpose()?
                    .flatten(),
                _ => None,
            };
            self.selects.insert(ptr, (space.clone(), record, def));
            grow += NODE + 32;
        }
        Ok(grow + std::mem::take(&mut self.defs.canon.grown))
    }

    /// Номер определения массива Separation значения.
    fn def_of(&mut self, doc: &Document, value: &Value) -> Result<Option<u32>, Error> {
        let Some(array) = deref(doc, value)? else {
            return Ok(None);
        };
        let Some(Object::Array(items)) = array.object() else {
            return Ok(None);
        };
        if items.first().and_then(Object::as_name) != Some(b"Separation".as_slice()) {
            return Ok(None);
        }
        let (Some(name), Some(alternate), Some(function)) = (
            items.get(1).and_then(Object::as_name),
            items.get(2),
            items.get(3),
        ) else {
            return Ok(None);
        };
        let mut key = Vec::new();
        canon(Some(doc), alternate, &mut key, 0, &mut self.defs.canon)?;
        canon(Some(doc), function, &mut key, 0, &mut self.defs.canon)?;
        let src = match array.id() {
            Some(id) => DefSrc::Whole(id),
            None => DefSrc::Direct(Object::Array(items.clone())),
        };
        let cost = key.len() + 2 * name.len() + DEF_ENTRIES;
        self.defs.canon.fits(cost)?;
        let (id, new) = self.defs.intern(name, key, src);
        if new {
            self.defs.canon.grown += cost;
            self.defs.canon.total += cost;
        }
        Ok(Some(id))
    }

    /// Номер определения Separation пространства изображения (`design.md` §6б): тот же,
    /// что у разобранных в проходе. Отдаёт рост памяти; сверх остатка `room` — `pdf.limit`.
    pub(crate) fn image_def(
        &mut self,
        doc: &Document,
        value: &Value,
        room: usize,
    ) -> Result<(Option<u32>, usize), Error> {
        self.defs.canon.start(room);
        let def = self.def_of(doc, value)?;
        Ok((def, std::mem::take(&mut self.defs.canon.grown)))
    }

    /// Поток места со своими `/Resources` (страница — всегда).
    pub(crate) fn own(&mut self, doc: &Document, stream: Option<ObjId>) -> bool {
        let Some(id) = stream else { return true };
        if let Some(own) = self.own.get(&id) {
            return *own;
        }
        let own = doc
            .value(id)
            .ok()
            .flatten()
            .is_some_and(|v| v.dict().is_some_and(|d| d.get(b"Resources").is_some()));
        self.own.insert(id, own);
        self.own_grown += NODE + std::mem::size_of::<(ObjId, bool)>();
        own
    }

    /// Рост памяти `own` с прошлого вызова.
    pub(crate) fn take_own(&mut self) -> usize {
        std::mem::take(&mut self.own_grown)
    }

    /// Ключи `/Default*` словарей.
    pub(crate) fn defaults(dicts: &[&Resources<'_>]) -> u8 {
        let mut bits = 0;
        for (name, bit) in DEFAULTS {
            if dicts
                .iter()
                .any(|r| found(r, Category::ColorSpace, name).is_some())
            {
                bits |= bit;
            }
        }
        bits
    }

    /// Цвет стороны в исполнении: `place` — словарь места, `defaults` — ключи
    /// `/Default*` словарей места, `own` — у потока места свои `/Resources`.
    pub(crate) fn side(
        &mut self,
        doc: &Document,
        color: &Color<'_>,
        stroke: bool,
        place: &Resources<'_>,
        defaults: u8,
        own: bool,
    ) -> SideColor {
        let op = color
            .set_by
            .as_ref()
            .and_then(|s| self.ops.get(&span_key(s)).cloned());
        let values = matches!(
            op.as_deref()
                .map(|o| o.name.to_ascii_lowercase())
                .as_deref(),
            Some(b"g" | b"rg" | b"k" | b"sc" | b"scn")
        );
        let comps: Vec<u32> = match (&op, values) {
            (Some(op), true) => op.comps.to_vec(),
            _ => color
                .components
                .iter()
                .map(|v| plus_zero(*v as f32).to_bits())
                .collect(),
        };
        let ptr = Arc::as_ptr(&color.space) as *const u8 as usize;
        let space = &*color.space;
        let val = match (space, comps.as_slice()) {
            (ColorSpace::DeviceGray, [g]) => ColorVal::Gray(*g),
            (ColorSpace::DeviceCMYK, [c, m, y, k]) => ColorVal::Cmyk([*c, *m, *y, *k]),
            (ColorSpace::Separation { .. }, [t]) => match self.selects.get(&ptr) {
                Some((_, _, Some(def))) => ColorVal::Sep {
                    def: *def,
                    tint: *t,
                },
                _ => ColorVal::Other,
            },
            _ => ColorVal::Other,
        };
        let tone = match (space, comps.as_slice()) {
            (ColorSpace::Separation { .. }, [t]) => Some(*t),
            (ColorSpace::DeviceN { names, .. }, [t]) if names.len() == 1 => Some(*t),
            _ => None,
        };
        let gray = match (space, comps.as_slice()) {
            (ColorSpace::DeviceGray, [g]) => Some(*g),
            _ => None,
        };
        let pattern_gs = color
            .pattern
            .as_ref()
            .is_some_and(|p| !p.tiling && p.pattern.key(b"ExtGState").is_some());
        let restore = match own {
            false => Err("stream of the place without its own /Resources"),
            true => self.restore(color, op.as_deref(), stroke, place, &comps),
        };
        let _ = doc;
        SideColor {
            val,
            tone,
            gray,
            defaults,
            restore,
            pattern_gs,
            set_by: color.set_by.as_ref().map(span_key),
        }
    }

    fn restore(
        &self,
        color: &Color<'_>,
        op: Option<&ColorOp>,
        stroke: bool,
        place: &Resources<'_>,
        comps: &[u32],
    ) -> Result<Box<[u8]>, &'static str> {
        let space = &*color.space;
        let device = |key: &'static [u8]| -> Result<(), &'static str> {
            match found(place, Category::ColorSpace, key) {
                None => Ok(()),
                Some(_) => Err(
                    "/Default* key in the dictionary of the place when choosing Device without replacement",
                ),
            }
        };
        let Some(op) = op else {
            if color.set_by.is_some() {
                return Err("the colour operator is not written");
            }
            // Начальный цвет.
            let (key, name): (&'static [u8], &[u8]) = match space {
                ColorSpace::DeviceGray => (b"DefaultGray", b"g"),
                ColorSpace::DeviceRGB => (b"DefaultRGB", b"rg"),
                ColorSpace::DeviceCMYK => (b"DefaultCMYK", b"k"),
                _ => return Err("the initial colour is not Device"),
            };
            device(key)?;
            let mut out = Vec::new();
            for v in comps {
                out.extend_from_slice(number(*v).ok_or("number of the initial colour")?.as_bytes());
                out.push(b' ');
            }
            out.extend(cased(name, stroke));
            return Ok(out.into());
        };
        let check = |op: &ColorOp| -> Result<(), &'static str> {
            for (category, name, original) in &op.lookups {
                if !same_value(found(place, *category, name).as_ref(), original.as_ref()) {
                    return Err("a name in the dictionary of the place gives another value");
                }
            }
            if let Some((key, replaced)) = op.device {
                match replaced {
                    false => device(key)?,
                    true => {
                        if !op.lookups.iter().any(|(c, n, v)| {
                            *c == Category::ColorSpace && **n == *key && v.is_some()
                        }) {
                            return Err("the /Default* replacement is not found");
                        }
                    }
                }
            }
            Ok(())
        };
        let lower = op.name.to_ascii_lowercase();
        let mut out = Vec::new();
        if matches!(lower.as_slice(), b"sc" | b"scn") {
            // Выбор пространства: Device без замены и `Pattern` без базы — именем семейства
            // (табл. 73), прочее — оператор, который поставил этот `Arc`.
            let family: Option<&[u8]> = match space {
                ColorSpace::DeviceGray => {
                    device(b"DefaultGray")?;
                    Some(b"/DeviceGray ")
                }
                ColorSpace::DeviceRGB => {
                    device(b"DefaultRGB")?;
                    Some(b"/DeviceRGB ")
                }
                ColorSpace::DeviceCMYK => {
                    device(b"DefaultCMYK")?;
                    Some(b"/DeviceCMYK ")
                }
                ColorSpace::Pattern { base: None } => Some(b"/Pattern "),
                _ => None,
            };
            match family {
                Some(family) => {
                    out.extend_from_slice(family);
                    out.extend(cased(b"cs", stroke));
                }
                None => {
                    let ptr = Arc::as_ptr(&color.space) as *const u8 as usize;
                    let Some((_, select, _)) = self.selects.get(&ptr) else {
                        return Err("the space selection is not written");
                    };
                    check(select)?;
                    out.extend_from_slice(&select.operands);
                    out.extend(cased(&select.name, stroke));
                }
            }
            out.push(b' ');
        }
        check(op)?;
        out.extend_from_slice(&op.operands);
        out.extend_from_slice(&op.name);
        Ok(out.into())
    }

    /// Номер цвета стороны в таблице. Отдаёт рост памяти.
    pub(crate) fn intern(&mut self, color: SideColor) -> (u32, usize) {
        if let Some(id) = self.ids.get(&color) {
            return (*id, 0);
        }
        // Запись `ids` — по распределителю (бриф S1-76 П3, шаг 3); элемент `table` — с
        // запасом.
        let grow = super::pass::entry::<SideColor, u32>()
            + NODE
            + 2 * std::mem::size_of::<SideColor>()
            + 2 * color.restore.as_ref().map_or(0, |b| b.len());
        let id = self.table.len() as u32;
        self.table.push(color.clone());
        self.ids.insert(color, id);
        (id, grow)
    }
}

/// Значение после разыменования ссылок (не глубже 8).
fn deref(doc: &Document, value: &Value) -> Result<Option<Value>, Error> {
    let mut current = value.clone();
    for _ in 0..8 {
        match current.object() {
            Some(Object::Ref(id)) => match doc.value(*id)? {
                Some(next) => current = next,
                None => return Ok(None),
            },
            _ => return Ok(Some(current)),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_content::{Flow, Interpreter, Options, Sink};
    use ifpdf_model::Bytes;

    /// Страница `contents` с `CS0` — Separation в ресурсах; содержимое — объект 4.
    fn doc(contents: &str) -> Document {
        let bytes = ifpdf_cos::testing::document(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            ifpdf_cos::testing::page(
                "4 0 R",
                "/Resources << /ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK \
                 << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >> >>",
            ),
            ifpdf_cos::testing::stream_object(contents.as_bytes(), ""),
        ]);
        Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("документ")
    }

    #[test]
    fn own_charged() {
        let doc = doc("0 0 1 1 re f");
        let mut colors = Colors::new(true);
        let id = ObjId::new(4, 0);
        colors.own(&doc, Some(id));
        assert!(colors.take_own() > 0, "новая запись — рост");
        colors.own(&doc, Some(id));
        assert_eq!(colors.take_own(), 0, "повтор — без роста");
        colors.own(&doc, None);
        assert_eq!(colors.take_own(), 0, "страница — без записи");
    }

    /// Передаёт поиски и операторы, кроме названных в `skip`, в `Colors`; после каждого
    /// переданного оператора — число поисков.
    struct Feed<'a> {
        doc: &'a Document,
        colors: Colors,
        skip: &'a [&'a [u8]],
        after: Vec<(Vec<u8>, usize)>,
    }

    impl Sink for Feed<'_> {
        fn lookup(&mut self, lookup: &Lookup<'_>) {
            self.colors
                .lookup(self.doc, lookup, usize::MAX)
                .expect("поиск");
        }

        fn operator(&mut self, op: &Operator<'_>) -> Flow {
            if !self.skip.contains(&op.name) {
                self.colors
                    .operator(self.doc, op, usize::MAX)
                    .expect("оператор");
                self.after
                    .push((op.name.to_vec(), self.colors.lookups.len()));
            }
            Flow::Continue
        }
    }

    fn feed<'a>(doc: &'a Document, skip: &'a [&'a [u8]]) -> Feed<'a> {
        let mut feed = Feed {
            doc,
            colors: Colors::new(true),
            skip,
            after: Vec::new(),
        };
        let interpreter = Interpreter::new(doc, Options::default())
            .expect("интерпретатор")
            .value;
        let page = doc.page(1).expect("страница").expect("есть");
        interpreter.run(&page, &mut feed).expect("прогон");
        feed
    }

    /// Поиски живут до `operator()` любого оператора или `page()` (бриф S1-76 П1, п. 4).
    #[test]
    fn lookups_one_operator() {
        // Событие `cs` не передаётся: поиск `CS0` встречает `operator()` нецветового `re`.
        let doc = doc("/CS0 cs 0 0 1 1 re f");
        let fed = feed(&doc, &[b"cs"]);
        assert_eq!(
            fed.after.first(),
            Some(&(b"re".to_vec(), 0)),
            "{:?}",
            fed.after
        );
        // Операторы не передаются: поиск остаётся до `page()`.
        let mut fed = feed(&doc, &[b"cs", b"re", b"f"]);
        assert!(!fed.colors.lookups.is_empty(), "поиски до `page()`");
        fed.colors.page();
        assert!(fed.colors.lookups.is_empty(), "`page()` чистит поиски");
    }

    /// Прямой рост `Canon` в `def_of` (бриф S1-76 П3, Т8): определение, которого `lookup` не
    /// встретил (объект 5 не в ресурсах), заводит сам `def_of`. `Defs::held` (итог, который
    /// снимается на выходе `decide`) растёт на тот же рост, что отдан проходу; повтор — без
    /// роста. Объект 6 — то же пространство с другим именем: узлы канона уже есть, поэтому
    /// весь его рост — записи определения (ревью диффа П3, ДП3-1).
    #[test]
    fn def_of_grows_total() {
        let bytes = ifpdf_cos::testing::document(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            ifpdf_cos::testing::page("4 0 R", ""),
            ifpdf_cos::testing::stream_object(b"0 0 1 1 re f", ""),
            b"[/Separation /Other /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [1 0 0 0] /N 1 >>]"
                .to_vec(),
            b"[/Separation /Other2 /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [1 0 0 0] /N 1 >>]"
                .to_vec(),
        ]);
        let doc =
            Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("документ");
        let value = doc.value(ObjId::new(5, 0)).expect("объект").expect("есть");
        let mut colors = Colors::new(true);
        let before = colors.defs.held();
        let (def, grown) = colors
            .image_def(&doc, &value, usize::MAX)
            .expect("определение");
        assert!(def.is_some(), "Separation — определение");
        assert!(grown > 0, "новое определение — рост");
        assert_eq!(
            colors.defs.held() - before,
            grown,
            "итог растёт на рост прохода"
        );
        let held = colors.defs.held();
        let (again, grown) = colors.image_def(&doc, &value, usize::MAX).expect("повтор");
        assert_eq!(
            (again, grown),
            (def, 0),
            "повтор — то же определение без роста"
        );
        assert_eq!(colors.defs.held(), held, "повтор — итог прежний");
        let other = doc.value(ObjId::new(6, 0)).expect("объект").expect("есть");
        let (_, grown) = colors.image_def(&doc, &other, usize::MAX).expect("второе");
        assert!(
            grown >= DEF_ENTRIES,
            "второе определение — записи Defs: {grown}"
        );
        assert_eq!(
            colors.defs.held() - held,
            grown,
            "итог растёт на рост второго"
        );
    }
}
