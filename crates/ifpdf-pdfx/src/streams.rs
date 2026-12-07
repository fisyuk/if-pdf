//! Правила потоков и XObject П3а (бриф S1-53 П3а, п. 5): 15930-7 §6.7, 6.8, 6.14, 6.16.
//! Находки и причины — из обхода с классами Т41 ([`Facts::objects`]); держатель класса
//! «только непечатный» находок не даёт (15930-7 §6.2, абз. 2). Битый или непрочитанный
//! объект — `unchecked` правила, причина `File` (Т4).
use ifpdf_conform::{Cause, Collector, Level, Place};

use crate::facts::Facts;
use crate::walk;

/// Находки и `unchecked` правила обхода.
pub(crate) fn report(facts: &Facts<'_>, out: &mut Collector, rule: &'static str) {
    let objects = facts.objects();
    if let Some(text) = &objects.unread {
        out.unchecked(rule, text.clone(), Cause::File);
    }
    if rule == walk::FILTER
        && let Some(text) = &objects.not_name
    {
        out.unchecked(rule, text.clone(), Cause::File);
    }
    for found in objects.found.iter().filter(|found| found.rule == rule) {
        out.finding(
            rule,
            Level::Error,
            Place {
                object: Some(found.object),
                key: found.key.clone(),
                ..Place::default()
            },
            found.text.clone(),
        );
    }
}

/// `pdfx.filter.image_only` (15930-1 §6.8): DCT and CCITT only on images.
pub(crate) fn image_only(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::IMAGE_ONLY);
}

/// `pdfx.external.opi`: Image и Form XObject без `/OPI` (6.7). X-1:2001 (the X-1 level)
/// allows `/OPI`, and its OPI rules are queued: an `/OPI` there gives `unchecked` `Engine`
/// (brief П3в–П6, D2).
pub(crate) fn opi(facts: &Facts<'_>, out: &mut Collector) {
    if *facts.part == crate::X1_2001 {
        let objects = facts.objects();
        if objects.found.iter().any(|found| found.rule == walk::OPI) {
            out.unchecked(walk::OPI, "X-1 OPI level: queued", Cause::Engine);
        } else if let Some(text) = &objects.unread {
            out.unchecked(walk::OPI, text.clone(), Cause::File);
        }
        return;
    }
    report(facts, out, walk::OPI);
}

/// `pdfx.external.ref`: Form XObject без `/Ref` (6.7).
pub(crate) fn reference(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::REF);
}

/// `pdfx.external.filespec_ef`: файловые спецификации — с `/EF` (6.7, Т25).
pub(crate) fn filespec_ef(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::FILESPEC_EF);
}

/// `pdfx.external.filespec_none` (15930-4 §6.4, 15930-3 §6.15, 15930-6 §6.4): no file
/// specification at any T25 place.
pub(crate) fn filespec_none(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::FILESPEC_NONE);
}

/// `pdfx.external.stream_f`: `/F` в словаре потока запрещён (6.7).
pub(crate) fn stream_f(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::STREAM_F);
}

/// `pdfx.filter.allowed`: фильтры — табл. 3.5 PDF Reference 1.6 без `LZWDecode` и `Crypt`
/// (6.8); встроенные изображения — П4.
///
/// Inline image filters come from the operator pass, which runs with the `Content` rules
/// (decision B5). A scope is what a check reads: without the `Content` scope no content
/// stream is read, and this rule speaks for objects only. The conformance guard relies on
/// this: a write leaves content streams unchanged and the guard counts only new errors and
/// new `unchecked` results (DD5 ruling, 2026-12-06).
pub(crate) fn filter(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::FILTER);
    // Inline image filters: the operator pass, with the `Content` rules (decision B5).
    if out.wants(crate::ops::UNKNOWN_OPERATOR) {
        crate::ops::report(facts, out, walk::FILTER);
    }
}

/// `pdfx.ps.xobject`: нет PostScript XObject, у Form нет `/Subtype2 /PS` (6.14).
pub(crate) fn ps_xobject(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::PS);
}

/// `pdfx.image.alternates_default`: нет альтернативы с `DefaultForPrinting true` (6.16).
pub(crate) fn alternates_default(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::ALTERNATES);
}
