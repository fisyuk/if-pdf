//! А6 и А7 брифа S1-41 (Р6, Р12): подстановка невстроенных простых шрифтов вне карты.
//!
//! - `rollback_fit` — откат А6 «подгонка ширины снята» (`FontLimits::no_fit`): свой рендер
//!   случаев А4 (`S1-41-*`, `§19-174…180`, `187`; `tiffsep`) против хеша gs из
//!   `tests/text.tsv` — проваливает случаи с подгонкой; число — в `measurements.md`.
//! - `info_matches_render` — А7: файл подстановки сведений (`Font::substitute`, его читает
//!   `ifpdf-info`) равен файлу заметки рендера «подставлен F».
//! - `note_marks` — метки заметки, по которым стенд (`render_stand`) считает строку «текст
//!   подстановкой» (ревью диффа посадки 1, М3): по флагам — [`SUBSTITUTE_FLAGS`], `Helv` —
//!   [`SUBSTITUTE_ALIAS`], имя из карты — ни той, ни другой.

#[path = "text/build.rs"]
mod build;
#[path = "text/cases.rs"]
mod cases;
mod common;
#[path = "stroke/contour.rs"]
#[allow(dead_code)]
mod contour;
#[path = "text/families.rs"]
mod families;

use std::collections::BTreeMap;
use std::sync::Arc;

use cases::Expect;
use common::*;
use ifpdf_content::{Flow, Font, Interpreter, Paint, PaintKind, Sink, Substitute};
use ifpdf_model::Warning;
use ifpdf_render::{Bits, Options, SUBSTITUTE_ALIAS, SUBSTITUTE_CJK, SUBSTITUTE_FLAGS, render};

const FILE: &str = include_str!("text.tsv");

/// Случаи подстановки А4.
fn substituted(name: &str) -> bool {
    name.starts_with("S1-41-")
        || ["174", "175", "176", "177", "178", "179", "180", "187"]
            .iter()
            .any(|n| name == format!("§19-{n}"))
}

/// Хеши gs `tiffsep` из `text.tsv`: (имя, dpi) → хеш.
fn gs_hashes() -> BTreeMap<(String, u32), String> {
    FILE.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            (c.get(1) == Some(&"tiffsep")).then(|| {
                (
                    (c[0].to_string(), c[2].parse().unwrap()),
                    c[5].trim_start_matches("std:").to_string(),
                )
            })
        })
        .collect()
}

fn hash(pdf: &[u8], options: &Options) -> String {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    plates_hash(&to_gsref(&render(&doc, &page, options).unwrap().plates))
}

#[test]
fn rollback_fit() {
    let gs = gs_hashes();
    let (mut total, mut failed) = (0, Vec::new());
    for case in cases::all()
        .into_iter()
        .filter(|c| substituted(&c.name) && matches!(c.expect, Expect::Match))
    {
        // The resolutions `text.tsv` keeps (S1-81-P6: no 600 dpi for S1-41).
        for dpi in case
            .dpis
            .iter()
            .copied()
            .filter(|&dpi| families::at_resolution(&case.name, dpi))
        {
            let theirs = gs.get(&(case.name.clone(), dpi)).expect("строка text.tsv");
            let mut o = common::gs_options(dpi);
            o.bits = Bits::Eight;
            assert_eq!(
                &hash(&case.pdf, &o),
                theirs,
                "{} {dpi}: без отката",
                case.name
            );
            o.fonts.no_fit = true;
            total += 1;
            if &hash(&case.pdf, &o) != theirs {
                failed.push(format!("{} {dpi}", case.name));
            }
        }
    }
    eprintln!(
        "откат «подгонка ширины снята»: провалено {} из {total}: {}",
        failed.len(),
        failed.join(", ")
    );
    for name in ["S1-41-fit-sans", "S1-41-fit-serif-bold", "S1-41-fit-nofd"] {
        assert!(failed.iter().any(|f| f.starts_with(name)), "{name}");
    }
    assert!(
        !failed.iter().any(|f| f.starts_with("S1-41-wide")),
        "широкие /Widths — без подгонки"
    );
}

#[derive(Default)]
struct Fonts(Vec<Arc<Font>>);

impl Sink for Fonts {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, .. } = &paint.kind {
            self.0.push(Arc::clone(font));
        }
        Flow::Continue
    }
}

/// Подстановки шрифтов страницы (сведения, `Font::substitute`) и предупреждения её
/// рендера (72 dpi, черновик) — у случаев А4 и невстроенных.
fn observed() -> Vec<(String, Vec<Substitute>, Vec<Warning>)> {
    cases::all()
        .into_iter()
        .filter(|c| substituted(&c.name) || c.unembedded)
        .map(|case| {
            let doc = open(&case.pdf);
            let page = doc.page(1).unwrap().unwrap();
            let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
                .unwrap()
                .value;
            let mut sink = Fonts::default();
            interpreter.run(&page, &mut sink).unwrap();
            let subs = sink.0.iter().filter_map(|f| f.substitute).collect();
            let mut o = common::gs_options(72);
            o.draft = true;
            let rendered = render(&doc, &page, &o).unwrap();
            (case.name, subs, rendered.warnings)
        })
        .collect()
}

#[test]
fn info_matches_render() {
    let mut seen = 0;
    for (name, subs, warnings) in observed() {
        let info: Vec<&str> = subs.iter().filter_map(|s| s.file()).collect();
        let noted: Vec<&str> = warnings
            .iter()
            .filter_map(|w| w.text.split_once(" is not embedded: substituted with "))
            .map(|(_, rest)| rest.split([' ', ',']).next().unwrap())
            .collect();
        let mut a = info.clone();
        a.sort_unstable();
        a.dedup();
        let mut b = noted.clone();
        b.sort_unstable();
        b.dedup();
        assert_eq!(a, b, "{name}");
        seen += usize::from(!a.is_empty());
    }
    assert!(seen > 10, "случаев с подстановкой: {seen}");
}

#[test]
fn note_marks() {
    let mut seen = [0usize; 3];
    for (name, subs, warnings) in observed() {
        // Заметки подстановки — как их отбирает стенд.
        let notes: Vec<&str> = warnings
            .iter()
            .filter(|w| {
                w.code == "pdf.content" && w.text.contains("is not embedded: substituted with")
            })
            .map(|w| w.text.as_str())
            .collect();
        let counted = notes
            .iter()
            .filter(|t| t.contains(SUBSTITUTE_FLAGS) || t.contains(SUBSTITUTE_ALIAS))
            .count();
        let mut outside = false;
        for sub in &subs {
            let (slot, file, mark) = match *sub {
                Substitute::Flags(file) => (0, file, SUBSTITUTE_FLAGS),
                Substitute::Alias(file) => (1, file, SUBSTITUTE_ALIAS),
                Substitute::Named(file) => (2, file, " (class 2)"),
                // Symbol, ZapfDingbats (бриф S1-74, Р5): заметка — как у карты.
                Substitute::Symbolic(file) => (2, file, " (class 2)"),
                Substitute::Refused => continue,
                // Невстроенный CID (Р7): своя заметка, класс «по решению».
                Substitute::Cjk => {
                    assert!(
                        notes.iter().any(|t| t.contains(SUBSTITUTE_CJK)),
                        "{name}: нет заметки CJK: {notes:?}"
                    );
                    continue;
                }
            };
            outside |= slot < 2;
            seen[slot] += 1;
            let want = format!("substituted with {file}{mark}");
            assert!(
                notes.iter().any(|t| t.contains(&want)),
                "{name}: нет заметки «{want}»: {notes:?}"
            );
        }
        assert_eq!(
            counted > 0,
            outside,
            "{name}: счёт стенда {counted}: {notes:?}"
        );
    }
    assert!(
        seen.iter().all(|n| *n > 0),
        "по флагам, Helv, из карты: {seen:?}"
    );
}
