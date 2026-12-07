//! `/Interpolate` точно по `research/24` §4.4 (вариант (А) брифа S1-17, решение Ильи
//! 2026-11-28) — случаи §9 I1–I27 без gs: вход фильтра и число на выходе — `ifpdf-image`
//! (п. 1, п. 6), прямоугольник и фильтр — `ifpdf-raster` (§4.2, п. 2–5, 8), цвет —
//! `ifpdf-color::quant` (DeviceGray — K-кривая, DeviceCMYK — путь K, §3.6). Столбец
//! «Ожидается» §9 — замер gs 10.08.0.

use ifpdf_color::quant::{Intent, cmyk, eight, gray_k};
use ifpdf_image::{Decode, Rules};
use ifpdf_raster::PixelRect;
use ifpdf_raster::image::{
    Axis, Branch, Context, Depth, Filter, FilterRules, FilterSpec, Kind, Placement,
    Rules as GeomRules, Target,
};

/// CTM одного `cm` на базовой матрице страницы 72 dpi (§2.1).
fn page_ctm(cm: [f64; 6], height: f64) -> [f32; 6] {
    let hpx = (f64::from(height as f32) + 0.5).floor();
    let [a, b, c, d, e, f] = cm.map(|v| f64::from(v as f32));
    [
        a as f32,
        (-b) as f32,
        c as f32,
        (-d) as f32,
        e as f32,
        (-f + hpx) as f32,
    ]
}

/// Пространство случая.
#[derive(Clone, Copy, PartialEq)]
enum Space {
    Gray,
    Cmyk,
}

struct Case {
    id: &'static str,
    w: u32,
    h: u32,
    bits: u8,
    space: Space,
    /// Данные по строкам.
    data: Vec<Vec<u8>>,
    /// Пары `/Decode` по компонентам; одна пара — у всех.
    decode: Vec<(f32, f32)>,
    /// `/Interpolate`.
    interp: bool,
    cm: [f64; 6],
    page: (u32, u32),
    /// Ожидаемая пластина K `tiffsep` («x… y…: строки» или пусто).
    k: &'static str,
    /// Значение пластин C, M, Y `tiffsep` у закрашенных пикселей (CMYK).
    cmy: Option<u8>,
    /// Пластина K `psdcmyk16` по строке прямоугольника, если в §9 дана.
    k16: Option<Vec<u16>>,
}

fn gray(
    id: &'static str,
    w: u32,
    h: u32,
    data: &[&[u8]],
    cm: [f64; 6],
    page: (u32, u32),
    k: &'static str,
) -> Case {
    Case {
        id,
        w,
        h,
        bits: 8,
        space: Space::Gray,
        data: data.iter().map(|r| r.to_vec()).collect(),
        decode: vec![(0.0, 1.0)],
        interp: true,
        cm,
        page,
        k,
        cmy: None,
        k16: None,
    }
}

/// CMYK 2×1 с C = M = Y = 0 и K строки `k_samples` (отсчёты по `bits`).
fn cmyk_case(
    id: &'static str,
    bits: u8,
    k_samples: &[u16],
    decode: (f32, f32),
    scale: f64,
    k: &'static str,
) -> Case {
    let w = k_samples.len() as u32;
    let mut bitsout: Vec<u8> = Vec::new();
    let mut acc: u32 = 0;
    let mut n = 0;
    for &ks in k_samples {
        for v in [0, 0, 0, ks] {
            if bits == 16 {
                bitsout.extend_from_slice(&v.to_be_bytes());
            } else if bits == 8 {
                bitsout.push(v as u8);
            } else {
                acc = (acc << bits) | u32::from(v);
                n += u32::from(bits);
                while n >= 8 {
                    n -= 8;
                    bitsout.push((acc >> n) as u8);
                }
            }
        }
    }
    if n > 0 {
        bitsout.push((acc << (8 - n)) as u8);
    }
    Case {
        id,
        w,
        h: 1,
        bits,
        space: Space::Cmyk,
        data: vec![bitsout],
        decode: vec![decode],
        interp: true,
        cm: [scale, 0.0, 0.0, 1.0, 0.0, 0.0],
        page: (scale as u32, 1),
        k,
        cmy: None,
        k16: None,
    }
}

/// Пластина `tiffsep` по строке «x0–1 y0–1: DF 9F / 5F 1F».
fn expected(text: &str, width: u32, height: u32) -> Vec<u8> {
    let mut plate = vec![0u8; (width * height) as usize];
    let range = |t: &str| -> u32 { t.split_once('–').map_or(t, |(a, _)| a).parse().unwrap() };
    let (head, rows) = text.split_once(": ").unwrap();
    let (xs, ys) = head.split_once(' ').unwrap();
    let (x0, y0) = (range(&xs[1..]), range(&ys[1..]));
    for (dy, row) in rows.split(" / ").enumerate() {
        for (dx, token) in row.split(' ').enumerate() {
            let v = if token == ".." {
                0
            } else {
                u8::from_str_radix(token, 16).unwrap()
            };
            plate[((y0 + dy as u32) * width + x0 + dx as u32) as usize] = v;
        }
    }
    plate
}

/// Пластины K (16 бит) и C (16 бит, у CMYK — та же для M и Y) страницы.
fn render(c: &Case, rules: &Rules, filter_rules: &FilterRules) -> (Vec<u16>, Vec<u16>) {
    render_with(c, rules, filter_rules, &GeomRules::default())
}

/// Цвет пикселя: DeviceGray — K-кривая, DeviceCMYK — путь K (§3.6); C, M, Y — по C.
fn paint(c: &Case, k: &mut [u16], cyan: &mut [u16], at: usize, numbers: impl Fn(usize) -> f32) {
    if c.space == Space::Gray {
        k[at] = gray_k(numbers(0), Intent::RelativeColorimetric);
    } else {
        cyan[at] = cmyk(numbers(0));
        k[at] = cmyk(numbers(3));
    }
}

/// Как [`render`], с правилами геометрии `geom`. Без интерполяции (§4.1) — выборка §2.
fn render_with(
    c: &Case,
    rules: &Rules,
    filter_rules: &FilterRules,
    geom: &GeomRules,
) -> (Vec<u16>, Vec<u16>) {
    let comps = if c.space == Space::Gray { 1 } else { 4 };
    let pairs = match c.decode[..] {
        [one] => vec![one; comps],
        _ => c.decode.clone(),
    };
    let decode = Decode::new(&pairs, c.bits, *rules);
    let (pw, ph) = c.page;
    let page = PixelRect {
        x0: 0,
        y0: 0,
        x1: pw as i32,
        y1: ph as i32,
    };
    let branch = match (c.bits, comps) {
        (16, _) => Branch::Frac,
        (_, 1) => Branch::Mono,
        _ => Branch::Color,
    };
    let placement = Placement::new(
        &page_ctm(c.cm, f64::from(ph)),
        c.w,
        c.h,
        branch,
        Kind::Image,
        Context::Page,
        geom,
    );
    let mut k = vec![0u16; (pw * ph) as usize];
    let mut cyan = vec![0u16; (pw * ph) as usize];
    let Some(interp) = placement.interpolates(c.interp) else {
        for (j, data) in c.data.iter().enumerate() {
            placement
                .row_spans(j as u32, &page, u64::MAX, |y, x0, x1, i| {
                    let mut numbers = vec![0f32; comps];
                    decode.numbers(data, i, &mut numbers);
                    for x in x0..x1 {
                        let at = (y as u32 * pw + x as u32) as usize;
                        paint(c, &mut k, &mut cyan, at, |n| numbers[n]);
                    }
                })
                .unwrap();
        }
        return (k, cyan);
    };
    let (cols, rows) = interp.ranges(&page);
    let spec = FilterSpec {
        x: Axis {
            n: c.w,
            m: interp.wout,
        },
        y: Axis {
            n: c.h,
            m: interp.hout,
        },
        components: comps,
        depth: if c.bits == 16 {
            Depth::Frac
        } else {
            Depth::Byte
        },
        target: Target::Image,
        reverse_row: interp.reverse_row,
    };
    let mut filter = Filter::new(
        &spec,
        cols.clone(),
        rows,
        filter_rules,
        &ifpdf_raster::Limits::default(),
    )
    .unwrap();
    for (j, data) in c.data.iter().enumerate() {
        let mut input = vec![0u16; c.w as usize * comps];
        for x in 0..c.w {
            let at = x as usize * comps;
            decode.filter_input(data, x, &mut input[at..at + comps]);
        }
        filter
            .push(j as u32, &input, |row, out| {
                for (n, col) in cols.clone().enumerate() {
                    let (x, y) = interp.device(col, row);
                    let at = (y as u32 * pw + x as u32) as usize;
                    let v = &out[n * comps..n * comps + comps];
                    paint(c, &mut k, &mut cyan, at, |n| decode.filter_number(n, v[n]));
                }
            })
            .unwrap();
    }
    assert!(filter.done(), "{}", c.id);
    (k, cyan)
}

fn cases() -> Vec<Case> {
    let x2: &[&[u8]] = &[&[0x00, 0xFF], &[0xFF, 0x00]];
    let mut all = vec![
        gray(
            "I1",
            2,
            2,
            x2,
            [8.0, 0.0, 0.0, 8.0, 1.3, 1.3],
            (10, 10),
            "x1–8 y1–8: FF FF E4 A5 5A 1B .. .. / FE FD DC A2 5D 23 02 01 / DD DC C4 99 66 3B 23 22 / A2 A2 99 89 76 66 5D 5D / 5D 5D 66 76 89 99 A2 A2 / 22 23 3B 66 99 C4 DC DD / 01 02 23 5D A2 DC FD FE / .. .. 1B 5A A5 E4 FF FF",
        ),
        gray(
            "I3",
            2,
            1,
            &[&[0x00, 0xFF]],
            [3.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (3, 1),
            "x0–1 y0: FF 7F",
        ),
        gray(
            "I9",
            4,
            1,
            &[&[0x00, 0xFF, 0x00, 0xFF]],
            [2.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (2, 1),
            "x0–1 y0: 93 6C",
        ),
        gray(
            "I10",
            2,
            1,
            &[&[0x00, 0xFF]],
            [3.0, 0.0, 0.0, 1.0, 0.6, 0.0],
            (5, 1),
            "x1–2 y0: FF 7F",
        ),
        gray(
            "I11",
            2,
            1,
            &[&[0x00, 0xFF]],
            [1.4, 0.0, 0.0, 1.0, 0.3, 0.0],
            (3, 1),
            "x0 y0: 7F",
        ),
        gray(
            "I12",
            2,
            2,
            x2,
            [0.0, 8.0, -8.0, 0.0, 9.3, 1.3],
            (10, 10),
            "x1–8 y1–8: .. 01 22 5D A2 DD FE FF / .. 02 23 5D A2 DC FD FF / 1B 23 3B 66 99 C4 DC E4 / 5A 5D 66 76 89 99 A2 A5 / A5 A2 99 89 76 66 5D 5A / E4 DC C4 99 66 3B 23 1B / FF FD DC A2 5D 23 02 .. / FF FE DD A2 5D 22 01 ..",
        ),
        gray(
            "I13",
            2,
            2,
            x2,
            [8.0, 0.0, 0.0, 8.0, -3.3, 1.3],
            (10, 10),
            "x0–4 y1–8: A5 5A 1B .. .. / A2 5D 23 02 01 / 99 66 3B 23 22 / 89 76 66 5D 5D / 76 89 99 A2 A2 / 66 99 C4 DC DD / 5D A2 DC FD FE / 5A A5 E4 FF FF",
        ),
        Case {
            k16: Some(vec![60396, 10278, 60396]),
            ..gray(
                "I14",
                6,
                1,
                &[&[0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00]],
                [3.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                (3, 1),
                "x0–2 y0: EB 28 EB",
            )
        },
        gray(
            "I15",
            9,
            1,
            &[&[0x00, 0x20, 0x40, 0x60, 0x80, 0xA0, 0xC0, 0xE0, 0xFF]],
            [3.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (3, 1),
            "x0–2 y0: DC 7F 22",
        ),
        gray(
            "I16",
            8,
            1,
            &[&[0x00, 0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0xFF]],
            [3.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (3, 1),
            "x0–2 y0: 98 7F 67",
        ),
        gray(
            "I17",
            1,
            4,
            &[&[0x00], &[0xFF], &[0x00], &[0xFF]],
            [1.0, 0.0, 0.0, 2.0, 0.0, 0.0],
            (1, 2),
            "x0 y0–1: 93 / 6C",
        ),
        gray(
            "I18",
            3,
            1,
            &[&[0x00, 0xFF, 0x00]],
            [3.0, 0.0, 0.0, 2.0, 0.0, 0.0],
            (3, 2),
            "x0–2 y0–1: F1 1C F1 / F1 1C F1",
        ),
        gray(
            "I19",
            4,
            2,
            &[&[0x00, 0xFF, 0x00, 0xFF], &[0xFF, 0xFF, 0x00, 0x00]],
            [2.0, 0.0, 0.0, 4.0, 0.0, 0.0],
            (2, 4),
            "x0–1 y0–3: 96 69 / 74 8B / 32 CD / 11 EE",
        ),
        gray(
            "I22",
            4,
            2,
            &[&[0x00, 0xFF, 0x00, 0xFF], &[0x00, 0x00, 0xFF, 0xFF]],
            [0.0, 2.0, -1.0, 0.0, 1.0, 0.0],
            (1, 2),
            "x0 y0–1: 40 / BF",
        ),
    ];
    all.push(Case {
        k16: Some(vec![
            62965, 62451, 61422, 59108, 55255, 49342, 42404, 34436, 26214, 18246, 11308, 5397,
            1798, 0, 0, 0,
        ]),
        ..cmyk_case(
            "I20",
            8,
            &[0xEC, 0x00],
            (0.0, 1.0),
            16.0,
            "x0–15 y0: F5 F3 EF E6 D7 C0 A5 86 66 47 2C 15 07 .. .. ..",
        )
    });
    all.push(cmyk_case(
        "I21",
        8,
        &[0x00, 0xFF, 0xC2, 0x9A, 0xEA],
        (0.0, 1.0),
        8.0,
        "x0–7 y0: .. 70 F2 DB B2 A0 C6 EB",
    ));
    all.push(Case {
        k16: Some(vec![4883, 4625, 4883, 4625]),
        ..cmyk_case(
            "I23",
            16,
            &[0x1234, 0x1234],
            (0.0, 1.0),
            4.0,
            "x0–3 y0: 13 12 13 12",
        )
    });
    all.push(Case {
        k16: Some(vec![0, 16446, 51398, 65535]),
        ..cmyk_case(
            "I24",
            16,
            &[0x0000, 0xFFFF],
            (1.0, 0.0),
            4.0,
            "x0–3 y0: .. 40 C8 FF",
        )
    });
    all.push(Case {
        k16: Some(vec![13107, 13171, 13307, 13363]),
        cmy: Some(0x33),
        ..cmyk_case(
            "I25",
            16,
            &[0x0000, 0xFFFF],
            (0.2, 0.7),
            4.0,
            "x0–3 y0: 33 33 33 34",
        )
    });
    all.push(cmyk_case(
        "I26",
        4,
        &[0x0, 0xF],
        (0.0, 0.5),
        6.0,
        "x0–5 y0: .. .. 2A 55 7F 7F",
    ));
    all.push(Case {
        cmy: Some(0x33),
        ..cmyk_case(
            "I27",
            2,
            &[0, 3],
            (0.2, 0.7),
            12.0,
            "x0–11 y0: 33 33 33 .. .. .. .. .. .. B3 B3 B3",
        )
    });
    all
}

/// Случаи, расходящиеся с §9 при правилах `rules` и `filter_rules`.
fn failures(rules: &Rules, filter_rules: &FilterRules) -> Vec<String> {
    let mut out = Vec::new();
    for c in cases() {
        let (k, cyan) = render(&c, rules, filter_rules);
        let (pw, ph) = c.page;
        let want = expected(c.k, pw, ph);
        let got: Vec<u8> = k.iter().map(|&v| eight(v)).collect();
        let mut bad = got != want;
        if let Some(k16) = &c.k16 {
            bad |= &k[..k16.len()] != k16.as_slice();
        }
        if c.space == Space::Cmyk {
            let cmy = c.cmy.unwrap_or(0);
            let cyan8: Vec<u8> = cyan.iter().map(|&v| eight(v)).collect();
            bad |= cyan8.iter().any(|&v| v != cmy);
        }
        if bad {
            out.push(format!("{}: {:02X?} ≠ {:02X?}", c.id, got, want));
        }
    }
    out
}

/// §9 I1–I27 (кроме масок I7, I8, I28 и случаев без интерполяции): пластины `tiffsep`,
/// а где §9 их даёт — и `psdcmyk16`.
#[test]
fn section_9_interpolation_cases_match_ghostscript() {
    let report = failures(&Rules::gs(), &FilterRules::default());
    assert!(report.is_empty(), "{}", report.join("\n"));
}

/// A2 (вариант (А)): откат правила валит случаи, которые его ловят.
#[test]
fn interpolation_rollbacks_fail_their_cases() {
    let ids = |rules: &Rules, filter: &FilterRules| -> Vec<String> {
        failures(rules, filter)
            .into_iter()
            .map(|t| t.split(':').next().unwrap().to_string())
            .collect()
    };
    let gs = FilterRules::default();
    let off = |f: fn(&mut FilterRules)| {
        let mut rules = gs;
        f(&mut rules);
        ids(&Rules::gs(), &rules)
    };
    let has = |got: &[String], id: &str| got.iter().any(|g| g == id);
    let step = off(|r| r.step_downscale = false);
    // I15 (рампа ×⅓) растянутый Митчелл не отличает от ступеньки: рампа линейна.
    assert!(has(&step, "I9") && has(&step, "I14"), "ступенька: {step:?}");
    let byte = off(|r| r.byte_between = false);
    assert!(has(&byte, "I23"), "байт: {byte:?}");
    let fma = off(|r| r.fma = false);
    assert!(has(&fma, "I21"), "FMA: {fma:?}");
    let unit = off(|r| r.unit_axis = false);
    assert!(has(&unit, "I18"), "ось 1:1: {unit:?}");
    let carry = off(|r| r.error_carry = false);
    assert!(
        has(&carry, "I16") && has(&carry, "I20"),
        "перенос ошибки: {carry:?}"
    );
    // Ошибки gs «ст.» (Р5): 16 бит — I24, I25; таблица 16 чисел — I26, I27. По умолчанию
    // теперь — «ст.» (решение 2026-11-29 «стандарт сильнее gs»): эти случаи — известное
    // расхождение с gs.
    let standard = |f: fn(&mut Rules)| {
        let mut rules = Rules::gs();
        f(&mut rules);
        ids(&rules, &gs)
    };
    let d16 = standard(|r| r.interp_decode16 = false);
    assert!(has(&d16, "I24") && has(&d16, "I25"), "16 бит: {d16:?}");
    let table = standard(|r| r.interp_table16 = false);
    assert!(
        has(&table, "I26") && has(&table, "I27"),
        "таблица 16 чисел: {table:?}"
    );
}

/// `ImageMask` с `/Interpolate` (§4.3, §4.4 п. 7): I7 — s = 4 > 2: сглаживающее
/// увеличение маски и маска 4w × 4h с выходом ровно 4w × 4h — ближайший сосед;
/// I8 и I28 — s ≤ 2: покрытие фильтра (вход: красящий отсчёт 255) и смешение с цветом
/// заливки на пустой пластине (K 1 → 65 535, K 0,5 → 32 767).
#[test]
fn image_mask_cases_i7_i8_i28() {
    use ifpdf_raster::image::{blend, mask_upscale_on};
    let page = |w: i32, h: i32| PixelRect {
        x0: 0,
        y0: 0,
        x1: w,
        y1: h,
    };
    let bit = |row: &[u8], x: u32| row[(x / 8) as usize] >> (7 - x % 8) & 1;

    // I7: 2×2 [01/10] на 8×8 pt.
    let ctm = page_ctm([8.0, 0.0, 0.0, 8.0, 0.0, 0.0], 8.0);
    assert!(mask_upscale_on(&ctm, 2, 2));
    let big = ifpdf_image::upscale_mask(&[0x40, 0x80], 2, 2, 1);
    let p = Placement::new(
        &ctm,
        8,
        8,
        Branch::Mono,
        Kind::Stencil,
        Context::Page,
        &GeomRules::default(),
    );
    let rect = p.interpolation().unwrap();
    assert_eq!(
        (rect.wout, rect.hout),
        (8, 8),
        "выход ровно 4w × 4h — без фильтра"
    );
    let mut plate = vec![0u8; 64];
    for j in 0..8 {
        p.row_spans(j, &page(8, 8), u64::MAX, |y, x0, x1, i| {
            if bit(&big[j as usize..j as usize + 1], i) == 0 {
                for x in x0..x1 {
                    plate[(y * 8 + x) as usize] = 0xFF;
                }
            }
        })
        .unwrap();
    }
    assert_eq!(
        plate,
        expected(
            "x0–7 y0–7: FF FF FF .. .. .. .. .. / FF FF FF FF .. .. .. .. / FF FF FF FF FF .. .. FF / .. FF FF FF FF FF FF FF / .. .. FF FF FF FF FF FF / .. .. .. FF FF FF FF FF / .. .. .. .. .. FF FF FF / .. .. .. .. .. .. .. FF",
            8,
            8
        )
    );

    // I8 и I28: покрытие.
    let coverage = |bits: &[u8], w: u32, scale: f64, color: u16| -> Vec<u16> {
        let ctm = page_ctm([scale, 0.0, 0.0, 1.0, 0.0, 0.0], 1.0);
        assert!(!mask_upscale_on(&ctm, w, 1));
        let p = Placement::new(
            &ctm,
            w,
            1,
            Branch::Mono,
            Kind::Stencil,
            Context::Page,
            &GeomRules::default(),
        );
        let interp = p.interpolates(true).unwrap();
        let spec = FilterSpec {
            x: Axis {
                n: w,
                m: interp.wout,
            },
            y: Axis { n: 1, m: 1 },
            components: 1,
            depth: Depth::Byte,
            target: Target::Mask,
            reverse_row: false,
        };
        let mut f = Filter::new(
            &spec,
            0..interp.wout,
            0..1,
            &FilterRules::default(),
            &ifpdf_raster::Limits::default(),
        )
        .unwrap();
        // Отсчёт 0 красит (`/Decode [0 1]`).
        let input: Vec<u16> = (0..w)
            .map(|x| if bit(bits, x) == 0 { 255 } else { 0 })
            .collect();
        let mut plate = vec![0u16; scale as usize];
        f.push(0, &input, |_, row| {
            for (col, &a) in row.iter().enumerate() {
                let (x, _) = interp.device(col as u32, 0);
                plate[x as usize] = blend(0, color, a as u8);
            }
        })
        .unwrap();
        plate
    };
    let i8 = coverage(&[0x40], 2, 3.0, cmyk(1.0));
    assert_eq!(
        i8.iter().map(|&v| eight(v)).collect::<Vec<_>>(),
        [0xFF, 0x80, 0x00]
    );
    let i28 = coverage(&[0x40], 3, 5.0, cmyk(0.5));
    assert_eq!(i28, [32767, 19071, 3583, 19071, 32767]);
    assert_eq!(
        blend(1234, cmyk(0.5), 0),
        1234,
        "покрытие 0 — пластина как была"
    );
    assert_eq!(
        i28.iter().map(|&v| eight(v)).collect::<Vec<_>>(),
        [0x7F, 0x4A, 0x0D, 0x4A, 0x7F]
    );
}

/// Случай М11: изображение, устройство и пластина K gs (16 бит у `psdcmyk16`, 8 у
/// `tiffsep`).
struct Measured {
    case: Case,
    sixteen: bool,
    plate: Vec<u16>,
}

/// М11 (вариант (А) Р9) — замер gs 10.08.0 (`tests/fixtures/m11.tsv`, порождает
/// `method/m11_interp.py`): 180 случайных изображений с `/Interpolate` — DeviceCMYK 8 и
/// 16 бит, DeviceGray 1–8 бит, `/Decode` [0 1], [1 0], [0.2 0.7]; уменьшение,
/// увеличение, 1:1 и смешанные по осям, портрет и ландшафт, отражения, сдвиги, за краем
/// страницы; `tiffsep` и `psdcmyk16` — и 60 «тонких» M11.t*: протяжённость оси 1/8…6/8 pt.
fn m11() -> Vec<Measured> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/m11.tsv");
    let text = std::fs::read_to_string(path).unwrap();
    let hex = |t: &str, digits: usize| -> Vec<u16> {
        (0..t.len() / digits)
            .map(|i| u16::from_str_radix(&t[digits * i..digits * (i + 1)], 16).unwrap())
            .collect()
    };
    let mut out = Vec::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let f: Vec<&str> = line.split('\t').collect();
        let [
            id,
            device,
            space,
            bits,
            d0,
            d1,
            w,
            h,
            cm,
            pw,
            ph,
            data,
            plate,
        ] = f[..]
        else {
            panic!("строка m11.tsv: {line}");
        };
        let (bits, w): (u8, u32) = (bits.parse().unwrap(), w.parse().unwrap());
        let space = if space == "cmyk" {
            Space::Cmyk
        } else {
            Space::Gray
        };
        let comps = if space == Space::Cmyk { 4 } else { 1 };
        let row_bytes = (w as usize * comps * usize::from(bits)).div_ceil(8);
        let bytes: Vec<u8> = hex(data, 2).into_iter().map(|v| v as u8).collect();
        let cm: Vec<f64> = cm.split(' ').map(|v| v.parse().unwrap()).collect();
        let sixteen = device == "psdcmyk16";
        out.push(Measured {
            case: Case {
                id: Box::leak(id.to_string().into_boxed_str()),
                w,
                h: h.parse().unwrap(),
                bits,
                space,
                data: bytes.chunks(row_bytes).map(<[u8]>::to_vec).collect(),
                decode: vec![(d0.parse().unwrap(), d1.parse().unwrap())],
                interp: true,
                cm: cm.try_into().unwrap(),
                page: (pw.parse().unwrap(), ph.parse().unwrap()),
                k: "",
                cmy: None,
                k16: None,
            },
            sixteen,
            plate: hex(plate, if sixteen { 4 } else { 2 }),
        });
    }
    out
}

/// Случаи М11, расходящиеся с gs при правилах геометрии `geom`.
fn m11_failures(cases: &[Measured], geom: &GeomRules) -> Vec<String> {
    let mut report = Vec::new();
    for m in cases {
        let (k, _) = render_with(&m.case, &Rules::gs(), &FilterRules::default(), geom);
        let got: Vec<u16> = if m.sixteen {
            k
        } else {
            k.iter().map(|&v| u16::from(eight(v))).collect()
        };
        assert_eq!(got.len(), m.plate.len(), "{}", m.case.id);
        let bad: Vec<i32> = got
            .iter()
            .zip(&m.plate)
            .map(|(&a, &b)| i32::from(a) - i32::from(b))
            .filter(|d| *d != 0)
            .collect();
        if !bad.is_empty() {
            let max = bad.iter().map(|d| d.abs()).max().unwrap_or(0);
            report.push(format!(
                "{}: {} пикселей, |Δ| до {max}\n  движок {got:X?}\n  gs     {:X?}",
                m.case.id,
                bad.len(),
                m.plate
            ));
        }
    }
    report
}

/// М11: пластина K страницы целиком — вместе с пикселями вне прямоугольника — равна gs.
#[test]
fn m11_random_cases_match_ghostscript() {
    let cases = m11();
    let pixels: usize = cases.iter().map(|m| m.plate.len()).sum();
    let thin = cases
        .iter()
        .filter(|m| m.case.id.starts_with("M11.t"))
        .count();
    assert_eq!((cases.len(), thin), (240, 60));
    let report = m11_failures(&cases, &GeomRules::default());
    eprintln!(
        "М11: {} случаев, {pixels} пикселей, расхождений: {}",
        cases.len(),
        report.len()
    );
    assert!(report.is_empty(), "{}", report.join("\n"));
}

/// Нулевой выход по оси (протяжённость ≤ ½ пикселя) — gs рисует без интерполяции; откат
/// «по букве §4.2» (пустой прямоугольник) валит ровно те случаи М11 с нулевым выходом, где
/// gs что-то закрасил (у остальных тонкое изображение не накрывает ни одного центра).
#[test]
fn m11_zero_output_draws_samples() {
    let cases = m11();
    let zero: Vec<&str> = cases
        .iter()
        .filter(|m| {
            let c = &m.case;
            let p = Placement::new(
                &page_ctm(c.cm, f64::from(c.page.1)),
                c.w,
                c.h,
                Branch::Mono,
                Kind::Image,
                Context::Page,
                &GeomRules::default(),
            );
            p.interpolation()
                .is_some_and(|r| r.wout == 0 || r.hout == 0)
                && m.plate.iter().any(|&v| v != 0)
        })
        .map(|m| m.case.id)
        .collect();
    let literal = GeomRules {
        interp_zero_samples: false,
        ..GeomRules::default()
    };
    let failed: Vec<String> = m11_failures(&cases, &literal)
        .into_iter()
        .map(|t| t.split(':').next().unwrap().to_string())
        .collect();
    assert!(zero.len() >= 10, "{zero:?}");
    assert_eq!(failed, zero);
}

/// Случаи ревьюера диффа шагов 4–5 — замер gs 10.08.0 (`tests/fixtures/rev.tsv`,
/// `method/rev_fixture.py`): B1–B3 — серое с `/Interpolate`, n до 40 000 по оси, выход
/// до 60 000 пикселей (пластина — SHA-256 байтов); N1–N4 — CMYK 1 и 2 бит с `/Decode` по
/// компонентам: §3.4 (таблица по номеру полубайта) во входе фильтра (N1, N2, N4) и в
/// выборке (N3). Итог — случаи, расходящиеся с gs при `rules`.
fn reviewer_failures(rules: &Rules) -> Vec<String> {
    use sha2::{Digest, Sha256};
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rev.tsv");
    let text = std::fs::read_to_string(path).unwrap();
    let mut report = Vec::new();
    let mut count = 0;
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let f: Vec<&str> = line.split('\t').collect();
        let [
            id,
            device,
            space,
            bits,
            decode,
            w,
            h,
            cm,
            pw,
            ph,
            interp,
            data,
            plate,
            painted,
        ] = f[..]
        else {
            panic!("строка rev.tsv: {line}");
        };
        assert_eq!(device, "tiffsep", "{id}");
        let (bits, w): (u8, u32) = (bits.parse().unwrap(), w.parse().unwrap());
        let space = if space == "cmyk" {
            Space::Cmyk
        } else {
            Space::Gray
        };
        let comps = if space == Space::Cmyk { 4 } else { 1 };
        let row_bytes = (w as usize * comps * usize::from(bits)).div_ceil(8);
        let bytes: Vec<u8> = (0..data.len() / 2)
            .map(|i| u8::from_str_radix(&data[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        let numbers: Vec<f32> = decode.split(' ').map(|v| v.parse().unwrap()).collect();
        let cm: Vec<f64> = cm.split(' ').map(|v| v.parse().unwrap()).collect();
        let case = Case {
            id: Box::leak(id.to_string().into_boxed_str()),
            w,
            h: h.parse().unwrap(),
            bits,
            space,
            data: bytes.chunks(row_bytes).map(<[u8]>::to_vec).collect(),
            decode: numbers.chunks(2).map(|p| (p[0], p[1])).collect(),
            interp: interp == "1",
            cm: cm.try_into().unwrap(),
            page: (pw.parse().unwrap(), ph.parse().unwrap()),
            k: "",
            cmy: None,
            k16: None,
        };
        let (k, _) = render(&case, rules, &FilterRules::default());
        let got: Vec<u8> = k.iter().map(|&v| eight(v)).collect();
        let painted: usize = painted.parse().unwrap();
        let same = match plate.strip_prefix("sha256:") {
            Some(hash) => {
                let digest: String = Sha256::digest(&got)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                digest == hash
            }
            None => {
                let want: Vec<u8> = (0..plate.len() / 2)
                    .map(|i| u8::from_str_radix(&plate[2 * i..2 * i + 2], 16).unwrap())
                    .collect();
                got == want
            }
        };
        let ours = got.iter().filter(|&&v| v != 0).count();
        if !same {
            report.push(format!("{id}: закрашено {ours}, у gs {painted}"));
        }
        count += 1;
    }
    assert_eq!(count, 7);
    report
}

/// Случаи ревьюера равны gs; откат правила полубайтов §3.4 валит N1, N2 (вход фильтра)
/// и N3 (выборка). N4 его не различает: у «произвольного» `/Decode` таблица входа
/// фильтра тождественная (§4.4 п. 1), число — по таблице своей компоненты (п. 6).
#[test]
fn reviewer_cases_match_ghostscript() {
    let report = reviewer_failures(&Rules::gs());
    assert!(report.is_empty(), "{}", report.join("\n"));
    let flat = Rules {
        nibble_tables: false,
        ..Rules::gs()
    };
    let failed: Vec<String> = reviewer_failures(&flat)
        .into_iter()
        .map(|t| t.split(':').next().unwrap().to_string())
        .collect();
    assert_eq!(failed, ["N1", "N2", "N3"]);
}
