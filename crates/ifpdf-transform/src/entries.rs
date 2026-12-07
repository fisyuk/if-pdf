//! Цвет записей аннотаций, полей и формы (бриф S1-72 П2, пп. 2–7; design Р9): `/C`,
//! `/IC`, `/MK /BC`, `/MK /BG` — массивы 1, 3, 4 чисел, `/DA` — строка операторов
//! (§12.7.4.3). [`prepare`] — на исходном документе: обход держателей, отображение
//! «значение записи → новое», отказы п. 4. [`Prepared::commit`] — в транзакции `run` после
//! потоков и шага аннотаций: держатели обходятся заново по нынешнему её состоянию,
//! недостижимое не пишется и не считается. [`appearances_refused`] — отказ
//! `/NeedAppearances true` (п. 6).
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use ifpdf_content::ColorSpace;
use ifpdf_cos::lexer::{Lexer, TokenKind};
use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object, PageEdit, Put, Real};

use crate::error::{Error, code};
use crate::numbers;
use crate::pass::{Collected, Colors, Kind};
use crate::plan::Model;
use crate::report::{AnnotationEntries, Warning};

/// Шаг пути от тела косвенного объекта к прямому словарю в нём.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Key(&'static [u8]),
    Index(usize),
}

/// Место словаря: ближайший косвенный объект над ним и путь в его теле.
type At = (ObjId, Vec<Step>);

fn child(at: &At, step: Step) -> At {
    let mut path = at.1.clone();
    path.push(step);
    (at.0, path)
}

/// Место для отказов и предупреждений: `obj N G`, путь, ключ.
fn place(at: &At, key: &[u8]) -> String {
    let mut text = format!("obj {} {}", at.0.num, at.0.r#gen);
    for step in &at.1 {
        match step {
            Step::Key(name) => {
                text.push_str(" /");
                text.push_str(&String::from_utf8_lossy(name));
            }
            Step::Index(i) => text.push_str(&format!("[{i}]")),
        }
    }
    if !key.is_empty() {
        text.push_str(" /");
        text.push_str(&String::from_utf8_lossy(key));
    }
    text
}

/// Роль словаря-держателя (п. 2).
#[derive(Clone, Copy, Debug, Default)]
struct Role {
    /// Аннотация: элемент `/Annots` или словарь дерева полей с `/Subtype`.
    annotation: bool,
    /// Узел дерева `/AcroForm /Fields`.
    field: bool,
    /// Словарь `/AcroForm`.
    form: bool,
    /// Словарь `/MK`.
    mk: bool,
    /// Виджет (`/Subtype /Widget` или узел дерева полей): `/MK` под `/Default*` из `/DR`.
    widget: bool,
}

struct Holder {
    dict: Dict,
    role: Role,
}

/// Чтение объекта: тело-объект; поток, свободный или битый — `None` (п. 2: ссылка не
/// разрешается — `malformed`).
type Get<'g> = dyn Fn(ObjId) -> Option<Object> + 'g;

/// Работа обхода держателей и записи — в счёт `limits.work` вслед за потоками (принцип 7):
/// элемент массива, держатель, запись, лексема `/DA`, шаг пути, предок по `/Parent`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Work {
    pub(crate) used: u64,
    pub(crate) limit: u64,
}

impl Work {
    /// Счесть `n` единиц; `false` — предел превышен.
    fn tick(&mut self, n: u64) -> bool {
        self.used = self.used.saturating_add(n);
        self.used <= self.limit
    }

    fn check(&mut self, n: u64) -> Result<(), Error> {
        if self.tick(n) {
            Ok(())
        } else {
            Err(Error::new(
                code::LIMIT,
                "annotation entries: work limit exceeded",
            ))
        }
    }
}

fn body(parsed: Result<Option<Arc<ifpdf_model::Parsed>>, ifpdf_model::Error>) -> Option<Object> {
    match parsed.ok()??.body.clone() {
        Body::Object(object) => Some(object),
        Body::Stream(_) => None,
    }
}

fn resolve(get: &Get<'_>, value: &Object) -> Option<Object> {
    match value {
        Object::Ref(id) => get(*id),
        other => Some(other.clone()),
    }
}

fn subtype_is(dict: &Dict, name: &[u8]) -> bool {
    dict.get(b"Subtype").and_then(Object::as_name) == Some(name)
}

/// Обход держателей п. 2: `/Annots` страниц, `/AcroForm`, дерево `/Fields` → `/Kids`,
/// словари `/MK`. Повтор места — один держатель с объединённой ролью.
struct Walk<'g> {
    get: &'g Get<'g>,
    depth: usize,
    holders: BTreeMap<At, Holder>,
    malformed: usize,
    /// Пройденные узлы дерева полей (повтор не обходится).
    fields: BTreeSet<ObjId>,
    /// Глубина дерева полей сверх предела: место.
    too_deep: Option<String>,
    work: Work,
    /// Предел работы превышен: обход остановлен.
    over: bool,
}

impl<'g> Walk<'g> {
    fn new(get: &'g Get<'g>, depth: usize, work: Work) -> Walk<'g> {
        Walk {
            get,
            depth,
            holders: BTreeMap::new(),
            malformed: 0,
            fields: BTreeSet::new(),
            too_deep: None,
            work,
            over: false,
        }
    }

    /// Единица работы; `false` — предел превышен, обход стоит.
    fn tick(&mut self) -> bool {
        if !self.over && !self.work.tick(1) {
            self.over = true;
        }
        !self.over
    }

    /// Словарь значения `value`, лежащего в `at`: прямой — там же, по ссылке — объект.
    fn dict_at(&self, value: &Object, at: &At) -> Option<(At, Dict)> {
        match value {
            Object::Dict(dict) => Some((at.clone(), dict.clone())),
            Object::Ref(id) => match (self.get)(*id)? {
                Object::Dict(dict) => Some(((*id, Vec::new()), dict)),
                _ => None,
            },
            _ => None,
        }
    }

    fn array_at(&self, value: &Object, at: &At) -> Option<(At, Vec<Object>)> {
        match value {
            Object::Array(items) => Some((at.clone(), items.clone())),
            Object::Ref(id) => match (self.get)(*id)? {
                Object::Array(items) => Some(((*id, Vec::new()), items)),
                _ => None,
            },
            _ => None,
        }
    }

    fn add(&mut self, at: At, dict: Dict, role: Role) {
        if !self.tick() {
            return;
        }
        let first = !self.holders.contains_key(&at);
        let holder = self.holders.entry(at.clone()).or_insert_with(|| Holder {
            dict: dict.clone(),
            role: Role::default(),
        });
        holder.role.annotation |= role.annotation;
        holder.role.field |= role.field;
        holder.role.form |= role.form;
        holder.role.mk |= role.mk;
        holder.role.widget |= role.widget;
        if !(role.annotation || role.field) {
            return;
        }
        // Словарь `/MK` — свой держатель; повтор места объединяет признак виджета.
        if let Some(mk) = dict.get(b"MK") {
            match self.dict_at(mk, &child(&at, Step::Key(b"MK"))) {
                Some((mk_at, mk)) => self.add(
                    mk_at,
                    mk,
                    Role {
                        mk: true,
                        widget: role.widget,
                        ..Role::default()
                    },
                ),
                None => self.malformed += usize::from(first),
            }
        }
    }

    /// `/Annots` страницы `id` со словарём `dict`.
    fn page(&mut self, id: ObjId, dict: &Dict) {
        let Some(annots) = dict.get(b"Annots") else {
            return;
        };
        let Some((at, items)) = self.array_at(annots, &(id, vec![Step::Key(b"Annots")])) else {
            self.malformed += 1;
            return;
        };
        for (i, item) in items.iter().enumerate() {
            if !self.tick() {
                return;
            }
            match self.dict_at(item, &child(&at, Step::Index(i))) {
                Some((at, dict)) => {
                    let widget = subtype_is(&dict, b"Widget");
                    self.add(
                        at,
                        dict,
                        Role {
                            annotation: true,
                            widget,
                            ..Role::default()
                        },
                    );
                }
                None => self.malformed += 1,
            }
        }
    }

    /// `/AcroForm` каталога `root` и дерево полей; словарь формы, если есть.
    fn form(&mut self, root: ObjId, catalog: &Dict) -> Option<Dict> {
        let value = catalog.get(b"AcroForm")?;
        let Some((at, form)) = self.dict_at(value, &(root, vec![Step::Key(b"AcroForm")])) else {
            self.malformed += 1;
            return None;
        };
        self.add(
            at.clone(),
            form.clone(),
            Role {
                form: true,
                ..Role::default()
            },
        );
        if let Some(fields) = form.get(b"Fields") {
            match self.array_at(fields, &child(&at, Step::Key(b"Fields"))) {
                Some((at, items)) => {
                    for (i, item) in items.iter().enumerate() {
                        if !self.tick() {
                            break;
                        }
                        self.field(item, child(&at, Step::Index(i)), 0);
                    }
                }
                None => self.malformed += 1,
            }
        }
        Some(form)
    }

    fn field(&mut self, value: &Object, at: At, depth: usize) {
        if self.too_deep.is_some() || self.over {
            return;
        }
        if depth > self.depth {
            self.too_deep = Some(place(&at, b""));
            return;
        }
        if let Object::Ref(id) = value
            && !self.fields.insert(*id)
        {
            return;
        }
        let Some((at, dict)) = self.dict_at(value, &at) else {
            self.malformed += 1;
            return;
        };
        self.add(
            at.clone(),
            dict.clone(),
            Role {
                annotation: dict.contains_key(b"Subtype"),
                field: true,
                widget: true,
                ..Role::default()
            },
        );
        if let Some(kids) = dict.get(b"Kids") {
            match self.array_at(kids, &child(&at, Step::Key(b"Kids"))) {
                Some((at, items)) => {
                    for (i, item) in items.iter().enumerate() {
                        if !self.tick() {
                            return;
                        }
                        self.field(item, child(&at, Step::Index(i)), depth + 1);
                    }
                }
                None => self.malformed += 1,
            }
        }
    }
}

/// Обход документа от страниц `pages` и каталога: держатели и словарь формы; работа —
/// вслед за `work`, превышение — `over`.
fn walk<'g>(
    get: &'g Get<'g>,
    pages: &[ObjId],
    root: Option<ObjId>,
    depth: usize,
    work: Work,
) -> (Walk<'g>, Option<Dict>) {
    let mut walk = Walk::new(get, depth, work);
    for id in pages {
        if !walk.tick() {
            return (walk, None);
        }
        if let Some(Object::Dict(dict)) = get(*id) {
            walk.page(*id, &dict);
        }
    }
    let form = match root.and_then(|root| Some((root, get(root)?))) {
        Some((root, Object::Dict(catalog))) => walk.form(root, &catalog),
        _ => None,
    };
    (walk, form)
}

/// Вид записи.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Array,
    Da,
}

/// Переводимые записи словаря с ролью `role` (п. 2): `/IC` у Redact не трогается, `/DA`
/// аннотации — только у FreeText, Redact и Widget (табл. 177, 195).
fn entries(role: Role, dict: &Dict) -> Vec<(&'static [u8], Shape)> {
    if role.mk {
        return vec![(b"BC", Shape::Array), (b"BG", Shape::Array)];
    }
    let mut list = Vec::new();
    if role.annotation {
        list.push((&b"C"[..], Shape::Array));
        if !subtype_is(dict, b"Redact") {
            list.push((&b"IC"[..], Shape::Array));
        }
    }
    let da_subtype = [&b"FreeText"[..], b"Redact", b"Widget"]
        .iter()
        .any(|name| subtype_is(dict, name));
    if (role.annotation && da_subtype) || role.field || role.form {
        list.push((&b"DA"[..], Shape::Da));
    }
    list
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(i) => Some(*i as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// Device-пространство массива или оператора из `n` чисел (табл. 166; §8.6.4).
fn device(n: usize) -> Option<ColorSpace> {
    match n {
        1 => Some(ColorSpace::DeviceGray),
        3 => Some(ColorSpace::DeviceRGB),
        4 => Some(ColorSpace::DeviceCMYK),
        _ => None,
    }
}

/// Компоненты массива цвета: 0, 1, 3 или 4 числа; иное — `None` (`malformed`).
fn array_components(value: &Object) -> Option<Vec<f64>> {
    let Object::Array(items) = value else {
        return None;
    };
    let components: Vec<f64> = items.iter().map(number).collect::<Option<_>>()?;
    matches!(components.len(), 0 | 1 | 3 | 4).then_some(components)
}

/// Device-пространство `n` компонент переводится (строки Р2 «без `/Default*`»).
fn translates(colors: &mut Colors<'_>, n: usize) -> bool {
    device(n).is_some_and(|space| matches!(colors.kind(&space), Kind::Translate))
}

/// Перевод `components` пространства из `n` чисел: запись Р5 через пробел.
fn convert(colors: &mut Colors<'_>, n: usize, components: &[f64]) -> Result<String, Error> {
    let space = device(n).ok_or_else(|| Error::new(code::NOT_READY, "color entry length"))?;
    let intent = colors.intent(&Name::new(&b"RelativeColorimetric"[..]));
    let plates = colors
        .plates(&Arc::new(space), components, intent)
        .map_err(|e| Error::new(code::NOT_READY, format!("color conversion failed: {e}")))?;
    Ok(numbers::values(colors.target.model, &plates))
}

/// Числа записи Р5 → объекты массива: `0` и `1` — целые, прочее — `Real` от числа.
fn objects(text: &str) -> Result<Vec<Object>, Error> {
    text.split_ascii_whitespace()
        .map(|t| match t {
            "0" => Ok(Object::Int(0)),
            "1" => Ok(Object::Int(1)),
            _ => t
                .parse::<f64>()
                .ok()
                .and_then(|v| Real::new(v).ok())
                .map(Object::Real)
                .ok_or_else(|| Error::new(code::NOT_READY, "color entry number")),
        })
        .collect()
}

/// Итог перевода значения: новое (если меняется) и число `malformed` в нём.
#[derive(Clone, Debug)]
struct Translated {
    new: Option<Object>,
    malformed: usize,
}

fn translate_array(colors: &mut Colors<'_>, value: &Object) -> Result<Translated, Error> {
    let Some(components) = array_components(value) else {
        return Ok(Translated {
            new: None,
            malformed: 1,
        });
    };
    let n = components.len();
    let new = if n > 0 && translates(colors, n) {
        Some(Object::Array(objects(&convert(colors, n, &components)?)?))
    } else {
        None
    };
    Ok(Translated { new, malformed: 0 })
}

/// Оператор цвета `/DA` из шести (`g`, `G`, `rg`, `RG`, `k`, `K`).
struct DaOp {
    /// Число компонент оператора: 1, 3, 4.
    family: usize,
    /// Операнды — числа нужного числа; иначе `None` (`malformed`).
    components: Option<Vec<f64>>,
    /// От первого операнда до конца оператора.
    span: Range<usize>,
    fill: bool,
}

/// Разбор `/DA` на лексемы §7.2.
#[derive(Default)]
struct Da {
    ops: Vec<DaOp>,
    malformed: usize,
    /// Первый оператор, под которым отказ п. 4: `cs`, `CS`, `sc`, `scn`, `SC`, `SCN`,
    /// `ri`, `gs`.
    refused: Option<String>,
    /// Оборванная лексема.
    broken: bool,
    /// Лексем разобрано (работа).
    tokens: u64,
}

fn parse_da(bytes: &[u8]) -> Da {
    let limits = ifpdf_cos::Limits::default();
    let mut lexer = Lexer::new(bytes, 0);
    let mut stack: Vec<(Object, usize)> = Vec::new();
    let mut da = Da::default();
    loop {
        let token = match lexer.next() {
            Ok(Some(token)) => token,
            Ok(None) => break,
            Err(_) => {
                da.broken = true;
                break;
            }
        };
        da.tokens += 1;
        let word = token.bytes(bytes);
        if token.kind == TokenKind::Word && !matches!(word, b"true" | b"false" | b"null") {
            let family = match word {
                b"g" | b"G" => Some(1),
                b"rg" | b"RG" => Some(3),
                b"k" | b"K" => Some(4),
                _ => None,
            };
            if let Some(family) = family {
                let components = (stack.len() == family)
                    .then(|| {
                        stack
                            .iter()
                            .map(|(o, _)| number(o))
                            .collect::<Option<Vec<_>>>()
                    })
                    .flatten();
                da.malformed += usize::from(components.is_none());
                let start = stack.first().map_or(token.span.start, |(_, at)| *at);
                da.ops.push(DaOp {
                    family,
                    components,
                    span: start..token.span.end,
                    fill: word.first().is_some_and(u8::is_ascii_lowercase),
                });
            } else if matches!(
                word,
                b"cs" | b"CS" | b"sc" | b"scn" | b"SC" | b"SCN" | b"ri" | b"gs"
            ) && da.refused.is_none()
            {
                da.refused = Some(String::from_utf8_lossy(word).into_owned());
            }
            stack.clear();
            continue;
        }
        let start = token.span.start;
        match ifpdf_cos::operand(&mut lexer, token, &limits) {
            Ok((object, _)) => stack.push((object, start)),
            Err(_) => {
                da.broken = true;
                break;
            }
        }
    }
    da
}

/// Перевод `/DA`: правка только мест переведённых операторов, прочие байты прежние.
fn translate_da(colors: &mut Colors<'_>, bytes: &[u8], da: &Da) -> Result<Translated, Error> {
    let model = colors.target.model;
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut last = 0;
    let mut changed = false;
    for op in &da.ops {
        let Some(components) = &op.components else {
            continue;
        };
        if !translates(colors, op.family) {
            continue;
        }
        let text = convert(colors, op.family, components)?;
        out.extend_from_slice(bytes.get(last..op.span.start).unwrap_or_default());
        out.extend_from_slice(format!("{text} {}", model.set_op(op.fill)).as_bytes());
        last = op.span.end;
        changed = true;
    }
    out.extend_from_slice(bytes.get(last..).unwrap_or_default());
    Ok(Translated {
        new: changed.then_some(Object::Str(out)),
        malformed: da.malformed,
    })
}

/// Семейства `/Default*` словаря ресурсов `resources` (1 — Gray, 3 — RGB, 4 — CMYK).
fn defaults_of(get: &Get<'_>, resources: Option<&Object>) -> BTreeSet<usize> {
    let mut families = BTreeSet::new();
    let Some(Object::Dict(resources)) = resources.and_then(|r| resolve(get, r)) else {
        return families;
    };
    let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace").and_then(|c| resolve(get, c))
    else {
        return families;
    };
    for (name, family) in [
        (&b"DefaultGray"[..], 1),
        (&b"DefaultRGB"[..], 3),
        (&b"DefaultCMYK"[..], 4),
    ] {
        if spaces.contains_key(name) {
            families.insert(family);
        }
    }
    families
}

/// Семейства значения под `/Default*` (п. 4): операторы из шести в `/DA` и, если
/// что-то переводится, — семейство модели цели.
fn da_families(colors: &mut Colors<'_>, da: &Da) -> BTreeSet<usize> {
    let mut families: BTreeSet<usize> = da.ops.iter().map(|op| op.family).collect();
    let translated = da
        .ops
        .iter()
        .any(|op| op.components.is_some() && translates(colors, op.family));
    if translated {
        families.insert(colors.target.model.components());
    }
    families
}

fn array_families(colors: &mut Colors<'_>, value: &Object) -> BTreeSet<usize> {
    let mut families = BTreeSet::new();
    if let Some(components) = array_components(value)
        && !components.is_empty()
    {
        families.insert(components.len());
        if translates(colors, components.len()) {
            families.insert(colors.target.model.components());
        }
    }
    families
}

/// Ключ отображения: вид и значение после разрешения ссылки.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Array(String),
    Da(Vec<u8>),
}

fn key(shape: Shape, value: &Object) -> Option<Key> {
    match (shape, value) {
        (Shape::Array, value) => Some(Key::Array(format!("{value:?}"))),
        (Shape::Da, Object::Str(bytes)) => Some(Key::Da(bytes.clone())),
        _ => None,
    }
}

/// Подготовленный перевод записей: отображение «значение → новое», страницы обхода.
pub(crate) struct Prepared {
    map: BTreeMap<Key, Translated>,
    /// Держатель и путь каждой записи с ключом отображения — для сверки с шагом плашек
    /// (S1-52 П1г, п. 5).
    paths: Vec<(ObjId, Vec<ifpdf_inks::walk::Step>)>,
    pages: Vec<ObjId>,
    depth: usize,
    model: Model,
    /// Работа после подготовки: запись продолжает счёт.
    work: Work,
}

fn page_ids(doc: &Document) -> Result<Vec<ObjId>, Error> {
    let mut pages = Vec::new();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        if let Some(id) = page?.id()
            && !pages.contains(&id)
        {
            pages.push(id);
        }
    }
    Ok(pages)
}

/// Подготовка (п. 5): обход держателей исходного документа, перевод значений, отказы п. 4
/// в `out`. Глубина дерева полей сверх `depth`, работа сверх `work.limit` — `pdf.limit`.
pub(crate) fn prepare(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    depth: usize,
    work: &mut Work,
) -> Result<Prepared, Error> {
    let get = |id: ObjId| body(doc.get(id));
    let pages = page_ids(doc)?;
    let (walk, form) = walk(&get, &pages, doc.store().root(), depth, *work);
    *work = walk.work;
    if walk.over {
        work.check(0)?;
    }
    if let Some(place) = walk.too_deep {
        return Err(Error::new(code::LIMIT, "field tree depth exceeds limit").with_places([place]));
    }
    let dr = defaults_of(&get, form.as_ref().and_then(|f| f.get(b"DR")));
    let mut map: BTreeMap<Key, Translated> = BTreeMap::new();
    let mut paths = Vec::new();
    for (at, holder) in &walk.holders {
        for (name, shape) in entries(holder.role, &holder.dict) {
            work.check(1)?;
            let Some(value) = holder.dict.get(name).and_then(|v| resolve(&get, v)) else {
                continue;
            };
            let Some(key) = key(shape, &value) else {
                continue;
            };
            let here = place(at, name);
            paths.push((at.0, inks_path(&at.1, name)));
            let families = match shape {
                Shape::Array => {
                    if let std::collections::btree_map::Entry::Vacant(slot) = map.entry(key) {
                        slot.insert(translate_array(colors, &value)?);
                    }
                    if holder.role.mk && holder.role.widget {
                        array_families(colors, &value)
                    } else {
                        BTreeSet::new()
                    }
                }
                Shape::Da => {
                    let Object::Str(bytes) = &value else {
                        continue;
                    };
                    let da = parse_da(bytes);
                    work.check(da.tokens)?;
                    if da.broken {
                        out.refuse(code::NOT_READY, "/DA broken token", here.clone());
                    }
                    if let Some(op) = &da.refused {
                        out.refuse(code::NOT_READY, &format!("/DA operator {op}"), here.clone());
                    }
                    if let std::collections::btree_map::Entry::Vacant(slot) = map.entry(key) {
                        slot.insert(translate_da(colors, bytes, &da)?);
                    }
                    da_families(colors, &da)
                }
            };
            if families.iter().any(|f| dr.contains(f)) {
                out.refuse(code::NOT_READY, "color entry under /Default* of /DR", here);
            }
        }
    }
    Ok(Prepared {
        map,
        paths,
        pages,
        depth,
        model: colors.target.model,
        work: *work,
    })
}

/// Путь записи `key` словаря по пути `path` — шагами `ifpdf-inks`.
fn inks_path(path: &[Step], key: &[u8]) -> Vec<ifpdf_inks::walk::Step> {
    let step = |step: &Step| match step {
        Step::Key(name) => ifpdf_inks::walk::Step::Key(Name::new(*name)),
        Step::Index(index) => ifpdf_inks::walk::Step::Index(*index),
    };
    let mut steps: Vec<_> = path.iter().map(step).collect();
    steps.push(ifpdf_inks::walk::Step::Key(Name::new(key)));
    steps
}

/// Правка прямого словаря по пути `path` в теле `object` на месте: значение ключа
/// вынимается обменом (`Dict::insert` отдаёт прежнее) и возвращается, без копии.
fn update(object: &mut Object, path: &[Step], f: &mut dyn FnMut(&mut Dict)) {
    let Some((first, rest)) = path.split_first() else {
        if let Object::Dict(dict) = object {
            f(dict);
        }
        return;
    };
    match (first, object) {
        (Step::Key(name), Object::Dict(dict)) => {
            if !dict.contains_key(name) {
                return;
            }
            let Some(mut value) = dict.insert(Name::new(*name), Object::Null) else {
                return;
            };
            update(&mut value, rest, f);
            dict.insert(Name::new(*name), value);
        }
        (Step::Index(i), Object::Array(items)) => {
            if let Some(item) = items.get_mut(*i) {
                update(item, rest, f);
            }
        }
        _ => {}
    }
}

impl Prepared {
    /// Держатели и пути записей (S1-52 П1г, п. 5).
    pub(crate) fn paths(&self) -> &[(ObjId, Vec<ifpdf_inks::walk::Step>)] {
        &self.paths
    }

    /// Запись (п. 5) в транзакции `run` после потоков и шага аннотаций: держатели — обход
    /// нынешнего состояния, запись — `put` ближайшего косвенного объекта; числа `Report`
    /// (п. 7) — только достижимое.
    pub(crate) fn commit(
        &self,
        edit: &mut PageEdit<'_>,
    ) -> Result<(AnnotationEntries, Vec<Warning>), ifpdf_model::Error> {
        let over = || {
            ifpdf_model::Error::new(
                ifpdf_model::ErrorKind::Limit,
                "annotation entries write: work limit exceeded",
            )
        };
        let mut report = AnnotationEntries::default();
        let mut redact: Vec<String> = Vec::new();
        let mut puts: Vec<(ObjId, Object)> = Vec::new();
        {
            let batch: &ifpdf_model::Batch<'_> = edit.batch();
            let get = |id: ObjId| body(batch.get(id));
            let (walk, _) = walk(
                &get,
                &self.pages,
                batch.store().root(),
                self.depth,
                self.work,
            );
            if walk.over {
                return Err(over());
            }
            let mut work = walk.work;
            report.malformed += walk.malformed;
            let mut by: BTreeMap<ObjId, Vec<(&[Step], &Holder)>> = BTreeMap::new();
            for ((id, path), holder) in &walk.holders {
                by.entry(*id).or_default().push((path, holder));
            }
            for (id, list) in by {
                let Some(original) = get(id) else {
                    continue;
                };
                let mut object = original.clone();
                for (path, holder) in list {
                    if !work.tick(1 + path.len() as u64) {
                        return Err(over());
                    }
                    let role = holder.role;
                    let at: At = (id, path.to_vec());
                    let mut mk_written = false;
                    let mut exceeded = false;
                    update(&mut object, path, &mut |dict| {
                        if role.annotation || role.field {
                            for name in [&b"DS"[..], b"RC", b"RV"] {
                                report.rich += usize::from(dict.contains_key(name));
                            }
                        }
                        if role.annotation
                            && subtype_is(dict, b"Redact")
                            && dict.contains_key(b"IC")
                            && self.model != Model::Rgb
                        {
                            report.redact_ic += 1;
                            redact.push(place(&at, b"IC"));
                        }
                        for (name, shape) in entries(role, dict) {
                            if !work.tick(1) {
                                exceeded = true;
                                return;
                            }
                            let Some(current) = dict.get(name) else {
                                continue;
                            };
                            let Some(value) = resolve(&get, current) else {
                                report.malformed += 1;
                                continue;
                            };
                            let Some(translated) =
                                key(shape, &value).and_then(|k| self.map.get(&k))
                            else {
                                continue;
                            };
                            report.malformed += translated.malformed;
                            let Some(new) = &translated.new else {
                                continue;
                            };
                            if *new == value {
                                continue;
                            }
                            dict.insert(Name::new(name), new.clone());
                            match name {
                                b"DA" => report.written_da += 1,
                                b"C" => report.written_c += 1,
                                b"IC" => report.written_ic += 1,
                                _ => mk_written = true,
                            }
                        }
                    });
                    if exceeded {
                        return Err(over());
                    }
                    report.written_mk += usize::from(mk_written);
                }
                if object != original {
                    puts.push((id, object));
                }
            }
        }
        for (id, object) in puts {
            edit.batch().put(id, Put::Object(object))?;
        }
        let mut warnings = Vec::new();
        if !redact.is_empty() {
            warnings.push(Warning {
                code: code::REDACT_IC.to_string(),
                message: format!(
                    "{} Redact /IC left in DeviceRGB (ISO 32000-2 table 195)",
                    redact.len()
                ),
                places: redact,
            });
        }
        Ok((report, warnings))
    }
}

/// Словарь потока `id`.
fn stream_dict(doc: &Document, value: &Object) -> Option<Dict> {
    let id = value.as_ref_id()?;
    match &doc.get(id).ok()??.body {
        Body::Stream(stream) => Some(stream.dict.clone()),
        Body::Object(_) => None,
    }
}

/// `/Resources` нынешнего вида `/AP /N` виджета: поток или состояние `/AS`.
fn appearance_resources(doc: &Document, get: &Get<'_>, widget: &Dict) -> Option<Object> {
    let Some(Object::Dict(ap)) = widget.get(b"AP").and_then(|ap| resolve(get, ap)) else {
        return None;
    };
    let normal = ap.get(b"N")?;
    let stream = match stream_dict(doc, normal) {
        Some(dict) => dict,
        None => {
            let Some(Object::Dict(states)) = resolve(get, normal) else {
                return None;
            };
            let state = widget.get(b"AS").and_then(Object::as_name)?;
            stream_dict(doc, states.get(state)?)?
        }
    };
    stream.get(b"Resources").cloned()
}

/// Отказ `/NeedAppearances true` (п. 6): у какого-то виджета пересобранный читателем вид
/// дал бы цвет вне модели. `translate` — `annotation_colors`. Подъём по `/Parent` глубже
/// `depth` и работа сверх `work.limit` — `pdf.limit`.
pub(crate) fn appearances_refused(
    doc: &Document,
    colors: &mut Colors<'_>,
    translate: bool,
    depth: usize,
    work: &mut Work,
) -> Result<bool, Error> {
    let get = |id: ObjId| body(doc.get(id));
    let pages = page_ids(doc)?;
    let (walk, form) = walk(&get, &pages, doc.store().root(), depth, *work);
    *work = walk.work;
    if walk.over {
        work.check(0)?;
    }
    if let Some(place) = walk.too_deep {
        return Err(Error::new(code::LIMIT, "field tree depth exceeds limit").with_places([place]));
    }
    let form_da = form.as_ref().and_then(|f| f.get(b"DA")).cloned();
    let dr = defaults_of(&get, form.as_ref().and_then(|f| f.get(b"DR")));
    for (at, holder) in &walk.holders {
        let widget = &holder.dict;
        work.check(1)?;
        if !subtype_is(widget, b"Widget") {
            continue;
        }
        // Цепочка: виджет, затем предки по `/Parent` (повтор — конец подъёма).
        let mut chain: Vec<Dict> = vec![widget.clone()];
        // Звено не держатель `/DA`: его `/DA` и при `true` не пишется (предок по
        // `/Parent` вне дерева `/Fields`).
        let mut unwritten: Vec<bool> = vec![false];
        let mut seen: BTreeSet<ObjId> = BTreeSet::new();
        if at.1.is_empty() {
            seen.insert(at.0);
        }
        let mut current = widget.clone();
        while let Some(parent) = current.get(b"Parent") {
            if let Object::Ref(id) = parent
                && !seen.insert(*id)
            {
                break;
            }
            if chain.len() > depth {
                return Err(Error::new(code::LIMIT, "field /Parent depth exceeds limit")
                    .with_places([place(at, b"Parent")]));
            }
            work.check(1)?;
            let Some(Object::Dict(dict)) = resolve(&get, parent) else {
                break;
            };
            let held = match parent {
                Object::Ref(id) => walk.holders.get(&(*id, Vec::new())).is_some_and(|h| {
                    entries(h.role, &h.dict)
                        .iter()
                        .any(|(name, _)| *name == b"DA")
                }),
                _ => false,
            };
            unwritten.push(!held);
            chain.push(dict.clone());
            current = dict;
        }
        let inherited = |name: &[u8]| chain.iter().find_map(|d| d.get(name)).cloned();
        let da_unwritten = chain
            .iter()
            .zip(&unwritten)
            .find(|(d, _)| d.contains_key(b"DA"))
            .is_some_and(|(_, unwritten)| *unwritten);
        let da = inherited(b"DA")
            .or_else(|| form_da.clone())
            .and_then(|v| resolve(&get, &v));
        let ff = inherited(b"Ff")
            .and_then(|v| resolve(&get, &v))
            .and_then(|v| v.as_int())
            .unwrap_or(0);
        // Бит 26 (RichText) `/Ff` (табл. 231); `/DS`, `/RV` (табл. 228).
        if ff & (1 << 25) != 0 || widget.contains_key(b"DS") || widget.contains_key(b"RV") {
            return Ok(true);
        }
        // `/AA /F` у виджета или предка (табл. 199; §12.6.3).
        let format = chain.iter().any(|d| {
            matches!(
                d.get(b"AA").and_then(|aa| resolve(&get, aa)),
                Some(Object::Dict(aa)) if aa.contains_key(b"F")
            )
        });
        if format {
            return Ok(true);
        }
        let mut defaults = dr.clone();
        defaults.extend(defaults_of(
            &get,
            appearance_resources(doc, &get, widget).as_ref(),
        ));
        let mut families: BTreeSet<usize> = BTreeSet::new();
        let mut translated = false;
        if let Some(Object::Str(bytes)) = &da {
            let parsed = parse_da(bytes);
            work.check(parsed.tokens)?;
            if parsed.broken || parsed.refused.is_some() {
                return Ok(true);
            }
            let da_translated = parsed
                .ops
                .iter()
                .any(|op| op.components.is_some() && translates(colors, op.family));
            if da_unwritten && da_translated {
                return Ok(true);
            }
            translated |= da_translated;
            families.extend(da_families(colors, &parsed));
        }
        if let Some(Object::Dict(mk)) = widget.get(b"MK").and_then(|mk| resolve(&get, mk)) {
            // `/I`, `/RI`, `/IX` — иконки (табл. 192).
            if [&b"I"[..], b"RI", b"IX"].iter().any(|k| mk.contains_key(k)) {
                return Ok(true);
            }
            for name in [&b"BC"[..], b"BG"] {
                if let Some(value) = mk.get(name).and_then(|v| resolve(&get, v)) {
                    if let Some(components) = array_components(&value) {
                        translated |=
                            !components.is_empty() && translates(colors, components.len());
                    }
                    families.extend(array_families(colors, &value));
                }
            }
        }
        if !translate && translated {
            return Ok(true);
        }
        if families.iter().any(|f| defaults.contains(f)) {
            return Ok(true);
        }
    }
    Ok(false)
}
