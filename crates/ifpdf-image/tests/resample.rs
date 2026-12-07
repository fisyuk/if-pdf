//! Понижение разрешения (бриф S1-56, П1): размеры [`plan`] против выхода gs 10.08.0
//! (`docs/tasks/S1-56/measurements.md` §1, §2, «Посадка 1, шаг 0»; `research/24` §10.4),
//! отношения отсчётов [`Resampler`] без gs. Сверка отсчётов с gs — `tests/gs_fixtures.rs`.

use ifpdf_image::Limits;
use ifpdf_image::resample::{Kind, Method, Resampler, Size, plan, ppi};

const KINDS: [Kind; 3] = [Kind::Subsample, Kind::Average, Kind::Bicubic];

/// Счётчик кучи своего потока: тесты идут в разных потоках и друг другу не мешают.
mod heap {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static ON: Cell<bool> = const { Cell::new(false) };
        static NOW: Cell<i64> = const { Cell::new(0) };
        static PEAK: Cell<i64> = const { Cell::new(0) };
    }

    pub struct Count;

    fn add(delta: i64) {
        if ON.try_with(Cell::get).unwrap_or(false) {
            let now = NOW.try_with(Cell::get).unwrap_or(0) + delta;
            let _ = NOW.try_with(|n| n.set(now));
            let _ = PEAK.try_with(|p| p.set(p.get().max(now)));
        }
    }

    unsafe impl GlobalAlloc for Count {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let p = unsafe { System.alloc(layout) };
            if !p.is_null() {
                add(layout.size() as i64);
            }
            p
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            let p = unsafe { System.alloc_zeroed(layout) };
            if !p.is_null() {
                add(layout.size() as i64);
            }
            p
        }
        unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
            unsafe { System.dealloc(p, layout) };
            add(-(layout.size() as i64));
        }
        unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            let q = unsafe { System.realloc(p, layout, size) };
            if !q.is_null() {
                add(size as i64 - layout.size() as i64);
            }
            q
        }
    }

    /// Итог `f` и пик кучи потока за время `f` сверх кучи до него, байт.
    pub fn peak<T>(f: impl FnOnce() -> T) -> (T, u64) {
        NOW.set(0);
        PEAK.set(0);
        ON.set(true);
        let out = f();
        ON.set(false);
        (out, PEAK.get().max(0) as u64)
    }
}

#[global_allocator]
static HEAP: heap::Count = heap::Count;

/// Ширина выхода или `None` (не понижено).
fn width(w: u32, h: u32, matrix: [f64; 6], target: f64, threshold: f64, kind: Kind) -> Option<u32> {
    plan(w, h, ppi(matrix, w, h), target, threshold, kind).map(|s| s.width)
}

fn square(side: f64) -> [f64; 6] {
    [side, 0.0, 0.0, side, 100.0, 100.0]
}

/// М§1: RGB 300×300 в 100 pt (216 ppi), порог 1,5; столбцы — Subsample, Average, Bicubic.
#[test]
fn sizes_measurement_1() {
    let table: [(f64, [Option<u32>; 3]); 11] = [
        (72.0, [Some(100), Some(100), Some(100)]),
        (70.0, [Some(100), Some(100), Some(97)]),
        (74.0, [Some(100), Some(100), Some(102)]),
        (76.0, [Some(105), Some(105), Some(105)]),
        (100.0, [Some(138), Some(138), Some(138)]),
        (102.0, [Some(141), Some(141), Some(141)]),
        (103.0, [Some(150), Some(150), Some(143)]),
        (105.0, [Some(150), Some(150), Some(145)]),
        (140.0, [Some(194), Some(194), Some(194)]),
        (144.0, [None, None, None]),
        (150.0, [None, None, None]),
    ];
    for (target, expected) in table {
        for (kind, want) in KINDS.into_iter().zip(expected) {
            assert_eq!(
                width(300, 300, square(100.0), target, 1.5, kind),
                want,
                "цель {target}, {kind:?}"
            );
        }
    }
    // 290, 299, 310 отсчётов в 100 pt до 72 (f 2,9; 2,99; 3,1).
    for (w, block, bicubic) in [(290, 96, 100), (299, 99, 100), (310, 103, 100)] {
        for kind in [Kind::Subsample, Kind::Average] {
            assert_eq!(
                width(w, w, square(100.0), 72.0, 1.5, kind),
                Some(block),
                "{w} {kind:?}"
            );
        }
        assert_eq!(
            width(w, w, square(100.0), 72.0, 1.5, Kind::Bicubic),
            Some(bicubic),
            "{w}"
        );
    }
}

/// Порог: у gs f = 216/72 из матрицы — 2,9999999999999996, поэтому порог 3,0 не
/// понижает, 1,0 и 2,0 понижают (М§1); порог нестрогий (§10.4): ровно 2,0 при пороге
/// 2,0 понижается (10 отсчётов в 5 pt — 144 ppi, цель 72).
#[test]
fn threshold() {
    for kind in KINDS {
        assert_eq!(
            width(300, 300, square(100.0), 72.0, 3.0, kind),
            None,
            "{kind:?}"
        );
        assert_eq!(
            width(300, 300, square(100.0), 72.0, 2.0, kind),
            Some(100),
            "{kind:?}"
        );
        assert_eq!(
            width(300, 300, square(100.0), 72.0, 1.0, kind),
            Some(100),
            "{kind:?}"
        );
        assert_eq!(
            width(10, 10, square(5.0), 72.0, 2.0, kind),
            Some(5),
            "{kind:?}"
        );
        // Порог 0,5 при цели 300 (f = 0,72): повышения нет.
        assert_eq!(
            width(300, 300, square(100.0), 300.0, 0.5, kind),
            None,
            "{kind:?}"
        );
    }
}

/// М§2: разрешение рисования — меньшая ось, поворот не влияет, сдвиг — через длины осей.
#[test]
fn sizes_measurement_2() {
    let average = |matrix: [f64; 6], w: u32, h: u32| {
        plan(w, h, ppi(matrix, w, h), 72.0, 1.5, Kind::Average).map(|s| (s.width, s.height))
    };
    assert_eq!(average([100.0, 0.0, 0.0, 300.0, 0.0, 0.0], 300, 300), None);
    assert_eq!(average([300.0, 0.0, 0.0, 100.0, 0.0, 0.0], 300, 300), None);
    assert_eq!(average(square(100.0), 300, 100), None);
    assert_eq!(
        average([0.0, 100.0, -100.0, 0.0, 0.0, 0.0], 300, 300),
        Some((100, 100))
    );
    let (c, s) = (
        30f64.to_radians().cos() * 100.0,
        30f64.to_radians().sin() * 100.0,
    );
    assert_eq!(average([c, s, -s, c, 0.0, 0.0], 300, 300), Some((100, 100)));
    assert_eq!(
        average([100.0, 0.0, 50.0, 100.0, 0.0, 0.0], 300, 300),
        Some((111, 111))
    );
    // Форма с /Matrix [0.5 0 0 0.5 0 0] и изображение 200 pt формы — итоговая матрица 100 pt.
    assert_eq!(average(square(100.0), 300, 300), Some((100, 100)));
}

/// Шаг 0 П1: |f − round f| ровно 0,1 (W отсчётов в 72 pt, цель 100): 1,9 — не округлено
/// («старый бикубический», 100), 2,1; 2,9; 3,1; 3,9; 4,1 — округлено.
#[test]
fn rounding_boundary() {
    let matrix = [72.0, 0.0, 0.0, 1.0, 100.0, 100.0];
    for (w, want) in [
        (190, 100),
        (210, 105),
        (290, 96),
        (310, 103),
        (390, 97),
        (410, 102),
    ] {
        for kind in [Kind::Subsample, Kind::Average] {
            let size = plan(w, 8, ppi(matrix, w, 8), 100.0, 1.5, kind).expect("понижается");
            assert_eq!(size.width, want, "W = {w}, {kind:?}");
        }
    }
}

/// Шаг 0 П1, порог 1,0 и f = 1,04 (серое 104×104 в 72 pt, цель 100): Subsample и Average —
/// понижение с k = 1 и прежним размером (gs переписал изображение, отсчёты равны входу;
/// решение координатора по §10.12, п. 2), Bicubic — 100×100.
#[test]
fn factor_rounded_to_one() {
    let matrix = square(72.0);
    for kind in [Kind::Subsample, Kind::Average] {
        let size = plan(104, 104, ppi(matrix, 104, 104), 100.0, 1.0, kind).expect("k = 1");
        assert_eq!((size.width, size.height), (104, 104), "{kind:?}");
        assert!(matches!(
            size.method,
            Method::Subsample(1) | Method::Average(1)
        ));
    }
    let size = plan(104, 104, ppi(matrix, 104, 104), 100.0, 1.0, Kind::Bicubic).expect("Bicubic");
    assert_eq!((size.width, size.height), (100, 100));
}

/// §10.4: f > W или f > H — не понижать (2×40 при f = 3); «старый бикубический» при W или
/// H < 4 не запускается — прежний размер (3×40 при f = 2,5); 1 бит и Indexed (`Pick`) —
/// множитель округляется при любой дробной части.
#[test]
fn edges() {
    // 2×40 при f = 3: 216 ppi по обеим осям.
    let narrow = [2.0 * 72.0 / 216.0, 0.0, 0.0, 40.0 * 72.0 / 216.0, 0.0, 0.0];
    for kind in KINDS {
        assert_eq!(
            plan(2, 40, ppi(narrow, 2, 40), 72.0, 1.5, kind),
            None,
            "{kind:?}"
        );
    }
    let three = [3.0 * 72.0 / 180.0, 0.0, 0.0, 40.0 * 72.0 / 180.0, 0.0, 0.0];
    let size = plan(3, 40, ppi(three, 3, 40), 72.0, 1.5, Kind::Average).expect("Aborted");
    assert_eq!(
        (size.width, size.height, size.method),
        (3, 40, Method::Aborted)
    );
    // 300 в 100 pt до 90 (f = 2,4): Pick — k = 2, Average — «старый бикубический».
    let pick = plan(
        300,
        300,
        ppi(square(100.0), 300, 300),
        90.0,
        1.5,
        Kind::Pick,
    )
    .expect("Pick");
    assert_eq!((pick.width, pick.method), (150, Method::Pick(2)));
    let avg = plan(
        300,
        300,
        ppi(square(100.0), 300, 300),
        90.0,
        1.5,
        Kind::Average,
    )
    .expect("Cubic");
    // trunc(f32(300) / f32(2,3999999999999995)) = 124 (§10.4, п. 5).
    assert_eq!(avg.width, 124);
    assert!(matches!(avg.method, Method::Cubic(f) if (f - 2.4).abs() < 1e-5));
}

/// Изображение `w × h`, n компонент по 8 бит, через [`Resampler`].
fn run(pixels: &[u8], w: u32, h: u32, n: u8, bits: u8, size: &Size, depth: Option<u8>) -> Vec<u8> {
    let mut resampler =
        Resampler::new(w, h, n, bits, size, depth, &Limits::default()).expect("фильтр");
    let row = (w as usize * usize::from(n) * usize::from(bits)).div_ceil(8);
    let mut out = Vec::new();
    for line in pixels.chunks(row) {
        resampler
            .push(line, &mut |_, r| out.extend_from_slice(r))
            .expect("строка");
    }
    resampler.finish().expect("все строки");
    out
}

fn sized(w: u32, h: u32, factor: f64, kind: Kind) -> Size {
    // Цель 72, ppi = 72·factor: матрица w/factor pt.
    let matrix = [
        f64::from(w) / factor,
        0.0,
        0.0,
        f64::from(h) / factor,
        0.0,
        0.0,
    ];
    plan(w, h, ppi(matrix, w, h), 72.0, 1.0, kind).expect("понижается")
}

/// Постоянное изображение остаётся тем же постоянным у Subsample и Average при всех
/// множителях (и у «старого бикубического»). У Bicubic 8 бит — не дальше уровня: веса
/// gs с множителями 255/256 и 256/255 (§10.7) дают 128 → 129, как gs 10.08.0 (фикстуры
/// `const128_12_Bicubic_t1.5.fix` и `const128_17.5_Bicubic_t1.5.fix` — отсчёты 129).
/// 16 бит — постоянное у всех типов.
#[test]
fn constant_stays() {
    for kind in KINDS {
        for factor in [2.0, 3.0, 4.0, 2.057, 2.4, 4.17] {
            for value in [0u8, 1, 77, 128, 200, 255] {
                let size = sized(37, 29, factor, kind);
                let out = run(&vec![value; 37 * 29 * 3], 37, 29, 3, 8, &size, None);
                assert_eq!(out.len(), size.width as usize * size.height as usize * 3);
                let near = |v: u8| match kind {
                    Kind::Bicubic => v.abs_diff(value) <= 1,
                    _ => v == value,
                };
                assert!(
                    out.iter().all(|&v| near(v)),
                    "{kind:?} f {factor} v {value}"
                );
            }
            let value = 0x9A3Cu16;
            let size = sized(37, 29, factor, kind);
            let input: Vec<u8> = (0..37 * 29).flat_map(|_| value.to_be_bytes()).collect();
            let out = run(&input, 37, 29, 1, 16, &size, None);
            assert!(
                out.chunks(2).all(|p| p == value.to_be_bytes()),
                "16 бит {kind:?} f {factor}"
            );
        }
    }
}

/// Average при целом f — ⌊сумма блока / f²⌋; Subsample — отсчёт ⌊f/2⌋ блока (изображение с
/// кодом позиции); 16 бит — те же правила.
#[test]
fn block_rules() {
    let (w, h) = (23u32, 17u32);
    let code = |x: u32, y: u32| ((x * 7 + y * 31) % 256) as u8;
    let pixels: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).map(move |x| code(x, y)))
        .collect();
    let wide: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).flat_map(move |x| (u16::from(code(x, y)) * 256 + 3).to_be_bytes()))
        .collect();
    for k in [2u32, 3, 4] {
        let size = sized(w, h, f64::from(k), Kind::Subsample);
        assert_eq!((size.width, size.height), (w / k, h / k));
        let out = run(&pixels, w, h, 1, 8, &size, None);
        let out16 = run(&wide, w, h, 1, 16, &size, None);
        for j in 0..h / k {
            for i in 0..w / k {
                let at = (j * (w / k) + i) as usize;
                let src = code(k * i + k / 2, k * j + k / 2);
                assert_eq!(out[at], src, "Subsample k {k} ({i}, {j})");
                let v16 = u16::from_be_bytes([out16[2 * at], out16[2 * at + 1]]);
                assert_eq!(v16, u16::from(src) * 256 + 3, "Subsample 16 бит k {k}");
            }
        }
        let size = sized(w, h, f64::from(k), Kind::Average);
        let out = run(&pixels, w, h, 1, 8, &size, None);
        let out16 = run(&wide, w, h, 1, 16, &size, None);
        for j in 0..h / k {
            for i in 0..w / k {
                let block = (0..k).flat_map(|dy| (0..k).map(move |dx| (k * i + dx, k * j + dy)));
                let sum: u32 = block.clone().map(|(x, y)| u32::from(code(x, y))).sum();
                let sum16: u32 = block.map(|(x, y)| u32::from(code(x, y)) * 256 + 3).sum();
                let at = (j * (w / k) + i) as usize;
                assert_eq!(
                    u32::from(out[at]),
                    sum / (k * k),
                    "Average k {k} ({i}, {j})"
                );
                let v16 = u16::from_be_bytes([out16[2 * at], out16[2 * at + 1]]);
                assert_eq!(u32::from(v16), sum16 / (k * k), "Average 16 бит k {k}");
            }
        }
    }
}

/// `Pick` у 1, 2, 4 бит берёт отсчёт блока без растяжения: индексы и биты те же.
#[test]
fn pick_keeps_samples() {
    for bits in [1u8, 2, 4, 8] {
        let (w, h) = (19u32, 11u32);
        let max = (1u32 << bits) - 1;
        let value = |x: u32, y: u32| (x * 3 + y * 5) % (max + 1);
        let mut pixels = Vec::new();
        for y in 0..h {
            let mut row = vec![0u8; (w as usize * usize::from(bits)).div_ceil(8)];
            for x in 0..w {
                let bit = x as usize * usize::from(bits);
                row[bit / 8] |= (value(x, y) as u8) << (8 - usize::from(bits) - bit % 8);
            }
            pixels.extend(row);
        }
        let matrix = [f64::from(w) / 2.4, 0.0, 0.0, f64::from(h) / 2.4, 0.0, 0.0];
        let size = plan(w, h, ppi(matrix, w, h), 72.0, 1.5, Kind::Pick).expect("Pick");
        assert_eq!(size.method, Method::Pick(2));
        let out = run(&pixels, w, h, 1, bits, &size, None);
        let row = (size.width as usize * usize::from(bits)).div_ceil(8);
        for j in 0..size.height {
            for i in 0..size.width {
                let bit = i as usize * usize::from(bits);
                let byte = out[j as usize * row + bit / 8];
                let got = u32::from(byte >> (8 - usize::from(bits) - bit % 8)) & max;
                assert_eq!(got, value(2 * i + 1, 2 * j + 1), "{bits} бит ({i}, {j})");
            }
        }
    }
}

/// Пределы: окно и веса считаются до выделения; f = 1000 — время и память в пределах.
#[test]
fn limits() {
    let small = Limits {
        image_bytes: 1 << 30,
        codec_memory: 1000,
    };
    let size = sized(3000, 3000, 1000.0, Kind::Bicubic);
    assert_eq!((size.width, size.height), (3, 3));
    assert!(Resampler::new(3000, 3000, 1, 8, &size, None, &small).is_err());
    for kind in [Kind::Bicubic, Kind::Average, Kind::Subsample] {
        let size = sized(3000, 3000, 1000.0, kind);
        let started = std::time::Instant::now();
        let mut resampler =
            Resampler::new(3000, 3000, 1, 8, &size, None, &Limits::default()).expect("фильтр");
        let row = vec![200u8; 3000];
        let mut rows = 0;
        for _ in 0..3000 {
            resampler.push(&row, &mut |_, _| rows += 1).expect("строка");
        }
        resampler.finish().expect("все строки");
        assert_eq!(rows, 3, "{kind:?}");
        assert!(
            started.elapsed().as_secs() < 20,
            "{kind:?}: {:?}",
            started.elapsed()
        );
    }
}

/// Окно строк не растёт с множителем: наибольшая память окна за прогон не больше той, что
/// проверил предел при создании («старый бикубический» и Bicubic при F = 50,5), а предел
/// на байт меньше — отказ до выделения.
#[test]
fn window_memory_bounded() {
    for kind in [Kind::Average, Kind::Bicubic] {
        let size = sized(2000, 2000, 50.5, kind);
        if kind == Kind::Average {
            assert!(matches!(size.method, Method::Cubic(_)), "{:?}", size.method);
        }
        let mut resampler =
            Resampler::new(2000, 2000, 1, 8, &size, None, &Limits::default()).expect("фильтр");
        let budget = resampler.budget();
        let row = vec![90u8; 2000];
        let mut peak = 0;
        for _ in 0..2000 {
            resampler.push(&row, &mut |_, _| {}).expect("строка");
            peak = peak.max(resampler.memory());
        }
        resampler.finish().expect("все строки");
        assert!(
            peak > 0 && peak <= budget,
            "{kind:?}: пик {peak}, предел {budget}"
        );
        let tight = Limits {
            image_bytes: 1 << 30,
            codec_memory: budget - 1,
        };
        assert!(
            matches!(
                Resampler::new(2000, 2000, 1, 8, &size, None, &tight),
                Err(ifpdf_image::Error::Limit { .. })
            ),
            "{kind:?}"
        );
    }
}

/// Наименьший `codec_memory`, при котором [`Resampler::new`] проходит, — память, которую
/// он проверил.
fn checked(w: u32, h: u32, n: u8, bits: u8, size: &Size) -> u64 {
    let (mut lo, mut hi) = (0u64, 1u64 << 40);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let limits = Limits {
            image_bytes: 1 << 40,
            codec_memory: mid,
        };
        if Resampler::new(w, h, n, bits, size, None, &limits).is_ok() {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// Вся куча прогона (создание, все строки, конец) не больше памяти, которую проверил
/// предел при создании; при пределе ниже неё — отказ, и куча до отказа не больше предела
/// (веса Bicubic по x и по y вместе). Случаи — проба ревью диффа П1 (М1): все типы,
/// большой F, широкие строки, 8 и 16 бит, 1, 3, 4 компоненты.
#[test]
fn heap_within_checked_memory() {
    let cases: [(u32, u32, u8, u8, f64, Kind); 8] = [
        (2000, 2000, 1, 8, 50.5, Kind::Average),
        (2000, 2000, 1, 8, 50.5, Kind::Bicubic),
        (20000, 40, 3, 8, 2.4, Kind::Average),
        (20000, 40, 3, 8, 2.4, Kind::Bicubic),
        (20000, 40, 3, 16, 2.4, Kind::Bicubic),
        (20000, 40, 3, 8, 3.0, Kind::Average),
        (20000, 40, 3, 8, 3.0, Kind::Subsample),
        (20000, 40, 4, 16, 1.2, Kind::Average),
    ];
    for (w, h, n, bits, factor, kind) in cases {
        let what = format!("{w}×{h}×{n} {bits} бит {kind:?} f {factor}");
        let size = sized(w, h, factor, kind);
        let need = checked(w, h, n, bits, &size);
        let limits = Limits {
            image_bytes: 1 << 40,
            codec_memory: need,
        };
        let line = vec![123u8; (w as usize * usize::from(n) * usize::from(bits)).div_ceil(8)];
        let (rows, peak) = heap::peak(|| {
            let mut resampler =
                Resampler::new(w, h, n, bits, &size, None, &limits).expect("фильтр");
            let mut rows = 0;
            for _ in 0..h {
                resampler
                    .push(&line, &mut |_, _| rows += 1)
                    .expect("строка");
            }
            resampler.finish().expect("все строки");
            rows
        });
        assert_eq!(rows, size.height, "{what}");
        println!(
            "{what}: {:?}, пик кучи {peak}, проверено {need}",
            size.method
        );
        assert!(peak <= need, "{what}: пик кучи {peak} > проверено {need}");
        for part in [1, 2, 3, 4, 5, 6, 7] {
            let tight = Limits {
                image_bytes: 1 << 40,
                codec_memory: need * part / 8,
            };
            let (result, peak) =
                heap::peak(|| Resampler::new(w, h, n, bits, &size, None, &tight).map(|_| ()));
            assert!(
                matches!(result, Err(ifpdf_image::Error::Limit { .. })),
                "{what}: предел {}",
                tight.codec_memory
            );
            assert!(
                peak <= tight.codec_memory,
                "{what}: до отказа куча {peak} > предел {}",
                tight.codec_memory
            );
        }
    }
}

/// `Size`, собранный вызывающим с блоком 0 или множителем не из [1, ∞), — ошибка
/// `Resampler::new`, а не паника в `push` и не выход (ревью диффа П1, М8).
#[test]
fn bad_size_refused() {
    for method in [
        Method::Subsample(0),
        Method::Average(0),
        Method::Pick(0),
        Method::Cubic(0.0),
        Method::Cubic(0.5),
        Method::Cubic(f32::NAN),
        Method::Cubic(f32::INFINITY),
    ] {
        let size = Size {
            width: 4,
            height: 4,
            method,
            factor: 0.0,
        };
        let outcome = std::panic::catch_unwind(|| {
            let mut resampler = Resampler::new(8, 8, 1, 8, &size, None, &Limits::default())?;
            for _ in 0..8 {
                resampler.push(&[7u8; 8], &mut |_, _| {})?;
            }
            resampler.finish()
        });
        assert!(
            matches!(outcome, Ok(Err(ifpdf_image::Error::NotReady(_)))),
            "{method:?}: {outcome:?}"
        );
    }
}

/// Бомба: изображение 2³¹ отсчётов — отказ пределом `image_bytes` до выделения.
#[test]
fn bomb_refused_before_allocation() {
    for kind in [Kind::Average, Kind::Bicubic, Kind::Subsample] {
        let size = sized(65_536, 32_768, 2.0, kind);
        assert!(
            matches!(
                Resampler::new(65_536, 32_768, 1, 8, &size, None, &Limits::default()),
                Err(ifpdf_image::Error::Limit {
                    what: "image_bytes",
                    ..
                })
            ),
            "{kind:?}"
        );
    }
}
