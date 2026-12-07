//! Свои семейства синтетики текста (бриф S1-18, A5): П, Р, Ш, К, О, Т, Н. Зёрна и число
//! случаев — здесь, коммитом до первой сверки с gs; смена генератора — строкой
//! `result.md`. Зерно П даёт ревьюер диффа ([`SEED_P`]).
#![allow(dead_code)]

use std::sync::Arc;

use crate::build::{
    FontDef, Page, Program, cid_cff_fm, cmap30_high, fixture, fmt, is_outline, liberation, ls,
    pdf_string, post3, stream,
};
use crate::cases::{
    CID_NOTDEF, CLIP_NO_GLYPHS, Case, Expect, GS_ONLY, ILYA, LATER, MAC_OS_ROMAN, OC_HIDDEN,
    T1_BUILTIN, T1_NOTDEF, T3_NO_PROC, T3_WIDTH, TEXT_STROKE, TR3_ADVANCE, TT_ENCODING, advance,
    case, cid2, codes, line, ls_font, one_code, round6, tj, tt_with,
};
use crate::common::Lcg;

/// Зерно семейства П: ревьюер диффа заменяет его своим (бриф A5).
pub const SEED_P: u64 = 0x5118_0050;
/// Случаев П: 35 случайных и 5 у порога округления начала §3.
pub const COUNT_P: usize = 35;

/// Families without 600 dpi (S1-81-P6, audit A): their code paths read no scale beyond the
/// matrix above 300 dpi. 600 dpi stays for family Т (the glyph-cache cut-off,
/// `ifpdf-font/src/scale.rs` `would_cache`), §19 (Type 3 among them) and Р.
pub const NO_600: [&str; 7] = ["П", "К", "Н", "О", "Ш", "S1", "Сим"];

/// Family of a case: its name up to the first `-` (`§19-70` — §19, `S1-41-fit-sans` — S1).
pub fn family(name: &str) -> &str {
    name.split('-').next().unwrap_or(name)
}

/// Whether `text.tsv` has rows of case `name` at `dpi` (S1-81-P6, audit A): no 600 dpi in the
/// families of [`NO_600`]; 300 dpi stays everywhere (sub-pixel advance).
pub fn at_resolution(name: &str, dpi: u32) -> bool {
    !(dpi == 600 && NO_600.contains(&family(name)))
}

/// Все семейства.
pub fn all() -> Vec<Case> {
    let mut v = Vec::new();
    v.extend(p());
    v.extend(r());
    v.extend(sh());
    v.extend(k());
    v.extend(o());
    v.extend(o_stroke());
    v.extend(t());
    v.extend(n());
    v.extend(sym());
    v
}

/// Ключи LS сверх программы: `/Encoding`, `/FirstChar`, `/LastChar`, `/Widths`.
fn ls_keys() -> String {
    let FontDef::Simple { keys, .. } = ls_font() else {
        unreachable!()
    };
    keys
}

// ---------- П: положение ----------

fn p() -> Vec<Case> {
    let mut v = Vec::new();
    let mut rng = Lcg(SEED_P);
    let texts = ["Ham burg", "fo ns tiv", "gyp Wq"];
    for k in 0..COUNT_P {
        let size = rng.grid(6.0, 24.0);
        let (x, y) = (rng.grid(5.0, 45.0), rng.grid(20.0, 80.0));
        let matrix = match rng.below(6) {
            0 => format!("1 0 0 1 {x} {y} Tm"),
            1 => {
                let (s, c) = (rng.unit() * std::f64::consts::TAU).sin_cos();
                format!(
                    "{} {} {} {} {x} {y} Tm",
                    fmt(round6(c)),
                    fmt(round6(s)),
                    fmt(round6(-s)),
                    fmt(round6(c))
                )
            }
            2 => format!("-1 0 0 1 {} {y} Tm", rng.grid(55.0, 95.0)),
            3 => format!("1 0 0 -1 {x} {} Tm", rng.grid(20.0, 60.0)),
            4 => format!("1 0 {} 1 {x} {y} Tm", rng.decimal(-0.6, 0.6)),
            _ => format!(
                "{} 0 0 {} {x} {y} Tm",
                rng.decimal(0.4, 1.8),
                rng.decimal(0.4, 1.8)
            ),
        };
        let mut params = Vec::new();
        if rng.below(2) == 0 {
            params.push(format!("{} Tc", rng.decimal(-0.5, 1.5)));
        }
        if rng.below(2) == 0 {
            params.push(format!("{} Tw", rng.decimal(-2.0, 6.0)));
        }
        if rng.below(2) == 0 {
            let tz = ["50", "75", "87.5", "130"][rng.below(4) as usize];
            params.push(format!("{tz} Tz"));
        }
        if rng.below(2) == 0 {
            params.push(format!("{} Ts", rng.decimal(-3.0, 3.0)));
        }
        params.push(format!("{} TL", rng.decimal(8.0, 20.0)));
        let text = texts[rng.below(3) as usize];
        let show = match rng.below(4) {
            0 => tj(text),
            1 => {
                let parts: Vec<String> = text
                    .split(' ')
                    .map(|w| {
                        format!(
                            "{} {}",
                            pdf_string(w.as_bytes()),
                            rng.below(601) as i64 - 300
                        )
                    })
                    .collect();
                format!("[{}] TJ", parts.join(" "))
            }
            2 => format!("{} {} '", tj("Ham"), pdf_string(text.as_bytes())),
            _ => format!(
                "{} {} {} \"",
                rng.decimal(-1.0, 4.0),
                rng.decimal(-0.3, 1.0),
                pdf_string(text.as_bytes())
            ),
        };
        let page = Page::new(
            100.0,
            100.0,
            vec![ls_font()],
            format!("BT /F0 {size} Tf {} {matrix} {show} ET", params.join(" ")),
        );
        v.push(case(format!("П-{k}"), &page, &[], Expect::Match));
    }
    // У порога округления §3 при 72 dpi: половина пикселя на отрицательной оси —
    // (c + 128) >> 8 и округление к ближайшему (от нуля) расходятся.
    let edge: [(&str, &str); 5] = [
        ("p-edge-x", "BT /F0 24 Tf -3.5 50 Td (H) Tj ET"),
        ("p-edge-y", "BT /F0 24 Tf 10 100.5 Td (gjpq) Tj ET"),
        ("p-edge-x0", "BT /F0 24 Tf -0.5 50 Td (Hm) Tj ET"),
        (
            "p-edge-rot",
            "BT /F0 24 Tf -1 0 0 -1 50 100.5 Tm (Wo) Tj ET",
        ),
        ("p-edge-90", "BT /F0 24 Tf 0 -1 1 0 -2.5 90 Tm (Hm) Tj ET"),
    ];
    for (name, content) in edge {
        let page = Page::new(100.0, 100.0, vec![ls_font()], content);
        v.push(case(format!("П-{name}"), &page, &[], Expect::Match));
    }
    // Шаг 6 (сдвиг края на корпусе): у пробела с `Tc` и `Tw` сумма w + Tw/fs — в `f64`,
    // без округления до `f32` (§10.2 п. 2–3, замер `method/advance.py`). Округление суммы
    // до `f32` сдвигает начало «l» на пиксель: первый — с 13-го глифа при 600 dpi и с 15-го
    // при 300 (9 pt), с 16-го при 600 и с 23-го при 300 (4 pt).
    let tw: [(&str, &str); 2] = [
        (
            "tw-double",
            "BT /F0 9 Tf 0.001 Tc 0.002 Tw 1 0 0 1 5 50 Tm (l l l l l l l l l l l l ) Tj ET",
        ),
        (
            "tw-double-4",
            "BT /F0 4 Tf -0.05 Tc 0.003 Tw 1 0 0 1 5 50 Tm (l l l l l l l l l l l l ) Tj ET",
        ),
    ];
    for (name, content) in tw {
        let page = Page::new(100.0, 100.0, vec![ls_font()], content);
        v.push(case(format!("П-{name}"), &page, &[], Expect::Match));
    }
    // Шаг 6 (корпус): у Type 1 и CFF ширина `/Widths` — f32(W·k)·FontMatrix,
    // k = 0,001/|FontMatrix·(1, 0)| (§13, замер `method/advance.py`). W 594 при кегле 10 и
    // 300 dpi: 594 × 0,001 × 10 × 300/72 × 256 = 6336 ровно; f32(W·0,001) даёт 6335, и
    // второй глиф с дробью начала 192/256 (x = 21,3 pt) уходит на пиксель влево.
    let keys = "/Encoding /WinAnsiEncoding /FirstChar 65 /LastChar 65 /Widths [594]";
    let programs = [
        ("k-t1", Program::type1(fixture("t1.pfb"))),
        (
            "k-cff",
            Program::file3("Type1C", fixture("cff-nomatrix.cff")),
        ),
    ];
    for (name, program) in programs {
        let font = FontDef::simple("Type1", "PdfeTest", keys, 32, Some(program));
        let page = Page::new(
            100.0,
            100.0,
            vec![font],
            "BT /F0 1 Tf 10 0 0 10 21.3 50 Tm (AAAAAAAA) Tj 10 0 0 10 1.3 20 Tm (AAAAAAAA) Tj ET",
        );
        v.push(case(format!("П-{name}"), &page, &[], Expect::Match));
    }
    // Шаг 6 (`research/25` §25): ширина `/W` у CIDFontType0 — назад через M⁻¹ (`f32`) и
    // вперёд матрицей символа M × S, M = f32(FD × верхний словарь). Опыт e19: W 275 при
    // `Tf` 1 и Tm 6 — правило простого шрифта (W/1000 через S) расходится с gs с 17-го
    // глифа при 300 dpi; две строки по 50 глифов. Варианты FontMatrix — пересборка
    // (`cid_cff_fm`): верхний / FD, как e19; в последнем — два FD с разной M (FDSelect).
    let codes = |cids: &[u16]| -> String {
        let one: String = cids.iter().map(|c| format!("{c:04X}")).collect();
        one.repeat(50 / cids.len())
    };
    let text = |cids: &[u16]| {
        let c = codes(cids);
        format!("BT /F0 1 Tf 6 0 0 6 2 25 Tm <{c}> Tj 6 0 0 6 2.3 8 Tm <{c}> Tj ET")
    };
    let diag = |k: f64| Some([k, 0.0, 0.0, k, 0.0, 0.0]);
    let fdarray = cid0(
        Program::file3("CIDFontType0C", fixture("cid-fdarray.cff")),
        "Identity-H",
        "/W [79 [275]]",
    );
    let page = Page::new(100.0, 40.0, vec![fdarray], text(&[79]));
    v.push(case("П-cid-w-275", &page, &[], Expect::Match));
    // Дробная W (ревью диффа шага 6, п. 2): вещественное число gs читает во `f32`
    // (`research/21` §1.1), W — как прочитано. При Tm 6,25 у W 275,4 сдвиг глифа при
    // 300 dpi — 1835/256 px, у W в `f64` — 1836/256 (так же при 150 и 600 dpi).
    let fdarray = cid0(
        Program::file3("CIDFontType0C", fixture("cid-fdarray.cff")),
        "Identity-H",
        "/W [79 [275.4]]",
    );
    let c = codes(&[79]);
    let page = Page::new(
        100.0,
        40.0,
        vec![fdarray],
        format!("BT /F0 1 Tf 6.25 0 0 6.25 2 25 Tm <{c}> Tj 6.25 0 0 6.25 2.3 8 Tm <{c}> Tj ET"),
    );
    v.push(case("П-cid-w-dec", &page, &[], Expect::Match));
    // Верхний словарь без FontMatrix при FontMatrix у FD (§25.2: FD × 1000, M = FD) —
    // `cid-fm-none-*` (ревью диффа шага 6, п. 1). Верхний [0,0007 …] с FD [1,3 …] — не
    // здесь: рендер глифа с FontMatrix FD не как gs (строка очереди, `measurements.md`,
    // «Шаг 6: ширина `/W` CIDFontType0»).
    type Matrix = Option<[f64; 6]>;
    let built: [(&str, Matrix, Vec<Matrix>); 4] = [
        ("cid-fm-1-001", diag(1.0), vec![diag(0.001)]),
        ("cid-fm-0005-none", diag(0.0005), vec![None]),
        ("cid-fm-0003-third", diag(0.003), vec![diag(1.0 / 3.0)]),
        ("cid-fm-none-001", None, vec![diag(0.001)]),
    ];
    for (name, top, fds) in built {
        let program = cid_cff_fm(60, top, &fds, &[(0, 0)]);
        let font = cid0(
            Program::file3("CIDFontType0C", program),
            "Identity-H",
            "/W [5 [275]]",
        );
        let page = Page::new(100.0, 40.0, vec![font], text(&[5]));
        v.push(case(format!("П-{name}"), &page, &[], Expect::Match));
    }
    let program = cid_cff_fm(
        60,
        diag(1.0),
        &[diag(0.001), diag(0.0005)],
        &[(0, 0), (30, 1)],
    );
    let font = cid0(
        Program::file3("CIDFontType0C", program),
        "Identity-H",
        "/W [5 [275] 50 [270]]",
    );
    let page = Page::new(100.0, 40.0, vec![font], text(&[5, 50]));
    v.push(case("П-cid-fm-two-fd", &page, &[], Expect::Match));
    // Два FD с FontMatrix без FontMatrix верхнего словаря: M = FD у каждого.
    let program = cid_cff_fm(60, None, &[diag(0.001), diag(0.0005)], &[(0, 0), (30, 1)]);
    let font = cid0(
        Program::file3("CIDFontType0C", program),
        "Identity-H",
        "/W [5 [275] 50 [270]]",
    );
    let page = Page::new(100.0, 40.0, vec![font], text(&[5, 50]));
    v.push(case("П-cid-fm-none-two-fd", &page, &[], Expect::Match));
    // FontMatrix у одного FD из двух без верхнего: FD без неё gs ведёт по причуде §25.2
    // (не замерено), FreeType — единичной — отказ «gs рисует, мы нет».
    let program = cid_cff_fm(60, None, &[diag(0.001), None], &[(0, 0), (30, 1)]);
    let font = cid0(
        Program::file3("CIDFontType0C", program),
        "Identity-H",
        "/W [5 [275] 50 [270]]",
    );
    let page = Page::new(100.0, 40.0, vec![font], text(&[5, 50]));
    v.push(case(
        "П-cid-fm-none-mixed",
        &page,
        &[],
        Expect::NotReady(GS_ONLY),
    ));
    v
}

// ---------- Р: порог ----------

/// Первый кегль на сетке 1/16 pt в (lo, hi], где глиф `ch` — контур при `dpi`.
fn threshold(ch: &str, dpi: u32) -> Option<u32> {
    let page = |n: u32| line(ls_font(), ch, f64::from(n) / 16.0, 5.0, 20.0);
    let (mut lo, mut hi) = (16u32, 2000 * 16);
    if !is_outline(&page(hi), dpi) || is_outline(&page(lo), dpi) {
        return None;
    }
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if is_outline(&page(mid), dpi) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Some(hi)
}

fn r() -> Vec<Case> {
    let mut v = Vec::new();
    let pairs: [(&str, u32); 10] = [
        ("W", 72),
        ("M", 150),
        ("@", 300),
        ("g", 600),
        ("O", 1200),
        ("a", 2400),
        ("e", 4800),
        ("i", 300),
        ("m", 600),
        ("B", 150),
    ];
    for (ch, dpi) in pairs {
        let n = threshold(ch, dpi).unwrap_or_else(|| panic!("порог «{ch}» при {dpi} dpi"));
        for (tag, m) in [("bitmap", n - 1), ("outline", n)] {
            let size = f64::from(m) / 16.0;
            let page = line(ls_font(), ch, size, 5.0, 20.0);
            v.push(case(
                format!("Р-{ch}-{dpi}-{tag}"),
                &page,
                &[dpi],
                Expect::Match,
            ));
        }
    }
    // Последний шаг 1/64 pt перед скачком ширины рамки через 64·j: gs уже рисует
    // контуром — множитель разрешения f32(1/f32(dpi/72)) (`research/25` §21.3; замер
    // `measurements.md`, «Порог §6.2 при ширине, кратной 64»).
    for (ch, dpi, size) in [
        ("M", 150, 229.6875),
        ("d", 300, 136.203125),
        ("W", 150, 196.5625),
    ] {
        let page = line(ls_font(), ch, size, 5.0, 20.0);
        v.push(case(
            format!("Р-шаг-{ch}-{dpi}"),
            &page,
            &[dpi],
            Expect::Match,
        ));
    }
    // Переполнение 16.16 (§4.2): у нас — `Later` (ifpdf-font, часть 1), gs — контур.
    let huge = [
        ("H", "BT /F0 40000 Tf -3150 -13150 Td (H) Tj ET"),
        ("O", "BT /F0 40000 Tf -1950 -14350 Td (O) Tj ET"),
    ];
    for (ch, content) in huge {
        let page = Page::new(100.0, 100.0, vec![ls_font()], content);
        v.push(case(
            format!("Р-16.16-{ch}"),
            &page,
            &[],
            Expect::NotReady(LATER),
        ));
    }
    v
}

// ---------- Ш: программы ----------

/// CIDFontType0 с программой `program`.
fn cid0(program: Program, encoding: &str, keys: &str) -> FontDef {
    FontDef::Type0 {
        encoding: format!("/{encoding}"),
        descendant: format!("/Subtype /CIDFontType0 {keys}"),
        program: Some(program),
    }
}

/// Простой TrueType из `data` с ширинами LS (программа без `hmtx` их не даёт).
fn tt_ls_widths(data: Arc<[u8]>) -> FontDef {
    FontDef::Simple {
        subtype: "TrueType",
        base: "PdfeTest".into(),
        keys: ls_keys(),
        flags: Some(32),
        program: Some(Program::truetype(data)),
    }
}

/// Простой шрифт `program` с WinAnsi и `/Widths` программы.
fn simple(subtype: &'static str, program: Program) -> FontDef {
    FontDef::simple(
        subtype,
        "PdfeTest",
        "/Encoding /WinAnsiEncoding",
        32,
        Some(program),
    )
    .with_widths(32, 255)
}

/// LS с записью таблицы `FFTM` (FreeType её не читает) за концом файла.
fn ls_record_past_end() -> Arc<[u8]> {
    let mut data = ls().to_vec();
    let tables = u16::from_be_bytes([data[4], data[5]]) as usize;
    let len = data.len() as u32;
    for i in 0..tables {
        let at = 12 + 16 * i;
        if &data[at..at + 4] == b"FFTM" {
            data[at + 8..at + 12].copy_from_slice(&(len + 4096).to_be_bytes());
        }
    }
    Arc::from(data)
}

/// «Hamburg» GID Liberation Sans.
const HAMBURG_GIDS: [u16; 7] = [43, 68, 80, 69, 88, 85, 74];

fn sh() -> Vec<Case> {
    let mut v = Vec::new();
    let show = |font: FontDef, size: &str, body: String| {
        Page::new(
            100.0,
            40.0,
            vec![font],
            format!("BT /F0 {size} Tf 5.3 12.6 Td {body} ET"),
        )
    };
    let simple_rows: Vec<(&str, FontDef, &str)> = vec![
        ("sans-7", FontDef::tt(fixture("pdfetest-sans.ttf")), "7"),
        ("sans-11", FontDef::tt(fixture("pdfetest-sans.ttf")), "11"),
        ("sans-19", FontDef::tt(fixture("pdfetest-sans.ttf")), "19"),
        ("f1-9", FontDef::tt(fixture("f1-nobytecode.ttf")), "9"),
        ("f1-15", FontDef::tt(fixture("f1-nobytecode.ttf")), "15"),
        ("f2-9", FontDef::tt(fixture("f2-prep7.ttf")), "9"),
        ("f2-15", FontDef::tt(fixture("f2-prep7.ttf")), "15"),
        ("f3-9", FontDef::tt(fixture("f3-prep8.ttf")), "9"),
        ("f3-15", FontDef::tt(fixture("f3-prep8.ttf")), "15"),
        (
            "e15-glyph-30",
            FontDef::tt(fixture("e15-glyph-0x28.ttf")),
            "30",
        ),
        (
            "e15-pop-30",
            FontDef::tt(fixture("e15-glyph-pop.ttf")),
            "30",
        ),
        (
            "e15-prep-13",
            FontDef::tt(fixture("e15-prep-0x28.ttf")),
            "13",
        ),
        ("tricky-12", FontDef::tt(fixture("tricky.ttf")), "12"),
        ("tricky-30", FontDef::tt(fixture("tricky.ttf")), "30"),
        ("nohmtx", tt_ls_widths(fixture("nohmtx.ttf")), "12"),
        ("noloca", tt_ls_widths(fixture("noloca.ttf")), "12"),
        ("fewhmetrics", FontDef::tt(fixture("fewhmetrics.ttf")), "12"),
        ("past-end", FontDef::tt(ls_record_past_end()), "12"),
        (
            "t1-matrix-12",
            simple("Type1", Program::type1(fixture("t1-matrix.pfb"))),
            "12",
        ),
        (
            "t1-matrix-30",
            simple("Type1", Program::type1(fixture("t1-matrix.pfb"))),
            "30",
        ),
        (
            "t1-9",
            simple("Type1", Program::type1(fixture("t1.pfb"))),
            "9",
        ),
        (
            "cff-nomatrix-15",
            simple(
                "Type1",
                Program::file3("Type1C", fixture("cff-nomatrix.cff")),
            ),
            "15",
        ),
        (
            "type1c-2048-9",
            simple(
                "Type1",
                Program::file3("Type1C", fixture("type1c-2048.cff")),
            ),
            "9",
        ),
        (
            "type1c-2048-24",
            simple(
                "Type1",
                Program::file3("Type1C", fixture("type1c-2048.cff")),
            ),
            "24",
        ),
        (
            "otf-cff-15",
            simple("Type1", Program::file3("OpenType", fixture("otf-cff.otf"))),
            "15",
        ),
    ];
    for (name, font, size) in simple_rows {
        let page = show(font, size, tj("Hamburg"));
        // Без `hmtx` и без `loca` FreeType грань не открывает, а gs рисует: по брифу
        // (A5, Ш) — «совпал» или `GsOnly`; у нас отказ «gs рисует, мы нет» (Р5).
        let expect = if matches!(name, "nohmtx" | "noloca") {
            Expect::NotReady(GS_ONLY)
        } else {
            Expect::Match
        };
        v.push(case(format!("Ш-{name}"), &page, &[], expect));
    }
    let hamburg = codes(&HAMBURG_GIDS);
    let cid_rows: Vec<(&str, FontDef, &str, String, Expect)> = vec![
        (
            "otf-cid-12",
            cid0(
                Program::file3("OpenType", fixture("otf-cid.otf")),
                "Identity-H",
                "",
            ),
            "12",
            format!("{hamburg} Tj"),
            Expect::Match,
        ),
        (
            "otf-cid-24",
            cid0(
                Program::file3("OpenType", fixture("otf-cid.otf")),
                "Identity-H",
                "",
            ),
            "24",
            format!("{hamburg} Tj"),
            Expect::Match,
        ),
        (
            "cid-fdarray-9",
            cid0(
                Program::file3("CIDFontType0C", fixture("cid-fdarray.cff")),
                "Identity-H",
                "",
            ),
            "9",
            format!("{hamburg} Tj"),
            Expect::Match,
        ),
        (
            "cid-fdarray-20",
            cid0(
                Program::file3("CIDFontType0C", fixture("cid-fdarray.cff")),
                "Identity-H",
                "/W [43 [700 520] 80 [800]]",
            ),
            "20",
            format!("{hamburg} Tj"),
            Expect::Match,
        ),
        (
            "cid2-w-dw",
            cid2("Identity-H", "/DW 400 /W [68 [600] 80 88 650]"),
            "14",
            format!("{hamburg} Tj"),
            Expect::Match,
        ),
        (
            "cid2-rot",
            cid2("Identity-H", ""),
            "14",
            format!("0.8 0.6 -0.6 0.8 20 5 Tm {hamburg} Tj"),
            Expect::Match,
        ),
    ];
    for (name, font, size, body, expect) in cid_rows {
        let page = show(font, size, body);
        v.push(case(format!("Ш-{name}"), &page, &[], expect));
    }
    // CID 5000 за `numGlyphs` (бриф S1-41, Р2, посадка 3; до неё — отказ `GsOnly`): у
    // `Identity-H` нет notdef-записи — CID 0, глиф 0 (§9.7.6.3). gs рисует глиф 0 не так,
    // как свой CID 0 (край на пиксель при 72–300 dpi, замер шага 3.5) — «по стандарту»;
    // равносильный файл — код 0.
    let past = |cid: u16| {
        show(
            cid2("Identity-H", ""),
            "12",
            format!("{} Tj", codes(&[43, cid, 68])),
        )
    };
    v.push(case("Ш-gid-past-end", &past(5000), &[], Expect::Match).standard(&past(0), CID_NOTDEF));
    // Вертикальные: страница 40 × 100 pt.
    let vertical: Vec<(&str, FontDef)> = vec![
        (
            "cid-fdarray-v",
            cid0(
                Program::file3("CIDFontType0C", fixture("cid-fdarray.cff")),
                "Identity-V",
                "/DW2 [880 -1000]",
            ),
        ),
        (
            "cid2-v-w2",
            cid2("Identity-V", "/W2 [68 [-700 250 800] 80 85 -900 300 750]"),
        ),
        ("cid2-v-dw2", cid2("Identity-V", "/DW2 [700 -1100]")),
    ];
    for (name, font) in vertical {
        let page = Page::new(
            40.0,
            100.0,
            vec![font],
            format!("BT /F0 11 Tf 1 0 0 1 20.3 92.6 Tm {hamburg} Tj ET"),
        );
        v.push(case(format!("Ш-{name}"), &page, &[], Expect::Match));
    }
    v
}

// ---------- К: кодировки ----------

fn k() -> Vec<Case> {
    let mut v = Vec::new();
    let diff = |d: &str| format!("/Encoding << /Type /Encoding /Differences [{d}] >>");
    let lib = |name: &str| fixture(&format!("{name}.ttf"));
    let t1 = |flags: u32, keys: &str| {
        FontDef::simple(
            "Type1",
            "PdfeTest",
            keys,
            flags,
            Some(Program::type1(fixture("t1.pfb"))),
        )
        .with_widths(32, 255)
    };
    let mut rows: Vec<(String, FontDef, u8)> = Vec::new();
    // Редкие имена AGL у nonsymbolic (3,1) (§12.2).
    for name in [
        "dotlessi",
        "florin",
        "uni20AC",
        "Euro",
        "afii10017",
        "afii10071",
        "u0041",
        "uni00410042",
        "Omega",
        "mu",
        // `uniXXXX` не из cmap (`research/25` §23 п. 3: gs — сразу в cmap, без `post` и
        // без самого кода).
        "uniE000",
    ] {
        rows.push((
            format!("agl-{name}"),
            tt_with(ls(), "PdfeTest", 32, &diff(&format!("65 /{name}"))),
            0x41,
        ));
    }
    // Type 1: имя → CharStrings → AGL (§12.3).
    for name in ["uni0042", "Zhe", "space"] {
        rows.push((
            format!("t1-{name}"),
            t1(32, &diff(&format!("65 /{name}"))),
            0x41,
        ));
    }
    rows.push((
        "t1-base-macroman".into(),
        t1(
            32,
            "/Encoding << /Type /Encoding /BaseEncoding /MacRomanEncoding /Differences [66 /H] >>",
        ),
        0x80,
    ));
    // Таблица MacRoman в пути «имя → MacRoman → cmap (1,0)» (Р6; замерить, бриф).
    for name in ["currency", "Euro", "Adieresis", "dagger", "fi", "Ydieresis"] {
        rows.push((
            format!("mac-{name}"),
            tt_with(lib("lib10"), "PdfeTest", 32, &diff(&format!("65 /{name}"))),
            0x41,
        ));
    }
    // Symbolic без (3,0) с /Encoding → nonsymbolic, MacRoman при только (1,0) (§12.2 п. 4).
    rows.push((
        "sym-10-winansi".into(),
        tt_with(lib("lib10"), "PdfeTest", 4, "/Encoding /WinAnsiEncoding"),
        0x80,
    ));
    // TrueType без cmap: symbolic и nonsymbolic.
    rows.push((
        "nocmap-sym".into(),
        tt_with(lib("nocmap"), "PdfeTest", 4, ""),
        0x41,
    ));
    rows.push((
        "nocmap-nonsym".into(),
        tt_with(lib("nocmap"), "PdfeTest", 32, ""),
        0x41,
    ));
    rows.push((
        "nocmap-winansi".into(),
        tt_with(lib("nocmap"), "PdfeTest", 32, "/Encoding /WinAnsiEncoding"),
        0x41,
    ));
    rows.push((
        "nocmap-sym-diff".into(),
        tt_with(lib("nocmap"), "PdfeTest", 4, &diff("65 /B")),
        0x41,
    ));
    // Префикс подмножества у Symbol: gs префикс не снимает — имя не Symbol, шрифт
    // nonsymbolic по флагам; по ISO 32000-1 §9.6.6.4 имя `/BaseFont` не в счёт — то же.
    rows.push((
        "prefix-symbol".into(),
        tt_with(ls(), "ABCDEF+Symbol", 32, &diff("65 /B")),
        0x41,
    ));
    // `.notdef` в `/Differences` у программы без имён глифов (`post` 3.0): в `post` не
    // найден — правило gs, сам код через cmap (ревью диффа шага 4, Н7; замер: gs — «A»).
    rows.push((
        "notdef-post3".into(),
        tt_with(post3(&ls()), "PdfeTest", 32, &diff("65 /.notdef")),
        0x41,
    ));
    // CFF с /Differences.
    rows.push((
        "cff-diff".into(),
        FontDef::simple(
            "Type1",
            "PdfeTest",
            &diff("65 /H"),
            32,
            Some(Program::file3("Type1C", fixture("cff-nomatrix.cff"))),
        )
        .with_widths(32, 255),
        0x41,
    ));
    // Стандарт сильнее gs (решение Ильи 2026-11-29): равносильные файлы.
    // `К-t1-uni0042` — имени нет в программе: `/.notdef` явно (§9.6.6.2; gs — «B» по AGL).
    // `К-mac-currency` — по Mac OS Roman (табл. 115) у `currency` кода нет, глиф из `post`
    // (gs — Euro кода 0xDB): та же программа с cmap (3,1) — `pdfetest-sans.ttf`, из
    // которой `lib10` выведена (`method/fixtures.py`), — имя через AGL.
    let equivalent = |name: &str| -> Option<(FontDef, &'static str)> {
        Some(match name {
            "t1-uni0042" => (t1(32, &diff("65 /.notdef")), T1_NOTDEF),
            "mac-currency" => (
                tt_with(lib("pdfetest-sans"), "PdfeTest", 32, &diff("65 /currency")),
                MAC_OS_ROMAN,
            ),
            _ => return None,
        })
    };
    for (name, font, code) in rows {
        let page = one_code(font, code, "40", "10", "15");
        let c = case(format!("К-{name}"), &page, &[], Expect::Match);
        v.push(match equivalent(&name) {
            Some((font, clause)) => c.standard(&one_code(font, code, "40", "10", "15"), clause),
            None => c,
        });
    }
    // Symbolic без (3,0) со словарём `/Encoding`, в программе (1,0) и (3,1): по ISO 32000-1
    // §9.6.6.4 `/Encoding` не действует, код — через (1,0): 0x80 — Ä (Mac OS Roman); gs —
    // WinAnsi, €. Равносильный файл — nonsymbolic с `/Differences [128 /Adieresis]`.
    let page = one_code(
        tt_with(ls(), "PdfeTest", 4, &diff("65 /B")),
        0x80,
        "40",
        "10",
        "15",
    );
    let equivalent = one_code(
        tt_with(ls(), "PdfeTest", 32, &diff("128 /Adieresis")),
        0x80,
        "40",
        "10",
        "15",
    );
    v.push(case("К-sym-ls-diff-80", &page, &[], Expect::Match).standard(&equivalent, TT_ENCODING));
    // Словарь `/Encoding` у nonsymbolic: пустые места базы дополняются StandardEncoding
    // (ISO 32000-1 §9.6.6.4; ревью диффа шага 4, Н4): MacRoman 0xB2 — `dagger`, MacExpert
    // 0xA8 — `currency`; gs не дополняет. Равносильный файл — эти имена в `/Differences`.
    for (name, base, code, glyph) in [
        ("fill-mac-b2", "MacRomanEncoding", 0xB2u8, "dagger"),
        ("fill-expert-a8", "MacExpertEncoding", 0xA8, "currency"),
    ] {
        let encoding =
            |diff: &str| format!("/Encoding << /Type /Encoding /BaseEncoding /{base}{diff} >>");
        let page = one_code(
            tt_with(ls(), "PdfeTest", 32, &encoding("")),
            code,
            "40",
            "10",
            "15",
        );
        let equivalent = one_code(
            tt_with(
                ls(),
                "PdfeTest",
                32,
                &encoding(&format!(" /Differences [{code} /{glyph}]")),
            ),
            code,
            "40",
            "10",
            "15",
        );
        v.push(
            case(format!("К-{name}"), &page, &[], Expect::Match).standard(&equivalent, TT_ENCODING),
        );
    }
    // (3,0) в диапазоне 0xF100 (ISO 32000-1 §9.6.6.4; gs — только 0x00 и 0xF0, глиф 0):
    // `lib30` с сегментом F020…F07E, перенесённым в F120…F17E. Равносильный файл —
    // `lib30` как есть (те же глифы в 0xF0).
    let f1 = FontDef::simple(
        "TrueType",
        "PdfeTest",
        "",
        4,
        Some(Program::truetype(cmap30_high(&lib("lib30"), 0xF1))),
    )
    .keys(&format!(
        "/FirstChar 32 /LastChar 255 /Widths [{}]",
        vec!["1000"; 224].join(" ")
    ));
    let f0 = FontDef::simple(
        "TrueType",
        "PdfeTest",
        "",
        4,
        Some(Program::truetype(lib("lib30"))),
    )
    .keys(&format!(
        "/FirstChar 32 /LastChar 255 /Widths [{}]",
        vec!["1000"; 224].join(" ")
    ));
    let page = one_code(f1, 0x41, "40", "10", "15");
    let equivalent = one_code(f0, 0x41, "40", "10", "15");
    v.push(case("К-30-f1", &page, &[], Expect::Match).standard(&equivalent, TT_ENCODING));
    // Standard против WinAnsi у невстроенного под Type 1 (карта — TrueType, §12.2):
    // коды 0x27 и 0x60, флаги 32 и 4.
    for flags in [32u32, 4] {
        for code in [0x27u8, 0x60] {
            let font = FontDef::Simple {
                subtype: "Type1",
                base: "Helvetica".into(),
                keys: "/FirstChar 32 /LastChar 255 /Widths [".to_string()
                    + &vec!["500"; 224].join(" ")
                    + "]",
                flags: Some(flags),
                program: None,
            };
            let page = one_code(font, code, "40", "10", "15");
            // Встроенная кодировка Helvetica — StandardEncoding (ISO 32000-1 табл. 111,
            // приложение D): 0x27 — quoteright, 0x60 — quoteleft; gs — WinAnsi.
            // Равносильный файл — эти имена явно (флаг 32: gs у symbolic без (3,0)
            // `/Differences` отбрасывает).
            let equivalent = FontDef::Simple {
                subtype: "Type1",
                base: "Helvetica".into(),
                keys: "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding \
                       /Differences [39 /quoteright 96 /quoteleft] >> \
                       /FirstChar 32 /LastChar 255 /Widths ["
                    .to_string()
                    + &vec!["500"; 224].join(" ")
                    + "]",
                flags: Some(32),
                program: None,
            };
            let equivalent = one_code(equivalent, code, "40", "10", "15");
            v.push(
                case(
                    format!("К-std-{flags}-{code:02x}"),
                    &page,
                    &[],
                    Expect::Match,
                )
                .unembedded()
                .standard(&equivalent, T1_BUILTIN),
            );
        }
    }
    v
}

// ---------- О: режимы и обтравка ----------

/// Квадрат Type 3 (`A`, `d1`) для О.
fn square3() -> FontDef {
    crate::cases::type3(&[(b'A', "1000 0 0 0 1000 1000 d1 100 100 600 600 re f")])
}

fn o() -> Vec<Case> {
    let mut v = Vec::new();
    let c_all = "1 0 0 0 k 0 0 100 100 re f";
    let after_q = "0 0 0 1 k 50 50 40 40 re f";
    let many: String = (0..20)
        .map(|_| pdf_string(b"Hamburgefonstiv Hamburgefonstiv Hamburgefo") + " '")
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(many.matches('\'').count(), 20);
    let rows: Vec<(&str, Vec<FontDef>, String, Expect)> = vec![
        (
            "4-frac",
            vec![ls_font()],
            format!("BT /F0 30 Tf 10.4 40.3 Td 4 Tr (Hob) Tj ET {c_all}"),
            Expect::Match,
        ),
        (
            "7-lines",
            vec![ls_font()],
            "BT /F0 30 Tf 10 60 Td 7 Tr (Ho) Tj 0 -30 Td (bo) Tj ET 0 0 100 100 re f".into(),
            Expect::Match,
        ),
        (
            "z2-before",
            vec![ls_font()],
            format!("q BT /F0 30 Tf 10 40 Td 7 Tr 0 Tr (Ho) Tj ET {c_all} Q {after_q}"),
            Expect::Match,
        ),
        (
            "z2-after",
            vec![ls_font()],
            format!("q BT /F0 30 Tf 10 40 Td 4 Tr (H) Tj 0 Tr (o) Tj ET {c_all} Q {after_q}"),
            Expect::Draft(ILYA),
        ),
        // Неявный `ET` при смене `Tr` после одного пробела (битый вход, ISO 32000-1
        // §9.3.6): глифов без контура — обрезано всё, как gs (ревью диффа шага 4, Н10).
        (
            "z2-space",
            vec![ls_font()],
            format!("q BT /F0 30 Tf 10 40 Td 7 Tr ( ) Tj 0 Tr (o) Tj ET {c_all} Q {after_q}"),
            Expect::Draft(ILYA),
        ),
        (
            "z2-after-type3",
            vec![ls_font(), square3()],
            format!(
                "q BT /F1 30 Tf 10 40 Td 7 Tr (A) Tj 0 Tr /F0 30 Tf (o) Tj ET {c_all} Q {after_q}"
            ),
            Expect::Match,
        ),
        (
            "z2-5-3",
            vec![ls_font()],
            format!("q BT /F0 30 Tf 10 40 Td 5 Tr 3 Tr (Ho) Tj ET {c_all} Q {after_q}"),
            Expect::Match,
        ),
        (
            "clip-1000",
            vec![ls_font()],
            format!("BT /F0 4 Tf 4.4 TL 2 98 Td 7 Tr {many} ET 0 0 100 100 re f"),
            Expect::Match,
        ),
        (
            "clip-empty-q",
            vec![ls_font()],
            format!("q BT 7 Tr ET 0 0 100 100 re f Q {after_q}"),
            Expect::Match,
        ),
        // Только глиф без контура (пробел): обтравки нет (ISO 32000-1 §9.3.6).
        (
            "clip-space",
            vec![ls_font()],
            format!("q BT /F0 30 Tf 10 40 Td 7 Tr ( ) Tj ET 0 0 100 100 re f Q {after_q}"),
            Expect::Match,
        ),
        (
            "clip-and-w",
            vec![ls_font()],
            "10 10 50 50 re W n BT /F0 40 Tf 5 30 Td 7 Tr (Hob) Tj ET 0 0 100 100 re f".into(),
            Expect::Match,
        ),
        // Режим 3, затем `Td` и `'`: Tm от Tlm — то же место у gs и по стандарту.
        (
            "3-td",
            vec![ls_font()],
            "BT /F0 30 Tf 10 60 Td 3 Tr (Ho) Tj 0 Tr 0 -30 Td (bo) Tj ET".into(),
            Expect::Match,
        ),
        (
            "3-quote",
            vec![ls_font()],
            "BT /F0 30 Tf 30 TL 10 60 Td 3 Tr (Ho) Tj 0 Tr (bo) ' ET".into(),
            Expect::Match,
        ),
        (
            "4-rot",
            vec![ls_font()],
            format!("BT /F0 30 Tf 0.866 0.5 -0.5 0.866 20 20 Tm 4 Tr (Hob) Tj ET {c_all}"),
            Expect::Match,
        ),
    ];
    for (name, fonts, content, expect) in rows {
        let page = Page::new(100.0, 100.0, fonts.clone(), content);
        let c = case(format!("О-{name}"), &page, &[], expect);
        // Обтравка без глифов не обтравливает (ISO 32000-1 §9.3.6; gs — обрезано всё):
        // равносильный файл — без текстового объекта.
        v.push(if name == "clip-empty-q" || name == "clip-space" {
            let equivalent = Page::new(
                100.0,
                100.0,
                fonts,
                format!("q 0 0 100 100 re f Q {after_q}"),
            );
            c.standard(&equivalent, CLIP_NO_GLYPHS)
        } else {
            c
        });
    }
    // 0 → 3 → 0: режим 3 сдвигает положение (ISO 32000-1 §9.4.4, решение Ильи 2026-11-29);
    // равносильный файл — последний «b» явным `Td` туда, куда его ставит стандарт.
    let shown = |explicit: &str| {
        let content = format!("BT /F0 30 Tf 10 40 Td (Ho) Tj 3 Tr (b) Tj 0 Tr {explicit}(b) Tj ET");
        Page::new(100.0, 100.0, vec![ls_font()], content)
    };
    let equivalent = shown(&format!("{} 0 Td ", advance(&ls_font(), b"Hob", 30.0)));
    v.push(case("О-0-3-0", &shown(""), &[], Expect::Match).standard(&equivalent, TR3_ADVANCE));
    // Скрытый показ (ISO 32000-1 §8.11.3.1; ревью диффа шага 4, Н2): позиция сдвигается,
    // глифы не Type 3 в режимах 4–7 входят в обтравку. Равносильный файл — без
    // `BDC`/`EMC`: сдвиг явным `Td`, скрытая часть обтравки — режим 7 (он не рисует).
    // Необязательное содержимое готово с частью 1 S1-21: «совпал» в обычном режиме.
    let h = advance(&ls_font(), b"H", 30.0);
    let hidden: Vec<(&str, Vec<FontDef>, String, String)> = vec![
        (
            "oc-advance",
            vec![ls_font()],
            "BT /F0 30 Tf 10 40 Td /OC /oc1 BDC (H) Tj EMC (o) Tj ET".into(),
            format!("BT /F0 30 Tf 10 40 Td {h} 0 Td (o) Tj ET"),
        ),
        (
            "oc-clip-7",
            vec![ls_font()],
            format!("BT /F0 30 Tf 10 40 Td 7 Tr /OC /oc1 BDC (H) Tj EMC (o) Tj ET {c_all}"),
            format!("BT /F0 30 Tf 10 40 Td 7 Tr (Ho) Tj ET {c_all}"),
        ),
        (
            "oc-clip-4",
            vec![ls_font()],
            format!("BT /F0 30 Tf 10 40 Td 4 Tr /OC /oc1 BDC (H) Tj EMC (o) Tj ET {c_all}"),
            format!("BT /F0 30 Tf 10 40 Td 7 Tr (H) Tj 4 Tr (o) Tj ET {c_all}"),
        ),
        // Только скрытая часть обтравки, видимого глифа после неё нет: сдвиг не виден.
        (
            "oc-clip-only",
            vec![ls_font()],
            format!("BT /F0 30 Tf 10 40 Td 7 Tr /OC /oc1 BDC (H) Tj EMC ET {c_all}"),
            format!("BT /F0 30 Tf 10 40 Td 7 Tr (H) Tj ET {c_all}"),
        ),
        // Type 3: сдвиг по `/Widths` (1000 при 40 pt — 40).
        (
            "oc-type3",
            vec![square3()],
            "BT /F0 40 Tf 10 20 Td /OC /oc1 BDC (A) Tj EMC (A) Tj ET".into(),
            "BT /F0 40 Tf 10 20 Td 40 0 Td (A) Tj ET".into(),
        ),
    ];
    for (name, fonts, content, equivalent) in hidden {
        let page = Page::new(100.0, 100.0, fonts.clone(), content).with_hidden();
        let equivalent = Page::new(100.0, 100.0, fonts, equivalent);
        v.push(
            case(format!("О-{name}"), &page, &[], Expect::Match).standard(&equivalent, OC_HIDDEN),
        );
    }
    // Type 3 в режимах 1, 2, 4, 5, 6 — как 0, обтравка не копится (§11.3).
    for mode in [1, 2, 4, 5, 6] {
        let page = Page::new(
            100.0,
            100.0,
            vec![square3()],
            format!("1 w BT /F0 40 Tf 10 20 Td {mode} Tr (A) Tj ET {c_all}"),
        );
        let c = case(format!("О-type3-{mode}"), &page, &[], Expect::Match);
        // Режимы 4–6: обтравки без глифов нет (ISO 32000-1 §9.3.6: у Type 3 действует
        // только режим 3); равносильный файл — режим 0.
        v.push(if mode >= 4 {
            let equivalent = Page::new(
                100.0,
                100.0,
                vec![square3()],
                format!("1 w BT /F0 40 Tf 10 20 Td 0 Tr (A) Tj ET {c_all}"),
            );
            c.standard(&equivalent, CLIP_NO_GLYPHS)
        } else {
            c
        });
    }
    v
}

/// Подгонка в ресурсах страниц обводки текста: `/S0 gs` — `/SA false`, `/S1 gs` —
/// `/SA true` (ниже 150 dpi gs включает подгонку сам, по ISO 32000-1 её нет: явное
/// значение делает случай прямым сравнением с gs).
const SA: &str = "/ExtGState << /S0 << /SA false >> /S1 << /SA true >> >>";

/// Обводка текста — режимы 1, 2, 5, 6 (бриф S1-18, шаг 5; `research/25` §11.1; ISO
/// 32000-1 §9.3.6). Прямые случаи — «совпал» с gs; известные расхождения — с равносильным
/// файлом: заливка и обводка по глифу (gs — вся строка заливкой, затем обводкой; файл —
/// глифы отдельными `Tj`), пунктир в пространстве пользователя (gs — в пространстве
/// текста; файл — длины / s при Trm подобия масштаба s = 32).
fn o_stroke() -> Vec<Case> {
    let mut v = Vec::new();
    let page = |fonts: Vec<FontDef>, content: String| {
        let mut page = Page::new(100.0, 100.0, fonts, content);
        page.resources = SA.into();
        page
    };
    let k = "0 0 0 1 K";
    let rows: Vec<(&str, Vec<FontDef>, String)> = vec![
        (
            "tr1-w2",
            vec![ls_font()],
            format!("/S0 gs 2 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-rot",
            vec![ls_font()],
            format!("/S0 gs 2.5 w {k} BT /F0 30 Tf 0.866 0.5 -0.5 0.866 25 15 Tm 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-mirror",
            vec![ls_font()],
            format!("/S0 gs 2 w {k} BT /F0 40 Tf -1 0 0 1 90 30 Tm 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-round",
            vec![ls_font()],
            format!("/S0 gs 1 j 1 J 3 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-bevel",
            vec![ls_font()],
            format!("/S0 gs 2 j 2 J 3 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (AVo) Tj ET"),
        ),
        (
            "tr1-miter",
            vec![ls_font()],
            format!("/S0 gs 0 j 1.2 M 4 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (AVo) Tj ET"),
        ),
        (
            "tr1-sa",
            vec![ls_font()],
            format!("/S1 gs 1.5 w {k} BT /F0 40 Tf 10.3 30.2 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-thin-sa",
            vec![ls_font()],
            format!("/S1 gs 0.3 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-0w",
            vec![ls_font()],
            format!("/S0 gs 0 w {k} BT /F0 40 Tf 10.25 30.5 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-t1",
            vec![crate::cases::t1_font()],
            format!("/S0 gs 2 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-cff",
            vec![crate::cases::cff_font()],
            format!("/S0 gs 2 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-cmyk",
            vec![ls_font()],
            "/S0 gs 2 w 0.2 0.6 0 0.1 K BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET".into(),
        ),
        (
            "tr2-same",
            vec![ls_font()],
            format!("/S0 gs 3 w 0 0 0 1 k {k} BT /F0 60 Tf 10 20 Td -8 Tc 2 Tr (II) Tj ET"),
        ),
        (
            "tr2-ck",
            vec![ls_font()],
            format!("/S0 gs 2 w 1 0 0 0 k {k} BT /F0 40 Tf 10 30 Td 2 Tr (Hob) Tj ET"),
        ),
        (
            "tr5-clip",
            vec![ls_font()],
            format!(
                "/S0 gs 2 w {k} BT /F0 40 Tf 10 30 Td 5 Tr (Hob) Tj ET \
                 0 1 0 0 k 0 0 100 100 re f"
            ),
        ),
        (
            "tr6-clip",
            vec![ls_font()],
            format!(
                "/S0 gs 2 w 1 0 0 0 k {k} BT /F0 40 Tf 10 30 Td 6 Tr (Hob) Tj ET \
                 0 1 0 0 k 0 0 100 100 re f"
            ),
        ),
    ];
    for (name, fonts, content) in rows {
        v.push(case(
            format!("О-{name}"),
            &page(fonts, content),
            &[],
            Expect::Match,
        ));
    }
    // Заливка и обводка по глифу (§9.3.6): «I» поверх «I» со сдвигом 3,18 pt, заливка C,
    // обводка K. gs — заливка строки, затем обводка; равносильный файл — глифы
    // отдельными `Tj` (gs ведёт строку за строкой, замер шага 5).
    let order = |shows: &str| {
        page(
            vec![ls_font()],
            format!("/S0 gs 4 w 1 0 0 0 k {k} BT /F0 60 Tf 10 20 Td -13.5 Tc 2 Tr {shows} ET"),
        )
    };
    v.push(
        case("О-tr2-order", &order("(II) Tj"), &[], Expect::Match)
            .standard(&order("(I) Tj (I) Tj"), TEXT_STROKE),
    );
    // Trm не подобия (`Tz` ≠ 100, косая Tm): по стандарту перо — CTM с толщиной
    // состояния, у gs — эллипс пространства текста; вход gs — контур кусков своей
    // обводки. Неравная CTM при Trm подобия — то же перо, что у gs: «совпал» напрямую.
    let pens: Vec<(&str, String)> = vec![
        (
            "tr1-tz",
            format!("/S0 gs 2 w {k} BT /F0 40 Tf 50 Tz 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-skew",
            format!("/S0 gs 2 w {k} BT /F0 40 Tf 1 0 0.4 1 10 30 Tm 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-tz-dash",
            format!("/S0 gs 1.5 w [4 2] 0 d {k} BT /F0 40 Tf 150 Tz 5 30 Td 1 Tr (Ho) Tj ET"),
        ),
    ];
    for (name, content) in pens {
        v.push(
            case(
                format!("О-{name}"),
                &page(vec![ls_font()], content),
                &[],
                Expect::Match,
            )
            .contour(TEXT_STROKE),
        );
    }
    v.push(case(
        "О-tr1-cm",
        &page(
            vec![ls_font()],
            format!("/S0 gs 2 0 0 1 0 0 cm 2 w {k} BT /F0 40 Tf 5 30 Td 1 Tr (Ho) Tj ET"),
        ),
        &[],
        Expect::Match,
    ));
    // Пунктир в пространстве пользователя (§9.3.6): Trm подобия масштаба 32 — у gs
    // пунктир в пространстве текста; равносильный файл — длины и фаза / 32.
    let dash = |d: &str| {
        page(
            vec![ls_font()],
            format!("/S0 gs 1.5 w {d} d {k} BT /F0 32 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        )
    };
    v.push(
        case("О-tr1-dash", &dash("[3 2] 1"), &[], Expect::Match)
            .standard(&dash("[0.09375 0.0625] 0.03125"), TEXT_STROKE),
    );
    v
}

// ---------- Т: Type 3 ----------

/// Type 3: FontMatrix, FontBBox, процедуры по именам, `/Encoding` целиком, ширины с
/// `first`, ресурсы (с `{k}` — номерами `extra` после процедур).
struct T3<'a> {
    matrix: &'a str,
    bbox: &'a str,
    procs: Vec<(&'a str, String)>,
    encoding: String,
    first: u8,
    widths: Vec<&'a str>,
    resources: String,
    extra: Vec<Vec<u8>>,
}

impl T3<'_> {
    fn font(self) -> FontDef {
        let n = self.procs.len();
        let mut extra: Vec<Vec<u8>> = self
            .procs
            .iter()
            .map(|(_, p)| stream("", p.as_bytes()))
            .collect();
        let entries: Vec<String> = self
            .procs
            .iter()
            .enumerate()
            .map(|(k, (name, _))| format!("/{name} {{{k}}} 0 R"))
            .collect();
        // Ресурсы ссылаются на `extra` со сдвигом на число процедур.
        let mut resources = self.resources.clone();
        for k in (0..self.extra.len()).rev() {
            resources = resources.replace(&format!("{{r{k}}}"), &format!("{{{}}}", n + k));
        }
        let shift = |bytes: &[u8]| {
            let mut text = String::from_utf8(bytes.to_vec()).unwrap();
            for k in (0..self.extra.len()).rev() {
                text = text.replace(&format!("{{r{k}}}"), &format!("{{{}}}", n + k));
            }
            text.into_bytes()
        };
        extra.extend(self.extra.iter().map(|b| shift(b)));
        let last = usize::from(self.first) + self.widths.len() - 1;
        FontDef::Raw {
            body: format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [{}] /FontMatrix [{}] \
                 /CharProcs << {} >> /Encoding {} /FirstChar {} /LastChar {last} \
                 /Widths [{}] /Resources << {resources} >> >>",
                self.bbox,
                self.matrix,
                entries.join(" "),
                self.encoding,
                self.first,
                self.widths.join(" ")
            ),
            extra,
        }
    }
}

fn simple3<'a>(procs: Vec<(&'a str, String)>, diffs: &str) -> T3<'a> {
    T3 {
        matrix: "0.001 0 0 0.001 0 0",
        bbox: "0 0 1000 1000",
        procs,
        encoding: format!("<< /Type /Encoding /Differences [{diffs}] >>"),
        first: 65,
        widths: vec!["1000"; 4],
        resources: String::new(),
        extra: Vec::new(),
    }
}

fn t() -> Vec<Case> {
    let mut v = Vec::new();
    let big = || {
        simple3(
            vec![("F", "1000 0 0 0 300 300 d1 0 0 900 900 re f".to_string())],
            "65 /F",
        )
        .font()
    };
    let mut rows: Vec<(&str, Vec<FontDef>, String)> = Vec::new();
    // Отказ кэша (§9, §14): 100 pt — при 600 dpi рамка не в кэше, обтравка рамкой `d1`
    // в неокруглённом начале; при 72 — рамка кэша.
    for (name, x) in [
        ("refuse-3", "10.3"),
        ("refuse-6", "10.6"),
        ("refuse-13", "10.13"),
    ] {
        rows.push((
            name,
            vec![big()],
            format!("BT /F0 100 Tf {x} 5.4 Td (A) Tj ET"),
        ));
    }
    rows.push((
        "d0-beyond",
        vec![{
            let mut f = simple3(
                vec![("G", "1000 0 d0 0 0 900 900 re f".to_string())],
                "65 /G",
            );
            f.bbox = "0 0 500 500";
            f.font()
        }],
        "BT /F0 60 Tf 10.3 5.4 Td (A) Tj ET".into(),
    ));
    // Обводка в глифе `d1` за рамкой: режется рамкой кэша, как заливка (замер шага 5:
    // gs при 72 dpi — 95 пикселей против 272 у рамки во весь глиф); 100 pt — при 600 dpi
    // рамка не в кэше, обтравка рамкой `d1`.
    let beyond = || {
        simple3(
            vec![(
                "S",
                "1000 0 0 0 300 300 d1 40 w 0 0 m 900 900 l S".to_string(),
            )],
            "65 /S",
        )
        .font()
    };
    rows.push((
        "d1-stroke-beyond",
        vec![beyond()],
        "0 0 0 1 K BT /F0 60 Tf 10.3 20.2 Td (A) Tj ET".into(),
    ));
    rows.push((
        "d1-stroke-refuse",
        vec![beyond()],
        "0 0 0 1 K BT /F0 100 Tf 10.3 5.4 Td (A) Tj ET".into(),
    ));
    let neg = || {
        simple3(
            vec![(
                "N",
                "1000 0 -200 -300 800 700 d1 -150 -250 1050 900 re f".to_string(),
            )],
            "65 /N",
        )
        .font()
    };
    rows.push((
        "d1-negative",
        vec![neg()],
        "BT /F0 30 Tf 20.4 30.7 Td (A) Tj ET".into(),
    ));
    rows.push((
        "d1-negative-rot",
        vec![neg()],
        "BT /F0 30 Tf 0.866 0.5 -0.5 0.866 40.4 30.7 Tm (A) Tj ET".into(),
    ));
    // Вложенный Type 3: внутренний `d1` и `d0` внутри рамки внешнего `d1`.
    for (name, inner) in [
        ("nested-d1", "1000 0 0 0 1000 1000 d1 0 0 1500 1500 re f"),
        ("nested-d0", "1000 0 d0 0 0 1500 1500 re f"),
    ] {
        let inner_font = simple3(vec![("B", inner.to_string())], "65 /B").font();
        let FontDef::Raw {
            body: inner_body,
            extra: inner_extra,
        } = inner_font
        else {
            unreachable!()
        };
        // Внутренний шрифт и его процедура — `extra` внешнего: {r0} — процедура,
        // {r1} — словарь шрифта.
        let inner_body = inner_body.replace("{0}", "{r0}");
        let mut outer = simple3(
            vec![(
                "O",
                "1000 0 0 0 800 800 d1 BT /F9 0.6 Tf 200 200 Td (A) Tj ET".to_string(),
            )],
            "65 /O",
        );
        outer.resources = "/Font << /F9 {r1} 0 R >>".into();
        outer.extra = vec![inner_extra[0].clone(), inner_body.into_bytes()];
        rows.push((
            name,
            vec![outer.font()],
            "BT /F0 40 Tf 10.3 20.2 Td (A) Tj ET".into(),
        ));
    }
    // `/.notdef`: код без процедуры — `.notdef`; без неё — ничего, сдвиг есть.
    rows.push((
        "notdef",
        vec![
            simple3(
                vec![
                    (
                        "A",
                        "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                    ),
                    (
                        ".notdef",
                        "1000 0 0 0 1000 1000 d1 0 0 300 900 re f".to_string(),
                    ),
                ],
                "65 /A",
            )
            .font(),
        ],
        "BT /F0 20 Tf 10 20 Td (ABA) Tj ET".into(),
    ));
    rows.push((
        "no-notdef",
        vec![
            simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                )],
                "66 /X",
            )
            .font(),
        ],
        "BT /F0 20 Tf 10 20 Td (BAB) Tj ET".into(),
    ));
    // База StandardEncoding без `/BaseEncoding`: код 65 — /A.
    rows.push((
        "standard-base",
        vec![
            simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                )],
                "70 /X",
            )
            .font(),
        ],
        "BT /F0 30 Tf 10 20 Td (A) Tj ET".into(),
    ));
    // Своя FontMatrix.
    rows.push((
        "matrix-100",
        vec![{
            let mut f = simple3(
                vec![("A", "100 0 0 0 100 100 d1 10 10 60 60 re f".to_string())],
                "65 /A",
            );
            f.matrix = "0.01 0 0 0.01 0 0";
            f.bbox = "0 0 100 100";
            f.widths = vec!["100"; 4];
            f.font()
        }],
        "BT /F0 30 Tf 10.3 20.6 Td (AA) Tj ET".into(),
    ));
    rows.push((
        "matrix-skew",
        vec![{
            let mut f = simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                )],
                "65 /A",
            );
            f.matrix = "0.001 0 0.0003 0.001 0 0";
            f.font()
        }],
        "BT /F0 30 Tf 10.3 20.6 Td (AA) Tj ET".into(),
    ));
    // Цвет CMYK после `d1` — не действует, после `d0` — действует.
    rows.push((
        "color-d1",
        vec![
            simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 0 1 0 0 k 100 100 600 600 re f".to_string(),
                )],
                "65 /A",
            )
            .font(),
        ],
        "BT /F0 30 Tf 10 20 Td (A) Tj ET".into(),
    ));
    rows.push((
        "color-d0",
        vec![
            simple3(
                vec![("A", "1000 0 d0 0 1 0 0 k 100 100 600 600 re f".to_string())],
                "65 /A",
            )
            .font(),
        ],
        "BT /F0 30 Tf 10 20 Td (A) Tj ET".into(),
    ));
    rows.push((
        "tz-tc",
        vec![
            simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                )],
                "65 /A",
            )
            .font(),
        ],
        "BT /F0 20 Tf 50 Tz 2.3 Tc 10.2 20.7 Td (AAAA) Tj ET".into(),
    ));
    rows.push((
        "tiny",
        vec![
            simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                )],
                "65 /A",
            )
            .font(),
        ],
        "BT /F0 2 Tf 10.2 20.7 Td (AAAA) Tj ET".into(),
    ));
    for (name, fonts, content) in rows {
        let page = Page::new(100.0, 100.0, fonts, content);
        v.push(case(format!("Т-{name}"), &page, &[], Expect::Match));
    }
    // Имя из `/Differences`, которого нет в `/CharProcs`: глифа нет (ISO 32000-1 §9.6.5;
    // gs рисует `/.notdef`). Равносильный файл — тот же шрифт без `/.notdef`.
    let square = "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string();
    let tall = "1000 0 0 0 1000 1000 d1 0 0 300 900 re f".to_string();
    let named = |procs: Vec<(&'static str, String)>| {
        Page::new(
            100.0,
            100.0,
            vec![simple3(procs, "65 /A /X").font()],
            "BT /F0 20 Tf 10 20 Td (ABA) Tj ET",
        )
    };
    let page = named(vec![("A", square.clone()), (".notdef", tall)]);
    let equivalent = named(vec![("A", square)]);
    v.push(case("Т-notdef-named", &page, &[], Expect::Match).standard(&equivalent, T3_NO_PROC));
    // Код вне FirstChar…LastChar у Type 3: ширина 0 (ISO 32000-1 табл. 112; ревью диффа
    // шага 4, Н12), без дескриптора — как gs, с `/MissingWidth` дескриптора — gs берёт
    // её; равносильный файл — 0 явно в `/Widths`.
    let w3 = |widths: &str, descriptor: &str, extra: Vec<Vec<u8>>| FontDef::Raw {
        body: format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /A {{0}} 0 R /B {{1}} 0 R >> \
             /Encoding << /Type /Encoding /Differences [65 /A /B] >> {widths} \
             /Resources << >>{descriptor} >>"
        ),
        extra,
    };
    let one = "/FirstChar 65 /LastChar 65 /Widths [1000]";
    let two = "/FirstChar 65 /LastChar 66 /Widths [1000 0]";
    let procs = || {
        vec![
            stream("", b"1000 0 0 0 1000 1000 d1 100 100 600 600 re f"),
            stream("", b"1000 0 0 0 1000 1000 d1 0 0 300 900 re f"),
        ]
    };
    let mut with_mw = procs();
    with_mw.push(
        b"<< /Type /FontDescriptor /FontName /T3 /Flags 32 /FontBBox [0 0 1000 1000] \
          /ItalicAngle 0 /Ascent 1000 /Descent 0 /CapHeight 1000 /StemV 80 \
          /MissingWidth 500 >>"
            .to_vec(),
    );
    let bb = "BT /F0 20 Tf 10 20 Td (BABA) Tj ET";
    let page = Page::new(100.0, 100.0, vec![w3(one, "", procs())], bb);
    v.push(case("Т-w-outside", &page, &[], Expect::Match));
    let mw = " /FontDescriptor {2} 0 R";
    let page = Page::new(100.0, 100.0, vec![w3(one, mw, with_mw.clone())], bb);
    let equivalent = Page::new(100.0, 100.0, vec![w3(two, mw, with_mw)], bb);
    v.push(case("Т-w-outside-mw", &page, &[], Expect::Match).standard(&equivalent, T3_WIDTH));
    // Значение `/CharProcs` — не поток (битый вход, ISO 32000-1 табл. 112: «each value
    // shall be a content stream»): как gs (ревью диффа шага 4, Н11) — ошибка оператора
    // с жалобой, нарисованное до глифа остаётся. Имя из `/Differences` и имя базы; число
    // и словарь.
    let tall = "1000 0 0 0 1000 1000 d1 0 0 300 900 re f";
    let diff = "<< /Type /Encoding /Differences [65 /A] >>";
    let bab = "BT /F0 20 Tf 10 20 Td (BAB) Tj ET";
    let base = "<< /Type /Encoding /BaseEncoding /WinAnsiEncoding >>";
    // Последний: позиция после ошибки — как до оператора, следующий показ — с начала
    // строки; у `'` переход на строку остаётся.
    let after = "BT /F0 20 Tf 24 TL 10 60 Td [(B) -500 (AB)] TJ (B) Tj (A) ' (B) Tj ET";
    for (name, value, encoding, content) in [
        ("proc-int-diff", "5", diff, bab),
        ("proc-dict-diff", "<< /A 1 >>", diff, bab),
        ("proc-int-base", "5", base, bab),
        ("proc-int-after", "5", diff, after),
    ] {
        let font = FontDef::Raw {
            body: format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                 /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /A {value} /.notdef {{0}} 0 R \
                 /B {{1}} 0 R >> /Encoding {encoding} /FirstChar 65 /LastChar 66 \
                 /Widths [1000 1000] /Resources << >> >>"
            ),
            extra: vec![
                stream("", tall.as_bytes()),
                stream("", b"1000 0 0 0 1000 1000 d1 100 100 600 600 re f"),
            ],
        };
        let page = Page::new(100.0, 100.0, vec![font], content);
        v.push(case(format!("Т-{name}"), &page, &[], Expect::Draft(ILYA)));
    }
    v
}

// ---------- Н: невстроенные ----------

fn n() -> Vec<Case> {
    let mut v = Vec::new();
    let names: [(&str, &str); 12] = [
        ("Helvetica", "LiberationSans-Regular"),
        ("Helvetica-Bold", "LiberationSans-Bold"),
        ("Helvetica-Oblique", "LiberationSans-Italic"),
        ("Helvetica-BoldOblique", "LiberationSans-BoldItalic"),
        ("Times-Roman", "LiberationSerif-Regular"),
        ("Times-Bold", "LiberationSerif-Bold"),
        ("Times-Italic", "LiberationSerif-Italic"),
        ("Times-BoldItalic", "LiberationSerif-BoldItalic"),
        ("Courier", "LiberationMono-Regular"),
        ("Courier-Bold", "LiberationMono-Bold"),
        ("Courier-Oblique", "LiberationMono-Italic"),
        ("Courier-BoldOblique", "LiberationMono-BoldItalic"),
    ];
    let content = format!("BT /F0 10 Tf 5.3 12.4 Td {} ET", tj("Hambur fonts"));
    for (name, file) in names {
        let embedded = FontDef::tt(liberation(file));
        let FontDef::Simple { keys, .. } = &embedded else {
            unreachable!()
        };
        let unembedded = FontDef::Simple {
            subtype: "Type1",
            base: name.into(),
            keys: keys.clone(),
            flags: Some(32),
            program: None,
        };
        let emb = format!("Н-{name}-встроен");
        let page = Page::new(100.0, 30.0, vec![embedded.clone()], content.clone());
        v.push(case(emb.clone(), &page, &[], Expect::Match));
        let page = Page::new(100.0, 30.0, vec![unembedded], content.clone());
        v.push(
            case(format!("Н-{name}"), &page, &[], Expect::Match)
                .unembedded()
                .same(&emb),
        );
    }
    // Вне карты (S1-41, Р6): `Symbol` и `ZapfDingbats` — подстановка Type 1 (S1-74; эталон с
    // символьными шрифтами в рецепте, имя кодировки gs не применяет — равносильный файл со
    // словарём `/BaseEncoding`, `measurements.md` S1-74, §1.1); прочие — подстановка по
    // флагам, как gs (имя с префиксом подмножества — тоже по флагам, не по карте):
    // «совпал». Флаги 32 без Serif — Helvetica, те же пиксели, что встроенный
    // LiberationSans-Regular (`same`); 34 (Serif) — Times, ширины LS.
    let outside: [(&str, u32, Option<&str>); 6] = [
        ("FooBar", 32, Some("Н-Helvetica-встроен")),
        ("Symbol", 4, None),
        ("ZapfDingbats", 4, None),
        ("ABCDEF+Helvetica", 32, Some("Н-Helvetica-встроен")),
        ("ABCDEF+Times-Roman", 32, Some("Н-Helvetica-встроен")),
        ("ABCDEF+Times-Roman", 34, None),
    ];
    for (name, flags, same) in outside {
        let font = FontDef::Simple {
            subtype: "Type1",
            base: name.into(),
            keys: ls_keys(),
            flags: Some(flags),
            program: None,
        };
        let page = Page::new(100.0, 30.0, vec![font], content.clone());
        let mut c = case(format!("Н-{name}-{flags}"), &page, &[], Expect::Match).unembedded();
        if let Some(other) = same {
            c = c.same(other);
        }
        if matches!(name, "Symbol" | "ZapfDingbats") {
            let font = FontDef::Simple {
                subtype: "Type1",
                base: name.into(),
                keys: ls_keys().replace(
                    "/Encoding /WinAnsiEncoding",
                    "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding >>",
                ),
                flags: Some(flags),
                program: None,
            };
            let equivalent = Page::new(100.0, 30.0, vec![font], content.clone());
            // Чтение gs (S1-74, A3 (б)): та же страница без `/Encoding`.
            let font = FontDef::Simple {
                subtype: "Type1",
                base: name.into(),
                keys: ls_keys().replace("/Encoding /WinAnsiEncoding", ""),
                flags: Some(flags),
                program: None,
            };
            let reading = Page::new(100.0, 30.0, vec![font], content.clone());
            c = c
                .symbolic()
                .standard(&equivalent, T1_BUILTIN)
                .gs_reading(&reading);
        }
        v.push(c);
    }
    v
}

// ---------- Сим: подстановка Symbol и ZapfDingbats (бриф S1-74, шаг 7) ----------

/// Пустые места MacRomanEncoding приложения D среди 0x20–0xFF: 0x7F и 15 кодов, которые
/// Mac OS Roman добавляет (ISO 32000-1 §9.6.6.4, табл. 115; `FACTS.md`).
const MAC_ROMAN_EMPTY: [u8; 16] = [
    0x7F, 0xAD, 0xB0, 0xB2, 0xB3, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xBD, 0xC3, 0xC5, 0xC6, 0xD7, 0xF0,
];

/// Страница кодов 0x20–0xFF (без отброшенных `skip`) шрифтом `font`: 7 строк по 32 кода,
/// кегль 9.
fn sym_page(font: FontDef, skip: fn(u8) -> bool) -> Page {
    let mut content = String::from("BT /F0 9 Tf");
    for row in 0..7u8 {
        let codes: Vec<u8> = (0..32u8)
            .map(|i| 0x20 + row * 32 + i)
            .filter(|&c| !skip(c))
            .collect();
        let y = 80 - 12 * u32::from(row);
        content.push_str(&format!(" 1 0 0 1 4.3 {y} Tm {} Tj", pdf_string(&codes)));
    }
    content.push_str(" ET");
    Page::new(320.0, 92.0, vec![font], content)
}

/// `/Widths` 0x20–0xFF — WX Core 14 AFM по коду встроенной кодировки, 0 у кода без строки
/// `C` (как `method/m2.py` S1-74).
fn afm_widths(afm: &str) -> String {
    let mut w = [0u32; 256];
    for line in afm.lines().filter(|l| l.starts_with("C ")) {
        let mut f = line.split(';').map(str::trim);
        let code: i32 = f.next().unwrap()[2..].trim().parse().unwrap();
        let wx = f.next().unwrap().strip_prefix("WX ").unwrap();
        if let Ok(i) = usize::try_from(code) {
            w[i] = wx.trim().parse().unwrap();
        }
    }
    let w: Vec<String> = w[32..].iter().map(u32::to_string).collect();
    format!(" /FirstChar 32 /LastChar 255 /Widths [{}]", w.join(" "))
}

/// Матрица брифа S1-74, шаг 7 (A3, A4): шрифт {Symbol, ZapfDingbats} × `/Subtype` {Type1,
/// TrueType} × `/Encoding` (6) × `/Widths` {нет, 700 ≠ AFM}, у `/Encoding` нет — ещё
/// `/Widths` = WX AFM (ревью диффа П1, Д1); флаги {4, 32, 36} при
/// `/Encoding` {нет, `/WinAnsiEncoding`}; `ABCDEF+…` с флагами 0 и 4. Эталон — с
/// символьными шрифтами в рецепте. Имя кодировки gs у подстановки Type 1 не применяет
/// (`measurements.md` S1-74, §1.1): по стандарту — равносильный файл со словарём
/// `/BaseEncoding` (его gs применяет); режима gs выбора глифа нет — чтение gs исходного
/// (имя кодировки не действует) = свой рендер той же страницы без `/Encoding`
/// ([`Case::gs_reading`]).
///
/// Сужено (`measurements.md` S1-74, §1.5; строки «Для QUEUE» в `result.md`): у `mac` —
/// без пустых мест MacRoman (свой рендер берёт там встроенную кодировку и у имени, и это
/// не равносильно словарю); у ZapfDingbats без `/Widths` — без 300 dpi (своё правило шага
/// без `/Widths` там расходится с gs на пиксель края, с `/Widths` = WX AFM — совпадает); у
/// префикса с флагом 4 — только ASCII (Liberation symbolic на 0x80–0xFF — S1-41).
fn sym() -> Vec<Case> {
    let mut v = Vec::new();
    let fonts: [(&str, &str, &str, &str, &str); 2] = [
        (
            "Symbol",
            "sym",
            include_str!("../../../ifpdf-font/fonts/symbol/Symbol.afm"),
            "65 /alpha /beta /chi /delta 97 /Alpha /Beta /Chi /Delta",
            "65 /alpha 97 /Alpha",
        ),
        (
            "ZapfDingbats",
            "zapf",
            include_str!("../../../ifpdf-font/fonts/symbol/ZapfDingbats.afm"),
            "65 /a60 /a61 /a62 /a63 97 /a10 /a29 /a30 /a31",
            "65 /a60 97 /a10",
        ),
    ];
    let widths = format!(
        " /FirstChar 32 /LastChar 255 /Widths [{}]",
        vec!["700"; 224].join(" ")
    );
    let named = |name: &str| format!("/Encoding /{name}");
    let base = |name: &str| format!("/Encoding << /Type /Encoding /BaseEncoding /{name} >>");
    for (base_font, short, afm, diff, over) in fonts {
        let afm = afm_widths(afm);
        let encodings: [(&str, String, Option<String>); 6] = [
            ("none", String::new(), None),
            (
                "win",
                named("WinAnsiEncoding"),
                Some(base("WinAnsiEncoding")),
            ),
            (
                "mac",
                named("MacRomanEncoding"),
                Some(base("MacRomanEncoding")),
            ),
            (
                "diff",
                format!("/Encoding << /Type /Encoding /Differences [{diff}] >>"),
                None,
            ),
            (
                "unknown",
                "/Encoding << /Type /Encoding /Differences [65 /pdfeNoSuchGlyph \
                 97 /pdfeNoSuchGlyph2] >>"
                    .into(),
                None,
            ),
            (
                "base-diff",
                format!(
                    "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding \
                     /Differences [{over}] >>"
                ),
                None,
            ),
        ];
        for subtype in ["Type1", "TrueType"] {
            let font = |keys: String, flags: Option<u32>| FontDef::Simple {
                subtype,
                base: base_font.into(),
                keys,
                flags,
                program: None,
            };
            let push = |v: &mut Vec<Case>,
                        name: String,
                        keys: String,
                        eq: Option<(String, String)>,
                        flags,
                        (skip, dpis): (fn(u8) -> bool, &[u32])| {
                let page = sym_page(font(keys, flags), skip);
                let mut c = case(name, &page, dpis, Expect::Match).symbolic();
                if let Some((eq, widths)) = eq {
                    c = c
                        .standard(&sym_page(font(eq, flags), skip), T1_BUILTIN)
                        .gs_reading(&sym_page(font(widths, flags), skip));
                }
                v.push(c);
            };
            let all: fn(u8) -> bool = |_| false;
            let mac: fn(u8) -> bool = |c| MAC_ROMAN_EMPTY.contains(&c);
            // Без `/Widths` у ZapfDingbats — без 300 dpi (§1.5).
            let dpis = |with_widths: bool| -> &'static [u32] {
                if with_widths || short != "zapf" {
                    &[72, 300, 600]
                } else {
                    &[72, 600]
                }
            };
            for (enc, keys, eq) in &encodings {
                let skip = if *enc == "mac" { mac } else { all };
                let mut variants = vec![("aw", ""), ("w700", widths.as_str())];
                if *enc == "none" {
                    variants.push(("wafm", afm.as_str()));
                }
                for (w, extra) in variants {
                    let name = format!("Сим-{short}-{subtype}-{enc}-{w}");
                    let eq = eq
                        .as_ref()
                        .map(|eq| (format!("{eq}{extra}"), extra.to_string()));
                    let narrow = (skip, dpis(!extra.is_empty()));
                    push(&mut v, name, format!("{keys}{extra}"), eq, None, narrow);
                }
            }
            for flags in [4u32, 32, 36] {
                for (enc, keys, eq) in encodings.iter().take(2) {
                    let name = format!("Сим-{short}-{subtype}-{enc}-f{flags}");
                    let narrow = (all, dpis(false));
                    let eq = eq.clone().map(|eq| (eq, String::new()));
                    push(&mut v, name, keys.clone(), eq, Some(flags), narrow);
                }
            }
        }
        // Префикс подмножества (Р5, A4): Liberation по флагам — тот же эталон с символьными
        // шрифтами в рецепте и без них. `/Encoding /WinAnsiEncoding`, как у случаев S1-41:
        // без `/Encoding` Liberation по флагам у gs — не StandardEncoding (вне S1-74, QUEUE).
        // С флагом 4 — только ASCII (§1.5).
        for flags in [0u32, 4] {
            let ascii: fn(u8) -> bool = if flags == 4 { |c| c > 0x7E } else { |_| false };
            let page = sym_page(
                FontDef::Simple {
                    subtype: "Type1",
                    base: format!("ABCDEF+{base_font}"),
                    keys: "/Encoding /WinAnsiEncoding".into(),
                    flags: Some(flags),
                    program: None,
                },
                ascii,
            );
            let plain = format!("Сим-{short}-prefix-f{flags}");
            v.push(case(plain.clone(), &page, &[72, 300, 600], Expect::Match).unembedded());
            v.push(
                case(
                    format!("{plain}-sym"),
                    &page,
                    &[72, 300, 600],
                    Expect::Match,
                )
                .symbolic()
                .same(&plain),
            );
        }
    }
    v
}
