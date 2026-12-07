//! Карта невстроенных (Р5), AGL и кодировки приложения D (Р6), суммы вложенных
//! файлов (A2), порог §6.2 и разложение §4.3 (A3).

use sha2::{Digest, Sha256};

use super::{face, fixture, library};
use crate::encodings::{MAC_EXPERT, MAC_ROMAN, STANDARD, SYMBOL, WIN_ANSI, ZAPF_DINGBATS};
use crate::{agl, fontmap, scale, sfnt};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Строки `SHA256SUMS` («сумма  имя») против байтов.
fn check_sums(sums: &str, read: impl Fn(&str) -> Vec<u8>) -> usize {
    let mut n = 0;
    for line in sums.lines().filter(|l| !l.trim().is_empty()) {
        let (sum, name) = line.split_once(char::is_whitespace).unwrap();
        let name = name.trim().trim_start_matches('*');
        assert_eq!(hex(&Sha256::digest(read(name))), sum, "{name}");
        n += 1;
    }
    n
}

#[test]
fn embedded_files_match_sums() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let read = |sub: &'static str| {
        let dir = dir.join(sub);
        move |name: &str| std::fs::read(dir.join(name)).unwrap()
    };
    let lib_sums = std::fs::read_to_string(dir.join("fonts/liberation-2.1.5/SHA256SUMS")).unwrap();
    assert_eq!(check_sums(&lib_sums, read("fonts/liberation-2.1.5")), 14);
    for (name, bytes) in fontmap::FILES {
        assert!(
            lib_sums.contains(&format!("{}  {name}", hex(&Sha256::digest(bytes)))),
            "{name}"
        );
    }
    let agl_sums = std::fs::read_to_string(dir.join("fonts/agl/SHA256SUMS")).unwrap();
    assert_eq!(check_sums(&agl_sums, read("fonts/agl")), 3);
    // Сумма glyphlist.txt — из брифа (Р6).
    assert!(agl_sums.contains(
        "a3b2f61ced9f3644cc0d4ecde5c59df34ca286c689d9484a43a710a81c466789  glyphlist.txt"
    ));
    // Сумма zapfdingbats.txt — файла с коммита из `fonts/agl/UPSTREAM` (S1-74, Р4).
    assert!(agl_sums.contains(
        "f6394e3cb8a447e84a1dad75d4baaf2aa7f45dc104faf369f4720e1a774ef2dc  zapfdingbats.txt"
    ));
    let fix_sums = String::from_utf8(fixture("SHA256SUMS")).unwrap();
    assert_eq!(check_sums(&fix_sums, fixture), 25);
}

/// Семейство и начертание по имени — независимо от таблицы карты.
fn expected_file(name: &str) -> String {
    let family = if name.starts_with("Helvetica") || name.starts_with("Arial") {
        "Sans"
    } else if name.starts_with("Times") {
        "Serif"
    } else if name.starts_with("Courier") {
        "Mono"
    } else {
        panic!("{name}")
    };
    let lower = name.to_lowercase();
    let bold = lower.contains("bold");
    let italic = lower.contains("italic") || lower.contains("oblique");
    let style = match (bold, italic) {
        (true, true) => "BoldItalic",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (false, false) => "Regular",
    };
    format!("Liberation{family}-{style}.ttf")
}

#[test]
fn fontmap_names_go_to_their_files() {
    let lib = library();
    let mut names = Vec::new();
    for (name, file) in fontmap::entries() {
        assert_eq!(file, expected_file(name), "{name}");
        let (found, bytes) = fontmap::lookup(name.as_bytes()).unwrap();
        assert_eq!(found, file);
        // Имя PostScript файла (name ID 6) — его основа.
        let ps: Vec<u8> = sfnt::names(bytes)
            .unwrap()
            .into_iter()
            .find(|(id, _)| *id == 6)
            .unwrap()
            .1
            .into_iter()
            .filter(|&b| b != 0)
            .collect();
        let stem = file.trim_end_matches(".ttf").trim_end_matches("-Regular");
        assert_eq!(String::from_utf8(ps).unwrap(), stem);
        assert!(face(&lib, bytes).units_per_em() > 0);
        assert!(
            !fontmap::lookup(format!("ABCDEF+{name}").as_bytes()).is_some(),
            "префикс"
        );
        names.push(name);
    }
    for base in ["Helvetica", "Times", "Courier"] {
        let styles: &[&str] = match base {
            "Times" => &["-Roman", "-Bold", "-Italic", "-BoldItalic"],
            _ => &["", "-Bold", "-Oblique", "-BoldOblique"],
        };
        for s in styles {
            assert!(names.contains(&format!("{base}{s}").as_str()), "{base}{s}");
        }
    }
    for fam in [
        "Arial",
        "ArialMT",
        "TimesNewRoman",
        "TimesNewRomanPSMT",
        "CourierNew",
        "CourierNewPSMT",
    ] {
        assert!(names.contains(&fam), "{fam}");
    }
    assert!(names.contains(&"Arial,Bold") && names.contains(&"Arial-BoldMT"));
    for out in ["Symbol", "ZapfDingbats", "Georgia", "FooBar", "helvetica"] {
        assert!(fontmap::lookup(out.as_bytes()).is_none(), "{out}");
    }
}

#[test]
fn agl_single_codes_and_uni_names() {
    let mut multi = 0;
    for line in agl::GLYPHLIST.lines().filter(|l| !l.starts_with('#')) {
        let (name, codes) = line.split_once(';').unwrap();
        let codes: Vec<u32> = codes
            .split_whitespace()
            .map(|c| u32::from_str_radix(c, 16).unwrap())
            .collect();
        if codes.len() > 1 {
            multi += 1;
            assert_eq!(agl::unicode(name.as_bytes()), None, "{name}");
        } else {
            assert_eq!(agl::unicode(name.as_bytes()), Some(codes[0]), "{name}");
        }
    }
    assert_eq!(multi, 81, "Р6: 81 строка с несколькими кодами");
    assert_eq!(agl::unicode(b"uni0416"), Some(0x416));
    assert_eq!(agl::unicode(b"uni00c0"), Some(0xC0));
    assert_eq!(agl::unicode(b"uni00C00"), None, "не 7 символов");
    assert_eq!(agl::unicode(b"Zhe"), None, "e14: AGL не знает Zhe");
    assert_eq!(agl::unicode(b"afii10023"), Some(0x401));
}

/// WinAnsi совпадает с ASCII и Latin-1 через AGL, кроме дублей примечаний 5 и 6
/// приложения D; Standard и WinAnsi в ASCII расходятся только на 0x27 и 0x60.
#[test]
fn encodings_against_ascii_and_latin1() {
    for c in (0x20..=0x7E).chain(0xA0..=0xFF) {
        let name = WIN_ANSI[c];
        let want = match c {
            0xA0 => 0x20,
            0xAD => 0x2D,
            _ => c as u32,
        };
        assert_eq!(
            agl::unicode(name.as_bytes()),
            Some(want),
            "WinAnsi {c:#x} {name}"
        );
    }
    for c in 0x20..=0x7E {
        assert_eq!(
            STANDARD[c] == WIN_ANSI[c],
            ![0x27, 0x60].contains(&c),
            "{c:#x}"
        );
    }
    assert_eq!(MAC_ROMAN[0xCA], "space", "примечание 6");
    for t in [
        &STANDARD,
        &MAC_ROMAN,
        &WIN_ANSI,
        &MAC_EXPERT,
        &SYMBOL,
        &ZAPF_DINGBATS,
    ] {
        assert!(t[..0x20].iter().all(|n| n.is_empty()));
        assert!(
            t.iter()
                .filter(|n| !n.is_empty())
                .all(|n| n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'))
        );
    }
}

/// Примечание 3 к D.2 (бриф S1-34, Р2): неиспользуемые коды WinAnsi больше 40 (восьм.)
/// повторяют `bullet` кода 225; Euro, Zcaron и zcaron (128, 142, 158) — прежние имена.
#[test]
fn winansi_note3_bullet() {
    let note3: Vec<usize> = (0o41..256)
        .filter(|&c| WIN_ANSI[c] == WIN_ANSI[0o225] && c != 0o225)
        .collect();
    assert_eq!(note3, [0o177, 0o201, 0o215, 0o217, 0o220, 0o235]);
    assert!(
        (0o41..256).all(|c| !WIN_ANSI[c].is_empty()),
        "примечание 3: пустых нет"
    );
    assert_eq!(
        [WIN_ANSI[128], WIN_ANSI[142], WIN_ANSI[158]],
        ["Euro", "Zcaron", "zcaron"]
    );
}

/// MacRoman приложения D против `mac_roman` Python в `lib10.ttf` (cmap (1,0)):
/// тот же глиф на каждом коде, кроме 0xDB (currency в PDF, Euro в Mac OS Roman —
/// примечание 1 к D.2).
#[test]
fn mac_roman_against_lib10() {
    let lib = library();
    let mut base = face(&lib, &fixture("pdfetest-sans.ttf"));
    let mut mac = face(&lib, &fixture("lib10.ttf"));
    let maps = mac.charmaps();
    let i = maps
        .iter()
        .position(|c| (c.platform_id, c.encoding_id) == (1, 0))
        .unwrap();
    mac.select_charmap(i).unwrap();
    let mut compared = 0;
    for (c, name) in MAC_ROMAN.iter().enumerate().skip(0x20) {
        let Some(u) = agl::unicode(name.as_bytes()) else {
            continue;
        };
        let want = base.char_index(u).unwrap();
        let got = mac.char_index(c as u32).unwrap();
        if c == 0xDB || c == 0xCA {
            // Примечания 1 и 6 к D.2: currency против Euro, space против NBSP.
            assert_ne!(got, want, "{c:#x}: в PDF не так, как в Mac OS Roman");
            continue;
        }
        if want != 0 {
            assert_eq!(got, want, "{c:#x} {name}");
            compared += 1;
        }
    }
    assert!(compared > 150, "{compared}");
}

/// Порог §6.2: таблица порога [`scale::bitmap_cap`] и границы e3/e3b (research/25 §6.2).
#[test]
fn bitmap_threshold() {
    for dpi in [72, 150, 300, 600] {
        assert_eq!(scale::bitmap_cap(dpi), 15_000);
    }
    assert_eq!(scale::bitmap_cap(1200), 18_000);
    assert_eq!(scale::bitmap_cap(2400), 68_400);
    assert_eq!(scale::bitmap_cap(4800), 80_000);
    // cbox с размером w×h пикселей.
    let cbox = |w: i64, h: i64| [0, 0, w * 64, h * 64];
    assert_eq!(scale::raster(319) * 371, 14_840);
    assert!(scale::is_bitmap(cbox(319, 371), 300));
    assert!(!scale::is_bitmap(cbox(321, 371), 300), "48·371 = 17 808");
    assert!(scale::is_bitmap(cbox(321, 371), 1200));
    assert!(
        !scale::is_bitmap(cbox(321, 375), 1200),
        "18 000 — уже контур"
    );
    assert!(scale::is_bitmap(cbox(512, 1067), 2400), "68 288");
    assert!(!scale::is_bitmap(cbox(128, 4279), 2400), "68 464");
    assert!(scale::is_bitmap(cbox(768, 833), 4800), "79 968");
    assert!(!scale::is_bitmap(cbox(768, 836), 4800), "80 256");
    // Рамка округляется наружу до целых пикселей.
    assert_eq!(scale::cbox_pixels([-1, -1, 64, 64]), (2, 2));
    // Кэш §9: та же формула, upper без множителя 1,5.
    assert!(scale::would_cache([96.9, 96.9], 300));
    assert!(
        scale::would_cache([200.0, 200.0], 300),
        "203 строк ≤ 10 000/32"
    );
    assert!(
        !scale::would_cache([400.0, 400.0], 300),
        "403 строки > 10 000/56"
    );
    assert!(!scale::would_cache([f64::NAN, 1.0], 300));
}

/// Разложение §4.3: шаг 7 (минимум 37,5/xr) и сохранение масштаба — высота «H»
/// в пикселях равна cap height × кегль × dpi/72 (два пути к одному ответу).
#[test]
fn decomposition_keeps_scale() {
    // 0,25 pt при 72 dpi: шаг 6 (s < 1 → 1,016), размер trunc(1,016·64) = 65.
    let s = scale::decompose([16384, 0, 0, 16384], 72, 2048);
    assert_eq!((s.size, s.xr, s.yr), (65, 72, 72));
    // 16/65536: шаг 3 (fx = 4, xr = 18), шаг 6, шаг 7 (s·xr < 35,4375 → s = 37,5/18).
    let s = scale::decompose([16, 0, 0, 16], 72, 2048);
    assert_eq!((s.size, s.xr, s.yr), (133, 18, 18));
    assert_eq!(scale::nondegenerate([0, 0, 5, 5]), [1, 0, 0, 1]);

    let lib = library();
    let mut f = face(&lib, &fixture("pdfetest-sans.ttf"));
    let gid = f.char_index(u32::from('H')).unwrap();
    let head_cap = {
        f.set_size(2048 * 64, 2048 * 64, 72, 72).unwrap();
        let l = f
            .load(
                gid,
                crate::glyph::flags(crate::Format::TrueType, false)
                    | ifpdf_freetype::LoadFlags::NO_HINTING,
            )
            .unwrap();
        (l.cbox[3] - l.cbox[1]) as f64 / 64.0 / 2048.0
    };
    for (pt, dpi) in [
        (4.0, 72),
        (12.0, 300),
        (100.0, 600),
        (700.0, 72),
        (9.0, 2400),
    ] {
        let m = (pt * 65536.0) as i64;
        let s = scale::decompose([m, 0, 0, m], dpi, 2048);
        f.set_size(s.size, s.size, s.xr, s.yr).unwrap();
        f.set_transform(s.matrix);
        let l = f
            .load(
                gid,
                crate::glyph::flags(crate::Format::TrueType, false)
                    | ifpdf_freetype::LoadFlags::NO_HINTING,
            )
            .unwrap();
        let h = (l.cbox[3] - l.cbox[1]) as f64 / 64.0;
        let want = head_cap * pt * f64::from(dpi) / 72.0;
        assert!(
            (h - want).abs() <= 0.02 * want + 1.0,
            "{pt} pt {dpi} dpi: {h} против {want}"
        );
    }
}

/// Базовые кодировки Type 3 в `ifpdf-content` (бриф S1-18, Р10) — те же таблицы
/// приложения D, что `encodings.py` пишет здесь: по каждому коду каждой кодировки.
#[test]
fn encodings_match_content() {
    use crate::encodings::{MAC_EXPERT, MAC_ROMAN, STANDARD, SYMBOL, WIN_ANSI};
    for (name, table) in [
        (&b"StandardEncoding"[..], STANDARD),
        (b"WinAnsiEncoding", WIN_ANSI),
        (b"MacRomanEncoding", MAC_ROMAN),
        (b"MacExpertEncoding", MAC_EXPERT),
        (b"SymbolEncoding", SYMBOL),
    ] {
        let content = ifpdf_content::encoding_names(name).expect("кодировка в ifpdf-content");
        let ours: Vec<Option<&str>> = table
            .iter()
            .map(|n| (!n.is_empty()).then_some(*n))
            .collect();
        assert_eq!(content, ours, "{}", String::from_utf8_lossy(name));
    }
    assert!(ifpdf_content::encoding_names(b"ZapfDingbatsEncoding").is_none());
}

/// `pdfetest-sans.ttf` с `unitsPerEm` = `upem` в `head` (смещение 18; контур тот же,
/// em меньше — глиф в em больше).
fn with_upem(mut bytes: Vec<u8>, upem: u16) -> Vec<u8> {
    let (offset, _) = sfnt::table(&bytes, b"head").unwrap().unwrap();
    bytes[offset + 18..offset + 20].copy_from_slice(&upem.to_be_bytes());
    bytes
}

/// `pdfetest-sans.ttf` с нулевой рамкой `head` (xMin…yMax, смещение 36): `FontBBox`
/// грани FreeType — нули (ревью S1-18, Н2).
fn with_zero_head_bbox(mut bytes: Vec<u8>) -> Vec<u8> {
    let (offset, _) = sfnt::table(&bytes, b"head").unwrap().unwrap();
    bytes[offset + 36..offset + 44].fill(0);
    bytes
}

/// `t1.pfb` с `/FontBBox {0 0 0 0}` в открытой части; длина та же (пробелы), сегмент
/// PFB не меняется (ревью S1-18, Н2).
fn with_zero_font_bbox(mut bytes: Vec<u8>) -> Vec<u8> {
    let old = b"{-200 -300 1300 1000}";
    let new = b"{0 0 0 0}            ";
    let at = bytes.windows(old.len()).position(|w| w == old).unwrap();
    bytes[at..at + old.len()].copy_from_slice(new);
    bytes
}

/// Числа загрузки 26.6: рамка, сдвиг и метрики; отдельно — точки контура
/// (`FT_Outline_Decompose`).
fn loaded_numbers(
    l: &ifpdf_freetype::Loaded,
    face: &mut ifpdf_freetype::Face<'_>,
) -> (Vec<i64>, Vec<i64>) {
    let m = l.metrics;
    let mut numbers = l.cbox.to_vec();
    numbers.extend(l.advance);
    numbers.extend([m.width, m.height, m.hori_bearing_x, m.hori_bearing_y]);
    let mut points = Vec::new();
    for seg in face.outline().unwrap_or_default() {
        match seg {
            ifpdf_freetype::Segment::Move(p) | ifpdf_freetype::Segment::Line(p) => points.extend(p),
            ifpdf_freetype::Segment::Conic(p, q) => {
                points.extend(p);
                points.extend(q);
            }
            ifpdf_freetype::Segment::Cubic(p, q, r) => {
                points.extend(p);
                points.extend(q);
                points.extend(r);
            }
        }
    }
    (numbers, points)
}

/// SHA-256 чисел принятых случаев `llp64_bound_is_sound` по порядку обхода (на случай —
/// число чисел и сами числа, i64 LE): выход FreeType 2.15.0 с 64-битным `FT_Long`
/// (macOS arm64; на `linux/386` с 32-битным — то же, ревью Н5). На Windows тест тем
/// самым сверяет 32-битный FreeType с 64-битным.
const LLP64_NUMBERS: &str = "b66ccdde18eb898af0b9bda69273dca087fb15d9f550e007aaaa6802c35b5f5b";

/// LLP64 (ревью диффа S1-18, Н2, Н3): где проверки LLP64 молчат — размер
/// (`crate::llp64_size`) и глиф перед загрузкой (`glyph::Llp64` в `glyph::load`), —
/// FreeType с 64-битным `FT_Long` (macOS, Linux) не выходит за 32 бита ни на входе
/// (запрос размера, матрица 16.16), ни на выходе (рамка, сдвиг, контур): значит, на
/// 32-битном `FT_Long` те же числа. Обход — матрицы символа от 1 до 2³¹ − 1 по
/// диагонали и вне её, 72, 600 и 2400 dpi; шрифты — `pdfetest-sans.ttf` с upem 2048, 64,
/// 16, 1 (у малых em контур выходит за 2³¹ при 64 битах), OpenType-CFF, Type 1 и те же
/// TrueType и Type 1 с нулевой рамкой (Н2: рамка глифа — из загрузки `NO_SCALE`, не
/// `FontBBox`). Где проверка отклоняет, отказ `Limit { what: "llp64" }` — только при 32
/// битах. Элементы матрицы за 2³¹ есть на любой платформе (Н3: произведение в
/// разложении — в Rust; через `FT_Matrix_Multiply` на LLP64 их бы не было, и ветка
/// «матрица» молчала бы). Точки контура — не дальше 2³⁰: `FT_Outline_Decompose`
/// складывает две точки для середины (ревью Н6). Числа принятых случаев и счётчики
/// закреплены (`LLP64_NUMBERS`, ревью Н5): на 32 битах сравнение «в `i32`» выполняется
/// всегда, а хеш сверяет их с 64 битами.
#[test]
fn llp64_bound_is_sound() {
    let lib = library();
    let values: [i64; 9] = [
        1,
        1 << 8,
        1 << 16,
        1 << 20,
        1 << 24,
        1 << 26,
        1 << 28,
        1 << 30,
        (1 << 31) - 1,
    ];
    let fit = |v: i64| v.unsigned_abs() <= i32::MAX as u64;
    let half = |v: i64| v.unsigned_abs() <= 1 << 30;
    let mut hash = Sha256::new();
    let sans = fixture("pdfetest-sans.ttf");
    let zero = with_zero_head_bbox(sans.clone());
    let type1 = |bytes: Vec<u8>| {
        crate::program::prepare(&bytes, crate::Key::FontFile)
            .unwrap()
            .bytes
            .to_vec()
    };
    let fonts = [
        (sans.clone(), crate::Format::TrueType),
        (with_upem(sans.clone(), 64), crate::Format::TrueType),
        (with_upem(sans.clone(), 16), crate::Format::TrueType),
        (with_upem(sans, 1), crate::Format::TrueType),
        (fixture("otf-cff.otf"), crate::Format::Cff),
        (type1(fixture("t1.pfb")), crate::Format::Type1),
        (zero.clone(), crate::Format::TrueType),
        (with_upem(zero.clone(), 64), crate::Format::TrueType),
        (with_upem(zero, 16), crate::Format::TrueType),
        (
            type1(with_zero_font_bbox(fixture("t1.pfb"))),
            crate::Format::Type1,
        ),
    ];
    let (mut checked, mut sized, mut glyphs, mut wide, mut opened) = (0, 0, 0, 0, 0);
    let (mut zeroed, mut notdef) = (0, 0);
    for (bytes, format) in fonts {
        let Ok(mut f) = ifpdf_freetype::Face::new(&lib, std::sync::Arc::from(bytes)) else {
            continue;
        };
        opened += 1;
        let (upem, bbox) = (f.units_per_em(), f.bbox());
        // «H» и глиф за `num_glyphs`: его загрузка не удаётся, `glyph::load` берёт
        // глиф 0 (§5.2) и проверяет его рамку.
        let gids = [f.char_index(u32::from('H')).unwrap(), f.num_glyphs() + 1];
        let flags = crate::glyph::flags(format, false);
        for (&gid, &a) in gids.iter().flat_map(|g| values.iter().map(move |a| (g, a))) {
            for &b in &[0, 1 << 16, 1 << 24, (1 << 31) - 1] {
                for &d in &values {
                    for dpi in [72, 600, 2400] {
                        let s = scale::decompose([a, b, 0, d], dpi, upem);
                        if !s.matrix.iter().all(|&v| fit(v)) {
                            wide += 1;
                        }
                        if crate::llp64_size(32, &s, upem).is_err() {
                            sized += 1;
                            assert!(crate::llp64_size(64, &s, upem).is_ok());
                            assert_eq!(
                                crate::llp64_size(32, &s, upem),
                                Err(crate::glyph::llp64_refusal())
                            );
                            continue;
                        }
                        let case =
                            format!("upem {upem} {bbox:?} gid {gid} [{a} {b} 0 {d}] {dpi}: {s:?}");
                        assert!(s.matrix.iter().all(|&v| fit(v)), "{case}");
                        assert!(
                            !ifpdf_freetype::request_overflows_long(s.size, s.size, s.xr, s.yr),
                            "{case}"
                        );
                        if f.set_size(s.size, s.size, s.xr, s.yr).is_err() {
                            continue;
                        }
                        f.set_transform(s.matrix);
                        let guard = |bits| crate::glyph::Llp64 {
                            bits,
                            scaled: s,
                            upem,
                        };
                        let mut untricked = false;
                        let load =
                            |f: &mut ifpdf_freetype::Face<'_>, bits, untricked: &mut bool| {
                                crate::glyph::load(f, gid, flags, untricked, Some(&guard(bits)))
                            };
                        // 64 бита: проверка FreeType не зовёт и не отказывает.
                        let plain = load(&mut f, 64, &mut untricked)
                            .unwrap_or_else(|r| panic!("{case}: {r}"))
                            .map(|l| loaded_numbers(&l, &mut f));
                        let l = match load(&mut f, 32, &mut untricked) {
                            Err(r) => {
                                assert_eq!(r, crate::glyph::llp64_refusal(), "{case}");
                                glyphs += 1;
                                if bbox == [0; 4] {
                                    zeroed += 1;
                                }
                                if gid > f.num_glyphs() {
                                    notdef += 1;
                                }
                                continue;
                            }
                            Ok(None) => continue,
                            Ok(Some(l)) => l,
                        };
                        let (numbers, points) = loaded_numbers(&l, &mut f);
                        // Проба `NO_SCALE` перед загрузкой её не меняет.
                        assert_eq!(
                            plain.as_ref(),
                            Some(&(numbers.clone(), points.clone())),
                            "{case}"
                        );
                        assert!(numbers.iter().all(|&v| fit(v)), "{case}: {numbers:?}");
                        assert!(points.iter().all(|&v| half(v)), "{case}: {points:?}");
                        hash.update(((numbers.len() + points.len()) as u64).to_le_bytes());
                        for v in numbers.iter().chain(&points) {
                            hash.update(v.to_le_bytes());
                        }
                        checked += 1;
                    }
                }
            }
        }
    }
    eprintln!(
        "LLP64: шрифтов {opened}, проверено {checked}, отклонено по размеру {sized}, \
         по глифу {glyphs} (у нулевой рамки {zeroed}, у глифа 0 {notdef}), матриц за 2³¹ \
         {wide}"
    );
    let digest = hex(&hash.finalize());
    eprintln!("LLP64: SHA-256 чисел {digest}");
    assert_eq!(opened, 9);
    assert_eq!((checked, sized, glyphs, wide), (11_782, 1_684, 3_768, 486));
    assert!(zeroed > 0 && notdef > 0);
    assert_eq!(digest, LLP64_NUMBERS);
    // Масштаб `FT_DivFix((size·res + 36)/72, upem)` за 2³¹ при допустимом ppem: при
    // upem 16 и ppem 65 535 FreeType с 64 битами запрос принимает, а 32-битный
    // `FT_Long` масштаб 4 194 240·65 536/16 не держит; при upem 2048 — держит.
    let mut f = ifpdf_freetype::Face::new(
        &lib,
        std::sync::Arc::from(with_upem(fixture("pdfetest-sans.ttf"), 16)),
    )
    .unwrap();
    f.set_size(65_535 * 64, 65_535 * 64, 72, 72).unwrap();
    let s = scale::Scaled {
        size: 65_535 * 64,
        xr: 72,
        yr: 72,
        matrix: [1, 0, 0, 1],
    };
    assert!(scale::llp64_size_overflow(&s, 16));
    assert!(!scale::llp64_size_overflow(&s, 2048));
}

/// Произведение матриц разложения §4.3 (`scale::multiply`, ревью S1-18, Н3) — в Rust,
/// как `FT_Matrix_Multiply` и `FT_MulFix` FreeType с 64-битным `FT_Long`: при 64 битах
/// равны вызову FreeType на любых входах, в том числе с заворотом; при 32 битах — там,
/// где FreeType не урезает (входы, произведения и суммы в `i32`).
#[test]
fn multiply_matches_freetype() {
    let values: [i64; 22] = [
        0,
        1,
        -1,
        3,
        -3,
        0x7fff,
        0x8000,
        -0x8000,
        0x8001,
        0x10000,
        -0x10000,
        0x1_8000,
        (1 << 31) - 1,
        -(1 << 31),
        1 << 31,
        0x1_0000_0001,
        1 << 40,
        -(1 << 47) - 1,
        0x7fff_ffff_ffff,
        1 << 62,
        i64::MAX,
        i64::MIN,
    ];
    let long64 = ifpdf_freetype::long_bits() == 64;
    let fit = |v: &i64| i32::try_from(*v).is_ok();
    let mut n = 0;
    for &a in &values {
        for &b in &values {
            let ours = scale::mul_fix(a, b);
            if long64 || [a, b, ours].iter().all(fit) {
                assert_eq!(ours, ifpdf_freetype::mul_fix(a, b), "{a} × {b}");
                n += 1;
            }
        }
    }
    // Матрицы из значений по линейному конгруэнтному ряду (зерно 1).
    let mut seed: u64 = 1;
    let mut pick = || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        values[(seed >> 33) as usize % values.len()]
    };
    let mut m = 0;
    for _ in 0..20_000 {
        let a = [pick(), pick(), pick(), pick()];
        let b = [pick(), pick(), pick(), pick()];
        let ours = scale::multiply(a, b);
        let parts = [
            scale::mul_fix(a[0], b[0]),
            scale::mul_fix(a[1], b[2]),
            scale::mul_fix(a[0], b[1]),
            scale::mul_fix(a[1], b[3]),
            scale::mul_fix(a[2], b[0]),
            scale::mul_fix(a[3], b[2]),
            scale::mul_fix(a[2], b[1]),
            scale::mul_fix(a[3], b[3]),
        ];
        let narrow = a.iter().chain(&b).chain(&parts).chain(&ours).all(fit);
        if long64 || narrow {
            assert_eq!(ours, ifpdf_freetype::matrix_multiply(a, b), "{a:?} × {b:?}");
            m += 1;
        }
    }
    eprintln!("mul_fix: {n} пар, matrix_multiply: {m} пар");
    assert!(n >= 100 && m >= 100);
}

/// Ширины из программы на LLP64 (CI 46187696178): у подготовленных Type 1 и CFF грань
/// FreeType с upem 1, и матрица ширин `METRICS_TM` при 72 dpi не должна упираться в
/// масштаб 2³¹ — иначе `metrics` отказывает на Windows. Та же проверка для TrueType.
/// 1000 pt — упирается (разложение §4.3 даёт 512 px, масштаб 2³¹).
#[test]
fn metrics_matrix_fits_llp64() {
    let lib = library();
    for (name, key) in [
        ("type1c-2048.cff", crate::Key::FontFile3Type1C),
        ("cff-nomatrix.cff", crate::Key::FontFile3Type1C),
        ("t1.pfb", crate::Key::FontFile),
        ("t1-matrix.pfb", crate::Key::FontFile),
        ("otf-cff.otf", crate::Key::FontFile3OpenType),
        ("pdfetest-sans.ttf", crate::Key::FontFile2),
    ] {
        let p = crate::program::prepare(&fixture(name), key).unwrap();
        let f = face(&lib, &p.bytes);
        let upem = f.units_per_em();
        let s = scale::decompose(crate::METRICS_TM.map(i64::from), 72, upem);
        assert_eq!(
            crate::llp64_size(32, &s, upem),
            Ok(()),
            "{name}: upem {upem}"
        );
        if upem == 1 {
            let big = scale::decompose([1000 << 16, 0, 0, 1000 << 16], 72, upem);
            assert!(scale::llp64_size_overflow(&big, upem), "{name}: {big:?}");
        }
    }
}

/// Бриф S1-78 П2а, шаг 2: FreeType получает целые части осей (§4.2: hx = trunc(rx·65 536)
/// >> 16): при `-r100.5` — 100, как при целом 100, а не 101.
#[test]
fn freetype_gets_whole_resolution() {
    use crate::Resolution;
    assert_eq!(Resolution([100.5, 100.5]).whole(), [100, 100]);
    assert_eq!(Resolution([150.9, 300.2]).whole(), [150, 300]);
    // Матрица 12 pt при 100 dpi: размер и разрешение FreeType различают 100 и 101.
    for m in [
        [12 << 16, 0, 0, 12 << 16],
        [9 << 16, 3 << 15, -(3 << 15), 9 << 16],
    ] {
        let whole = scale::decompose(m, 100, 2048);
        assert_eq!(scale::decompose(m, Resolution([100.5, 100.5]), 2048), whole);
        assert_ne!(scale::decompose(m, 101, 2048), whole, "{m:?}");
        let pair = scale::decompose(m, Resolution([150.0, 300.0]), 2048);
        assert_eq!(scale::decompose(m, Resolution([150.7, 300.2]), 2048), pair);
    }
}
