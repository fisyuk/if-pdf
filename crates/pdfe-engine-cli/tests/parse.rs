//! К1 — разбор командной строки gs (бриф S1-47, П1): классы, синтаксис, `-f`, `-c`,
//! окружение, порядок, страницы, вывод, порядок проверок. Без файлов: документы — в
//! памяти. Ожидания — из брифа (Р2, Р3, Р5, Р6, Р10) и `measurements.md`.

mod common;

use std::ffi::OsString;

use common::{annot_pdf, dir, page_pdf, stream};
use pdfe_engine_cli::gs::output::{self, Output};
use pdfe_engine_cli::gs::parse::{self, Form, Input, Item, Switch, Value};
use pdfe_engine_cli::gs::plan::{self, Plan};
use pdfe_engine_cli::gs::switches::{self, Class, Cond, Kind, classify};
use pdfe_engine_cli::gs::{cond, exec, pages, ps};
use pdfe_engine_cli::{BIN, CliError, GsEnv, run};
use pdfe_model::{Bytes, Document};

fn words(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

fn items(line: &str) -> Result<Vec<Item>, CliError> {
    parse::parse(&words(line), &mut |p| Err(format!("{p}: нет @-файлов")))
}

fn plan_of(line: &str) -> Result<Plan, CliError> {
    plan::plan(&items(line)?, None)
}

fn code(line: &str) -> &'static str {
    plan_of(line).err().map_or("ok", |e| e.code)
}

fn switch(arg: &str) -> Switch {
    match items(arg).expect("ключ").as_slice() {
        [Item::Switch(s)] => s.clone(),
        other => panic!("{arg}: {other:?}"),
    }
}

fn class(arg: &str, kind: Kind) -> Class {
    classify(&switch(arg), kind, "").class
}

fn doc(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &pdfe_model::Limits::default()).expect("PDF")
}

/// Каждая строка Р5 (и ключи не на `-d`/`-s`, Р2) даёт свой класс.
#[test]
fn classes_by_row() {
    use Class::*;
    use Kind::*;
    let rows: &[(&str, Kind, Class)] = &[
        ("-sOutputFile=x%d.tif", Cmyk, Supported),
        ("-r300", Cmyk, Supported),
        ("-r300.000000x300.000000", Cmyk, Supported),
        ("-r1e2", Rgb, Supported),
        // Бриф S1-78 П2а, п. 5: дробное и X ≠ Y — на CMYK, цветопроба RGB и серых — отказ.
        ("-r72.5", Cmyk, Supported),
        ("-r72x144", Cmyk, Supported),
        ("-r72.5", Rgb, Refused),
        ("-r72x144", Gray, Refused),
        // Brief S1-71 P2b, item 3: the same refusal without the print proof.
        ("-r72.5", RgbDevice, Refused),
        ("-r72x144", GrayDevice, Refused),
        ("-r1000000x72", Cmyk, Supported),
        ("-r2000000", Cmyk, Refused),
        ("-r72x1000001", Cmyk, Refused),
        ("-dFirstPage=2", Cmyk, Supported),
        ("-dLastPage=2", Rgb, Supported),
        ("-sPageList=1,3", Cmyk, Supported),
        ("-dUseCropBox", Cmyk, Supported),
        ("-dUseArtBox", Rgb, Supported),
        ("-dShowAnnots=false", Cmyk, Supported),
        ("-dShowAnnots=true", Cmyk, NoAction),
        ("-dPrinted=true", Cmyk, NoAction),
        // П3: `/UserUnit` снимается правкой документа в памяти (ревью диффа П1, п. 4).
        ("-dNoUserUnit", Cmyk, Supported),
        // П5а: цветопроба снимает `/UserUnit` так же (бриф П5а, Р5).
        ("-dNoUserUnit", Rgb, Supported),
        ("-dNoUserUnit", Null, NoAction),
        // П3: gs 10.08.0 выхода не меняет ни одним, ни с `-dUsePDFX3Profile` (P3-A).
        ("-sUseOutputIntent=x", Cmyk, NoAction),
        ("-sDefaultCMYKProfile=a.icc", Cmyk, Supported),
        // П5а, Р5: на RGB — источники Device-пространств; профиль печати и DeviceRGB —
        // отказ (цель цветопробы — свой sRGB).
        ("-sOutputICCProfile=a.icc", Cmyk, Supported),
        ("-sOutputICCProfile=a.icc", Rgb, Refused),
        ("-sDefaultRGBProfile=a.icc", Cmyk, Supported),
        ("-sDefaultRGBProfile=a.icc", Rgb, Refused),
        ("-sDefaultGrayProfile=a.icc", Rgb, Supported),
        ("-sDefaultCMYKProfile=a.icc", Rgb, Supported),
        // П5б, п. 6: по файлу, как на CMYK (класс без условия — без действия).
        ("-dUsePDFX3Profile", Rgb, NoAction),
        ("-dUsePDFX3Profile", Gray, NoAction),
        ("-dMaxSpots=1", Rgb, NoAction),
        // П5б, п. 6: серые — как RGB, кроме слотов `gray` и `rgb` профилей.
        ("-dMaxSpots=1", Gray, NoAction),
        ("-sDefaultGrayProfile=a.icc", Gray, Refused),
        ("-sDefaultRGBProfile=a.icc", Gray, Supported),
        ("-sDefaultCMYKProfile=a.icc", Gray, Supported),
        ("-sOutputICCProfile=a.icc", Gray, Refused),
        ("-dBlackPtComp=0", Gray, Refused),
        ("-dTextAlphaBits=4", Gray, Supported),
        // П3: поле `bpc` в `main` (S1-50, посадка 1) — ключ передаётся явно (Р5).
        ("-dBlackPtComp=1", Cmyk, Supported),
        ("-dBlackPtComp=0", Cmyk, Supported),
        ("-dBlackPtComp=1", Rgb, NoAction),
        ("-dBlackPtComp=0", Rgb, Refused),
        ("-dTextAlphaBits=4", Cmyk, Ignored),
        ("-dTextAlphaBits=4", Rgb, Supported),
        ("-dGraphicsAlphaBits=2", Rgb, Supported),
        // Ревью диффа П5а, п. 3: `=1` на RGB меняет выход `pngalpha` (умолчание 4).
        ("-dTextAlphaBits=1", Rgb, Supported),
        ("-dGraphicsAlphaBits=1", Cmyk, NoAction),
        ("-dOverprint=/simulate", Cmyk, NoAction),
        ("-sOverprint=enable", Cmyk, NoAction),
        // S1-78-P3, п. 10: the keys of п. 2–4 on the CMYK family; RGB and gray unchanged.
        ("-dOverprint=/disable", Cmyk, Supported),
        ("-sOverprint=disable", Cmyk, Supported),
        ("-dOverprint=/disable", Rgb, Refused),
        ("-dOverprint=/disable", Gray, Refused),
        // К8: `pdfwrite` as before.
        ("-dOverprint=/disable", Pdfwrite, NoAction),
        ("-dFILTERIMAGE", Pdfwrite, Refused),
        ("-dFILTERTEXT", Pdfwrite, Refused),
        ("-dFILTERVECTOR", Pdfwrite, Refused),
        ("-dNOTRANSPARENCY", Pdfwrite, Refused),
        ("-dFILTERIMAGE", Cmyk, Supported),
        ("-dFILTERIMAGE=true", Cmyk, Supported),
        ("-dFILTERIMAGE=false", Cmyk, NoAction),
        ("-dFILTERIMAGE", Rgb, Refused),
        ("-dFILTERIMAGE=false", Rgb, Refused),
        ("-dFILTERIMAGE", Gray, Refused),
        ("-dFILTERIMAGE=1", Cmyk, Refused),
        ("-dFILTERIMAGE", Null, NoAction),
        ("-dFILTERTEXT", Cmyk, Supported),
        ("-dFILTERTEXT=true", Cmyk, Supported),
        ("-dFILTERTEXT=false", Cmyk, NoAction),
        ("-dFILTERTEXT", Rgb, Refused),
        ("-dFILTERTEXT=false", Rgb, Refused),
        ("-dFILTERTEXT", Gray, Refused),
        ("-dFILTERTEXT=1", Cmyk, Refused),
        ("-dFILTERTEXT", Null, NoAction),
        ("-dFILTERVECTOR", Cmyk, Supported),
        ("-dFILTERVECTOR=true", Cmyk, Supported),
        ("-dFILTERVECTOR=false", Cmyk, NoAction),
        ("-dFILTERVECTOR", Rgb, Refused),
        ("-dFILTERVECTOR=false", Rgb, Refused),
        ("-dFILTERVECTOR", Gray, Refused),
        ("-dFILTERVECTOR=1", Cmyk, Refused),
        ("-dFILTERVECTOR", Null, NoAction),
        ("-dNOTRANSPARENCY", Cmyk, Supported),
        ("-dNOTRANSPARENCY=true", Cmyk, Supported),
        ("-dNOTRANSPARENCY=false", Cmyk, NoAction),
        ("-dNOTRANSPARENCY", Rgb, Refused),
        ("-dNOTRANSPARENCY=false", Rgb, Refused),
        ("-dNOTRANSPARENCY", Gray, Refused),
        ("-dNOTRANSPARENCY=1", Cmyk, Refused),
        ("-dNOTRANSPARENCY", Null, NoAction),
        ("-dNumRenderingThreads=4", Cmyk, Supported),
        ("-sCompression=lzw", Cmyk, Supported),
        ("-sCompression=none", Cmyk, Supported),
        ("-sCompression=g4", Cmyk, Refused),
        ("-dJPEGQ=90", Rgb, Supported),
        ("-sstdout=%stderr", Cmyk, Supported),
        ("-dNOPAUSE", Cmyk, NoAction),
        ("-dBATCH", Rgb, NoAction),
        ("-dSAFER", Cmyk, NoAction),
        ("-dQUIET", Cmyk, NoAction),
        ("-dPDFSTOPONERROR", Cmyk, Supported),
        ("-dDeviceGrayToK=true", Cmyk, NoAction),
        ("-dTIFFDateTime=false", Cmyk, NoAction),
        ("-dMaxBitmap=500000000", Cmyk, NoAction),
        // Бриф S1-78 П2а, п. 5: холст — на CMYK; у RGB и серых класс прежний.
        ("-sPAPERSIZE=a4", Cmyk, Supported),
        ("-sPAPERSIZE=a4", Rgb, NoAction),
        ("-sPAPERSIZE=foo", Cmyk, Ignored),
        ("-sPAPERSIZE=A4", Cmyk, Ignored),
        ("-sPAPERSIZE=foo", Gray, NoAction),
        ("-dDEVICEWIDTHPOINTS=100", Cmyk, Supported),
        ("-dDEVICEHEIGHTPOINTS=0", Cmyk, Refused),
        ("-dDEVICEWIDTHPOINTS=100", Rgb, NoAction),
        ("-dDEVICEWIDTH=50", Cmyk, Supported),
        ("-dDEVICEHEIGHT=0", Cmyk, Refused),
        ("-dDEVICEWIDTH=50", Rgb, Refused),
        ("-g100x100", Cmyk, Supported),
        ("-g100x100", Gray, Refused),
        ("-g100x100", RgbDevice, Refused),
        ("-g100x100", GrayDevice, Refused),
        ("-dFIXEDMEDIA", Cmyk, Supported),
        ("-dFIXEDMEDIA=false", Cmyk, Supported),
        ("-dFIXEDMEDIA", Rgb, Refused),
        ("-dPDFFitPage=false", Cmyk, Supported),
        ("-dFitPage", Cmyk, Supported),
        ("-dFitPage", Gray, Refused),
        // Brief S1-78 П2б, item 4: on CMYK the device decides the `-dDownScaleFactor` value
        // (`raster.rs`); `-sNupControl` `""` and `1x1` have no effect; RGB and gray refuse.
        ("-sNupControl=2x1", Cmyk, Refused),
        ("-sNupControl=", Cmyk, NoAction),
        ("-sNupControl=1x1", Cmyk, NoAction),
        ("-sNupControl=1x1", Rgb, Refused),
        ("-sNupControl=1x1", Gray, Refused),
        ("-dDownScaleFactor=2", Cmyk, Supported),
        ("-dDownScaleFactor=0", Cmyk, Supported),
        ("-dDownScaleFactor=true", Cmyk, Supported),
        ("-dDownScaleFactor=2", Rgb, Refused),
        ("-dDownScaleFactor=2", Gray, Refused),
        ("-dDownScaleFactor=2", Null, NoAction),
        ("-dAutoRotatePages=/None", Cmyk, NoAction),
        // `-sX=/V` у ключа-имени `pdfwrite`: на растре и `nullpage` gs его не применяет,
        // код 0 (ревью диффа П1, п. 8; `measurements.md`, посадка П1, табл. G).
        ("-sAutoRotatePages=/None", Rgb, NoAction),
        ("-sAutoRotatePages=/None", Cmyk, NoAction),
        ("-sAutoRotatePages=/None", Null, NoAction),
        ("-sColorConversionStrategy=/CMYK", Rgb, NoAction),
        ("-dCompatibilityLevel=1.4", Rgb, NoAction),
        ("-dTIFFDateTime=true", Cmyk, Ignored),
        ("-dNOINTERPOLATE", Cmyk, Ignored),
        ("-dGridFitTT=2", Rgb, Ignored),
        ("-dAlignToPixels=0", Rgb, Ignored),
        ("-sPDFPassword=x", Cmyk, Ignored),
        ("-dPDFFitPage", Rgb, Refused),
        // Brief S1-78-P3, п. 8, п. 10: the black step on the CMYK devices; RGB, gray and
        // `pdfwrite` as before.
        ("-dBlackText", Cmyk, Supported),
        ("-dBlackVector", Cmyk, Supported),
        ("-dBlackText=false", Cmyk, NoAction),
        ("-dBlackVector=false", Cmyk, NoAction),
        ("-dBlackText=1", Cmyk, Refused),
        ("-dBlackThresholdL=80", Cmyk, Supported),
        ("-dBlackThresholdC=2.5", Cmyk, Supported),
        ("-dBlackText", Rgb, Refused),
        ("-dBlackVector=false", Rgb, Refused),
        ("-dBlackText", Gray, Refused),
        ("-dBlackThresholdL=80", Rgb, Refused),
        ("-dBlackThresholdC=30", Gray, Refused),
        ("-dBlackText", Null, NoAction),
        ("-dBlackThresholdL=80", Null, NoAction),
        ("-dBlackText", Pdfwrite, Supported),
        ("-dBlackThresholdL=80", Pdfwrite, Supported),
        // Brief S1-78-P3, п. 10: colour keys of the render — CMYK only; a value outside
        // the list is `switch.value` at the run (`tests/render_keys.rs`), not a class.
        ("-sProofProfile=a.icc", Cmyk, Supported),
        ("-sProofProfile=a.icc", Rgb, Refused),
        ("-sProofProfile=a.icc", Gray, Refused),
        ("-sProofProfile=a.icc", Null, NoAction),
        ("-dRenderIntent=0", Cmyk, Supported),
        ("-dRenderIntent=3", Cmyk, Supported),
        ("-dRenderIntent=1", Rgb, Refused),
        ("-dRenderIntent=1", Gray, Refused),
        ("-dRenderIntent=1", Null, NoAction),
        ("-dVectorIntent=0", Cmyk, Supported),
        ("-dTextIntent=3", Cmyk, Supported),
        ("-dImageIntent=2", Cmyk, Supported),
        ("-dImageIntent=2", Rgb, Refused),
        ("-dVectorBlackPt=0", Cmyk, Supported),
        ("-dTextBlackPt=1", Cmyk, Supported),
        ("-dImageBlackPt=1", Gray, Refused),
        ("-dVectorKPreserve=0", Cmyk, Supported),
        ("-dTextKPreserve=1", Cmyk, Supported),
        ("-dImageKPreserve=2", Cmyk, Supported),
        ("-dImageKPreserve=2", Rgb, Refused),
        ("-sVectorICCProfile=a.icc", Cmyk, Supported),
        ("-sTextICCProfile=a.icc", Cmyk, Supported),
        ("-sImageICCProfile=a.icc", Cmyk, Supported),
        ("-sImageICCProfile=a.icc", Rgb, Refused),
        ("-sVectorICCProfile=a.icc", Null, NoAction),
        ("-sDeviceLinkProfile=a.icc", Cmyk, Supported),
        ("-sDeviceLinkProfile=a.icc", Rgb, Refused),
        ("-sDeviceLinkProfile=a.icc", Gray, Refused),
        ("-sDeviceLinkProfile=a.icc", Null, NoAction),
        ("-sDeviceNProfile=a.icc", Cmyk, Refused),
        ("-dShowAcroForm=false", Cmyk, Refused),
        ("-dDeviceGrayToK=false", Cmyk, Refused),
        ("-dKPreserve=1", Rgb, Refused),
        // `-dKPreserve` растра (S1-54 Ч1а): 1, 2 — на CMYK, 0 — умолчание gs везде.
        ("-dKPreserve=1", Cmyk, Supported),
        ("-dKPreserve=2", Cmyk, Supported),
        ("-dKPreserve=2", Gray, Refused),
        ("-dKPreserve=0", Cmyk, NoAction),
        ("-dKPreserve=0", Rgb, NoAction),
        ("-dKPreserve=3", Cmyk, Refused),
        ("-dPDFINFO", Null, Refused),
        ("-dTrapX=1", Cmyk, Refused),
        ("-difPDFDraft", Cmyk, Supported),
        ("-difPDFStrict", Cmyk, Supported),
        ("-difPDFProof", Rgb, Supported),
        // Ключи не на `-d`/`-s` (Р2; §2 E; замер П1, шаг 0).
        ("-P-", Cmyk, NoAction),
        ("-Ifoo", Cmyk, NoAction),
        ("--permit-file-read=/tmp/", Cmyk, NoAction),
        ("--permit-devices=x", Cmyk, NoAction),
        ("-K100000", Cmyk, NoAction),
        ("-uFOO", Cmyk, NoAction),
        ("-Z:", Cmyk, NoAction),
        ("-T", Cmyk, NoAction),
        ("--debug", Cmyk, NoAction),
        ("-p", Cmyk, Refused),
        ("--saved-pages=begin", Cmyk, Refused),
        ("-Q", Cmyk, Ignored),
        ("-DFirstPage=2", Cmyk, Supported),
        ("-SPageList=2", Cmyk, Supported),
        // Ключа нет в справке — «не применяется».
        ("-dFooBar", Cmyk, Ignored),
    ];
    for &(arg, kind, expected) in rows {
        assert_eq!(class(arg, kind), expected, "{arg} на {kind:?}");
    }
    let conds: &[(&str, Cond)] = &[
        ("-dPrinted=false", Cond::Printed),
        ("-dUsePDFX3Profile", Cond::OutputIntent),
        ("-dMaxSpots=3", Cond::MaxSpots),
        ("-sFONTPATH=/f", Cond::Fonts),
        ("-sCIDFSubstFont=X", Cond::Fonts),
    ];
    for &(arg, c) in conds {
        assert_eq!(
            classify(&switch(arg), Kind::Cmyk, "").cond,
            Some(c),
            "{arg}"
        );
        assert_eq!(
            classify(&switch(arg), Kind::Null, "").cond,
            None,
            "{arg} на nullpage"
        );
        // П5а, Р5: на RGB и серых условия `-dMaxSpots` нет; П5б, п. 6: `-dUsePDFX3Profile`
        // — по файлу, как на CMYK.
        let rgb = (c != Cond::MaxSpots).then_some(c);
        assert_eq!(
            classify(&switch(arg), Kind::Rgb, "").cond,
            rgb,
            "{arg} на RGB"
        );
        assert_eq!(
            classify(&switch(arg), Kind::Gray, "").cond,
            rgb,
            "{arg} на сером"
        );
    }
}

/// Код и текст класса: отказ — `switch.unsupported` с подсказкой; «не применяется» —
/// предупреждение один раз на ключ; с `-difPDFStrict` — ошибка.
#[test]
fn class_codes_and_texts() {
    let e = plan_of("-sDEVICE=nullpage -dPDFINFO").unwrap_err();
    assert_eq!(
        e.to_string(),
        "Error: switch.unsupported: -dPDFINFO: use if-pdf-engine info"
    );
    let e = plan_of("-sDEVICE=nullpage -dCOLORSCREEN").unwrap_err();
    assert_eq!(
        e.to_string(),
        "Error: switch.unsupported: -dCOLORSCREEN: not classified yet"
    );
    let p = plan_of("-sDEVICE=nullpage -Q -Q -dFooBar").expect("план");
    assert_eq!(
        p.warnings,
        [
            "Warning: switch.ignored: -Q",
            "Warning: switch.ignored: -dFooBar",
            "Warning: input.none: no input files"
        ]
    );
    let e = plan_of("-sDEVICE=nullpage -Q -difPDFStrict").unwrap_err();
    assert_eq!(e.code, "switch.ignored");
    assert_eq!(code("-sDEVICE=nullpage --foo"), "switch.unknown");
}

/// Свои ключи не совпадают с ключами gs (решение 2026-12-04: совместимость в одну
/// сторону; бриф П7, п. 3 (а)): ни `d<PREFIX><имя>`, ни `s<PREFIX><имя>` из `OWN_ROWS` нет в
/// `DOC_KEYS` — полные формы, как их видит `classify`. Страж смены `PREFIX`.
#[test]
fn own_keys_not_gs_keys() {
    for row in switches::OWN_ROWS {
        for name in row.names {
            for form in ["d", "s"] {
                let full = format!("{form}{}{name}", pdfe_engine_cli::PREFIX);
                assert!(!switches::DOC_KEYS.contains(&full.as_str()), "{full}");
            }
        }
    }
}

/// Каждое имя `DOC_KEYS` имеет класс или даёт `not classified yet`; такого имени нет в
/// таблице.
#[test]
fn doc_keys_have_class() {
    let mut unclassified = 0;
    for key in switches::DOC_KEYS {
        let arg = if key.starts_with('s') {
            format!("-{key}=x")
        } else {
            format!("-{key}")
        };
        let decision = classify(&switch(&arg), Kind::Cmyk, "");
        let name = &key[1..];
        let in_rows = switches::ROWS.iter().any(|r| r.names.contains(&name));
        if decision.hint == "not classified yet" {
            unclassified += 1;
            assert_eq!(decision.class, Class::Refused, "{arg}");
            assert!(!in_rows, "{arg}");
        } else {
            assert!(in_rows, "{arg}: {decision:?}");
        }
    }
    assert!(unclassified > 0 && unclassified < switches::DOC_KEYS.len());
    // Таблица «Distiller Parameters» `VectorDevices.html` — ключи справки и ключи
    // `pdfwrite`: на растре без действия (ревью диффа П1, п. 3; `measurements.md`, табл. F).
    for (key, arg) in [
        ("dEmbedAllFonts", "-dEmbedAllFonts=false"),
        ("dSubsetFonts", "-dSubsetFonts=false"),
        ("dColorImageResolution", "-dColorImageResolution=10"),
        ("dDownsampleColorImages", "-dDownsampleColorImages=true"),
        ("dAutoFilterColorImages", "-dAutoFilterColorImages=false"),
        ("dDetectDuplicateImages", "-dDetectDuplicateImages=false"),
        ("sCalCMYKProfile", "-sCalCMYKProfile=x.icc"),
    ] {
        assert!(switches::DOC_KEYS.contains(&key), "{key}");
        assert!(switches::PDFWRITE_KEYS.contains(&&key[1..]), "{key}");
        for kind in [Kind::Cmyk, Kind::Rgb] {
            assert_eq!(class(arg, kind), Class::NoAction, "{arg} на {kind:?}");
        }
    }
    // Следы разметки справки — не ключи gs: вне снимка, «не применяется».
    for arg in [
        "-dXYZ=35",
        "-sXYZ=35",
        "-dAutoFilterxxxImages=false",
        "-dDetectDuplicateImagesTakes",
        "-dNO",
    ] {
        assert_eq!(class(arg, Kind::Cmyk), Class::Ignored, "{arg}");
    }
}

/// Значение, равное умолчанию gs, — класс отсутствия ключа (С-4).
#[test]
fn default_value_is_absence() {
    let mut n = 0;
    for row in switches::ROWS {
        let Some((value, _source)) = row.default else {
            continue;
        };
        for name in row.names {
            let arg = format!("-d{name}={value}");
            for kind in [Kind::Cmyk, Kind::Rgb] {
                let d = classify(&switch(&arg), kind, "");
                assert_eq!(
                    (d.class, d.cond),
                    (Class::NoAction, None),
                    "{arg} на {kind:?}"
                );
                n += 1;
            }
        }
    }
    assert!(n >= 12, "{n}");
    // Строки брифа с умолчанием: сглаживание 1, MaxSpots 10.
    assert_eq!(class("-dTextAlphaBits=1", Kind::Cmyk), Class::NoAction);
    assert_eq!(class("-dMaxSpots=10", Kind::Cmyk), Class::NoAction);
}

/// `-dPrinted=false` (синтетика §3 A): без аннотаций, `/F 4`, `/F 32` — без действия;
/// `/F 0`, без `/F`, `/F 36`, `/Link` без `/AP`, `/AS` в `/D` — отказ; `/F 0` с
/// `-dShowAnnots=false` — без действия; `/AS` с ним — отказ.
#[test]
fn printed_false() {
    let check =
        |bytes: Vec<u8>, show: bool| cond::printed(&doc(bytes), &[1], show).expect("модель");
    let none = page_pdf("0 0 0 1 k 10 10 20 20 re f", "", "", "", &[]);
    assert_eq!(check(none, true), None);
    for f in [4, 32, 2, 6] {
        assert_eq!(
            check(annot_pdf(Some(f), "Square", true), true),
            None,
            "/F {f}"
        );
    }
    for f in [Some(0), None, Some(36)] {
        assert!(
            check(annot_pdf(f, "Square", true), true).is_some(),
            "/F {f:?}"
        );
        assert_eq!(check(annot_pdf(f, "Square", true), false), None, "/F {f:?}");
    }
    assert!(check(annot_pdf(Some(4), "Link", false), true).is_some());
    let ocg = "<< /Type /OCG /Name (L) /Usage << /Print << /PrintState /OFF >> >> >>".to_owned();
    let with_as = page_pdf(
        "",
        "",
        "",
        "/OCProperties << /OCGs [5 0 R] /D << /ON [5 0 R] /AS [<< /Event /Print /OCGs [5 0 R] /Category [/Print] >>] >> >>",
        &[ocg],
    );
    assert!(check(with_as.clone(), true).is_some());
    assert!(check(with_as, false).is_some());
    // `-dShowAnnots=false` до и после `-dPrinted=false`: у входа оба ключа.
    for line in [
        "-sDEVICE=nullpage -dShowAnnots=false -dPrinted=false a.pdf",
        "-sDEVICE=nullpage -dPrinted=false -dShowAnnots=false a.pdf",
    ] {
        let k = &plan_of(line).expect("план").inputs[0].keys;
        assert!(k.hide_annots && k.screen, "{line}");
    }
}

/// Шрифтовые ключи: шрифты встроены (Type 3, нет шрифтов) — без действия; невстроенный —
/// отказ с именем шрифта.
#[test]
fn font_switches() {
    let text = "BT /F1 12 Tf 10 10 Td (a) Tj ET";
    let type3 = page_pdf(
        text,
        "/Font << /F1 5 0 R >>",
        "",
        "",
        &[
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 6 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << >> >>".to_owned(),
            stream("", "1000 0 0 0 750 750 d1 0 0 750 750 re f"),
        ],
    );
    assert_eq!(cond::fonts(&doc(type3), &[1]).expect("info"), None);
    let none = page_pdf("0 0 0 1 k 10 10 20 20 re f", "", "", "", &[]);
    assert_eq!(cond::fonts(&doc(none), &[1]).expect("info"), None);
    let helvetica = page_pdf(
        text,
        "/Font << /F1 5 0 R >>",
        "",
        "",
        &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned()],
    );
    let reason = cond::fonts(&doc(helvetica), &[1])
        .expect("info")
        .expect("отказ");
    assert!(reason.contains("Helvetica"), "{reason}");
}

/// Синтаксис: `#` вместо `=`; голое слово у `-d`; `-sX=/V` у ключа-имени (у
/// `PDFSETTINGS` и `Overprint` — ошибка разбора, у ключей `pdfwrite` — строка `/V`,
/// класс по устройству); `@файл` с кавычками в начале и внутри токена (§2 G, H;
/// посадка П1, табл. G).
#[test]
fn syntax() {
    let (a, b) = (switch("-sDEVICE#nullpage"), switch("-sDEVICE=nullpage"));
    assert_eq!((a.name, a.value), (b.name, b.value));
    let e = items("-dFoo=bar").unwrap_err();
    assert_eq!(
        e.to_string(),
        "Error: switch.value: invalid value for option -dFoo=bar, use -sNAME= to define string constants"
    );
    // gs — 255 на `png16m`, `nullpage`, `pdfwrite` (табл. G); `-r` меньше 1 — 255 и на
    // `pdfwrite` (замер шага 0 S1-78 П2а).
    for arg in [
        "-sPDFSETTINGS=/prepress",
        "-sOverprint=/simulate",
        "-r0",
        "-r0.5",
        "-r-1",
        "-r72x0.9",
    ] {
        assert_eq!(items(arg).unwrap_err().code, "switch.value", "{arg}");
    }
    // gs — 0 на `png16m` и `nullpage`, 255 на `pdfwrite` (табл. G, §2 H): строка `/V`.
    for (arg, v) in [
        ("-sColorConversionStrategy=/CMYK", "/CMYK"),
        ("-sAutoRotatePages=/None", "/None"),
    ] {
        assert_eq!(switch(arg).value, Value::Str(v.into()), "{arg}");
    }
    assert_eq!(
        switch("-sColorConversionStrategy=CMYK").value,
        switch("-dColorConversionStrategy=/CMYK").value
    );
    assert_eq!(switch("-dX=1.5").value, Value::Real(1.5));
    assert_eq!(switch("-dX=null").value, Value::Null);
    assert_eq!(switch("-dX").value, Value::Bool(true));
    let file = "-sDEVICE=nullpage\n\"-sOutputFile=c d%d.png\" -sOutputFile=\"e f%d.png\"\n";
    let got = parse::parse(&words("@args.txt in.pdf"), &mut |p| {
        assert_eq!(p, "args.txt");
        Ok(file.to_owned())
    })
    .expect("разбор");
    let outs: Vec<_> = got
        .iter()
        .filter_map(|i| match i {
            Item::Switch(s) if s.name == "OutputFile" => s.value.text().map(str::to_owned),
            _ => None,
        })
        .collect();
    assert_eq!(outs, ["c d%d.png", "e f%d.png"]);
    assert_eq!(got.last(), Some(&Item::Input(Input::File("in.pdf".into()))));
    let e = parse::parse(&words("@a"), &mut |_| Ok("\"-sX=y".into())).unwrap_err();
    assert_eq!(e.code, "args.quote");
    let e = parse::parse(&words("@a"), &mut |_| Err("нет".into())).unwrap_err();
    assert_eq!(e.code, "args.file");
}

/// `-f`: слитно — вход, даже с `-`; голый `-f` — только конец `-c` (§2 C).
#[test]
fn dash_f() {
    let file = |s: &str| Item::Input(Input::File(s.into()));
    assert_eq!(items("-fone.pdf").unwrap(), [file("one.pdf")]);
    assert_eq!(items("-f-x.pdf").unwrap(), [file("-x.pdf")]);
    let got = items("-f -dFirstPage=3 three.pdf").unwrap();
    assert!(matches!(&got[0], Item::Switch(s) if s.name == "FirstPage"));
    assert_eq!(got[1], file("three.pdf"));
    let got = items("-f -x.pdf").unwrap();
    assert!(matches!(&got[..], [Item::Switch(s)] if s.form == Form::Unknown && s.raw == "-x.pdf"));
}

/// `-c`: до `-` с не цифрой или `@`; белый список и коды отказов (Р6; §2 C).
#[test]
fn dash_c() {
    let ps_of = |line: &str| -> Vec<String> {
        items(line)
            .unwrap()
            .into_iter()
            .find_map(|i| match i {
                Item::PostScript(t) => Some(t),
                _ => None,
            })
            .expect("-c")
    };
    assert_eq!(
        ps_of("-c 0 -90 add pop -f one.pdf"),
        ["0", "-90", "add", "pop"]
    );
    assert_eq!(ps_of("-c 1 pop /x/one.pdf"), ["1", "pop", "/x/one.pdf"]);
    let got = items("-c 1 pop -dFirstPage=1 one.pdf").unwrap();
    assert_eq!(got.len(), 3);
    let mut read = false;
    let got = parse::parse(&words("-c 1 pop @y"), &mut |_| {
        read = true;
        Ok(String::new())
    })
    .unwrap();
    assert!(read);
    assert_eq!(got, [Item::PostScript(words("1 pop"))]);
    let c = |s: &str| ps::classify(&words(s)).err().map_or("ok", |e| e.code);
    assert_eq!(c("quit"), "ok");
    assert_eq!(c("30000000 setvmthreshold"), "ok");
    assert_eq!(c("save pop"), "ok");
    assert_eq!(c("save pop quit"), "ok");
    assert_eq!(
        c("<< /PageSize [100 100] >> setpagedevice"),
        "postscript.setpagedevice"
    );
    assert_eq!(
        c("<< /NeverEmbed [ ] >> setdistillerparams"),
        "postscript.setdistillerparams"
    );
    assert_eq!(c("[ /Title (x) /DOCINFO pdfmark"), "postscript.pdfmark");
    assert_eq!(c("0 -90 add pop"), "postscript.unsupported");
    assert_eq!(c("quit 1"), "postscript.unsupported");
    assert_eq!(c("(abc"), "postscript.syntax");
    // ASCII85: строка — один токен, код — по оператору; незакрытая — синтаксис, без паники
    // на многобайтном символе (ревью диффа П1, п. 1).
    assert_eq!(c("<~abc~>"), "postscript.unsupported");
    assert_eq!(c("<~abc~> pop quit"), "postscript.unsupported");
    assert_eq!(c("<~é"), "postscript.syntax");
    assert_eq!(c("<~é~> pop"), "postscript.unsupported");
    assert_eq!(c("<~abc~> setpagedevice"), "postscript.setpagedevice");
    assert_eq!(code("-sDEVICE=nullpage one.pdf -c quit"), "ok");
}

/// Вход [`run`] в процессе: аргументы — слова строки, окружение gs — `env`.
fn call(args: &str, env: GsEnv) -> (i32, String, String) {
    let args: Vec<OsString> = words(args).into_iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(&args, &env, &mut std::io::empty(), &mut out, &mut err);
    let s = |v: Vec<u8>| String::from_utf8(v).expect("UTF-8");
    (code, s(out), s(err))
}

/// `GS_OPTIONS` и `GS_DEVICE` читаются при любом входе (бриф П4, Т1); двойная кавычка —
/// ошибка.
#[test]
fn environment() {
    let device = GsEnv {
        options: None,
        device: Some("nullpage".into()),
    };
    let options = GsEnv {
        options: Some("-q -sDEVICE=nullpage".into()),
        device: None,
    };
    for env in [device, options] {
        let (code, out, err) = call("-q", env);
        assert_eq!(code, 0, "{err}");
        assert_eq!(out, "");
        assert_eq!(err, "Warning: input.none: no input files\n");
    }
    let quote = GsEnv {
        options: Some("-sDEVICE=\"nullpage\"".into()),
        device: None,
    };
    let (code, _, err) = call("-q", quote.clone());
    assert_eq!((code, err.split(':').nth(1)), (1, Some(" env.quote")));
    // Разбор раньше окружения (Р10).
    let (_, _, err) = call("-q --foo", quote);
    assert!(err.starts_with("Error: switch.unknown: "), "{err}");
}

/// Порядок ключей (Р2): ключ входа действует на входы после него; ключ устройства после
/// входа не применяется (бриф П6б, п. 1 (а)); `-dSAFER` после входа — код 0; ключ после `-`;
/// из двух `-sDEVICE` — последний.
#[test]
fn order() {
    let p = plan_of("-sDEVICE=nullpage a.pdf -dFirstPage=2 b.pdf").expect("план");
    assert_eq!(p.inputs[0].keys.first, None);
    assert_eq!(p.inputs[1].keys.first, Some(2));
    let p = plan_of("-sDEVICE=nullpage a.pdf -dPrinted=false b.pdf").expect("план");
    assert!(!p.inputs[0].keys.screen && p.inputs[1].keys.screen);
    assert_eq!(code("-sDEVICE=nullpage a.pdf -sDEVICE=nullpage"), "ok");
    assert_eq!(code("-sDEVICE=nullpage a.pdf -dNODISPLAY"), "ok");
    assert_eq!(code("-sDEVICE=nullpage a.pdf -dSAFER -dBATCH"), "ok");
    assert_eq!(
        items("- -dFirstPage=2").unwrap_err().code,
        "switch.after_stdin"
    );
    assert_eq!(code("-sDEVICE=png16m -sDEVICE=nullpage a.pdf"), "ok");
    // png16m is chosen: without `-o` — `output.none` (S1-71 P2b: it runs without the proof).
    assert_eq!(
        code("-sDEVICE=nullpage -sDEVICE=png16m a.pdf"),
        "output.none"
    );
    // `-dNODISPLAY` сильнее `-sDEVICE` (замер П1, табл. E).
    assert_eq!(code("-dNODISPLAY -sDEVICE=png16m a.pdf"), "ok");
    assert_eq!(code("-sDEVICE=png16m -dNODISPLAY a.pdf"), "ok");
    let e = plan_of("a.pdf -sDEVICE=nullpage").unwrap_err();
    assert!(e.text.contains("after the first input"), "{e}");
}

/// Страницы: `PageList` сильнее `FirstPage`/`LastPage` в любом порядке; `1,1` —
/// `pages.list`; номер за концом — `pages.not_found`; `LastPage` за концом — обрезка.
#[test]
fn page_selection() {
    for line in ["-sPageList=1 -dFirstPage=3", "-dFirstPage=3 -sPageList=1"] {
        let p = plan_of(&format!("-sDEVICE=nullpage {line} a.pdf")).expect("план");
        let k = &p.inputs[0].keys;
        assert_eq!(
            pages::select(k.first, k.last, k.list.as_deref(), 3).unwrap(),
            [1]
        );
    }
    let sel = |l: &str| pages::page_list(l, 3).map_err(|e| e.code);
    assert_eq!(sel("1,1"), Err("pages.list"));
    assert_eq!(sel("3,1"), Err("pages.list"));
    assert_eq!(sel("5"), Err("pages.not_found"));
    // Таблица E посадки П1 (`measurements.md`).
    assert_eq!(sel("2-"), Ok(vec![2, 3]));
    assert_eq!(sel("even"), Ok(vec![2]));
    assert_eq!(sel("odd"), Ok(vec![1, 3]));
    assert_eq!(sel("odd:1-3"), Ok(vec![1, 3]));
    assert_eq!(sel("2,3"), Ok(vec![2, 3]));
    assert_eq!(sel("-1"), Err("pages.list"));
    assert_eq!(sel("0"), Err("pages.list"));
    assert_eq!(sel("x"), Err("pages.list"));
    assert_eq!(sel("1-9"), Err("pages.not_found"));
    assert_eq!(pages::select(Some(2), Some(9), None, 3).unwrap(), [2, 3]);
    // Номер меньше 1 (посадка П1, табл. G): `FirstPage` — с первой страницы, с
    // предупреждением; `LastPage` — страниц нет; `LastPage` и `PageList` действуют.
    let p = plan_of("-sDEVICE=nullpage -dFirstPage=0 -dLastPage=2 a.pdf").expect("план");
    assert!(
        p.warnings
            .iter()
            .any(|w| w.starts_with("Warning: pages.first: -dFirstPage=0")),
        "{:?}",
        p.warnings
    );
    let k = &p.inputs[0].keys;
    assert_eq!(
        pages::select(k.first, k.last, k.list.as_deref(), 3).unwrap(),
        [1, 2]
    );
    assert_eq!(pages::select(Some(-1), None, None, 3).unwrap(), [1, 2, 3]);
    assert_eq!(pages::select(Some(0), None, Some("2"), 3).unwrap(), [2]);
    let p = plan_of("-sDEVICE=nullpage -dLastPage=0 a.pdf").expect("план");
    assert!(p.warnings.iter().all(|w| !w.contains("pages.first")));
    let k = &p.inputs[0].keys;
    assert!(
        pages::select(k.first, k.last, k.list.as_deref(), 3)
            .unwrap()
            .is_empty()
    );
    assert!(pages::select(Some(3), Some(1), None, 3).unwrap().is_empty());
    assert!(pages::select(Some(5), None, None, 3).unwrap().is_empty());
}

/// Вывод: шаблоны (§1; замер П1, шаг 0), `-o` = три ключа, `-oФАЙЛ`, `-o-`.
#[test]
fn output_template() {
    let name = |raw: &str| match output::parse(raw).expect("шаблон") {
        Output::File(t) => t.name(1),
        Output::Stdout => "stdout".into(),
    };
    assert_eq!(name("out%d.tif"), "out1.tif");
    assert_eq!(name("o%03d.tif"), "o001.tif");
    assert_eq!(name("o%3d.tif"), "o  1.tif");
    assert_eq!(name("o%ld.tif"), "o1.tif");
    assert_eq!(name("o%%%d.tif"), "o%1.tif");
    assert_eq!(name("o%x.tif"), "o1.tif");
    assert_eq!(name("t.tif"), "t.tif");
    assert_eq!(name("-"), "stdout");
    assert_eq!(name("%stdout"), "stdout");
    let code = |raw: &str| output::parse(raw).err().map(|e| e.code);
    assert_eq!(code("o%d_%d.tif"), Some("output.template"));
    assert_eq!(code("o%s.tif"), Some("output.template"));
    assert_eq!(code("|cat"), Some("output.pipe"));
    assert_eq!(code("%pipe%lpr"), Some("output.pipe"));
    let out = |line: &str| match items(line).unwrap().as_slice() {
        [Item::Switch(s)] => (s.name.clone(), s.value.clone()),
        other => panic!("{other:?}"),
    };
    let o = out("-o x.tif");
    assert_eq!(o, out("-ox.tif"));
    assert_eq!(o, out("-sOutputFile=x.tif"));
    assert_eq!(out("-o-").1, Value::Str("-".into()));
    assert_eq!(items("-o").unwrap_err().code, "switch.value");
    // `-o` — это и `-dBATCH -dNOPAUSE`: оба без действия, план тот же.
    let a = plan_of("-sDEVICE=nullpage -o x a.pdf").expect("план");
    let b = plan_of("-sDEVICE=nullpage -sOutputFile=x -dBATCH -dNOPAUSE a.pdf").expect("план");
    assert_eq!((a.inputs, a.warnings), (b.inputs, b.warnings));
}

/// Порядок проверок (Р10): устройство «не готово» раньше ключа «отказ»; из двух отказов —
/// первый по строке; ключи раньше `-c`, если стоят раньше.
#[test]
fn check_order() {
    // S1-71 P2b: RGB devices run without the proof, `/disable` there has no action.
    assert_eq!(
        code("-sDEVICE=png16m -dOverprint=/disable a.pdf"),
        "output.none"
    );
    assert_eq!(
        code("-dOverprint=/disable -sDEVICE=tiff24nc a.pdf"),
        "output.none"
    );
    assert_eq!(code("-sDEVICE=tiff48nc a.pdf"), "device.unsupported");
    // Синтаксис токенов `-c` — этап разбора, раньше устройства (Р10; ревью диффа П1,
    // п. 6); класс `-c` — по порядку строки, после устройства.
    assert_eq!(code("-sDEVICE=nosuch -c (abc"), "postscript.syntax");
    assert_eq!(code("-sDEVICE=png16m -c <~é"), "postscript.syntax");
    assert_eq!(code("-sDEVICE=nosuch -c pdfmark"), "device.unsupported");
    assert_eq!(code("a.pdf"), "device.none");
    // Ошибки шаблона вывода и stdout у `tiffsep` — на месте `-o` (Р10; ревью диффа П1, п. 6).
    assert_eq!(
        code("-sDEVICE=tiffsep -o o%s.tif -dUseFastColor a.pdf"),
        "output.template"
    );
    assert_eq!(
        code("-sDEVICE=tiffsep -dUseFastColor -o o%s.tif a.pdf"),
        "switch.unsupported"
    );
    assert_eq!(
        code("-sDEVICE=tiffsep -o - -dUseFastColor a.pdf"),
        "output.stdout"
    );
    let e = plan_of("-sDEVICE=nullpage -dPDFINFO -dCOLORSCREEN").unwrap_err();
    assert!(e.text.starts_with("-dPDFINFO"), "{e}");
    let e = plan_of("-sDEVICE=nullpage -dCOLORSCREEN -dPDFINFO").unwrap_err();
    assert!(e.text.starts_with("-dCOLORSCREEN"), "{e}");
    assert_eq!(
        code("-sDEVICE=nullpage -dPDFINFO -c pdfmark"),
        "switch.unsupported"
    );
    assert_eq!(
        code("-sDEVICE=nullpage -c pdfmark -dPDFINFO"),
        "postscript.pdfmark"
    );
}

/// `-dDownScaleFactor` on `jpegcmyk` (К1j ruling, S1-78 П2б, outcome (b)): 2…8 is refused
/// by the device row; 1 and other values take the common CMYK row (`raster.rs` checks the
/// value); on the other CMYK devices 2 is supported.
#[test]
fn downscale_on_jpegcmyk() {
    let on = |arg: &str, device: &str| classify(&switch(arg), Kind::Cmyk, device).class;
    for (arg, device, expected) in [
        ("-dDownScaleFactor=2", "jpegcmyk", Class::Refused),
        ("-dDownScaleFactor=8", "jpegcmyk", Class::Refused),
        ("-dDownScaleFactor=1", "jpegcmyk", Class::Supported),
        ("-dDownScaleFactor=9", "jpegcmyk", Class::Supported),
        ("-dDownScaleFactor=2", "tiffsep", Class::Supported),
        ("-dDownScaleFactor=2", "tiffscaled32", Class::Supported),
    ] {
        assert_eq!(on(arg, device), expected, "{arg} {device}");
    }
}

/// Every Р3 device has its own class: ready (`nullpage`, since П2 `pdfwrite`, since П3 the
/// CMYK devices, since S1-78 П1 `tiff64nc`, `psdcmyk`, `psdcmyk16`, `jpegcmyk`, since П2б
/// `tiffscaled32`), not ready, absent; no device is an error. The expectation follows the
/// row's landing, not `ready`: `code` reads the same `ready`, and a row made not ready
/// again would equal itself (coordinator's ruling of 2026-12-06 on S1-78).
#[test]
fn devices_by_row() {
    use pdfe_engine_cli::gs::devices;
    for d in devices::DEVICES {
        // П5а, П5б: RGB and gray, without the proof since S1-71 P2b.
        let expected = if matches!(
            d.landing,
            "P1" | "P2" | "P3" | "S1-78 P1" | "S1-78 P2b" | "P5a" | "P5b"
        ) {
            "ok"
        } else {
            "device.not_ready"
        };
        assert_eq!(
            code(&format!("-sDEVICE={} -o x a.pdf", d.name)),
            expected,
            "{}",
            d.name
        );
    }
    // Brief S1-78 П2б, item 4: of `tiffscaled*` only `tiffscaled32`.
    for d in
        devices::NOT_SUPPORTED
            .iter()
            .copied()
            .chain(["tiffscaled4", "tiffscaled8", "tiffscaled24"])
    {
        assert_eq!(
            code(&format!("-sDEVICE={d} a.pdf")),
            "device.unsupported",
            "{d}"
        );
    }
    let e = plan_of("-sDEVICE=nosuch a.pdf").unwrap_err();
    assert!(
        e.text
            .starts_with("device nosuch is not supported; supported: nullpage, "),
        "{e}"
    );
    let ink = devices::find("inkcov").unwrap();
    assert_eq!((ink.dpi, devices::find("tiffsep").unwrap().dpi), (75, 72));
}

/// `-r` (бриф S1-78 П2а, п. 5): целое и X = Y — `dpi`, иначе пара; последний `-r` в строке
/// решает.
#[test]
fn resolution_in_plan() {
    for (line, dpi, pair) in [
        (
            "-sDEVICE=tiffsep -o x.tif -r150x300",
            72,
            Some([150.0, 300.0]),
        ),
        (
            "-sDEVICE=tiffsep -o x.tif -r100.5",
            72,
            Some([100.5, 100.5]),
        ),
        ("-sDEVICE=tiffsep -o x.tif -r100.5 -r200", 200, None),
        ("-sDEVICE=tiffsep -o x.tif -r200x200", 200, None),
        (
            "-sDEVICE=tiffsep -o x.tif -r200 -r72x144",
            200,
            Some([72.0, 144.0]),
        ),
    ] {
        let plan = plan_of(line).unwrap();
        assert_eq!((plan.dpi, plan.resolution), (dpi, pair), "{line}");
    }
}

/// `-difPDFStrict` делает предупреждение ошибкой; вход из одних пробелов — без действия.
#[test]
fn strict_and_blank_input() {
    assert_eq!(code("-sDEVICE=nullpage -dFooBar a.pdf"), "ok");
    assert_eq!(
        code("-sDEVICE=nullpage -dFooBar -difPDFStrict a.pdf"),
        "switch.ignored"
    );
    let p = plan_of("-sDEVICE=nullpage -").expect("план");
    for blank in [&b" \n\t"[..], b""] {
        let o = exec::open(&p.inputs[0], &mut &blank[..]).expect("пустышка");
        assert!(o.doc.is_none() && o.pages.is_empty());
    }
    let mut report = exec::Report::default();
    exec::run(&p, &mut &b"  "[..], &mut report).expect("без действия");
    assert!(report.progress.is_empty() && report.warnings.is_empty());
    let e = exec::open(&p.inputs[0], &mut &b"%!PS-Adobe-3.0\nshowpage\n"[..])
        .err()
        .expect("не PDF");
    assert_eq!(e.code, "input.not_pdf");
}

/// Справка `-h`: каждое устройство и каждый ключ таблиц в ней есть (Р12).
#[test]
fn help_lists_tables() {
    let help = pdfe_engine_cli::gs::help();
    for d in pdfe_engine_cli::gs::devices::DEVICES {
        assert!(help.contains(d.name), "{}", d.name);
    }
    for d in pdfe_engine_cli::gs::devices::NOT_SUPPORTED {
        assert!(help.contains(d), "{d}");
    }
    for row in switches::ROWS.iter().chain(switches::OWN_ROWS) {
        for name in row.names {
            assert!(help.contains(name), "{name}");
        }
    }
    assert!(help.contains(pdfe_engine_cli::gs::TRADEMARK));
}

/// Верх справки — свой (бриф П4, Т5): строки входа с именем бинарника, без `Usage: gs`.
#[test]
fn help_top_is_own() {
    let help = pdfe_engine_cli::gs::help();
    let starts = |head: String| help.lines().any(|l| l.trim_start().starts_with(&head));
    assert!(starts(format!("{BIN} [switches]")), "{help}");
    assert!(starts(format!("{BIN} info ")), "{help}");
    assert!(!help.contains("Usage: gs"));
}

/// Длина серии в словах.
const SERIES: usize = 6;

/// Слово текста: без регистра и знаков; номер строки с 1; имя или число.
struct Word {
    text: String,
    line: usize,
    name: bool,
}

/// Слова по правилам проверки слов (бриф П4, «Проверки»; те же, что у
/// `method/s147_p4_words.py`): адрес (`http://`, `https://` до конца токена) выкинут;
/// имя — токен с `-` в начале или из `DOC_KEYS`, `devices::DEVICES`,
/// `devices::NOT_SUPPORTED`; число — слово из цифр.
fn series_words(text: &str) -> Vec<Word> {
    use pdfe_engine_cli::gs::devices::{DEVICES, NOT_SUPPORTED};
    let known = |t: &str| {
        switches::DOC_KEYS.contains(&t)
            || DEVICES.iter().any(|d| d.name == t)
            || NOT_SUPPORTED.contains(&t)
    };
    let mut words = Vec::new();
    for (i, line) in text.lines().enumerate() {
        for raw in line.split_whitespace() {
            let url = ["http://", "https://"]
                .iter()
                .filter_map(|p| raw.find(p))
                .min();
            let raw = &raw[..url.unwrap_or(raw.len())];
            let text: String = raw
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect();
            if text.is_empty() {
                continue;
            }
            let core = raw
                .trim_start_matches(|c: char| !(c.is_alphanumeric() || c == '-'))
                .trim_end_matches(|c: char| !c.is_alphanumeric());
            let name =
                (core.starts_with('-') && core.chars().any(char::is_alphanumeric)) || known(core);
            let number = text.chars().all(|c| c.is_ascii_digit());
            words.push(Word {
                text,
                line: i + 1,
                name: name || number,
            });
        }
    }
    words
}

/// Серии `ours`, которые есть подряд и в `theirs`: пары (строка `ours`, первая строка
/// `theirs`). Серия, где половина слов и больше — имена или числа, не в счёт.
fn series(ours: &str, theirs: &str) -> Vec<(usize, usize)> {
    let theirs = series_words(theirs);
    let mut first = std::collections::HashMap::new();
    for w in theirs.windows(SERIES) {
        let key: Vec<&str> = w.iter().map(|x| x.text.as_str()).collect();
        first.entry(key).or_insert(w[0].line);
    }
    series_words(ours)
        .windows(SERIES)
        .filter(|w| w.iter().filter(|x| x.name).count() * 2 < SERIES)
        .filter_map(|w| {
            let key: Vec<&str> = w.iter().map(|x| x.text.as_str()).collect();
            first.get(&key).map(|&line| (w[0].line, line))
        })
        .collect()
}

/// Функция серий на синтетике: серия, вставленная в чужой текст, находится без учёта
/// регистра и знаков; посторонний текст, серия через адрес и серии из имён и чисел — нет.
#[test]
fn series_rules() {
    let foreign = "Alpha beta gamma delta epsilon zeta eta.\nTheta iota kappa lambda mu nu xi.\n";
    let ours = "Our own words here.\nSome text: the quick brown fox jumps over the dog.\n";
    let theirs = format!("{foreign}And then, THE QUICK (brown) fox jumps over: lazily.\n");
    assert_eq!(series(ours, &theirs), vec![(2, 3)]);
    assert!(series(ours, foreign).is_empty());
    let url = "x https://example.org/a two three four five\n";
    assert!(series(url, url).is_empty());
    let names = "-dNOPAUSE -q pdfwrite then stop here\n";
    assert!(series(names, names).is_empty());
    let numbers = "1 2 300 apples and pears\n";
    assert!(series(numbers, numbers).is_empty());
    let two = "-dNOPAUSE -q then stop right here\n";
    assert_eq!(series(two, two), vec![(1, 1)]);
}

/// Справка против вывода `gs -h` — 0 серий (бриф П4, Т5). gs — путём и манифестом
/// `gsref`, только на macOS; в сообщении — номера строк вывода gs, без их текста.
#[test]
fn help_against_gs_help() {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("help_against_gs_help: пропуск — gs только на macOS");
        return;
    }
    let gs = std::path::Path::new(gsref::manifest::DEFAULT_GS);
    gsref::manifest::verify(gs).expect("манифест gs");
    let o = std::process::Command::new(gs)
        .arg("-h")
        .current_dir(dir("help-gs"))
        .stdin(std::process::Stdio::null())
        .env_remove("GS_OPTIONS")
        .env_remove("GS_DEVICE")
        .output()
        .expect("запуск gs");
    assert!(o.status.success(), "gs -h: код {:?}", o.status.code());
    let found = series(
        &pdfe_engine_cli::gs::help(),
        &String::from_utf8_lossy(&o.stdout),
    );
    let lines: std::collections::BTreeSet<usize> = found.iter().map(|&(_, l)| l).collect();
    assert!(
        found.is_empty(),
        "{} серий; строки вывода gs -h: {lines:?}",
        found.len()
    );
}

/// Ширина и высота (теги 256, 257) первого IFD классического TIFF `II`.
fn tiff_size(b: &[u8]) -> (u32, u32) {
    let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    assert_eq!(&b[..4], b"II*\0", "TIFF II");
    let ifd = u32_at(4) as usize;
    let (mut w, mut h) = (0, 0);
    for k in 0..u16_at(ifd) as usize {
        let e = ifd + 2 + 12 * k;
        let v = if u16_at(e + 2) == 3 {
            u32::from(u16_at(e + 8))
        } else {
            u32_at(e + 8)
        };
        match u16_at(e) {
            256 => w = v,
            257 => h = v,
            _ => {}
        }
    }
    (w, h)
}

/// Ключ не входа после первого входа не действует, как у gs (бриф П6а, п. 4; замер А,
/// «П6, автор брифа»): в `plan.switches` не попадает; ключи входа — прежние.
#[test]
fn p6a_switch_after_input() {
    let names = |line: &str| -> Vec<String> {
        plan_of(line)
            .expect("план")
            .switches
            .into_iter()
            .map(|s| s.name)
            .collect()
    };
    let tail = "-dTIFFDateTime=false -dMaxSpots=10 -dNoUserUnit";
    let before = names(&format!("-sDEVICE=tiffsep -o o%d.tif {tail} a.pdf"));
    let after = names(&format!("-sDEVICE=tiffsep -o o%d.tif a.pdf {tail}"));
    for name in ["TIFFDateTime", "MaxSpots", "NoUserUnit"] {
        assert!(
            before.iter().any(|n| n == name),
            "{name} до входа: {before:?}"
        );
    }
    assert!(
        !after.iter().any(|n| n == "TIFFDateTime" || n == "MaxSpots"),
        "нет действия после входа: {after:?}"
    );
    assert!(
        after.iter().any(|n| n == "NoUserUnit"),
        "ключ входа: {after:?}"
    );
    // После входа ключ не применяется (бриф П6б, п. 1 (а); замер А).
    assert_eq!(
        code("-sDEVICE=jpeg -difPDFProof -dJPEGQ=10 -o o.jpg in.pdf -dJPEGQ=90"),
        "ok"
    );
    // Ключи входа действуют на входы после них (замер А): 72 × 36, затем 144 × 72.
    let d = dir("p6a_after_input");
    let content = "0 0 0 1 k 0 0 36 36 re f";
    std::fs::write(
        d.join("u.pdf"),
        page_pdf(content, "", "/UserUnit 2", "", &[]),
    )
    .expect("вход");
    let args = [
        "-q",
        "-sDEVICE=tiff32nc",
        "-r72",
        "-o",
        "t%d.tif",
        "-dNoUserUnit",
        "u.pdf",
        "-dNoUserUnit=false",
        "u.pdf",
    ];
    let o = common::call(&common::bin(), &args, &d);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let size = |n: u32| tiff_size(&std::fs::read(d.join(format!("t{n}.tif"))).expect("кадр"));
    assert_eq!((size(1), size(2)), ((72, 36), (144, 72)));
}

/// Ключ устройства после первого входа не применяется, как у gs (бриф П6б, п. 1 (а); замер
/// А): код 0, `Warning: switch.ignored` раз на имя, выход побайтно как без ключа; с
/// `-difPDFStrict` — `switch.ignored`, код 1; ключ «не готово» и `-o` после входа — так же,
/// `-o` только после входа — `output.none`.
#[test]
fn p6b_switch_after_input() {
    let d = dir("p6b_after_input");
    let content = "0.2 0.4 0.6 0 k 0 0 36 36 re f";
    std::fs::write(d.join("in.pdf"), page_pdf(content, "", "", "", &[])).expect("вход");
    let head = ["-sDEVICE=jpeg", "-difPDFProof", "-dJPEGQ=10", "-r36"];
    let run = |tail: &[&str]| {
        let _ = std::fs::remove_file(d.join("o.jpg"));
        let args: Vec<&str> = head.iter().chain(tail).copied().collect();
        let o = common::call(&common::bin(), &args, &d);
        let out = std::fs::read(d.join("o.jpg")).ok();
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
            out,
        )
    };
    let (code0, err0, want) = run(&["-q", "-o", "o.jpg", "in.pdf"]);
    assert_eq!(code0, Some(0), "{err0}");
    assert!(want.is_some() && err0.is_empty(), "{err0}");
    let (code1, err1, got) = run(&["-q", "-o", "o.jpg", "in.pdf", "-dJPEGQ=90", "-dJPEGQ=95"]);
    assert_eq!(code1, Some(0), "{err1}");
    assert_eq!(err1, "Warning: switch.ignored: -dJPEGQ=90\n");
    assert!(got == want, "выход не как без ключа");
    // Поддержанный ключ и `-o` после входа — так же; выход — по `-o` до входа. Ключи
    // «не готово» после входа — `p6b_not_ready_after_input`.
    let (code2, err2, got) = run(&["-q", "-o", "o.jpg", "in.pdf", "-dJPEGQ=90", "-o", "p.jpg"]);
    assert_eq!(code2, Some(0), "{err2}");
    assert_eq!(err2.matches("switch.ignored").count(), 2, "{err2}");
    assert!(got == want && !d.join("p.jpg").exists(), "{err2}");
    let (code3, err3, got) = run(&["-q", "-difPDFStrict", "-o", "o.jpg", "in.pdf", "-dJPEGQ=90"]);
    assert_eq!(code3, Some(1), "{err3}");
    assert!(
        err3.starts_with("Error: switch.ignored: -dJPEGQ=90: "),
        "{err3}"
    );
    assert!(got.is_none(), "файл записан");
    let (code4, err4, _) = run(&["-q", "in.pdf", "-o", "o.jpg"]);
    assert_eq!(code4, Some(1), "{err4}");
    assert!(err4.contains("Error: output.none: "), "{err4}");
    let p = plan_of("-sDEVICE=nullpage a.pdf -sDEVICE=nullpage").expect("план");
    assert_eq!(p.warnings, ["Warning: switch.ignored: -sDEVICE=nullpage"]);
}

/// Ключ «не готово» после входа (бриф П6б, п. 1 (а); ревью диффа П6б, п. 3) не
/// применяется, как ключ устройства: до входа — `switch.not_ready`, после — план без ошибки,
/// одно `switch.ignored`, ключи плана как без ключа; запуск — код 0, выход побайтно как без
/// ключа. Откат: ключ после входа без `switch.ignored` только у классов, что действуют, —
/// ключ «не готово» пропущен молча.
///
/// S1-52 П1д–П3 (coordinator ruling, question 1): decision 7 makes the last
/// `State::NotReady` rows ready. The table loop stays; the process part runs only when the
/// class is not empty, since both the plan and the process read `KEYS` and take no row
/// outside it.
#[test]
fn p6b_not_ready_after_input() {
    use pdfe_engine_cli::pdfwrite::keys::{KEYS, State};
    let base = "-sDEVICE=pdfwrite -o o.pdf a.pdf";
    let want = format!("{:?}", plan_of(base).expect("план").switches);
    let mut tried = Vec::new();
    for key in KEYS.iter().filter(|k| k.state == State::NotReady) {
        for name in key.names {
            let raw = match key.when {
                switches::When::Name(v) => format!("-s{name}={v}"),
                switches::When::Bool(b) => format!("-d{name}={b}"),
                other => panic!("{name}: {other:?}"),
            };
            let before = format!("-sDEVICE=pdfwrite -o o.pdf {raw} a.pdf");
            assert_eq!(code(&before), "switch.not_ready", "{raw}");
            let p = plan_of(&format!("{base} {raw}")).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
            assert_eq!(p.warnings, [format!("Warning: switch.ignored: {raw}")]);
            assert_eq!(format!("{:?}", p.switches), want, "{raw}");
            tried.push(raw);
        }
    }
    let Some(raw) = tried.first().cloned() else {
        return;
    };
    let d = dir("p6b_not_ready_after_input");
    let doc = page_pdf("0 0 0 1 k 0 0 9 9 re f", "", "", "", &[]);
    std::fs::write(d.join("in.pdf"), doc).expect("вход");
    let run = |tail: &[&str]| {
        let _ = std::fs::remove_file(d.join("o.pdf"));
        let mut args = vec!["-q", "-sDEVICE=pdfwrite", "-o", "o.pdf", "in.pdf"];
        args.extend(tail);
        let o = common::call(&common::bin(), &args, &d);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        (o.status.code(), err, std::fs::read(d.join("o.pdf")).ok())
    };
    let (code0, err0, want) = run(&[]);
    assert!(
        code0 == Some(0) && err0.is_empty() && want.is_some(),
        "{err0}"
    );
    let (code1, err1, got) = run(&[&raw]);
    assert_eq!(code1, Some(0), "{err1}");
    assert_eq!(err1, format!("Warning: switch.ignored: {raw}\n"));
    assert!(got == want, "{raw}: выход не как без ключа");
}

/// Знак `*` в имени выхода (бриф П6б, п. 1 (в); замер Д2): отказ `output.name` до записи
/// только при двух `*` подряд после замены номера на `*`, у `pdfwrite` — только с номером;
/// `-dNOSAFER` до входа снимает отказ (замер Д3). Прочие `*` пишутся.
#[test]
fn p6b_output_stars() {
    let parsed = |raw: &str| match output::parse(raw).expect("шаблон") {
        Output::File(t) => t,
        Output::Stdout => panic!("{raw}"),
    };
    for raw in [
        "a*%d.x",
        "a%d*.x",
        "*%d.x",
        "a*%03d.x",
        "a%x*.x",
        "a%d**.x",
        "d**x/a%d.x",
    ] {
        let t = parsed(raw);
        assert!(output::stars(&t, false) && output::stars(&t, true), "{raw}");
    }
    for raw in ["a**.x", "d**x/a.x"] {
        let t = parsed(raw);
        assert!(
            output::stars(&t, false) && !output::stars(&t, true),
            "{raw}"
        );
    }
    for raw in [
        "a*.x",
        "*a%d.x",
        "a*b%d.x",
        "a%d.x*",
        "*",
        "d*x/a%d.x",
        "a*%%d.x",
        "a*%%%d.x",
    ] {
        let t = parsed(raw);
        assert!(
            !output::stars(&t, false) && !output::stars(&t, true),
            "{raw}"
        );
    }
    let d = dir("p6b_stars");
    std::fs::write(
        d.join("in.pdf"),
        page_pdf("0 0 0 1 k 0 0 9 9 re f", "", "", "", &[]),
    )
    .expect("вход");
    // В Windows знак `*` в имени файла и папки запрещён: папка `d*x` и выходы с `*` в имени
    // на диске — только в Unix. Отказ `output.name` — до записи, его проверяем на всех ОС.
    let star_names = cfg!(unix);
    let devices = [
        ("png16m", "png", "-difPDFProof"),
        ("tiffsep", "tif", "-q"),
        ("pdfwrite", "pdf", "-q"),
    ];
    for (device, ext, extra) in devices {
        let run = |pattern: &str, safer: &str| {
            let raw = pattern.replace(".x", &format!(".{ext}"));
            let out = d.join("o");
            let _ = std::fs::remove_dir_all(&out);
            let mut dirs = vec![out.clone()];
            if star_names {
                dirs.push(out.join("d*x"));
            }
            for dir in &dirs {
                std::fs::create_dir_all(dir).expect("папки");
            }
            let dev = format!("-sDEVICE={device}");
            let input = d.join("in.pdf");
            let args = [
                "-q",
                safer,
                &dev,
                extra,
                "-r9",
                "-o",
                &raw,
                input.to_str().expect("путь"),
            ];
            let o = common::call(&common::bin(), &args, &out);
            let mut files: Vec<String> = Vec::new();
            for dir in dirs {
                for e in std::fs::read_dir(dir).expect("папка") {
                    let name = e.expect("файл").file_name().into_string().expect("UTF-8");
                    if name != "d*x" {
                        files.push(name);
                    }
                }
            }
            (
                o.status.code(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
                files,
            )
        };
        for pattern in ["a*%d.x", "a%d*.x"] {
            let (code, err, files) = run(pattern, "-dSAFER");
            assert_eq!(code, Some(1), "{device} {pattern}: {err}");
            assert!(
                err.starts_with("Error: output.name: "),
                "{device} {pattern}: {err}"
            );
            assert!(files.is_empty(), "{device} {pattern}: {files:?}");
            if star_names {
                let (code, err, files) = run(pattern, "-dNOSAFER");
                assert_eq!(code, Some(0), "{device} {pattern} -dNOSAFER: {err}");
                assert!(!files.is_empty(), "{device} {pattern} -dNOSAFER");
            }
        }
        // `pdfwrite` без отказа пишет `a**.pdf` — имя с `*`.
        if device != "pdfwrite" || star_names {
            let (code, err, _) = run("a**.x", "-dSAFER");
            let want = if device == "pdfwrite" { 0 } else { 1 };
            assert_eq!(code, Some(want), "{device} a**: {err}");
        }
        if star_names {
            for (pattern, name) in [("a*.x", "a*."), ("a*b%d.x", "a*b1."), ("d*x/a%d.x", "a1.")] {
                let (code, err, files) = run(pattern, "-dSAFER");
                assert_eq!(code, Some(0), "{device} {pattern}: {err}");
                let name = format!("{name}{ext}");
                assert!(files.contains(&name), "{device} {pattern}: {files:?}");
            }
        }
    }
}

/// Преобразование типа в операнде не задаёт код `-c`: код — по оператору после него (бриф
/// П6а, п. 5; К11, строка 11 — пример `VectorDevices.html`).
#[test]
fn p6a_dash_c_operand() {
    let c = |text: &str| ps::classify(&[text.to_owned()]).unwrap_err().code;
    assert_eq!(
        c("<< /AlwaysOutline [/Calibri (Comic Sans) cvn] >> setdistillerparams"),
        "postscript.setdistillerparams"
    );
    assert_eq!(
        c("<< /NeverEmbed [ ] >> setdistillerparams"),
        c("<< /NeverEmbed [ (a) cvn ] >> setdistillerparams")
    );
    assert_eq!(c("(a) cvn"), "postscript.unsupported");
}
