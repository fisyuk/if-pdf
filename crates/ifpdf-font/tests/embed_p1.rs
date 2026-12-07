//! Встраивание шрифтов, посадка 1 — простые шрифты (бриф S1-58, П1, «Проверки»).

mod embed;

use std::collections::BTreeSet;

use embed::*;
use ifpdf_font::embed::{Class, Limits, Reason, Report, UNAVAILABLE, Unavailable, run};
use ifpdf_model::ObjId;

const HAMBURG: &str = "(Hamburgefonts) Tj";
const SANS: &str = "LiberationSans-Regular.ttf";
const SERIF: &str = "LiberationSerif-Regular.ttf";

/// Допуски (а), (б) — `measurements.md`, «Посадка 1, шаг 0».
#[derive(Clone, Copy, PartialEq)]
enum Tol {
    /// 0 пикселей.
    Exact,
    /// «`hmtx` изменён» (Т4): разных ≤ 0,3 краски; с рычагом «`hmtx` исходный» — 0.
    Hmtx,
    /// «Сдвиг цепочки» (Т3): дальних 0.
    Chain,
}

/// Что проверять у случая.
struct Case<'a> {
    name: &'a str,
    input: Vec<u8>,
    tol: Tol,
    /// (б): gs рисует вход иначе (`/Differences`, класс «по стандарту», §1 вывод 5).
    gs: bool,
    /// (в): `Some` — ожидание текста выхода вместо равенства с входом.
    text: Option<String>,
    /// (в) судится.
    pdftext: bool,
    /// (г): `ToUnicode` был или записан (Т6) — `uni yes`; класс «символьный без `/Encoding`» —
    /// `uni no`.
    tounicode: bool,
    source: &'a str,
    notdef: &'a [u8],
    empty: &'a [u8],
}

impl<'a> Case<'a> {
    fn new(name: &'a str, input: Vec<u8>) -> Self {
        Case {
            name,
            input,
            tol: Tol::Exact,
            gs: true,
            text: None,
            pdftext: true,
            tounicode: true,
            source: SANS,
            notdef: &[],
            empty: &[],
        }
    }
}

fn judge(name: &str, side: &str, tol: Tol, rows: &[(u32, u64, u64, u64)]) {
    for &(dpi, n, far, ink) in rows {
        match tol {
            Tol::Exact => assert_eq!(n, 0, "{name}: {side} {dpi} dpi"),
            Tol::Chain => assert_eq!(far, 0, "{name}: {side} {dpi} dpi, дальних"),
            Tol::Hmtx => assert!(
                n as f64 <= 0.3 * ink as f64,
                "{name}: {side} {dpi} dpi, разных {n} при краске {ink}"
            ),
        }
    }
}

/// Проверки (а)–(е) случая; выход и отчёт.
fn check(case: &Case<'_>, order: &ifpdf_font::embed::Embed) -> (Vec<u8>, Report) {
    let (output, report) = embed(&case.input, order);
    assert!(
        !report.embedded.is_empty(),
        "{}: ничего не встроено",
        case.name
    );
    // (а)
    judge(
        case.name,
        "(а)",
        case.tol,
        &engine_diff(&case.input, &output),
    );
    if case.tol == Tol::Hmtx {
        let limits = Limits {
            keep_hmtx: true,
            ..Limits::default()
        };
        let (kept, _) = embed_with(&case.input, order, &limits);
        judge(
            case.name,
            "(а) hmtx исходный",
            Tol::Exact,
            &engine_diff(&case.input, &kept),
        );
    }
    // (г) через info движка.
    let doc = open(&output);
    let info = ifpdf_info::info(&doc, &ifpdf_info::Limits::default()).expect("info");
    for e in &report.embedded {
        let id = format!("{} 0", e.font.num);
        let font = info
            .data
            .fonts
            .iter()
            .find(|f| f.object.as_deref() == Some(id.as_str()))
            .expect("шрифт в info");
        assert!(
            font.embedded && font.subset,
            "{}: (г) info {font:?}",
            case.name
        );
    }
    if !external_ready(case.name) {
        return (output, report);
    }
    // (б)
    if case.gs {
        judge(
            case.name,
            "(б)",
            case.tol,
            &gs_diff(case.name, &case.input, &output),
        );
    }
    // (в)
    let text_out = pdftotext(case.name, "out", &output);
    match &case.text {
        _ if !case.pdftext => {}
        Some(expected) => assert_eq!(&text_out, expected, "{}: (в)", case.name),
        None => assert_eq!(
            text_out,
            pdftotext(case.name, "in", &case.input),
            "{}: (в)",
            case.name
        ),
    }
    // (г) через pdffonts.
    let bases: Vec<String> = report
        .embedded
        .iter()
        .map(|e| base_font(&output, e.font.num))
        .collect();
    let rows = pdffonts(case.name, &output);
    for base in &bases {
        assert!(
            rows.iter().any(|r| &r.0 == base),
            "{}: (г) нет {base} в pdffonts {rows:?}",
            case.name
        );
    }
    let uni = if case.tounicode { "yes" } else { "no" };
    for row in rows.into_iter().filter(|r| bases.contains(&r.0)) {
        assert_eq!(row.2, "yes", "{}: (г) {row:?}", case.name);
        assert_eq!(row.3, "yes", "{}: (г) {row:?}", case.name);
        assert_eq!(row.4, uni, "{}: (г) {row:?}", case.name);
        assert!(row.1 == "TrueType", "{}: (г) {row:?}", case.name);
    }
    // (д)
    let mut args = check_args(&report, case.source);
    for e in &report.embedded {
        if !case.notdef.is_empty() {
            let codes: Vec<String> = case.notdef.iter().map(u8::to_string).collect();
            args.push(format!("--notdef={}:{}", e.font.num, codes.join(",")));
        }
        if !case.empty.is_empty() {
            let codes: Vec<String> = case.empty.iter().map(u8::to_string).collect();
            args.push(format!("--empty={}:{}", e.font.num, codes.join(",")));
        }
    }
    let (ok, text) = check_py(case.name, &output, &args);
    assert!(ok, "{}: (д)\n{text}", case.name);
    // (е)
    if let Some(xml) = verapdf(case.name, &output) {
        for e in &report.embedded {
            let base = base_font(&output, e.font.num);
            let mut failed = vera_font_failures(&xml, &base);
            if report.notdef.iter().any(|(id, _)| *id == e.font) {
                failed.retain(|r| {
                    !matches!(r.as_str(), "6.2.11.4.1-2" | "6.2.11.5-1" | "6.2.11.8-1")
                });
            }
            assert!(failed.is_empty(), "{}: (е) {failed:?}", case.name);
        }
    }
    (output, report)
}

fn desc(name: &str, flags: u32, extra: &str) -> String {
    format!(
        "<< /Type /FontDescriptor /FontName /{name} /Flags {flags} /FontBBox [-200 -300 1200 1000] \
         /ItalicAngle 0 /Ascent 900 /Descent -250 /CapHeight 700 /StemV 80{extra} >>"
    )
}

fn widths(first: u32, last: u32, w: &str) -> String {
    let list: Vec<&str> = (first..=last).map(|_| w).collect();
    format!(
        "/FirstChar {first} /LastChar {last} /Widths [{}]",
        list.join(" ")
    )
}

fn b14() -> Vec<u8> {
    pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &[],
        &lines(HAMBURG),
    )
}

#[test]
fn b14_standard_14() {
    let (output, report) = check(&Case::new("b14", b14()), &all(Unavailable::Fail));
    assert_eq!(report.embedded[0].class, Class::Named);
    assert!(!report.embedded[0].symbolic);
    // Повторный `run` на выходе — ничего не меняет.
    let (again, second) = embed(&output, &all(Unavailable::Fail));
    assert!(second.embedded.is_empty() && second.kept.is_empty());
    assert_eq!(again, output);
}

/// Код без глифа подстановки (нет имени, нет в (3,1)) — пустой глиф, не GID 0; (в) у кода без
/// имени не судится: poppler угадывает знак входа сам.
#[test]
fn code_without_glyph_is_empty() {
    let case = Case {
        empty: &[1],
        pdftext: false,
        ..Case::new(
            "nocode",
            pdf(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
                &[],
                &lines("(Ham\\001burg) Tj"),
            ),
        )
    };
    let (_, report) = check(&case, &all(Unavailable::Fail));
    assert_eq!(report.empty, vec![(ObjId::new(5, 0), vec![1])]);
}

#[test]
fn b14w_hmtx_by_widths() {
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman {} /Encoding /WinAnsiEncoding \
         /FontDescriptor 6 0 R >>",
        widths(32, 255, "400")
    );
    let case = Case {
        tol: Tol::Hmtx,
        source: SERIF,
        ..Case::new(
            "b14w",
            pdf(&font, &[desc("Times-Roman", 34, "")], &lines(HAMBURG)),
        )
    };
    check(&case, &all(Unavailable::Fail));
}

#[test]
fn tt_arial_widths_400() {
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Arial {} /Encoding /WinAnsiEncoding \
         /FontDescriptor 6 0 R >>",
        widths(32, 255, "400")
    );
    let case = Case {
        tol: Tol::Hmtx,
        ..Case::new("tt", pdf(&font, &[desc("Arial", 32, "")], &lines(HAMBURG)))
    };
    check(&case, &all(Unavailable::Fail));
}

#[test]
fn diff_cyrillic_by_names() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /FooSans /FontDescriptor 6 0 R \
                /Encoding << /BaseEncoding /WinAnsiEncoding \
                /Differences [65 /afii10017 /afii10018 /afii10019] >> >>";
    let case = Case {
        gs: false,
        ..Case::new(
            "diff",
            pdf(font, &[desc("FooSans", 32, "")], &lines("(ABCabc) Tj")),
        )
    };
    let (_, report) = check(&case, &all(Unavailable::Fail));
    assert_eq!(report.embedded[0].class, Class::Flags);
}

#[test]
fn flagsw_wide_widths_embed() {
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /FooSans {} /FontDescriptor 6 0 R >>",
        widths(32, 255, "1000")
    );
    let case = Case {
        tol: Tol::Hmtx,
        ..Case::new(
            "flagsw",
            pdf(&font, &[desc("FooSans", 32, "")], &lines(HAMBURG)),
        )
    };
    check(&case, &all(Unavailable::Fail));
}

#[test]
fn fit_and_symbol_are_unavailable() {
    let flags = pdf(
        &format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /FooSans {} /FontDescriptor 6 0 R >>",
            widths(32, 255, "400")
        ),
        &[desc("FooSans", 32, "")],
        &lines(HAMBURG),
    );
    let ttflags = pdf(
        &format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Georgia {} /FontDescriptor 6 0 R >>",
            widths(32, 255, "400")
        ),
        &[desc("Georgia", 34, "")],
        &lines(HAMBURG),
    );
    let sym = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Symbol >>",
        &[],
        &lines("(abc) Tj"),
    );
    for (name, input, reason) in [
        ("flags", flags, Reason::Fit),
        ("ttflags", ttflags, Reason::Fit),
        ("sym", sym, Reason::Symbol),
    ] {
        let (output, report) = embed(&input, &all(Unavailable::Keep));
        assert!(report.embedded.is_empty(), "{name}");
        assert_eq!(report.kept.len(), 1, "{name}");
        assert_eq!(report.kept[0].reason, reason, "{name}");
        assert_eq!(output, save(&open(&input)), "{name}: документ прежний");
        let mut doc = open(&input);
        let error = run(&mut doc, &all(Unavailable::Fail), &Limits::default()).unwrap_err();
        assert_eq!(error.code, UNAVAILABLE, "{name}");
        assert_eq!(
            save(&doc),
            save(&open(&input)),
            "{name}: ошибка — документ прежний"
        );
    }
}

#[test]
fn chain_shift_tc_tw() {
    let input = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &[],
        &lines_with(
            "0.37 Tc 1.13 Tw",
            "[(The quick brown) -37.5 (fox jumps over) 120] TJ",
        ),
    );
    let case = Case {
        tol: Tol::Chain,
        ..Case::new("b14tc", input)
    };
    check(&case, &all(Unavailable::Fail));
}

/// Коды показа `(abg l)` и 0xE1, 0xA8, прочитанные как Latin-1 (класс «символьный без
/// `/Encoding`», (в)).
const SYMBOL_SHOW: &str = "(abg l\\341\\250) Tj";

fn latin1_text() -> String {
    let line = "abg l\u{e1}\u{a8}\n\n";
    format!("{}\x0c", line.repeat(4))
}

#[test]
fn symbolmt_latin_without_tounicode() {
    let input = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /SymbolMT /FontDescriptor 6 0 R >>",
        &[desc("SymbolMT", 4, "")],
        &lines(SYMBOL_SHOW),
    );
    // (б) не судится: gs рисует вход `SymbolMT` своим Symbol (греческим), выход — латиницей.
    let case = Case {
        text: Some(latin1_text()),
        gs: false,
        tounicode: false,
        ..Case::new("symbolmt", input)
    };
    let (output, report) = check(&case, &all(Unavailable::Fail));
    assert!(report.embedded[0].symbolic);
    assert!(!String::from_utf8_lossy(&output).contains("/ToUnicode"));
}

/// Коды, которые (1,0) LiberationSans-Regular ведёт на GID 0 (`measurements.md` §4).
const WINGDINGS_NOTDEF: [u8; 29] = [
    1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
    30, 31, 127, 240,
];

#[test]
fn wingdings_symbolic_truetype() {
    let input = pdf(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Wingdings /FontDescriptor 6 0 R >>",
        &[desc("Wingdings", 4, "")],
        &lines(SYMBOL_SHOW),
    );
    let case = Case {
        notdef: &WINGDINGS_NOTDEF,
        tounicode: false,
        ..Case::new("wingdings", input)
    };
    let (_, report) = check(&case, &all(Unavailable::Fail));
    assert!(report.embedded[0].symbolic);
    assert!(report.notdef.is_empty());
}

#[test]
fn visible_notdef_reported() {
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Wingdings {} /FontDescriptor 6 0 R >>",
        widths(0, 255, "1000")
    );
    let input = pdf(&font, &[desc("Wingdings", 4, "")], &lines("(ab\\177c) Tj"));
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    // (а) — до отчёта: код 127 рисуется видимым `.notdef`, как во входе.
    judge("notdef", "(а) hmtx исходный", Tol::Exact, &{
        let (kept, _) = embed_with(
            &input,
            &all(Unavailable::Fail),
            &Limits {
                keep_hmtx: true,
                ..Limits::default()
            },
        );
        engine_diff(&input, &kept)
    });
    judge("notdef", "(а)", Tol::Hmtx, &engine_diff(&input, &output));
    assert_eq!(report.notdef, vec![(ObjId::new(5, 0), vec![127])]);
    if external_ready("notdef") {
        let mut args = check_args(&report, SANS);
        let codes: Vec<String> = WINGDINGS_NOTDEF.iter().map(u8::to_string).collect();
        args.push(format!("--notdef=5:{}", codes.join(",")));
        let (ok, text) = check_py("notdef", &output, &args);
        assert!(ok, "(д)\n{text}");
        // (е): нарушения из входа (`.notdef`) — исключения.
        if let Some(xml) = verapdf("notdef", &output) {
            let mut failed = vera_font_failures(&xml, &base_font(&output, 5));
            failed.retain(|r| !matches!(r.as_str(), "6.2.11.4.1-2" | "6.2.11.5-1" | "6.2.11.8-1"));
            assert!(failed.is_empty(), "notdef: (е) {failed:?}");
        }
    }
}

#[test]
fn width_conflict_copies_glyph() {
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 65 /LastChar 200 \
         /Widths [667 {} 400] /Encoding << /Differences [200 /A] >> >>",
        vec!["0"; 134].join(" ")
    );
    let case = Case {
        tol: Tol::Hmtx,
        ..Case::new("conflict", pdf(&font, &[], &lines("(A\\310A) Tj")))
    };
    // Код 200 — копия глифа кода 65 (Т4): те же байты `glyf`, другой `hmtx`. До (а): допуск
    // «`hmtx` изменён» мог бы спрятать копию похожего глифа.
    let (output, _) = embed(&case.input, &all(Unavailable::Fail));
    let font = program(&output, 5);
    let (a, copy) = (gid_of(&font, 0xF000 + 65), gid_of(&font, 0xF000 + 200));
    assert!(a != 0 && copy != 0 && a != copy, "GID {a}, {copy}");
    assert_eq!(glyf_of(&font, a), glyf_of(&font, copy), "glyf копии");
    assert!(!glyf_of(&font, a).is_empty());
    assert_ne!(advance_of(&font, a), advance_of(&font, copy), "hmtx копии");
    check(&case, &all(Unavailable::Fail));
}

#[test]
fn composite_use_my_metrics() {
    let mut list = vec!["556"; 224];
    list[0xE9 - 32] = "600";
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 32 /LastChar 255 \
         /Widths [{}] /Encoding /WinAnsiEncoding >>",
        list.join(" ")
    );
    let case = Case {
        tol: Tol::Hmtx,
        ..Case::new(
            "eacute",
            pdf(&font, &[], &lines("(e\\351e\\351 \\351\\351ee) Tj")),
        )
    };
    check(&case, &all(Unavailable::Fail));
}

#[test]
fn missing_width_and_widths_not_array() {
    let missing = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 72 /LastChar 72 \
         /Widths [722] /FontDescriptor 6 0 R >>",
        &[desc("Helvetica", 32, " /MissingWidth 500")],
        &lines(HAMBURG),
    );
    let case = Case {
        tol: Tol::Hmtx,
        ..Case::new("missing", missing)
    };
    check(&case, &all(Unavailable::Fail));
    let broken = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 32 /LastChar 255 \
         /Widths 400 >>",
        &[],
        &lines(HAMBURG),
    );
    let (output, _) = check(&Case::new("notarray", broken), &all(Unavailable::Fail));
    assert!(String::from_utf8_lossy(&output).contains("/FirstChar 0"));
}

#[test]
fn descriptor_keys_added() {
    let input = pdf(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FontDescriptor 6 0 R >>",
        &[
            "<< /Type /FontDescriptor /FontName /Arial /Flags 32 /FontBBox [0 0 1000 1000] \
           /ItalicAngle 0 /Ascent 900 /Descent -200 >>"
                .to_string(),
        ],
        &lines(HAMBURG),
    );
    let (output, _) = check(&Case::new("desckeys", input), &all(Unavailable::Fail));
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("/StemV") && text.contains("/CapHeight"));
}

/// `/FontFile` и `/FontFile3` дескриптора не потоки (шрифт невстроенный) — сняты, программа
/// одна, `FontFile2` (ISO 32000-2 §9.8.1); объекты снятых ссылок — недостижимые (Т14).
#[test]
fn font_file_keys_removed() {
    let input = pdf(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FontDescriptor 6 0 R >>",
        &[
            desc("Arial", 32, " /FontFile 7 0 R /FontFile3 8 0 R"),
            "<< /Length1 0 >>".to_string(),
            "<< /Subtype /Type1C >>".to_string(),
        ],
        &lines(HAMBURG),
    );
    let (output, report) = check(
        &Case::new("fontfile", input.clone()),
        &all(Unavailable::Fail),
    );
    let doc = open(&output);
    let fd = doc
        .value(ObjId::new(6, 0))
        .expect("дескриптор")
        .expect("есть дескриптор");
    let fd = fd.dict().expect("словарь");
    assert!(fd.contains_key(b"FontFile2"));
    assert!(!fd.contains_key(b"FontFile") && !fd.contains_key(b"FontFile3"));
    assert_eq!(report.unreachable, 2);
    untouched(&input, &output, &[5, 6]);
}

/// `/Flags` дескриптора ссылкой и дробью — значение по ссылке, целая часть; Symbolic есть,
/// Nonsymbolic нет, прочие биты как были (Т1): 262176 (ForceBold, Nonsymbolic) → 262148.
#[test]
fn flags_by_reference_and_real() {
    let font = "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FontDescriptor 6 0 R >>";
    let by_ref = pdf(
        font,
        &[
            desc("Arial", 0, "").replace("/Flags 0", "/Flags 7 0 R"),
            "262176".to_string(),
        ],
        &lines(HAMBURG),
    );
    let real = pdf(
        font,
        &[desc("Arial", 0, "").replace("/Flags 0", "/Flags 262176.9")],
        &lines(HAMBURG),
    );
    for (name, input, unreachable) in [("flagsref", by_ref, 1), ("flagsreal", real, 0)] {
        let (output, report) = check(&Case::new(name, input), &all(Unavailable::Fail));
        let doc = open(&output);
        let fd = doc
            .value(ObjId::new(6, 0))
            .expect("дескриптор")
            .expect("есть дескриптор");
        let flags = fd.dict().and_then(|d| d.get(b"Flags")).cloned();
        assert_eq!(flags, Some(ifpdf_model::Object::Int(262148)), "{name}");
        assert_eq!(report.unreachable, unreachable, "{name}");
    }
}

#[test]
fn shared_descriptors() {
    // Две цели с разными кодировками и общим дескриптором — копии.
    let input = pdf_with(
        &[
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding \
              /FontDescriptor 7 0 R >>"
                .to_string(),
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /MacRomanEncoding \
              /FontDescriptor 7 0 R >>"
                .to_string(),
        ],
        &[desc("Arial", 32, "")],
        "BT /F1 24 Tf 10 200 Td (Hamburg\\200) Tj ET BT /F2 24 Tf 10 100 Td (Hamburg\\200) Tj ET",
        "",
        "",
    );
    let (output, report) = check(
        &Case::new("shared2", input.clone()),
        &all(Unavailable::Fail),
    );
    assert_eq!(report.embedded.len(), 2);
    assert_eq!(report.programs, 2);
    untouched(&input, &output, &[5, 6]);
    // Цель Arial и Helvetica в `never` с общим дескриптором: Helvetica и дескриптор — прежние.
    let input = pdf_with(
        &[
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FontDescriptor 7 0 R >>"
                .to_string(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FontDescriptor 7 0 R >>"
                .to_string(),
        ],
        &[desc("Arial", 32, "")],
        "BT /F1 24 Tf 10 200 Td (Hamburg) Tj ET BT /F2 24 Tf 10 100 Td (Hamburg) Tj ET",
        "",
        "",
    );
    let (output, report) = check(&Case::new("sharednever", input.clone()), &gs_mode());
    assert_eq!(report.embedded.len(), 1);
    assert_eq!(report.kept[0].reason, Reason::Never);
    untouched(&input, &output, &[5]);
}

#[test]
fn two_dicts_one_program() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string();
    let input = pdf_with(
        &[font.clone(), font],
        &[],
        "BT /F1 24 Tf 10 200 Td (Ham) Tj ET BT /F2 24 Tf 10 100 Td (burg) Tj ET",
        "",
        "",
    );
    let (output, report) = check(&Case::new("oneprog", input), &all(Unavailable::Fail));
    assert_eq!((report.embedded.len(), report.programs), (2, 1));
    assert_eq!(report.embedded[0].program, report.embedded[1].program);
    assert_eq!(base_font(&output, 5), base_font(&output, 6));
}

/// Предел `bytes` считает программы после слияния (Т16): 30 одинаковых словарей при пределе в
/// две программы — одна программа, не отказ (ревью диффа П1, С1).
#[test]
fn identical_dicts_count_once() {
    let font = "<< /Type /Font /Subtype /TrueType /BaseFont /Arial >>".to_string();
    let (_, one) = embed(
        &pdf_with(
            std::slice::from_ref(&font),
            &[],
            "BT /F1 24 Tf 10 100 Td (Ham) Tj ET",
            "",
            "",
        ),
        &all(Unavailable::Fail),
    );
    let size = one.embedded[0].bytes as u64;
    let fonts = vec![font; 30];
    let content: String = (0..30)
        .map(|i| format!("BT /F{} 9 Tf 10 {} Td (Ham) Tj ET ", i + 1, 5 + 9 * i))
        .collect();
    let input = pdf_with(&fonts, &[], &content, "", "");
    let limits = Limits {
        bytes: 2 * size,
        ..Limits::default()
    };
    let (_, report) = embed_with(&input, &all(Unavailable::Fail), &limits);
    assert_eq!((report.embedded.len(), report.programs), (30, 1));
    assert!(report.embedded.iter().all(|e| e.bytes as u64 == size));
}

#[test]
fn tag_collision_repeats_hash() {
    let (output, _) = embed(&b14(), &all(Unavailable::Fail));
    let ours = base_font(&output, 5);
    let tag = &ours[..6];
    // Тот же вход и шрифт с нашим тегом в ресурсах (не рисуется).
    let input = pdf_with(
        &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string()],
        &[format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /{tag}+LiberationSans >>"
        )],
        &lines(HAMBURG),
        "",
        "/ExtGState << /G 6 0 R >>",
    );
    let (output, _) = embed(&input, &all(Unavailable::Fail));
    assert_ne!(&base_font(&output, 5)[..6], tag);
}

#[test]
fn direct_never_acroform_hidden() {
    let direct = pdf_with(
        &[],
        &[],
        "BT /F9 24 Tf 10 100 Td (Ham) Tj ET",
        "",
        "/Font << /F9 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
    );
    let (_, report) = embed(&direct, &all(Unavailable::Keep));
    assert_eq!(report.kept.len(), 1);
    assert_eq!(report.kept[0].reason, Reason::Direct);
    let (_, report) = embed(&b14(), &gs_mode());
    assert!(report.embedded.is_empty() && report.kept[0].reason == Reason::Never);
    let acro = pdf_with(
        &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string()],
        &[],
        &lines(HAMBURG),
        "/AcroForm << /Fields [] /DR << /Font << /Helv 5 0 R >> >> >> ",
        "",
    );
    let (_, report) = embed(&acro, &all(Unavailable::Fail));
    assert_eq!(report.acroform, vec![ObjId::new(5, 0)]);
    let hidden = pdf_with(
        &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string()],
        &["<< /Type /OCG /Name (L) >>".to_string()],
        "/OC /L BDC BT /F1 24 Tf 10 100 Td (Ham) Tj ET EMC",
        "/OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >> ",
        "/Properties << /L 6 0 R >>",
    );
    let (_, report) = embed(&hidden, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1);
}

#[test]
fn unreachable_encoding_counted() {
    let input = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding 6 0 R >>",
        &[
            "<< /Type /Encoding /Differences 7 0 R >>".to_string(),
            "[65 /B]".to_string(),
        ],
        &lines(HAMBURG),
    );
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.unreachable, 2);
    untouched(&input, &output, &[5]);
}

/// Восемь шрифтов (у четырёх — свой `/Differences`).
fn eight() -> Vec<u8> {
    let fonts: Vec<String> = (0..8)
        .map(|i| match i % 4 {
            0 => "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
            1 => format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman \
                 /Encoding << /Differences [65 /{}] >> >>",
                ["B", "C"][i / 4]
            ),
            2 => "<< /Type /Font /Subtype /TrueType /BaseFont /Arial,Bold >>".to_string(),
            _ => format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Courier \
                 /Encoding << /Differences [66 /{}] >> >>",
                ["X", "Y"][i / 4]
            ),
        })
        .collect();
    let content: String = (0..8)
        .map(|i| format!("BT /F{} 12 Tf 10 {} Td (ABC) Tj ET ", i + 1, 20 + 30 * i))
        .collect();
    pdf_with(&fonts, &[], &content, "", "")
}

#[test]
fn determinism_two_processes() {
    if let Some(path) = std::env::var_os("S158_DETERMINISM_OUT") {
        let (output, _) = embed(&eight(), &all(Unavailable::Fail));
        std::fs::write(path, output).expect("запись");
        return;
    }
    let dir = temp_dir("determinism");
    let mut outs = Vec::new();
    for k in 0..2 {
        let path = dir.join(format!("out{k}.pdf"));
        let status = std::process::Command::new(std::env::current_exe().expect("тест"))
            .args(["--exact", "determinism_two_processes", "--nocapture"])
            .env("S158_DETERMINISM_OUT", &path)
            .status()
            .expect("процесс");
        assert!(status.success());
        outs.push(std::fs::read(&path).expect("выход"));
    }
    assert_eq!(outs[0], outs[1]);
    let (_, report) = embed(&eight(), &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 8);
}

/// Пустая `PDFE_VERAPDF` — нет veraPDF: (е) пропускается со строкой, не паника (ревью диффа П1,
/// Ср1). Переменная задаётся дочернему процессу теста.
#[test]
fn empty_verapdf_skips() {
    if std::env::var_os("S158_VERA_CHILD").is_some() {
        assert!(verapdf("empty_verapdf_skips", b"%PDF-1.7\n").is_none());
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().expect("тест"))
        .args(["--exact", "empty_verapdf_skips", "--nocapture"])
        .env("PDFE_VERAPDF", "")
        .env("S158_VERA_CHILD", "1")
        .output()
        .expect("процесс");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains("empty_verapdf_skips: пропуск — нет PDFE_VERAPDF"),
        "{err}"
    );
}

/// Словарь шрифта — поток (рендер читает словарь потока): правка словаря невозможна — отказ
/// `transform.embed_pdf`, документ прежний, а не программа без словаря (ревью диффа П1, М6).
#[test]
fn stream_font_is_error() {
    let input = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Length 0 >>\nstream\n\nendstream",
        &[],
        &lines(HAMBURG),
    );
    let mut doc = open(&input);
    let error = run(&mut doc, &all(Unavailable::Keep), &Limits::default()).unwrap_err();
    assert_eq!(error.code, ifpdf_font::embed::PDF);
    assert_eq!(error.fonts, vec![ObjId::new(5, 0)]);
    assert_eq!(save(&doc), save(&open(&input)), "документ прежний");
}

#[test]
fn bombs() {
    // Словарь без /BaseFont — подстановка по флагам или отказ, не паника.
    let input = pdf("<< /Type /Font /Subtype /Type1 >>", &[], &lines(HAMBURG));
    let mut doc = open(&input);
    let _ = run(&mut doc, &all(Unavailable::Keep), &Limits::default());
    // FirstChar 0, LastChar 2^31.
    let input = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 0 /LastChar 2147483648 \
         /Widths [500] >>",
        &[],
        &lines(HAMBURG),
    );
    let mut doc = open(&input);
    let _ = run(&mut doc, &all(Unavailable::Keep), &Limits::default());
    // 10 000 словарей с разными /Differences — предел байт новых программ.
    let names = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J"];
    let fonts: Vec<String> = (0..10_000)
        .map(|i| {
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
                 /Encoding << /Differences [65 /{} /{} /{} /{}] >> >>",
                names[i % 10],
                names[i / 10 % 10],
                names[i / 100 % 10],
                names[i / 1000]
            )
        })
        .collect();
    let content: String = (0..10_000)
        .map(|i| format!("BT /F{} 6 Tf 10 {} Td (ABCD) Tj ET ", i + 1, i % 250))
        .collect();
    let input = pdf_with(&fonts, &[], &content, "", "");
    let mut doc = open(&input);
    let limits = Limits {
        bytes: 1 << 20,
        ..Limits::default()
    };
    let error = run(&mut doc, &all(Unavailable::Keep), &limits).unwrap_err();
    assert_eq!(error.code, ifpdf_font::embed::LIMIT);
    let unique: BTreeSet<&str> = fonts.iter().map(String::as_str).collect();
    assert_eq!(unique.len(), 10_000);
    // Один шрифт на 10 000 страницах: одна программа, время — линейно (не больше 30 × время
    // 1 000 страниц: квадратичный рост дал бы 100 ×).
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let mut took = Vec::new();
    for n in [1_000, 10_000] {
        let mut doc = open(&pages(n, font, "BT /F1 24 Tf 10 100 Td (Ham) Tj ET"));
        let start = std::time::Instant::now();
        let report = run(&mut doc, &all(Unavailable::Fail), &Limits::default()).expect("run");
        took.push(start.elapsed().as_secs_f64());
        assert_eq!((report.embedded.len(), report.programs), (1, 1));
    }
    assert!(took[1] <= 30.0 * took[0] + 0.5, "время {took:?}");
}
