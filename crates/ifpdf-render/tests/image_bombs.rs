//! A5 брифа S1-17 (часть `ifpdf-render`): бомбы изображений через рендер при
//! `image_bytes` = `codec_memory` = 256 МиБ и калибровка веса работы у строки наклона
//! (ответ координатора (А), `review.md`). `#[ignore]`, release, по одному:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test image_bombs -- --ignored --test-threads=1
//! ```
//!
//! Пик кучи — счётным распределителем по потоку (как `ifpdf-image/tests/bombs.rs`): не
//! больше K × (`Spent::memory` + `content.memory` + `content.decoded`) + C; у отказа
//! `Spent::memory` — занятое до него. Память кодеков на C (OpenJPEG, libjpeg) идёт мимо
//! распределителя: пик RSS — снаружи, `/usr/bin/time -l <бинарник> --ignored --exact
//! <тест>`.

#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::cell::Cell;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_render::{Error, Options, Rendered, Spent, render_measured};

const K: u64 = 3;
const C: u64 = 16 << 20;
const MIB: u64 = 1 << 20;

struct Counting;

thread_local! {
    static TRACK: Cell<bool> = const { Cell::new(false) };
    static CURRENT: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

fn grow(size: usize) {
    let _ = TRACK.try_with(|track| {
        if track.get() {
            let now = CURRENT.with(|c| {
                let v = c.get() + size;
                c.set(v);
                v
            });
            PEAK.with(|p| p.set(p.get().max(now)));
        }
    });
}

fn shrink(size: usize) {
    let _ = TRACK.try_with(|track| {
        if track.get() {
            CURRENT.with(|c| c.set(c.get().saturating_sub(size)));
        }
    });
}

// SAFETY: все вызовы передаются `System` без изменений; счётчики — свои у потока, без
// выделений (`const` thread_local).
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: AllocLayout) -> *mut u8 {
        // SAFETY: контракт `GlobalAlloc::alloc` передаётся `System` как есть.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: AllocLayout) {
        // SAFETY: блок выделен этим же распределителем с тем же `layout`.
        unsafe { System.dealloc(pointer, layout) };
        shrink(layout.size());
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

struct Run {
    result: Result<Rendered, Error>,
    spent: Spent,
    content: ifpdf_content::Spent,
    peak: u64,
    elapsed: Duration,
}

fn run(bytes: &[u8], options: &Options) -> Run {
    let doc = open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    CURRENT.with(|c| c.set(0));
    PEAK.with(|p| p.set(0));
    TRACK.with(|t| t.set(true));
    let start = Instant::now();
    let (result, spent, content) = render_measured(&doc, &page, options);
    let elapsed = start.elapsed();
    TRACK.with(|t| t.set(false));
    Run {
        result,
        spent,
        content,
        peak: PEAK.with(Cell::get) as u64,
        elapsed,
    }
}

/// Умолчания рендера при `image_bytes` = `codec_memory` = 256 МиБ (бриф A5).
fn options(dpi: u32) -> Options {
    let mut o = Options::new(dpi);
    o.limits.image_bytes = 256 * MIB;
    o.limits.codec_memory = 256 * MIB;
    o
}

fn check_peak(name: &str, run: &Run) {
    let content = run.content.memory as u64 + run.content.decoded as u64;
    // `Spent::memory` — занятое и при отказе (плоскости, фильтр, выход кодека до отказа).
    let bound = K * (run.spent.memory + content) + C;
    eprintln!(
        "{name}: {:?}, пик {} КиБ, оценка рендера {} КиБ, интерпретатор {} КиБ, граница {} \
         КиБ, работа {}, распаковано {}",
        run.elapsed,
        run.peak >> 10,
        run.spent.memory >> 10,
        content >> 10,
        bound >> 10,
        run.spent.work,
        run.spent.image_work,
    );
    assert!(run.peak <= bound, "{name}: пик {} > {bound}", run.peak);
}

fn limit(name: &str, run: &Run) -> (&'static str, u64, u64) {
    match &run.result {
        Err(Error::Limit { what, need, limit }) => (what, *need, *limit),
        Err(e) => panic!("{name}: ждали render.limit, вышло {e}"),
        Ok(_) => panic!("{name}: ждали render.limit, вышло Ok"),
    }
}

/// Отказ «неготово»: метка задачи и текст вида.
fn not_ready(name: &str, run: &Run) -> Vec<(String, String)> {
    match &run.result {
        Err(Error::NotReady(missing)) => missing
            .iter()
            .flat_map(|m| m.kinds.iter().map(|k| (m.task.to_string(), k.clone())))
            .collect(),
        Err(e) => panic!("{name}: ждали render.not_ready, вышло {e}"),
        Ok(_) => panic!("{name}: ждали render.not_ready, вышло Ok"),
    }
}

/// Страница `media` с изображением 5 0 R: `content` рисует `/Im0`.
fn image_page(media: &str, content: &str, dict: &str, data: &[u8]) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = "/XObject << /Im0 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!("/Type /XObject /Subtype /Image {dict}"),
        data,
    ));
    pdf.bytes()
}

/// Поток zlib из `n` нулей: фиксированный Хаффман, литерал 0 и копии 258 байт на
/// расстоянии 1 (RFC 1951, §3.2.6); adler32 нулей — (n mod 65521) << 16 | 1.
fn zeros_zlib(n: u64) -> Vec<u8> {
    struct Bits(Vec<u8>, u64, u32);
    impl Bits {
        fn put(&mut self, value: u64, len: u32) {
            self.1 |= value << self.2;
            self.2 += len;
            while self.2 >= 8 {
                self.0.push(self.1 as u8);
                self.1 >>= 8;
                self.2 -= 8;
            }
        }
        fn code(&mut self, code: u32, len: u32) {
            let reversed = code.reverse_bits() >> (32 - len);
            self.put(u64::from(reversed), len);
        }
    }
    let mut bits = Bits(vec![0x78, 0x01], 0, 0);
    bits.put(1, 1);
    bits.put(1, 2);
    bits.code(0x30, 8);
    let mut left = n - 1;
    while left > 0 {
        let len = left.min(258);
        if len == 258 {
            bits.code(0xC5, 8);
            bits.code(0, 5);
        } else {
            for _ in 0..len {
                bits.code(0x30, 8);
            }
        }
        left -= len;
    }
    bits.code(0, 7);
    if bits.2 > 0 {
        bits.put(0, 8 - bits.2);
    }
    let mut out = bits.0;
    out.extend_from_slice(&((((n % 65521) as u32) << 16) | 1).to_be_bytes());
    out
}

const PAGE: &str = "0 0 10 10";
const FULL: &str = "q 10 0 0 10 0 0 cm /Im0 Do Q";

/// XObject 2^31 × 1 без фильтра, 10 байт: Г «данных меньше» (вид «Илья»), W·H не
/// выделяется; «черновик» — `Ok`, как gs.
#[test]
#[ignore]
fn short_data_of_huge_width_is_repair() {
    let bytes = image_page(
        PAGE,
        FULL,
        "/Width 2147483648 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[0; 10],
    );
    let r = run(&bytes, &options(72));
    let kinds = not_ready("2^31 × 1", &r);
    assert!(kinds.iter().any(|(task, _)| task == "Ilya"), "{kinds:?}");
    check_peak("2^31 × 1", &r);
    let mut draft = options(72);
    draft.draft = true;
    let r = run(&bytes, &draft);
    assert!(r.result.is_ok(), "{:?}", r.result.err());
    check_peak("2^31 × 1, черновик", &r);
}

/// Flate-серое 32 769 × 32 768 при 256 МиБ — `Limit image_bytes` до распаковки; при
/// 2 ГиБ — `Ok` потоком.
#[test]
#[ignore]
fn flate_gray_over_image_bytes() {
    let (w, h) = (32_769u64, 32_768u64);
    let data = zeros_zlib(w * h);
    let bytes = image_page(
        PAGE,
        FULL,
        &format!(
            "/Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode"
        ),
        &data,
    );
    let r = run(&bytes, &options(72));
    assert_eq!(
        limit("32 769 × 32 768", &r),
        ("image_bytes", w * h, 256 * MIB)
    );
    assert!(r.elapsed < Duration::from_millis(100), "{:?}", r.elapsed);
    check_peak("32 769 × 32 768 при 256 МиБ", &r);
    let mut o = options(72);
    o.limits.image_bytes = 2 << 30;
    let r = run(&bytes, &o);
    assert!(r.result.is_ok(), "{:?}", r.result.err());
    assert!(r.peak < 100 * MIB, "пик {}", r.peak);
    check_peak("32 769 × 32 768 при 2 ГиБ", &r);
}

/// Flate с PNG-предиктором 16 000 × 16 000 (теги 0 и нули) — `Ok` потоком.
#[test]
#[ignore]
fn png_predictor_streams() {
    let n = 16_000u64;
    let bytes = image_page(
        PAGE,
        FULL,
        &format!(
            "/Width {n} /Height {n} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter \
             /FlateDecode /DecodeParms << /Predictor 15 /Columns {n} >>"
        ),
        &zeros_zlib(n * (n + 1)),
    );
    let r = run(&bytes, &options(72));
    assert!(r.result.is_ok(), "{:?}", r.result.err());
    assert!(r.peak < 100 * MIB, "пик {}", r.peak);
    check_peak("PNG 16 000²", &r);
}

/// Кодовый поток `gray8_raw.j2k` с подменёнными полями SIZ (T.800, A.5.1).
fn with_siz(width: u32, height: u32, tile: (u32, u32), components: u16) -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-jpx/tests/fixtures/gray8_raw.j2k"
    );
    let base = std::fs::read(path).unwrap();
    assert_eq!(&base[..4], &[0xFF, 0x4F, 0xFF, 0x51]);
    let lsiz = u16::from_be_bytes([base[4], base[5]]) as usize;
    let rest = &base[4 + lsiz..];
    let mut siz = vec![0, 0];
    for v in [width, height, 0, 0, tile.0, tile.1, 0, 0] {
        siz.extend_from_slice(&v.to_be_bytes());
    }
    siz.extend_from_slice(&components.to_be_bytes());
    for _ in 0..components {
        siz.extend_from_slice(&[7, 1, 1]);
    }
    let mut out = vec![0xFF, 0x4F, 0xFF, 0x51];
    out.extend_from_slice(&((siz.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&siz);
    out.extend_from_slice(rest);
    out
}

/// Кодовый поток в коробках JP2 (T.800, приложение I): сигнатура, `ftyp`, `jp2h` с
/// `ihdr` и `colr` 17, `jp2c` — сырой J2K с `/ColorSpace` у gs не повторён (R7+, М4).
fn jp2(codestream: &[u8], width: u32, height: u32, components: u16) -> Vec<u8> {
    let boxed = |kind: &[u8; 4], payload: &[u8]| {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    };
    let mut ihdr = height.to_be_bytes().to_vec();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&components.to_be_bytes());
    ihdr.extend_from_slice(&[7, 7, 0, 0]);
    let colr = [1, 0, 0, 0, 0, 0, 17];
    let jp2h = [boxed(b"ihdr", &ihdr), boxed(b"colr", &colr)].concat();
    let mut out = boxed(b"jP  ", &[0x0D, 0x0A, 0x87, 0x0A]);
    out.extend(boxed(b"ftyp", b"jp2 \0\0\0\0jp2 "));
    out.extend(boxed(b"jp2h", &jp2h));
    out.extend(boxed(b"jp2c", codestream));
    out
}

/// JPX: SIZ 2^30 × 2^30; 1 × 1 с 16 384 компонентами; 65 535 плиток — `Limit` до
/// разжатия или Г битого потока; изображение не рисуется.
#[test]
#[ignore]
fn jpx_header_bombs() {
    for (name, data) in [
        (
            "SIZ 2^30²",
            jp2(
                &with_siz(1 << 30, 1 << 30, (1 << 30, 1 << 30), 1),
                1 << 30,
                1 << 30,
                1,
            ),
        ),
        (
            "16 384 компоненты",
            jp2(&with_siz(1, 1, (1, 1), 16_384), 1, 1, 16_384),
        ),
        (
            "65 535 плиток",
            jp2(&with_siz(65_535, 1, (1, 1), 1), 65_535, 1, 1),
        ),
    ] {
        let bytes = image_page(
            PAGE,
            FULL,
            "/Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /JPXDecode",
            &data,
        );
        let r = run(&bytes, &options(72));
        eprintln!(
            "{name}: {}",
            r.result
                .as_ref()
                .err()
                .map_or("Ok".into(), |e| e.to_string())
        );
        match &r.result {
            Err(Error::Limit { what, .. }) => {
                assert!(
                    ["image_bytes", "codec_memory"].contains(what),
                    "{name}: {what}"
                );
            }
            Err(Error::NotReady(_)) => {
                let kinds = not_ready(name, &r);
                assert!(
                    kinds.iter().any(|(task, _)| task == "Ilya"),
                    "{name}: {kinds:?}"
                );
            }
            other => panic!("{name}: {other:?}"),
        }
        assert!(
            r.elapsed < Duration::from_secs(1),
            "{name}: {:?}",
            r.elapsed
        );
        check_peak(name, &r);
    }
}

/// JPEG из одних заголовков: DQT из единиц, SOF `sof` с серой компонентой, DHT, SOS
/// первого скана DC у прогрессивного, EOI (как `ifpdf-image/tests/bombs.rs`).
fn bare_jpeg(sof: u8, width: u16, height: u16) -> Vec<u8> {
    let mut j = vec![0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00];
    j.extend_from_slice(&[1u8; 64]);
    j.extend_from_slice(&[0xFF, sof, 0x00, 11, 8]);
    j.extend_from_slice(&height.to_be_bytes());
    j.extend_from_slice(&width.to_be_bytes());
    j.extend_from_slice(&[1, 1, 0x11, 0x00]);
    for class in [0x00u8, 0x10] {
        j.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, class, 1]);
        j.extend_from_slice(&[0u8; 15]);
        j.push(0);
    }
    j.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00]);
    j.extend_from_slice(if sof == 0xC2 { &[0, 0, 0] } else { &[0, 63, 0] });
    j.extend_from_slice(&[0xFF, 0xD9]);
    j
}

/// JPEG 65 500 × 65 500 прогрессивный — `Limit image_bytes` фасада (словарь 16 × 16).
#[test]
#[ignore]
fn dct_progressive_is_facade_limit() {
    let bytes = image_page(
        PAGE,
        FULL,
        "/Width 16 /Height 16 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode",
        &bare_jpeg(0xC2, 65_500, 65_500),
    );
    let r = run(&bytes, &options(72));
    assert_eq!(
        limit("JPEG 65 500²", &r),
        ("image_bytes", 65_500 * 65_500, 256 * MIB)
    );
    assert!(r.elapsed < Duration::from_millis(100), "{:?}", r.elapsed);
    check_peak("JPEG 65 500²", &r);
}

/// JBIG2: страница 2^32 − 1 по сторонам — R7+ по просмотру сегментов.
#[test]
#[ignore]
fn jbig2_huge_page_is_r7_plus() {
    let mut info = u32::MAX.to_be_bytes().to_vec();
    info.extend_from_slice(&u32::MAX.to_be_bytes());
    info.extend_from_slice(&[0; 11]);
    let mut data = 0u32.to_be_bytes().to_vec();
    data.extend_from_slice(&[48, 0, 1]);
    data.extend_from_slice(&(info.len() as u32).to_be_bytes());
    data.extend_from_slice(&info);
    let bytes = image_page(
        PAGE,
        "0 0 0 1 k q 10 0 0 10 0 0 cm /Im0 Do Q",
        "/Width 8 /Height 1 /ImageMask true /Filter /JBIG2Decode",
        &data,
    );
    let r = run(&bytes, &options(72));
    let kinds = not_ready("JBIG2 2^32 − 1", &r);
    assert!(
        kinds
            .iter()
            .any(|(task, kind)| task.starts_with("R7+") && kind.contains("65 535")),
        "{kinds:?}"
    );
    check_peak("JBIG2 2^32 − 1", &r);
}

fn jbig2_segment(number: u32, kind: u8, data: &[u8]) -> Vec<u8> {
    let mut out = number.to_be_bytes().to_vec();
    out.extend_from_slice(&[kind, 0, 1]);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// Поток JBIG2: страница n × n и область generic n × n — тело области фикстуры
/// `ifpdf-image` с TPGDON и подменённым размером (проба ревьюера p4): декодер дочитывает
/// поток единицами и отдаёт страницу целиком.
fn jbig2_generic(n: u32) -> Vec<u8> {
    let mut info = n.to_be_bytes().to_vec();
    info.extend_from_slice(&n.to_be_bytes());
    info.extend_from_slice(&[0; 11]);
    let mut data = jbig2_segment(0, 48, &info);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-image/tests/fixtures/generic_template0_custom_at_tpgdon.jb2"
    );
    let fixture = std::fs::read(path).unwrap();
    let field = |at: usize| u32::from_be_bytes(fixture[at..at + 4].try_into().unwrap()) as usize;
    let at = 11 + field(7);
    let mut body = fixture[at + 11..at + 11 + field(at + 7)].to_vec();
    body[..4].copy_from_slice(&n.to_be_bytes());
    body[4..8].copy_from_slice(&n.to_be_bytes());
    data.extend_from_slice(&jbig2_segment(1, 38, &body));
    data
}

/// Выход кодека — в `Spent::memory` и под `memory` до строк (ревью диффа части 3, п. 2):
/// JBIG2 4096² (2 МиБ) и JPX 8192 × 4096 серое (32 МиБ, `method/jpx_big.py`) —
/// `Limit memory` при `memory` 1 МиБ и 16 МиБ, в умолчаниях — `Ok` с пиком под оценкой.
#[test]
#[ignore]
fn codec_output_counts_in_memory() {
    let jbig2 = image_page(
        PAGE,
        "0 0 0 1 k q 1 0 0 1 4 4 cm /Im0 Do Q",
        "/Width 4096 /Height 4096 /ImageMask true /Filter /JBIG2Decode",
        &jbig2_generic(4096),
    );
    let jpx = image_page(
        PAGE,
        "q 1 0 0 1 4 4 cm /Im0 Do Q",
        "/Width 8192 /Height 4096 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /JPXDecode",
        include_bytes!("fixtures/jpx_gray8_8192x4096.jp2"),
    );
    for (name, bytes, output, small) in [
        ("JBIG2 4096²", &jbig2, 4096 * 512, MIB),
        ("JPX 8192 × 4096", &jpx, 8192 * 4096, 16 * MIB),
    ] {
        let mut o = options(72);
        o.limits.memory = small;
        let r = run(bytes, &o);
        let (what, need, _) = limit(name, &r);
        assert_eq!(what, "memory", "{name}");
        assert!(need >= output, "{name}: {need}");
        assert!(r.peak < output, "{name}: выход выделен, пик {}", r.peak);
        check_peak(name, &r);
        let r = run(bytes, &options(72));
        assert!(r.result.is_ok(), "{name}: {:?}", r.result.err());
        assert!(r.spent.memory >= output, "{name}: {}", r.spent.memory);
        check_peak(name, &r);
    }
}

/// Строка входа фильтра `/Interpolate` (ревью диффа части 3, п. 1). Indexed с базой
/// DeviceN из 32 красок, W = 2^20 в 1 000 пикселях целиком: вход 64 МиБ сверх весов
/// 32 МиБ при `memory` 64 МиБ — `Limit memory` до выделения строки. Серое 1 бит,
/// W = 2^24 в 1 000 пикселях, видно 10: строка — только отсчёты весов видимых столбцов,
/// `Ok` с пиком меньше `memory` 16 МиБ (строкой целиком было бы 32 МиБ).
#[test]
#[ignore]
fn interpolate_input_row_counts_in_memory() {
    let names: String = (0..32).map(|i| format!("/S{i} ")).collect();
    let pops = "pop ".repeat(28);
    let domain = "0 1 ".repeat(32);
    let w = 1u32 << 20;
    let mut pdf = Pdf::new("0 0 1000 10", "q 1000 0 0 10 0 0 cm /Im0 Do Q");
    pdf.resources = "/XObject << /Im0 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height 1 /BitsPerComponent 8 \
             /Interpolate true /ColorSpace [/Indexed [/DeviceN [{names}] /DeviceCMYK 6 0 R] 0 \
             <{}>]",
            "40".repeat(32)
        ),
        &vec![0u8; w as usize],
    ));
    pdf.objects.push(stream(
        &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
        format!("{{ {pops}}}").as_bytes(),
    ));
    let mut o = options(72);
    o.limits.memory = 64 * MIB;
    let r = run(&pdf.bytes(), &o);
    let (what, need, _) = limit("Indexed DeviceN-32", &r);
    assert_eq!(what, "memory");
    let row = u64::from(w) * 32 * 2;
    assert!(need > row, "{need}");
    assert!(r.peak < row, "строка выделена: пик {}", r.peak);
    check_peak("Indexed DeviceN-32", &r);

    let w = 1u32 << 24;
    let bytes = image_page(
        PAGE,
        "q 1000 0 0 10 0 0 cm /Im0 Do Q",
        &format!(
            "/Width {w} /Height 1 /BitsPerComponent 1 /ColorSpace /DeviceGray /Interpolate true"
        ),
        &vec![0x55u8; (w / 8) as usize],
    );
    let mut o = options(72);
    o.limits.memory = 16 * MIB;
    let r = run(&bytes, &o);
    assert!(r.result.is_ok(), "{:?}", r.result.err());
    assert!(r.spent.memory <= 16 * MIB, "{}", r.spent.memory);
    assert!(r.peak < 16 * MIB, "пик {}", r.peak);
    check_peak("1 бит W = 2^24", &r);
}

/// Работа кодеков и увеличения маски (ревью диффа части 3, п. 3). JBIG2 4096² (страница и
/// регион) и CCITT G4 4096² белых строк списывают в `image_work` пиксели, а не байты
/// выхода, до разжатия: предел на единицу меньше итога — `Limit image_work` без
/// разжатия. Увеличение маски 64² при s = 5 — 16·w·h в `work` до строк. Печать — нс на
/// единицу у JBIG2, CCITT и Flate (калибровка, `measurements.md`).
#[test]
#[ignore]
fn codec_work_is_pixels() {
    let n = 4096u64;
    let jbig2 = image_page(
        PAGE,
        "0 0 0 1 k q 1 0 0 1 4 4 cm /Im0 Do Q",
        "/Width 4096 /Height 4096 /ImageMask true /Filter /JBIG2Decode",
        &jbig2_generic(4096),
    );
    let ccitt = image_page(
        PAGE,
        "0 0 0 1 k q 1 0 0 1 4 4 cm /Im0 Do Q",
        "/Width 4096 /Height 4096 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 \
         /Columns 4096 /Rows 4096 >>",
        &[0xFF; 512],
    );
    let flate = image_page(
        PAGE,
        "q 1 0 0 1 4 4 cm /Im0 Do Q",
        "/Width 8192 /Height 4096 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode",
        &zeros_zlib(8192 * 4096),
    );
    for (name, bytes, pixels) in [
        ("JBIG2 4096²", &jbig2, 4 * n * n),
        ("CCITT 4096²", &ccitt, n * n),
        ("Flate 8192 × 4096", &flate, 0),
    ] {
        let ok = run(bytes, &options(72));
        assert!(ok.result.is_ok(), "{name}: {:?}", ok.result.err());
        assert!(
            ok.spent.image_work >= pixels,
            "{name}: {}",
            ok.spent.image_work
        );
        eprintln!(
            "{name}: {:?}, {:.2} нс на единицу image_work",
            ok.elapsed,
            ok.elapsed.as_nanos() as f64 / ok.spent.image_work as f64
        );
        if pixels == 0 {
            continue;
        }
        let mut o = options(72);
        o.limits.image_work = ok.spent.image_work - 1;
        let r = run(bytes, &o);
        assert_eq!(limit(name, &r).0, "image_work");
        assert!(r.elapsed * 10 < ok.elapsed, "{name}: {:?}", r.elapsed);
        check_peak(name, &r);
    }
    let bytes = image_page(
        "0 0 330 330",
        "0 0 0 1 k q 320 0 0 320 0 0 cm /Im0 Do Q",
        "/Width 64 /Height 64 /ImageMask true /Interpolate true",
        &[0x5A; 8 * 64],
    );
    let ok = run(&bytes, &options(72));
    assert!(ok.result.is_ok(), "{:?}", ok.result.err());
    assert!(ok.spent.work >= 16 * 64 * 64, "{}", ok.spent.work);
    let mut o = options(72);
    o.limits.work = 16 * 64 * 64 - 1;
    let r = run(&bytes, &o);
    assert_eq!(limit("увеличение маски 64²", &r).0, "work");
    assert_eq!(r.spent.image_work, 0, "строки прочитаны до отказа");
}

/// Спуск полос (ревью диффа части 3, п. 3; случай A8): N повторов одного JPX на листе
/// разжимаются N раз — кеша разжатого нет (строка очереди), `image_work` растёт в N раз.
/// Печать — время на N = 1 и 4.
#[test]
#[ignore]
fn jpx_repeats_decode_each_time() {
    let mut works = Vec::new();
    for reps in [1u64, 4] {
        let content = "q 1 0 0 1 4 4 cm /Im0 Do Q ".repeat(reps as usize);
        let bytes = image_page(
            PAGE,
            &content,
            "/Width 8192 /Height 4096 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter \
             /JPXDecode",
            include_bytes!("fixtures/jpx_gray8_8192x4096.jp2"),
        );
        let r = run(&bytes, &options(72));
        assert!(r.result.is_ok(), "{reps}: {:?}", r.result.err());
        eprintln!("JPX 8192 × 4096 × {reps}: {:?}", r.elapsed);
        works.push((reps, r.spent.image_work));
    }
    assert_eq!(works[1].1, works[0].1 * works[1].0, "{works:?}");
}

/// Обтравка гребёнкой (ревью диффа части 3, п. 4): изображение 1 600 × 1 000 в 1:1 под
/// гребёнками из 4, 100, 400 и 800 полос той же площади — отрезок строки ищется поиском.
/// Время изображения — за вычетом того же листа с изображением в 1 pt (разбор и
/// обтравка): у 800 полос не больше 2 × у 100 (перебором полос строки оно растёт с их
/// числом). Серое ближайшим соседом (`span`) и `ImageMask` с `/Interpolate` при s = 1,6
/// (`inside`). Печать — время.
#[test]
#[ignore]
fn comb_clip_is_searched() {
    let comb = |bands: u32| -> String {
        let step = 1600 / bands;
        (0..bands)
            .map(|i| format!("{} 0 {} 1000 re ", i * step, step / 2))
            .collect::<String>()
            + "W n "
    };
    let mut rng = Lcg(0x5117_0035);
    let gray: Vec<u8> = (0..1600 * 1000).map(|_| rng.below(256) as u8).collect();
    let mask: Vec<u8> = (0..125 * 625).map(|_| rng.below(256) as u8).collect();
    for (name, dict, data, pre) in [
        (
            "серое 1 600 × 1 000",
            "/Width 1600 /Height 1000 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &gray,
            "",
        ),
        (
            "ImageMask 1 000 × 625, /Interpolate",
            "/Width 1000 /Height 625 /ImageMask true /Interpolate true",
            &mask,
            "0 0 0 1 k ",
        ),
    ] {
        let mut times = Vec::new();
        for bands in [4, 100, 400, 800] {
            let time = |cm: &str| {
                let content = format!("{pre}{}q {cm} cm /Im0 Do Q", comb(bands));
                let r = run(
                    &image_page("0 0 1600 1000", &content, dict, data),
                    &options(72),
                );
                assert!(r.result.is_ok(), "{name}: {:?}", r.result.err());
                r.elapsed
            };
            let (full, base) = (time("1600 0 0 1000 0 0"), time("1 0 0 1 0 0"));
            eprintln!("{name}, {bands} полос: {full:?}, без изображения {base:?}");
            times.push(full.saturating_sub(base));
        }
        assert!(times[3] < times[1] * 2, "{name}: {times:?}");
    }
}

/// CCITT `/Columns` 2^31 — `Limit codec_memory`; предиктор `/Columns` 2^31 — `Limit` до
/// выделения.
#[test]
#[ignore]
fn ccitt_and_predictor_columns_are_limits() {
    let bytes = image_page(
        PAGE,
        "0 0 0 1 k q 10 0 0 10 0 0 cm /Im0 Do Q",
        "/Width 8 /Height 1 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 \
         /Columns 2147483648 >>",
        &[0; 4],
    );
    let r = run(&bytes, &options(72));
    assert_eq!(limit("CCITT 2^31", &r).0, "codec_memory");
    check_peak("CCITT 2^31", &r);
    let bytes = image_page(
        PAGE,
        FULL,
        "/Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode \
         /DecodeParms << /Predictor 15 /Columns 2147483648 >>",
        &zeros_zlib(16),
    );
    let r = run(&bytes, &options(72));
    limit("предиктор 2^31", &r);
    check_peak("предиктор 2^31", &r);
}

/// `ImageMask` 2^14 × 2^14, `/Interpolate`, s = 2,5 — `Limit` до увеличения ×16 (4w × 4h
/// = 2^32 отсчётов маски).
#[test]
#[ignore]
fn huge_interpolated_stencil_is_limit_before_upscale() {
    let n = 1u64 << 14;
    let bytes = image_page(
        "0 0 100 100",
        "0 0 0 1 k q 40960 0 0 40960 0 0 cm /Im0 Do Q",
        &format!("/Width {n} /Height {n} /ImageMask true /Interpolate true /Filter /FlateDecode"),
        &zeros_zlib(n * n / 8),
    );
    let r = run(&bytes, &options(72));
    let (what, need, _) = limit("ImageMask 2^14²", &r);
    eprintln!("ImageMask 2^14², /Interpolate: {what}, нужно {need}");
    assert!(r.elapsed < Duration::from_millis(100), "{:?}", r.elapsed);
    check_peak("ImageMask 2^14²", &r);
}

/// Изображение 1 × 1, `Do` × 10^6 — память рендера та же, что у одного `Do`; `Ok` или
/// `Limit` операторов.
#[test]
#[ignore]
fn million_draws_keep_memory() {
    let draw = |n: usize| {
        let content = "q 10 0 0 10 0 0 cm /Im0 Do Q ".repeat(n);
        let bytes = image_page(
            PAGE,
            &content,
            "/Width 1 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8",
            &[10, 20, 30, 40],
        );
        run(&bytes, &options(72))
    };
    let one = draw(1);
    assert!(one.result.is_ok(), "{:?}", one.result.err());
    let r = draw(1_000_000);
    match &r.result {
        Ok(_) => {}
        Err(Error::Limit { what, .. }) => eprintln!("10^6 Do: Limit {what}"),
        Err(e) => panic!("{e}"),
    }
    assert_eq!(r.spent.memory, one.spent.memory);
    check_peak("1 × 1, Do × 10^6", &r);
}

/// 16 000 × 16 000 Flate-серое на 1 pt — `Ok` или `Limit image_work`; время — в отчёте.
#[test]
#[ignore]
fn big_image_on_one_point() {
    let n = 16_000u64;
    let bytes = image_page(
        PAGE,
        "q 1 0 0 1 4 4 cm /Im0 Do Q",
        &format!(
            "/Width {n} /Height {n} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode"
        ),
        &zeros_zlib(n * n),
    );
    let r = run(&bytes, &options(72));
    match &r.result {
        Ok(_) => {}
        Err(Error::Limit { what, .. }) => assert_eq!(*what, "image_work"),
        Err(e) => panic!("{e}"),
    }
    check_peak("16 000² на 1 pt", &r);
}

/// 1 × 1 на всю страницу A0 при 600 dpi, `Do` × 10^4 — `Limit pixels`.
#[test]
#[ignore]
fn full_page_draws_hit_pixel_limit() {
    let content = "q 2383.94 0 0 3370.39 0 0 cm /Im0 Do Q ".repeat(10_000);
    let bytes = image_page(
        "0 0 2383.94 3370.39",
        &content,
        "/Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[128],
    );
    let r = run(&bytes, &options(600));
    assert_eq!(limit("A0 × 10^4", &r).0, "pixels");
    check_peak("A0 × 10^4", &r);
}

/// Матрица `cm`: поворот на `deg` и масштаб `s` вокруг (tx, ty).
fn rot(deg: f64, sx: f64, sy: f64, tx: f64, ty: f64) -> String {
    let (s, c) = deg.to_radians().sin_cos();
    format!(
        "{:.6} {:.6} {:.6} {:.6} {tx} {ty}",
        c * sx,
        s * sx,
        -s * sy,
        c * sy
    )
}

/// Время на единицу работы страницы, нс: наклонная строка `ImageMask` против заливок с
/// кривыми (A8 S1-14: тяжёлая синтетика — заливки). Вес единицы у наклона (ответ
/// координатора (А)) подобран так, чтобы предел `work` = 2^34 значил одно время у обоих.
fn ns_per_unit(r: &Run) -> f64 {
    r.elapsed.as_nanos() as f64 / r.spent.work.max(1) as f64
}

fn skew_run(width: u64) -> Run {
    let bytes = image_page(
        "0 0 10 10",
        &format!("0 0 0 1 k q {} cm /Im0 Do Q", rot(30.0, 1.0, 1.0, 4.0, 4.0)),
        &format!("/Width {width} /Height 1 /ImageMask true /Filter /FlateDecode"),
        &zeros_zlib(width.div_ceil(8)),
    );
    run(&bytes, &options(72))
}

fn fills_run() -> Run {
    // 2 000 кругов из 4 кривых радиусом 150 pt на A4 при 600 dpi.
    let mut content = String::from("0 0 0 1 k ");
    for i in 0..2_000 {
        let (x, y, r) = (
            100.0 + f64::from((i * 37) % 400),
            100.0 + f64::from((i * 53) % 640),
            150.0,
        );
        let k = 0.5523 * r;
        content.push_str(&format!(
            "{} {y} m {} {} {} {} {x} {} c {} {} {} {} {} {y} c {} {} {} {} {x} {} c {} {} {} {} {} {y} c f ",
            x + r,
            x + r, y + k, x + k, y + r, y + r,
            x - k, y + r, x - r, y + k, x - r,
            x - r, y - k, x - k, y - r, y - r,
            x + k, y - r, x + r, y - k, x + r,
        ));
    }
    run(&page_of("0 0 595 842", &content), &options(600))
}

fn page_of(media: &str, content: &str) -> Vec<u8> {
    Pdf::new(media, content).bytes()
}

/// Заливки почти без пикселей: 200 зигзагов по 4 000 вершин на 10 × 10 pt при 72 dpi —
/// работа (рёбра и записи строк) без покраски, как у наклона вне страницы.
fn zigzag_run() -> Run {
    let mut content = String::from("0 0 0 1 k ");
    for i in 0..200 {
        let y0 = 1.0 + f64::from(i % 8);
        content.push_str(&format!("0.5 {y0} m "));
        for v in 0..4_000 {
            let x = 0.5 + 9.0 * f64::from(v) / 4_000.0;
            let y = y0 + if v % 2 == 0 { 0.6 } else { 0.0 };
            content.push_str(&format!("{x:.4} {y} l "));
        }
        content.push_str("h f ");
    }
    run(&page_of("0 0 10 10", &content), &options(72))
}

/// Калибровка веса работы у наклона (ответ координатора (А)): нс на единицу у наклонной
/// строки `ImageMask` (отсчёты мельче пикселя — работа почти без пикселей) против заливок
/// почти без пикселей (зигзаги) и тяжёлых заливок с кривыми (A8 S1-14). Вес 1 верен,
/// если наклон не дороже заливок без пикселей больше чем вчетверо. Числа — в отчёт.
#[test]
#[ignore]
fn skew_work_weight_matches_fills() {
    let skew = skew_run(20_000_000);
    assert!(skew.result.is_ok(), "{:?}", skew.result.err());
    let light = zigzag_run();
    assert!(light.result.is_ok(), "{:?}", light.result.err());
    let heavy = fills_run();
    assert!(heavy.result.is_ok(), "{:?}", heavy.result.err());
    let (s, l, h) = (ns_per_unit(&skew), ns_per_unit(&light), ns_per_unit(&heavy));
    let full = |ns: f64| ns * (1u64 << 34) as f64 / 1e9;
    eprintln!(
        "наклон: {:?}, работа {}, {s:.2} нс/ед. (2^34 — {:.0} с); зигзаги: {:?}, работа {}, \
         {l:.2} нс/ед. ({:.0} с); кривые A4 600 dpi: {:?}, работа {}, {h:.2} нс/ед. ({:.0} с)",
        skew.elapsed,
        skew.spent.work,
        full(s),
        light.elapsed,
        light.spent.work,
        full(l),
        heavy.elapsed,
        heavy.spent.work,
        full(h),
    );
    assert!(
        s <= 4.0 * l,
        "наклон {s:.2} нс/ед. > 4 × заливки без пикселей {l:.2}"
    );
}
