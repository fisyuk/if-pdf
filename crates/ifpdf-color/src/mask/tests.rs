//! Серый мягкой маски против замера gs 10.08.0 (З1 брифа S1-20): `z1.tsv`
//! (`method/m_z1.py`, 15 042 плитки), `z1b.tsv` (`method/m_z1b.py`, 2 560 случайных
//! изображений) и `z1c.tsv` (`method/m_z1c.py`, 28 точек серого у порогов пути K).
//! Значение маски — K объекта K 100 % под маской (`research/27` §8.3).
//! gs в тестах не запускается.
//!
//! Узлы профиля CMYK маски — формула PostScript без поправок (бриф S1-70, Р8): строки,
//! идущие через этот профиль, совпадают с gs ±1, прочие — точно. Откаты — правило шага 3
//! выключено, и строк замера ломается больше, чем у профилей по правилам.

use std::collections::BTreeMap;

use super::*;
use crate::quant::unit;
use crate::testing::{self, gs_f32};

const Z1: &str = include_str!("z1.tsv");
const Z1B: &str = include_str!("z1b.tsv");
const Z1C: &str = include_str!("z1c.tsv");
/// Тона Separation и DeviceN, где пути C и K расходятся на 8 битах (S1-70, решение
/// координатора 3): без них откат AlternateC на замере неразличим.
const Z1D: &str = include_str!("z1d.tsv");

fn intent(name: &str) -> Intent {
    match name {
        "Perceptual" => Intent::Perceptual,
        "Saturation" => Intent::Saturation,
        "AbsoluteColorimetric" => Intent::AbsoluteColorimetric,
        _ => Intent::RelativeColorimetric,
    }
}

/// `/Range` a и b пространства Lab генератора (`method/m_z1.py`); вход связи —
/// [`crate::icc::lab_input`] (`research/23` §4.3).
const LAB_RANGE: (f32, f32) = (-100.0, 100.0);

/// Что выключено (откаты); `Gs` — всё по правилам.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Off {
    Gs,
    /// Выход связи — v ≫ 8 вместо пути K.
    PathK,
    /// Намерение — всегда Relative, а не из состояния группы маски.
    Intent,
    /// Связь без BPC.
    Bpc,
    /// Запасное пространство — путь K вместо C.
    AlternateC,
    /// ICCBased — своим профилем, а не Device-профилем маски.
    IccByCount,
    /// Изображение — путь K вместо сведения к 8 битам.
    ImageNarrow,
}

struct Ctx {
    p: MaskProfiles,
    own: BTreeMap<&'static str, Space>,
    lab: Space,
}

impl Ctx {
    fn new(p: MaskProfiles) -> Ctx {
        let own = BTreeMap::from([
            ("iccW", testing::wide()),
            ("iccS", testing::recipe(testing::SRGB)),
            ("iccP", testing::recipe(testing::PSO)),
            ("iccI", testing::recipe(testing::ISO)),
            ("iccG", testing::recipe(testing::SGREY)),
        ]);
        Ctx {
            p,
            own,
            lab: Space::lab(),
        }
    }

    fn gs() -> Ctx {
        Ctx::new(
            MaskProfiles::build(gray_bytes(), rgb_bytes(Y_ROW), cmyk_bytes(Some(BLACK_K))).unwrap(),
        )
    }

    /// Значение маски 8 бит для строки замера.
    fn value(&self, off: Off, kind: &str, ri: Intent, comps: &[&str], links: &mut Links) -> u8 {
        let ri = if off == Off::Intent {
            Intent::RelativeColorimetric
        } else {
            ri
        };
        if let Some(name) = kind.strip_prefix("img") {
            let samples: Vec<u8> = comps.iter().map(|c| c.parse().unwrap()).collect();
            let (model, px): (Model, Vec<u8>) = match name {
                "C" | "M" | "Y" | "K" => {
                    let mut px = vec![0u8; 4];
                    px["CMYK".find(name).unwrap()] = samples[0];
                    (Model::Cmyk, px)
                }
                "R" | "G" | "B" => {
                    let mut px = vec![0u8; 3];
                    px["RGB".find(name).unwrap()] = samples[0];
                    (Model::Rgb, px)
                }
                "RGB" => (Model::Rgb, vec![samples[0]; 3]),
                "RGBx" => (Model::Rgb, samples),
                "CMYKx" => (Model::Cmyk, samples),
                _ => (Model::Gray, samples),
            };
            let link = links.device(self, model, ri, off);
            if off == Off::ImageNarrow {
                let u: Vec<u16> = px.iter().map(|&b| u16::from(b) * 257).collect();
                return (value(link, &u, Path::K).unwrap() >> 8) as u8;
            }
            return image_value(link, &px).unwrap();
        }
        let f: Vec<f32> = comps.iter().map(|c| gs_f32(c)).collect();
        let units = |v: &[f32]| v.iter().map(|&c| unit(c)).collect::<Vec<u16>>();
        let alt = if off == Off::AlternateC {
            Path::K
        } else {
            Path::C
        };
        let (model, u, path) = match kind {
            "cmyk" => (Model::Cmyk, units(&f), Path::K),
            "rgb" => (Model::Rgb, units(&f), Path::K),
            "gray" => (Model::Gray, units(&f), Path::K),
            "sepC" => (Model::Cmyk, units(&[f[0], 0.0, 0.0, 0.0]), alt),
            "sepK" => (Model::Cmyk, units(&[0.0, 0.0, 0.0, f[0]]), alt),
            "sepR" => (Model::Rgb, units(&[f[0], 0.0, 0.0]), alt),
            "sepG" => (Model::Gray, units(&f), alt),
            "devn" => (Model::Cmyk, units(&[f[0], f[1], 0.0, 0.0]), alt),
            "lab" => {
                let (u, _) = crate::icc::lab_input([f[0], f[1], f[2]], LAB_RANGE, LAB_RANGE);
                (Model::Lab, u.to_vec(), Path::K)
            }
            icc if icc.starts_with("icc") => {
                if off == Off::IccByCount {
                    let space = &self.own[icc];
                    let link = links.own(self, icc, space, ri, off);
                    return out8(link, &units(&f), Path::K, off);
                }
                let model = match f.len() {
                    1 => Model::Gray,
                    3 => Model::Rgb,
                    _ => Model::Cmyk,
                };
                (model, units(&f), Path::K)
            }
            other => panic!("вид {other}"),
        };
        out8(links.device(self, model, ri, off), &u, path, off)
    }
}

fn out8(link: &Link, u: &[u16], path: Path, off: Off) -> u8 {
    if off == Off::PathK && path == Path::K {
        let mut v = [0u16];
        link.apply(u, &mut v).unwrap();
        return (v[0] >> 8) as u8;
    }
    (value(link, u, path).unwrap() >> 8) as u8
}

/// Связи без BPC (откат) и связи профилей потоков — по ключу.
#[derive(Default)]
struct Links {
    built: BTreeMap<(String, String), Link>,
}

impl Links {
    fn device<'a>(&'a mut self, ctx: &'a Ctx, model: Model, ri: Intent, off: Off) -> &'a Link {
        if off != Off::Bpc || model == Model::Gray {
            return ctx.p.device(model, ri).unwrap();
        }
        let src = match model {
            Model::Rgb => ctx.p.rgb(),
            Model::Lab => &ctx.lab,
            _ => ctx.p.cmyk(),
        };
        self.built
            .entry((format!("{model:?}"), format!("{ri:?}")))
            .or_insert_with(|| Link::with_bpc(src, ctx.p.gray(), ri, false).unwrap())
    }

    fn own<'a>(&'a mut self, ctx: &Ctx, key: &str, src: &Space, ri: Intent, off: Off) -> &'a Link {
        self.built
            .entry((key.to_string(), format!("{ri:?}")))
            .or_insert_with(|| Link::with_bpc(src, ctx.p.gray(), ri, off != Off::Bpc).unwrap())
    }
}

/// Строки замера: (вид, намерение, компоненты, K).
fn measured() -> Vec<(String, Intent, Vec<String>, u8)> {
    let mut rows = testing::rows(Z1);
    rows.extend(testing::rows(Z1B));
    rows.extend(testing::rows(Z1C));
    rows.extend(testing::rows(Z1D));
    rows.into_iter()
        .map(|r| {
            (
                r[0].to_string(),
                intent(r[1]),
                r[2].split(' ').map(str::to_string).collect(),
                r[3].parse().unwrap(),
            )
        })
        .collect()
}

type Stats = BTreeMap<String, (usize, usize, Vec<String>)>;

/// Какие виды или контейнеры проверять.
type Only = dyn Fn(&str) -> bool;

/// Совпадения по видам: вид и намерение → (совпало, всего, первые расхождения).
fn check(ctx: &Ctx, off: Off, only: &Only) -> Stats {
    let mut links = Links::default();
    let mut stats = Stats::new();
    for (kind, ri, comps, k) in measured() {
        if !only(&kind) {
            continue;
        }
        let comps: Vec<&str> = comps.iter().map(String::as_str).collect();
        let got = ctx.value(off, &kind, ri, &comps, &mut links);
        let e = stats.entry(format!("{kind} {ri:?}")).or_default();
        e.1 += 1;
        if got == k {
            e.0 += 1;
        } else if e.2.len() < 3 {
            e.2.push(format!("{comps:?}: gs {k}, модель {got}"));
        }
    }
    stats
}

fn broken(stats: &Stats) -> usize {
    stats.values().map(|(ok, n, _)| n - ok).sum()
}

/// Строка замера идёт через профиль CMYK маски: CMYK, Separation и DeviceN с запасным
/// CMYK, ICCBased с четырьмя компонентами (Device-профиль по числу компонент),
/// изображения CMYK.
fn through_cmyk(kind: &str, comps: usize) -> bool {
    matches!(
        kind,
        "cmyk" | "sepC" | "sepK" | "devn" | "imgC" | "imgM" | "imgY" | "imgK" | "imgCMYKx"
    ) || (kind.starts_with("icc") && comps == 4)
}

/// Все виды заливок и изображений совпали с gs: CMYK (узлы, случайные, излом, четыре
/// намерения), RGB, серый, Separation и DeviceN через запасное, ICCBased, Lab,
/// изображения (рампы и случайные). Строки через профиль CMYK маски — ±1 (узлы без
/// поправок, бриф S1-70, Р8), прочие — точно; число неточных равно замеру.
#[test]
fn mask_gray_matches_gs() {
    let ctx = Ctx::gs();
    let mut links = Links::default();
    let (mut total, mut inexact) = (0usize, 0usize);
    for (kind, ri, comps, k) in measured() {
        let comps: Vec<&str> = comps.iter().map(String::as_str).collect();
        let got = ctx.value(Off::Gs, &kind, ri, &comps, &mut links);
        total += 1;
        if got == k {
            continue;
        }
        assert!(
            through_cmyk(&kind, comps.len()) && got.abs_diff(k) == 1,
            "{kind} {ri:?} {comps:?}: gs {k}, модель {got}"
        );
        inexact += 1;
    }
    // Число неточных строк — замер S1-70 (`docs/tasks/S1-70/measurements.md`).
    assert_eq!(inexact, 20, "неточных строк (±1, через CMYK)");
    assert_eq!(total, 15_042 + 2_560 + 28 + 85);
}

/// Профили процесса — те же, что собирает тест.
#[test]
fn process_profiles_are_the_built_ones() {
    let p = profiles().unwrap();
    assert_eq!(p.cmyk().bytes(), Some(&cmyk_bytes(Some(BLACK_K))[..]));
    assert_eq!(p.rgb().bytes(), Some(&rgb_bytes(Y_ROW)[..]));
    assert_eq!(p.gray().bytes(), Some(&gray_bytes()[..]));
    assert!(
        p.device(Model::Gray, Intent::Perceptual)
            .unwrap()
            .is_identity()
    );
    assert!(
        !p.device(Model::Lab, Intent::Perceptual)
            .unwrap()
            .is_identity()
    );
}

fn cmyk_only(kind: &str) -> bool {
    kind == "cmyk"
}

/// Откат: без B2A0 (точки чёрного) и с выходом B2A0 65307.
#[test]
fn rollback_black_point() {
    let base = broken(&check(&Ctx::gs(), Off::Gs, &cmyk_only));
    for black in [None, Some(65307)] {
        let ctx = Ctx::new(
            MaskProfiles::build(gray_bytes(), rgb_bytes(Y_ROW), cmyk_bytes(black)).unwrap(),
        );
        let n = broken(&check(&ctx, Off::Gs, &cmyk_only));
        println!("B2A0 {black:?}: {n} строк CMYK, по правилам {base}");
        assert!(n > base);
    }
}

/// Откат: Y-строка RGB — 0,299 / 0,587 / 0,114.
#[test]
fn rollback_rgb_row() {
    let base = broken(&check(&Ctx::gs(), Off::Gs, &|k| k == "rgb"));
    let ctx = Ctx::new(
        MaskProfiles::build(
            gray_bytes(),
            rgb_bytes([0.299, 0.587, 0.114]),
            cmyk_bytes(Some(BLACK_K)),
        )
        .unwrap(),
    );
    let n = broken(&check(&ctx, Off::Gs, &|k| k == "rgb"));
    println!("Y-строка 0,299/0,587/0,114: {n} строк RGB, по правилам {base}");
    assert!(n > base);
}

/// Р9 (бриф S1-70): [`Y_ROW`] — замер. С ним все строки RGB З1 точны, а каждый сосед
/// ±1/65536 любой из трёх компонент ломает хотя бы одну.
#[test]
fn y_row_neighbours_break_rgb() {
    let rgb_broken = |y: [f64; 3]| {
        let ctx = Ctx::new(
            MaskProfiles::build(gray_bytes(), rgb_bytes(y), cmyk_bytes(Some(BLACK_K))).unwrap(),
        );
        broken(&check(&ctx, Off::Gs, &|k| k == "rgb"))
    };
    assert_eq!(rgb_broken(Y_ROW), 0);
    for i in 0..3 {
        for step in [-1.0, 1.0] {
            let mut y = Y_ROW;
            y[i] += step / 65536.0;
            let n = rgb_broken(y);
            println!("Y_ROW[{i}] {step:+}/65536: {n} строк RGB");
            assert!(n > 0, "Y_ROW[{i}] {step:+}/65536");
        }
    }
}

/// Откаты правил пути и связи: каждый ломает больше строк своих видов, чем правила.
#[test]
fn rollback_paths_and_links() {
    let ctx = Ctx::gs();
    let cases: [(Off, &Only); 6] = [
        (Off::PathK, &|k| k == "cmyk" || k == "gray"),
        (Off::Intent, &cmyk_only),
        (Off::Bpc, &cmyk_only),
        (Off::AlternateC, &|k| k.starts_with("sep") || k == "devn"),
        (Off::IccByCount, &|k| k.starts_with("icc")),
        (Off::ImageNarrow, &|k| k.starts_with("img")),
    ];
    for (off, only) in cases {
        let base = broken(&check(&ctx, Off::Gs, only));
        let n = broken(&check(&ctx, off, only));
        println!("{off:?}: {n} строк, по правилам {base}");
        assert!(n > base, "{off:?}");
    }
}

/// Выгрузка профилей маски для расчётов lcms (`docs/tasks/S1-20/method/m_lcms8.py`):
/// `PDFE_DUMP=<папка> cargo test -p ifpdf-color --lib mask::tests::dump_profiles -- --ignored`.
#[test]
#[ignore]
fn dump_profiles() {
    let dir = std::path::PathBuf::from(std::env::var("PDFE_DUMP").expect("PDFE_DUMP"));
    std::fs::write(dir.join("mask-gray.icc"), gray_bytes()).unwrap();
    std::fs::write(dir.join("mask-rgb.icc"), rgb_bytes(Y_ROW)).unwrap();
    std::fs::write(dir.join("mask-cmyk.icc"), cmyk_bytes(Some(BLACK_K))).unwrap();
}

/// 16-битный компоновщик (бриф S1-30, Р3; замер M2г): значение маски от 16-битного
/// цветного отсчёта — та же связь, что у 8-битного, без сведения. На отсчётах s = b·257
/// сведённый выход [`image_value16`] равен [`image_value`] от b — два пути к одному ответу;
/// у RGB и CMYK по всем намерениям, отсчёты — края и случайные.
#[test]
fn image_value16_widens_image_value() {
    let p = profiles().unwrap();
    let mut state = 0x5130_1630u64;
    let mut byte = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        match (state >> 33) % 8 {
            0 => 0u8,
            1 => 255,
            v => ((state >> 40) as u8).wrapping_add(v as u8),
        }
    };
    for model in [Model::Gray, Model::Rgb, Model::Cmyk] {
        for ri in [
            Intent::Perceptual,
            Intent::RelativeColorimetric,
            Intent::Saturation,
            Intent::AbsoluteColorimetric,
        ] {
            let link = p.device(model, ri).unwrap();
            let n = link.channels().0;
            for _ in 0..256 {
                let b: Vec<u8> = (0..n).map(|_| byte()).collect();
                let s: Vec<u16> = b.iter().map(|&v| u16::from(v) * 257).collect();
                let wide = image_value16(link, &s).unwrap();
                assert_eq!(
                    crate::group::narrow(wide),
                    image_value(link, &b).unwrap(),
                    "{model:?} {ri:?} {b:?}"
                );
            }
        }
    }
}
