//! Recognition of PDF/X claims (T1): the carrier is by part (X-4, X-4p, X-5* — XMP
//! `pdfxid:GTS_PDFXVersion`; X-1, X-3, X-1a:2003, X-2 — `/Info GTS_PDFXVersion`); the values are
//! compared exactly; the header and the catalog `/Version` do not take part.
use ifpdf_conform::{Carrier, Claim, Limits, Part};
use ifpdf_model::Document;

use crate::facts;
use crate::{X1_2001, X1a2001, X1a2003, X2_2003, X3_2002, X3_2003, X4, X4p, X5g, X5n, X5pg};

/// The values of `GTS_PDFXVersion` and their parts (the X-1 level is by `GTS_PDFXConformance`).
static VALUES: [&Part; 10] = [
    &X4, &X4p, &X5g, &X5pg, &X5n, &X1_2001, &X3_2002, &X1a2003, &X3_2003, &X2_2003,
];

/// The part by the claim value; an unfamiliar value is `None`.
pub(crate) fn part_of(value: &str) -> Option<&'static Part> {
    VALUES.iter().copied().find(|part| part.name == value)
}

/// The part's own carrier.
pub(crate) fn own(part: &Part) -> Carrier {
    if [&X4, &X4p, &X5g, &X5pg, &X5n]
        .iter()
        .any(|xmp| **xmp == *part)
    {
        Carrier::Xmp
    } else {
        Carrier::Info
    }
}

fn carrier_name(carrier: Carrier) -> &'static str {
    match carrier {
        Carrier::Xmp => "XMP pdfxid:GTS_PDFXVersion",
        Carrier::Info => "/Info GTS_PDFXVersion",
    }
}

/// Claims by seniority and recognition notes.
pub(crate) struct Claims {
    pub claims: Vec<Claim>,
    pub notes: Vec<(&'static str, String)>,
}

/// The file's claims (T1). No errors: an unreadable carrier — there is no claim by it, the cause is
/// with the metadata rules.
pub(crate) fn read(doc: &Document, limits: &Limits) -> Claims {
    let xmp = facts::xmp_version(doc, limits);
    let info = facts::info_text(doc, b"GTS_PDFXVersion");
    let conformance = facts::info_text(doc, b"GTS_PDFXConformance");
    let mut notes = Vec::new();
    let mut known = Vec::new();
    for (carrier, value) in [(Carrier::Xmp, xmp), (Carrier::Info, info)] {
        let Some(value) = value else { continue };
        match part_of(&value) {
            Some(part) => known.push((carrier, part, value)),
            None => notes.push((
                "pdfx.id.unknown",
                format!("{}: unknown value {value:?}", carrier_name(carrier)),
            )),
        }
    }
    if let [(_, first, a), (_, _, b)] = known.as_slice()
        && a == b
    {
        let part = *first;
        let carrier = own(part);
        let foreign = match carrier {
            Carrier::Xmp => Carrier::Info,
            Carrier::Info => Carrier::Xmp,
        };
        notes.push((
            "pdfx.id.copy",
            format!("value {a:?} is also in {}", carrier_name(foreign)),
        ));
        known = vec![(carrier, part, a.clone())];
    } else if known.len() > 1 {
        let values: Vec<&str> = known.iter().map(|(_, _, value)| value.as_str()).collect();
        notes.push((
            "pdfx.id.multiple",
            format!("different claims in the two carriers: {values:?}; the part is taken from XMP"),
        ));
    }
    let claims = known
        .into_iter()
        .map(|(carrier, part, value)| {
            let part = if *part == X1_2001 && conformance.as_deref() == Some("PDF/X-1a:2001") {
                &X1a2001
            } else {
                part
            };
            Claim {
                part,
                carrier,
                value,
            }
        })
        .collect::<Vec<_>>();
    if conformance.is_some()
        && let Some(first) = claims.first()
        && [&X1a2003, &X3_2002, &X3_2003]
            .iter()
            .any(|part| **part == *first.part)
    {
        notes.push((
            "pdfx.id.conformance",
            format!(
                "/Info GTS_PDFXConformance in {}: the key does not determine the part",
                first.part.name
            ),
        ));
    }
    Claims { claims, notes }
}
