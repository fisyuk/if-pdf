//! S1-52 П1а, «Константы» («Принцип» (б)): записанные числа против независимого счёта lcms —
//! `tests/data/s152_consts.txt` — выход `docs/tasks/S1-52/method/s152_consts.py` (lcms 2 через
//! ctypes, плавающая точка, без оптимизации). Пластина движка — путь K от выхода связи
//! (`quant::path_k`); допуск — 2/65535 («Принцип» (б)). Намерения 0–3 и BPC — полем плана,
//! намерение объекта — `ri`; `override_embedded` — профиль `sources` того же N.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::Intent;
use ifpdf_color::quant::{cmyk, path_k};
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, Object};
use ifpdf_transform::{ColorTarget, Limits, Plan, Sources, run};

const TOLERANCE: u16 = 2;
const DE_TOLERANCE: f64 = 0.1;

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
const WIDE: &str = "ifpdf-color/src/group/WideGamutCompat-v4.icc";
const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";

type Row = (Vec<f64>, [u16; 4]);

/// Режим → строки «вход, CMYK 16 бит».
fn constants() -> BTreeMap<String, Vec<Row>> {
    let mut map: BTreeMap<String, Vec<Row>> = BTreeMap::new();
    for line in include_str!("data/s152_consts.txt").lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let numbers = |s: &str| -> Vec<f64> {
            s.split(' ')
                .map(|t| t.parse::<f64>().expect("число"))
                .collect()
        };
        let out = numbers(fields[2]);
        let out = [out[0], out[1], out[2], out[3]].map(|v| v as u16);
        map.entry(fields[0].to_string())
            .or_default()
            .push((numbers(fields[1]), out));
    }
    map
}

fn plan(f: impl FnOnce(&mut ColorTarget)) -> Plan {
    let sources = Sources::new(profile(SGREY), profile(SRGB), profile(P));
    let mut target = ColorTarget::new(profile(P), sources);
    f(&mut target);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// Страница с `/CS0` = `space` (объекты 5… — `rest`) и заливками всех входов.
fn page(
    space: &str,
    set: &dyn Fn(&str) -> String,
    inputs: &[Vec<f64>],
    rest: Vec<Vec<u8>>,
) -> Document {
    let mut content = String::from("/CS0 cs ");
    for input in inputs {
        let numbers: Vec<String> = input.iter().map(|v| v.to_string()).collect();
        content.push_str(&format!("{} 0 0 1 1 re f ", set(&numbers.join(" "))));
    }
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
             /Resources << /ColorSpace << /CS0 {space} >> >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

fn icc(rel: &str, n: u8) -> Vec<u8> {
    let bytes = profile(rel);
    [
        format!("<< /Length {} /N {n} >>\nstream\n", bytes.len()).as_bytes(),
        &bytes[..],
        b"\nendstream",
    ]
    .concat()
}

/// Записанные пластины: операнды последних `count` операторов цвета с четырьмя числами.
fn written(doc: &Document, count: usize) -> Vec<[u16; 4]> {
    let page = doc.page(1).expect("page").expect("page");
    let lines: Vec<[u16; 4]> = operators(doc, OpTarget::Page(&page))
        .expect("operators")
        .iter()
        .filter(|r| matches!(&r.name[..], b"k" | b"K" | b"sc" | b"scn") && r.operands.len() == 4)
        .map(|r| {
            let v: Vec<f32> = r
                .operands
                .iter()
                .map(|o| match o {
                    Object::Int(i) => *i as f32,
                    Object::Real(r) => r.value() as f32,
                    other => panic!("операнд {other:?}"),
                })
                .collect();
            [cmyk(v[0]), cmyk(v[1]), cmyk(v[2]), cmyk(v[3])]
        })
        .collect();
    assert!(lines.len() >= count, "{lines:?}");
    lines[lines.len() - count..].to_vec()
}

/// Перевод всех входов режима `mode` и сравнение с lcms.
fn check(mode: &str, space: &str, set: &dyn Fn(&str) -> String, rest: Vec<Vec<u8>>, plan: &Plan) {
    let table = constants();
    let rows = table
        .get(mode)
        .unwrap_or_else(|| panic!("нет режима {mode}"));
    let inputs: Vec<Vec<f64>> = rows.iter().map(|r| r.0.clone()).collect();
    let mut doc = page(space, set, &inputs, rest);
    run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{mode}: {e:?}"));
    let got = written(&doc, rows.len());
    let mut far = Vec::new();
    for ((input, lcms), plates) in rows.iter().zip(got) {
        let want = lcms.map(path_k);
        let close = want
            .iter()
            .zip(plates)
            .all(|(w, g)| w.abs_diff(g) <= TOLERANCE);
        let de = de00(lab(plates), lab(want));
        if !close && de > DE_TOLERANCE {
            far.push(format!(
                "{input:?}: движок {plates:?}, lcms {want:?}, ΔE00 {de:.3}"
            ));
        }
    }
    assert!(far.is_empty(), "{mode}: {far:#?}");
}

/// Lab D50 пластин через P (Relative, без BPC): мера расстояния «Принципа» (б), не счёт констант.
fn lab(plates: [u16; 4]) -> [f64; 3] {
    thread_local! {
        // Связь строится один раз на поток (константы П1б — десятки тысяч строк).
        static TO_LAB: ifpdf_icc::Transform = {
            let limits = ifpdf_icc::Limits::default();
            let p = ifpdf_icc::Profile::from_bytes(&profile(P), &limits).expect("P");
            let options = ifpdf_icc::Options {
                black_point_compensation: false,
                ..ifpdf_icc::Options::default()
            };
            ifpdf_icc::Transform::new(
                &p,
                ifpdf_icc::Model::Cmyk,
                &ifpdf_icc::Profile::lab_d50(),
                ifpdf_icc::Model::Lab,
                &options,
                &limits,
            )
            .expect("CMYK → Lab")
        };
    }
    let mut out = [0u16; 3];
    TO_LAB.with(|to_lab| to_lab.apply(&plates, &mut out).expect("apply"));
    // Lab 16 бит ICC v4 (ICC.1:2022 §6.3.4.2, таблица 12): L = u·100/65535, a, b = u·255/65535 − 128.
    let [l, a, b] = out.map(f64::from);
    [
        l * 100.0 / 65535.0,
        a * 255.0 / 65535.0 - 128.0,
        b * 255.0 / 65535.0 - 128.0,
    ]
}

/// CIEDE2000 (CIE 142-2001; формулы — Sharma, Wu, Dalal 2005), kL = kC = kH = 1.
fn de00(x: [f64; 3], y: [f64; 3]) -> f64 {
    let [l1, a1, b1] = x;
    let [l2, a2, b2] = y;
    let c_bar = (a1.hypot(b1) + a2.hypot(b2)) / 2.0;
    let g = 0.5 * (1.0 - (c_bar.powi(7) / (c_bar.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = (a1 * (1.0 + g), a2 * (1.0 + g));
    let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
    let hue = |b: f64, a: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            b.atan2(a).to_degrees().rem_euclid(360.0)
        }
    };
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dh = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let d_h = 2.0 * (c1p * c2p).sqrt() * (dh.to_radians() / 2.0).sin();
    let l_bar = (l1 + l2) / 2.0;
    let c_bar_p = (c1p + c2p) / 2.0;
    let h_bar = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (h_bar - 30.0).to_radians().cos()
        + 0.24 * (2.0 * h_bar).to_radians().cos()
        + 0.32 * (3.0 * h_bar + 6.0).to_radians().cos()
        - 0.20 * (4.0 * h_bar - 63.0).to_radians().cos();
    let d_theta = 30.0 * (-((h_bar - 275.0) / 25.0).powi(2)).exp();
    let r_c = 2.0 * (c_bar_p.powi(7) / (c_bar_p.powi(7) + 25f64.powi(7))).sqrt();
    let s_l = 1.0 + 0.015 * (l_bar - 50.0).powi(2) / (20.0 + (l_bar - 50.0).powi(2)).sqrt();
    let s_c = 1.0 + 0.045 * c_bar_p;
    let s_h = 1.0 + 0.015 * c_bar_p * t;
    let r_t = -(2.0 * d_theta).to_radians().sin() * r_c;
    ((dl / s_l).powi(2) + (dc / s_c).powi(2) + (d_h / s_h).powi(2) + r_t * (dc / s_c) * (d_h / s_h))
        .sqrt()
}

#[test]
fn de00_reference_pair() {
    // Пара 1 таблицы проверочных данных Sharma, Wu, Dalal (2005): ΔE00 = 2,0425.
    let de = de00([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485]);
    assert!((de - 2.0425).abs() < 1e-4, "{de}");
}

fn sc(numbers: &str) -> String {
    format!("{numbers} sc")
}

const INTENTS: [Intent; 4] = [
    Intent::Perceptual,
    Intent::RelativeColorimetric,
    Intent::Saturation,
    Intent::AbsoluteColorimetric,
];

#[test]
fn intents_and_bpc_by_plan() {
    let rg = |n: &str| format!("{n} rg");
    for (i, intent) in INTENTS.iter().enumerate() {
        let mode = format!("srgb_i{i}");
        check(
            &mode,
            "/DeviceRGB",
            &rg,
            vec![],
            &plan(|t| t.intent = Some(*intent)),
        );
        if i < 3 {
            let bpc = plan(|t| {
                t.intent = Some(*intent);
                t.bpc = true;
            });
            check(&format!("{mode}_bpc"), "/DeviceRGB", &rg, vec![], &bpc);
        }
    }
}

#[test]
fn intent_of_object_by_ri() {
    let rg = |n: &str| format!("/Perceptual ri {n} rg");
    check("srgb_i0", "/DeviceRGB", &rg, vec![], &plan(|_| {}));
}

#[test]
fn icc_sources_and_override_embedded() {
    // Встроенный профиль ≠ P (Т3) и серое в четыре краски (Т11).
    check(
        "wide_i1",
        "[/ICCBased 5 0 R]",
        &sc,
        vec![icc(WIDE, 3)],
        &plan(|_| {}),
    );
    check(
        "pso_i1",
        "[/ICCBased 5 0 R]",
        &sc,
        vec![icc(PSO, 4)],
        &plan(|_| {}),
    );
    check(
        "sgrey_i1",
        "[/ICCBased 5 0 R]",
        &sc,
        vec![icc(SGREY, 1)],
        &plan(|_| {}),
    );
    // `override_embedded`: профиль `sources` того же N вместо встроенного.
    let over = |t: &mut ColorTarget| {
        t.override_embedded = true;
        t.sources.cmyk = profile(PSO);
    };
    check(
        "srgb_i1",
        "[/ICCBased 5 0 R]",
        &sc,
        vec![icc(WIDE, 3)],
        &plan(over),
    );
    check(
        "pso_i1",
        "[/ICCBased 5 0 R]",
        &sc,
        vec![icc(P, 4)],
        &plan(over),
    );
    check(
        "sgrey_i1",
        "[/ICCBased 5 0 R]",
        &sc,
        vec![icc(SGREY, 1)],
        &plan(over),
    );
}

#[test]
fn lab_and_cal_d50() {
    let d50 = "/WhitePoint [0.9642 1 0.8249]";
    check(
        "lab_d50_i1",
        &format!("[/Lab << {d50} >>]"),
        &sc,
        vec![],
        &plan(|_| {}),
    );
    let cal = format!(
        "[/CalRGB << {d50} /Gamma [2.2 2.2 2.2] /Matrix [0.4360 0.2225 0.0139 0.3851 0.7169 \
         0.0971 0.1431 0.0606 0.7141] >>]"
    );
    check("calrgb_d50_i1", &cal, &sc, vec![], &plan(|_| {}));
    let gray = format!("[/CalGray << {d50} /Gamma 2.2 >>]");
    check("calgray_d50_i1", &gray, &sc, vec![], &plan(|_| {}));
}

/// Функция запасного `/CS0` (или записи `/Colorants` `colorant` его атрибутов), разобранная
/// `ifpdf_color::function`, как её читает рендер; после `run` (`converted`) запасное —
/// `/DeviceCMYK`, функция — ссылка на новую.
fn tint_of(
    doc: &Document,
    converted: bool,
    colorant: Option<&[u8]>,
) -> ifpdf_color::function::Function {
    use ifpdf_color::function::{Function, Node, Reader};
    let resolve = |object: &Object| {
        ifpdf_content::edit::resolve(doc, object)
            .expect("resolve")
            .expect("object")
    };
    let page = resolve(&Object::Ref(ifpdf_model::ObjId::new(3, 0)));
    let entry = page
        .as_dict()
        .and_then(|d| d.get(b"Resources"))
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"ColorSpace"))
        .and_then(Object::as_dict)
        .and_then(|c| c.get(b"CS0"))
        .cloned()
        .expect("/CS0");
    let Object::Array(mut items) = resolve(&entry) else {
        panic!("/CS0 не массив");
    };
    if let Some(name) = colorant {
        let entry = resolve(&items[4])
            .as_dict()
            .and_then(|d| d.get(b"Colorants").cloned())
            .map(|c| resolve(&c))
            .and_then(|c| c.as_dict().and_then(|d| d.get(name).cloned()))
            .expect("/Colorants");
        let Object::Array(entry) = resolve(&entry) else {
            panic!("запись не массив");
        };
        items = entry;
    }
    if converted {
        assert_eq!(items[2].as_name(), Some(&b"DeviceCMYK"[..]), "{items:?}");
        assert!(matches!(items[3], Object::Ref(_)), "{items:?}");
    }
    let limits = ifpdf_color::Limits::default();
    let mut work = ifpdf_model::filter::Work::new(limits.decoded);
    Function::parse(
        &mut Reader {
            doc,
            limits: &limits,
            work: &mut work,
            reading: ifpdf_color::Reading::Gs,
        },
        Node::Object(items[3].clone()),
    )
    .expect("parse")
    .expect("function")
}

/// Уровни чтения рендера путём C: `path_c(u)` по всем 65 536 входам, без повторов.
fn reading_levels() -> Vec<u16> {
    let mut levels: Vec<u16> = (0..=65535u16).map(ifpdf_color::quant::path_c).collect();
    levels.sort_unstable();
    levels.dedup();
    levels
}

/// Ближайший к пластине `cv` уровень пути C (ничья — меньший).
fn nearest_reading(levels: &[u16], cv: u16) -> u16 {
    let at = levels.partition_point(|level| *level < cv);
    let up = levels.get(at).copied();
    let down = at.checked_sub(1).and_then(|i| levels.get(i)).copied();
    match (down, up) {
        (Some(d), Some(u)) if cv.abs_diff(d) <= u.abs_diff(cv) => d,
        (_, Some(u)) => u,
        (Some(d), None) => d,
        (None, None) => 0,
    }
}

fn eval(function: &ifpdf_color::function::Function, input: &[f64], outputs: usize) -> Vec<f32> {
    let x: Vec<f32> = input.iter().map(|v| *v as f32).collect();
    let mut out = vec![0f32; outputs];
    function
        .eval(&x, &mut out, ifpdf_color::Reading::Gs)
        .expect("eval");
    out
}

/// Сводка по случаю для `measurements.md`.
#[derive(Default)]
struct Stats {
    nodes: usize,
    mids: usize,
    /// Наибольшее отличие пластины середины от прямого перевода (порог 128).
    mid_worst: u16,
    /// Середины выше порога 128 (допустимы только на потолке).
    mid_over: usize,
    /// ΔE00 середин против lcms: наибольшее, число > 0,5 и наибольшее ΔE00 прямого перевода
    /// против lcms в этих точках.
    mid_de: f64,
    mid_de_over: usize,
    mid_de_direct: f64,
    /// ΔE00 прямого перевода против lcms в узлах (свойство связи П1а, опора).
    node_de_direct: f64,
}

/// Константы П1б («Принцип» (б), бриф П1б, «Проверки»; критерий — решение координатора
/// 2026-12-06, `stop.md` S1-52): запасное Separation или DeviceN `space` переведено; новая
/// функция в узлах (`p1b_<case>[_m<m>]_node`) — ±1 уровень пути C от ближайшего уровня к
/// прямому переводу движка того же цвета (П1а: `alternate … sc`, пластины записанных чисел,
/// как рендер); в серединах ячеек (`_mid`) — ≤ 128 на пластину от прямого перевода (порог
/// ряда m), выше — только на потолке с `transform.sampled`; ΔE00 против lcms — в сводке
/// (опора, не ворота). m — выбранное движком (`Report::functions`).
fn tint_constants(
    case: &str,
    space: &str,
    alternate: &str,
    inputs: usize,
    rest: Vec<Vec<u8>>,
    plan: &Plan,
) -> Vec<String> {
    tint_constants_at(case, space, None, alternate, inputs, rest, plan)
}

/// [`tint_constants`] для функции записи `/Colorants` `colorant` (вход — тон краски записи).
fn tint_constants_at(
    case: &str,
    space: &str,
    colorant: Option<&[u8]>,
    alternate: &str,
    inputs: usize,
    rest: Vec<Vec<u8>>,
    plan: &Plan,
) -> Vec<String> {
    let sc = |n: &str| format!("{n} sc");
    let first = vec![vec![1.0; inputs]];
    let mut doc = page(space, &sc, &first, rest.clone());
    let old = tint_of(&doc, false, colorant);
    let outputs = old.outputs();
    let report = run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{case}: {e}"));
    let ms: Vec<u32> = report.functions.keys().copied().collect();
    assert_eq!(ms.len(), 1, "{case}: {report}");
    let ceiling = report.functions_ceiling > 0;
    assert_eq!(
        ceiling,
        report
            .warnings
            .iter()
            .any(|w| w.code == "transform.sampled"),
        "{case}: {report}"
    );
    if colorant.is_some() {
        assert_eq!(report.colorants, 1, "{case}: {report}");
    }
    let mode = if inputs == 1 {
        format!("p1b_{case}")
    } else {
        format!("p1b_{case}_m{}", ms[0])
    };
    let function = tint_of(&doc, true, colorant);
    let table = constants();
    let levels = reading_levels();
    let rows: Vec<(&str, &Row)> = ["node", "mid"]
        .into_iter()
        .flat_map(|suffix| {
            table
                .get(&format!("{mode}_{suffix}"))
                .unwrap_or_else(|| panic!("нет режима {mode}_{suffix}"))
                .iter()
                .map(move |row| (suffix, row))
        })
        .collect();
    // Прямой перевод движка: цвет прежней функции в запасном — оператором `sc` (П1а).
    let lab_alternate = alternate.starts_with("[/Lab");
    let colors: Vec<Vec<f64>> = rows
        .iter()
        .map(|(_, (input, _))| {
            // Вход связи — 16 бит u = ⌊c·65535⌋ (`quant::unit`); операнд — середина его
            // промежутка (u + ½)/65535, чтобы чтение числа из потока (десятичная запись) дало
            // тот же u, что выход функции у выборки: на границе промежутка (c = 0,4 —
            // u = 26 214 ровно) запись f32 читается в соседний u (замер, `measurements.md`).
            // Lab — кратчайшей записью f32.
            eval(&old, input, outputs)
                .into_iter()
                .map(|v| {
                    if lab_alternate {
                        v.to_string().parse::<f64>().expect("число")
                    } else {
                        let u = ifpdf_color::quant::unit(v);
                        if u == 65535 {
                            1.0
                        } else {
                            (f64::from(u) + 0.5) / 65535.0
                        }
                    }
                })
                .collect()
        })
        .collect();
    let mut direct_doc = page(alternate, &sc, &colors, rest);
    run(&mut direct_doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{case}: {e}"));
    let direct = written(&direct_doc, colors.len());
    let level = |v: u16| levels.partition_point(|l| *l < v);
    let mut far = Vec::new();
    let mut stats = Stats::default();
    for ((suffix, (input, lcms)), cv) in rows.iter().zip(direct) {
        let plates = reading(&eval(&function, input, 4));
        let want = lcms.map(path_k);
        if *suffix == "node" {
            stats.nodes += 1;
            stats.node_de_direct = stats.node_de_direct.max(de00(lab(cv), lab(want)));
            let best = cv.map(|c| nearest_reading(&levels, c));
            if best
                .iter()
                .zip(plates)
                .any(|(b, g)| level(*b).abs_diff(level(g)) > 1)
            {
                far.push(format!(
                    "node {input:?}: движок {plates:?}, прямой {cv:?}, лучшее {best:?}"
                ));
            }
        } else {
            stats.mids += 1;
            let worst = plates
                .iter()
                .zip(cv)
                .map(|(g, c)| g.abs_diff(c))
                .max()
                .unwrap_or(0);
            stats.mid_worst = stats.mid_worst.max(worst);
            if worst > 128 {
                stats.mid_over += 1;
                if !ceiling {
                    far.push(format!(
                        "mid {input:?}: движок {plates:?}, прямой {cv:?}, отличие {worst}"
                    ));
                }
            }
            let de = de00(lab(plates), lab(want));
            stats.mid_de = stats.mid_de.max(de);
            if de > 0.5 {
                stats.mid_de_over += 1;
                stats.mid_de_direct = stats.mid_de_direct.max(de00(lab(cv), lab(want)));
            }
        }
    }
    eprintln!(
        "{mode}: m {ms:?}, потолок {ceiling}, узлов {}, середин {}; середины: наибольшее отличие \
         от прямого {} (> 128: {}), ΔE00 против lcms наибольшее {:.3}, > 0,5: {} (прямой против \
         lcms в них до {:.3}); узлы: прямой против lcms до ΔE00 {:.3}; вне допуска {}",
        stats.nodes,
        stats.mids,
        stats.mid_worst,
        stats.mid_over,
        stats.mid_de,
        stats.mid_de_over,
        stats.mid_de_direct,
        stats.node_de_direct,
        far.len()
    );
    far.into_iter().map(|f| format!("{mode} {f}")).collect()
}

/// Пластины чтения рендера компонент DeviceCMYK: путь C.
fn reading(out: &[f32]) -> [u16; 4] {
    [0, 1, 2, 3].map(|i| ifpdf_color::quant::path_c(ifpdf_color::quant::unit(out[i])))
}

const DEVN2: &[u8] =
    b"{ 2 copy add 2 div 1 exch sub 3 1 roll 2 div 1 exch sub exch 1 exch sub 3 1 roll exch }";
const DEVN3: &[u8] = b"{ 1 index mul 1 exch sub 3 1 roll 1 index 1 add mul 2 div 1 exch sub \
    exch 1 exch sub 3 1 roll exch }";

#[test]
fn p1b_tint_functions() {
    let plan = plan(|_| {});
    let mut far = Vec::new();
    let srgb_fn = "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0.5 1] /N 1 >>";
    far.extend(tint_constants(
        "sep_srgb",
        &format!("[/Separation /Spot /DeviceRGB {srgb_fn}]"),
        "/DeviceRGB",
        1,
        vec![],
        &plan,
    ));
    far.extend(tint_constants(
        "sep_lab",
        "[/Separation /Spot [/Lab << /WhitePoint [0.9642 1 0.8249] >>] << /FunctionType 2 \
         /Domain [0 1] /C0 [100 0 0] /C1 [50 60 30] /N 1 >>]",
        "[/Lab << /WhitePoint [0.9642 1 0.8249] >>]",
        1,
        vec![],
        &plan,
    ));
    far.extend(tint_constants(
        "sep_wide",
        &format!("[/Separation /Spot [/ICCBased 5 0 R] {srgb_fn}]"),
        "[/ICCBased 5 0 R]",
        1,
        vec![icc(WIDE, 3)],
        &plan,
    ));
    far.extend(tint_constants(
        "sep_dgrey",
        "[/Separation /Spot /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.2] \
         /N 1 >>] /DefaultGray [/ICCBased 5 0 R]",
        "/DeviceGray /DefaultGray [/ICCBased 5 0 R]",
        1,
        vec![icc(SGREY, 1)],
        &plan,
    ));
    far.extend(tint_constants(
        "devn2",
        "[/DeviceN [/A /B] /DeviceRGB 5 0 R]",
        "/DeviceRGB",
        2,
        vec![stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
            DEVN2,
        )],
        &plan,
    ));
    far.extend(tint_constants(
        "devn3",
        "[/DeviceN [/A /B /C] /DeviceRGB 5 0 R]",
        "/DeviceRGB",
        3,
        vec![stream(
            "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
            DEVN3,
        )],
        &plan,
    ));
    // Запись `/Colorants` NChannel (бриф П1б, п. 4: каждая как Separation); своё запасное
    // DeviceCMYK — не трогается.
    far.extend(tint_constants_at(
        "col_srgb",
        "[/DeviceN [/Spot] /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [0 0 0 1] /N 1 >> << /Subtype /NChannel /Colorants << /Spot [/Separation /Spot \
         /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0.8 0.2 0.1] /N 1 >>] \
         >> >>]",
        Some(b"Spot"),
        "/DeviceRGB",
        1,
        vec![],
        &plan,
    ));
    assert!(far.is_empty(), "{far:#?}");
}

/// Запасное DeviceRGB под `/DefaultRGB` (§8.6.5.6; бриф П1б, п. 5): те же константы, что у
/// запасного `[/ICCBased]` того же профиля (`sep_wide` в [`p1b_tint_functions`]) — откат 6.
#[test]
fn p1b_tint_default_rgb() {
    let plan = plan(|_| {});
    let srgb_fn = "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0.5 1] /N 1 >>";
    let far = tint_constants(
        "sep_wide",
        &format!("[/Separation /Spot /DeviceRGB {srgb_fn}] /DefaultRGB [/ICCBased 5 0 R]"),
        "/DeviceRGB /DefaultRGB [/ICCBased 5 0 R]",
        1,
        vec![icc(WIDE, 3)],
        &plan,
    );
    assert!(far.is_empty(), "{far:#?}");
}
