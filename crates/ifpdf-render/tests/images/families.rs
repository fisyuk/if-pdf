//! Семейства A3 S1-17 с зерном (бриф A3) и кодировщики данных теста: zlib без сжатия,
//! предикторы TIFF 2 и PNG, LZW.

use super::{Case, DEVICEN, DPIS, Expect, Page, SPOT1, page, rot};
use crate::common::{Lcg, fmt, stream};

/// Зерно семейства Г — постоянное; `PDFE_RENDER_SEED` (зерно ревьюера) добавляет случаи
/// «Г-seed<зерно>-…» того же построения, которые сверяются только с gs (ревью диффа
/// части 3, п. 8).
const SEED: u64 = 0x5117_0006;

/// Неразборчивое `PDFE_RENDER_SEED` — `panic`, а не молчаливый пропуск случаев зерна.
fn extra_seed() -> Option<u64> {
    std::env::var("PDFE_RENDER_SEED").ok().map(|s| {
        s.parse()
            .unwrap_or_else(|e| panic!("PDFE_RENDER_SEED «{s}» — не u64: {e}"))
    })
}

pub fn case(name: String, page: &Page, dpis: Vec<u32>) -> Case {
    Case {
        name,
        pdf: page.pdf(),
        dpis,
        expect: Expect::Match,
        smooth: page.dict.contains("/Interpolate true"),
        close: false,
        gs_only: false,
        gs_pdf: None,
        standard: None,
    }
}

/// Отсчёты `w × h × comps` по `bpc` бит, строки с выравниванием по байту.
fn samples(rng: &mut Lcg, w: u32, h: u32, comps: u32, bpc: u32) -> Vec<u8> {
    let max = if bpc >= 32 {
        u32::MAX
    } else {
        (1u32 << bpc) - 1
    };
    let values: Vec<u32> = (0..w * h * comps)
        .map(|_| (rng.next() as u32) & max)
        .collect();
    super::pack(&values, bpc, (w * comps) as usize)
}

fn pick<T: Copy>(rng: &mut Lcg, items: &[T]) -> T {
    items[rng.below(items.len() as u64) as usize]
}

/// Сдвиг: целое плюс 0, ½, ¼, 1/256 или сетка 1/256.
fn offset(rng: &mut Lcg) -> f64 {
    let base = rng.below(4) as f64;
    base + match rng.below(5) {
        0 => 0.0,
        1 => 0.5,
        2 => 0.25,
        3 => 1.0 / 256.0,
        _ => rng.below(256) as f64 / 256.0,
    }
}

/// Число с шагом 1/256.
fn r256(v: f64) -> String {
    fmt((v * 256.0).round() / 256.0)
}

/// Матрица семейства Г: портрет, ландшафт, поворот на любой угол, сдвиг; отражения;
/// стороны — от 0,3 до 6 pt.
fn matrix(rng: &mut Lcg) -> String {
    let sx = 0.3 + 5.7 * rng.unit();
    let sy = 0.3 + 5.7 * rng.unit();
    let fx = if rng.below(2) == 0 { 1.0 } else { -1.0 };
    let fy = if rng.below(2) == 0 { 1.0 } else { -1.0 };
    let (tx, ty) = (offset(rng) + 1.0, offset(rng) + 1.0);
    match rng.below(4) {
        0 => format!(
            "{} 0 0 {} {} {}",
            r256(fx * sx),
            r256(fy * sy),
            fmt(tx + if fx < 0.0 { sx.ceil() } else { 0.0 }),
            fmt(ty + if fy < 0.0 { sy.ceil() } else { 0.0 })
        ),
        1 => format!(
            "0 {} {} 0 {} {}",
            r256(fx * sx),
            r256(fy * sy),
            fmt(tx + if fy < 0.0 { 0.0 } else { sy.ceil() }),
            fmt(ty + if fx < 0.0 { sx.ceil() } else { 0.0 })
        ),
        2 => {
            let deg = rng.below(3600) as f64 / 10.0;
            rot(deg, (sx + sy) / 2.0, 4.0 + rng.unit(), 4.0 + rng.unit())
        }
        _ => format!(
            "{} 0 {} {} {} {}",
            r256(fx * sx),
            r256((rng.unit() - 0.5) * 3.0),
            r256(fy * sy),
            fmt(tx + 1.5),
            fmt(ty + if fy < 0.0 { sy.ceil() } else { 0.0 })
        ),
    }
}

/// Г — геометрия (бриф A3: не меньше 600): серое и CMYK 1–16 бит, `ImageMask`, `/Mask`
/// другого разрешения; w или h = 1; на случай — одно разрешение из 72/150/300/600.
fn geometry(rng: &mut Lcg) -> Vec<Case> {
    let mut out = Vec::new();
    for n in 0..640 {
        let w = if rng.below(4) == 0 {
            1
        } else {
            1 + rng.below(6) as u32
        };
        let h = if rng.below(4) == 0 {
            1
        } else {
            1 + rng.below(6) as u32
        };
        let cm = matrix(rng);
        let dpi = pick(rng, &DPIS);
        let kind = rng.below(6);
        let pg = match kind {
            0 | 1 => {
                let bpc = pick(rng, &[1u32, 2, 4, 8, 16]);
                let (space, comps) = if kind == 0 {
                    ("/DeviceGray", 1)
                } else {
                    ("/DeviceCMYK", 4)
                };
                page(
                    "10×10",
                    &cm,
                    &format!("/Width {w} /Height {h} /ColorSpace {space} /BitsPerComponent {bpc}"),
                    &samples(rng, w, h, comps, bpc),
                )
            }
            2 | 3 => page(
                "10×10",
                &cm,
                &format!("/Width {w} /Height {h} /ImageMask true"),
                &samples(rng, w, h, 1, 1),
            )
            .pre(if kind == 2 {
                "0 0 0 1 k"
            } else {
                "0.3 0.6 0 0.2 k"
            }),
            _ => {
                let (mw, mh) = (1 + rng.below(8) as u32, 1 + rng.below(8) as u32);
                let (space, comps, pre) = if kind == 4 {
                    ("/DeviceGray", 1, "")
                } else {
                    ("/DeviceCMYK", 4, "0 0 1 0 k 0 0 10 10 re f")
                };
                page(
                    "10×10",
                    &cm,
                    &format!(
                        "/Width {w} /Height {h} /ColorSpace {space} /BitsPerComponent 8 /Mask 6 0 R"
                    ),
                    &samples(rng, w, h, comps, 8),
                )
                .mask(
                    &format!("/Width {mw} /Height {mh} /ImageMask true"),
                    &samples(rng, mw, mh, 1, 1),
                )
                .pre(pre)
            }
        };
        out.push(case(format!("Г{n:03}"), &pg, vec![dpi]));
    }
    out
}

/// Пары `/Decode` семейства З: обычные, вне [0, 1], огромные (|f·65535| ≥ 2³¹).
fn decode_pair(rng: &mut Lcg) -> (String, String) {
    match rng.below(6) {
        0 => ("0".into(), "1".into()),
        1 => ("1".into(), "0".into()),
        2 => (rng.decimal(-0.5, 0.5), rng.decimal(0.5, 1.5)),
        3 => (rng.decimal(0.0, 1.0), rng.decimal(0.0, 1.0)),
        4 => (
            "0".into(),
            pick(rng, &["40000", "1000000", "-40000", "32768"]).to_string(),
        ),
        _ => (rng.decimal(-3.0, 0.0), rng.decimal(1.0, 4.0)),
    }
}

/// Двойник `Indexed` 8×2 с `/Decode` (ISO 32000-1 §8.6.6.3: индекс — ближайшее целое к
/// D0 + s·(D1 − D0)/(2^bpc − 1), середина — вверх, вне 0…hival — край): те же индексы
/// 8 бит без `/Decode` (у 16 бит gs читает индекс через `frac`, X6). Индекс по стандарту —
/// здесь в double от пары, как записана; индекс gs — моделью `ifpdf-image` (§3.7, как
/// `data.rs`: у `Indexed` без `frac`). Разошлись — `Expect::StandardAs`, иначе у 16 бит —
/// «совпал» с двойником (X6), у прочих двойник не нужен.
fn indexed_twin(
    c: &mut Case,
    cs: &str,
    bpc: u32,
    hival: u32,
    pair: (&String, &String),
    data: &[u8],
) {
    let (d0, d1): (f64, f64) = (pair.0.parse().unwrap(), pair.1.parse().unwrap());
    let max = f64::from((1u32 << bpc) - 1);
    let rules = ifpdf_image::Rules {
        frac16: false,
        ..ifpdf_image::Rules::default()
    };
    let gs = ifpdf_image::Decode::new(&[(d0 as f32, d1 as f32)], bpc as u8, rules);
    let row_bytes = (8 * bpc as usize).div_ceil(8);
    let mut twin = Vec::new();
    let mut differs = false;
    for row in data.chunks(row_bytes) {
        for x in 0..8u32 {
            let bit = x as usize * bpc as usize;
            let s = match bpc {
                16 => u32::from(u16::from_be_bytes([
                    row[2 * x as usize],
                    row[2 * x as usize + 1],
                ])),
                8 => u32::from(row[x as usize]),
                _ => (u32::from(row[bit / 8]) >> (8 - bpc - (bit % 8) as u32)) & ((1 << bpc) - 1),
            };
            let v = d0 + f64::from(s) * (d1 - d0) / max;
            let standard = if v.is_sign_negative() {
                0
            } else {
                let floor = v.floor();
                let near = if v - floor >= 0.5 { floor + 1.0 } else { floor };
                near.min(f64::from(hival)) as u8
            };
            let mut f = [0f32];
            gs.numbers(row, x, &mut f);
            differs |= standard != ifpdf_image::index(f[0], hival as u8);
            twin.push(standard);
        }
    }
    if differs {
        c.expect = Expect::StandardAs("§8.6.6.3");
    }
    if differs || bpc == 16 {
        c.gs_pdf = Some(
            page(
                "8×2",
                "8 0 0 2 0 0",
                &format!("/Width 8 /Height 2 /BitsPerComponent 8 /ColorSpace {cs}"),
                &twin,
            )
            .pdf(),
        );
    }
}

/// З — значения (бриф A3: не меньше 80): случайный `/Decode` при 1–16 битах, рампы 8 и
/// 16 бит, `Indexed` 1–16 бит, Separation, DeviceN (и вне [0, 1]), RGB, Lab, ICCBased.
fn values(rng: &mut Lcg) -> Vec<Case> {
    let mut out = Vec::new();
    let ramp8: Vec<u8> = (0..=255).collect();
    out.push(case(
        "З-рампа8-серое".into(),
        &page(
            "256×1",
            "256 0 0 1 0 0",
            "/Width 256 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &ramp8,
        ),
        vec![72],
    ));
    let k: Vec<u8> = ramp8.iter().flat_map(|&v| [v, 255 - v, v / 2, v]).collect();
    out.push(case(
        "З-рампа8-cmyk".into(),
        &page(
            "256×1",
            "256 0 0 1 0 0",
            "/Width 256 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8",
            &k,
        ),
        vec![72],
    ));
    // 16 бит: 4096 значений с шагом 16 и сдвигом (все 65 536 — A2 `ifpdf-image`).
    for (name, shift) in [("a", 0u32), ("b", 7), ("c", 15)] {
        let v: Vec<u8> = (0..4096u32)
            .flat_map(|i| ((i * 16 + shift).min(65535) as u16).to_be_bytes())
            .collect();
        for space in ["/DeviceGray", "/DeviceCMYK"] {
            let data: Vec<u8> = if space == "/DeviceGray" {
                v.clone()
            } else {
                v.chunks(2)
                    .flat_map(|p| [0, 0, 0, 0, 0, 0, p[0], p[1]])
                    .collect()
            };
            out.push(case(
                format!("З-рампа16-{name}{}", &space[7..8]),
                &page(
                    "64×64",
                    "64 0 0 64 0 0",
                    &format!("/Width 64 /Height 64 /ColorSpace {space} /BitsPerComponent 16"),
                    &data,
                ),
                vec![72],
            ));
        }
    }
    for n in 0..44 {
        let bpc = pick(rng, &[1u32, 2, 4, 8, 16]);
        let cmyk = rng.below(2) == 0;
        let (space, comps) = if cmyk {
            ("/DeviceCMYK", 4)
        } else {
            ("/DeviceGray", 1)
        };
        let pairs: Vec<(String, String)> = (0..comps).map(|_| decode_pair(rng)).collect();
        // Где стандарт и gs расходятся (решение 2026-11-29): число вне [0, 1] — ближайшее
        // допустимое, у gs — заворот (§8.9.5.2); 1–2 бит CMYK с разными парами — у каждой
        // компоненты своя, у gs — таблица по номеру полубайта.
        let outside = pairs.iter().any(|(a, b)| {
            [a, b]
                .iter()
                .any(|v| !(0.0..=1.0).contains(&v.parse::<f64>().unwrap_or(0.0)))
        });
        let nibble = bpc <= 2 && pairs.iter().any(|p| *p != pairs[0]);
        let pairs: Vec<String> = pairs.iter().map(|(a, b)| format!("{a} {b}")).collect();
        let n_case = out.len();
        out.push(case(
            format!("З-decode{n:02}"),
            &page(
                "8×2",
                "8 0 0 2 0 0",
                &format!(
                    "/Width 8 /Height 2 /ColorSpace {space} /BitsPerComponent {bpc} /Decode [{}]",
                    pairs.join(" ")
                ),
                &samples(rng, 8, 2, comps, bpc),
            ),
            vec![72],
        ));
        if outside || nibble {
            out[n_case].standard = Some(
                "случайная пара /Decode: число вне [0, 1] или 1–2 бит с разными парами — \
                 равносильного входа нет",
            );
        }
    }
    for n in 0..12 {
        let bpc = pick(rng, &[1u32, 2, 4, 8, 16]);
        let hival = 1 + rng.below(if bpc == 1 { 1 } else { 40 }) as u32;
        let (base, width) = pick(
            rng,
            &[("/DeviceCMYK", 4u32), ("/DeviceGray", 1), ("/DeviceRGB", 3)],
        );
        let table: String = (0..(hival + 1) * width)
            .map(|_| format!("{:02X}", rng.below(256)))
            .collect();
        let pair = (rng.below(3) == 0).then(|| decode_pair(rng));
        let decode = pair
            .as_ref()
            .map_or(String::new(), |(a, b)| format!("/Decode [{a} {b}]"));
        let cs = format!("[/Indexed {base} {hival} <{table}>]");
        let data = samples(rng, 8, 2, 1, bpc);
        let mut c = case(
            format!("З-indexed{n:02}"),
            &page(
                "8×2",
                "8 0 0 2 0 0",
                &format!("/Width 8 /Height 2 /BitsPerComponent {bpc} /ColorSpace {cs} {decode}"),
                &data,
            ),
            vec![72],
        );
        if let Some((a, b)) = &pair {
            indexed_twin(&mut c, &cs, bpc, hival, (a, b), &data);
        }
        out.push(c);
    }
    for n in 0..8 {
        let (space, comps) = if n % 2 == 0 { (SPOT1, 1) } else { (DEVICEN, 2) };
        let pairs: Vec<String> = (0..comps)
            .map(|_| {
                let (a, b) = if n < 4 {
                    ("0".to_string(), "1".to_string())
                } else {
                    decode_pair(rng)
                };
                format!("{a} {b}")
            })
            .collect();
        let bpc = pick(rng, &[8u32, 16]);
        out.push(case(
            format!("З-spot{n}"),
            &page(
                "8×2",
                "8 0 0 2 0 0",
                &format!(
                    "/Width 8 /Height 2 /BitsPerComponent {bpc} /ColorSpace {space} /Decode [{}]",
                    pairs.join(" ")
                ),
                &samples(rng, 8, 2, comps, bpc),
            ),
            vec![72],
        ));
    }
    let srgb: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");
    for n in 0..9 {
        let bpc = pick(rng, &[8u32, 16]);
        let space = match n % 3 {
            0 => "/DeviceRGB",
            1 => "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>]",
            _ => "[/ICCBased 8 0 R]",
        };
        let pg = page(
            "8×2",
            "8 0 0 2 0 0",
            &format!("/Width 8 /Height 2 /BitsPerComponent {bpc} /ColorSpace {space}"),
            &samples(rng, 8, 2, 3, bpc),
        )
        .extra(stream("/N 3", srgb));
        out.push(case(format!("З-цвет{n}"), &pg, vec![72]));
    }
    out
}

/// М — маски (бриф A3: не меньше 40): `ImageMask` цветом Gray, CMYK, Separation, DeviceN;
/// OP и OPM; `/Mask` на фоне; ключ 8 и 16 бит.
fn masks(rng: &mut Lcg) -> Vec<Case> {
    let mut out = Vec::new();
    let fills = [
        "0.4 g",
        "0.1 0.5 0.9 0.2 k",
        "/Spot1 cs 0.7 scn",
        "/DN cs 0.3 0.8 scn",
        "1 0 0 0 k 0 0 8 8 re f /OP gs 0 0 0 0.6 k",
        "1 0 0 0 k 0 0 8 8 re f /OP0 gs 0 0 0 0.6 k",
        "0 0 1 0 k 0 0 8 8 re f /OP gs /Spot1 cs 0.5 scn",
        "0 0 0 0.3 k 0 0 8 8 re f /OP gs /DN cs 0.4 0.9 scn",
    ];
    for (n, fill) in fills.iter().enumerate() {
        for m in 0..2 {
            let (w, h) = (2 + rng.below(6) as u32, 2 + rng.below(6) as u32);
            let cm = if m == 0 {
                "8 0 0 8 0 0".to_string()
            } else {
                rot(rng.below(360) as f64, 6.0, 4.0, 4.0)
            };
            out.push(case(
                format!("М-маска{n}{m}"),
                &page(
                    "8×8",
                    &cm,
                    &format!("/Width {w} /Height {h} /ImageMask true"),
                    &samples(rng, w, h, 1, 1),
                )
                .pre(fill),
                vec![72],
            ));
        }
    }
    let spaces = [
        ("/DeviceCMYK", 4u32),
        (SPOT1, 1),
        (DEVICEN, 2),
        ("/DeviceGray", 1),
    ];
    for (n, (space, comps)) in spaces.iter().enumerate() {
        for (m, gs) in ["/OP gs", "/OP0 gs"].iter().enumerate() {
            out.push(case(
                format!("М-оп{n}{m}"),
                &page(
                    "4×4",
                    "4 0 0 4 0 0",
                    &format!("/Width 4 /Height 4 /BitsPerComponent 8 /ColorSpace {space}"),
                    &samples(rng, 4, 4, *comps, 8),
                )
                .pre(&format!(
                    "0.2 0.4 0.6 0.1 k 0 0 4 4 re f /Spot1 cs 0.5 scn 0 0 2 4 re f {gs}"
                )),
                vec![72],
            ));
        }
    }
    for n in 0..8 {
        let (w, h) = (1 + rng.below(6) as u32, 1 + rng.below(6) as u32);
        let (mw, mh) = (1 + rng.below(9) as u32, 1 + rng.below(9) as u32);
        let decode = if n % 2 == 1 { " /Decode [1 0]" } else { "" };
        out.push(case(
            format!("М-mask{n}"),
            &page(
                "8×8",
                if n < 4 { "8 0 0 8 0 0" } else { "0 8 -8 0 8 0" },
                &format!(
                    "/Width {w} /Height {h} /ColorSpace /DeviceCMYK /BitsPerComponent 8 /Mask 6 0 R"
                ),
                &samples(rng, w, h, 4, 8),
            )
            .mask(
                &format!("/Width {mw} /Height {mh} /ImageMask true{decode}"),
                &samples(rng, mw, mh, 1, 1),
            )
            .pre("0 1 0 0 k 0 0 8 8 re f"),
            vec![72, 300],
        ));
    }
    for n in 0..8u32 {
        let bpc = if n < 4 { 8u32 } else { 16 };
        let max = (1u64 << bpc) - 1;
        let cmyk = n % 2 == 1;
        let comps = if cmyk { 4 } else { 1 };
        let pairs: Vec<(u64, u64)> = (0..comps)
            .map(|_| {
                let a = rng.below(max + 1);
                let b = (a + rng.below(max / 2 + 1)).min(max);
                (a, b)
            })
            .collect();
        let key: Vec<String> = pairs.iter().map(|(a, b)| format!("{a} {b}")).collect();
        let space = if cmyk { "/DeviceCMYK" } else { "/DeviceGray" };
        let dict = format!("/Width 8 /Height 2 /BitsPerComponent {bpc} /ColorSpace {space}");
        let data = samples(rng, 8, 2, comps, bpc);
        let mut c = case(
            format!("М-ключ{n}"),
            &page(
                "8×2",
                "8 0 0 2 0 0",
                &format!("{dict} /Mask [{}]", key.join(" ")),
                &data,
            )
            .pre("0 0 1 0 k 0 0 8 2 re f"),
            vec![72],
        );
        if bpc == 16 {
            // 16 бит: ключ сравнивается с отсчётом (ISO 32000-1 §8.9.6.4), у gs — через
            // `frac` (`research/24` §5.3). Равносильно — явная маска (§8.9.6.3) тех же
            // пикселей.
            let hidden = |i: usize| {
                pairs.iter().enumerate().all(|(k, &(a, b))| {
                    let at = (i * comps as usize + k) * 2;
                    let v = u64::from(u16::from_be_bytes([data[at], data[at + 1]]));
                    (a..=b).contains(&v)
                })
            };
            let bits: Vec<u8> = (0..2)
                .map(|row| (0..8).fold(0u8, |acc, x| (acc << 1) | u8::from(hidden(row * 8 + x))))
                .collect();
            c.gs_pdf = Some(
                page("8×2", "8 0 0 2 0 0", &format!("{dict} /Mask 6 0 R"), &data)
                    .mask("/Width 8 /Height 2 /ImageMask true", &bits)
                    .pre("0 0 1 0 k 0 0 8 2 re f")
                    .pdf(),
            );
        }
        out.push(c);
    }
    out
}

/// И — интерполяция (бриф A3: не меньше 60).
fn interpolation(rng: &mut Lcg) -> Vec<Case> {
    let mut out = Vec::new();
    // Увеличение, уменьшение, 1:1 по оси, смешанные; портрет и ландшафт, отражения, за
    // краем; серое и CMYK 1–16 бит.
    for n in 0..34 {
        let (w, h) = (1 + rng.below(12) as u32, 1 + rng.below(12) as u32);
        let bpc = pick(rng, &[1u32, 2, 4, 8, 8, 16]);
        let cmyk = rng.below(2) == 0;
        let (space, comps) = if cmyk {
            ("/DeviceCMYK", 4)
        } else {
            ("/DeviceGray", 1)
        };
        let mut axis = |n: u32| -> f64 {
            match rng.below(4) {
                0 => f64::from(n),
                1 => f64::from(n) * (0.3 + 0.6 * rng.unit()),
                2 => f64::from(n) * (2.0 + 4.0 * rng.unit()),
                _ => f64::from(n) * 2f64.powi(rng.below(3) as i32 + 1),
            }
        };
        let (sx, sy) = (axis(w), axis(h));
        let fx = if rng.below(3) == 0 { -1.0 } else { 1.0 };
        let fy = if rng.below(3) == 0 { -1.0 } else { 1.0 };
        let tx = if rng.below(5) == 0 {
            -sx / 3.0
        } else {
            0.5 + rng.unit()
        };
        let cm = if rng.below(3) == 0 {
            format!(
                "0 {} {} 0 {} {}",
                r256(fx * sy),
                r256(fy * sx),
                r256(tx + if fy < 0.0 { 0.0 } else { sx }),
                r256(1.0 + if fx < 0.0 { sy } else { 0.0 })
            )
        } else {
            format!(
                "{} 0 0 {} {} {}",
                r256(fx * sx),
                r256(fy * sy),
                r256(tx + if fx < 0.0 { sx } else { 0.0 }),
                r256(1.0 + if fy < 0.0 { sy } else { 0.0 })
            )
        };
        out.push(case(
            format!("И{n:02}"),
            &page(
                "80×80",
                &cm,
                &format!(
                    "/Width {w} /Height {h} /ColorSpace {space} /BitsPerComponent {bpc} \
                     /Interpolate true"
                ),
                &samples(rng, w, h, comps, bpc),
            ),
            vec![72],
        ));
    }
    // «Ничьи»: n кратно 4, двоичные s.
    for (n, (w, s)) in [
        (4u32, 2.0f64),
        (8, 4.0),
        (16, 0.5),
        (12, 0.25),
        (4, 8.0),
        (8, 0.5),
    ]
    .iter()
    .enumerate()
    {
        out.push(case(
            format!("И-ничья{n}"),
            &page(
                "70×10",
                &format!("{} 0 0 4 0.5 1", fmt(f64::from(*w) * s)),
                &format!(
                    "/Width {w} /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 \
                     /Interpolate true"
                ),
                &samples(rng, *w, 2, 1, 8),
            ),
            vec![72],
        ));
    }
    // Одноцветные — точно.
    for n in 0..4u32 {
        let v = rng.below(256) as u8;
        out.push(case(
            format!("И-одноцветное{n}"),
            &page(
                "40×40",
                &format!("{} 0 0 {} 1.3 2.7", 5 + n * 7, 31 - n * 5),
                "/Width 3 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Interpolate true",
                &[v; 6],
            ),
            vec![72, 150],
        ));
    }
    // Indexed и Separation.
    for n in 0..6 {
        let (space, bpc) = match n % 3 {
            0 => (
                "[/Indexed /DeviceCMYK 3 <00000010 30004000 00800000 C00000FF>]",
                2u32,
            ),
            1 => ("[/Indexed /DeviceGray 3 <10 60 B0 F0>]", 8),
            _ => (SPOT1, 8),
        };
        let data = if n % 3 == 1 {
            (0..12).map(|_| rng.below(4) as u8).collect()
        } else {
            samples(rng, 4, 3, 1, bpc)
        };
        out.push(case(
            format!("И-пространство{n}"),
            &page(
                "40×40",
                if n < 3 { "33 0 0 25 1 1" } else { "3 0 0 2 1 1" },
                &format!(
                    "/Width 4 /Height 3 /BitsPerComponent {bpc} /ColorSpace {space} /Interpolate true"
                ),
                &data,
            ),
            vec![72],
        ));
    }
    // ImageMask: s > 2 — выход 4w × 4h и наклон; s ≤ 2 — покрытие на фоне и цветом
    // Separation (М7); увеличение маски при нулевом выходе по другой оси (М7).
    let skew = rot(25.0, 12.0, 6.0, 1.0);
    let stencils: [(&str, &str, u32, u32); 10] = [
        ("8 0 0 8 1 1", "0 0 0 1 k", 2, 2),
        ("12 0 0 8 1 1", "0 0 0 1 k", 3, 2),
        ("0 16 -12 0 14 1", "0.2 0.1 0 0.7 k", 3, 4),
        (&skew, "0 0 0 1 k", 3, 3),
        ("3 0 0 1 0 0.5", "0 0 1 0 k 0 0 8 8 re f 0 0 0 1 k", 2, 1),
        (
            "5 0 0 1 0 0.5",
            "0.5 0 0 0 k 0 0 8 8 re f 0 0 0 0.5 k",
            3,
            1,
        ),
        ("3 0 0 1 0 0.5", "/Spot1 cs 0.6 scn", 2, 1),
        (
            "5 0 0 2 0 0.5",
            "0 0 0 0.3 k 0 0 8 8 re f /Spot1 cs 1 scn",
            3,
            2,
        ),
        ("16 0 0 0.3 0 2.1", "0 0 0 1 k", 4, 1),
        ("0.3 0 0 16 2.1 0", "0 0 0 1 k", 1, 4),
    ];
    // Уменьшение маски 4w × 4h при 2 < s < 4 — R7+ (§4.4 «Не проверено»): у маски 2 — при
    // 72 dpi, у 8 и 9 — при 300.
    let shrink = |n: usize| match n {
        2 => Some(72),
        8 | 9 => Some(300),
        _ => None,
    };
    for (n, (cm, fill, w, h)) in stencils.iter().enumerate() {
        let pg = page(
            "20×20",
            cm,
            &format!("/Width {w} /Height {h} /ImageMask true /Interpolate true"),
            &samples(rng, *w, *h, 1, 1),
        )
        .pre(fill);
        let dpis: Vec<u32> = [72, 300]
            .into_iter()
            .filter(|&d| Some(d) != shrink(n))
            .collect();
        out.push(case(format!("И-маска{n}"), &pg, dpis));
        if let Some(dpi) = shrink(n) {
            let mut r7 = case(format!("И-маска{n}-уменьшение"), &pg, vec![dpi]);
            r7.expect = Expect::NotReady("R7+ (S1-17)");
            out.push(r7);
        }
    }
    out
}

/// Плашка с запасным DeviceGray: у первой регистрации при намерении не Relative —
/// связь серого страницы (S1-15 В1).
const SPOTG: &str = "[/Separation /SpotG /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] \
                     /C1 [0.2] /N 1 >>]";

/// Заливка серым после изображения (`Q` закрывает обтравку и `ri` пред-строки): связь
/// серого страницы видна на ней.
const GRAY_AFTER: &str = "Q /Perceptual ri 0.5 g 0 0 8 3 re f";

/// Р — событие регистрации плашек у изображения (бриф S1-17, шаг 7; строка очереди S1-15,
/// шаг 4): изображение в Separation, DeviceN, Indexed над плашкой с запасным серым, затем
/// заливка DeviceGray при Perceptual. Видимое и срезанное обтравкой; намерение словаря
/// против `ri`. Сверка — gs.
fn registration(rng: &mut Lcg) -> Vec<Case> {
    // Функция DeviceN — объект 8: два входа, один выход (запасное — серое).
    let devicen_g = "[/DeviceN [/SpotG /Cyan] /DeviceGray 8 0 R]";
    let spaces = [
        ("sep", SPOTG.to_string(), 1u32),
        ("dn", devicen_g.to_string(), 2),
        ("ix", format!("[/Indexed {SPOTG} 2 <00 80 FF>]"), 1),
    ];
    let mut out = Vec::new();
    for (name, space, comps) in &spaces {
        for (k, (pre, intent)) in [
            ("/Perceptual ri", ""),
            ("/Perceptual ri 0 0 0 0 re W n", ""),
            ("/RelativeColorimetric ri", " /Intent /Perceptual"),
            ("/Perceptual ri", " /Intent /RelativeColorimetric"),
        ]
        .iter()
        .enumerate()
        {
            let data: Vec<u8> = if *name == "ix" {
                (0..8).map(|_| rng.below(3) as u8).collect()
            } else {
                samples(rng, 4, 2, *comps, 8)
            };
            let pg = page(
                "8×8",
                "4 0 0 2 0 6",
                &format!("/Width 4 /Height 2 /BitsPerComponent 8 /ColorSpace {space}{intent}"),
                &data,
            )
            .pre(&format!("q {pre}"))
            .post(GRAY_AFTER)
            .extra(stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1]",
                b"{exch pop}",
            ));
            out.push(case(format!("Р-{name}{k}"), &pg, vec![72]));
        }
    }
    out
}

pub fn all() -> Vec<Case> {
    let mut rng = Lcg(SEED);
    let mut all = geometry(&mut rng);
    if let Some(seed) = extra_seed() {
        all.extend(geometry(&mut Lcg(seed)).into_iter().map(|mut c| {
            c.name = format!("Г-seed{seed}-{}", c.name.trim_start_matches('Г'));
            c.gs_only = true;
            c
        }));
    }
    let mut rng = Lcg(0x5117_0007);
    all.extend(values(&mut rng));
    all.extend(masks(&mut rng));
    all.extend(interpolation(&mut rng));
    all.extend(registration(&mut rng));
    all.extend(super::decoders::all());
    all
}

/// zlib без сжатия (RFC 1950, блоки «stored»).
pub fn zlib(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = if data.is_empty() {
        vec![&[]]
    } else {
        data.chunks(65535).collect()
    };
    for (i, chunk) in chunks.iter().enumerate() {
        out.push(u8::from(i + 1 == chunks.len()));
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

/// Предиктор TIFF 2 у 8 бит, одна компонента: разности по строке ширины `w`.
pub fn tiff2(data: &[u8], w: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for row in data.chunks(w) {
        let mut prev = 0u8;
        for &v in row {
            out.push(v.wrapping_sub(prev));
            prev = v;
        }
    }
    out
}

/// PNG-предиктор у 8 бит, одна компонента, строки ширины `w` с тегами `tags` по кругу
/// (0 — None, 1 — Sub, 2 — Up, 3 — Average, 4 — Paeth).
pub fn png(data: &[u8], w: usize, tags: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut prev = vec![0u8; w];
    for (j, row) in data.chunks(w).enumerate() {
        let tag = tags[j % tags.len()];
        out.push(tag);
        for (i, &v) in row.iter().enumerate() {
            let a = if i > 0 { row[i - 1] } else { 0 };
            let b = prev[i];
            let c = if i > 0 { prev[i - 1] } else { 0 };
            let p = match tag {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                _ => {
                    let pa = (i16::from(b) - i16::from(c)).abs();
                    let pb = (i16::from(a) - i16::from(c)).abs();
                    let pc = (i16::from(a) + i16::from(b) - 2 * i16::from(c)).abs();
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
            };
            out.push(v.wrapping_sub(p));
        }
        prev = row.to_vec();
    }
    out
}

/// LZW (PDF 32000-1 §7.4.4): коды 9–12 бит, 256 — сброс, 257 — конец; `early` —
/// `/EarlyChange 1` (ширина растёт на код раньше).
pub fn lzw(data: &[u8], early: bool) -> Vec<u8> {
    use std::collections::HashMap;
    let mut out = Vec::new();
    let (mut acc, mut n) = (0u32, 0u32);
    let mut put = |code: u32, width: u32, out: &mut Vec<u8>| {
        acc = (acc << width) | code;
        n += width;
        while n >= 8 {
            out.push((acc >> (n - 8)) as u8);
            n -= 8;
            acc &= (1 << n) - 1;
        }
    };
    let mut table: HashMap<Vec<u8>, u32> = HashMap::new();
    let mut next = 258u32;
    let mut width = 9u32;
    put(256, width, &mut out);
    let mut current: Vec<u8> = Vec::new();
    // Ширина кода — по таблице читателя: он отстаёт на одну запись (первый код после
    // Clear записи не даёт), поэтому 10 бит — с размера 2^9 + 1 − EarlyChange.
    let grow = |next: u32| -> u32 {
        let limit = |w: u32| (1u32 << w) + 1 - u32::from(early);
        let mut w = 9;
        while w < 12 && next >= limit(w) {
            w += 1;
        }
        w
    };
    for &byte in data {
        let mut candidate = current.clone();
        candidate.push(byte);
        if candidate.len() == 1 || table.contains_key(&candidate) {
            current = candidate;
            continue;
        }
        let code = if current.len() == 1 {
            u32::from(current[0])
        } else {
            table[&current]
        };
        put(code, width, &mut out);
        table.insert(candidate, next);
        next += 1;
        width = grow(next);
        if next >= 4094 {
            put(256, width, &mut out);
            table.clear();
            next = 258;
            width = 9;
        }
        current = vec![byte];
    }
    if !current.is_empty() {
        let code = if current.len() == 1 {
            u32::from(current[0])
        } else {
            table[&current]
        };
        put(code, width, &mut out);
        next += 1;
        width = grow(next);
    }
    put(257, width, &mut out);
    if n > 0 {
        out.push((acc << (8 - n)) as u8);
    }
    out
}
