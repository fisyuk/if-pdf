//! Правила действий, презентаций и XFA П3б (бриф S1-53 П3б, п. 2, 5): 15930-7 §6.18, 6.22,
//! 6.26. Действия и презентации — из обхода ([`Facts::objects`]) без отсева по классу: 6.2,
//! абз. 1 не освобождает действия и JavaScript; каталог и страницы — не виды.
//! `/AlternatePresentations` и `/XFA` читаются через `Document::get` (как П1б).
use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_model::{Dict, ObjId};

use crate::facts::{Facts, Got, got};
use crate::{streams, walk};

const XFA: &str = "pdfx.xfa";

/// Словарь каталога по ключу и где он: (объект, путь от него). `null` и нет номера — `None`;
/// не читается — причина.
fn catalog_dict(facts: &Facts<'_>, key: &str) -> Result<Option<(Dict, Place)>, String> {
    let root = facts.doc.store().root();
    let found = got(facts.doc, facts.doc.catalog().get(key.as_bytes()));
    let place = |id: Option<ObjId>| match id {
        Some(id) => Place {
            object: Some(id),
            ..Place::default()
        },
        None => Place {
            object: root,
            key: Some(key.to_string()),
            ..Place::default()
        },
    };
    match (&found, found.dict()) {
        (Got::Missing, _) => Ok(None),
        (Got::Broken(reason), _) => Err(reason.clone()),
        (_, Some(dict)) => Ok(Some((dict.clone(), place(found.id())))),
        _ => Ok(None),
    }
}

/// Ключ словаря: есть и не `null` (ссылка на отсутствующий — нет); не читается — причина.
fn has(facts: &Facts<'_>, dict: &Dict, key: &[u8]) -> Result<bool, String> {
    match got(facts.doc, dict.get(key)) {
        Got::Missing => Ok(false),
        Got::Broken(reason) => Err(reason),
        _ => Ok(true),
    }
}

/// `pdfx.actions`: нет действий и JavaScript (6.18, Т15).
pub(crate) fn actions(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::ACTION);
}

/// `pdfx.presentations`: нет `/AlternatePresentations` в `/Names`, нет `/PresSteps` у
/// страниц (6.22).
pub(crate) fn presentations(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::PRESENTATIONS);
    let rule = walk::PRESENTATIONS;
    let found = catalog_dict(facts, "Names").and_then(|names| match names {
        Some((dict, place)) => Ok(has(facts, &dict, b"AlternatePresentations")?.then_some(place)),
        None => Ok(None),
    });
    match found {
        Ok(Some(place)) => out.finding(
            rule,
            Level::Error,
            place,
            "/AlternatePresentations in /Names of the catalog",
        ),
        Ok(None) => {}
        Err(reason) => out.unchecked(rule, reason, Cause::File),
    }
}

/// `pdfx.xfa`: в `/AcroForm` каталога нет `/XFA` (6.26).
pub(crate) fn xfa(facts: &Facts<'_>, out: &mut Collector) {
    let found = catalog_dict(facts, "AcroForm").and_then(|form| match form {
        Some((dict, place)) => Ok(has(facts, &dict, b"XFA")?.then_some(place)),
        None => Ok(None),
    });
    match found {
        Ok(Some(place)) => {
            out.finding(XFA, Level::Error, place, "/XFA in /AcroForm of the catalog")
        }
        Ok(None) => {}
        Err(reason) => out.unchecked(XFA, reason, Cause::File),
    }
}
