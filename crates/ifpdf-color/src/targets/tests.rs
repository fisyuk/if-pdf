//! Цель перевода через [`Converter`] против тех же замеров gs, что модели шага 3
//! (решение координатора по промежуточному ревью шага 3, п. 1): З1 — заливки в мягкой
//! маске (`mask/z1*.tsv`, без изображений — их путь у S1-17, шаг 5), З3 — объекты в
//! группах (`group/z3*.tsv`). Цвета событий — из прогона интерпретатора по своему PDF;
//! gs в тестах не запускается.

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Flow, Interpreter, Paint, PaintKind, Sink};
use ifpdf_model::{Bytes, Document};

use super::*;
use crate::convert::{Converter, Options};
use crate::testing;
use crate::{Intent, Profiles, intent_of, planes};

const Z1: &str = include_str!("../mask/z1.tsv");
const Z1C: &str = include_str!("../mask/z1c.tsv");
const Z3: &str = include_str!("../group/z3.tsv");
const Z3B: &str = include_str!("../group/z3b.tsv");
const WIDE: &[u8] = include_bytes!("../group/WideGamutCompat-v4.icc");

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-icc/tests/fixtures/icc")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<<{dict} /Length {}>>stream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Файл из одной страницы: ресурсы `resources`, содержимое `content`, объекты от 10.
fn file(content: &[u8], resources: &str, objects: &BTreeMap<u32, Vec<u8>>) -> Vec<u8> {
    let mut all = objects.clone();
    all.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    all.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    all.insert(
        3,
        format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] /Resources {resources} \
             /Contents 4 0 R>>"
        )
        .into_bytes(),
    );
    all.insert(4, stream("", content));
    let mut out = b"%PDF-1.7\n".to_vec();
    let size = all.keys().max().map_or(1, |max| max + 1);
    let mut offsets = BTreeMap::new();
    for (number, body) in &all {
        offsets.insert(*number, out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f\r\n").as_bytes());
    for number in 1..size {
        match offsets.get(&number) {
            Some(offset) => out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f\r\n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// Заливка события: пространство, компоненты, намерение.
struct Fill {
    space: Arc<ColorSpace>,
    components: Vec<f32>,
    intent: Intent,
}

#[derive(Default)]
struct Recorder {
    fills: Vec<Fill>,
}

impl Sink for Recorder {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Path { fill: Some(_), .. } = paint.kind {
            let color = &paint.state.fill;
            self.fills.push(Fill {
                space: color.space.clone(),
                components: color.components.iter().map(|&c| c as f32).collect(),
                intent: intent_of(&paint.state.intent),
            });
        }
        Flow::Continue
    }
}

/// Прогон: заливки по порядку и плоскости страницы.
fn run(doc: &Document) -> (Vec<Fill>, crate::Planes) {
    let interpreter = Interpreter::new(doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let census = interpreter.inks(&page).unwrap();
    let planes = planes(&census.inks, &crate::Limits::default()).unwrap();
    let mut recorder = Recorder::default();
    interpreter.run(&page, &mut recorder).unwrap();
    (recorder.fills, planes)
}

fn open(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).unwrap()
}

/// Пространства замеров (`method/m_z1.py`, `m_z3.py`) и потоки профилей.
fn resources(objects: &mut BTreeMap<u32, Vec<u8>>) -> String {
    objects.insert(10, stream("/N 3", WIDE));
    objects.insert(11, stream("/N 3", &fixture(testing::SRGB)));
    objects.insert(12, stream("/N 4", &fixture(testing::PSO)));
    objects.insert(13, stream("/N 4", &fixture(testing::ISO)));
    objects.insert(14, stream("/N 1", &fixture(testing::SGREY)));
    objects.insert(
        15,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{0 0}",
        ),
    );
    objects.insert(
        16,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{0 0 3 -1 roll}",
        ),
    );
    let fn2 = |c0: &str, c1: &str| {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
    };
    format!(
        "<< /ColorSpace << /SA [/Separation /SpotA /DeviceCMYK {}] /SK [/Separation /SpotK \
         /DeviceCMYK {}] /SR [/Separation /SpotR /DeviceRGB {}] /SG [/Separation /SpotG \
         /DeviceGray {}] /DN [/DeviceN [/SpotA /SpotB] /DeviceCMYK 15 0 R] /IW [/ICCBased 10 0 R] \
         /IS [/ICCBased 11 0 R] /IP [/ICCBased 12 0 R] /II [/ICCBased 13 0 R] /IG [/ICCBased 14 \
         0 R] /LB [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-100 100 -100 100] >>] /S3 \
         [/Separation /SpotA /DeviceCMYK {}] /D3 [/DeviceN [/SpotA /SpotB] /DeviceCMYK 16 0 R] \
         >> >>",
        fn2("0 0 0 0", "1 0 0 0"),
        fn2("0 0 0 0", "0 0 0 1"),
        fn2("0 0 0", "1 0 0"),
        fn2("0", "1"),
        fn2("0 0 0 0", "0 0.5 1 0"),
    )
}

/// Оператор цвета вида замера.
fn paint(kind: &str, values: &str) -> String {
    let space = match kind {
        "cmyk" => return format!("{values} k"),
        "rgb" => return format!("{values} rg"),
        "gray" => return format!("{values} g"),
        "sepC" => "/SA",
        "sepK" => "/SK",
        "sepR" => "/SR",
        "sepG" => "/SG",
        "devn" => "/DN",
        "sep" => "/S3",
        "devn3" => "/D3",
        "iccW" => "/IW",
        "iccS" => "/IS",
        "iccP" => "/IP",
        "iccI" => "/II",
        "iccG" => "/IG",
        "lab" => "/LB",
        other => panic!("вид {other}"),
    };
    format!("{space} cs {values} scn")
}

fn intent_name(name: &str) -> Intent {
    match name {
        "Perceptual" => Intent::Perceptual,
        "Saturation" => Intent::Saturation,
        "AbsoluteColorimetric" => Intent::AbsoluteColorimetric,
        _ => Intent::RelativeColorimetric,
    }
}

/// Строка замера идёт через профиль CMYK маски — как `through_cmyk` в `mask/tests.rs`:
/// CMYK, Separation и DeviceN с запасным CMYK, ICCBased с четырьмя компонентами.
fn through_mask_cmyk(kind: &str, comps: usize) -> bool {
    matches!(kind, "cmyk" | "sepC" | "sepK" | "devn") || (kind.starts_with("icc") && comps == 4)
}

/// З1 через [`Converter`] с целью [`Target::MaskGray`]: заливки всех видов (кроме
/// изображений) — значение маски `m₁₆ ≫ 8` равно K замера gs. Строки через профиль CMYK
/// маски — ±1 (узлы без поправок, бриф S1-70, Р8), прочие — точно; число неточных
/// равно замеру.
#[test]
fn mask_target_matches_gs() {
    let mut rows = testing::rows(Z1);
    rows.extend(testing::rows(Z1C));
    rows.retain(|r| !r[0].starts_with("img"));
    let mut objects = BTreeMap::new();
    let res = resources(&mut objects);
    let mut content = String::new();
    for r in &rows {
        content.push_str(&format!(
            "/{} ri {} 0 0 1 1 re f\n",
            r[1],
            paint(r[0], r[2])
        ));
    }
    let doc = open(file(content.as_bytes(), &res, &objects));
    let (fills, planes) = run(&doc);
    assert_eq!(fills.len(), rows.len());
    let mut converter = Converter::new(&doc, &planes, &Options::default()).unwrap();
    converter.set_target(Target::MaskGray);
    let mut values = vec![0u16; planes.count()];
    let mut stats: BTreeMap<String, (usize, usize, Vec<String>)> = BTreeMap::new();
    let mut inexact = 0usize;
    for (r, fill) in rows.iter().zip(&fills) {
        assert_eq!(fill.intent, intent_name(r[1]));
        let painted = converter
            .convert(&fill.space, &fill.components, fill.intent, &mut values)
            .unwrap();
        assert_eq!(painted, crate::Painted::Ink, "{r:?}");
        let got = (values[0] >> 8) as u8;
        let want: u8 = r[3].parse().unwrap();
        let e = stats.entry(format!("{} {}", r[0], r[1])).or_default();
        e.1 += 1;
        let comps = r[2].split_whitespace().count();
        if got == want {
            e.0 += 1;
        } else if through_mask_cmyk(r[0], comps) && got.abs_diff(want) == 1 {
            e.0 += 1;
            inexact += 1;
        } else if e.2.len() < 3 {
            e.2.push(format!("{}: gs {want}, цель {got}", r[2]));
        }
    }
    // Число неточных строк — замер S1-70 (`docs/tasks/S1-70/measurements.md`).
    assert_eq!(inexact, 8, "неточных строк (±1, через CMYK)");
    let total: usize = stats.values().map(|(_, n, _)| n).sum();
    assert_eq!(total, 15_042 - 9 * 256 + 28);
    for (kind, (ok, n, bad)) in &stats {
        assert_eq!(ok, n, "{kind}: {bad:?}");
    }
}

/// Цепочка пространств контейнера З3 изнутри наружу (`group/tests.rs`, `chain`):
/// `gray`, `rgb`, `cmyk` — Device-пространства, `wide`, `pso` — ICCBased из потока.
fn chain(cont: &str) -> Vec<&'static str> {
    match cont {
        "isoRGB" | "pageRGB" | "percRGB" | "iccS" | "f_isoRGB" | "f_pageRGB" | "spotRGB" => {
            vec!["rgb"]
        }
        "isoGray" | "pageGray" | "spotGray" | "sepCS" => vec!["gray"],
        // Форма `/CS [/ICCBased sGrey]` (байты = серому рецепта): по стандарту — своим
        // профилем, не DeviceGray (бриф S1-50, посадка 1, решение координатора 5).
        "iccG" => vec!["icc_gray"],
        "iccW" | "pageW" => vec!["wide"],
        "iccP" | "pageP" | "iccPGray" => vec!["pso"],
        "cmykInRGB" | "cmykGrayPerc" => vec!["cmyk", "rgb"],
        "grayInRGB" => vec!["gray", "rgb"],
        "rgbInGray" => vec!["rgb", "gray"],
        "wInRGB" => vec!["wide", "rgb"],
        "f_isoCMYK" => vec!["cmyk"],
        "nonisoRGB" | "f_none" => vec![],
        other => panic!("контейнер {other}"),
    }
}

/// З3 через [`Converter`] с целью [`Target::Process`] и [`BufferConvert`]: объект →
/// буфер группы → пространство родителя → пластины совпали с gs во всех контейнерах.
#[test]
fn group_target_matches_gs() {
    let mut rows = testing::rows(Z3);
    rows.extend(testing::rows(Z3B));
    let mut objects = BTreeMap::new();
    let res = resources(&mut objects);
    // Маркеры пространств групп: `/IW`, `/IP` и Device*; затем объекты строк.
    let mut content =
        String::from("/IW cs 0 0 0 scn 0 0 1 1 re f /IP cs 0 0 0 0 scn 0 0 1 1 re f\n");
    content.push_str("/S3 cs 0 scn 0 0 1 1 re f /D3 cs 0 0 scn 0 0 1 1 re f\n");
    content.push_str("/IG cs 0 scn 0 0 1 1 re f\n");
    for r in &rows {
        let kind = match r[1] {
            "devn" => "devn3",
            k => k,
        };
        content.push_str(&format!(
            "/{} ri {} 0 0 1 1 re f\n",
            r[2],
            paint(kind, r[3])
        ));
    }
    let doc = open(file(content.as_bytes(), &res, &objects));
    let (fills, planes) = run(&doc);
    assert_eq!(fills.len(), rows.len() + 5);
    let marker = |i: usize| fills[i].space.clone();
    let (wide, pso, icc_gray) = (marker(0), marker(1), marker(4));
    let foreign = Arc::new(Profiles::new(
        Arc::from(fixture(testing::SGREY)),
        Arc::from(fixture(testing::SRGB)),
        Arc::from(fixture(testing::PSO)),
        Arc::from(fixture(testing::ISO)),
    ));
    let mut stats: BTreeMap<String, (usize, usize, Vec<String>)> = BTreeMap::new();
    let mut departed: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    let icc = [wide, pso, icc_gray];
    for (r, fill) in rows.iter().zip(&fills[5..]) {
        // Сверка с gs: компенсация чёрной точки — явно, как у gs (S1-50, посадка 1, (б)).
        let options = if r[0].starts_with("f_") {
            Options {
                profiles: foreign.clone(),
                bpc: true,
                ..Options::default()
            }
        } else {
            Options {
                bpc: true,
                ..Options::default()
            }
        };
        let want: Vec<u8> = r[4].split(' ').map(|v| v.parse().unwrap()).collect();
        let (got, spent, white) = z3_row(&doc, &planes, &options, r, fill, &icc);
        let e = stats.entry(format!("{} {}", r[0], r[1])).or_default();
        e.1 += 1;
        let listed = GRAY_GROUPS.iter().any(|g| (g.0, g.1) == (r[0], r[1]));
        let ok = if got == want {
            // Строка «совпал» — без точного под-счёта Ц1, кроме белого буфера группы
            // DeviceGray (бриф S1-50, «Наборы с эталонами gs»).
            spent.gray_exact[0] == 0 || white
        } else if spent.bpc_iso[0] > 0 && !listed {
            // Left gs by C12 (S1-50 landing 8, ISO 18619 at Perceptual and Saturation): with
            // kind C12 in the set (the lcms flag) the row equals gs; the count stays the one of
            // the standard rule (D:342).
            let options = Options {
                color_gs: options.color_gs.with(crate::ColorKind::BpcIso),
                ..options
            };
            let (lcms, lcms_spent, _) = z3_row(&doc, &planes, &options, r, fill, &icc);
            lcms == want && lcms_spent.bpc_iso == spent.bpc_iso
        } else if listed {
            // Ушла по Ц1: точный счёт на 8 битах, с видом Ц1 в наборе — = gs.
            *departed.entry((r[0], r[1])).or_default() += 1;
            let options = Options {
                color_gs: options.color_gs.with(crate::ColorKind::Gray),
                ..options
            };
            let (curve, curve_spent, _) = z3_row(&doc, &planes, &options, r, fill, &icc);
            spent.gray_exact[0] > 0
                && curve == want
                && curve_spent.gray_exact == [0; 2]
                && curve_spent.gray_first == [0; 2]
        } else {
            false
        };
        if ok {
            e.0 += 1;
        } else if e.2.len() < 3 {
            e.2.push(format!(
                "{} {}: gs {want:?}, цель {got:?}, счёт Ц1 {:?}",
                r[2], r[3], spent.gray_exact
            ));
        }
    }
    let total: usize = stats.values().map(|(_, n, _)| n).sum();
    assert_eq!(total, 3_050 + 250);
    for (cont, (ok, n, bad)) in &stats {
        assert_eq!(ok, n, "{cont}: {bad:?}");
    }
    // Список не устарел: каждая его пара ушла хотя бы одной строкой.
    for (cont, object, why) in GRAY_GROUPS {
        assert!(
            departed.contains_key(&(*cont, *object)),
            "{cont} {object}: {why}"
        );
    }
}

/// Пары «контейнер, объект» З3, строки которых уходят от gs по виду Ц1 (бриф S1-50,
/// посадка 1, «Наборы с эталонами gs»; вариант ожидания по строке): в таблице — замер gs;
/// по стандарту строка ≠ gs и точный под-счёт Ц1 на 8 битах > 0, с видом Ц1 в наборе
/// (`gray_curve`) — = gs без счёта. Причина — третьим полем.
const GRAY_GROUPS: &[(&str, &str, &str)] = &[
    (
        "cmykGrayPerc",
        "gray",
        "серое в группе DeviceCMYK при P — K = 1 − g (§10.4.2.3); gs — кривая K по намерению",
    ),
    (
        "grayInRGB",
        "cmyk",
        "DeviceCMYK в группе DeviceGray — §10.4.2.3 (толкование 10); gs — связь выход → sGrey",
    ),
    (
        "iccP",
        "gray",
        "серое в ICC CMYK-группе — K = 1 − g; gs — кривая K (тон 0,1328 при R расходится)",
    ),
    (
        "iccPGray",
        "gray",
        "серое в ICC CMYK-группе при P — K = 1 − g; gs — кривая K по намерению",
    ),
    ("isoGray", "cmyk", BUFFER),
    ("isoGray", "gray", BUFFER),
    ("isoGray", "rgb", BUFFER),
    ("pageGray", "cmyk", BUFFER),
    ("pageGray", "gray", BUFFER),
    ("pageGray", "rgb", BUFFER),
    ("rgbInGray", "cmyk", BUFFER),
    ("rgbInGray", "gray", BUFFER),
    ("rgbInGray", "rgb", BUFFER),
    ("sepCS", "cmyk", BUFFER),
    ("sepCS", "gray", BUFFER),
    ("sepCS", "rgb", BUFFER),
];

const BUFFER: &str = "буфер группы DeviceGray в CMYK — K = 1 − b (ISO 32000-2 §11.7.2, §10.3.2 → §10.4.2.3); gs — связь sGrey → выход";

/// Одна строка З3: объект → буфер группы → пространство родителя → пластины (8 бит:
/// процессные и плашки); счёт перевода; был ли на пути белый буфер DeviceGray,
/// переведённый в CMYK (связь sGrey и K = 1 − b на нём совпадают).
fn z3_row(
    doc: &Document,
    planes: &crate::Planes,
    options: &Options,
    r: &[&str],
    fill: &Fill,
    icc: &[Arc<ColorSpace>; 3],
) -> (Vec<u8>, crate::Spent, bool) {
    let mut values = vec![0u16; planes.count()];
    let (mut wbuf, mut obuf) = (Vec::new(), Vec::new());
    let mut converter = Converter::new(doc, planes, options).unwrap();
    let spaces: Vec<GroupSpace> = chain(r[0])
        .into_iter()
        .map(|key| {
            let space = match key {
                "gray" => ColorSpace::DeviceGray,
                "rgb" => ColorSpace::DeviceRGB,
                "cmyk" => ColorSpace::DeviceCMYK,
                "wide" => (*icc[0]).clone(),
                "icc_gray" => (*icc[2]).clone(),
                _ => (*icc[1]).clone(),
            };
            converter.group_space(&space).unwrap().unwrap()
        })
        .collect();
    let target = match spaces.first() {
        Some(space) => Target::Process(space.clone()),
        None => Target::Planes,
    };
    converter.set_target(target);
    let painted = converter
        .convert(&fill.space, &fill.components, fill.intent, &mut values)
        .unwrap();
    assert_eq!(painted, crate::Painted::Ink, "{r:?}");
    let n = spaces.first().map_or(4, GroupSpace::channels);
    let mut buf: Vec<u8> = values[..n].iter().map(|&v| (v >> 8) as u8).collect();
    let spots: Vec<u8> = values[4..planes.named()]
        .iter()
        .map(|&v| (v >> 8) as u8)
        .collect();
    let mut white = false;
    let mut cur = spaces.first().cloned().unwrap_or_else(GroupSpace::output);
    for next in spaces.iter().skip(1).cloned().chain([GroupSpace::output()]) {
        let link = converter
            .buffer_convert(&cur, &next, Intent::RelativeColorimetric)
            .unwrap()
            .unwrap();
        white |= link.gray_k && buf.iter().all(|&b| b == 255);
        let mut out = vec![0u8; next.channels()];
        link.convert(&buf, &mut out, &mut wbuf, &mut obuf).unwrap();
        buf = out;
        cur = next;
    }
    let want_len = r[4].split(' ').count();
    let mut got = buf;
    for i in 4..want_len {
        got.push(spots.get(i - 4).copied().unwrap_or(0));
    }
    (got, converter.spent(), white)
}

/// Цель «пластины» — поведение S1-15: те же значения, что без цели; группа в пространстве
/// пластин (`/CS /DeviceCMYK` при CMYK рецепта, равном выходному) — те же значения, что
/// пластины, у всех видов заливок замеров.
#[test]
fn planes_target_is_default() {
    let mut objects = BTreeMap::new();
    let res = resources(&mut objects);
    let mut content = String::new();
    for (kind, values) in [
        ("cmyk", "0.2 0.3 0.4 0.1"),
        ("rgb", "0.5 0.2 0.9"),
        ("gray", "0.37"),
        ("sepC", "0.4"),
        ("sepR", "0.6"),
        ("devn", "0.3 0.8"),
        ("iccW", "0.1 0.7 0.3"),
        ("iccP", "0.1 0.2 0.3 0.4"),
        ("iccG", "0.55"),
        ("lab", "50 20 -30"),
    ] {
        for intent in ["RelativeColorimetric", "Perceptual"] {
            content.push_str(&format!(
                "/{intent} ri {} 0 0 1 1 re f\n",
                paint(kind, values)
            ));
        }
    }
    let doc = open(file(content.as_bytes(), &res, &objects));
    let (fills, planes) = run(&doc);
    assert_eq!(fills.len(), 20);
    let mut a = Converter::new(&doc, &planes, &Options::default()).unwrap();
    let mut b = Converter::new(&doc, &planes, &Options::default()).unwrap();
    let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
    b.set_target(Target::MaskGray);
    b.set_target(Target::Planes);
    assert!(matches!(a.target(), Target::Planes));
    let output = c.group_space(&ColorSpace::DeviceCMYK).unwrap().unwrap();
    assert!(output.is_output());
    c.set_target(Target::Process(output));
    for fill in &fills {
        let mut x = vec![0u16; planes.count()];
        let mut y = vec![0u16; planes.count()];
        let mut z = vec![0u16; planes.count()];
        a.convert(&fill.space, &fill.components, fill.intent, &mut x)
            .unwrap();
        b.convert(&fill.space, &fill.components, fill.intent, &mut y)
            .unwrap();
        c.convert(&fill.space, &fill.components, fill.intent, &mut z)
            .unwrap();
        assert_eq!(x, y);
        assert_eq!(x, z, "{:?}", fill.space);
    }
}

// ---- бриф S1-29: процессные краски и `/All` в группах со своим пространством (A2) ----

/// Пространства S1-29: процессные имена (`SC`, `DC`, `IC`) и их двойники с именами не на
/// пластинах (`SZ`, `DZ`, `IZ`: те же запасные и функции — значит, через запасное);
/// `/All` с запасными CMYK (`AL`), серым (`AG`), CalRGB (`AC`) и с функцией не той
/// размерности (`AB`); плашка `SpotA` (`SA`); ICCBased PSO (`IP`) и выходной (`II`).
fn s129_file() -> Vec<u8> {
    let mut objects = BTreeMap::new();
    objects.insert(12, stream("/N 4", &fixture(testing::PSO)));
    objects.insert(13, stream("/N 4", &fixture(testing::ISO)));
    objects.insert(
        15,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch 0 0 }",
        ),
    );
    let f2 = |c0: &str, c1: &str| {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
    };
    let cyan = f2("0 0 0 0", "0 1 0 0");
    let cal = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>]";
    let res = format!(
        "<< /ColorSpace << /SC [/Separation /Cyan /DeviceCMYK {cyan}] /SZ [/Separation /SpotZ \
         /DeviceCMYK {cyan}] /DC [/DeviceN [/Cyan /SpotA] /DeviceCMYK 15 0 R] /DZ [/DeviceN \
         [/SpotZ /SpotY] /DeviceCMYK 15 0 R] /IC [/Indexed [/Separation /Cyan /DeviceCMYK \
         {cyan}] 1 <00FF>] /IZ [/Indexed [/Separation /SpotZ /DeviceCMYK {cyan}] 1 <00FF>] /SA \
         [/Separation /SpotA /DeviceCMYK {}] /AL [/Separation /All /DeviceCMYK {cyan}] /AG \
         [/Separation /All /DeviceGray {}] /AC [/Separation /All {cal} {}] /AB [/Separation \
         /All /DeviceCMYK {}] /IP [/ICCBased 12 0 R] /II [/ICCBased 13 0 R] >> >>",
        f2("0 0 0 0", "0 0 1 0"),
        f2("1", "0"),
        f2("1 1 1", "0 0.5 1"),
        f2("0", "1"),
    );
    let content = "/SC cs 0.6 scn 0 0 1 1 re f /SZ cs 0.6 scn 0 0 1 1 re f /DC cs 0.6 0.3 scn \
                   0 0 1 1 re f /DZ cs 0.6 0.3 scn 0 0 1 1 re f /IC cs 1 scn 0 0 1 1 re f /IZ cs \
                   1 scn 0 0 1 1 re f /SA cs 1 scn 0 0 1 1 re f /AL cs 0.25 scn 0 0 1 1 re f /AG \
                   cs 0.25 scn 0 0 1 1 re f /AC cs 0.25 scn 0 0 1 1 re f /AB cs 0.25 scn 0 0 1 1 \
                   re f /IP cs 0.25 0.25 0.25 0.25 scn 0 0 1 1 re f /II cs 0 0 0 0 scn 0 0 1 1 re f";
    file(content.as_bytes(), &res, &objects)
}

/// Заливки по именам ресурсов и плоскости страницы без `SpotZ` и `SpotY` (их нет на
/// пластинах — Separation и DeviceN с ними идут через запасное).
struct S129 {
    doc: Document,
    spaces: BTreeMap<&'static str, Arc<ColorSpace>>,
    planes: crate::Planes,
}

fn s129() -> S129 {
    let doc = open(s129_file());
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let mut census = interpreter.inks(&page).unwrap();
    let keep: Vec<bool> = census
        .inks
        .spots
        .iter()
        .map(|name| !matches!(name.as_bytes(), b"SpotZ" | b"SpotY"))
        .collect();
    let mut k = keep.iter();
    census.inks.spots.retain(|_| *k.next().unwrap());
    let mut k = keep.iter();
    census.inks.first.retain(|_| *k.next().unwrap());
    let planes = planes(&census.inks, &crate::Limits::default()).unwrap();
    let mut recorder = Recorder::default();
    interpreter.run(&page, &mut recorder).unwrap();
    let names = [
        "SC", "SZ", "DC", "DZ", "IC", "IZ", "SA", "AL", "AG", "AC", "AB", "IP", "II",
    ];
    assert_eq!(recorder.fills.len(), names.len());
    let spaces = names
        .into_iter()
        .zip(recorder.fills)
        .map(|(name, fill)| (name, fill.space))
        .collect();
    S129 {
        doc,
        spaces,
        planes,
    }
}

/// Рецепт с CMYK PSO (≠ выходному ISOcoated): `/CS /DeviceCMYK` — не родное.
fn pso_options() -> Options {
    Options {
        profiles: Arc::new(Profiles::new(
            Arc::from(fixture(testing::SGREY)),
            Arc::from(fixture(testing::SRGB)),
            Arc::from(fixture(testing::PSO)),
            Arc::from(fixture(testing::ISO)),
        )),
        ..Options::default()
    }
}

impl S129 {
    fn space(&self, name: &str) -> Arc<ColorSpace> {
        self.spaces[name].clone()
    }

    /// Конвертер рецепта `options` с целью — группой пространства `group` (`None` —
    /// пластины).
    fn converter(&self, options: &Options, group: Option<&ColorSpace>) -> Converter<'_> {
        let mut converter = Converter::new(&self.doc, &self.planes, options).unwrap();
        if let Some(space) = group {
            let group = converter.group_space(space).unwrap().unwrap();
            converter.set_target(Target::Process(group));
        }
        converter
    }

    /// Значения и итог рисования.
    fn paint(
        &self,
        converter: &mut Converter<'_>,
        space: &Arc<ColorSpace>,
        components: &[f32],
    ) -> (Vec<u16>, crate::Painted) {
        let mut values = vec![0u16; self.planes.count()];
        let painted = converter
            .convert(space, components, Intent::RelativeColorimetric, &mut values)
            .unwrap();
        (values, painted)
    }

    /// Группы со своим пространством (не выходным): рецепт и `/CS`.
    fn own_groups(&self) -> Vec<(&'static str, Options, ColorSpace)> {
        vec![
            ("Gray", Options::default(), ColorSpace::DeviceGray),
            ("RGB", Options::default(), ColorSpace::DeviceRGB),
            ("ICC PSO", Options::default(), (*self.space("IP")).clone()),
            (
                "DeviceCMYK, рецепт PSO",
                pso_options(),
                ColorSpace::DeviceCMYK,
            ),
        ]
    }
}

/// Р1: в группе со своим пространством Separation с процессным именем, DeviceN с
/// процессным именем и плашкой и Indexed над ними — целиком через запасное: те же
/// значения, что у двойников с именами не на пластинах (плашка DeviceN тоже не пишется).
/// An ICCBased CMYK group is outside (S1-50 C10, ISO 32000-2 §11.7.2 (a)):
/// [`c10_process_names_are_icc_cmyk_group_components`].
#[test]
fn s129_process_ink_in_own_group_goes_by_alternate() {
    let t = s129();
    for (label, options, group) in t.own_groups() {
        if label == "ICC PSO" {
            continue;
        }
        let mut a = t.converter(&options, Some(&group));
        let mut b = t.converter(&options, Some(&group));
        for (name, twin, components) in [
            ("SC", "SZ", &[0.6f32][..]),
            ("DC", "DZ", &[0.6, 0.3][..]),
            ("IC", "IZ", &[1.0][..]),
        ] {
            let got = t.paint(&mut a, &t.space(name), components);
            let want = t.paint(&mut b, &t.space(twin), components);
            assert_eq!(got.1, crate::Painted::Ink, "{label} {name}");
            assert_eq!(got, want, "{label}: {name} ≠ {twin}");
        }
    }
}

/// Р1: родные пространства — ICCBased с байтами выходного профиля и `/CS /DeviceCMYK` при
/// CMYK рецепта = выходному — краска напрямую, как на пластинах; `/CS /DeviceCMYK` при CMYK
/// рецепта ≠ выходному — не родное (группа не в пространстве пластин).
#[test]
fn s129_native_groups_paint_directly() {
    let t = s129();
    let plain = Options::default();
    for group in [(*t.space("II")).clone(), ColorSpace::DeviceCMYK] {
        let mut a = t.converter(&plain, Some(&group));
        let mut b = t.converter(&plain, None);
        assert!(matches!(a.target(), Target::Process(g) if g.is_output()));
        for (name, components) in [("SC", &[0.6f32][..]), ("DC", &[0.6, 0.3][..])] {
            let got = t.paint(&mut a, &t.space(name), components);
            let want = t.paint(&mut b, &t.space(name), components);
            assert_eq!(got, want, "{group:?}: {name}");
        }
    }
    let foreign = t.converter(&pso_options(), Some(&ColorSpace::DeviceCMYK));
    assert!(matches!(foreign.target(), Target::Process(g) if !g.is_output()));
}

/// S1-50 C10 (ISO 32000-2 §11.7.2 (a): Cyan, Magenta, Yellow, Black of Separation and
/// DeviceN are the components of an ICCBased CMYK group): in the ICC PSO group a process
/// name paints as on the plates (two paths to one answer), not through its alternate; Gray,
/// RGB and `/CS /DeviceCMYK` groups — through it. No C10 event: gs paints the component too
/// (S1-50 step 5.0, variant V2).
#[test]
fn c10_process_names_are_icc_cmyk_group_components() {
    let t = s129();
    for (label, options, group) in t.own_groups() {
        let mut a = t.converter(&options, Some(&group));
        let mut b = t.converter(&options, None);
        let mut twin = t.converter(&options, Some(&group));
        for (name, other, components) in
            [("SC", "SZ", &[0.6f32][..]), ("DC", "DZ", &[0.6, 0.3][..])]
        {
            let got = t.paint(&mut a, &t.space(name), components);
            let by_alternate = t.paint(&mut twin, &t.space(other), components);
            if label == "ICC PSO" {
                let plates = t.paint(&mut b, &t.space(name), components);
                assert_eq!(got, plates, "{label}: {name}");
                assert_ne!(got, by_alternate, "{label}: {name}");
            } else {
                assert_eq!(got, by_alternate, "{label}: {name}");
            }
        }
        assert_eq!(a.spent().group_cie, [0, 0], "{label}");
    }
}

fn by_standard(converter: Converter<'_>) -> bool {
    converter
        .finish()
        .warnings
        .iter()
        .any(|w| w.code == crate::BY_STANDARD)
}

/// Р1: the `pdf.by_standard` record only in a CMYK group that is not the output (gs writes the
/// ink into its channel); in Gray and RGB groups (gs also through the alternate) and in a mask,
/// no record. In an
/// ICCBased CMYK group the engine paints the component as gs does (S1-50 C10): no record.
#[test]
fn s129_by_standard_only_in_cmyk_groups() {
    let t = s129();
    for (label, options, group) in t.own_groups() {
        let mut converter = t.converter(&options, Some(&group));
        t.paint(&mut converter, &t.space("SC"), &[0.6]);
        let cmyk = label.contains("CMYK");
        assert_eq!(by_standard(converter), cmyk, "{label}");
    }
    let mut mask = t.converter(&Options::default(), None);
    mask.set_target(Target::MaskGray);
    t.paint(&mut mask, &t.space("SC"), &[0.6]);
    assert!(!by_standard(mask));
}

/// Р1, «Кеш»: один объект пространства (одна запись ресурсов) на странице, в родной и в
/// не родной группе одного конвертера — в каждой цели то же, что у отдельного конвертера
/// с одной этой целью.
#[test]
fn s129_one_space_object_keeps_decision_per_target() {
    let t = s129();
    let cyan = t.space("SC");
    for (options, native, foreign) in [
        (
            Options::default(),
            ColorSpace::DeviceCMYK,
            (*t.space("IP")).clone(),
        ),
        (
            pso_options(),
            (*t.space("II")).clone(),
            ColorSpace::DeviceCMYK,
        ),
    ] {
        let mut shared = t.converter(&options, None);
        let targets: Vec<Option<ColorSpace>> = vec![
            None,
            Some(native.clone()),
            Some(foreign.clone()),
            None,
            Some(foreign.clone()),
            Some(native.clone()),
        ];
        for group in &targets {
            let target = match group {
                Some(space) => Target::Process(shared.group_space(space).unwrap().unwrap()),
                None => Target::Planes,
            };
            shared.set_target(target);
            let got = t.paint(&mut shared, &cyan, &[0.6]);
            let mut alone = t.converter(&options, group.as_ref());
            let want = t.paint(&mut alone, &cyan, &[0.6]);
            assert_eq!(got, want, "{group:?}");
        }
    }
}

/// Значение `/All` тона t в аддитивном канале цели — путь T дополнения: cv(32760 −
/// frac(t)) (замер шага 1 S1-29, `allpath`: 256 из 256 у тонов k/256).
fn all_additive(t: f32) -> u16 {
    crate::quant::cv(crate::quant::FRAC_MAX - crate::quant::frac_t(t))
}

/// Р2: `/All` тона t в группе со своим пространством — процессные каналы как цвет группы
/// «полная краска» (Gray, RGB — 1 − t: при t = 0,25 то же, что цвет группы 0,75; CMYK —
/// t: то же, что `/All` на пластинах), плашки — как `/All` на пластинах (путь T);
/// запасное не действует (запасные CMYK и серый — одно). Тон 114/256 различает путь T и
/// путь K от 1 − t (замер шага 1, `allpath`).
#[test]
fn s129_all_in_own_group_is_group_color() {
    let t = s129();
    let device = |space: ColorSpace| Arc::new(space);
    for (label, options, group) in t.own_groups() {
        let (own, components): (Arc<ColorSpace>, Vec<f32>) = match label {
            "Gray" => (device(ColorSpace::DeviceGray), vec![0.75]),
            "RGB" => (device(ColorSpace::DeviceRGB), vec![0.75; 3]),
            "ICC PSO" => (t.space("IP"), vec![0.25; 4]),
            _ => (device(ColorSpace::DeviceCMYK), vec![0.25; 4]),
        };
        let additive = matches!(label, "Gray" | "RGB");
        let channels = components.len();
        let mut a = t.converter(&options, Some(&group));
        let (all, painted) = t.paint(&mut a, &t.space("AL"), &[0.25]);
        assert_eq!(painted, crate::Painted::Ink, "{label}");
        let (gray_all, _) = t.paint(&mut a, &t.space("AG"), &[0.25]);
        assert_eq!(all, gray_all, "{label}: запасное не действует");
        let mut b = t.converter(&options, Some(&group));
        let (want, _) = t.paint(&mut b, &own, &components);
        assert_eq!(all[..4], want[..4], "{label}: цвет группы");
        for tone in [0.25f32, 114.0 / 256.0] {
            let (all, _) = t.paint(&mut a, &t.space("AL"), &[tone]);
            let mut page = t.converter(&options, None);
            let (on_page, _) = t.paint(&mut page, &t.space("AL"), &[tone]);
            if additive {
                assert!(all[..channels].iter().all(|&v| v == all_additive(tone)));
                assert!(all[channels..4].iter().all(|&v| v == 0), "{label}");
            } else {
                assert_eq!(all[..4], on_page[..4], "{label} {tone}: путь T");
            }
            assert!(t.planes.count() > 4);
            assert_eq!(all[4..], on_page[4..], "{label} {tone}: плашки");
        }
    }
}

/// Р2: `/All` тона t в маске — серый 1 − t (при t = 0,25 то же, что DeviceGray 0,75 в
/// маске; путь T дополнения — замер `allpath`); запасное не действует. Во вложенной
/// группе маски со служебным RGB — цвет группы (1 − t), без плашек; запасное CMYK там без
/// модели (`mask_prepared_described` S1-20) — `R5+`.
#[test]
fn s129_all_in_mask() {
    let t = s129();
    let gray = Arc::new(ColorSpace::DeviceGray);
    let mut mask = t.converter(&Options::default(), None);
    mask.set_target(Target::MaskGray);
    let (want, _) = t.paint(&mut mask, &gray, &[0.75]);
    for name in ["AL", "AG"] {
        let (got, painted) = t.paint(&mut mask, &t.space(name), &[0.25]);
        assert_eq!(painted, crate::Painted::Ink);
        assert_eq!(got, want, "{name}");
        let (got, _) = t.paint(&mut mask, &t.space(name), &[114.0 / 256.0]);
        assert_eq!(got[0], all_additive(114.0 / 256.0), "{name}");
        assert!(got[1..].iter().all(|&v| v == 0), "{name}");
    }
    let mut nested = t.converter(&Options::default(), None);
    nested.set_target(Target::Process(GroupSpace::mask(crate::link::Model::Rgb)));
    let rgb = Arc::new(ColorSpace::DeviceRGB);
    let (want, _) = t.paint(&mut nested, &rgb, &[0.75; 3]);
    let (got, painted) = t.paint(&mut nested, &t.space("AG"), &[0.25]);
    assert_eq!(painted, crate::Painted::Ink);
    assert_eq!(got[..4], want[..4]);
    assert!(got[4..].iter().all(|&v| v == 0), "в маске плашек нет");
    let (_, painted) = t.paint(&mut nested, &t.space("AL"), &[0.25]);
    assert_eq!(painted, crate::Painted::Unready);
}

/// Р2: запасное и функция `/All` готовятся до проверки имени (§8.6.6.4: «valid values
/// shall still be provided»): запасное CalRGB в маске — `R5+`, функция не той
/// размерности — отказ, как на пластинах.
#[test]
fn s129_all_prepares_alternate_first() {
    let t = s129();
    let mut mask = t.converter(&Options::default(), None);
    mask.set_target(Target::MaskGray);
    assert_eq!(
        t.paint(&mut mask, &t.space("AC"), &[0.25]).1,
        crate::Painted::Unready
    );
    for group in [None, Some(ColorSpace::DeviceRGB)] {
        let mut converter = t.converter(&Options::default(), group.as_ref());
        assert_eq!(
            t.paint(&mut converter, &t.space("AB"), &[0.25]).1,
            crate::Painted::Refused,
            "{group:?}"
        );
    }
    let mut rgb = t.converter(&Options::default(), Some(&ColorSpace::DeviceRGB));
    assert_eq!(
        t.paint(&mut rgb, &t.space("AC"), &[0.25]).1,
        crate::Painted::Ink
    );
}

/// 16-битный перевод буфера (бриф S1-30, Р2): [`BufferConvert::convert16`] — та же связь,
/// что у [`BufferConvert::convert`], без ×257 и сведения. На 8-битных значениях, расширенных
/// ×257, сведённый выход 16-битного перевода равен 8-битному переводу — два пути к одному
/// ответу; тождество копирует отсчёты как есть.
#[test]
fn convert16_matches_convert_on_widened() {
    let doc = open(file(b"", "<< >>", &BTreeMap::new()));
    let (_, planes) = run(&doc);
    let mut converter = Converter::new(&doc, &planes, &Options::default()).unwrap();
    let spaces = [
        ColorSpace::DeviceGray,
        ColorSpace::DeviceRGB,
        ColorSpace::DeviceCMYK,
    ];
    let mut state = 0x5130_0c16u64;
    let mut byte = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 40) as u8
    };
    let (mut links, mut identities) = (0, 0);
    for from in &spaces {
        for to in &spaces {
            let a = converter.group_space(from).unwrap().unwrap();
            let b = converter.group_space(to).unwrap().unwrap();
            let link = converter
                .buffer_convert(&a, &b, Intent::RelativeColorimetric)
                .unwrap()
                .unwrap();
            let (n, m) = link.channels();
            let src8: Vec<u8> = (0..n * 256).map(|_| byte()).collect();
            let mut dst8 = vec![0u8; m * 256];
            link.convert(&src8, &mut dst8, &mut Vec::new(), &mut Vec::new())
                .unwrap();
            let src16: Vec<u16> = src8.iter().map(|&v| u16::from(v) * 257).collect();
            let mut dst16 = vec![0u16; m * 256];
            link.convert16(&src16, &mut dst16).unwrap();
            let narrowed: Vec<u8> = dst16.iter().map(|&o| crate::group::narrow(o)).collect();
            assert_eq!(narrowed, dst8, "{from:?} → {to:?}");
            if link.is_identity() {
                identities += 1;
                assert_eq!(dst16, src16, "{from:?}: тождество");
            } else {
                links += 1;
            }
        }
    }
    assert!(
        links > 0 && identities > 0,
        "связей {links}, тождеств {identities}"
    );
}

// --- S1-71, П1, шаг 1: устройство RGB или серого (`design.md` Р1–Р4) ---

/// Рецепт устройства модели `output`: профили набора — sGrey, sRGB, ISOcoated; профиль
/// устройства — `output`.
fn device_options(output: &[u8]) -> Options {
    Options {
        profiles: Arc::new(Profiles::new(
            Arc::from(fixture(testing::SGREY)),
            Arc::from(fixture(testing::SRGB)),
            Arc::from(fixture(testing::ISO)),
            Arc::from(output),
        )),
        ..Options::default()
    }
}

/// Страница S1-71: Separation и DeviceN с процессными именами и их двойники с плашками
/// (одно запасное и одна функция), `/All`, `/None`, DeviceN из одних `None`, NChannel
/// `[/Cyan /Spot]` с `/Process` DeviceCMYK и записью `/Colorants` у `Spot` (М22), его
/// двойник без NChannel, Separation с запасным DeviceCMYK «полный Cyan», ICCBased sRGB.
struct S171 {
    doc: Document,
    spaces: BTreeMap<&'static str, Arc<ColorSpace>>,
}

const S171_NAMES: [&str; 11] = [
    "SC", "SZ", "DC", "DZ", "AL", "NO", "NN", "NC", "NZ", "QC", "IR",
];

fn s171() -> S171 {
    let mut objects = BTreeMap::new();
    objects.insert(
        15,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch 0 0 }",
        ),
    );
    objects.insert(
        16,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ pop pop 0 0 1 0 }",
        ),
    );
    objects.insert(
        17,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
            b"{ pop pop 1 0 0 }",
        ),
    );
    objects.insert(18, stream("/N 3", &fixture(testing::SRGB)));
    let f2 = |c0: &str, c1: &str| {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
    };
    let cyan = f2("0 0 0 0", "0 1 0 0");
    let spot = f2("0 0 0 0", "0 1 0 0");
    let attrs = format!(
        "<< /Subtype /NChannel /Process << /ColorSpace /DeviceCMYK /Components [/Cyan /Magenta \
         /Yellow /Black] >> /Colorants << /Spot [/Separation /Spot /DeviceCMYK {spot}] >> >>"
    );
    let res = format!(
        "<< /ColorSpace << /SC [/Separation /Cyan /DeviceCMYK {cyan}] /SZ [/Separation /SpotZ \
         /DeviceCMYK {cyan}] /DC [/DeviceN [/Cyan /SpotA] /DeviceCMYK 15 0 R] /DZ [/DeviceN \
         [/SpotZ /SpotY] /DeviceCMYK 15 0 R] /AL [/Separation /All /DeviceCMYK {cyan}] /NO \
         [/Separation /None /DeviceRGB {}] /NN [/DeviceN [/None /None] /DeviceRGB 17 0 R] /NC \
         [/DeviceN [/Cyan /Spot] /DeviceCMYK 16 0 R {attrs}] /NZ [/DeviceN [/Cyan /Spot] \
         /DeviceCMYK 16 0 R] /QC [/Separation /SpotQ /DeviceCMYK {}] /IR [/ICCBased 18 0 R] >> \
         >>",
        f2("1 1 1", "1 0 0"),
        f2("0 0 0 0", "1 0 0 0"),
    );
    let content = "/SC cs 0.6 scn 0 0 1 1 re f /SZ cs 0.6 scn 0 0 1 1 re f /DC cs 0.6 0.3 scn \
                   0 0 1 1 re f /DZ cs 0.6 0.3 scn 0 0 1 1 re f /AL cs 0.25 scn 0 0 1 1 re f /NO \
                   cs 1 scn 0 0 1 1 re f /NN cs 1 1 scn 0 0 1 1 re f /NC cs 1 0 scn 0 0 1 1 re f \
                   /NZ cs 1 0 scn 0 0 1 1 re f /QC cs 1 scn 0 0 1 1 re f /IR cs 0.5 0.5 0.5 scn \
                   0 0 1 1 re f";
    let doc = open(file(content.as_bytes(), &res, &objects));
    let (fills, _) = run(&doc);
    assert_eq!(fills.len(), S171_NAMES.len());
    let spaces = S171_NAMES
        .into_iter()
        .zip(fills)
        .map(|(name, fill)| (name, fill.space))
        .collect();
    S171 { doc, spaces }
}

impl S171 {
    fn space(&self, name: &str) -> Arc<ColorSpace> {
        self.spaces[name].clone()
    }

    /// Конвертер устройства без плоскостей плашек (бриф S1-71, шаг 3 п. 3).
    fn converter(&self, options: &Options) -> Converter<'_> {
        Converter::new(&self.doc, &crate::Planes::default(), options).unwrap()
    }

    fn paint(
        converter: &mut Converter<'_>,
        space: &Arc<ColorSpace>,
        components: &[f32],
    ) -> (Vec<u16>, crate::Painted) {
        let mut values = vec![0u16; converter.planes().count()];
        let painted = converter
            .convert(space, components, Intent::RelativeColorimetric, &mut values)
            .unwrap();
        (values, painted)
    }
}

/// Шаг 1 п. 1: группа `/CS /DeviceRGB` на RGB-устройстве и `/DeviceGray` на сером — вид
/// `Output`: тождество при закрытии; на пластинах — прежний вид RGB со связью.
#[test]
fn s171_device_family_group_is_output() {
    let t = s171();
    for (output, space, model) in [
        (
            testing::SRGB,
            ColorSpace::DeviceRGB,
            crate::link::Model::Rgb,
        ),
        (
            testing::SGREY,
            ColorSpace::DeviceGray,
            crate::link::Model::Gray,
        ),
    ] {
        let options = device_options(&fixture(output));
        let mut c = t.converter(&options);
        assert!(c.device_additive());
        let group = c.group_space(&space).unwrap().unwrap();
        assert!(group.is_output() && group.is_device_additive(), "{output}");
        assert_eq!(group.model(), model);
        let device = c.output_space();
        assert!(
            c.buffer_convert(&group, &device, Intent::RelativeColorimetric)
                .unwrap()
                .unwrap()
                .is_identity()
        );
        // ICCBased с профилем, побайтно равным профилю устройства, — тоже вид `Output`.
        if model == crate::link::Model::Rgb {
            let icc = c.group_space(&t.space("IR")).unwrap().unwrap();
            assert!(icc.is_output(), "ICCBased sRGB");
        }
    }
    let mut plates = t.converter(&Options::default());
    assert!(!plates.device_additive());
    let rgb = plates.group_space(&ColorSpace::DeviceRGB).unwrap().unwrap();
    assert!(!rgb.is_output());
}

/// Шаг 1 п. 2 (Р3): на устройстве RGB или серого процессные имена недоступны —
/// Separation и DeviceN с ними рисуются через запасное, как двойники с плашками; на
/// пластинах — по-разному (`/Cyan` — в свою пластину).
#[test]
fn s171_names_go_by_alternate_on_device() {
    let t = s171();
    for output in [testing::SRGB, testing::SGREY] {
        let options = device_options(&fixture(output));
        let mut c = t.converter(&options);
        for (named, twin, comps) in [("SC", "SZ", &[0.6f32][..]), ("DC", "DZ", &[0.6, 0.3][..])] {
            let (a, pa) = S171::paint(&mut c, &t.space(named), comps);
            let (b, _) = S171::paint(&mut c, &t.space(twin), comps);
            assert_eq!(pa, crate::Painted::Ink, "{output} {named}");
            assert_eq!(a, b, "{output} {named}: через запасное");
        }
    }
    let mut plates = t.converter(&Options::default());
    let (a, _) = S171::paint(&mut plates, &t.space("SC"), &[0.6]);
    let (b, _) = S171::paint(&mut plates, &t.space("SZ"), &[0.6]);
    assert_ne!(a, b, "пластины: /Cyan — в свою пластину");
}

/// Шаг 1 п. 2: `All` — дополнение тона во все каналы (§8.6.6.4); `None` и DeviceN из одних
/// `None` ничего не рисуют (§8.6.6.5).
#[test]
fn s171_all_and_none_on_device() {
    let t = s171();
    for (output, channels) in [(testing::SRGB, 3), (testing::SGREY, 1)] {
        let options = device_options(&fixture(output));
        let mut c = t.converter(&options);
        let (all, painted) = S171::paint(&mut c, &t.space("AL"), &[0.25]);
        assert_eq!(painted, crate::Painted::Ink);
        assert!(
            all[..channels].iter().all(|&v| v == all_additive(0.25)),
            "{output}"
        );
        assert_eq!(crate::quant::device_eight(all[0]), 191, "М7");
        for name in ["NO", "NN"] {
            let comps: &[f32] = if name == "NO" { &[1.0] } else { &[1.0, 1.0] };
            let (_, painted) = S171::paint(&mut c, &t.space(name), comps);
            assert_eq!(painted, crate::Painted::Nothing, "{output} {name}");
        }
    }
}

/// Шаг 1 п. 2 (М22): NChannel `[/Cyan /Spot]` с `/Process` DeviceCMYK на RGB-устройстве —
/// по компонентам: тона 1 0 — лист CMYK (1, 0, 0, 0) в устройство, как Separation с
/// запасным DeviceCMYK «полный Cyan»; без NChannel — через запасное (CMYK 0 0 1 0).
#[test]
fn s171_nchannel_by_components_on_device() {
    let t = s171();
    let options = device_options(&fixture(testing::SRGB));
    let mut c = t.converter(&options);
    let (nc, _) = S171::paint(&mut c, &t.space("NC"), &[1.0, 0.0]);
    let (qc, _) = S171::paint(&mut c, &t.space("QC"), &[1.0]);
    let (nz, _) = S171::paint(&mut c, &t.space("NZ"), &[1.0, 0.0]);
    assert_eq!(nc[..3], qc[..3], "по компонентам");
    assert_ne!(nc[..3], nz[..3], "запасное целиком — другое");
}

/// Шаг 1 пп. 3–4: DeviceRGB на RGB-устройстве и DeviceGray на сером — без связи, cv =
/// ⌊v·65535⌋ и при профиле устройства не sRGB; 8 бит буфера устройства — округлением
/// (М5: 255, 127, 64; `≫ 8` дал бы 63). ICCBased с байтами профиля RGB набора при
/// другом профиле устройства — связью.
#[test]
fn s171_device_family_maps_directly() {
    let t = s171();
    let rgb = [1.0f32, 0.5, 0.25];
    let want: Vec<u16> = rgb.iter().map(|&v| crate::quant::unit(v)).collect();
    for output in [fixture(testing::SRGB), WIDE.to_vec()] {
        let options = device_options(&output);
        let mut c = t.converter(&options);
        let (v, _) = S171::paint(&mut c, &Arc::new(ColorSpace::DeviceRGB), &rgb);
        assert_eq!(v[..3], want[..], "DeviceRGB без связи");
        let eight = c.eight();
        let bytes: Vec<u8> = v[..3].iter().map(|&cv| eight(cv)).collect();
        assert_eq!(bytes, [255, 127, 64], "М5");
        let (icc, _) = S171::paint(&mut c, &t.space("IR"), &[0.5; 3]);
        let half = crate::quant::unit(0.5);
        if output[..] == *WIDE {
            assert_ne!(
                icc[..3],
                [half; 3],
                "ICCBased sRGB в другой профиль — связью"
            );
        } else {
            assert_eq!(icc[..3], [half; 3], "ICCBased, равный профилю устройства");
        }
    }
    let options = device_options(&fixture(testing::SGREY));
    let mut c = t.converter(&options);
    let (v, _) = S171::paint(&mut c, &Arc::new(ColorSpace::DeviceGray), &[0.5]);
    assert_eq!(v[0], crate::quant::unit(0.5));
    assert_eq!(c.eight()(v[0]), 127, "М2");
    let plates = t.converter(&Options::default());
    assert_eq!(plates.eight()(16383), 63, "пластины — cv ≫ 8");
}

/// Проверка линейности шейдинга идёт тем же путём, что цвет (`research/26` §6.9): на
/// устройстве RGB с профилем не sRGB DeviceRGB — без связи, значит «линейно всегда»;
/// ICCBased sRGB — связью, значит проверка ICC.
#[test]
fn s171_device_shading_linearity_follows_color() {
    use crate::convert::Linearity;
    let t = s171();
    let options = device_options(WIDE);
    let mut c = t.converter(&options);
    let device = c.shade_space(&ColorSpace::DeviceRGB).expect("DeviceRGB");
    assert_eq!(device.linearity(), Linearity::Always, "DeviceRGB без связи");
    let icc = c.shade_space(&t.space("IR")).expect("ICCBased");
    assert_eq!(icc.linearity(), Linearity::Icc, "ICCBased sRGB — связью");
}

/// S1-50 C9 ([`page_group_composes`]): the decision is by the output of the colour options it
/// is given, so the render and the keep-black correction of `ifpdf-transform` (its target's
/// options) agree. One page whose group `/CS` is an ICCBased CMYK space with the PSO profile
/// composes under the ISOcoated output and does not under the PSO output (its group space is
/// then the output, ISO 32000-2 §11.4.7, Table 145).
#[test]
fn page_group_composes_by_the_output_of_the_options() {
    let mut objects = BTreeMap::new();
    objects.insert(10, stream("/N 4", &fixture(testing::PSO)));
    let doc = open(file(
        b"",
        "<<>> /Group <</S /Transparency /CS [/ICCBased 10 0 R]>>",
        &objects,
    ));
    let page = doc.page(1).unwrap().unwrap();
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let census = interpreter.inks(&page).unwrap();
    let space = census.page_cs.as_deref();
    assert!(matches!(space, Some(ColorSpace::IccBased { .. })));
    let pso_output = Options {
        profiles: Arc::new(Profiles::new(
            Arc::from(fixture(testing::SGREY)),
            Arc::from(fixture(testing::SRGB)),
            Arc::from(fixture(testing::ISO)),
            Arc::from(fixture(testing::PSO)),
        )),
        ..Options::default()
    };
    assert!(page_group_composes(&doc, &page, space, &pso_options()).unwrap());
    assert!(!page_group_composes(&doc, &page, space, &pso_output).unwrap());
}
