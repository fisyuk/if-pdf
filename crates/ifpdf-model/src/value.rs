//! Значение PDF без копии: разобранный косвенный объект и путь до значения в нём.
use std::sync::Arc;

use ifpdf_cos::{Body, Dict, ObjId, Object, Parsed, Stream};

/// Шаг пути внутри косвенного объекта: ключ словаря (у потока — его словаря) или
/// индекс массива. Ключ — `Arc`: клон значения не копирует байты ключа, сколько бы раз
/// его ни отдавали (ревью диффа S1-11, перепроверка).
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Step {
    Key(Arc<[u8]>),
    Index(usize),
}

impl Step {
    pub(crate) fn key(key: &[u8]) -> Step {
        Step::Key(Arc::from(key))
    }
}

/// A PDF value without a copy: the `Arc<Parsed>` of the indirect object where it lies and the path
/// to it.
#[derive(Clone, Debug)]
pub struct Value {
    parsed: Arc<Parsed>,
    holder: ObjId,
    path: Vec<Step>,
}

/// Что лежит по пути: значение или поток целиком.
pub(crate) enum Target<'p> {
    Object(&'p Object),
    Stream(&'p Stream),
}

/// Пройти путь от тела объекта; `None` — пути нет.
pub(crate) fn navigate<'p>(parsed: &'p Parsed, path: &[Step]) -> Option<Target<'p>> {
    let mut steps = path.iter();
    let mut current = match &parsed.body {
        Body::Object(object) => object,
        Body::Stream(stream) => match steps.next() {
            None => return Some(Target::Stream(stream)),
            Some(Step::Key(key)) => stream.dict.get(key)?,
            Some(Step::Index(_)) => return None,
        },
    };
    for step in steps {
        current = match (step, current) {
            (Step::Key(key), Object::Dict(dict)) => dict.get(key)?,
            (Step::Index(index), Object::Array(items)) => items.get(*index)?,
            _ => return None,
        };
    }
    Some(Target::Object(current))
}

/// Пустой словарь для мест, где словаря нет.
pub(crate) fn empty() -> &'static Dict {
    static EMPTY: std::sync::OnceLock<Dict> = std::sync::OnceLock::new();
    EMPTY.get_or_init(Dict::default)
}

impl Value {
    pub(crate) fn new(parsed: Arc<Parsed>, holder: ObjId, path: Vec<Step>) -> Self {
        Self {
            parsed,
            holder,
            path,
        }
    }

    /// The whole indirect object.
    pub(crate) fn whole(parsed: Arc<Parsed>, id: ObjId) -> Self {
        Self::new(parsed, id, Vec::new())
    }

    /// `Some` — the value is itself an indirect object (it was a reference).
    pub fn id(&self) -> Option<ObjId> {
        self.path.is_empty().then_some(self.holder)
    }

    /// The indirect object in which the value lies: the caller keeps count of what was read by it
    /// (brief S1-12, item 11).
    pub fn holder(&self) -> ObjId {
        self.holder
    }

    /// The value of a dictionary key (or stream dictionary) without dereferencing: a reference
    /// stays a reference. No key or not a dictionary — `None`.
    pub fn key(&self, key: &[u8]) -> Option<Value> {
        self.dict()?.get(key)?;
        Some(self.child(Step::key(key)))
    }

    /// An array element without dereferencing. No element or not an array — `None`.
    pub fn item(&self, index: usize) -> Option<Value> {
        match self.object()? {
            Object::Array(items) if index < items.len() => Some(self.child(Step::Index(index))),
            _ => None,
        }
    }

    /// The value; `None` for a stream.
    pub fn object(&self) -> Option<&Object> {
        match navigate(&self.parsed, &self.path)? {
            Target::Object(object) => Some(object),
            Target::Stream(_) => None,
        }
    }

    /// A dictionary or a stream dictionary.
    pub fn dict(&self) -> Option<&Dict> {
        match navigate(&self.parsed, &self.path)? {
            Target::Object(object) => object.as_dict(),
            Target::Stream(stream) => Some(&stream.dict),
        }
    }

    pub fn stream(&self) -> Option<&Stream> {
        match navigate(&self.parsed, &self.path)? {
            Target::Stream(stream) => Some(stream),
            Target::Object(_) => None,
        }
    }

    pub(crate) fn path(&self) -> &[Step] {
        &self.path
    }

    /// The parsed indirect object where the value lies: the holder of a tree entry is pinned by
    /// this `Arc` (brief S1-32, R3).
    pub(crate) fn parsed(&self) -> &Arc<Parsed> {
        &self.parsed
    }

    /// The value one step deeper without a copy.
    pub(crate) fn child(&self, step: Step) -> Value {
        let mut path = self.path.clone();
        path.push(step);
        Value::new(self.parsed.clone(), self.holder, path)
    }
}
