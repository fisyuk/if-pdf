//! Предупреждения и починки перевода цвета (бриф Р16): без повторов, не больше
//! предела записей (сверх — счёт по коду), без строк файла.
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::Warning;

/// The code 'by the standard, gs differs', class C of `ifpdf-content`
/// ([`ifpdf_content::BY_STANDARD`]).
pub use ifpdf_content::BY_STANDARD;

/// The result of the page colour conversion.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notes {
    /// `pdf.gs_reading`, `pdf.content`, `pdf.gs_limit`, [`BY_STANDARD`], `render.draft`.
    pub warnings: Vec<Warning>,
    /// `pdf.gs_repair`: gs complaints (R11), the kind of a page refusal.
    pub repairs: Vec<Warning>,
    /// Kinds that are not ready (`R5+`): drawing is skipped, the page is not ready.
    pub skipped: Vec<Warning>,
    /// Entries beyond the limit, by the code.
    pub dropped: BTreeMap<&'static str, u64>,
}

/// Куда идёт запись.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Bucket {
    Warning,
    Repair,
    Skipped,
}

#[derive(Debug, Default)]
pub(crate) struct Collector {
    notes: Notes,
    /// Уже записанные: текст-литерал не копируется, пока запись не новая (без выделений
    /// на повтор, бриф Р2).
    seen: BTreeSet<(Bucket, &'static str, Cow<'static, str>)>,
    limit: usize,
}

impl Collector {
    pub(crate) fn new(limit: usize) -> Collector {
        Collector {
            notes: Notes::default(),
            seen: BTreeSet::new(),
            limit,
        }
    }

    pub(crate) fn push(
        &mut self,
        bucket: Bucket,
        code: &'static str,
        text: impl Into<Cow<'static, str>>,
    ) {
        let key = (bucket, code, text.into());
        if self.seen.contains(&key) {
            return;
        }
        if self.seen.len() >= self.limit {
            *self.notes.dropped.entry(code).or_insert(0) += 1;
            return;
        }
        let warning = Warning {
            code,
            text: key.2.to_string(),
            object: None,
            offset: None,
        };
        self.seen.insert(key);
        match bucket {
            Bucket::Warning => self.notes.warnings.push(warning),
            Bucket::Repair => self.notes.repairs.push(warning),
            Bucket::Skipped => self.notes.skipped.push(warning),
        }
    }

    pub(crate) fn finish(self) -> Notes {
        self.notes
    }
}
