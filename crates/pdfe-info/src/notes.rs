//! Заметки отчёта (бриф S1-9, Р11): предупреждения модели и переписи как есть и свои
//! (`info.value`, `info.limit`); у страницы — «стр. N: …»; без повторов (код и текст), не
//! больше [`MAX`], затем одна `info.messages` — как `Notes` у `separate`. Заметка предела
//! вызова (одна на вызов) остаётся и сверх [`MAX`].
use std::borrow::Cow;
use std::collections::BTreeSet;

use crate::Note;

/// Заметок в отчёте не больше этого.
pub const MAX: usize = 100;

#[derive(Default)]
pub struct Notes {
    kept: Vec<Note>,
    more: usize,
    seen: BTreeSet<(Option<u32>, &'static str, String)>,
    /// Коды починки `pdf.repair_*` — до отбора повторов и предела (S1-61, Р6).
    repairs: BTreeSet<&'static str>,
}

impl Notes {
    pub fn add(&mut self, page: Option<u32>, code: &'static str, text: &str) {
        if code.starts_with("pdf.repair_") {
            self.repairs.insert(code);
        }
        let text = match page {
            Some(number) => format!("page {number}: {text}"),
            None => text.to_string(),
        };
        if !self.seen.insert((page, code, text.clone())) {
            return;
        }
        // Предел вызова — одна заметка на вызов: её не вытесняют заметки страниц до него.
        if self.kept.len() < MAX || code == crate::pages::LIMIT {
            self.kept.push(Note {
                page,
                code: Cow::Borrowed(code),
                text,
            });
        } else {
            self.more += 1;
        }
    }

    /// Разные коды починки по возрастанию (`FileData::repairs`).
    pub fn repairs(&self) -> Vec<String> {
        self.repairs
            .iter()
            .map(|code| String::from(*code))
            .collect()
    }

    /// Заметки страницы закончились: повтор возможен только внутри страницы.
    pub fn next_page(&mut self) {
        self.seen.retain(|(page, ..)| page.is_none());
    }

    pub fn finish(mut self) -> Vec<Note> {
        if self.more > 0 {
            self.kept.push(Note {
                page: None,
                code: Cow::Borrowed("info.messages"),
                text: format!("{} more notes are not shown", self.more),
            });
        }
        self.kept
    }
}
