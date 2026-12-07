//! Правила ExtGState и намерений П3б (бриф S1-53 П3б, п. 2): 15930-7 §6.13, 6.20, 6.23.
//! Держатели и находки — из обхода с классами Т41 ([`Facts::objects`]); держатель класса
//! «только непечатный» находок не даёт (15930-7 §6.2, абз. 2). Битый или непрочитанный
//! объект — `unchecked` правила, причина `File` (Т4).
use ifpdf_conform::{Cause, Collector, Level, Place};

use crate::facts::Facts;
use crate::{streams, walk};

/// `pdfx.gs.transfer`: у ExtGState нет `/TR`, `/HTP`; `/TR2` — только `/Default` (6.13).
pub(crate) fn transfer(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::TRANSFER);
}

/// `pdfx.gs.halftone`: `/HalftoneType` 1 или 5, без `/HalftoneName`; `/TransferFunction` —
/// только где требует PDF Reference (6.13, Т12). Без пространства условия ключ у основной
/// краски не решается — `unchecked` «нет намерения GTS_PDFX» (Т43).
pub(crate) fn halftone(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::HALFTONE);
    if let Some(text) = &facts.objects().halftone_unknown {
        out.unchecked(walk::HALFTONE, text.clone(), Cause::File);
    }
}

/// `pdfx.gs.blend_mode`: `/BM` — режимы табл. 7.2, 7.3 PDF Reference 1.6 или `Compatible`
/// (6.20).
pub(crate) fn blend_mode(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::BLEND);
}

/// `pdfx.intent`: `/RI` ExtGState и `/Intent` изображения — одно из четырёх имён (6.23).
/// The `ri` operand and `/Intent` of inline images come from the operator pass, which runs
/// with the `Content` rules (brief П3в–П6, decision B5). A scope is what a check reads:
/// without the `Content` scope no content stream is read, and this rule speaks for objects
/// only. The conformance guard relies on this: a write leaves content streams unchanged and
/// the guard counts only new errors and new `unchecked` results (DD5 ruling, 2026-12-06).
pub(crate) fn intent(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::INTENT);
    if out.wants(crate::ops::UNKNOWN_OPERATOR) {
        crate::ops::report(facts, out, walk::INTENT);
    }
}

/// `pdfx.intent.forbidden` (X-1:2001, X-1a:2001; 15930-1 annex A, informative, T36): a
/// `warning` for `/RI` of an ExtGState and, once per stream, for the `ri` operator. The
/// operator half reads content streams, so it runs with the `Content` scope as
/// [`intent`] does.
pub(crate) fn intent_forbidden(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = walk::INTENT_FORBIDDEN;
    let objects = facts.objects();
    if let Some(text) = &objects.unread {
        out.unchecked(RULE, text.clone(), Cause::File);
    }
    for found in objects.found.iter().filter(|found| found.rule == RULE) {
        out.finding(
            RULE,
            Level::Warning,
            Place {
                object: Some(found.object),
                key: found.key.clone(),
                ..Place::default()
            },
            found.text.clone(),
        );
    }
    if out.wants(crate::ops::UNKNOWN_OPERATOR) {
        crate::ops::report(facts, out, RULE);
    }
}
