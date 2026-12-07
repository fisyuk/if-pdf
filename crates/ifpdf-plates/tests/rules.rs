//! A2 брифа S1-16 для `ifpdf-plates` — отношения без gs: TIFF (теги, выравнивание, поток
//! кодов LZW, второй декодер, libtiff), PNG (разжатие, `pHYs`), JPEG (вызов фасада,
//! заголовок, разжатие), композит, оценки, потолок.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use ifpdf_cos::filter::{Filter, Params, Work, decode};
use ifpdf_plates::{
    Bits, Equivalent, Error, FULL, FileContent, FileFormat, FileSpec, Format, Ink, JPEG_MAX_SIDE,
    PageWriter, PlateSpec, TiffCompression, TiffSamples, composite_row8, jpeg_gray, png_gray,
    tiff_composite, tiff_gray, tiff_image, worst_size,
};

// ---------------------------------------------------------------- счётный распределитель

/// Считает выделения только того потока, где включён счёт (`peak_of`): тесты бинарника
/// идут параллельно, и выделения чужих потоков — других тестов и самого libtest — в пик
/// не входят.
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
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: контракт `GlobalAlloc::alloc` передаётся `System` как есть.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: блок выделен этим же распределителем с тем же `layout`.
        unsafe { System.dealloc(pointer, layout) };
        shrink(layout.size());
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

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
/// внутри окна замера не входит (при общем счётчике в пик попадали выделения
/// параллельных тестов) — замыкание без выделений даёт пик 0.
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

// ---------------------------------------------------------------- вспомогательное

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }

    fn words(&mut self, n: usize) -> Vec<u16> {
        (0..n).map(|_| self.next() as u16).collect()
    }
}

/// Запись IFD: тег, тип, число, байты значения (из записи или по смещению) и смещение,
/// если значение вне записи.
#[derive(Debug)]
struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    data: Vec<u8>,
    outside: Option<u32>,
}

#[derive(Debug)]
struct Tiff {
    ifd: u32,
    entries: Vec<Entry>,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn parse(b: &[u8]) -> Tiff {
    assert_eq!(&b[..4], b"II\x2a\x00", "заголовок");
    let ifd = u32_at(b, 4);
    let at = ifd as usize;
    let n = u16_at(b, at) as usize;
    let mut entries = Vec::new();
    for i in 0..n {
        let e = at + 2 + 12 * i;
        let tag = u16_at(b, e);
        let kind = u16_at(b, e + 2);
        let count = u32_at(b, e + 4);
        let size = match kind {
            3 => 2,
            4 => 4,
            5 => 8,
            7 => 1,
            other => panic!("тип {other}"),
        } * count as usize;
        let (data, outside) = if size <= 4 {
            (b[e + 8..e + 8 + size].to_vec(), None)
        } else {
            let o = u32_at(b, e + 8);
            (b[o as usize..o as usize + size].to_vec(), Some(o))
        };
        entries.push(Entry {
            tag,
            kind,
            count,
            data,
            outside,
        });
    }
    assert_eq!(u32_at(b, at + 2 + 12 * n), 0, "следующего IFD нет");
    Tiff { ifd, entries }
}

impl Tiff {
    fn get(&self, tag: u16) -> &Entry {
        self.entries
            .iter()
            .find(|e| e.tag == tag)
            .unwrap_or_else(|| panic!("нет тега {tag}"))
    }

    fn values(&self, tag: u16) -> Vec<u32> {
        let e = self.get(tag);
        match e.kind {
            3 => e
                .data
                .chunks(2)
                .map(|c| u32::from(u16::from_le_bytes([c[0], c[1]])))
                .collect(),
            4 => e
                .data
                .chunks(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect(),
            5 => vec![u32::from_le_bytes([
                e.data[0], e.data[1], e.data[2], e.data[3],
            ])],
            _ => unreachable!(),
        }
    }

    fn strips<'a>(&self, b: &'a [u8]) -> Vec<&'a [u8]> {
        let offsets = self.values(273);
        let counts = self.values(279);
        assert_eq!(offsets.len(), counts.len());
        offsets
            .iter()
            .zip(&counts)
            .map(|(&o, &c)| &b[o as usize..(o + c) as usize])
            .collect()
    }
}

/// Разбор потока кодов LZW одной полосы (TIFF 6.0, с. 58–61; ширина с ранней сменой).
/// Первый код — Clear, записей ≥ 4094 нет, Clear внутри полосы — сразу после записи 4093,
/// последний — EOI, после него — нули до границы байта и конец полосы. Возвращает распакованные байты и число Clear.
fn parse_codes(strip: &[u8]) -> (Vec<u8>, usize) {
    let total_bits = strip.len() * 8;
    let mut pos = 0usize;
    let read = |pos: &mut usize, width: usize| -> u16 {
        assert!(*pos + width <= total_bits, "поток кончился без EOI");
        let mut code = 0u16;
        for _ in 0..width {
            let bit = (strip[*pos / 8] >> (7 - *pos % 8)) & 1;
            code = code << 1 | u16::from(bit);
            *pos += 1;
        }
        code
    };
    let mut table: Vec<Vec<u8>> = (0..=255u8).map(|b| vec![b]).collect();
    table.push(Vec::new());
    table.push(Vec::new());
    let width_of = |entries: usize| match entries + 1 {
        ..512 => 9,
        512..1024 => 10,
        1024..2048 => 11,
        _ => 12,
    };
    let mut out = Vec::new();
    let mut previous: Option<Vec<u8>> = None;
    let mut clears = 0;
    let mut first = true;
    loop {
        let code = read(&mut pos, width_of(table.len()));
        if first {
            assert_eq!(code, 256, "первый код — Clear");
            first = false;
        }
        match code {
            256 => {
                if clears > 0 || !out.is_empty() {
                    // кодер пишет Clear сразу после записи 4093; декодер, отстающий на
                    // запись, к этому коду знает 4093 записи (0…4092)
                    assert_eq!(
                        table.len(),
                        4093,
                        "Clear внутри полосы не после записи 4093"
                    );
                }
                clears += 1;
                table.truncate(258);
                previous = None;
            }
            257 => break,
            _ => {
                let code = code as usize;
                let entry = if code < table.len() {
                    assert!(!(256..258).contains(&code), "код {code}");
                    table[code].clone()
                } else {
                    let p = previous.clone().expect("код вне таблицы без предыдущего");
                    assert_eq!(code, table.len(), "код вне таблицы");
                    let mut e = p.clone();
                    e.push(p[0]);
                    e
                };
                if let Some(p) = previous.take() {
                    let mut added = p;
                    added.push(entry[0]);
                    assert!(table.len() < 4094, "запись {} ≥ 4094", table.len());
                    table.push(added);
                }
                out.extend_from_slice(&entry);
                previous = Some(entry);
            }
        }
    }
    let rest = total_bits - pos;
    assert!(rest < 8, "после EOI ещё {rest} бит");
    for bit in pos..total_bits {
        assert_eq!(
            (strip[bit / 8] >> (7 - bit % 8)) & 1,
            0,
            "добивка не нулевая"
        );
    }
    (out, clears)
}

fn lzw_decode(strip: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut work = Work::new(usize::MAX);
    decode(
        strip,
        &[Filter::Lzw],
        &[Params { early_change: true }],
        usize::MAX,
        &mut work,
        |chunk| out.extend_from_slice(chunk),
    )
    .expect("ifpdf_cos LZW");
    out
}

/// Проверки устройства TIFF (Р7): теги по возрастанию, чётные смещения, заполнитель.
fn check_layout(b: &[u8], composite: bool) -> Tiff {
    let t = parse(b);
    assert_eq!(t.ifd % 2, 0, "IFD с чётного смещения");
    let tags: Vec<u16> = t.entries.iter().map(|e| e.tag).collect();
    let mut want = vec![
        256, 257, 258, 259, 262, 273, 277, 278, 279, 282, 283, 284, 296,
    ];
    if composite {
        want.push(332);
    }
    assert_eq!(tags, want, "теги и порядок");
    for e in &t.entries {
        if let Some(o) = e.outside {
            assert_eq!(o % 2, 0, "значение тега {} с чётного смещения", e.tag);
        }
        assert!(e.count >= 1);
    }
    let offsets = t.values(273);
    let counts = t.values(279);
    for (i, (&o, &c)) in offsets.iter().zip(&counts).enumerate() {
        let end = (o + c) as usize;
        let next = offsets.get(i + 1).copied().unwrap_or(t.ifd) as usize;
        if c % 2 == 1 {
            assert_eq!(next, end + 1, "заполнитель после нечётной полосы {i}");
            assert_eq!(b[end], 0, "заполнитель — 0");
        } else {
            assert_eq!(next, end, "полоса {i} без зазора");
        }
    }
    assert_eq!(t.values(284), [1]);
    assert_eq!(t.values(296), [2]);
    t
}

fn file_values8(ink: &[u8]) -> Vec<u8> {
    ink.iter().map(|v| 255 - v).collect()
}

fn file_values16_le(ink: &[u16]) -> Vec<u8> {
    ink.iter().flat_map(|v| (65535 - v).to_le_bytes()).collect()
}

// ---------------------------------------------------------------- TIFF

#[test]
fn tiff_tags_alignment_and_two_decoders() {
    let mut rng = Rng(16);
    for (w, h) in [(1, 1), (3, 5), (7, 3), (4096, 40), (333, 777)] {
        let ink = rng.bytes((w * h) as usize);
        for c in [TiffCompression::Lzw, TiffCompression::None] {
            let file = tiff_gray(w, h, Ink::U8(&ink), 300, c, u64::MAX).unwrap();
            let t = check_layout(&file, false);
            assert_eq!(t.values(256), [w]);
            assert_eq!(t.values(257), [h]);
            assert_eq!(t.values(258), [8]);
            assert_eq!(t.values(262), [1]);
            assert_eq!(t.values(277), [1]);
            assert_eq!(t.values(282), [300]);
            assert_eq!(t.values(278), [(65_536 / w).clamp(1, h)]);
            let mut lzw = Vec::new();
            let mut parsed = Vec::new();
            for strip in t.strips(&file) {
                match c {
                    TiffCompression::Lzw => {
                        assert_eq!(t.values(259), [5]);
                        lzw.extend(lzw_decode(strip));
                        parsed.extend(parse_codes(strip).0);
                    }
                    TiffCompression::None => {
                        assert_eq!(t.values(259), [1]);
                        lzw.extend_from_slice(strip);
                        parsed.extend_from_slice(strip);
                    }
                }
            }
            assert_eq!(lzw, file_values8(&ink), "{w}×{h} {c:?}: ifpdf_cos");
            assert_eq!(parsed, file_values8(&ink), "{w}×{h} {c:?}: разбор кодов");
        }
    }
}

#[test]
fn lzw_noise_crosses_the_4096_table_limit() {
    let mut rng = Rng(4096);
    let (w, h) = (4096u32, 48u32);
    let ink = rng.bytes((w * h) as usize);
    let file = tiff_gray(w, h, Ink::U8(&ink), 72, TiffCompression::Lzw, u64::MAX).unwrap();
    let t = check_layout(&file, false);
    let mut clears = 0;
    let mut out = Vec::new();
    for strip in t.strips(&file) {
        let (bytes, n) = parse_codes(strip);
        clears += n;
        out.extend(bytes);
    }
    assert_eq!(out, file_values8(&ink));
    assert!(
        clears > t.strips(&file).len() * 2,
        "Clear внутри полос: {clears}"
    );
    assert!(
        file.len() as u64 <= worst_size(Format::Tiff(TiffCompression::Lzw), w, h, Bits::Eight, 1)
    );
}

#[test]
fn lzw_every_table_boundary_round_trips() {
    // длина данных проходит через границы ширины и Clear в последнем коде и EOI
    let mut rng = Rng(77);
    let noise = rng.bytes(9000);
    for n in (1..=600).chain(3830..3850).chain(7660..7700) {
        let ink = &noise[..n];
        let file = tiff_gray(
            n as u32,
            1,
            Ink::U8(ink),
            72,
            TiffCompression::Lzw,
            u64::MAX,
        )
        .unwrap();
        let t = parse(&file);
        let strip = t.strips(&file)[0];
        assert_eq!(parse_codes(strip).0, file_values8(ink), "n = {n}");
        assert_eq!(lzw_decode(strip), file_values8(ink), "n = {n}");
    }
}

/// Пластины синтетических страниц (почти пустая, плашка, градиент с шумом, шум, 16 бит) и
/// композит: читатель `gsref` возвращает исходные отсчёты (S1-37, B3: путь серий LZW).
#[test]
fn lzw_synthetic_pages_round_trip_through_gsref() {
    let mut rng = Rng(137);
    let (w, h) = (1700u32, 900u32);
    let n = (w * h) as usize;
    let mut sparse = vec![0u8; n];
    for (x0, y0, x1, y1, v) in [
        (10, 10, 400, 30, 255),
        (900, 100, 1650, 800, 128),
        (5, 850, 6, 899, 7),
    ] {
        for y in y0..y1 {
            sparse[y * w as usize + x0..y * w as usize + x1].fill(v);
        }
    }
    let flat = vec![77u8; n];
    let gradient: Vec<u8> = (0..n)
        .map(|i| ((i % w as usize) * 255 / w as usize) as u8 ^ (rng.next() as u8 & 3))
        .collect();
    let noise = rng.bytes(n);
    for (name, ink) in [
        ("sparse", &sparse),
        ("flat", &flat),
        ("gradient", &gradient),
        ("noise", &noise),
    ] {
        let file = tiff_gray(w, h, Ink::U8(ink), 300, TiffCompression::Lzw, u64::MAX).unwrap();
        let gray = gsref::read::tiff(&file, u64::MAX).unwrap();
        assert_eq!((gray.width, gray.height), (w, h), "{name}");
        assert!(
            matches!(&gray.ink, gsref::Samples::U8(v) if v == ink),
            "{name}"
        );
    }
    let words: Vec<u16> = sparse.iter().map(|&v| u16::from(v) * 257).collect();
    let file = tiff_gray(w, h, Ink::U16(&words), 300, TiffCompression::Lzw, u64::MAX).unwrap();
    let gray = gsref::read::tiff(&file, u64::MAX).unwrap();
    assert!(
        matches!(&gray.ink, gsref::Samples::U16(v) if *v == words),
        "16 бит"
    );
    let plates = [
        (Ink::U8(&sparse), Equivalent::PROCESS[0]),
        (Ink::U8(&flat), Equivalent::PROCESS[1]),
        (Ink::U8(&gradient), Equivalent([0, 32704, 32760, 0])),
    ];
    let file = tiff_composite(w, h, &plates, 300, TiffCompression::Lzw, u64::MAX).unwrap();
    let (cw, ch, cmyk) = gsref::read::tiff_composite(&file, u64::MAX).unwrap();
    assert_eq!((cw, ch), (w, h));
    let mut want = Vec::with_capacity(4 * n);
    let mut out = vec![0u8; 4 * w as usize];
    for y in 0..h as usize {
        let span = y * w as usize..(y + 1) * w as usize;
        let rows = [
            (&sparse[span.clone()], Equivalent::PROCESS[0]),
            (&flat[span.clone()], Equivalent::PROCESS[1]),
            (&gradient[span], Equivalent([0, 32704, 32760, 0])),
        ];
        composite_row8(&rows, &mut out);
        want.extend_from_slice(&out);
    }
    assert!(cmyk == want, "композит");
}

#[test]
fn tiff_extreme_sizes_and_16_bit_little_endian() {
    let mut rng = Rng(5);
    for (w, h) in [(1u32, 1u32), (1, 100_000), (100_000, 1)] {
        let ink8 = rng.bytes((w * h) as usize);
        let ink16 = rng.words((w * h) as usize);
        for c in [TiffCompression::Lzw, TiffCompression::None] {
            let f8 = tiff_gray(w, h, Ink::U8(&ink8), 72, c, u64::MAX).unwrap();
            let f16 = tiff_gray(w, h, Ink::U16(&ink16), 72, c, u64::MAX).unwrap();
            for (file, want, bits) in [
                (&f8, file_values8(&ink8), 8),
                (&f16, file_values16_le(&ink16), 16),
            ] {
                let t = check_layout(file, false);
                assert_eq!(t.values(258), [bits]);
                let got: Vec<u8> = t
                    .strips(file)
                    .iter()
                    .flat_map(|s| match c {
                        TiffCompression::Lzw => lzw_decode(s),
                        TiffCompression::None => s.to_vec(),
                    })
                    .collect();
                assert_eq!(got, want, "{w}×{h} {bits} бит {c:?}");
                let bound = worst_size(
                    Format::Tiff(c),
                    w,
                    h,
                    if bits == 8 {
                        Bits::Eight
                    } else {
                        Bits::Sixteen
                    },
                    1,
                );
                assert!(
                    file.len() as u64 <= bound,
                    "{w}×{h}: {} > {bound}",
                    file.len()
                );
            }
        }
    }
}

#[test]
fn empty_plate_is_white_and_noise_fits_the_estimate() {
    let mut rng = Rng(9);
    for bits in [Bits::Eight, Bits::Sixteen] {
        let file = tiff_gray(50, 20, Ink::Empty(bits), 72, TiffCompression::Lzw, u64::MAX).unwrap();
        let t = check_layout(&file, false);
        let got: Vec<u8> = t.strips(&file).iter().flat_map(|s| lzw_decode(s)).collect();
        assert_eq!(got, vec![0xFF; 50 * 20 * usize::from(bits.bytes())]);
    }
    for (w, h) in [(1u32, 1u32), (2, 1), (640, 480), (65_537, 3)] {
        let ink = rng.words((w * h) as usize);
        let bytes: Vec<u8> = ink.iter().map(|v| *v as u8).collect();
        for c in [TiffCompression::Lzw, TiffCompression::None] {
            let f8 = tiff_gray(w, h, Ink::U8(&bytes), 72, c, u64::MAX).unwrap();
            let f16 = tiff_gray(w, h, Ink::U16(&ink), 72, c, u64::MAX).unwrap();
            assert!(f8.len() as u64 <= worst_size(Format::Tiff(c), w, h, Bits::Eight, 1));
            assert!(f16.len() as u64 <= worst_size(Format::Tiff(c), w, h, Bits::Sixteen, 1));
            let plates = [
                (Ink::U8(&bytes), Equivalent::PROCESS[0]),
                (Ink::U8(&bytes), Equivalent([1, 2, 3, 4])),
            ];
            let comp = tiff_composite(w, h, &plates, 72, c, u64::MAX).unwrap();
            assert!(comp.len() as u64 <= worst_size(Format::Tiff(c), w, h, Bits::Eight, 4));
        }
    }
}

/// Приёмник с общим буфером: что записано до отказа, видно и после того, как писатель
/// уронил приёмник (ревью диффа посадки 2 S1-36, Ж2; как `DiskFile` в
/// `ifpdf-separate/tests/files.rs`).
#[derive(Clone, Default)]
struct SharedFile(std::sync::Arc<std::sync::Mutex<std::io::Cursor<Vec<u8>>>>);

impl std::io::Write for SharedFile {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        std::io::Write::write(&mut *self.0.lock().unwrap(), data)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for SharedFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        std::io::Seek::seek(&mut *self.0.lock().unwrap(), pos)
    }
}

/// Больше 2³² − 1 байт по худшей оценке — BigTIFF (бриф S1-36, Р5; раньше — `Error::Size`):
/// заголовок BigTIFF выбран сам (без `force_big`), потолок — отказ по факту записи, без
/// буфера на всю пластину.
#[test]
fn huge_tiff_is_bigtiff_and_cap_stops_it_without_allocation() {
    let page = |cap: u64| {
        let file = SharedFile::default();
        let spec = FileSpec::new(
            FileContent::Plate(0),
            FileFormat::Tiff(TiffCompression::Lzw),
            file.clone(),
        );
        let plate = PlateSpec {
            bits: Bits::Eight,
            equivalent: None,
        };
        let (err, peak) = peak_of(|| {
            PageWriter::new(50_000, 60_000, 300, vec![plate], vec![spec], 1, cap)
                .and_then(|mut writer| writer.rows(0, 60_000, &[Ink::Empty(Bits::Eight)]))
                .unwrap_err()
        });
        let written = file.0.lock().unwrap().get_ref().clone();
        (err, peak, written)
    };
    // Заголовок BigTIFF — 16 байт: уместился в потолок, отказ — на первой полосе.
    let (err, peak, written) = page(16);
    assert_eq!(err, Error::Cap { cap: 16 });
    assert!(peak < 8 << 20, "выделено {peak} байт");
    assert_eq!(
        written,
        b"II\x2b\x00\x08\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00"
    );
    // В 15 байт заголовок BigTIFF не входит; классический (8 байт) вошёл бы.
    let (err, _, written) = page(15);
    assert_eq!(err, Error::Cap { cap: 15 });
    assert!(written.is_empty(), "{written:?}");
    // Функция одного файла — тот же отказ.
    let err = tiff_gray(
        50_000,
        60_000,
        Ink::Empty(Bits::Eight),
        300,
        TiffCompression::Lzw,
        16,
    )
    .unwrap_err();
    assert_eq!(err, Error::Cap { cap: 16 });
}

#[test]
fn small_cap_is_cap_error() {
    let mut rng = Rng(3);
    let ink = rng.bytes(200 * 200);
    for c in [TiffCompression::Lzw, TiffCompression::None] {
        let full = tiff_gray(200, 200, Ink::U8(&ink), 72, c, u64::MAX).unwrap();
        let cap = full.len() as u64 - 1;
        assert_eq!(
            tiff_gray(200, 200, Ink::U8(&ink), 72, c, cap).unwrap_err(),
            Error::Cap { cap }
        );
        let exact = tiff_gray(200, 200, Ink::U8(&ink), 72, c, full.len() as u64).unwrap();
        assert_eq!(exact, full, "потолок не меняет байты");
    }
    let full = png_gray(200, 200, Ink::U8(&ink), 72, u64::MAX).unwrap();
    let cap = full.len() as u64 - 1;
    assert_eq!(
        png_gray(200, 200, Ink::U8(&ink), 72, cap).unwrap_err(),
        Error::Cap { cap }
    );
    assert_eq!(
        png_gray(200, 200, Ink::U8(&ink), 72, cap + 1).unwrap(),
        full
    );
}

#[test]
fn usage_errors() {
    let ink = [0u8; 4];
    assert!(matches!(
        tiff_gray(3, 1, Ink::U8(&ink), 72, TiffCompression::Lzw, u64::MAX),
        Err(Error::Usage(_))
    ));
    assert!(matches!(
        tiff_gray(
            0,
            1,
            Ink::Empty(Bits::Eight),
            72,
            TiffCompression::Lzw,
            u64::MAX
        ),
        Err(Error::Usage(_))
    ));
    assert!(matches!(
        tiff_gray(
            1,
            1,
            Ink::Empty(Bits::Eight),
            0,
            TiffCompression::Lzw,
            u64::MAX
        ),
        Err(Error::Usage(_))
    ));
    let words = [0u16; 4];
    assert!(matches!(
        tiff_composite(
            2,
            2,
            &[(Ink::U16(&words), Equivalent::PROCESS[0])],
            72,
            TiffCompression::Lzw,
            u64::MAX
        ),
        Err(Error::Usage(_))
    ));
    assert!(matches!(
        png_gray(2, 3, Ink::U8(&ink), 72, u64::MAX),
        Err(Error::Usage(_))
    ));
}

#[test]
fn libtiff_reads_the_files() {
    use std::path::Path;
    use std::process::Command;
    // Платформа — через `cfg!` в теле: атрибутов cfg по платформе в крейте нет (A1).
    if !cfg!(target_os = "macos") {
        eprintln!("libtiff Homebrew — только macOS: пропуск");
        return;
    }
    let tools = [
        "/opt/homebrew/bin/tiffcp",
        "/opt/homebrew/bin/tiffcmp",
        "/opt/homebrew/bin/tiffinfo",
    ];
    if std::env::var_os("PDFE_GSREF_SKIP").is_some() || tools.iter().any(|t| !Path::new(t).exists())
    {
        eprintln!("libtiff нет — пропуск");
        return;
    }
    let dir = std::env::temp_dir().join(format!("pdfe-plates-libtiff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut rng = Rng(11);
    let cases: Vec<(String, u32, u32, bool)> = vec![
        ("noise8".into(), 4096, 40, false),
        ("small".into(), 7, 3, false),
        ("wide16".into(), 1000, 70, true),
        ("composite".into(), 300, 200, false),
    ];
    for (name, w, h, sixteen) in cases {
        let n = (w * h) as usize;
        let ink8 = rng.bytes(n);
        let ink16 = rng.words(n);
        let make = |c| {
            if name == "composite" {
                let plates = [
                    (Ink::U8(&ink8), Equivalent::PROCESS[1]),
                    (Ink::U8(&ink8[..]), Equivalent([9828, 0, 29484, 100])),
                ];
                tiff_composite(w, h, &plates, 300, c, u64::MAX).unwrap()
            } else if sixteen {
                tiff_gray(w, h, Ink::U16(&ink16), 300, c, u64::MAX).unwrap()
            } else {
                tiff_gray(w, h, Ink::U8(&ink8), 300, c, u64::MAX).unwrap()
            }
        };
        let lzw = dir.join(format!("{name}-lzw.tif"));
        let raw = dir.join(format!("{name}-raw.tif"));
        std::fs::write(&lzw, make(TiffCompression::Lzw)).unwrap();
        std::fs::write(&raw, make(TiffCompression::None)).unwrap();
        let info = Command::new(tools[2]).arg("-D").arg(&lzw).output().unwrap();
        let stderr = String::from_utf8_lossy(&info.stderr);
        assert!(
            info.status.success() && stderr.trim().is_empty(),
            "{name}: tiffinfo: {stderr}"
        );
        let a = dir.join(format!("{name}-a.tif"));
        let b = dir.join(format!("{name}-b.tif"));
        for (src, dst) in [(&lzw, &a), (&raw, &b)] {
            let cp = Command::new(tools[0])
                .args(["-c", "none", "-r", "1"])
                .arg(src)
                .arg(dst)
                .output()
                .unwrap();
            assert!(
                cp.status.success(),
                "{name}: tiffcp: {}",
                String::from_utf8_lossy(&cp.stderr)
            );
        }
        let cmp = Command::new(tools[1]).arg(&a).arg(&b).output().unwrap();
        assert!(
            cmp.status.success() && cmp.stdout.is_empty(),
            "{name}: tiffcmp: {}{}",
            String::from_utf8_lossy(&cmp.stdout),
            String::from_utf8_lossy(&cmp.stderr)
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- PNG

fn chunks(b: &[u8]) -> Vec<(String, Vec<u8>)> {
    assert_eq!(&b[..8], b"\x89PNG\r\n\x1a\n");
    let mut at = 8;
    let mut out = Vec::new();
    while at < b.len() {
        let n = u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize;
        let kind = String::from_utf8_lossy(&b[at + 4..at + 8]).into_owned();
        out.push((kind, b[at + 8..at + 8 + n].to_vec()));
        at += 12 + n;
    }
    out
}

#[test]
fn png_decodes_to_the_same_samples_and_has_only_plain_chunks() {
    let mut rng = Rng(21);
    for (w, h) in [(1u32, 1u32), (17, 9), (640, 33)] {
        let ink8 = rng.bytes((w * h) as usize);
        let ink16 = rng.words((w * h) as usize);
        for (file, bits) in [
            (png_gray(w, h, Ink::U8(&ink8), 300, u64::MAX).unwrap(), 8u8),
            (png_gray(w, h, Ink::U16(&ink16), 300, u64::MAX).unwrap(), 16),
        ] {
            let decoder = png::Decoder::new(std::io::Cursor::new(&file));
            let mut reader = decoder.read_info().unwrap();
            let mut buf = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut buf).unwrap();
            assert_eq!(info.color_type, png::ColorType::Grayscale);
            assert_eq!(info.bit_depth as u8, bits);
            let want: Vec<u8> = if bits == 8 {
                file_values8(&ink8)
            } else {
                ink16
                    .iter()
                    .flat_map(|v| (65535 - v).to_be_bytes())
                    .collect()
            };
            assert_eq!(&buf[..info.buffer_size()], &want[..], "{w}×{h} {bits}");
            let kinds: Vec<String> = chunks(&file).into_iter().map(|(k, _)| k).collect();
            assert_eq!(kinds.first().map(String::as_str), Some("IHDR"));
            assert_eq!(kinds.last().map(String::as_str), Some("IEND"));
            for kind in &kinds {
                assert!(
                    ["IHDR", "pHYs", "IDAT", "IEND"].contains(&kind.as_str()),
                    "{kind}"
                );
            }
        }
    }
}

#[test]
fn png_phys_follows_dpi() {
    for dpi in [72u32, 300, 2400] {
        let file = png_gray(2, 2, Ink::Empty(Bits::Eight), dpi, u64::MAX).unwrap();
        let phys = chunks(&file)
            .into_iter()
            .find(|(k, _)| k == "pHYs")
            .unwrap()
            .1;
        let x = u32::from_be_bytes([phys[0], phys[1], phys[2], phys[3]]);
        let y = u32::from_be_bytes([phys[4], phys[5], phys[6], phys[7]]);
        assert_eq!(phys[8], 1, "единица — метр");
        assert_eq!(x, y);
        assert_eq!(u64::from(x), (u64::from(dpi) * 10_000 + 127) / 254);
        // обратно в dpi — с точностью до половины точки на метр
        assert!(
            (f64::from(x) * 0.0254 - f64::from(dpi)).abs() < 0.0254,
            "{dpi}: {x}"
        );
    }
}

#[test]
fn png_noise_and_tiny_fit_the_estimate_and_repeat() {
    let mut rng = Rng(31);
    for (w, h) in [(1u32, 1u32), (3, 1), (2480, 50), (9000, 3)] {
        let ink8 = rng.bytes((w * h) as usize);
        let ink16 = rng.words((w * h) as usize);
        let a = png_gray(w, h, Ink::U8(&ink8), 300, u64::MAX).unwrap();
        let b = png_gray(w, h, Ink::U16(&ink16), 300, u64::MAX).unwrap();
        assert!(
            a.len() as u64 <= worst_size(Format::Png, w, h, Bits::Eight, 1),
            "{w}×{h}"
        );
        assert!(
            b.len() as u64 <= worst_size(Format::Png, w, h, Bits::Sixteen, 1),
            "{w}×{h}"
        );
        assert_eq!(
            a,
            png_gray(w, h, Ink::U8(&ink8), 300, u64::MAX).unwrap(),
            "повтор"
        );
        let white = png_gray(w, h, Ink::Empty(Bits::Eight), 300, u64::MAX).unwrap();
        let zeros = vec![0u8; (w * h) as usize];
        assert_eq!(
            white,
            png_gray(w, h, Ink::U8(&zeros), 300, u64::MAX).unwrap(),
            "пусто = нули"
        );
    }
}

// ---------------------------------------------------------------- композит

#[test]
fn process_plate_lands_on_its_channel_and_full_spot_on_all() {
    let mut rng = Rng(41);
    let w = 300usize;
    let v = rng.bytes(w);
    for (channel, eq) in Equivalent::PROCESS.iter().enumerate() {
        let mut out = vec![0u8; 4 * w];
        composite_row8(&[(&v, *eq)], &mut out);
        for (x, px) in out.chunks(4).enumerate() {
            for (c, &k) in px.iter().enumerate() {
                assert_eq!(k, if c == channel { v[x] } else { 0 });
            }
        }
    }
    let base = rng.bytes(4 * w);
    let process: Vec<Vec<u8>> = (0..4)
        .map(|c| base.iter().skip(c).step_by(4).copied().collect())
        .collect();
    let spot = rng.bytes(w);
    let mut with = vec![0u8; 4 * w];
    let mut without = vec![0u8; 4 * w];
    let mut rows: Vec<(&[u8], Equivalent)> = process
        .iter()
        .zip(Equivalent::PROCESS)
        .map(|(p, e)| (p.as_slice(), e))
        .collect();
    composite_row8(&rows, &mut without);
    rows.push((&spot, Equivalent([FULL; 4])));
    composite_row8(&rows, &mut with);
    for (x, (a, b)) in with.chunks(4).zip(without.chunks(4)).enumerate() {
        for c in 0..4 {
            assert_eq!(
                u16::from(a[c]),
                (u16::from(b[c]) + u16::from(spot[x])).min(255)
            );
        }
    }
}

#[test]
fn tiff_composite_is_composite_row8_by_rows() {
    let mut rng = Rng(51);
    let (w, h) = (123u32, 45u32);
    let n = (w * h) as usize;
    let inks: Vec<Vec<u8>> = (0..6).map(|_| rng.bytes(n)).collect();
    let eqs = [
        Equivalent::PROCESS[0],
        Equivalent::PROCESS[1],
        Equivalent::PROCESS[2],
        Equivalent::PROCESS[3],
        Equivalent([4029, 14938, 25848, 10909]),
        Equivalent([0, 32704, 32760, 0]),
    ];
    let mut plates: Vec<(Ink, Equivalent)> =
        inks.iter().zip(eqs).map(|(i, e)| (Ink::U8(i), e)).collect();
    plates.push((Ink::Empty(Bits::Eight), Equivalent([FULL; 4])));
    for c in [TiffCompression::Lzw, TiffCompression::None] {
        let file = tiff_composite(w, h, &plates, 72, c, u64::MAX).unwrap();
        let t = check_layout(&file, true);
        assert_eq!(t.values(262), [5]);
        assert_eq!(t.values(277), [4]);
        assert_eq!(t.values(258), [8, 8, 8, 8]);
        assert_eq!(t.values(332), [1]);
        let got: Vec<u8> = t
            .strips(&file)
            .iter()
            .flat_map(|s| match c {
                TiffCompression::Lzw => lzw_decode(s),
                TiffCompression::None => s.to_vec(),
            })
            .collect();
        let mut want = Vec::new();
        for y in 0..h as usize {
            let rows: Vec<(&[u8], Equivalent)> = inks
                .iter()
                .zip(eqs)
                .map(|(i, e)| (&i[y * w as usize..(y + 1) * w as usize], e))
                .collect();
            let mut out = vec![0u8; 4 * w as usize];
            composite_row8(&rows, &mut out);
            want.extend(out);
        }
        assert_eq!(got, want, "{c:?}");
    }
}

// ---------------------------------------------------------------- JPEG

fn facade(w: u32, h: u32, ink: &[u8], dpi: u16, quality: u8) -> Vec<u8> {
    let inverted: Vec<u8> = ink.iter().map(|v| 255 - v).collect();
    ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: w,
            height: h,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &inverted,
        },
        &ifpdf_jpeg::EncodeOptions {
            quality,
            subsampling: ifpdf_jpeg::Subsampling::S420,
            ycc: None,
            dpi: Some(dpi),
        },
    )
    .unwrap()
}

#[test]
fn jpeg_is_the_facade_call_on_the_inverted_plate() {
    let mut rng = Rng(77);
    for (w, h) in [(1u32, 1u32), (7, 9), (300, 41)] {
        let ink = rng.bytes((w * h) as usize);
        for quality in [1u8, 75, 90, 100] {
            for dpi in [72u16, 300, 2400] {
                let ours = jpeg_gray(w, h, Ink::U8(&ink), dpi, quality).unwrap();
                assert_eq!(
                    ours,
                    facade(w, h, &ink, dpi, quality),
                    "{w}×{h} q{quality} {dpi}"
                );
                assert_eq!(ours, jpeg_gray(w, h, Ink::U8(&ink), dpi, quality).unwrap());
            }
        }
    }
}

/// Плотность JFIF (APP0): единицы и X, Y.
fn jfif_density(b: &[u8]) -> Option<(u8, u16, u16)> {
    let mut at = 2;
    while at + 4 <= b.len() && b[at] == 0xFF {
        let marker = b[at + 1];
        let len = usize::from(u16::from_be_bytes([b[at + 2], b[at + 3]]));
        if marker == 0xE0 && b.get(at + 4..at + 9) == Some(b"JFIF\0".as_slice()) {
            let x = u16::from_be_bytes([b[at + 12], b[at + 13]]);
            let y = u16::from_be_bytes([b[at + 14], b[at + 15]]);
            return Some((b[at + 11], x, y));
        }
        at += 2 + len;
    }
    None
}

/// Маркеры до начала скана.
fn markers(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 2;
    while at + 4 <= b.len() && b[at] == 0xFF {
        let marker = b[at + 1];
        out.push(marker);
        if marker == 0xDA {
            break;
        }
        at += 2 + usize::from(u16::from_be_bytes([b[at + 2], b[at + 3]]));
    }
    out
}

#[test]
fn jpeg_is_gray_baseline_with_density_equal_to_dpi() {
    let mut rng = Rng(5);
    let ink = rng.bytes(33 * 17);
    for dpi in [72u16, 300, 2400] {
        let file = jpeg_gray(33, 17, Ink::U8(&ink), dpi, 90).unwrap();
        assert_eq!(&file[..2], [0xFF, 0xD8]);
        assert_eq!(jfif_density(&file), Some((1, dpi, dpi)), "{dpi}");
        let found = markers(&file);
        assert!(found.contains(&0xC0), "базовый SOF0: {found:x?}");
        assert!(
            !found
                .iter()
                .any(|m| (0xC1..=0xCF).contains(m) && ![0xC4, 0xC8, 0xCC].contains(m))
        );
        let header = ifpdf_jpeg::read_header(&file, &ifpdf_jpeg::Limits::default()).unwrap();
        assert_eq!((header.width, header.height), (33, 17));
        assert_eq!((header.components, header.precision), (1, 8));
        assert!(!header.progressive && !header.arithmetic && !header.lossless);
        assert_eq!(header.color, ifpdf_jpeg::JpegColor::Gray);
    }
}

#[test]
fn jpeg_white_plate_decodes_to_255_and_repeats() {
    for (w, h) in [(1u32, 1u32), (17, 5), (640, 3)] {
        let white = jpeg_gray(w, h, Ink::Empty(Bits::Eight), 300, 90).unwrap();
        let zeros = vec![0u8; (w * h) as usize];
        assert_eq!(white, jpeg_gray(w, h, Ink::U8(&zeros), 300, 90).unwrap());
        assert_eq!(
            white,
            jpeg_gray(w, h, Ink::Empty(Bits::Eight), 300, 90).unwrap()
        );
        let decoded = ifpdf_jpeg::decode(&white, &ifpdf_jpeg::Limits::default(), None).unwrap();
        assert_eq!((decoded.width, decoded.height), (w, h));
        assert!(decoded.data.iter().all(|&v| v == 255), "{w}×{h}");
    }
}

#[test]
fn jpeg_noise_fits_the_estimate() {
    let mut rng = Rng(19);
    for (w, h) in [(1u32, 1u32), (7, 9), (8, 8), (64, 64), (2480, 24), (3, 700)] {
        let n = (w * h) as usize;
        let uniform = rng.bytes(n);
        let binary: Vec<u8> = rng
            .bytes(n)
            .iter()
            .map(|v| if v & 1 == 0 { 0 } else { 255 })
            .collect();
        let worst = worst_size(Format::Jpeg, w, h, Bits::Eight, 1);
        for ink in [&uniform, &binary] {
            let file = jpeg_gray(w, h, Ink::U8(ink), 2400, 100).unwrap();
            assert!(
                file.len() as u64 <= worst,
                "{w}×{h}: {} > {worst}",
                file.len()
            );
        }
    }
}

#[test]
fn jpeg_side_over_limit_is_size_error_without_allocation() {
    for (w, h) in [
        (JPEG_MAX_SIDE + 1, 1),
        (1, JPEG_MAX_SIDE + 1),
        (70_000, 70_000),
    ] {
        let (err, peak) =
            peak_of(|| jpeg_gray(w, h, Ink::Empty(Bits::Eight), 300, 90).unwrap_err());
        assert_eq!(
            err,
            Error::Size {
                what: "JPEG side",
                need: u64::from(w.max(h)),
                limit: u64::from(JPEG_MAX_SIDE),
            }
        );
        assert!(peak < 4096, "выделено {peak} байт");
    }
    // Ровно предел — файл.
    let edge = jpeg_gray(JPEG_MAX_SIDE, 1, Ink::Empty(Bits::Eight), 300, 90).unwrap();
    let header = ifpdf_jpeg::read_header(&edge, &ifpdf_jpeg::Limits::default()).unwrap();
    assert_eq!(header.width, JPEG_MAX_SIDE);
}

#[test]
fn jpeg_usage_errors() {
    let usage = |r: Result<Vec<u8>, Error>| matches!(r, Err(Error::Usage(_)));
    let words = [0u16; 4];
    let bytes = [0u8; 4];
    assert!(usage(jpeg_gray(2, 2, Ink::U16(&words), 300, 90)), "16 бит");
    assert!(
        usage(jpeg_gray(2, 2, Ink::Empty(Bits::Sixteen), 300, 90)),
        "пустая 16 бит"
    );
    assert!(usage(jpeg_gray(2, 2, Ink::U8(&bytes), 300, 0)), "q 0");
    assert!(usage(jpeg_gray(2, 2, Ink::U8(&bytes), 300, 101)), "q 101");
    assert!(usage(jpeg_gray(2, 2, Ink::U8(&bytes), 0, 90)), "dpi 0");
    assert!(usage(jpeg_gray(2, 3, Ink::U8(&bytes), 300, 90)), "длина");
    assert!(usage(jpeg_gray(0, 2, Ink::U8(&[]), 300, 90)), "ширина 0");
}

// ---------------------------------------------------------------- память выхода

/// Буфер выхода не держит запаса роста (ревью диффа S1-16, п. 2): `output_bytes` считает
/// длину, а память — ёмкость.
#[test]
fn outputs_have_no_spare_capacity() {
    let mut rng = Rng(23);
    let (w, h) = (1000u32, 300u32);
    let noise = rng.bytes((w * h) as usize);
    let other = rng.bytes((w * h) as usize);
    let files = [
        (
            "TIFF LZW шум",
            tiff_gray(w, h, Ink::U8(&noise), 300, TiffCompression::Lzw, u64::MAX).unwrap(),
        ),
        (
            "TIFF без сжатия",
            tiff_gray(w, h, Ink::U8(&noise), 300, TiffCompression::None, u64::MAX).unwrap(),
        ),
        (
            "TIFF пустая",
            tiff_gray(
                w,
                h,
                Ink::Empty(Bits::Eight),
                300,
                TiffCompression::Lzw,
                u64::MAX,
            )
            .unwrap(),
        ),
        (
            "композит LZW",
            tiff_composite(
                w,
                h,
                &[
                    (Ink::U8(&noise), Equivalent::PROCESS[0]),
                    (Ink::U8(&other), Equivalent([FULL, 9000, 0, 100])),
                ],
                300,
                TiffCompression::Lzw,
                u64::MAX,
            )
            .unwrap(),
        ),
        (
            "PNG шум",
            png_gray(w, h, Ink::U8(&noise), 300, u64::MAX).unwrap(),
        ),
        (
            "PNG пустая",
            png_gray(w, h, Ink::Empty(Bits::Eight), 300, u64::MAX).unwrap(),
        ),
    ];
    for (what, file) in &files {
        assert_eq!(file.capacity(), file.len(), "{what}");
    }
}

/// Плоское изображение TIFF (бриф S1-47, П5б, п. 3): теги по возрастанию с 34675, отсчёты
/// по виду, профиль — байты тега, полосы — пиксели как есть (LZW — после распаковки),
/// `RowsPerStrip` — правило крейта ⌊65 536 / байт строки⌋ на 3000 × 32 px.
#[test]
fn flat_tiff_image_rgb_and_gray() {
    let (w, h) = (3000u32, 32u32);
    // Профиль нечётной длины — заполнитель после значения.
    let icc: Vec<u8> = (0..101u32).map(|i| (i * 7 + 3) as u8).collect();
    for (samples, n, photometric, rps) in [
        (TiffSamples::Rgb, 3u32, 2u32, 7u32),
        (TiffSamples::Gray, 1, 1, 21),
    ] {
        let data: Vec<u8> = (0..w * h * n)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        for (compression, code) in [(TiffCompression::None, 1u32), (TiffCompression::Lzw, 5)] {
            let b =
                tiff_image(w, h, samples, &data, 150, compression, Some(&icc), u64::MAX).unwrap();
            let t = parse(&b);
            assert_eq!(t.ifd % 2, 0);
            let tags: Vec<u16> = t.entries.iter().map(|e| e.tag).collect();
            assert_eq!(
                tags,
                [
                    256, 257, 258, 259, 262, 273, 277, 278, 279, 282, 283, 284, 296, 34675
                ],
                "{samples:?}"
            );
            assert_eq!(t.values(256), [w]);
            assert_eq!(t.values(257), [h]);
            assert_eq!(t.values(258), vec![8; n as usize]);
            assert_eq!(t.values(259), [code]);
            assert_eq!(t.values(262), [photometric]);
            assert_eq!(t.values(277), [n]);
            assert_eq!(t.values(278), [rps], "{samples:?}");
            assert_eq!(t.values(282), [150]);
            let profile = t.get(34675);
            assert_eq!((profile.kind, profile.count), (7, icc.len() as u32));
            assert_eq!(profile.data, icc);
            assert_eq!(profile.outside.map(|o| o % 2), Some(0));
            let pixels: Vec<u8> = t
                .strips(&b)
                .into_iter()
                .flat_map(|strip| match compression {
                    TiffCompression::None => strip.to_vec(),
                    TiffCompression::Lzw => lzw_decode(strip),
                })
                .collect();
            assert!(pixels == data, "{samples:?} {compression:?}: пиксели");
        }
        // Без профиля — без тега 34675; длина отсчётов не та — отказ.
        let b = tiff_image(
            w,
            h,
            samples,
            &data,
            72,
            TiffCompression::None,
            None,
            u64::MAX,
        )
        .unwrap();
        assert!(parse(&b).entries.iter().all(|e| e.tag != 34675));
        assert!(matches!(
            tiff_image(
                w,
                h,
                samples,
                &data[1..],
                72,
                TiffCompression::None,
                None,
                u64::MAX
            ),
            Err(Error::Usage(_))
        ));
        assert!(matches!(
            tiff_image(w, h, samples, &data, 72, TiffCompression::None, None, 1000),
            Err(Error::Cap { .. })
        ));
    }
}
