//! Reading of one step: dereferencing references, the warnings of the objects read, the place of
//! errors and warnings.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_cos::{Error, ErrorKind, ObjId, Object, Parsed, Store, Warning};

use crate::Read;
use crate::value::{Step, Value};

/// A value by key or index after dereferencing.
pub(crate) enum Got {
    /// There is no key.
    Absent,
    /// A reference to a missing or free object (§7.3.10).
    Missing(ObjId),
    Found(Value),
}

/// The context of one step. At open it collects the numbers of the objects read; a lazy step skips
/// the warnings of the objects read at open.
pub(crate) struct Reader<'d> {
    file: &'d Store,
    skip: Option<&'d BTreeSet<ObjId>>,
    pub(crate) seen: BTreeSet<ObjId>,
    pub(crate) warnings: Vec<Warning>,
    /// The step's own warnings: a repeat is looked up in a set, not by scanning `warnings` — the
    /// check is not quadratic in their number. The order is set by `warnings`.
    own: BTreeSet<(&'static str, String, Option<ObjId>, Option<usize>)>,
    /// The open view build: memory and budget. For lazy steps — `None`.
    build: Option<Build>,
}

/// The state of the open view build (brief S1-32, R2). The memory holds the `Arc` of each object
/// read within the budget, except the objects of leaf pages, until the end of the build: a repeat
/// of a number — the same `Arc` without `File::get`, at any `cache_items`. The budget is the sum of
/// `Parsed::items` of each logical read that returned an object, from memory, cache or with a
/// parse; the limit is `Limits::open_items`.
struct Build {
    memo: BTreeMap<ObjId, Arc<Parsed>>,
    used: usize,
    limit: usize,
    /// The first overflow: the caller may have swallowed the error (`tree::derefs`), the build will
    /// return it anyway. After it the build reads nothing more: each read is this same overflow
    /// (diff review of S1-32, S1).
    overflow: Option<Error>,
}

impl<'d> Reader<'d> {
    pub(crate) fn new(file: &'d Store, skip: Option<&'d BTreeSet<ObjId>>) -> Self {
        Self {
            file,
            skip,
            seen: BTreeSet::new(),
            warnings: Vec::new(),
            own: BTreeSet::new(),
            build: None,
        }
    }

    /// The open view build context: the build memory and the budget `limit` (brief S1-32, R2).
    pub(crate) fn building(file: &'d Store, limit: usize) -> Self {
        Self {
            build: Some(Build {
                memo: BTreeMap::new(),
                used: 0,
                limit,
                overflow: None,
            }),
            ..Self::new(file, None)
        }
    }

    /// The first overflow of the build budget, if any.
    pub(crate) fn take_overflow(&mut self) -> Option<Error> {
        self.build.as_mut().and_then(|build| build.overflow.take())
    }

    /// The document change layer: reading is as `File`'s, with edits.
    pub(crate) fn file(&self) -> &'d Store {
        self.file
    }

    /// `Store::get`; the value warnings — once per object per step. In an open view build — from
    /// its memory and counted against its budget.
    pub(crate) fn get(&mut self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        let parsed = self.load(id)?;
        if let Some(parsed) = &parsed {
            self.settle(id, parsed)?;
        }
        Ok(parsed)
    }

    /// A read without charging: the build memory, then `Store::get`; warnings as for `get`. Charged
    /// later by `settle` — or by no one, if it is a leaf object. After the build budget overflow —
    /// at once it, without reading: a swallowed error does not let reading and holding go on (diff
    /// review of S1-32, S1).
    fn load(&mut self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        if let Some(overflow) = self.build.as_ref().and_then(|build| build.overflow.clone()) {
            return Err(overflow);
        }
        let memo = self.build.as_ref().and_then(|build| build.memo.get(&id));
        let parsed = match memo {
            Some(parsed) => Some(parsed.clone()),
            None => self.file.get(id)?,
        };
        if let Some(parsed) = &parsed {
            let skipped = self.skip.is_some_and(|skip| skip.contains(&id));
            if !skipped && self.seen.insert(id) {
                self.warnings.extend(parsed.warnings.iter().cloned());
            }
        }
        Ok(parsed)
    }

    /// Charge a logical read to the build budget and remember the object in its memory, if the sum
    /// is within the limit. A sum beyond the limit — `Limit`, the object is not remembered; the
    /// first overflow is remembered. Outside a build — nothing.
    pub(crate) fn settle(&mut self, id: ObjId, parsed: &Arc<Parsed>) -> Result<(), Error> {
        let Some(build) = &mut self.build else {
            return Ok(());
        };
        build.used = build.used.saturating_add(parsed.items);
        if build.used <= build.limit {
            build.memo.entry(id).or_insert_with(|| parsed.clone());
            return Ok(());
        }
        let error = limit(
            self.file,
            Some(id),
            format!(
                "document view read more than {} object items (Limits::open_items)",
                build.limit
            ),
        );
        if build.overflow.is_none() {
            build.overflow = Some(error.clone());
        }
        Err(error)
    }

    /// An indirect object as a value.
    pub(crate) fn value(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        Ok(self.get(id)?.map(|parsed| Value::whole(parsed, id)))
    }

    /// A reference is dereferenced, a direct value is taken along the path without a copy. `raw` —
    /// `None` if there is no value; `Some(Some(id))` for a reference. `settle` — charge the object
    /// by reference at once.
    fn follow(
        &mut self,
        raw: Option<Option<ObjId>>,
        direct: impl FnOnce() -> Value,
        settle: bool,
    ) -> Result<Got, Error> {
        match raw {
            None => Ok(Got::Absent),
            Some(Some(id)) => {
                let parsed = if settle {
                    self.get(id)?
                } else {
                    self.load(id)?
                };
                Ok(match parsed {
                    Some(parsed) => Got::Found(Value::whole(parsed, id)),
                    None => Got::Missing(id),
                })
            }
            Some(None) => Ok(Got::Found(direct())),
        }
    }

    /// The value of a key of the dictionary (or stream dictionary) `base`.
    pub(crate) fn key(&mut self, base: &Value, key: &[u8]) -> Result<Got, Error> {
        let raw = base
            .dict()
            .and_then(|dict| dict.get(key))
            .map(Object::as_ref_id);
        self.follow(raw, || base.child(Step::key(key)), true)
    }

    /// An item of the array `base`.
    pub(crate) fn item(&mut self, base: &Value, index: usize) -> Result<Got, Error> {
        self.element(base, index, true)
    }

    /// An item of the array `base`; an object by reference is not charged: the caller charges it
    /// with `settle` when it learns the kind (a `/Kids` item: a node — yes, a leaf — no; brief
    /// S1-32, R2).
    pub(crate) fn item_unsettled(&mut self, base: &Value, index: usize) -> Result<Got, Error> {
        self.element(base, index, false)
    }

    fn element(&mut self, base: &Value, index: usize, settle: bool) -> Result<Got, Error> {
        let raw = match base.object() {
            Some(Object::Array(items)) => items.get(index).map(Object::as_ref_id),
            _ => None,
        };
        self.follow(raw, || base.child(Step::Index(index)), settle)
    }

    /// Its own warning; a repeat of the same one — once per step.
    pub(crate) fn warn(&mut self, warning: Warning) {
        let key = (
            warning.code,
            warning.text.clone(),
            warning.object,
            warning.offset,
        );
        if self.own.insert(key) {
            self.warnings.push(warning);
        }
    }

    pub(crate) fn finish<T>(self, value: T) -> Read<T> {
        Read {
            value,
            warnings: self.warnings,
        }
    }
}

/// A `Malformed` refusal in the object `object`.
pub(crate) fn malformed(file: &Store, object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Malformed,
        message: message.into(),
        object,
        offset: object.and_then(|id| file.offset_of(id)),
    }
}

/// The bytes of names and strings that the call result copies from the file into its items: in
/// total at most `Limits::file_bytes`, otherwise `Limit`. Otherwise a reference of many items to
/// one name or string the length of the file multiplies the copy by the number of items.
pub(crate) struct Copies {
    used: usize,
    limit: usize,
}

impl Copies {
    pub(crate) fn new(limit: usize) -> Self {
        Self { used: 0, limit }
    }

    pub(crate) fn spend(
        &mut self,
        file: &Store,
        object: Option<ObjId>,
        bytes: usize,
        what: &str,
    ) -> Result<(), Error> {
        self.used = self.used.saturating_add(bytes);
        if self.used > self.limit {
            return Err(limit(
                file,
                object,
                format!("too many bytes in copies of names and strings {what}"),
            ));
        }
        Ok(())
    }
}

/// A `Limit` refusal in the object `object`.
pub(crate) fn limit(file: &Store, object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Limit,
        ..malformed(file, object, message)
    }
}

/// A warning in the object `object`.
pub(crate) fn warning(
    file: &Store,
    code: &'static str,
    object: Option<ObjId>,
    text: impl Into<String>,
) -> Warning {
    Warning {
        code,
        text: text.into(),
        object,
        offset: object.and_then(|id| file.offset_of(id)),
    }
}

/// The value type for texts: without file content.
pub(crate) fn kind_of(object: Option<&Object>) -> &'static str {
    match object {
        None => "stream",
        Some(Object::Null) => "null",
        Some(Object::Bool(_)) => "boolean",
        Some(Object::Int(_)) => "integer",
        Some(Object::Real(_)) => "real",
        Some(Object::Str(_)) => "string",
        Some(Object::Name(_)) => "name",
        Some(Object::Array(_)) => "array",
        Some(Object::Dict(_)) => "dictionary",
        Some(Object::Ref(_)) => "reference",
    }
}

/// The object number for texts.
pub(crate) fn number(id: ObjId) -> String {
    format!("{} {}", id.num, id.r#gen)
}
