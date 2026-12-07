//! Мутационные пары П1б (Принцип (а)): база B_p соответствует части p по правилам П1б; одна
//! мутация M_r — правка объектов. Ожидание: правила `error` у M_r минус правила у B_p = E_r
//! (по строкам `requirements.md`), у `should` — то же по `warning`.
use std::collections::BTreeSet;

use ifpdf_conform::{Carrier, Cause, Level, Options, Report, Verdict};
use ifpdf_model::Bytes;
use ifpdf_pdfx::{
    RULES, X1_2001, X1a2001, X1a2003, X3_2002, X3_2003, X4, X4p, X5g, check_bytes, old_variant,
};

mod common;
use common::{Base, VeraCase, oci, profile, swap, verapdf_agrees};

fn rules(report: &Report, level: Level) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == level)
        .map(|f| f.rule)
        .collect()
}

/// Мутация на базе части `part`: E_r по `error` и по `warning`.
fn pair(
    base: &Base,
    part: &'static ifpdf_conform::Part,
    errors: &[&str],
    warnings: &[&str],
    mutate: impl Fn(&mut Base),
) {
    let before = base.report(Some(part));
    let mut mutated = base.clone();
    mutate(&mut mutated);
    let after = mutated.report(Some(part));
    let diff = |level| -> BTreeSet<&str> {
        rules(&after, level)
            .difference(&rules(&before, level))
            .copied()
            .collect()
    };
    assert_eq!(
        diff(Level::Error),
        errors.iter().copied().collect(),
        "error: {:#?}",
        after.findings
    );
    assert_eq!(
        diff(Level::Warning),
        warnings.iter().copied().collect(),
        "warning: {:#?}",
        after.findings
    );
}

#[test]
fn bases_have_no_findings() {
    // No X-4 rule is `NotImplemented` after П5 (brief П3в–П6, "Prohibitions"): B_X4
    // conforms. B_X4p stays undetermined by its external profile
    // (`x4p_external_profile_is_unchecked`).
    for (base, part, verdict) in [
        (Base::x4(), &X4, Verdict::Conforms),
        (Base::x4p(), &X4p, Verdict::Undetermined),
    ] {
        let report = base.report(Some(part));
        assert!(report.findings.is_empty(), "{:#?}", report.findings);
        assert_eq!(report.verdict, verdict, "{:#?}", report.unchecked);
        let none = base.report(None);
        assert_eq!(none.part, Some(part));
        assert_eq!(none.claims.len(), 1);
        assert_eq!(none.claims[0].carrier, Carrier::Xmp);
        assert!(none.notes.iter().any(|note| note.code == "pdfx.id.copy"));
    }
}

#[test]
fn x4p_external_profile_is_unchecked() {
    let report = Base::x4p().report(Some(&X4p));
    for rule in [
        "pdfx.x4p.set",
        "pdfx.oi.profile_class",
        "pdfx.oi.profile_version",
        "pdfx.oi.channels",
    ] {
        assert!(
            report
                .unchecked
                .iter()
                .any(|u| u.rule == rule && u.cause == Cause::File),
            "{rule}"
        );
    }
}

#[test]
fn identification() {
    let b = Base::x4();
    // Откат 1: заявка X-4 только в /Info.
    pair(
        &b,
        &X4,
        &["pdfx.id.version", "pdfx.meta.info_xmp"],
        &[],
        |m| m.set("<pdfxid:", None),
    );
    pair(&b, &X4, &["pdfx.id.other_pdfxid"], &[], |m| {
        m.props.push("<pdfxid:Other>x</pdfxid:Other>".to_string())
    });
    // Откат 8.
    pair(&b, &X4, &["pdfx.id.conformance_key"], &[], |m| {
        m.info.push_str(" /GTS_PDFXConformance (PDF/X-4)")
    });
    pair(&Base::x4p(), &X4p, &["pdfx.id.version"], &[], |m| {
        m.set(
            "<pdfxid:",
            Some("<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>"),
        );
        swap(&mut m.info, "(PDF/X-4p)", "(PDF/X-4)");
    });
}

#[test]
fn metadata() {
    let b = Base::x4();
    pair(
        &b,
        &X4,
        &[
            "pdfx.meta.present",
            "pdfx.meta.required",
            "pdfx.meta.file_ids",
            "pdfx.meta.info_xmp",
            "pdfx.trapped.value",
            "pdfx.id.version",
        ],
        &["pdfx.meta.recommended"],
        |m| swap(&mut m.catalog, "/Metadata 4 0 R ", ""),
    );
    pair(&b, &X4, &["pdfx.meta.prefixes"], &[], |m| {
        m.dc_prefix = "dcx".to_string()
    });
    // Откат 6.
    pair(&b, &X4, &["pdfx.meta.unfiltered"], &[], |m| m.hex = true);
    pair(&b, &X4, &["pdfx.meta.info_xmp"], &[], |m| {
        swap(&mut m.info, "/Title (Title)", "/Title (Other)")
    });
    pair(&b, &X4, &["pdfx.meta.info_xmp"], &[], |m| {
        m.info.push_str(" /Company (Co)");
        m.props.push("<pdf:Company>Co</pdf:Company>".to_string());
    });
    pair(&b, &X4, &["pdfx.meta.version_encoding"], &[], |m| {
        swap(
            &mut m.info,
            "(PDF/X-4)",
            "<FEFF005000440046002F0058002D0034>",
        )
    });
    pair(&b, &X4, &["pdfx.meta.creator_single"], &[], |m| {
        m.info.push_str(" /Author (A)");
        m.props.push(
            "<DC:creator><rdf:Seq><rdf:li>A</rdf:li><rdf:li>B</rdf:li></rdf:Seq></DC:creator>"
                .to_string(),
        );
    });
    // Откат 7.
    pair(&b, &X4, &["pdfx.meta.packet_header"], &[], |m| {
        m.header.push_str(" bytes=\"2048\"")
    });
    pair(&b, &X4, &["pdfx.meta.file_ids"], &[], |m| {
        m.set("<xmpMM:VersionID", None)
    });
    pair(&b, &X4, &[], &["pdfx.meta.document_uuid"], |m| {
        m.set(
            "<xmpMM:DocumentID",
            Some("<xmpMM:DocumentID>xmp.did:1</xmpMM:DocumentID>"),
        )
    });
    pair(&b, &X4, &["pdfx.meta.required"], &[], |m| {
        m.set("<xmp:MetadataDate", None)
    });
    pair(
        &b,
        &X4,
        &["pdfx.meta.info_xmp"],
        &["pdfx.meta.recommended"],
        |m| m.set("<xmp:CreatorTool", None),
    );
    pair(&b, &X4, &["pdfx.trailer.id"], &[], |m| {
        swap(&mut m.trailer, " /ID [<0011> <0011>]", "")
    });
    pair(&b, &X4, &["pdfx.meta.wellformed"], &[], |m| {
        m.props.push("<pdf:Broken>".to_string())
    });
    pair(
        &b,
        &X4,
        &["pdfx.trapped.value", "pdfx.meta.info_xmp"],
        &[],
        |m| m.set("<pdf:Trapped", Some("<pdf:Trapped>Unknown</pdf:Trapped>")),
    );
    pair(&b, &X4, &["pdfx.perms"], &[], |m| {
        m.catalog.push_str(" /Perms << /Foo 7 0 R >>")
    });
}

#[test]
fn trapping() {
    let mut b = Base::x4();
    b.page.push_str(" /Annots [8 0 R]");
    let mut trapped = b.clone();
    trapped.set("<pdf:Trapped", Some("<pdf:Trapped>True</pdf:Trapped>"));
    swap(&mut trapped.info, "/Trapped /False", "/Trapped /True");
    pair(&Base::x4(), &X4, &["pdfx.trapped.trapnet"], &[], |m| {
        m.page.push_str(" /Annots [8 0 R]")
    });
    pair(&trapped, &X4, &["pdfx.trapped.trapnet_keys"], &[], |m| {
        swap(&mut m.ap, "/DeviceCMYK", "/DeviceRGB")
    });
    pair(&trapped, &X4, &["pdfx.trapped.trapnet_keys"], &[], |m| {
        m.trapnet.push_str(" /FontFauxing [(F)]")
    });
}

#[test]
fn output_intent() {
    let b = Base::x4();
    pair(&b, &X4, &["pdfx.oi.count"], &[], |m| {
        swap(&mut m.catalog, " /OutputIntents [5 0 R]", "")
    });
    pair(&b, &X4, &["pdfx.oi.count"], &[], |m| {
        swap(&mut m.catalog, "[5 0 R]", "[5 0 R 5 0 R]")
    });
    pair(&b, &X4, &["pdfx.oi.identifier"], &[], |m| {
        swap(
            &mut m.intent,
            &format!("/OutputConditionIdentifier ({}) ", oci()),
            "",
        )
    });
    // Откат 3: `Custom` без учёта регистра.
    pair(
        &b,
        &X4,
        &[],
        &["pdfx.oi.custom", "pdfx.oi.registry_entry"],
        |m| swap(&mut m.intent, oci(), "custom"),
    );
    pair(&b, &X4, &["pdfx.oi.registry_name"], &[], |m| {
        swap(
            &mut m.intent,
            "(http://www.color.org)",
            "(https://www.color.org)",
        )
    });
    pair(&b, &X4, &[], &[], |m| {
        swap(
            &mut m.intent,
            "(http://www.color.org)",
            "(HTTP://WWW.Color.org:80/)",
        )
    });
    pair(&b, &X4, &[], &["pdfx.oi.registry_entry"], |m| {
        swap(&mut m.intent, oci(), "Not In Registry")
    });
    pair(
        &b,
        &X4,
        &["pdfx.oi.registry_name"],
        &["pdfx.oi.registry_url"],
        |m| swap(&mut m.intent, "(http://www.color.org)", "(my registry)"),
    );
    // Откат 5.
    pair(&b, &X4, &["pdfx.oi.profile_embedded"], &[], |m| {
        m.intent.push_str(" /DestOutputProfileRef << >>")
    });
    pair(&b, &X4, &["pdfx.oi.profile_embedded"], &[], |m| {
        swap(&mut m.intent, " /DestOutputProfile 6 0 R", "")
    });
    // Откат 4.
    pair(&b, &X4, &["pdfx.oi.profile_class"], &[], |m| {
        m.profile = profile([2, 0x10], b"mntr", b"CMYK")
    });
    pair(&b, &X4, &["pdfx.oi.profile_version"], &[], |m| {
        m.profile = profile([4, 0x30], b"prtr", b"CMYK")
    });
    pair(&b, &X4, &[], &[], |m| {
        m.profile = profile([4, 0x20], b"prtr", b"CMYK")
    });
    pair(&b, &X4, &[], &[], |m| {
        m.profile = profile([2, 0x40], b"prtr", b"GRAY")
    });
    pair(&b, &X4, &["pdfx.oi.channels"], &[], |m| {
        m.profile = profile([2, 0x10], b"prtr", b"2CLR")
    });
    pair(&b, &X4, &[], &["pdfx.oi.condition"], |m| {
        swap(&mut m.intent, " /OutputCondition (Offset)", "")
    });
    pair(&b, &X4, &[], &["pdfx.oi.info"], |m| {
        m.intent = "/Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (Not In Registry) \
                    /OutputCondition (Offset) /DestOutputProfile 6 0 R"
            .to_string()
    });
    let p = Base::x4p();
    pair(&p, &X4p, &["pdfx.x4p.profile_ref"], &[], |m| {
        swap(
            &mut m.intent,
            " /CheckSum <00112233445566778899aabbccddeeff>",
            "",
        )
    });
    pair(&p, &X4p, &["pdfx.x4p.profile_ref"], &[], |m| {
        swap(&mut m.intent, "/ProfileCS (CMYK)", "/ProfileCS (RGB)")
    });
    pair(&p, &X4p, &["pdfx.x4p.profile_ref"], &[], |m| {
        swap(
            &mut m.intent,
            "/ICCVersion",
            "/ColorantTable [] /ICCVersion",
        )
    });
    pair(&p, &X4p, &["pdfx.x4p.profile_ref"], &[], |m| {
        swap(&mut m.intent, "/F (http", "/EF << >> /F (http")
    });
    // Откат 5 для X-4p: профиль и ссылка вместе.
    pair(&p, &X4p, &["pdfx.x4p.profile_ref"], &[], |m| {
        m.intent.push_str(" /DestOutputProfile 6 0 R")
    });
}

#[test]
fn dates_compare_by_utc() {
    // Откат 2: `D:20260101120000+01'00'` ↔ `2026-01-01T11:00:00Z` — равны (Т42); база это несёт.
    let base = Base::x4();
    assert!(base.info.contains("D:20260101120000+01'00'"));
    assert!(rules(&base.report(Some(&X4)), Level::Error).is_empty());
}

#[test]
fn claims_and_parts() {
    // Откат 11: одно значение X-1:2001 в /Info и в XMP — одна заявка по /Info, без id.version.
    let mut x1 = Base::x4();
    x1.set(
        "<pdfxid:",
        Some("<pdfxid:GTS_PDFXVersion>PDF/X-1:2001</pdfxid:GTS_PDFXVersion>"),
    );
    swap(&mut x1.info, "(PDF/X-4)", "(PDF/X-1:2001)");
    // Brief П3в–П6, D2: X-1 wants an `A2B1` tag in the intent profile (15930-1 §6.3.2).
    x1.profile = common::with_a2b1(x1.profile);
    let report = x1.report(None);
    assert_eq!(report.part, Some(&X1_2001));
    assert_eq!(report.claims.len(), 1);
    assert_eq!(report.claims[0].carrier, Carrier::Info);
    assert!(report.findings.is_empty());
    // Brief П3в–П6, stage D: every old-part rule has its variant, the "посадка П6"
    // `unchecked` are gone, so a file without findings conforms.
    assert_eq!(report.verdict, Verdict::Conforms, "{:#?}", report.unchecked);
    // Brief П3в–П6, D1: `pdfx.id.version` has its old variant: no finding, no `unchecked`.
    assert!(report.unchecked.iter().all(|u| u.rule != "pdfx.id.version"));
    // X-1a:2001 — по GTS_PDFXConformance; правила старой части — «посадка П6».
    let mut x1a = x1.clone();
    x1a.info.push_str(" /GTS_PDFXConformance (PDF/X-1a:2001)");
    let report = x1a.report(None);
    assert_eq!(report.part, Some(&X1a2001));
    assert!(report.findings.is_empty());
    assert!(
        report
            .unchecked
            .iter()
            .all(|u| !(old_variant(u.rule) && u.reason.contains("P6")))
    );
    // X-5g узнаётся, часть не поддерживается; заметки опознания (`/Info` — другая часть)
    // доходят до отчёта и без правил.
    let mut x5 = Base::x4();
    x5.set(
        "<pdfxid:",
        Some("<pdfxid:GTS_PDFXVersion>PDF/X-5g</pdfxid:GTS_PDFXVersion>"),
    );
    swap(&mut x5.info, "(PDF/X-4)", "(PDF/X-3:2002)");
    let report = x5.report(None);
    assert_eq!(report.part, Some(&X5g));
    assert_eq!(report.verdict, Verdict::Undetermined);
    assert!(
        report
            .unchecked
            .iter()
            .any(|u| u.reason.contains("is not supported"))
    );
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "pdfx.id.multiple"),
        "{:?}",
        report.notes
    );
    // Незнакомое значение — часть не берётся.
    let mut x6 = Base::x4();
    x6.set(
        "<pdfxid:",
        Some("<pdfxid:GTS_PDFXVersion>PDF/X-6</pdfxid:GTS_PDFXVersion>"),
    );
    swap(&mut x6.info, "(PDF/X-4)", "(PDF/X-6)");
    let report = x6.report(None);
    assert_eq!(report.verdict, Verdict::NotClaimed);
    // Заметки опознания доходят до отчёта и без заявки (Т1: незнакомое значение — notes).
    let unknown: Vec<&str> = report
        .notes
        .iter()
        .filter(|note| note.code == "pdfx.id.unknown")
        .map(|note| note.text.as_str())
        .collect();
    assert_eq!(unknown.len(), 2, "{unknown:?}");
}

/// Brief П3в–П6, stage D ("Why": every part gets `Conforms` or `Fails`): no rule of any part
/// is `NotImplemented`, and no old part reports an unwritten variant. "Откат 10" (a
/// `NotImplemented` rule blocks `Conforms`) stays covered by the toy set of `ifpdf-conform`
/// (`toy.pending`); this test held it on X-1a:2001 until stage D (diff review П3в–П6, DD4).
#[test]
fn no_rule_not_implemented() {
    for (rule, _) in RULES {
        assert!(
            !matches!(rule.status, ifpdf_conform::Status::NotImplemented { .. }),
            "{}",
            rule.id
        );
    }
    // Brief П3в–П6, stage D: no old part keeps the "посадка П6" gate for any rule.
    for part in [&X1_2001, &X1a2001, &X3_2002, &X1a2003, &X3_2003] {
        let report = Base::x4().report(Some(part));
        assert!(
            report
                .unchecked
                .iter()
                .all(|u| !u.reason.starts_with("not implemented")),
            "{}: {:#?}",
            part.name,
            report.unchecked
        );
    }
}

#[test]
fn encrypted_input() {
    let mut b = Base::x4();
    b.trailer
        .push_str(" /Encrypt << /Filter /Standard /V 1 /R 2 /O <00> /U <00> /P -4 >>");
    let bytes = || Bytes::from(b.bytes());
    let opts = |part| Options {
        part,
        limits: Default::default(),
    };
    let report = check_bytes(bytes(), &opts(Some(&X4))).unwrap();
    assert_eq!(report.verdict, Verdict::Fails);
    assert_eq!(
        rules(&report, Level::Error),
        ["pdfx.encrypt"].into_iter().collect()
    );
    let report = check_bytes(bytes(), &opts(Some(&X1_2001))).unwrap();
    assert_eq!(report.verdict, Verdict::Undetermined);
    assert!(report.unchecked.iter().any(|u| u.rule == "pdfx.encrypt"));
    let error = check_bytes(bytes(), &opts(None)).unwrap_err();
    assert_eq!(error.code, "pdf.encrypted");
}

#[test]
fn deterministic_report() {
    // Откат 9: порядок находок не зависит от порядка хэшей.
    let mut b = Base::x4();
    b.props.push("<pdfxid:A>1</pdfxid:A>".to_string());
    b.props.push("<pdfxid:B>1</pdfxid:B>".to_string());
    b.info.push_str(" /GTS_PDFXConformance (x) /Company (Co)");
    b.props.push("<pdf:Company>Co</pdf:Company>".to_string());
    let json = || serde_json::to_string(&b.report(None)).unwrap();
    let first = json();
    for _ in 0..8 {
        assert_eq!(json(), first);
    }
}

/// Пары правил П1б с veraPDF (`common::VeraCase`): база — B_X4.
const VERA_CASES: [VeraCase; 6] = [
    // Строка `pdfx.trailer.id`: тест требует ещё непустую строку `/ID`; синтетика — нет `/ID`.
    VeraCase {
        name: "trailer_id",
        rule: "pdfx.trailer.id",
        tests: &[("6.1.3", "1")],
        mutate: |b| b.trailer = "/Info 7 0 R".to_string(),
    },
    // Строка `pdfx.perms`: X-4 — `UR`, `UR3`, тест — `UR3`, `DocMDP`; синтетика — ключ вне
    // обоих наборов.
    VeraCase {
        name: "perms",
        rule: "pdfx.perms",
        tests: &[("6.1.12", "1")],
        mutate: |b| b.catalog.push_str(" /Perms << /Foo << /Type /Sig >> >>"),
    },
    // Строка `pdfx.meta.present`: условия `containsMetadata` выражением не видны; синтетика —
    // нет `/Metadata`.
    VeraCase {
        name: "meta_present",
        rule: "pdfx.meta.present",
        tests: &[("6.6.2.1", "1")],
        mutate: |b| swap(&mut b.catalog, " /Metadata 4 0 R", ""),
    },
    // Строка `pdfx.meta.packet_header`: полностью.
    VeraCase {
        name: "packet_bytes",
        rule: "pdfx.meta.packet_header",
        tests: &[("6.6.2.1", "2"), ("6.6.2.1", "3")],
        mutate: |b| b.header.push_str(" bytes=\"1234\""),
    },
    VeraCase {
        name: "packet_encoding",
        rule: "pdfx.meta.packet_header",
        tests: &[("6.6.2.1", "2"), ("6.6.2.1", "3")],
        mutate: |b| b.header.push_str(" encoding=\"UTF-8\""),
    },
    // Строка `pdfx.meta.wellformed`: тест проверяет и соответствие спецификации XMP;
    // синтетика — неправильный XML (незакрытый элемент).
    VeraCase {
        name: "wellformed",
        rule: "pdfx.meta.wellformed",
        tests: &[("6.6.2.1", "4")],
        mutate: |b| b.props.push("<pdf:Keywords>k".to_string()),
    },
];

/// Принцип (д): синтетика П1б (`common::verapdf_agrees`).
#[test]
fn verapdf_agrees_on_p1b_pairs() {
    verapdf_agrees("p1b", &Base::x4(), &VERA_CASES);
}
