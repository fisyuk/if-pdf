//! A5 брифа S1-17 (часть `ifpdf-image`): бомбы при `image_bytes` = `codec_memory` =
//! 256 МиБ. `#[ignore]`, release: `cargo test --release -p ifpdf-image --test bombs --
//! --ignored`. Пик кучи — счётным распределителем по потоку: тесты идут параллельно,
//! `ifpdf-image` своих потоков не заводит.
mod common;

use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use common::*;
use ifpdf_image::{Error, Limits};

/// Считает выделения только того потока, где включён счёт (`peak_of`): выделения чужих
/// потоков — других тестов и самого libtest — в пик не входят (как
/// `ifpdf-plates/tests/rules.rs`; строка очереди S1-16 2026-11-29).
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

/// Пик выделений этого потока за `f`, байт.
fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    CURRENT.with(|c| c.set(0));
    PEAK.with(|p| p.set(0));
    TRACK.with(|t| t.set(true));
    let value = f();
    TRACK.with(|t| t.set(false));
    (value, PEAK.with(Cell::get))
}

/// Пик потока — только его выделения: свой 1 МиБ входит в пик, а 1 МиБ чужого потока
/// внутри окна замера не входит.
#[test]
fn peak_is_of_the_measuring_thread_only() {
    let (len, own) = peak_of(|| std::hint::black_box(vec![1u8; 1 << 20]).len());
    assert!(own >= len, "свой блок {len} байт, пик {own}");
    let go = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let other = s.spawn(|| {
            while !go.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
            let block = std::hint::black_box(vec![1u8; 1 << 20]);
            done.store(true, Ordering::Release);
            block.len()
        });
        let ((), peak) = peak_of(|| {
            go.store(true, Ordering::Release);
            while !done.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
        });
        assert_eq!(other.join().unwrap(), 1 << 20);
        assert_eq!(peak, 0, "выделено {peak} байт");
    });
}

const MIB: u64 = 1 << 20;

fn limits(image_bytes: u64) -> Limits {
    Limits {
        image_bytes,
        codec_memory: 256 * MIB,
    }
}

/// Поток zlib из `n` нулей: фиксированный Хаффман, литерал 0 и копии 258 байт на
/// расстоянии 1 (RFC 1951, §3.2.6); сумма adler32 нулей — (n mod 65521) << 16 | 1.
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
        if len < 3 {
            for _ in 0..len {
                bits.code(0x30, 8);
            }
        } else if len == 258 {
            bits.code(0xC5, 8);
            bits.code(0, 5);
        } else {
            // Длины 3…257 одним литералом-нулём на байт: проще и всё равно мало.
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

#[test]
#[ignore]
fn flate_gray_over_image_bytes_is_limit_before_decode() {
    let (error, used) = peak_of(|| {
        xobject_with(
            b"/Width 32769 /Height 32768 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode",
            &zeros_zlib(32_769 * 32_768),
            &[],
            &limits(256 * MIB),
        )
        .err()
        .unwrap()
    });
    assert!(
        matches!(
            error,
            Error::Limit {
                what: "image_bytes",
                ..
            }
        ),
        "{error}"
    );
    assert!(used < 64 << 20, "пик {used}");
}

/// Строки XObject без хранения: число строк и пик кучи открытия и строк.
fn count_rows(dict: &[u8], data: &[u8], limits: &Limits) -> (u32, usize) {
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(
            11,
            stream(
                &[b"/Type /XObject /Subtype /Image ".as_slice(), dict].concat(),
                data,
            ),
        )],
    );
    let doc = open(&bytes);
    let image = images(&doc).remove(0);
    peak_of(|| {
        let mut work = ifpdf_model::filter::Work::new(usize::MAX);
        let mut opened = ifpdf_image::open(&doc, &image, None, limits, &mut work).unwrap();
        let mut count = 0u32;
        let notes = opened
            .rows(&mut work, |_, _| {
                count += 1;
                ifpdf_content::Flow::Continue
            })
            .unwrap();
        assert!(notes.repairs.is_empty(), "{notes:?}");
        count
    })
}

#[test]
#[ignore]
fn flate_gray_streams_at_two_gib() {
    let data = zeros_zlib(32_769 * 32_768);
    let (count, used) = count_rows(
        b"/Width 32769 /Height 32768 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode",
        &data,
        &limits(2048 * MIB),
    );
    assert_eq!(count, 32_768);
    assert!(used < 100 << 20, "пик {used}");
}

#[test]
#[ignore]
fn png_predictor_streams() {
    // Строки 16 000 байт с тегом 0: поток — одни нули.
    let data = zeros_zlib(16_001 * 16_000);
    let (count, used) = count_rows(
        b"/Width 16000 /Height 16000 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms <</Predictor 15 /Columns 16000>>",
        &data,
        &limits(1024 * MIB),
    );
    assert_eq!(count, 16_000);
    assert!(used < 100 << 20, "пик {used}");
}

#[test]
#[ignore]
fn short_data_of_huge_width_is_repair() {
    let (got, used) = peak_of(|| {
        xobject_with(
            b"/Width 2147483648 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &[0; 10],
            &[],
            &limits(256 * MIB),
        )
    });
    let got = got.unwrap();
    assert!(got.rows.is_empty() && !got.notes.repairs.is_empty());
    assert!(used < 16 << 20, "пик {used}");
}

#[test]
#[ignore]
fn ccitt_and_predictor_columns_are_limits() {
    let error = xobject_with(
        b"/Width 8 /Height 1 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms <</K -1 /Columns 2147483648>>",
        &[0; 4],
        &[],
        &limits(256 * MIB),
    )
    .err()
    .unwrap();
    assert!(
        matches!(
            error,
            Error::Limit {
                what: "codec_memory",
                ..
            }
        ),
        "{error}"
    );
    let (error, used) = peak_of(|| {
        xobject_with(
            b"/Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms <</Predictor 15 /Columns 2147483648>>",
            &zlib(&[0; 16]),
            &[],
            &limits(256 * MIB),
        )
    });
    let error = error.err().unwrap();
    assert!(matches!(error, Error::Limit { .. }), "{error}");
    assert!(used < 16 << 20, "пик {used}");
}

/// JBIG2: страница 2^32 − 1 по сторонам, регион 2^31 — R7+ по просмотру сегментов.
#[test]
#[ignore]
fn jbig2_huge_sides_are_r7_plus() {
    let segment = |number: u32, kind: u8, data: &[u8]| {
        let mut out = number.to_be_bytes().to_vec();
        out.extend_from_slice(&[kind, 0, 1]);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(data);
        out
    };
    let page = |w: u32, h: u32| {
        let mut info = w.to_be_bytes().to_vec();
        info.extend_from_slice(&h.to_be_bytes());
        info.extend_from_slice(&[0; 8]);
        info.extend_from_slice(&[0, 0, 0]);
        segment(0, 48, &info)
    };
    let mut region = 0x8000_0000u32.to_be_bytes().to_vec();
    region.extend_from_slice(&1u32.to_be_bytes());
    region.extend_from_slice(&[0; 9]);
    region.push(0x01);
    for data in [
        page(u32::MAX, u32::MAX),
        [page(32, 8), segment(1, 39, &region)].concat(),
    ] {
        let error = xobject(
            b"/Width 8 /Height 1 /ImageMask true /Filter /JBIG2Decode",
            &data,
        )
        .err()
        .unwrap();
        assert!(
            matches!(&error, Error::NotReady(t) if t.contains("65 535")),
            "{error}"
        );
    }
}

/// Сегмент встроенного JBIG2 с короткими полями: номер, вид, страница 1, данные.
fn jbig2_segment(number: u32, kind: u8, data: &[u8]) -> Vec<u8> {
    let mut out = number.to_be_bytes().to_vec();
    out.extend_from_slice(&[kind, 0, 1]);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// Информация о странице w × h (T.88 §7.4.8): разрешения 0, флаги 0, без полос.
fn jbig2_page(number: u32, w: u32, h: u32) -> Vec<u8> {
    let mut info = w.to_be_bytes().to_vec();
    info.extend_from_slice(&h.to_be_bytes());
    info.extend_from_slice(&[0; 11]);
    jbig2_segment(number, 48, &info)
}

/// Generic region с TPGDON из фикстуры `hayro-jbig2/tests` (сегмент 1) со сторонами
/// 65 535 × 65 535: ~170 байт входа, растр 512 МиБ у `hayro-jbig2`.
fn jbig2_huge_tpgdon_region() -> Vec<u8> {
    jbig2_tpgdon_region(65_535, 65_535)
}

/// Generic region с TPGDON из фикстуры `hayro-jbig2/tests` (сегмент 1) со сторонами
/// w × h.
fn jbig2_tpgdon_region(w: u32, h: u32) -> Vec<u8> {
    let data = std::fs::read(fixtures().join("generic_template0_custom_at_tpgdon.jb2")).unwrap();
    let page_len = u32::from_be_bytes(data[7..11].try_into().unwrap()) as usize;
    let at = 11 + page_len;
    assert_eq!(
        data[at + 4] & 0x3f,
        39,
        "второй сегмент — immediate lossless generic region"
    );
    let len = u32::from_be_bytes(data[at + 7..at + 11].try_into().unwrap()) as usize;
    let mut body = data[at + 11..at + 11 + len].to_vec();
    body[..4].copy_from_slice(&w.to_be_bytes());
    body[4..8].copy_from_slice(&h.to_be_bytes());
    body
}

/// Отказ открытия и строк XObject со словарём `dict`, данными `data` и объектами
/// `objects` при пределах `limits` и остатке `image_work` страницы `work`: ошибка, пик
/// кучи и время. Файл собирается вне замера.
fn refusal(
    dict: &[u8],
    data: &[u8],
    mut objects: Vec<(u32, Vec<u8>)>,
    limits: &Limits,
    work: usize,
) -> (Option<Error>, usize, std::time::Duration) {
    objects.push((
        11,
        stream(
            &[b"/Type /XObject /Subtype /Image ".as_slice(), dict].concat(),
            data,
        ),
    ));
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &objects,
    );
    let doc = open(&bytes);
    let image = images(&doc).remove(0);
    let start = std::time::Instant::now();
    let (error, used) = peak_of(|| {
        let mut work = ifpdf_model::filter::Work::new(work);
        let mut opened = match ifpdf_image::open(&doc, &image, None, limits, &mut work) {
            Ok(opened) => opened,
            Err(error) => return Some(error),
        };
        opened
            .rows(&mut work, |_, _| ifpdf_content::Flow::Continue)
            .err()
    });
    (error, used, start.elapsed())
}

/// Отказ XObject `/ImageMask` JBIG2 1 × 1 с данными `data` и `/JBIG2Globals` `globals`
/// при `image_bytes` 256 МиБ.
fn jbig2_refusal(
    data: &[u8],
    globals: Option<&[u8]>,
    codec_memory: u64,
) -> (Option<Error>, usize, std::time::Duration) {
    let mut dict = b"/Width 1 /Height 1 /ImageMask true /Filter /JBIG2Decode".to_vec();
    let mut objects = Vec::new();
    if let Some(globals) = globals {
        dict.extend_from_slice(b" /DecodeParms <</JBIG2Globals 12 0 R>>");
        objects.push((12, stream(b"", globals)));
    }
    let limits = Limits {
        image_bytes: 256 * MIB,
        codec_memory,
    };
    refusal(&dict, data, objects, &limits, usize::MAX)
}

/// JBIG2 мимо `codec_memory` (ревью диффа части 1, п. 3): `hayro-jbig2` выделяет растр
/// региона по его сторонам и берёт страницу с наименьшим номером сегмента. Обе бомбы —
/// R7+ по просмотру сегментов, до `hayro-jbig2`. Пик и время — в stderr.
#[test]
#[ignore]
fn jbig2_region_and_page_bombs_are_r7_plus() {
    let region = jbig2_huge_tpgdon_region();
    let cases = [
        // Страница 1 × 1 и регион 65 535².
        (
            "регион больше страницы",
            [jbig2_page(0, 1, 1), jbig2_segment(1, 39, &region)].concat(),
        ),
        // Две страницы: № 5 1 × 1 первой, № 2 65 535² второй; регион 65 535².
        (
            "больше одной",
            [
                jbig2_page(5, 1, 1),
                jbig2_page(2, 65_535, 65_535),
                jbig2_segment(6, 39, &region),
            ]
            .concat(),
        ),
    ];
    for (expected, data) in cases {
        let start = std::time::Instant::now();
        let (result, used) = peak_of(|| {
            xobject_with(
                b"/Width 1 /Height 1 /ImageMask true /Filter /JBIG2Decode",
                &data,
                &[],
                &limits(256 * MIB),
            )
            .err()
        });
        let elapsed = start.elapsed();
        eprintln!(
            "JBIG2 «{expected}»: вход {} Б, пик {used} Б, {elapsed:?}",
            data.len()
        );
        assert!(
            matches!(&result, Some(Error::NotReady(t)) if t.contains(expected)),
            "{result:?}"
        );
        assert!(used < 16 << 20, "пик {used}");
    }
}

/// Растр `hayro-jbig2` — слова u32, 4·⌈w/32⌉ байт строки (повторное ревью правок части 1,
/// находка 2): 256 промежуточных регионов 1 × 65 535 на странице 4096² (сумма площадей
/// 16 776 960 — меньше площади страницы, правило площадей не действует) при
/// `codec_memory` 64 МиБ — по ⌈w/8⌉ оценка 23 117 760 Б в пределе, по словам —
/// 73 448 640 Б, отказ до разжатия.
#[test]
#[ignore]
fn jbig2_word_rasters_are_codec_memory() {
    let region = jbig2_tpgdon_region(1, 65_535);
    let mut data = jbig2_page(0, 4096, 4096);
    for number in 1..=256 {
        data.extend_from_slice(&jbig2_segment(number, 36, &region));
    }
    let (error, used, elapsed) = jbig2_refusal(&data, None, 64 * MIB);
    eprintln!(
        "JBIG2 256 × 1 × 65 535 на 4096²: вход {} Б, пик {used} Б, {elapsed:?}",
        data.len()
    );
    assert!(
        matches!(
            error,
            Some(Error::Limit {
                what: "codec_memory",
                ..
            })
        ),
        "{error:?}"
    );
    assert!(used < 16 << 20, "пик {used}");
}

/// Время JBIG2 по числу регионов (повторное ревью правок части 1, находка 1; k = 4 —
/// решение координатора): страница 4096² и 40 немедленных регионов 4096² с TPGDON
/// (~180 байт каждый; без правила — `Ok` за секунды) — R7+ по просмотру сегментов,
/// до `hayro-jbig2`.
#[test]
#[ignore]
fn jbig2_many_regions_are_r7_plus() {
    let region = jbig2_tpgdon_region(4096, 4096);
    let mut data = jbig2_page(0, 4096, 4096);
    for number in 1..=40 {
        data.extend_from_slice(&jbig2_segment(number, 38, &region));
    }
    let (error, used, elapsed) = jbig2_refusal(&data, None, 256 * MIB);
    eprintln!(
        "JBIG2 40 регионов 4096²: вход {} Б, пик {used} Б, {elapsed:?}",
        data.len()
    );
    assert!(
        matches!(&error, Some(Error::NotReady(t)) if t.contains("sum of region areas")),
        "{error:?}"
    );
    assert!(used < 16 << 20, "пик {used}");
}

/// Память заголовков сегментов `hayro-jbig2` — 192 байт на сегмент и 4 на ссылку
/// (повторное ревью правок части 1, находка 3; замер — `measurements.md`, М5): страница
/// 1 × 1 и 4·10⁶ пустых сегментов вида 52 в данных или в `/JBIG2Globals`, сегмент с 2^26
/// ссылками — при `codec_memory` 256 МиБ отказ до разжатия, пик — копия входа.
#[test]
#[ignore]
fn jbig2_segment_headers_are_codec_memory() {
    let page = jbig2_page(0, 1, 1);
    let mut profiles = Vec::with_capacity(44_000_000);
    for number in 1..=4_000_000 {
        profiles.extend_from_slice(&jbig2_segment(number, 52, &[]));
    }
    // Сегмент 256 вида 52 с длинным полем числа ссылок (T.88 §7.2.4): 2^26 ссылок на
    // сегмент 0 по байту, биты сохранения — ⌈(2^26 + 1)/8⌉ байт.
    let count = 1usize << 26;
    let mut refs = page.clone();
    refs.extend_from_slice(&256u32.to_be_bytes());
    refs.push(52);
    refs.extend_from_slice(&(0xE000_0000u32 | count as u32).to_be_bytes());
    refs.resize(refs.len() + (count + 1).div_ceil(8) + count, 0);
    refs.push(1);
    refs.extend_from_slice(&0u32.to_be_bytes());
    let cases = [
        (
            "сегменты в данных",
            [page.clone(), profiles.clone()].concat(),
            None,
        ),
        (
            "сегменты в /JBIG2Globals",
            page.clone(),
            Some(profiles.as_slice()),
        ),
        ("ссылки", refs, None),
    ];
    for (name, data, globals) in cases {
        let input = data.len() + globals.map_or(0, <[u8]>::len);
        let (error, used, elapsed) = jbig2_refusal(&data, globals, 256 * MIB);
        eprintln!("JBIG2 «{name}»: вход {input} Б, пик {used} Б, {elapsed:?}");
        assert!(
            matches!(
                error,
                Some(Error::Limit {
                    what: "codec_memory",
                    ..
                })
            ),
            "{name}: {error:?}"
        );
        assert!(used < input + (16 << 20), "{name}: пик {used}");
    }
}

/// Вход кодека разжимается в остатке `image_work` страницы (повторное ревью правок
/// части 1, находка 4): Flate 256 МиБ нулей перед DCT (вход читается в строках), JBIG2
/// и JPX (вход и `/JBIG2Globals` читаются при открытии) при остатке страницы 1 МиБ —
/// `Limit image_work` без разжатия до `image_bytes`.
#[test]
#[ignore]
fn codec_input_stops_at_page_work() {
    let zeros = zeros_zlib(256 * MIB);
    let limits = limits(256 * MIB);
    let globals = || vec![(12, stream(b"/Filter /FlateDecode", &zeros))];
    /// Случай: имя, словарь, прочие объекты, данные.
    type Case<'a> = (&'a str, &'a [u8], Vec<(u32, Vec<u8>)>, &'a [u8]);
    let cases: [Case; 4] = [
        (
            "DCT",
            b"/Width 16 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter [/FlateDecode /DCTDecode]",
            Vec::new(),
            &zeros,
        ),
        (
            "JBIG2",
            b"/Width 1 /Height 1 /ImageMask true /Filter [/FlateDecode /JBIG2Decode]",
            Vec::new(),
            &zeros,
        ),
        (
            "/JBIG2Globals",
            b"/Width 1 /Height 1 /ImageMask true /Filter /JBIG2Decode /DecodeParms <</JBIG2Globals 12 0 R>>",
            globals(),
            &jbig2_page(0, 1, 1),
        ),
        (
            "JPX",
            b"/Width 1 /Height 1 /Filter [/FlateDecode /JPXDecode]",
            Vec::new(),
            &zeros,
        ),
    ];
    for (name, dict, objects, data) in cases {
        let (error, used, elapsed) = refusal(dict, data, objects, &limits, 1 << 20);
        eprintln!("{name}: пик {used} Б, {elapsed:?}");
        assert!(
            matches!(
                error,
                Some(Error::Limit {
                    what: "image_work",
                    ..
                })
            ),
            "{name}: {error:?}"
        );
        assert!(used < 16 << 20, "{name}: пик {used}");
    }
}

/// JPEG из одних заголовков (как `bare` в тестах `ifpdf-jpeg`): DQT из единиц, SOF `sof`
/// с серой компонентой 1×1, DHT, SOS первого скана DC у прогрессивного, EOI.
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

/// A5: JPEG 65 500 × 65 500 прогрессивный — `Limit` `image_bytes` до разжатия: при
/// словаре того же размера — по словарю (W·H сжатых данных), при словаре 16 × 16 — у
/// фасада (выход 65 500² Б по заголовку JPEG, `need` — по нему). При `image_bytes`
/// 2 ГиБ прогрессивный 20 000² упирается в буфер коэффициентов libjpeg (800 МБ) —
/// `codec_memory`. Память libjpeg идёт мимо счётного распределителя: RSS — по
/// `/usr/bin/time -l`.
#[test]
#[ignore]
fn dct_progressive_bombs_are_facade_limits() {
    let dict = |w: u16, h: u16| {
        format!(
            "/Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode"
        )
    };
    let jpeg = bare_jpeg(0xC2, 65_500, 65_500);
    for (side, dict) in [(65_500, dict(65_500, 65_500)), (16, dict(16, 16))] {
        let (error, used, elapsed) = refusal(
            dict.as_bytes(),
            &jpeg,
            Vec::new(),
            &limits(256 * MIB),
            usize::MAX,
        );
        eprintln!("65 500², словарь {side}²: {error:?}, пик {used} Б, {elapsed:?}");
        assert_eq!(
            error,
            Some(Error::Limit {
                what: "image_bytes",
                need: 65_500 * 65_500,
                limit: 256 * MIB,
            }),
            "словарь {side}²"
        );
        assert!(used < 1 << 20, "пик {used}");
    }

    let jpeg = bare_jpeg(0xC2, 20_000, 20_000);
    let (error, used, elapsed) = refusal(
        dict(16, 16).as_bytes(),
        &jpeg,
        Vec::new(),
        &limits(2 << 30),
        usize::MAX,
    );
    eprintln!("20 000²: {error:?}, пик {used} Б, {elapsed:?}");
    // `need` — буфер коэффициентов libjpeg (ревью диффа шагов 4–5, п. 8): 2 500 × 2 500
    // блоков по 64 коэффициента в 2 байта (`jdcoefct.c`, `jinit_d_coef_controller`).
    assert_eq!(
        error,
        Some(Error::Limit {
            what: "codec_memory",
            need: (20_000 / 8) * (20_000 / 8) * 64 * 2,
            limit: 256 * MIB,
        })
    );
    assert!(used < 1 << 20, "пик {used}");
}

/// A5 (ревью диффа шагов 4–5, п. 2): прогрессивный серый 23 000², 499 пустых DC-сканов,
/// 5 КБ входа, пределы по умолчанию и `image_work` 2^35 (Р13). Каждый скан libjpeg
/// проходит весь буфер коэффициентов: без списания до разжатия — `Ok` за 12,8 с и RSS
/// 1,59 ГБ (замер ревьюера). Списание выхода × сканы — `Limit image_work` до разжатия.
#[test]
#[ignore]
fn dct_many_scans_are_image_work() {
    let side = 23_000u16;
    let mut jpeg = bare_jpeg(0xC2, side, side);
    jpeg.truncate(jpeg.len() - 2 - 10);
    for _ in 0..499 {
        jpeg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 0, 0]);
    }
    jpeg.extend_from_slice(&[0xFF, 0xD9]);
    let dict = format!(
        "/Width {side} /Height {side} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode"
    );
    let page = 1usize << 35;
    let (error, used, elapsed) =
        refusal(dict.as_bytes(), &jpeg, Vec::new(), &Limits::default(), page);
    eprintln!("23 000², 499 сканов: {error:?}, пик {used} Б, {elapsed:?}");
    let output = u64::from(side) * u64::from(side);
    assert_eq!(
        error,
        Some(Error::Limit {
            what: "image_work",
            need: output * 499,
            limit: (page - jpeg.len()) as u64,
        })
    );
    assert!(elapsed.as_secs_f64() < 0.1, "{elapsed:?}");
    assert!(used < 1 << 20, "пик {used}");
}
