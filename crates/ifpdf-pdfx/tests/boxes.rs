//! Boxes, annotations against boxes and `ViewerPreferences` (brief S1-53 P3v–P6, A1–A4, checks "A.
//! Pairs"): 15930-7 §6.12, 6.17, 6.21. Pairs follow Principle (a): `error` rules of the mutation
//! minus those of the base = E_r.
use std::collections::BTreeSet;

use ifpdf_conform::{Cause, Level, Report};
use ifpdf_pdfx::X4;

mod common;
use common::{Base, swap, trapped};

const TRIM_XOR_ART: &str = "pdfx.boxes.trim_xor_art";
const NESTING: &str = "pdfx.boxes.nesting";
const PREFER_TRIM: &str = "pdfx.boxes.prefer_trim";
const ANNOT_OUTSIDE: &str = "pdfx.annot.outside";
const VIEWER_PREFS: &str = "pdfx.viewer_prefs";
const BOX_RULES: [&str; 4] = [TRIM_XOR_ART, NESTING, PREFER_TRIM, ANNOT_OUTSIDE];

fn levels(report: &Report, level: Level) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == level)
        .map(|f| f.rule)
        .collect()
}

fn count(report: &Report, rule: &str, level: Level) -> usize {
    report
        .findings
        .iter()
        .filter(|f| f.rule == rule && f.level == level)
        .count()
}

/// Pair: E_r = `error` rules of the mutation minus those of the base; `warned` — the rules
/// with a `warning` in the mutation and none in the base.
#[track_caller]
fn pair(base: &Base, expected: &[&str], warned: &[&str], mutate: impl Fn(&mut Base)) -> Report {
    let before = base.report(Some(&X4));
    let mut mutated = base.clone();
    mutate(&mut mutated);
    let after = mutated.report(Some(&X4));
    let diff = |level| -> BTreeSet<&str> {
        levels(&after, level)
            .difference(&levels(&before, level))
            .copied()
            .collect()
    };
    assert_eq!(
        diff(Level::Error),
        expected.iter().copied().collect(),
        "{:#?}\n{:#?}",
        after.findings,
        after.unchecked
    );
    assert_eq!(
        diff(Level::Warning),
        warned.iter().copied().collect(),
        "{:#?}",
        after.findings
    );
    after
}

fn page(m: &mut Base, add: &str) {
    m.page.push_str(add);
}

/// Base with a bleed: Media [0 0 612 792], Trim [10 10 602 782], Bleed [5 5 607 787], a Link
/// annotation 10 touching the bleed's corner from outside.
fn annotated() -> Base {
    let mut b = Base::x4();
    page(&mut b, " /BleedBox [5 5 607 787] /Annots [10 0 R]");
    b.extra = vec!["<< /Type /Annot /Subtype /Link /Rect [0 0 5 5] >>".to_string()];
    b
}

fn annot(m: &mut Base, subtype: &str, rect: &str) {
    m.extra[0] = format!("<< /Type /Annot /Subtype /{subtype} {rect} >>");
}

#[test]
fn bases_have_no_box_findings() {
    for b in [Base::x4(), Base::x4p(), annotated()] {
        let report = b.report(None);
        assert!(
            report
                .findings
                .iter()
                .all(|f| !BOX_RULES.contains(&f.rule) && f.rule != VIEWER_PREFS),
            "{:#?}",
            report.findings
        );
    }
}

#[test]
fn trim_xor_art() {
    let b = Base::x4();
    pair(&b, &[TRIM_XOR_ART], &[], |m| {
        page(m, " /ArtBox [10 10 602 782]")
    });
    pair(&b, &[TRIM_XOR_ART], &[], |m| {
        swap(&mut m.page, " /TrimBox [10 10 602 782]", "")
    });
    // Rollback 9: Trim only on the /Pages node is not inherited.
    pair(&b, &[TRIM_XOR_ART], &[], |m| {
        swap(&mut m.page, " /TrimBox [10 10 602 782]", "");
        m.pages.push_str(" /TrimBox [10 10 602 782]");
    });
    // Art only: a `warning`, no `error`.
    let report = pair(&b, &[], &[PREFER_TRIM], |m| {
        swap(&mut m.page, "/TrimBox", "/ArtBox")
    });
    assert_eq!(count(&report, PREFER_TRIM, Level::Warning), 1);
}

#[test]
fn nesting() {
    let b = Base::x4();
    // Trim beyond Bleed by 0.0004 — a `warning`, by 0.002 — an `error` (T11).
    pair(&b, &[], &[NESTING], |m| {
        page(m, " /BleedBox [10.0004 10 602 782]")
    });
    pair(&b, &[NESTING], &[], |m| {
        page(m, " /BleedBox [10.002 10 602 782]")
    });
    // Rollback 8: Trim wider than Media by 0.0004 pt is a `warning`.
    pair(&b, &[], &[NESTING], |m| {
        swap(
            &mut m.page,
            "/TrimBox [10 10 602 782]",
            "/TrimBox [10 10 612.0004 782]",
        )
    });
    // Touching is inside (closed sets).
    pair(&b, &[], &[], |m| page(m, " /BleedBox [5 5 602 787]"));
    // Bleed beyond an inherited Crop.
    pair(&b, &[NESTING], &[], |m| {
        page(m, " /BleedBox [0 0 612 792]");
        m.pages.push_str(" /CropBox [0 0 610 792]");
    });
    pair(&b, &[], &[], |m| {
        swap(
            &mut m.page,
            "/MediaBox [0 0 612 792]",
            "/MediaBox [612 792 0 0]",
        )
    });
    // One finding per page naming every pair.
    let report = pair(&b, &[NESTING], &[], |m| {
        page(m, " /BleedBox [20 20 590 770] /CropBox [0 0 600 792]")
    });
    assert_eq!(count(&report, NESTING, Level::Error), 1);
    let text = &report
        .findings
        .iter()
        .find(|f| f.rule == NESTING)
        .unwrap()
        .text;
    assert!(
        text.contains("/TrimBox [10 10 602 782] beyond /BleedBox [20 20 590 770]"),
        "{text}"
    );
    assert!(text.contains("beyond /CropBox [0 0 600 792]"), "{text}");
}

#[test]
fn malformed_box_is_unchecked() {
    let mut m = Base::x4();
    swap(
        &mut m.page,
        "/MediaBox [0 0 612 792]",
        "/MediaBox [0 0 612]",
    );
    let report = m.report(Some(&X4));
    for rule in BOX_RULES {
        assert!(
            report
                .unchecked
                .iter()
                .any(|u| u.rule == rule && u.cause == Cause::File && u.reason.contains("MediaBox")),
            "{rule}: {:#?}",
            report.unchecked
        );
        assert!(report.findings.iter().all(|f| f.rule != rule));
    }
}

#[test]
fn annotations() {
    let b = annotated();
    pair(&b, &[ANNOT_OUTSIDE], &[], |m| {
        annot(m, "Link", "/Rect [100 100 200 200]")
    });
    // Touching the bleed from outside — outside; overlapping by 0.0005 — a `warning` (T14).
    pair(&b, &[], &[], |m| annot(m, "Link", "/Rect [0 100 5 200]"));
    pair(&b, &[], &[ANNOT_OUTSIDE], |m| {
        annot(m, "Link", "/Rect [0 100 5.0005 200]")
    });
    // Rollback 10: flags are not honoured.
    pair(&b, &[ANNOT_OUTSIDE], &[], |m| {
        annot(m, "Widget", "/Rect [100 100 200 200] /F 0")
    });
    // PrinterMark: against Trim, not Bleed.
    pair(&b, &[], &[], |m| annot(m, "PrinterMark", "/Rect [5 5 9 9]"));
    pair(&b, &[ANNOT_OUTSIDE], &[], |m| {
        annot(m, "PrinterMark", "/Rect [100 100 200 200]")
    });
    // No BleedBox: against Trim.
    let mut no_bleed = annotated();
    swap(&mut no_bleed.page, " /BleedBox [5 5 607 787]", "");
    pair(&no_bleed, &[ANNOT_OUTSIDE], &[], |m| {
        annot(m, "Link", "/Rect [100 100 200 200]")
    });
    // No /Rect — `unchecked` `File`.
    let mut m = annotated();
    annot(&mut m, "Link", "");
    let report = m.report(Some(&X4));
    assert!(
        report.unchecked.iter().any(|u| u.rule == ANNOT_OUTSIDE
            && u.cause == Cause::File
            && u.reason.contains("Rect")),
        "{:#?}",
        report.unchecked
    );
}

#[test]
fn trapnet_inside_is_exempt() {
    let b = trapped();
    pair(&b, &[], &[], |m| {
        swap(&mut m.trapnet, "/Rect [0 0 0 0]", "/Rect [100 100 200 200]")
    });
}

/// Two pages: 3 with a bleed, 10 without.
fn two_pages() -> Base {
    let mut b = Base::x4();
    page(&mut b, " /BleedBox [5 5 607 787]");
    b.pages = "/Type /Pages /Count 2 /Kids [3 0 R 10 0 R]".to_string();
    b.extra = vec![
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /TrimBox [10 10 602 782] >>"
            .to_string(),
    ];
    b
}

fn prefs(m: &mut Base, add: &str) {
    swap(
        &mut m.catalog,
        "/Type /Catalog",
        &format!("/Type /Catalog /ViewerPreferences << {add} >>"),
    );
}

#[test]
fn viewer_prefs() {
    let b = Base::x4();
    pair(&b, &[VIEWER_PREFS], &[], |m| {
        prefs(m, "/PrintArea /CropBox")
    });
    pair(&b, &[VIEWER_PREFS], &[], |m| {
        prefs(m, "/ViewArea (MediaBox)")
    });
    pair(&b, &[], &[], |m| prefs(m, "/PrintClip /MediaBox"));
    pair(&b, &[], &[], |m| prefs(m, ""));
    // Rollback 11: /BleedBox needs a bleed on every page.
    let two = two_pages();
    pair(&two, &[VIEWER_PREFS], &[], |m| {
        prefs(m, "/ViewClip /BleedBox")
    });
    let mut both = two_pages();
    swap(
        &mut both.extra[0],
        "/TrimBox",
        "/BleedBox [5 5 607 787] /TrimBox",
    );
    pair(&both, &[], &[], |m| prefs(m, "/ViewClip /BleedBox"));
}
