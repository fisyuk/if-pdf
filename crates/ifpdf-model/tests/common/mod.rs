//! Синтетика S1-11: построитель файлов, прогон вызовов модели и ожидания по столбцу
//! «Модель» таблиц брифа.
#![allow(dead_code)]

pub mod annot_cases;
pub mod cases;
pub mod layer_cases;
pub mod page_cases;

use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::{
    BoxKind, Bytes, Category, Document, Error, ErrorKind, Limits, ObjId, Object, Resources, Value,
};

/// Боксы по порядку: Media, Crop, Bleed, Trim, Art.
pub const BOXES: [BoxKind; 5] = [
    BoxKind::Media,
    BoxKind::Crop,
    BoxKind::Bleed,
    BoxKind::Trim,
    BoxKind::Art,
];

/// Категории ресурсов табл. 33 по порядку.
pub const CATEGORIES: [Category; 7] = [
    Category::ExtGState,
    Category::ColorSpace,
    Category::Pattern,
    Category::Shading,
    Category::XObject,
    Category::Font,
    Category::Properties,
];

/// Метка в левом нижнем углу MediaBox `[0 0 200 100]`: по её месту в растре виден поворот.
pub const MARK: &str = "0 g 0 0 20 20 re f";

/// Поток с данными `data` и записями словаря `entries`.
pub fn stream(entries: &str, data: &str) -> String {
    format!(
        "<< {entries} /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

/// Файл из тел `objects`; каталог — объект 1, номера `free` — свободные записи
/// поколения 1, прочие пропуски — свободные поколения 0. Ссылка на номер от `/Size`
/// (наибольший номер + 1) — на отсутствующий объект.
pub fn build(version: &str, objects: &[(u32, String)], trailer: &str, free: &[u32]) -> Vec<u8> {
    let mut builder = Builder::new(version);
    let mut rows = vec![(0, Row::Free(65535))];
    let mut sorted = objects.to_vec();
    sorted.sort_by_key(|(number, _)| *number);
    for (number, body) in &sorted {
        let at = builder.obj(*number, 0, body.as_bytes());
        rows.push((*number, Row::At(at, 0)));
    }
    for number in free {
        rows.push((*number, Row::Free(1)));
    }
    rows.sort_by_key(|(number, _)| *number);
    // Пропуски — свободные записи: одна подсекция с 0. Номера от `/Size` — вне таблицы.
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let known = rows
        .iter()
        .map(|(number, _)| *number)
        .collect::<std::collections::BTreeSet<_>>();
    for number in 1..size {
        if !known.contains(&number) {
            rows.push((number, Row::Free(0)));
        }
    }
    rows.sort_by_key(|(number, _)| *number);
    let xref = builder.table(&rows, &format!("/Size {size} /Root 1 0 R {trailer}"));
    builder.startxref(xref);
    builder.0
}

pub fn pdf(objects: &[(u32, &str)]) -> Vec<u8> {
    let owned = objects
        .iter()
        .map(|(number, body)| (*number, (*body).to_string()))
        .collect::<Vec<_>>();
    build("1.7", &owned, "", &[])
}

pub fn objects(list: &[(u32, &str)]) -> Vec<(u32, String)> {
    list.iter()
        .map(|(number, body)| (*number, (*body).to_string()))
        .collect()
}

/// Одна страница 3 с содержимым 4: каталог `catalog`, корень `root`, страница
/// `<< /Type /Page /Parent 2 0 R {page} /Contents 4 0 R >>` и тела `extra`.
pub fn single(catalog: &str, root: &str, page: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let mut list = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (
            2,
            format!("<< /Type /Pages /Count 1 /Kids [3 0 R] {root} >>"),
        ),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R {page} /Contents 4 0 R >>"),
        ),
        (4, stream("", MARK)),
    ];
    list.extend(objects(extra));
    build("1.7", &list, "", &[])
}

/// Страница с MediaBox `[0 0 200 100]`, пустыми ресурсами и ключами `page`.
pub fn page(page: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    single(
        "",
        "",
        &format!("/MediaBox [0 0 200 100] /Resources << >> {page}"),
        extra,
    )
}

/// Шаг модели.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Step {
    Open,
    Page,
    Boxes,
    Group,
    Contents,
    Annots,
    Lookup,
    Layers,
    Visible,
    Intents,
}

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Step::Open => "open",
            Step::Page => "page",
            Step::Boxes => "box",
            Step::Group => "group",
            Step::Contents => "contents",
            Step::Annots => "annots",
            Step::Lookup => "lookup",
            Step::Layers => "layers",
            Step::Visible => "visible",
            Step::Intents => "intents",
        }
    }
}

/// Итог шага по всем его вызовам: коды предупреждений и первая ошибка.
#[derive(Clone, Debug, Default)]
pub struct StepOut {
    pub codes: BTreeSet<&'static str>,
    pub error: Option<Error>,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub steps: BTreeMap<Step, StepOut>,
}

impl Outcome {
    fn codes(&mut self, step: Step, warnings: &[ifpdf_model::Warning]) {
        let out = self.steps.entry(step).or_default();
        out.codes
            .extend(warnings.iter().map(|warning| warning.code));
    }

    fn fail(&mut self, step: Step, error: Error) {
        let out = self.steps.entry(step).or_default();
        if out.error.is_none() {
            out.error = Some(error);
        }
    }

    fn take<T>(&mut self, step: Step, result: Result<ifpdf_model::Read<T>, Error>) -> Option<T> {
        match result {
            Ok(read) => {
                self.codes(step, &read.warnings);
                Some(read.value)
            }
            Err(error) => {
                self.fail(step, error);
                None
            }
        }
    }

    /// Короткая запись итога для таблицы A3.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for (step, out) in &self.steps {
            if let Some(error) = &out.error {
                parts.push(format!("{}: отказ «{}»", step.name(), error.message));
            }
            if !out.codes.is_empty() {
                let codes = out.codes.iter().copied().collect::<Vec<_>>().join(", ");
                parts.push(format!("{}: {codes}", step.name()));
            }
        }
        if parts.is_empty() {
            String::from("открыт, без предупреждений")
        } else {
            parts.join("; ")
        }
    }
}

pub fn open(bytes: &[u8]) -> Result<Document, Error> {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default())
}

/// Все вызовы модели по порядку контракта.
pub fn run(bytes: &[u8]) -> (Outcome, Option<Document>) {
    let mut outcome = Outcome::default();
    let document = match open(bytes) {
        Ok(document) => document,
        Err(error) => {
            outcome.fail(Step::Open, error);
            return (outcome, None);
        }
    };
    outcome.codes(Step::Open, document.warnings());
    let mut properties = Vec::new();
    for number in 1..=document.page_count() {
        let page = match document.page(number) {
            Some(Ok(page)) => page,
            Some(Err(error)) => {
                outcome.fail(Step::Page, error);
                continue;
            }
            None => continue,
        };
        outcome.codes(Step::Page, page.warnings());
        for kind in BOXES {
            outcome.take(Step::Boxes, page.declared(kind));
            outcome.take(Step::Boxes, page.effective(kind));
        }
        outcome.take(Step::Group, page.group());
        outcome.take(Step::Contents, page.contents());
        if let Some(annotations) = outcome.take(Step::Annots, page.annotations()) {
            for annotation in &annotations {
                let _ = annotation.printed();
            }
        }
        let mut forms = std::collections::BTreeSet::new();
        walk_resources(&mut outcome, &document, page.resources(), &mut forms);
        if let Ok(entries) = page.resources().entries(Category::Properties) {
            properties.extend(entries.value.into_iter().map(|(_, value)| oc_of(&value)));
        }
    }
    match document.layers() {
        Ok(layers) => {
            outcome.codes(Step::Layers, layers.warnings());
            for group in layers.groups() {
                let result = layers.visible(&Object::Ref(*group));
                outcome.take(Step::Visible, result);
            }
            for oc in &properties {
                let result = layers.visible(oc);
                outcome.take(Step::Visible, result);
            }
        }
        Err(error) => outcome.fail(Step::Layers, error),
    }
    let intents = document.output_intents();
    outcome.take(Step::Intents, intents);
    (outcome, Some(document))
}

/// `entries` и `lookup` каждой категории; `Resources::of` каждой формы XObject в
/// глубину, каждая форма — один раз.
pub fn walk_resources(
    outcome: &mut Outcome,
    document: &Document,
    resources: &Resources<'_>,
    forms: &mut std::collections::BTreeSet<ObjId>,
) {
    for category in CATEGORIES {
        let Some(entries) = outcome.take(Step::Lookup, resources.entries(category)) else {
            continue;
        };
        for (name, value) in entries {
            outcome.take(Step::Lookup, resources.lookup(category, name.as_bytes()));
            if category == Category::XObject && is_form(&value) {
                let Some(id) = value.id() else { continue };
                if !forms.insert(id) {
                    continue;
                }
                if let Some(Some(inner)) =
                    outcome.take(Step::Lookup, Resources::of(document, &value))
                {
                    walk_resources(outcome, document, &inner, forms);
                }
            }
        }
    }
}

/// Запись `/Properties` как в файле: ссылка у косвенной, сам словарь у прямой.
pub fn oc_of(value: &Value) -> Object {
    match value.id() {
        Some(id) => Object::Ref(id),
        None => value.object().cloned().unwrap_or(Object::Null),
    }
}

pub fn is_form(value: &Value) -> bool {
    value.stream().is_some()
        && value.dict().and_then(|dict| dict.get(b"Subtype"))
            == Some(&Object::Name(ifpdf_model::Name::new("Form")))
}

/// Ожидание по столбцу «Модель».
#[derive(Clone, Debug)]
pub enum Expect {
    /// Отказ `Malformed` на шаге: подстрока текста и номер объекта ошибки.
    Refuse(Step, &'static str, Option<u32>),
    /// Отказ `Limit` на шаге.
    Limit(Step, &'static str),
    /// Открыт; коды предупреждений по шагам ровно такие.
    Accept(&'static [(Step, &'static str)]),
}

/// Сверка итога с ожиданием; `Err` — что не так.
pub fn verify(outcome: &Outcome, expect: &Expect) -> Result<(), String> {
    match expect {
        Expect::Refuse(step, text, object) => {
            refused(outcome, *step, text, ErrorKind::Malformed, *object)
        }
        Expect::Limit(step, text) => refused(outcome, *step, text, ErrorKind::Limit, None),
        Expect::Accept(codes) => accepted(outcome, codes),
    }
}

fn errors(outcome: &Outcome) -> Vec<(Step, &Error)> {
    outcome
        .steps
        .iter()
        .filter_map(|(step, out)| out.error.as_ref().map(|error| (*step, error)))
        .collect()
}

fn refused(
    outcome: &Outcome,
    step: Step,
    text: &str,
    kind: ErrorKind,
    object: Option<u32>,
) -> Result<(), String> {
    let errors = errors(outcome);
    let [(at, error)] = errors.as_slice() else {
        return Err(format!(
            "ожидался один отказ на {}, итог: {}",
            step.name(),
            outcome.summary()
        ));
    };
    if *at != step || error.kind != kind || !error.message.contains(text) {
        return Err(format!(
            "ожидался отказ {kind:?} на {} с «{text}», итог: {}",
            step.name(),
            outcome.summary()
        ));
    }
    if let Some(number) = object
        && error.object.map(|id| id.num) != Some(number)
    {
        return Err(format!(
            "отказ в объекте {:?}, ожидался {number}",
            error.object
        ));
    }
    if error.object.is_some() && error.offset.is_none() {
        return Err(format!("у отказа нет смещения: {error}"));
    }
    Ok(())
}

fn accepted(outcome: &Outcome, codes: &[(Step, &str)]) -> Result<(), String> {
    if !errors(outcome).is_empty() {
        return Err(format!("ожидался приём, итог: {}", outcome.summary()));
    }
    let mut expected: BTreeMap<Step, BTreeSet<&str>> = BTreeMap::new();
    for (step, code) in codes {
        expected.entry(*step).or_default().insert(code);
    }
    for (step, out) in &outcome.steps {
        let want = expected.remove(step).unwrap_or_default();
        let got = out.codes.iter().copied().collect::<BTreeSet<&str>>();
        if got != want {
            return Err(format!("{}: коды {got:?}, ожидались {want:?}", step.name()));
        }
    }
    if let Some((step, want)) = expected.into_iter().next() {
        return Err(format!(
            "{}: шага нет, ожидались коды {want:?}",
            step.name()
        ));
    }
    Ok(())
}

/// Итог всех ленивых вызовов страницы `number` одной строкой: значения и
/// предупреждения каждого вызова. Для сверки потоков с последовательным обходом.
pub fn describe(document: &Document, number: usize) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let page = match document.page(number) {
        Some(Ok(page)) => page,
        Some(Err(error)) => return format!("{number}: {error:?}"),
        None => return format!("{number}: нет"),
    };
    let _ = write!(
        out,
        "{number}: id {:?} rotate {} unit {} media {:?} crop {:?} warnings {:?};",
        page.id(),
        page.rotate(),
        page.user_unit(),
        page.media_box(),
        page.crop_box(),
        page.warnings()
    );
    for kind in BOXES {
        let declared = page.declared(kind).map(|read| (read.value, read.warnings));
        let effective = page.effective(kind).map(|read| (read.value, read.warnings));
        let _ = write!(out, " {kind:?} {declared:?} {effective:?};");
    }
    let group = page.group().map(|read| {
        (
            read.value
                .map(|value| (value.id(), value.dict().map(|dict| dict.len()))),
            read.warnings,
        )
    });
    let _ = write!(out, " group {group:?};");
    let contents = page.contents().map(|read| {
        (
            read.value.iter().map(Value::id).collect::<Vec<_>>(),
            read.warnings,
        )
    });
    let _ = write!(out, " contents {contents:?};");
    let annotations = page.annotations().map(|read| {
        (
            read.value
                .iter()
                .map(|annotation| {
                    (
                        annotation.id,
                        annotation.subtype.clone(),
                        annotation.flags,
                        annotation.rect,
                        annotation.appearance.as_ref().map(Value::id),
                        annotation.printed(),
                    )
                })
                .collect::<Vec<_>>(),
            read.warnings,
        )
    });
    let _ = write!(out, " annots {annotations:?};");
    for category in CATEGORIES {
        let entries = page.resources().entries(category).map(|read| {
            (
                read.value
                    .iter()
                    .map(|(name, value)| (name.clone(), value.id(), value.object().cloned()))
                    .collect::<Vec<_>>(),
                read.warnings,
            )
        });
        let _ = write!(out, " {category:?} {entries:?};");
        if let Ok(read) = page.resources().entries(category) {
            for (name, _) in read.value {
                let found = page
                    .resources()
                    .lookup(category, name.as_bytes())
                    .map(|read| (read.value.map(|value| value.id()), read.warnings));
                let _ = write!(out, " lookup {found:?};");
            }
        }
    }
    out
}
