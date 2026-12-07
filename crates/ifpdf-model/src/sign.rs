//! Signatures on save (brief S1-25, R11): whether the document is signed and the `pdf.signature`
//! warnings of the full save in `Saved::warnings`. Checking signatures and signing are out of the
//! task. Reading signatures and permissions (`Source`, `signed`, `perms`, `docmdp`, `present`) is
//! an API for the product's appending rules (`pdfe-incremental`, brief S1-51, T1).
//!
//! A document is signed if the catalog has `/Perms` (§12.8.4), `/AcroForm /SigFlags` has bit 2
//! AppendOnly (Table 219), or the tree `/AcroForm /Fields` has a field `/FT /Sig` with a `/V`
//! dictionary (§12.7.4.5). `/FT` and `/V` are inherited (§12.7.3.1, Table 220). Bit 1
//! SignaturesExist alone is an empty signature field, not a signature.
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_cos::{Body, Dict, Error, File, Limits, ObjId, Object, Parsed, Store, Warning};

use crate::document::Document;
use crate::read::number;

const CODE: &str = "pdf.signature";

/// Полная запись подписанного документа.
pub(crate) const FULL: &str = "full save makes digital signatures invalid";
/// Добавка к [`FULL`] при `/Perms /DocMDP` с P = 1.
pub(crate) const FINAL: &str =
    "certifying signature forbids any edit (DocMDP P = 1, ISO 32000-1 Table 254)";
/// P по умолчанию (табл. 254).
const DEFAULT_P: i64 = 2;

/// Предупреждения полной записи: подписанный документ — [`FULL`], при `/Perms /DocMDP`
/// с P = 1 — с добавкой [`FINAL`]; поля подписи не прочитаны — предупреждение с причиной.
pub(crate) fn warnings(doc: &Document) -> Vec<Warning> {
    let src = Source::of(doc);
    let mut out = Vec::new();
    match signed(src) {
        Ok(true) => {
            let p = perms(src)
                .ok()
                .flatten()
                .and_then(|perms| docmdp(src, &perms).ok().flatten());
            out.push(warning(if p == Some(1) {
                format!("{FULL}; {FINAL}")
            } else {
                FULL.to_string()
            }));
        }
        Ok(false) => {}
        Err(text) => out.push(warning(format!("signature fields are not checked: {text}"))),
    }
    out
}

/// The source revision of the document: the untouched file as it was parsed on opening
/// (`Store::file`). Signatures and their permissions belong to the source bytes, and edits of the
/// change layer do not affect the rule: an edit that removed `/Perms`, changed P or replaced the
/// catalog does not lift the P = 1 prohibition, and one that added `/Perms` does not create a
/// signature.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    store: &'a Store,
    limits: &'a Limits,
}

impl<'a> Source<'a> {
    pub fn of(doc: &'a Document) -> Self {
        Source {
            store: &doc.store,
            limits: &doc.limits,
        }
    }

    /// A source object: `None` — absent (§7.3.10); a read error — text.
    fn get(self, id: ObjId) -> Result<Option<Arc<Parsed>>, String> {
        let source = self.store.file().map_or(Ok(None), |file| file.get(id));
        source.map_err(|error| failed(id, &error))
    }

    /// The source catalog (the `/Root` of its trailer); without a source — empty.
    fn catalog(self) -> Result<Dict, String> {
        let Some(root) = self.store.file().map(File::root) else {
            return Ok(Dict::default());
        };
        match self.get(root)?.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Dict(catalog))) => Ok(catalog.clone()),
            _ => Err("source catalog is not a dictionary".into()),
        }
    }
}

fn warning(text: String) -> Warning {
    Warning {
        code: CODE,
        text,
        object: None,
        offset: None,
    }
}

/// Значение после разыменования: `null` (§7.3.7: то же, что нет ключа) и ссылка на
/// отсутствующий или свободный объект (§7.3.10) — `None`; ошибка чтения — текст для
/// предупреждения. Поток — `Some(Object::Null)`: «не тот тип» в каждом месте вызова
/// (ждут словарь, массив, имя или число).
fn resolve(src: Source<'_>, object: &Object) -> Result<Option<Object>, String> {
    let Object::Ref(id) = object else {
        return Ok(Some(object.clone()).filter(|object| *object != Object::Null));
    };
    let parsed = src.get(*id)?;
    Ok(parsed.and_then(|parsed| match &parsed.body {
        Body::Object(Object::Null) => None,
        Body::Object(object) => Some(object.clone()),
        Body::Stream(_) => Some(Object::Null),
    }))
}

/// Whether a key has a value (`null` — no, §7.3.7); a read error — it has: the signature rule is
/// cautious. The product uses the same to check `/Perms /UR3` when appending.
pub fn present(src: Source<'_>, dict: &Dict, key: &[u8]) -> bool {
    !matches!(entry(src, dict, key), Ok(None))
}

fn failed(id: ObjId, error: &Error) -> String {
    format!("object {}: {}", number(id), error.message)
}

/// The catalog's `/Perms`: a dictionary or `None`.
pub fn perms(src: Source<'_>) -> Result<Option<Dict>, String> {
    let catalog = src.catalog()?;
    let Some(raw) = catalog.get(b"Perms") else {
        return Ok(None);
    };
    match resolve(src, raw)? {
        None => Ok(None),
        Some(Object::Dict(dict)) => Ok(Some(dict)),
        Some(_) => Err("catalog /Perms is not a dictionary".into()),
    }
}

/// P of the certifying signature `/Perms /DocMDP` (Table 258): the signature dictionary →
/// `/Reference` (Table 252) → the reference dictionary with `/TransformMethod /DocMDP` (Table 253)
/// → `/TransformParams /P` (Table 254). `None` — no `/DocMDP`. No `/Reference`, DocMDP reference,
/// `/TransformParams` or `/P` — 2, the default value of Table 254.
pub fn docmdp(src: Source<'_>, perms: &Dict) -> Result<Option<i64>, String> {
    let Some(raw) = perms.get(b"DocMDP") else {
        return Ok(None);
    };
    let signature = match resolve(src, raw)? {
        None => return Ok(None),
        Some(Object::Dict(signature)) => signature,
        Some(_) => return Err("/Perms /DocMDP is not a signature dictionary".into()),
    };
    let references = match entry(src, &signature, b"Reference")? {
        None => return Ok(Some(DEFAULT_P)),
        Some(Object::Array(references)) => references,
        // Табл. 258 называет `/Reference` словарём ссылки, табл. 252 — массивом таких.
        Some(reference @ Object::Dict(_)) => vec![reference],
        Some(_) => return Err("DocMDP signature /Reference is not an array".into()),
    };
    for reference in references {
        let reference = match resolve(src, &reference)? {
            None => continue,
            Some(Object::Dict(reference)) => reference,
            Some(_) => return Err("DocMDP signature /Reference item is not a dictionary".into()),
        };
        let method = entry(src, &reference, b"TransformMethod")?;
        if !matches!(&method, Some(Object::Name(name)) if name.as_bytes() == b"DocMDP") {
            continue;
        }
        let params = match entry(src, &reference, b"TransformParams")? {
            None => return Ok(Some(DEFAULT_P)),
            Some(Object::Dict(params)) => params,
            Some(_) => return Err("DocMDP /TransformParams is not a dictionary".into()),
        };
        return match entry(src, &params, b"P")? {
            None => Ok(Some(DEFAULT_P)),
            Some(Object::Int(p)) => Ok(Some(p)),
            Some(Object::Real(p)) if p.value().fract() == 0.0 && p.value().abs() < 1e15 => {
                Ok(Some(p.value() as i64))
            }
            Some(_) => Err("DocMDP /P is not an integer".into()),
        };
    }
    Ok(Some(DEFAULT_P))
}

/// Значение ключа `key` после разыменования; нет ключа — `None`.
fn entry(src: Source<'_>, dict: &Dict, key: &[u8]) -> Result<Option<Object>, String> {
    match dict.get(key) {
        None => Ok(None),
        Some(raw) => resolve(src, raw),
    }
}

/// Whether the document is signed (R11).
pub fn signed(src: Source<'_>) -> Result<bool, String> {
    signed_with(src, &mut Walk::default())
}

/// [`signed`] со счётом обхода полей.
pub(crate) fn signed_with(src: Source<'_>, walk: &mut Walk) -> Result<bool, String> {
    let catalog = src.catalog()?;
    if present(src, &catalog, b"Perms") {
        return Ok(true);
    }
    let Some(raw) = catalog.get(b"AcroForm") else {
        return Ok(false);
    };
    let form = match resolve(src, raw)? {
        None => return Ok(false),
        Some(Object::Dict(form)) => form,
        Some(_) => return Err("/AcroForm is not a dictionary".into()),
    };
    if let Some(flags) = form.get(b"SigFlags")
        && let Some(Object::Int(flags)) = resolve(src, flags)?
        && flags & 2 != 0
    {
        return Ok(true);
    }
    let Some(raw) = form.get(b"Fields") else {
        return Ok(false);
    };
    let roots = match resolve(src, raw)? {
        None => return Ok(false),
        Some(Object::Array(roots)) => roots,
        Some(_) => return Err("/Fields is not an array".into()),
    };
    fields(src, roots, walk)
}

/// Поле на обходе: элемент `/Fields` или `/Kids`, унаследованные `/FT` и `/V` (общие
/// у всех детей, без копии), глубина.
struct Item {
    object: Object,
    kind: Option<Rc<Object>>,
    value: Option<Rc<Object>>,
    depth: usize,
}

/// Счёт обхода полей: элементов, положенных в стек за обход, и наибольший размер
/// стека.
#[derive(Debug, Default)]
pub(crate) struct Walk {
    pub(crate) pushed: usize,
    pub(crate) peak: usize,
}

/// Обход дерева полей без рекурсии: вложенность `/Kids` ≤ `Limits::depth`; поле и массив
/// `/Kids` по ссылке — один раз (повтор — пропуск); элементов, положенных в стек за
/// обход, — не больше `Limits::items`, сверх — «предел». Так обход линеен по размеру
/// файла: каждый объект по ссылке читается и копируется не больше раза.
fn fields(src: Source<'_>, roots: Vec<Object>, walk: &mut Walk) -> Result<bool, String> {
    let mut stack: Vec<Item> = Vec::new();
    push(src, &mut stack, walk, roots, (None, None, 0))?;
    let mut visited = BTreeSet::new();
    let mut arrays = BTreeSet::new();
    while let Some(item) = stack.pop() {
        // `/FT`, `/V` и `/Kids` поля: у поля по ссылке — копии из значения файла, у
        // прямого — `/Kids` вынимается без копии.
        let (kind, value, kids) = match item.object {
            Object::Ref(id) => {
                if !visited.insert(id) {
                    continue;
                }
                let Some(parsed) = src.get(id)? else {
                    continue;
                };
                match &parsed.body {
                    Body::Object(Object::Dict(field)) => {
                        (own(field, b"FT"), own(field, b"V"), own(field, b"Kids"))
                    }
                    // Поток вместо поля пропускается, как `null`.
                    Body::Object(Object::Null) | Body::Stream(_) => continue,
                    Body::Object(_) => return Err(NOT_FIELD.into()),
                }
            }
            Object::Dict(mut field) => (
                own(&field, b"FT"),
                own(&field, b"V"),
                field.remove(b"Kids").filter(|kids| *kids != Object::Null),
            ),
            Object::Null => continue,
            _ => return Err(NOT_FIELD.into()),
        };
        // Пара (`/FT`, `/V`) поля без своих ключей — та же, что у родителя, и уже
        // проверена.
        let own = kind.is_some() || value.is_some();
        let kind = kind.map(Rc::new).or(item.kind);
        let value = value.map(Rc::new).or(item.value);
        if own
            && let (Some(kind), Some(value)) = (&kind, &value)
            && is(
                src,
                kind,
                |kind| matches!(kind, Object::Name(name) if name.as_bytes() == b"Sig"),
            )?
            && is(src, value, |value| matches!(value, Object::Dict(_)))?
        {
            return Ok(true);
        }
        let kids = match kids {
            None => continue,
            Some(Object::Array(kids)) => kids,
            Some(Object::Ref(id)) => {
                // Массив по ссылке — один раз: повтор не кладёт его элементы снова.
                if !arrays.insert(id) {
                    continue;
                }
                let Some(parsed) = src.get(id)? else {
                    continue;
                };
                match &parsed.body {
                    Body::Object(Object::Array(kids)) => kids.clone(),
                    Body::Object(Object::Null) => continue,
                    _ => return Err(NOT_KIDS.into()),
                }
            }
            Some(_) => return Err(NOT_KIDS.into()),
        };
        let depth = item.depth + 1;
        if depth > src.limits.depth && !kids.is_empty() {
            return Err("field /Kids nesting exceeds the limit".into());
        }
        push(src, &mut stack, walk, kids, (kind, value, depth))?;
    }
    Ok(false)
}

const NOT_FIELD: &str = "/Fields or /Kids item is not a dictionary";

/// Свой ключ поля: прямой `null` — то же, что нет ключа (§7.3.7), и `/FT`, `/V`
/// наследуются от родителя.
fn own(field: &Dict, key: &[u8]) -> Option<Object> {
    field
        .get(key)
        .filter(|value| **value != Object::Null)
        .cloned()
}

const NOT_KIDS: &str = "field /Kids is not an array";

/// Положить элементы в стек обхода: счёт за обход — не больше `Limits::items`.
fn push(
    src: Source<'_>,
    stack: &mut Vec<Item>,
    walk: &mut Walk,
    objects: Vec<Object>,
    (kind, value, depth): (Option<Rc<Object>>, Option<Rc<Object>>, usize),
) -> Result<(), String> {
    let limit = src.limits.items;
    walk.pushed = walk.pushed.saturating_add(objects.len());
    if walk.pushed > limit {
        return Err(format!(
            "limit: more than {limit} items in the walk of /Fields and /Kids (Limits::items)"
        ));
    }
    stack.extend(objects.into_iter().rev().map(|object| Item {
        object,
        kind: kind.clone(),
        value: value.clone(),
        depth,
    }));
    walk.peak = walk.peak.max(stack.len());
    Ok(())
}

/// Значение (прямое или по ссылке) удовлетворяет `test` — без копии значения.
fn is(
    src: Source<'_>,
    object: &Object,
    test: impl FnOnce(&Object) -> bool,
) -> Result<bool, String> {
    match object {
        Object::Ref(id) => Ok(src
            .get(*id)?
            .is_some_and(|parsed| matches!(&parsed.body, Body::Object(object) if test(object)))),
        object => Ok(test(object)),
    }
}

#[cfg(test)]
mod tests;
