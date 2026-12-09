//! Whether the gs compositor is on for a page (brief S1-20, R2; `research/27` §1): before
//! the page runs, its resources are looked through with nothing executed or decoded. The
//! compositor is on when a transparency sign lies in the resources, whether the content
//! uses it or not.
//!
//! The walk covers `/Resources` of the page and, recursively, the resources of forms, of
//! patterns (for a shading pattern its `/ExtGState`) and of Type 3 fonts; with
//! `annotations` also the annotations of the page (subtype `/Highlight`; `/BM`, `/CA`,
//! `/ca` of the dictionary) and the resources of their appearance `/AP /N` (`research/29`
//! §1.9; the `/Group` of the appearance is not a sign). Every indirect object is visited
//! once; every entry of the dictionaries is read. The page group is not a sign (§1, last
//! row of the table).
//!
//! A broken entry is not a sign. A reference to an undefined object ends the walk of its
//! category sub-dictionary: the entries after it in file order are not read, those before it
//! and the other categories are (S1-95 measure `s195_walk`, gs 10.08.0: `/A 999 0 R` before
//! `/G << /CA 0.5 >>` gives no compositor, after it the compositor). A number or a `null`
//! where a dictionary is needed does not stop the walk (the same measurement). Work: the elements of the objects read count against `items`, the memory of the
//! set of visited objects against `held` of the interpreter limits.
//!
//! One implementation for the render (`ifpdf-render`, `gs_compositor::enabled`) and for the
//! transform (`ifpdf-transform`: whether the render honours the page group; S1-54 Ch3a,
//! ruling on D2-A).

use std::collections::BTreeSet;

use ifpdf_model::{Category, Document, Name, ObjId, Object, Page, Resources, Value};

use crate::Limits;

/// The transparency sign in the resources of the page `page` (§1). `annotations`: the
/// annotations of the page are looked through too. `array_sign` (rollback A3, V8): `/BM`
/// as an array is a sign.
pub fn signs(
    doc: &Document,
    page: &Page<'_>,
    annotations: bool,
    array_sign: bool,
    limits: &Limits,
) -> Result<Walked, Exceeded> {
    let mut walk = Walk {
        doc,
        seen: BTreeSet::new(),
        items: 0,
        limits,
        array_sign,
    };
    let mut found = walk.resources(page.resources())?;
    if !found && annotations {
        found = walk.annotations(page)?;
    }
    Ok(Walked {
        found,
        items: walk.items,
        held: walk.held(),
    })
}

/// Outcome of the walk: the sign and the work (`items`, `held`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Walked {
    /// A transparency sign lies in the resources.
    pub found: bool,
    /// Elements of the objects read.
    pub items: usize,
    /// Bytes of the set of visited objects.
    pub held: usize,
}

/// The walk went over a limit of the interpreter: `what` is `items` or `held`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exceeded {
    /// Name of the limit.
    pub what: &'static str,
    /// What the walk needed.
    pub need: u64,
    /// The limit.
    pub limit: u64,
}

struct Walk<'d, 'l> {
    doc: &'d Document,
    seen: BTreeSet<ObjId>,
    items: usize,
    limits: &'l Limits,
    /// Rollback A3 (V8): `/BM` as an array is a sign.
    array_sign: bool,
}

/// Bytes per entry of the set of visited objects (an estimate of a `BTreeSet` node).
const SEEN_BYTES: usize = 32;

impl Walk<'_, '_> {
    fn held(&self) -> usize {
        self.seen.len().saturating_mul(SEEN_BYTES)
    }

    /// Counts the elements of a value; over the limit — [`Exceeded`] `items`.
    fn count(&mut self, n: usize) -> Result<(), Exceeded> {
        self.items = self.items.saturating_add(n.max(1));
        if self.items > self.limits.items {
            return Err(Exceeded {
                what: "items",
                need: self.items as u64,
                limit: self.limits.items as u64,
            });
        }
        Ok(())
    }

    /// An indirect object for the first time: `false` — seen already. The memory of the set
    /// counts in `held`.
    fn first(&mut self, value: &Value) -> Result<bool, Exceeded> {
        let Some(id) = value.id() else {
            return Ok(true);
        };
        if !self.seen.insert(id) {
            return Ok(false);
        }
        if self.held() > self.limits.held {
            return Err(Exceeded {
                what: "held",
                need: self.held() as u64,
                limit: self.limits.held as u64,
            });
        }
        Ok(true)
    }

    /// The value behind a reference, or the value itself; a reference to a missing object —
    /// `None`.
    fn resolve(&self, value: Value) -> Option<Value> {
        match value.object() {
            Some(Object::Ref(id)) => self.doc.value(*id).ok().flatten(),
            _ => Some(value),
        }
    }

    fn resources(&mut self, resources: &Resources<'_>) -> Result<bool, Exceeded> {
        self.count(resources.dict().len())?;
        for category in [
            Category::ExtGState,
            Category::XObject,
            Category::Pattern,
            Category::Font,
        ] {
            let Ok(entries) = resources.entries(category) else {
                continue;
            };
            self.count(entries.value.len())?;
            // The model skips an entry that refers to an undefined object (S1-95 P2, B3); gs
            // reads no entry after it.
            let before = self.before_missing(resources, category);
            let read = entries
                .value
                .into_iter()
                .take_while(|(name, _)| before.as_ref().is_none_or(|names| names.contains(name)));
            for (_, value) in read {
                let found = match category {
                    Category::ExtGState => self.ext_gstate(&value)?,
                    Category::XObject => self.xobject(&value)?,
                    Category::Pattern => self.pattern(&value)?,
                    _ => self.font(&value)?,
                };
                if found {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// The names of the `category` sub-dictionary before its first entry that refers to an
    /// undefined object, in file order; `None` — no such entry (or no sub-dictionary).
    fn before_missing(
        &self,
        resources: &Resources<'_>,
        category: Category,
    ) -> Option<BTreeSet<Name>> {
        let key: &[u8] = match category {
            Category::ExtGState => b"ExtGState",
            Category::XObject => b"XObject",
            Category::Pattern => b"Pattern",
            Category::Font => b"Font",
            _ => return None,
        };
        let held;
        let sub = match resources.dict().get(key)? {
            Object::Ref(id) => {
                held = self.doc.value(*id).ok().flatten()?;
                held.dict()?
            }
            Object::Dict(dict) => dict,
            _ => return None,
        };
        let mut before = BTreeSet::new();
        for (name, object) in sub.iter() {
            if let Some(id) = object.as_ref_id()
                && matches!(self.doc.value(id), Ok(None))
            {
                return Some(before);
            }
            before.insert(name.clone());
        }
        None
    }

    /// Own resources of a holder (form, pattern cell, Type 3 font).
    fn own_resources(&mut self, holder: &Value) -> Result<bool, Exceeded> {
        match Resources::of(self.doc, holder) {
            Ok(read) => match read.value {
                Some(resources) => self.resources(&resources),
                None => Ok(false),
            },
            Err(_) => Ok(false),
        }
    }

    /// `ExtGState` (§1): `/BM` — a name other than Normal and Compatible; `/SMask` — a
    /// dictionary or a name other than `/None`; `/CA`, `/ca` — a number other than 1
    /// (compared in `f64`).
    fn ext_gstate(&mut self, value: &Value) -> Result<bool, Exceeded> {
        if !self.first(value)? {
            return Ok(false);
        }
        let Some(dict) = value.dict() else {
            return Ok(false);
        };
        self.count(dict.len())?;
        if let Some(Object::Name(name)) = dict.get(b"BM")
            && !matches!(name.as_bytes(), b"Normal" | b"Compatible")
        {
            return Ok(true);
        }
        if self.array_sign && matches!(dict.get(b"BM"), Some(Object::Array(_))) {
            return Ok(true);
        }
        if let Some(mask) = value.key(b"SMask").and_then(|v| self.resolve(v)) {
            match mask.object() {
                Some(Object::Name(name)) if name.as_bytes() != b"None" => return Ok(true),
                Some(Object::Dict(_)) => return Ok(true),
                _ => {}
            }
        }
        for key in [&b"CA"[..], b"ca"] {
            let number = match dict.get(key) {
                Some(Object::Int(n)) => Some(*n as f64),
                Some(Object::Real(r)) => Some(r.value()),
                _ => None,
            };
            if number.is_some_and(|n| n != 1.0) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Form: the key `/Group` with a dictionary of any `/S`; otherwise its resources. Image:
    /// the key `/SMask` of any value, or `/SMaskInData` ≠ 0.
    fn xobject(&mut self, value: &Value) -> Result<bool, Exceeded> {
        if !self.first(value)? {
            return Ok(false);
        }
        let Some(dict) = value.dict() else {
            return Ok(false);
        };
        self.count(dict.len())?;
        match dict.get(b"Subtype").and_then(Object::as_name) {
            Some(b"Form") => {
                let group = value.key(b"Group").and_then(|v| self.resolve(v));
                if group.is_some_and(|g| matches!(g.object(), Some(Object::Dict(_)))) {
                    return Ok(true);
                }
                self.own_resources(value)
            }
            Some(b"Image") => {
                if dict.get(b"SMask").is_some() {
                    return Ok(true);
                }
                let in_data = match dict.get(b"SMaskInData") {
                    Some(Object::Int(n)) => *n != 0,
                    Some(Object::Real(r)) => r.value() != 0.0,
                    _ => false,
                };
                Ok(in_data)
            }
            _ => Ok(false),
        }
    }

    /// Pattern: a tiling cell — its resources; a shading pattern — its `/ExtGState`.
    fn pattern(&mut self, value: &Value) -> Result<bool, Exceeded> {
        if !self.first(value)? {
            return Ok(false);
        }
        if value.stream().is_some() {
            return self.own_resources(value);
        }
        match value.key(b"ExtGState").and_then(|v| self.resolve(v)) {
            Some(ext) => self.ext_gstate(&ext),
            None => Ok(false),
        }
    }

    /// Type 3 font: its resources.
    fn font(&mut self, value: &Value) -> Result<bool, Exceeded> {
        if !self.first(value)? {
            return Ok(false);
        }
        let Some(dict) = value.dict() else {
            return Ok(false);
        };
        if dict.get(b"Subtype").and_then(Object::as_name) != Some(b"Type3") {
            return Ok(false);
        }
        self.own_resources(value)
    }

    /// Annotations — every entry of `/Annots`, flags not read: `/Highlight`; `/BM` other
    /// than Normal, `/CA` or `/ca` ≠ 1 in the dictionary; the resources of the stream
    /// `/AP /N` (its `/Group` is not a sign).
    fn annotations(&mut self, page: &Page<'_>) -> Result<bool, Exceeded> {
        let Ok(read) = page.annotations() else {
            return Ok(false);
        };
        for annotation in read.value {
            let dict = annotation.dict();
            self.count(dict.len())?;
            if annotation.subtype.as_bytes() == b"Highlight" {
                return Ok(true);
            }
            if let Some(Object::Name(name)) = dict.get(b"BM")
                && name.as_bytes() != b"Normal"
            {
                return Ok(true);
            }
            for key in [&b"CA"[..], b"ca"] {
                let number = match dict.get(key) {
                    Some(Object::Int(n)) => Some(*n as f64),
                    Some(Object::Real(r)) => Some(r.value()),
                    _ => None,
                };
                if number.is_some_and(|n| n != 1.0) {
                    return Ok(true);
                }
            }
            // Only the resources of `/AP /N`, and only of a stream: gs does not look at a
            // dictionary of states, at `/R`, `/D`, or at the `/Group` of the appearance itself
            // (`research/29` §1.9, §1.11; brief S1-21, R4; measurement `z2_view.py`, `group_only`).
            let normal = annotation
                .value
                .key(b"AP")
                .and_then(|ap| self.resolve(ap))
                .and_then(|ap| ap.key(b"N"))
                .and_then(|normal| self.resolve(normal));
            if let Some(normal) = normal
                && normal.stream().is_some()
                && self.first(&normal)?
                && self.own_resources(&normal)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
