//! S1-72 П1: перевод в серый и RGB — равенство в группе цели (`design.md`, (а′)), запись
//! потока, невмешательство, тождество ICC = P, начальный цвет, `/Default*`, наложение, P,
//! отказы П1а.
use std::sync::Arc;

use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, Object, SaveOptions};
use ifpdf_transform::{
    BlackPaint, ColorTarget, Limits, Model, Overprint, Plan, Sources, code, run,
};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
const ISO: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const WIDE: &str = "ifpdf-color/src/group/WideGamutCompat-v4.icc";
const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";

/// План модели `model` с P по умолчанию (sGrey-v4, sRGB) и `sources` репозитория.
fn plan(model: Model, f: impl FnOnce(&mut ColorTarget)) -> Plan {
    let sources = Sources::new(profile(SGREY), profile(SRGB), profile(ISO));
    let p = match model {
        Model::Gray => profile(SGREY),
        Model::Rgb => profile(SRGB),
        _ => profile(ISO),
    };
    let mut target = ColorTarget::new(p, sources);
    target.model = model;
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

fn icc(rel: &str, n: u8) -> Vec<u8> {
    let bytes = profile(rel);
    [
        format!("<< /Length {} /N {n} >>\nstream\n", bytes.len()).as_bytes(),
        &bytes[..],
        b"\nendstream",
    ]
    .concat()
}

/// Документ: 1 — каталог, 2 — страницы, 3 — страница с группой `/CS` модели и ресурсами
/// `resources`, 4 — содержимое, 5 — неиспользуемая форма с группой (включает компоновщик
/// рендера: группа страницы действует только с ним), далее `rest` (6…).
fn doc(model: Model, resources: &str, content: &str, rest: Vec<Vec<u8>>) -> Document {
    let space = match model {
        Model::Gray => "/DeviceGray",
        _ => "/DeviceRGB",
    };
    let resources = if resources.contains("/XObject << ") {
        resources.replacen("/XObject << ", "/XObject << /TG 5 0 R ", 1)
    } else {
        format!("/XObject << /TG 5 0 R >> {resources}")
    };
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
             /Group << /S /Transparency /CS {space} >> \
             /Resources << {resources} >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency >>",
            b"",
        ),
    ];
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn show(object: &Object) -> String {
    match object {
        Object::Int(i) => i.to_string(),
        Object::Real(r) => format!("{}", r.value()),
        Object::Name(n) => format!("/{}", String::from_utf8_lossy(n.as_bytes())),
        other => format!("{other:?}"),
    }
}

fn ops(doc: &Document) -> Vec<String> {
    let page = doc.page(1).expect("page").expect("page");
    operators(doc, OpTarget::Page(&page))
        .expect("operators")
        .iter()
        .map(|r| {
            let mut parts: Vec<String> = r.operands.iter().map(show).collect();
            parts.push(String::from_utf8_lossy(&r.name).into_owned());
            parts.join(" ")
        })
        .collect()
}

/// Пластины выхода O страницы 1: `Profiles` п. 6 (слот модели — P, выход O).
fn plates(doc: &Document, plan: &Plan, bits: ifpdf_render::Bits) -> Vec<Vec<u16>> {
    let target = plan.colors.as_ref().expect("colors");
    let s = &target.sources;
    let o: Arc<[u8]> = [&s.cmyk[..], &[0u8][..]].concat().into();
    let (gray, rgb) = match target.model {
        Model::Gray => (target.destination.clone(), s.rgb.clone()),
        _ => (s.gray.clone(), target.destination.clone()),
    };
    let mut options = ifpdf_render::Options::new(72);
    options.bits = bits;
    options.bpc = target.bpc;
    options.profiles = ifpdf_render::Profiles::new(gray, rgb, s.cmyk.clone(), o);
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            ifpdf_render::Samples::U8(s) => s.iter().map(|v| u16::from(*v)).collect(),
            ifpdf_render::Samples::U16(s) => s.clone(),
        })
        .collect()
}

/// Наибольшее расхождение пластин исходника и перевода на 8 и 16 битах.
fn worst(make: &dyn Fn() -> Document, plan: &Plan) -> (u16, u16) {
    let mut out = (0, 0);
    for bits in [ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen] {
        let source = make();
        let mut converted = make();
        run(&mut converted, plan, &Limits::default()).expect("run");
        let a = plates(&source, plan, bits);
        let b = plates(&converted, plan, bits);
        assert_eq!(a.len(), b.len());
        let w = a
            .iter()
            .zip(&b)
            .flat_map(|(x, y)| x.iter().zip(y).map(|(u, v)| u.abs_diff(*v)))
            .max()
            .unwrap_or(0);
        if bits == ifpdf_render::Bits::Eight {
            out.0 = w;
        } else {
            out.1 = w;
        }
    }
    out
}

/// Виды п. 2 одной страницей: операторы, `cs` Device, ресурсы ICC, Cal, Lab, CalCMYK.
fn kinds(model: Model) -> Document {
    let content = "0.2 0.6 0.9 rg 0 0 1 1 re f 0.1 0.2 0.3 0.4 k 1 0 1 1 re f \
        0.5 g 2 0 1 1 re f 0.3 0.4 0.5 RG 0 0 m 10 10 l S 0 0 0 1 K 10 0 m 0 10 l S \
        /DeviceRGB cs 3 0 1 1 re f 0.1 0.9 0.4 sc 4 0 1 1 re f \
        /DeviceCMYK cs 5 0 1 1 re f 0.6 0.1 0 0.2 sc 6 0 1 1 re f \
        /I3 cs 7 0 1 1 re f 0.2 0.6 0.9 sc 8 0 1 1 re f \
        /I4 cs 0 1 1 1 re f 0.1 0.2 0.3 0.4 sc 1 1 1 1 re f \
        /CC cs 2 1 1 1 re f 0.1 0.2 0.3 0.4 sc 3 1 1 1 re f \
        /CG cs 0.5 sc 4 1 1 1 re f /CR cs 0.2 0.6 0.9 sc 5 1 1 1 re f \
        /L cs 50 20 -30 sc 6 1 1 1 re f /I1 cs 0.3 sc 7 1 1 1 re f";
    let wp = "/WhitePoint [0.9642 1 0.8249]";
    let resources = format!(
        "/ColorSpace << /I3 [/ICCBased 6 0 R] /I4 [/ICCBased 7 0 R] /I1 [/ICCBased 8 0 R] \
         /CC [/CalCMYK << {wp} >>] /CG [/CalGray << {wp} /Gamma 2.2 >>] \
         /CR [/CalRGB << {wp} /Gamma [2.2 2.2 2.2] >>] /L [/Lab << {wp} >>] >>"
    );
    doc(
        model,
        &resources,
        content,
        vec![icc(WIDE, 3), icc(PSO, 4), icc(SGREY, 1)],
    )
}

/// Записи `/ColorSpace` страницы 1 строками «имя значение».
fn spaces(doc: &Document) -> Vec<String> {
    let page = doc.page(1).expect("page").expect("page");
    page.resources()
        .entries(ifpdf_model::Category::ColorSpace)
        .expect("entries")
        .value
        .iter()
        .map(|(k, v)| {
            let value = v.object().map_or_else(|| "?".to_string(), show);
            format!("{} {value}", String::from_utf8_lossy(k.as_bytes()))
        })
        .collect()
}

/// «Осталось не <модель>» в потоке страницы (`design.md`, (в)) и число операндов
/// `sc`/`SC` по текущему пространству (§8.6.8): операторы чужой модели, `cs`-операнд и
/// значение ресурса — только пространство модели (у RGB ещё DeviceGray).
fn only_model(name: &str, doc: &Document, model: Model, form: Option<u32>) {
    let resources = match form {
        Some(_) => form_spaces(doc),
        None => spaces(doc),
    };
    let n = |space: &str| match space {
        "/DeviceGray" => Some(1),
        "/DeviceRGB" => Some(3),
        "/DeviceCMYK" => Some(4),
        _ => None,
    };
    let allowed = |space: &str| match model {
        Model::Gray => space == "/DeviceGray",
        _ => space == "/DeviceRGB" || space == "/DeviceGray",
    };
    let (mut fill, mut stroke) = (Some(1), Some(1));
    let lines = match form {
        Some(num) => operators(doc, OpTarget::Stream(ifpdf_model::ObjId { num, r#gen: 0 }))
            .expect("operators")
            .iter()
            .map(|r| {
                let mut parts: Vec<String> = r.operands.iter().map(show).collect();
                parts.push(String::from_utf8_lossy(&r.name).into_owned());
                parts.join(" ")
            })
            .collect(),
        None => ops(doc),
    };
    for line in lines {
        let parts: Vec<&str> = line.split(' ').collect();
        let (op, operands) = parts.split_last().expect("op");
        let forbidden: &[&str] = match model {
            Model::Gray => &["rg", "RG", "k", "K"],
            _ => &["k", "K"],
        };
        assert!(!forbidden.contains(op), "{name}: {line}");
        match *op {
            "cs" | "CS" => {
                let operand = operands.first().copied().unwrap_or("");
                let space = match n(operand) {
                    Some(_) => operand.to_string(),
                    None => resources
                        .iter()
                        .find_map(|r| r.strip_prefix(&format!("{} ", &operand[1..])))
                        .unwrap_or("?")
                        .to_string(),
                };
                assert!(allowed(&space), "{name}: {line} → {space}");
                if *op == "cs" {
                    fill = n(&space);
                } else {
                    stroke = n(&space);
                }
            }
            "sc" | "scn" => assert_eq!(Some(operands.len()), fill, "{name}: {line}"),
            "SC" | "SCN" => assert_eq!(Some(operands.len()), stroke, "{name}: {line}"),
            _ => {}
        }
    }
}

/// `/Default*` всех трёх моделей в полной области — в ресурсах формы (у страницы они
/// переписали бы `/CS` её группы: группа ≠ цели — отказ П1а): всё переводится, записи
/// сняты.
fn defaults(model: Model) -> Document {
    let wp = "/WhitePoint [0.9642 1 0.8249]";
    let content = "0.5 g 0 0 1 1 re f 0.2 0.6 0.9 rg 1 0 1 1 re f 0.1 0.2 0.3 0.4 k 2 0 1 1 re f \
        /DeviceGray cs 3 0 1 1 re f 0.3 sc 4 0 1 1 re f /DeviceRGB cs 5 0 1 1 re f \
        0.1 0.9 0.4 sc 6 0 1 1 re f /DeviceCMYK cs 7 0 1 1 re f 0.6 0.1 0 0.2 sc 8 0 1 1 re f";
    let form = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /ColorSpace << \
             /DefaultGray [/CalGray << {wp} /Gamma 1.8 >>] /DefaultRGB [/ICCBased 7 0 R] \
             /DefaultCMYK [/ICCBased 8 0 R] >> >>"
        ),
        content.as_bytes(),
    );
    doc(
        model,
        "/XObject << /Fm 6 0 R >>",
        "/Fm Do",
        vec![form, icc(WIDE, 3), icc(PSO, 4)],
    )
}

/// Записи `/ColorSpace` формы 6 0 R строками «имя значение».
fn form_spaces(doc: &Document) -> Vec<String> {
    let parsed = doc
        .get(ifpdf_model::ObjId { num: 6, r#gen: 0 })
        .expect("get")
        .expect("form");
    let ifpdf_model::Body::Stream(form) = &parsed.body else {
        panic!("form");
    };
    let resources = form
        .dict
        .get(b"Resources")
        .and_then(Object::as_dict)
        .expect("resources");
    let Some(spaces) = resources.get(b"ColorSpace").and_then(Object::as_dict) else {
        return Vec::new();
    };
    spaces
        .iter()
        .map(|(k, v)| format!("{} {}", String::from_utf8_lossy(k.as_bytes()), show(v)))
        .collect()
}

/// (а′) Равенство в группе цели, 8 и 16 бит, ±1; поток — только модель цели; начальный
/// цвет (рисунок до `sc` после `/DeviceCMYK cs`, после ресурса ICC N = 4 и ICC = P).
/// P = WideGamut при `Rgb` (ревью диффа П1, 4): `/I3` и `/DefaultRGB` формы — ICC = P.
#[test]
fn equal_in_target_group() {
    for (model, p) in [(Model::Gray, SGREY), (Model::Rgb, SRGB), (Model::Rgb, WIDE)] {
        let plan = plan(model, |t| t.destination = profile(p));
        for (name, make) in [
            ("kinds", &kinds as &dyn Fn(Model) -> Document),
            ("defaults", &defaults),
        ] {
            let name = format!("{model:?} {p} {name}");
            let (eight, sixteen) = worst(&|| make(model), &plan);
            assert!(eight <= 1 && sixteen <= 1, "{name}: {eight} {sixteen}");
            let mut converted = make(model);
            run(&mut converted, &plan, &Limits::default()).expect("run");
            only_model(&name, &converted, model, None);
        }
        let mut converted = defaults(model);
        let report = run(&mut converted, &plan, &Limits::default()).expect("run");
        // `/DefaultRGB` = P: DeviceRGB под ней не переводится (тождество) — запись не
        // снимается (п. 8: только при всех переведённых использованиях области).
        let kept: Vec<String> = form_spaces(&converted);
        let want_kept = usize::from(p == WIDE);
        assert_eq!(report.defaults_removed, 3 - want_kept, "{model:?} {p}");
        assert_eq!(kept.len(), want_kept, "{model:?} {p}: {kept:?}");
        assert!(
            kept.iter().all(|k| k.starts_with("DefaultRGB ")),
            "{model:?} {p}: {kept:?}"
        );
        only_model("defaults form", &converted, model, Some(6));
    }
}

/// Невмешательство: `Gray` — DeviceGray без `/DefaultGray`; `Rgb` — DeviceRGB без
/// `/DefaultRGB` и DeviceGray без `/DefaultGray` — байт в байт.
#[test]
fn untouched_without_defaults() {
    let gray = "0.5 g 0 0 1 1 re f /DeviceGray cs 0.3 sc 1 0 1 1 re f 0.2 G 0 0 m 5 5 l S";
    let rgb = "0.2 0.6 0.9 rg 0 0 1 1 re f /DeviceRGB CS 0.1 0.2 0.3 SC 0 0 m 5 5 l S \
        0.5 g 1 0 1 1 re f /DeviceGray cs 0.3 sc 2 0 1 1 re f";
    for (model, content) in [(Model::Gray, gray), (Model::Rgb, rgb)] {
        let mut d = doc(model, "", content, vec![]);
        let before = saved(&d);
        run(&mut d, &plan(model, |_| {}), &Limits::default()).expect("run");
        assert_eq!(saved(&d), before, "{model:?}");
    }
}

/// Р3: ICCBased = P → Device-пространство цели, числа те же; при `override_embedded` —
/// если `sources` модели = P. Пластины (8 и 16 бит, ±1) — и рисунок до `sc` после `/P cs`
/// (начальный цвет); P = WideGamut при `Rgb` (ревью диффа П1, 3 и 4).
#[test]
fn icc_equal_to_destination_is_identity() {
    for (model, rel, n, numbers) in [
        (Model::Gray, SGREY, 1, "0.3"),
        (Model::Rgb, SRGB, 3, "0.2 0.6 0.9"),
        (Model::Rgb, WIDE, 3, "0.2 0.6 0.9"),
    ] {
        for over in [false, true] {
            let content = format!("/P cs 0 0 1 1 re f {numbers} sc 1 0 1 1 re f");
            let make = || {
                doc(
                    model,
                    "/ColorSpace << /P [/ICCBased 6 0 R] >>",
                    &content,
                    vec![icc(rel, n)],
                )
            };
            let plan = plan(model, |t| {
                t.destination = profile(rel);
                t.override_embedded = over;
                if over {
                    match model {
                        Model::Gray => t.sources.gray = profile(rel),
                        _ => t.sources.rgb = profile(rel),
                    }
                }
            });
            let (eight, sixteen) = worst(&make, &plan);
            assert!(
                eight <= 1 && sixteen <= 1,
                "{model:?} {rel} {over}: {eight} {sixteen}"
            );
            let mut d = make();
            run(&mut d, &plan, &Limits::default()).expect("run");
            let device = if model == Model::Gray {
                "/DeviceGray"
            } else {
                "/DeviceRGB"
            };
            assert_eq!(
                spaces(&d),
                vec![format!("P {device}")],
                "{model:?} {rel} {over}"
            );
            let lines = ops(&d);
            assert!(
                lines.contains(&format!("{numbers} sc")),
                "{model:?} {rel} {over}: {lines:?}"
            );
        }
    }
}

/// Р4: `/DefaultGray` ≠ P при `Gray`, `/DefaultRGB` ≠ P при `Rgb` в неполной области (часть
/// Device-использований — в мягкой маске) — `transform.context`.
#[test]
fn own_default_in_partly_converted_area() {
    let wp = "/WhitePoint [0.9642 1 0.8249]";
    for (model, default, set) in [
        (
            Model::Gray,
            format!("/DefaultGray [/CalGray << {wp} /Gamma 1.8 >>]"),
            "0.5 g",
        ),
        (
            Model::Rgb,
            "/DefaultRGB [/ICCBased 10 0 R]".to_string(),
            "0.2 0.6 0.9 rg",
        ),
    ] {
        // Область — общий косвенный словарь ресурсов 7 0 R формы 8 0 R и группы мягкой
        // маски 9 0 R; у страницы `/Default*` нет (группа страницы — цели).
        let objects = vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources 7 0 R",
                format!("{set} 0 0 5 5 re f").as_bytes(),
            ),
            format!("<< /ColorSpace << {default} >> >>").into_bytes(),
            b"<< >>".to_vec(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources 7 0 R \
                 /Group << /S /Transparency /CS /DeviceGray >>",
                format!("{set} 0 0 1 1 re f").as_bytes(),
            ),
            icc(WIDE, 3),
        ];
        let mut d = doc(
            model,
            "/XObject << /Fm 6 0 R >> /ExtGState << /GS0 << /SMask << /S /Luminosity \
             /G 9 0 R >> >> >>",
            "/GS0 gs /Fm Do",
            objects,
        );
        let error = run(&mut d, &plan(model, |_| {}), &Limits::default()).expect_err("context");
        assert_eq!(error.code, code::CONTEXT, "{model:?}: {error}");
    }
}

/// Р7: `OP`/`op` + `OPM 1` и нуль после перевода — при `Visible` нет ни отказа, ни
/// `transform.opm_zero`, `ExtGState` байт в байт, в потоке нет DeviceN.
#[test]
fn overprint_has_no_t5() {
    for model in [Model::Gray, Model::Rgb] {
        let mut d = doc(
            model,
            "/ExtGState << /GS0 << /OP true /op true /OPM 1 >> >> \
             /ColorSpace << /I1 [/ICCBased 6 0 R] >>",
            "/GS0 gs 0 0 0 rg 0 0 1 1 re f /I1 cs 0 sc 1 0 1 1 re f",
            vec![icc(SGREY, 1)],
        );
        let plan = plan(model, |t| t.overprint = Overprint::Visible);
        let report = run(&mut d, &plan, &Limits::default()).expect("run");
        assert!(
            report.warnings.iter().all(|w| w.code != code::OPM_ZERO),
            "{model:?}"
        );
        let lines = ops(&d);
        assert!(
            lines.iter().any(|l| l.split(' ').any(|t| t == "0")),
            "{model:?}: {lines:?}"
        );
        assert!(!saved(&d).windows(7).any(|w| w == b"DeviceN"), "{model:?}");
        let text = String::from_utf8_lossy(&saved(&d)).into_owned();
        assert!(
            text.contains("/GS0 << /OP true /op true /OPM 1 >>"),
            "{model:?}"
        );
    }
}

fn with_class(rel: &str, class: &[u8; 4]) -> Arc<[u8]> {
    let mut bytes = profile(rel).to_vec();
    bytes[12..16].copy_from_slice(class);
    bytes.into()
}

/// Р1: P чужой модели, класс `link`, LUT `scnr` только с `AToB0Tag` —
/// `transform.destination`; матричный `mntr` и его копия с классом `scnr`, `spac` —
/// принимаются.
#[test]
fn destination_profile() {
    let lut: Arc<[u8]> = profile("ifpdf-transform/tests/data/s172_gray_lut_scnr.icc");
    for (model, p, ok) in [
        (Model::Gray, profile(ISO), false),
        (Model::Gray, profile(SRGB), false),
        (Model::Rgb, profile(SGREY), false),
        (Model::Gray, with_class(SGREY, b"link"), false),
        (Model::Gray, lut, false),
        (Model::Gray, profile(SGREY), true),
        (Model::Gray, with_class(SGREY, b"scnr"), true),
        (Model::Gray, with_class(SGREY, b"spac"), true),
        (Model::Rgb, with_class(SRGB, b"scnr"), true),
        (Model::Rgb, with_class(SRGB, b"spac"), true),
    ] {
        let mut d = doc(model, "", "0 0 0 1 k 0 0 1 1 re f", vec![]);
        let plan = plan(model, |t| t.destination = p.clone());
        let result = run(&mut d, &plan, &Limits::default());
        match result {
            Ok(_) => assert!(ok, "{model:?} {:?}", &p[12..20]),
            Err(e) => {
                assert!(!ok, "{model:?} {:?}: {e}", &p[12..20]);
                assert_eq!(e.code, code::DESTINATION, "{e}");
            }
        }
    }
    // Не разбирается `sources.<модель>` при годном P — ошибка называет источник, не P
    // (ревью диффа П1, 7).
    for (model, name) in [(Model::Gray, "sources.gray"), (Model::Rgb, "sources.rgb")] {
        let d = doc(model, "", "0 0 0 1 k 0 0 1 1 re f", vec![]);
        let plan = plan(model, |t| {
            let broken: Arc<[u8]> = vec![0u8; 200].into();
            match model {
                Model::Gray => t.sources.gray = broken,
                _ => t.sources.rgb = broken,
            }
        });
        refused(name, d, &plan, code::DESTINATION, name, None);
    }
}

const XMP_PDFX: &[u8] = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:q='http://www.npes.org/pdfx/ns/id/' q:GTS_PDFXVersion='PDF/X-4'/></rdf:RDF></x:xmpmeta>";

/// `run` отказывает кодом `code` со словом `kind` в тексте и местом со словом `place`;
/// байты сохранения после неудачного `run` прежние (как `refused` в `tests/refusals.rs`);
/// `place` = `None` — отказ плана, без места.
fn refused(
    name: &str,
    mut doc: Document,
    plan: &Plan,
    code: &str,
    kind: &str,
    place: Option<&str>,
) {
    let before = saved(&doc);
    let error = run(&mut doc, plan, &Limits::default()).expect_err(name);
    assert_eq!(error.code, code, "{name}: {error}");
    assert!(error.message.contains(kind), "{name}: {error}");
    match place {
        Some(place) => assert!(
            error.places.iter().any(|p| p.contains(place)),
            "{name}: {error} {:?}",
            error.places
        ),
        None => assert!(error.places.is_empty(), "{name}: {:?}", error.places),
    }
    assert_eq!(saved(&doc), before, "{name}: документ изменён");
}

/// Отказы П1а при `Gray` и `Rgb`: группа с `/CS` ≠ цели, изображение, `Drop` с
/// `/GTS_PDFXVersion` — тот же код, тот же вид и то же место; байты сохранения после
/// неудачного `run` прежние.
#[test]
fn p1a_refusals() {
    for model in [Model::Gray, Model::Rgb] {
        let form = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency /I true /CS /DeviceCMYK >>",
            b"0 0 1 1 re f",
        );
        let image = stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceCMYK",
            &[10, 20, 30, 40],
        );
        refused(
            &format!("{model:?} group"),
            doc(model, "/XObject << /F 6 0 R >>", "/F Do", vec![form]),
            &plan(model, |_| {}),
            code::GROUP_SPACE,
            "group /CS",
            Some("obj 6 0"),
        );
        refused(
            &format!("{model:?} image"),
            doc(model, "/XObject << /Im 6 0 R >>", "/Im Do", vec![image]),
            &plan(model, |_| {}),
            code::IMAGE_ENCODE,
            "image",
            Some("obj 4 0"),
        );
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R /OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (x) /DestOutputProfile 5 0 R >>] /Metadata 6 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R >>".to_vec(),
            stream("", b"0 0 0 1 k 0 0 1 1 re f"),
            icc(ISO, 4),
            stream("/Type /Metadata /Subtype /XML", XMP_PDFX),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        let d = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
        let plan = plan(model, |t| {
            t.output_intent = Some(ifpdf_transform::OutputIntentRule::Drop)
        });
        refused(
            &format!("{model:?} pdfx"),
            d,
            &plan,
            code::CLAIM,
            "PDF/X",
            Some("PDF/X-4 XMP"),
        );
    }
}

/// Отклонение 1: `Plan::black` с `Gray`/`Rgb` — `transform.not_ready` (шаг `BlackPaint` пишет
/// DeviceCMYK); байты прежние (ревью диффа П1, 2).
#[test]
fn black_paint_with_gray_or_rgb_refused() {
    for model in [Model::Gray, Model::Rgb] {
        let mut plan = plan(model, |_| {});
        plan.black = Some(BlackPaint {
            text: true,
            vector: true,
            threshold_l: 90.0,
            threshold_c: 3.0,
            sources: Arc::new(ifpdf_color::Profiles::new(
                profile(SGREY),
                profile(SRGB),
                profile(ISO),
                profile(ISO),
            )),
        });
        let d = doc(
            model,
            "",
            "0 0 0 1 k 0 0 1 1 re f 0 0 0 1 K 0 0 m 5 5 l S",
            vec![],
        );
        refused(
            &format!("{model:?} black"),
            d,
            &plan,
            code::NOT_READY,
            "black paint",
            None,
        );
    }
}
