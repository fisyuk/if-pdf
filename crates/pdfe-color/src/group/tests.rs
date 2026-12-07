//! Пространства групп против замера gs 10.08.0 (З3 брифа S1-20): `z3.tsv`
//! (`method/m_z3.py`, 3 050 плиток) и `z3b.tsv` (`method/m_z3b.py`, 250). Объект
//! непрозрачен и покрывает плитку — смешения нет, пластины — чистый перевод: объект →
//! буфер группы → (буфер родителя) → пластины. gs в тестах не запускается.
//!
//! Откаты — правило шага 3 выключено, хотя бы одна строка замера ломается.

use std::collections::BTreeMap;

use super::*;
use crate::link::Model;
use crate::quant::{path_t, unit};
use crate::testing::{self, gs_f32};

const Z3: &str = include_str!("z3.tsv");
const Z3B: &str = include_str!("z3b.tsv");

fn intent(name: &str) -> Intent {
    match name {
        "Perceptual" => Intent::Perceptual,
        "Saturation" => Intent::Saturation,
        "AbsoluteColorimetric" => Intent::AbsoluteColorimetric,
        _ => Intent::RelativeColorimetric,
    }
}

/// Что выключено (откаты); `Gs` — всё по правилам.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Off {
    Gs,
    /// Закрытие группы — с намерением объекта, а не Relative.
    CloseIntent,
    /// Закрытие группы — без BPC.
    CloseBpc,
    /// Выход связи буфера — o ≫ 8, а не ⌊(o·65281 + 2²³) / 2²⁴⌋.
    Narrow,
    /// Связь объекта → группа без BPC.
    ObjectBpc,
    /// Серый в CMYK-группе — связью, а не только K.
    GrayK,
    /// ICCBased-группа — профилем умолчания своей модели, а не профилем потока.
    IccProfile,
    /// CMYK-группа — выходным профилем, страница — профилем CMYK рецепта.
    CmykProfiles,
    /// Separation в `/CS` — как CMYK-группа, а не как Gray.
    SepGray,
}

/// Строка замера.
struct Row {
    cont: String,
    kind: String,
    ri: Intent,
    comps: Vec<f32>,
    plates: Vec<u8>,
    text: String,
}

fn measured() -> Vec<Row> {
    let mut rows = testing::rows(Z3);
    rows.extend(testing::rows(Z3B));
    rows.into_iter()
        .map(|r| Row {
            cont: r[0].to_string(),
            kind: r[1].to_string(),
            ri: intent(r[2]),
            comps: r[3].split(' ').map(gs_f32).collect(),
            plates: r[4].split(' ').map(|v| v.parse().unwrap()).collect(),
            text: format!("{} {} {} {}", r[0], r[1], r[2], r[3]),
        })
        .collect()
}

/// Цепочка групп контейнера изнутри наружу (ключи профилей); `None` — нет модели.
fn chain(cont: &str, off: Off) -> Option<Vec<&'static str>> {
    let c: Vec<&'static str> = match cont {
        "isoRGB" | "pageRGB" | "percRGB" | "iccS" | "f_isoRGB" | "f_pageRGB" | "spotRGB" => {
            vec!["rgb"]
        }
        "isoGray" | "pageGray" | "iccG" | "spotGray" => vec!["gray"],
        "sepCS" => vec![if off == Off::SepGray { "cmyk" } else { "gray" }],
        "iccW" | "pageW" => vec!["wide"],
        "iccP" | "pageP" | "iccPGray" => vec!["pso"],
        "cmykInRGB" | "cmykGrayPerc" => vec!["cmyk", "rgb"],
        "grayInRGB" => vec!["gray", "rgb"],
        "rgbInGray" => vec!["rgb", "gray"],
        "wInRGB" => vec!["wide", "rgb"],
        "nonisoRGB" | "f_none" => vec![],
        "f_isoCMYK" => vec!["cmyk"],
        _ => return None,
    };
    Some(if off == Off::IccProfile {
        c.into_iter()
            .map(|k| match k {
                "wide" => "rgb",
                "pso" => "cmyk",
                k => k,
            })
            .collect()
    } else {
        c
    })
}

struct Ctx {
    spaces: BTreeMap<&'static str, Space>,
    links: BTreeMap<String, Link>,
    buffers: BTreeMap<String, BufferLink>,
}

impl Ctx {
    fn new() -> Ctx {
        let spaces = BTreeMap::from([
            ("gray", testing::recipe(testing::SGREY)),
            ("rgb", testing::recipe(testing::SRGB)),
            ("iso", testing::recipe(testing::ISO)),
            ("pso", testing::recipe(testing::PSO)),
            ("wide", testing::wide()),
        ]);
        Ctx {
            spaces,
            links: BTreeMap::new(),
            buffers: BTreeMap::new(),
        }
    }

    /// Ключ профиля → ключ в `spaces`: `cmyk` — профиль CMYK рецепта (у `f_*` — PSO),
    /// `out` — выходной (ISOcoated).
    fn resolve(key: &'static str, foreign: bool, off: Off) -> &'static str {
        match (key, foreign, off) {
            ("cmyk", true, Off::CmykProfiles) => "iso",
            ("out", true, Off::CmykProfiles) => "pso",
            ("cmyk", true, _) => "pso",
            ("cmyk", false, _) | ("out", _, _) => "iso",
            (k, _, _) => k,
        }
    }

    fn link(&mut self, src: &str, dst: &str, ri: Intent, bpc: bool) -> &Link {
        let key = format!("{src}>{dst}:{ri:?}:{bpc}");
        if !self.links.contains_key(&key) {
            let link = Link::with_bpc(&self.spaces[src], &self.spaces[dst], ri, bpc).unwrap();
            self.links.insert(key.clone(), link);
        }
        &self.links[&key]
    }

    /// Закрытие: буфер `from` → `to` (8 бит).
    fn close(&mut self, buf: &[u8], from: &str, to: &str, ri: Intent, off: Off) -> Vec<u8> {
        if self.spaces[from].same(&self.spaces[to]) {
            return buf.to_vec();
        }
        let n = self.spaces[to].channels();
        let mut out = vec![0u8; n];
        if !matches!(off, Off::CloseIntent | Off::CloseBpc | Off::Narrow) {
            let key = format!("{from}>{to}");
            if !self.buffers.contains_key(&key) {
                let b = BufferLink::new(&self.spaces[from], &self.spaces[to]).unwrap();
                self.buffers.insert(key.clone(), b);
            }
            self.buffers[&key].convert(buf, &mut out).unwrap();
            return out;
        }
        let (ri, bpc) = match off {
            Off::CloseIntent => (ri, true),
            Off::CloseBpc => (Intent::RelativeColorimetric, false),
            _ => (Intent::RelativeColorimetric, true),
        };
        let wide: Vec<u16> = buf.iter().map(|&v| widen(v)).collect();
        let mut o = vec![0u16; n];
        self.link(from, to, ri, bpc).apply(&wide, &mut o).unwrap();
        for (d, &v) in out.iter_mut().zip(&o) {
            *d = if off == Off::Narrow {
                (v >> 8) as u8
            } else {
                narrow(v)
            };
        }
        out
    }

    /// Пластины C, M, Y, K и плашки (SpotA, SpotB) строки; `None` — нет модели.
    fn plates(&mut self, row: &Row, off: Off) -> Option<(Vec<u8>, Vec<u8>)> {
        let foreign = row.cont.starts_with("f_");
        let chain: Vec<&'static str> = chain(&row.cont, off)?
            .into_iter()
            .map(|k| Ctx::resolve(k, foreign, off))
            .collect();
        let out = Ctx::resolve("out", foreign, off);
        let target = chain.first().copied().unwrap_or(out);
        let t_model = self.spaces[target].model();
        let t_channels = self.spaces[target].channels();
        let mut spots = Vec::new();
        let mut buf: Vec<u8> = match row.kind.as_str() {
            "sep" | "devn" => {
                // Плашка — в свой канал путём T; процессные — «нет краски» (§6.7).
                spots = row.comps.iter().map(|&t| (path_t(t) >> 8) as u8).collect();
                let white = if t_model == Model::Cmyk { 0 } else { 255 };
                vec![white; t_channels]
            }
            "gray" if t_model == Model::Cmyk && off != Off::GrayK => {
                gray_in_cmyk(row.comps[0], row.ri)
                    .iter()
                    .map(|&v| (v >> 8) as u8)
                    .collect()
            }
            kind => {
                let src = match kind {
                    "cmyk" => Ctx::resolve("cmyk", foreign, Off::Gs),
                    "rgb" => "rgb",
                    _ => "gray",
                };
                let u: Vec<u16> = row.comps.iter().map(|&c| unit(c)).collect();
                let mut cv = vec![0u16; t_channels];
                let bpc = off != Off::ObjectBpc;
                object(self.link(src, target, row.ri, bpc), &u, &mut cv).unwrap();
                cv.iter().map(|&v| (v >> 8) as u8).collect()
            }
        };
        let mut cur = target;
        for next in chain.iter().skip(1).copied().chain([out]) {
            buf = self.close(&buf, cur, next, row.ri, off);
            cur = next;
        }
        Some((buf, spots))
    }
}

type Stats = BTreeMap<String, (usize, usize, Vec<String>)>;

/// Какие виды или контейнеры проверять.
type Only = dyn Fn(&str) -> bool;

fn check(off: Off, only: &Only) -> Stats {
    let mut ctx = Ctx::new();
    let mut stats = Stats::new();
    for row in measured() {
        if !only(&row.cont) {
            continue;
        }
        let Some((cmyk, spots)) = ctx.plates(&row, off) else {
            panic!("нет модели: {}", row.text);
        };
        let mut want = cmyk;
        for i in 4..row.plates.len() {
            want.push(spots.get(i - 4).copied().unwrap_or(0));
        }
        let e = stats
            .entry(format!("{} {}", row.cont, row.kind))
            .or_default();
        e.1 += 1;
        if want == row.plates {
            e.0 += 1;
        } else if e.2.len() < 3 {
            e.2.push(format!(
                "{}: gs {:?}, модель {want:?}",
                row.text, row.plates
            ));
        }
    }
    stats
}

fn broken(stats: &Stats) -> usize {
    stats.values().map(|(ok, n, _)| n - ok).sum()
}

/// Все контейнеры З3 совпали с gs: группы форм и страницы RGB, Gray, ICCBased (RGB,
/// CMYK, серый), вложенные, RGB → RGB, намерения объектов, плашки, неизолированная,
/// Separation в `/CS`, чужой профиль CMYK рецепта; жалоб gs нет.
#[test]
fn group_spaces_match_gs() {
    let stats = check(Off::Gs, &|_| true);
    let total: usize = stats.values().map(|(_, n, _)| n).sum();
    assert_eq!(total, 3_050 + 250);
    for (cont, (ok, n, bad)) in &stats {
        assert_eq!(ok, n, "{cont}: {bad:?}");
    }
    for r in testing::rows(Z3).iter().chain(testing::rows(Z3B).iter()) {
        assert_eq!(r[5], "—", "жалоба gs: {r:?}");
    }
}

/// Связь буфера: тождество при одном профиле, иначе 16 бит с ×257 и сведением.
#[test]
fn buffer_link_widen_and_narrow() {
    assert_eq!((widen(0), widen(1), widen(255)), (0, 257, 65535));
    // ⌊(o·65281 + 2²³) / 2²⁴⌋: 128 → 0, 129 → 1, 65535 → 255.
    assert_eq!((narrow(128), narrow(129), narrow(65535)), (0, 1, 255));
    for v in 0..=255u8 {
        assert_eq!(narrow(widen(v)), v);
    }
    let rgb = testing::recipe(testing::SRGB);
    let same = BufferLink::new(&rgb, &rgb).unwrap();
    let mut out = [0u8; 3];
    same.convert(&[1, 2, 3], &mut out).unwrap();
    assert_eq!(out, [1, 2, 3]);
    assert!(same.convert(&[1, 2, 3], &mut [0u8; 4]).is_err());
}

/// Откаты: каждое правило выключено — ломается хотя бы одна строка его контейнеров.
#[test]
fn rollbacks() {
    let cases: [(Off, &Only); 8] = [
        (Off::CloseIntent, &|c| c == "percRGB"),
        (Off::CloseBpc, &|c| c == "isoRGB" || c == "isoGray"),
        (Off::Narrow, &|c| c == "isoRGB" || c == "pageGray"),
        (Off::ObjectBpc, &|c| c == "isoRGB"),
        (Off::GrayK, &|c| c == "cmykInRGB" || c == "iccPGray"),
        (Off::IccProfile, &|c| {
            c.starts_with("icc") || c == "pageW" || c == "pageP"
        }),
        (Off::CmykProfiles, &|c| c.starts_with("f_")),
        (Off::SepGray, &|c| c == "sepCS"),
    ];
    for (off, only) in cases {
        let n = broken(&check(off, only));
        println!("{off:?}: {n} строк");
        assert!(n > 0, "{off:?}");
    }
}
