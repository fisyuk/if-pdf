//! A2 S1-34, Р10: `/DefaultRGB` без gs (бриф S1-34, A2). Свой рендер страницы с
//! `/DefaultRGB` побайтно равен своему рендеру двойника, где пространство по умолчанию
//! записано явно (`/X cs … scn`, `/ColorSpace /X`); там, где gs берёт другое (замер Ш0.6,
//! `docs/tasks/S1-34/measurements.md`), — счёт `Spent::default_gs_differs`,
//! `pdf.by_standard`, а режим gs равен своему рендеру двойника по правилу gs.
//!
//! Пространство по умолчанию — DeviceN на 3 краски с запасным DeviceCMYK и функцией-нулём:
//! чьё пространство взято, видно по пластинам (страница — PA…PC, форма — FA…FC, глиф —
//! GA…GC).

mod common;

use ifpdf_content::Feature;

/// Пространства: 61 — страница, 62 — форма, 63 — глиф; функция 60 — нули.
const OBJS: &str = "60 0 obj\n<< /FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1] \
                    /Length 21 >>\nstream\n{pop pop pop 0 0 0 0}\nendstream\nendobj\n";

fn dn(names: &str) -> String {
    format!("[/DeviceN [{names}] /DeviceCMYK 60 0 R]")
}

/// Страница 100×100 с ресурсами `res` и содержимым `content`; `extra` — объекты с
/// номерами от 10 (тела).
fn page(res: &str, content: &str, extra: &[(u32, String)]) -> Vec<u8> {
    let extra: Vec<(u32, Vec<u8>)> = extra
        .iter()
        .map(|(n, body)| (*n, body.clone().into_bytes()))
        .collect();
    page_bytes(res, content, &extra)
}

/// То же с телами-байтами (профили ICC, JPX).
fn page_bytes(res: &str, content: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    page_with("", res, content, extra)
}

/// То же с ключами `dict` словаря страницы (`/Group`).
fn page_with(dict: &str, res: &str, content: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let base: Vec<(u32, String)> = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << {res} >> \
                 /Contents 4 0 R {dict} >>"
            ),
        ),
        (4, stream("", content.as_bytes())),
        (61, dn("/PA /PB /PC")),
        (62, dn("/FA /FB /FC")),
        (63, dn("/GA /GB /GC")),
        (
            64,
            stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{pop 0 0 0 0}",
            ),
        ),
        (
            65,
            stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{pop pop pop pop 0 0 0 0}",
            ),
        ),
    ];
    let mut objects: Vec<(u32, Vec<u8>)> = base
        .into_iter()
        .map(|(n, body)| (n, body.into_bytes()))
        .collect();
    objects.extend(extra.iter().cloned());
    objects.sort_by_key(|(n, _)| *n);
    let size = 66;
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = vec![None; size];
    for (n, body) in &objects {
        offsets[*n as usize] = Some(out.len());
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    offsets[60] = Some(out.len());
    out.extend_from_slice(OBJS.as_bytes());
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
    for offset in &offsets {
        match offset {
            Some(at) => out.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

fn stream(dict: &str, data: &[u8]) -> String {
    format!(
        "<< {dict} /Length {} >>\nstream\n{}\nendstream",
        data.len(),
        String::from_utf8_lossy(data)
    )
}

/// Ресурсы страницы: `/DefaultRGB` (если `default`) и `/X` — пространство страницы.
fn res(default: bool, more: &str) -> String {
    let d = if default { "/DefaultRGB 61 0 R" } else { "" };
    format!("/ColorSpace << {d} /X 61 0 R >> {more}")
}

struct Out {
    hash: String,
    plates: Vec<Vec<u8>>,
    differs: u64,
    standard: bool,
    features: std::collections::BTreeSet<Feature>,
}

fn render(bytes: &[u8], gs_mode: bool) -> Out {
    let doc = common::open(bytes);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = ifpdf_render::Options::new(72);
    options.gs_mode = gs_mode;
    let rendered = ifpdf_render::render(&doc, &page, &options).expect("свой рендер");
    let standard = rendered.warnings.iter().any(|w| {
        w.code == ifpdf_content::BY_STANDARD && w.text == ifpdf_content::DEFAULT_RGB_BY_STANDARD
    });
    let gsref = common::to_gsref(&rendered.plates);
    let features = ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value
        .inks(&page)
        .unwrap()
        .features;
    Out {
        hash: common::plates_hash(&gsref),
        plates: gsref.plates.iter().map(|p| p.name.clone()).collect(),
        differs: rendered.spent.default_gs_differs,
        standard,
        features,
    }
}

/// Цвет `1 0.5 0.25`: суммы краски 4 : 2 : 1.
const C: &str = "1 0.5 0.25";

/// Место таблицы Р10: страница и двойник; у gs то же пространство.
fn same_as_twin(name: &str, page_bytes: Vec<u8>, twin: Vec<u8>) {
    same_as_twin_on(name, page_bytes, twin, b"PA");
}

fn same_as_twin_on(name: &str, page_bytes: Vec<u8>, twin: Vec<u8>, plate: &[u8]) {
    let own = render(&page_bytes, false);
    let twin = render(&twin, false);
    assert_eq!(
        own.hash, twin.hash,
        "{name}: свой рендер ≠ своему рендеру двойника"
    );
    assert!(
        own.plates.iter().any(|p| p == plate),
        "{name}: нет пластины {} — замены нет",
        String::from_utf8_lossy(plate)
    );
    assert_eq!(own.differs, 0, "{name}: счёт расхождения с gs");
    assert!(!own.standard, "{name}: pdf.by_standard");
    assert!(
        own.features.contains(&Feature::DefaultRgb),
        "{name}: признак"
    );
    assert!(!own.features.contains(&Feature::DefaultSpace), "{name}");
    assert_eq!(render(&page_bytes, true).hash, own.hash, "{name}: режим gs");
}

#[test]
fn page_places_take_page_default() {
    let r = |d| res(d, "");
    // `rg`, `RG`, `cs /DeviceRGB … sc`.
    for (name, content, twin) in [
        (
            "rg",
            format!("{C} rg 10 10 50 50 re f"),
            format!("/X cs {C} scn 10 10 50 50 re f"),
        ),
        (
            "RG",
            format!("8 w {C} RG 10 10 m 90 90 l S"),
            format!("8 w /X CS {C} SCN 10 10 m 90 90 l S"),
        ),
        (
            "cs",
            format!("/DeviceRGB cs {C} sc 10 10 50 50 re f"),
            format!("/X cs {C} scn 10 10 50 50 re f"),
        ),
        (
            "inline",
            "q 50 0 0 50 10 10 cm BI /W 1 /H 1 /BPC 8 /CS /RGB /F /AHx ID FF8040> EI Q".into(),
            "q 50 0 0 50 10 10 cm BI /W 1 /H 1 /BPC 8 /CS /X /F /AHx ID FF8040> EI Q".into(),
        ),
    ] {
        same_as_twin(
            name,
            page(&r(true), &content, &[]),
            page(&r(true), &twin, &[]),
        );
    }
}

#[test]
fn indexed_image_shading_take_page_default() {
    let indexed = |base: &str| format!("/I [/Indexed {base} 1 <000000 FF8040>]");
    same_as_twin(
        "indexed",
        page(
            &res(true, "").replace(">>", &format!("{} >>", indexed("/DeviceRGB"))),
            "/I cs 1 sc 10 10 50 50 re f",
            &[],
        ),
        page(
            &res(true, "").replace(">>", &format!("{} >>", indexed("61 0 R"))),
            "/I cs 1 sc 10 10 50 50 re f",
            &[],
        ),
    );
    let img = |space: &str| -> Vec<(u32, String)> {
        let data = "000000FF8040>";
        vec![(
            10,
            format!(
                "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace {space} /Filter /ASCIIHexDecode /Length {} >>\nstream\n{data}\n\
                 endstream",
                data.len()
            ),
        )]
    };
    same_as_twin(
        "image",
        page(
            &res(true, "/XObject << /Im 10 0 R >>"),
            "q 80 0 0 40 10 10 cm /Im Do Q",
            &img("/DeviceRGB"),
        ),
        page(
            &res(true, "/XObject << /Im 10 0 R >>"),
            "q 80 0 0 40 10 10 cm /Im Do Q",
            &img("61 0 R"),
        ),
    );
    let shading = |space: &str| -> Vec<(u32, String)> {
        vec![
            (
                11,
                format!(
                    "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] /Function \
                     << /FunctionType 2 /Domain [0 1] /C0 [{C}] /C1 [0 0.5 1] /N 1 >> >>"
                ),
            ),
            (12, "<< /PatternType 2 /Shading 11 0 R >>".into()),
        ]
    };
    for (name, content) in [
        ("sh", "/S sh"),
        ("pattern", "/Pattern cs /P scn 10 10 80 80 re f"),
    ] {
        let more = "/Shading << /S 11 0 R >> /Pattern << /P 12 0 R >>";
        same_as_twin(
            name,
            page(&res(true, more), content, &shading("/DeviceRGB")),
            page(&res(true, more), content, &shading("61 0 R")),
        );
    }
}

/// Форма 20 со своими ресурсами `own` (или без `/Resources` при `None`) и содержимым.
fn form(own: Option<&str>, content: &str) -> (u32, String) {
    let res = own.map_or(String::new(), |r| format!("/Resources << {r} >>"));
    (
        20,
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {res}"),
            content.as_bytes(),
        ),
    )
}

#[test]
fn forms_take_own_resources() {
    let more = "/XObject << /F 20 0 R >>";
    let fill = format!("{C} rg 10 10 50 50 re f");
    // Свой `/DefaultRGB` формы — свой (и у gs).
    same_as_twin_on(
        "form-own",
        page(
            &res(true, more),
            "/F Do",
            &[form(Some("/ColorSpace << /DefaultRGB 62 0 R >>"), &fill)],
        ),
        page(
            &res(true, more),
            "/F Do",
            &[form(
                Some("/ColorSpace << /Y 62 0 R >>"),
                &format!("/Y cs {C} scn 10 10 50 50 re f"),
            )],
        ),
        b"FA",
    );
    // Без `/Resources` — словарь вызывающего (страницы).
    same_as_twin(
        "form-nores",
        page(&res(true, more), "/F Do", &[form(None, &fill)]),
        page(
            &res(true, more),
            "/F Do",
            &[form(None, &format!("/X cs {C} scn 10 10 50 50 re f"))],
        ),
    );
}

/// Случай, где gs берёт другое пространство: по стандарту — двойник `own`, режим gs —
/// двойник `gs`; счёт и `pdf.by_standard`.
fn by_standard(name: &str, page_bytes: Vec<u8>, own_twin: Vec<u8>, gs_twin: Vec<u8>) {
    let own = render(&page_bytes, false);
    assert_eq!(
        own.hash,
        render(&own_twin, false).hash,
        "{name}: по стандарту"
    );
    assert!(own.differs > 0, "{name}: нет счёта расхождения с gs");
    assert!(own.standard, "{name}: нет pdf.by_standard");
    let gs = render(&page_bytes, true);
    assert_eq!(gs.hash, render(&gs_twin, false).hash, "{name}: режим gs");
    assert_eq!(gs.differs, 0, "{name}: счёт в режиме gs");
    assert!(!gs.standard, "{name}: pdf.by_standard в режиме gs");
    assert_ne!(own.hash, gs.hash, "{name}: случай не различает");
}

#[test]
fn gs_takes_callers_default() {
    let more = "/XObject << /F 20 0 R >>";
    let fill = format!("{C} rg 10 10 50 50 re f");
    let x = format!("/X cs {C} scn 10 10 50 50 re f");
    // Свои `/Resources` без `/DefaultRGB`: по стандарту — DeviceRGB, gs — страничный.
    // Двойник по стандарту — без `/DefaultRGB`, а краски PA…PC регистрирует `/X cs` в
    // начале: gs и свой рендер регистрируют их при входе в страницу (замер Ш0.9).
    by_standard(
        "form-own-without",
        page(&res(true, more), "/F Do", &[form(Some(""), &fill)]),
        page(&res(false, more), "/X cs /F Do", &[form(Some(""), &fill)]),
        page(&res(true, more), "/F Do", &[form(None, &x)]),
    );
    // Свой `/DefaultRGB /DeviceRGB`: по стандарту — DeviceRGB, gs — страничный.
    by_standard(
        "form-own-device",
        page(
            &res(true, more),
            "/F Do",
            &[form(
                Some("/ColorSpace << /DefaultRGB /DeviceRGB >>"),
                &fill,
            )],
        ),
        page(&res(false, more), "/X cs /F Do", &[form(Some(""), &fill)]),
        page(&res(true, more), "/F Do", &[form(None, &x)]),
    );
}

/// Глиф Type 3 `d0` с цветом в глифе; ресурсы шрифта `font_res`.
fn type3_page(page_res: &str, font_res: &str, glyph: &str) -> Vec<u8> {
    let extra = vec![
        (
            30,
            format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 \
                 0 0 0.001 0 0] /CharProcs << /a 31 0 R >> /Encoding << /Differences [97 /a] \
                 >> /FirstChar 97 /LastChar 97 /Widths [1000] {font_res} >>"
            ),
        ),
        (31, stream("", format!("1000 0 d0 {glyph}").as_bytes())),
    ];
    page(
        &format!("{page_res} /Font << /T 30 0 R >>"),
        "BT /T 50 Tf 10 10 Td (a) Tj ET",
        &extra,
    )
}

#[test]
fn type3_glyph_takes_own_resources() {
    let fill = format!("{C} rg 0 0 1000 1000 re f");
    // Без `/Resources` шрифта — ресурсы страницы (табл. 112), как gs.
    same_as_twin(
        "glyph-nores",
        type3_page(&res(true, ""), "", &fill),
        type3_page(
            &res(true, ""),
            "",
            &format!("/X cs {C} scn 0 0 1000 1000 re f"),
        ),
    );
    // Свои ресурсы с `/DefaultRGB`: по стандарту — свой (GA…), gs своих ресурсов глифа
    // не берёт — страничный.
    by_standard(
        "glyph-own",
        type3_page(
            &res(true, ""),
            "/Resources << /ColorSpace << /DefaultRGB 63 0 R >> >>",
            &fill,
        ),
        type3_page(
            &res(true, ""),
            "/Resources << /ColorSpace << /Y 63 0 R >> >>",
            &format!("/Y cs {C} scn 0 0 1000 1000 re f"),
        ),
        type3_page(
            &res(true, ""),
            "",
            &format!("/X cs {C} scn 0 0 1000 1000 re f"),
        ),
    );
}

/// Текст отказа рендера; рисуется — паника.
fn refusal(name: &str, bytes: &[u8]) -> String {
    let doc = common::open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    match ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72)) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("{name}: рисуется"),
    }
}

/// Неготово «Илья» с видом `default_space`.
fn ilya(name: &str, bytes: &[u8]) {
    let text = refusal(name, bytes);
    assert!(
        text.contains("Ilya") && text.contains("default_space"),
        "{name}: {text}"
    );
}

#[test]
fn broken_default_not_ready() {
    // Негодный `/DefaultRGB`: gs рисует как без него и жалуется (замер Ш0.9) — неготово
    // «Илья» (правило четырёх случаев, п. 3), и без покраски в RGB: gs разбирает его при
    // входе в поток.
    let k = "0 0 0 1 k 10 10 50 50 re f";
    for (name, value) in [
        ("lab", "[/Lab << /WhitePoint [0.95 1 1.09] >>]"),
        ("cmyk", "/DeviceCMYK"),
        ("gray", "/DeviceGray"),
        ("number", "5"),
        ("dict", "<< /A 1 >>"),
        ("indexed", "[/Indexed /DeviceRGB 0 <000000>]"),
        ("pattern", "/Pattern"),
        ("sep", "[/Separation /SX /DeviceCMYK 64 0 R]"),
        ("dn4", "[/DeviceN [/QA /QB /QC /QD] /DeviceCMYK 65 0 R]"),
    ] {
        ilya(
            name,
            &page(&format!("/ColorSpace << /DefaultRGB {value} >>"), k, &[]),
        );
        // Свой негодный формы — тоже.
        ilya(
            name,
            &page(
                "/XObject << /F 20 0 R >>",
                "/F Do",
                &[form(
                    Some(&format!("/ColorSpace << /DefaultRGB {value} >>")),
                    k,
                )],
            ),
        );
        // Группа страницы `/CS /DeviceRGB` (ревью диффа С1): выбор её пространства до
        // входа в страницу жалобу при входе не гасит.
        ilya(
            name,
            &page_with(
                "/Group << /S /Transparency /CS /DeviceRGB >>",
                &format!("/ColorSpace << /DefaultRGB {value} >>"),
                k,
                &[],
            ),
        );
    }
    // Свой негодный глифа Type 3: gs ресурсы глифа не смотрит и не жалуется — рисуется как
    // без него, `pdf.content`.
    let fill = format!("{C} rg 0 0 1000 1000 re f");
    let bytes = type3_page(
        "",
        "/Resources << /ColorSpace << /DefaultRGB /DeviceGray >> >>",
        &fill,
    );
    assert_eq!(
        render(&bytes, false).hash,
        render(&type3_page("", "", &fill), false).hash,
        "глиф: не как без /DefaultRGB"
    );
    let doc = common::open(&bytes);
    let one = doc.page(1).unwrap().unwrap();
    let rendered = ifpdf_render::render(&doc, &one, &ifpdf_render::Options::new(72)).unwrap();
    assert!(
        rendered
            .warnings
            .iter()
            .any(|w| w.code == "pdf.content" && w.text.contains("/DefaultRGB")),
        "глиф: нет pdf.content"
    );
    // Шрифт Type 3 и форма с общим `/Resources` 40 (один контекст): глиф с покраской RGB
    // нарисован раньше вызова формы — жалоба при входе в форму не гаснет (ревью диффа С1).
    let font = |extra: &str| {
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 \
             0.001 0 0] /CharProcs << /a 31 0 R >> /Encoding << /Differences [97 /a] >> \
             /FirstChar 97 /LastChar 97 /Widths [1000] {extra} >>"
        )
    };
    ilya(
        "glyph-then-form",
        &page(
            "/Font << /T 30 0 R >> /XObject << /F 20 0 R >>",
            "BT /T 50 Tf 10 10 Td (a) Tj ET /F Do",
            &[
                (
                    20,
                    stream(
                        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources 40 0 R",
                        k.as_bytes(),
                    ),
                ),
                (30, font("/Resources 40 0 R")),
                (31, stream("", format!("1000 0 d0 {fill}").as_bytes())),
                (40, "<< /ColorSpace << /DefaultRGB /DeviceGray >> >>".into()),
            ],
        ),
    );
}

#[test]
fn defaults_registered_on_entry() {
    // gs разбирает `/DefaultRGB` при входе в поток (замер Ш0.9): краски DeviceN — пустые
    // пластины и без покраски в RGB; у невызванной формы и глифа Type 3 — нет.
    let k = "0 0 0 1 k 10 10 50 50 re f";
    let has = |bytes: &[u8], plate: &[u8]| render(bytes, false).plates.iter().any(|p| p == plate);
    assert!(has(
        &page("/ColorSpace << /DefaultRGB 61 0 R >>", k, &[]),
        b"PA"
    ));
    let more = "/XObject << /F 20 0 R >>";
    let own = form(Some("/ColorSpace << /DefaultRGB 62 0 R >>"), k);
    assert!(has(&page(more, "/F Do", std::slice::from_ref(&own)), b"FA"));
    assert!(!has(&page(more, k, &[own]), b"FA"), "невызванная форма");
    assert!(
        !has(
            &type3_page(
                "",
                "/Resources << /ColorSpace << /DefaultRGB 63 0 R >> >>",
                "0 0 0 1 k 0 0 1000 1000 re f"
            ),
            b"GA"
        ),
        "глиф"
    );
    // Негодный Separation в ресурсах глифа Type 3 и покраска RGB в глифе (ревью диффа Ж1):
    // gs ресурсы глифа не смотрит — пластины SX нет.
    assert!(
        !has(
            &type3_page(
                "",
                "/Resources << /ColorSpace << /DefaultRGB [/Separation /SX /DeviceCMYK 64 0 R] \
                 >> >>",
                &format!("{C} rg 0 0 1000 1000 re f"),
            ),
            b"SX"
        ),
        "глиф: негодный Separation"
    );
}

/// Тексты предупреждений `pdf.content` своего рендера.
fn content_notes(bytes: &[u8]) -> Vec<String> {
    let doc = common::open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let rendered = ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72)).unwrap();
    rendered
        .warnings
        .into_iter()
        .filter(|w| w.code == "pdf.content")
        .map(|w| w.text)
        .collect()
}

/// Предупреждений `pdf.content` о `/{key} /{device}` у своего рендера.
fn device_notes(bytes: &[u8], key: &str, device: &str) -> usize {
    let pair = format!("/{key} /{device}");
    content_notes(bytes)
        .iter()
        .filter(|text| text.contains(&pair))
        .count()
}

#[test]
fn device_default_noted_once_per_context() {
    // `/DefaultRGB /DeviceRGB` и `/DefaultCMYK /DeviceCMYK` допустимы (ISO 32000-2
    // §8.6.5.6), gs жалуется при входе в поток и рисует как без них (замер Ш0.9 S1-34; S1-49
    // §5): рисуем так же, с `pdf.content` (толкование 2026-11-27 о «вне структуры»; ревью
    // диффа S1-34 М1) — один на контекст, и без покраски в этом пространстве. На
    // `/DefaultGray /DeviceGray` gs молчит (S1-49 §5) — записи нет (бриф S1-49, проверки A2;
    // ревью диффа посадки 2, Ж3).
    for (key, device, fill, other, want) in [
        (
            "DefaultRGB",
            "DeviceRGB",
            format!("{C} rg 10 10 50 50 re f"),
            "0 0 0 1 k 10 10 50 50 re f",
            1,
        ),
        (
            "DefaultCMYK",
            "DeviceCMYK",
            "0.2 0.4 0.6 0.1 k 10 10 50 50 re f".to_string(),
            "1 0 0 rg 10 10 50 50 re f",
            1,
        ),
        (
            "DefaultGray",
            "DeviceGray",
            "0.5 g 10 10 50 50 re f".to_string(),
            "1 0 0 rg 10 10 50 50 re f",
            0,
        ),
    ] {
        let notes = |bytes: &[u8]| device_notes(bytes, key, device);
        let dev = format!("/ColorSpace << /{key} /{device} >>");
        let own = page(&dev, &fill, &[]);
        assert_eq!(notes(&own), want, "{key}: страница");
        assert_eq!(
            render(&own, false).hash,
            render(&page("", &fill, &[]), false).hash,
            "{key}: страница: не как без /{key}"
        );
        assert_eq!(
            notes(&page(&dev, other, &[])),
            want,
            "{key}: страница без {device}"
        );
        // Две формы с общим `/Resources` 22 — один контекст.
        let forms = |res: &str| {
            let f = stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources 22 0 R",
                fill.as_bytes(),
            );
            vec![(20, f.clone()), (21, f), (22, format!("<< {res} >>"))]
        };
        let more = "/XObject << /F1 20 0 R /F2 21 0 R >>";
        let shared = page(more, "/F1 Do /F2 Do", &forms(&dev));
        assert_eq!(notes(&shared), want, "{key}: две формы, один контекст");
        assert_eq!(
            render(&shared, false).hash,
            render(&page(more, "/F1 Do /F2 Do", &forms("")), false).hash,
            "{key}: формы: не как без /{key}"
        );
        // Глиф Type 3: его ресурсы gs не смотрит.
        assert_eq!(
            notes(&type3_page(
                "",
                &format!("/Resources << {dev} >>"),
                &fill.replace("10 10 50 50", "0 0 1000 1000")
            )),
            0,
            "{key}: глиф"
        );
    }
}

#[test]
fn indexed_range_note_names_default() {
    // Indexed с базой DeviceRGB при `/DefaultRGB` ICCBased с `/Range` не [0 1] (ревью диффа
    // М4): база — замена (§8.6.5.6); предупреждение о `/Range` базы называет и
    // `/DefaultRGB`, а не только ICCBased, которого в Indexed файла нет.
    let bytes = page_bytes(
        "/ColorSpace << /DefaultRGB [/ICCBased 14 0 R] /I [/Indexed /DeviceRGB 1 <000000 \
         FF8040>] >>",
        "/I cs 1 sc 10 10 50 50 re f",
        &[icc("/Range [0 0.5 0 0.5 0 0.5]")],
    );
    let notes: Vec<String> = content_notes(&bytes)
        .into_iter()
        .filter(|text| text.starts_with("Indexed") && text.contains("/Range"))
        .collect();
    assert!(
        !notes.is_empty(),
        "нет предупреждения о /Range базы Indexed"
    );
    assert!(
        notes.iter().all(|text| text.contains("/DefaultRGB")),
        "{notes:?}"
    );
}

#[test]
fn form_group_counts_by_callers_default() {
    // `/CS /DeviceRGB` группы формы F2 (21, без `/Resources`), вызванной из F1 (20, свои
    // `/Resources` без `/DefaultRGB`), на странице с ICCBased-`/DefaultRGB` (ревью диффа Ж2):
    // по стандарту — `/DefaultRGB` вызывающего F1 (нет, DeviceRGB), gs — страничный по
    // цепочке. Внутри F2 только CMYK: расхождение — от группы. Счёт и `pdf.by_standard`; в
    // режиме gs — нет.
    let k = "0 0 0 1 k 10 10 50 50 re f";
    let bytes = page_bytes(
        "/ColorSpace << /DefaultRGB [/ICCBased 14 0 R] >> /XObject << /F1 20 0 R >>",
        "/F1 Do",
        &[
            icc(""),
            (
                20,
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject \
                     << /F2 21 0 R >> >>",
                    b"/F2 Do",
                )
                .into_bytes(),
            ),
            (
                21,
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                     /Transparency /CS /DeviceRGB /I true >>",
                    k.as_bytes(),
                )
                .into_bytes(),
            ),
        ],
    );
    let own = render(&bytes, false);
    assert!(own.differs >= 1, "нет счёта расхождения с gs");
    assert!(own.standard, "нет pdf.by_standard");
    let gs = render(&bytes, true);
    assert_eq!(gs.differs, 0, "счёт в режиме gs");
    assert!(!gs.standard, "pdf.by_standard в режиме gs");
}

/// Профиль sRGB рецепта потоком ICCBased (объект 14) с ключами `extra`.
fn icc(extra: &str) -> (u32, Vec<u8>) {
    let mut body = format!(
        "<< /N 3 {extra} /Length {} >>\nstream\n",
        common::SRGB.len()
    )
    .into_bytes();
    body.extend_from_slice(common::SRGB);
    body.extend_from_slice(b"\nendstream");
    (14, body)
}

/// Изображение 1×1 `FF 80 40` (объект 10).
fn image(space: &str, extra: &str) -> (u32, Vec<u8>) {
    let mut body = format!(
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
         {space} {extra} /Length 3 >>\nstream\n"
    )
    .into_bytes();
    body.extend_from_slice(b"\xff\x80\x40\nendstream");
    (10, body)
}

#[test]
fn range_default_clamps_and_keeps_rgb_decode() {
    // ICCBased с `/Range [0 0.5 …]` как `/DefaultRGB`: значение зажимается в его область
    // (§8.6.5.6), у изображения `/DeviceRGB` `/Decode` по умолчанию — DeviceRGB [0 1]
    // (табл. 90), а не `/Range` замены (бриф Р10, «Значения»).
    let range = icc("/Range [0 0.5 0 0.5 0 0.5]");
    let dflt = "/ColorSpace << /DefaultRGB [/ICCBased 14 0 R] >>";
    let x = "/ColorSpace << /X [/ICCBased 14 0 R] >>";
    let own = render(
        &page_bytes(
            dflt,
            &format!("{C} rg 10 10 50 50 re f"),
            std::slice::from_ref(&range),
        ),
        false,
    );
    let twin = render(
        &page_bytes(
            x,
            "/X cs 0.5 0.5 0.25 scn 10 10 50 50 re f",
            std::slice::from_ref(&range),
        ),
        false,
    );
    assert_eq!(own.hash, twin.hash, "зажим");
    let draw = "q 50 0 0 50 10 10 cm /Im Do Q";
    let im = "/XObject << /Im 10 0 R >>";
    let own = render(
        &page_bytes(
            &format!("{dflt} {im}"),
            draw,
            &[range.clone(), image("/DeviceRGB", "")],
        ),
        false,
    );
    let twin = |decode: &str| {
        render(
            &page_bytes(
                im,
                draw,
                &[range.clone(), image("[/ICCBased 14 0 R]", decode)],
            ),
            false,
        )
        .hash
    };
    assert_eq!(
        own.hash,
        twin("/Decode [0 1 0 1 0 1]"),
        "/Decode изображения"
    );
    assert_ne!(own.hash, twin(""), "случай не различает /Decode");
}

/// Профиль `profile` потоком ICCBased `/N n` с `/Range` [0 0.5] на каждую компоненту
/// (объект 14).
fn icc_half(n: usize, profile: &[u8]) -> (u32, Vec<u8>) {
    let range = vec!["0 0.5"; n].join(" ");
    let mut body = format!(
        "<< /N {n} /Range [{range}] /Length {} >>\nstream\n",
        profile.len()
    )
    .into_bytes();
    body.extend_from_slice(profile);
    body.extend_from_slice(b"\nendstream");
    (14, body)
}

/// Изображение 1×1 с данными `data` (объект 10).
fn image_of(space: &str, extra: &str, data: &[u8]) -> (u32, Vec<u8>) {
    let mut body = format!(
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
         {space} {extra} /Length {} >>\nstream\n",
        data.len()
    )
    .into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    (10, body)
}

#[test]
fn range_default_keeps_gray_cmyk_decode() {
    // Бриф S1-49, посадка 2 (решение координатора 3, «конец шага 1»): у изображения
    // `/DeviceGray` и `/DeviceCMYK`, заменённого `/DefaultGray` и `/DefaultCMYK` ICCBased с
    // `/Range` не [0 1] (ISO 32000-2 §8.6.5.6), `/Decode` по умолчанию — Device-пространства,
    // [0 1] (табл. 90), а не `/Range` замены; XObject и встроенное (`BI`). Данные — печатные
    // байты (содержимое страницы — текст).
    for (key, device, short, n, profile, data) in [
        (
            "DefaultGray",
            "/DeviceGray",
            "/G",
            1,
            common::GREY,
            &b"p"[..],
        ),
        (
            "DefaultCMYK",
            "/DeviceCMYK",
            "/CMYK",
            4,
            common::PSO,
            &b"p@0P"[..],
        ),
    ] {
        let half = icc_half(n, profile);
        let decode = vec!["0 1"; n].join(" ");
        let dflt = format!("/ColorSpace << /{key} [/ICCBased 14 0 R] >>");
        let x = "/ColorSpace << /X [/ICCBased 14 0 R] >>";
        let draw = "q 50 0 0 50 10 10 cm /Im Do Q";
        let im = "/XObject << /Im 10 0 R >>";
        let own = render(
            &page_bytes(
                &format!("{dflt} {im}"),
                draw,
                &[half.clone(), image_of(device, "", data)],
            ),
            false,
        );
        let twin = |extra: &str| {
            let image = image_of("[/ICCBased 14 0 R]", extra, data);
            render(&page_bytes(im, draw, &[half.clone(), image]), false).hash
        };
        let declared = format!("/Decode [{decode}]");
        assert_eq!(own.hash, twin(&declared), "{key}, XObject: /Decode");
        assert_ne!(
            own.hash,
            twin(""),
            "{key}, XObject: случай не различает /Decode"
        );
        let data = String::from_utf8_lossy(data);
        let inline = |cs: &str, extra: &str| {
            format!("q 50 0 0 50 10 10 cm BI /W 1 /H 1 /BPC 8 /CS {cs} {extra} ID {data} EI Q")
        };
        let own = render(
            &page_bytes(&dflt, &inline(short, ""), std::slice::from_ref(&half)),
            false,
        );
        let twin = |extra: &str| {
            render(
                &page_bytes(x, &inline("/X", extra), std::slice::from_ref(&half)),
                false,
            )
            .hash
        };
        let declared = format!("/D [{decode}]");
        assert_eq!(own.hash, twin(&declared), "{key}, BI: /Decode");
        assert_ne!(own.hash, twin(""), "{key}, BI: случай не различает /Decode");
    }
}

/// DeviceN MA…MC с запасным DeviceRGB и перестановкой (объект 15, функция — 16):
/// `1 0 0` → `0 0 1`.
fn dn_rgb() -> [(u32, Vec<u8>); 2] {
    [
        (15, b"[/DeviceN [/MA /MB /MC] /DeviceRGB 16 0 R]".to_vec()),
        (
            16,
            stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
                b"{3 -1 roll}",
            )
            .into_bytes(),
        ),
    ]
}

/// Мягкая маска с `1 0 0 rg` (или `content`) в группе `/CS /DeviceRGB` с ресурсами `mres`.
fn smask_page(page_res: &str, mres: Option<&str>, content: &str) -> Vec<u8> {
    let mres = mres.map_or(String::new(), |r| format!("/Resources << {r} >>"));
    page_bytes(
        &format!("{page_res} /ExtGState << /M << /SMask << /S /Luminosity /G 20 0 R >> >> >>"),
        "/M gs 1 0 0 0 k 0 0 100 100 re f",
        &[
            dn_rgb()[0].clone(),
            dn_rgb()[1].clone(),
            (
                20,
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                         /Transparency /CS /DeviceRGB >> {mres}"
                    ),
                    content.as_bytes(),
                )
                .into_bytes(),
            ),
        ],
    )
}

#[test]
fn no_second_substitution_inside_default() {
    // DeviceN с запасным DeviceRGB как `/DefaultRGB` группы мягкой маски: краски в маске не
    // пластины, яркость — по запасному, и оно второй раз не заменяется (Р10).
    let fill = "1 0 0 rg 0 0 100 100 re f";
    let own = render(
        &smask_page("", Some("/ColorSpace << /DefaultRGB 15 0 R >>"), fill),
        false,
    );
    let twin = render(
        &smask_page(
            "",
            Some("/ColorSpace << /X 15 0 R >>"),
            "/X cs 1 0 0 scn 0 0 100 100 re f",
        ),
        false,
    );
    assert_eq!(own.hash, twin.hash);
    assert_ne!(
        own.hash,
        render(&smask_page("", None, fill), false).hash,
        "без замены"
    );
    // На странице краски DeviceN — пластины, их эквиваленты — по запасному DeviceRGB.
    let own = render(
        &page_bytes(
            "/ColorSpace << /DefaultRGB 15 0 R >>",
            &format!("{C} rg 10 10 50 50 re f"),
            &dn_rgb(),
        ),
        false,
    );
    let twin = render(
        &page_bytes(
            "/ColorSpace << /X 15 0 R >>",
            &format!("/X cs {C} scn 10 10 50 50 re f"),
            &dn_rgb(),
        ),
        false,
    );
    assert_eq!(own.hash, twin.hash, "страница");
    let equivalents = |bytes: Vec<u8>| {
        let doc = common::open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let r = ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72)).unwrap();
        r.plates
            .planes
            .iter()
            .map(|p| (p.name.clone(), p.equivalent))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        equivalents(page_bytes(
            "/ColorSpace << /DefaultRGB 15 0 R >>",
            &format!("{C} rg 10 10 50 50 re f"),
            &dn_rgb(),
        )),
        equivalents(page_bytes(
            "/ColorSpace << /X 15 0 R >>",
            &format!("/X cs {C} scn 10 10 50 50 re f"),
            &dn_rgb(),
        )),
        "эквиваленты красок"
    );
}

#[test]
fn outer_device_n_in_soft_mask_not_ready() {
    // DeviceN страницы в группе мягкой маски (без своих `/Resources`): яркость у gs иная,
    // чем у того же пространства, заданного явно (замер Ш0.9) — «Илья».
    ilya(
        "маска",
        &smask_page(
            "/ColorSpace << /DefaultRGB 15 0 R >>",
            None,
            "1 0 0 rg 0 0 100 100 re f",
        ),
    );
    // Запасное DeviceRGB плашки → DeviceN: §8.6.6.4 не допускает, gs жалуется.
    ilya(
        "плашка",
        &page(
            "/ColorSpace << /DefaultRGB 61 0 R /S [/Separation /Spot /DeviceRGB << \
             /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0.5 0.25] /N 1 >>] >>",
            "/S cs 1 sc 10 10 50 50 re f",
            &[],
        ),
    );
}

/// JPX `colr` 16 (sRGB) без `/ColorSpace`.
const JPX16: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2");

#[test]
fn jpx_colr16_keeps_device_rgb() {
    // gs `colr` 16 `/DefaultRGB` не заменяет (Ш0.6): CMYK — как без него; краски DeviceN
    // страницы — пустые пластины (разбор при входе, Ш0.9).
    let mut body = format!(
        "<< /Type /XObject /Subtype /Image /Width 96 /Height 64 /Filter /JPXDecode /Length {} \
         >>\nstream\n",
        JPX16.len()
    )
    .into_bytes();
    body.extend_from_slice(JPX16);
    body.extend_from_slice(b"\nendstream");
    let draw = "q 50 0 0 50 10 10 cm /Im Do Q";
    let cmyk = |res: &str| {
        let bytes = page_bytes(res, draw, &[(10, body.clone())]);
        let doc = common::open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let r = ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72)).unwrap();
        let mut g = common::to_gsref(&r.plates);
        let names: Vec<Vec<u8>> = g.plates.iter().map(|p| p.name.clone()).collect();
        g.plates.retain(|p| {
            [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black"].contains(&p.name.as_slice())
        });
        (common::plates_hash(&g), names)
    };
    let (with, names) = cmyk("/XObject << /Im 10 0 R >> /ColorSpace << /DefaultRGB 61 0 R >>");
    let (without, _) = cmyk("/XObject << /Im 10 0 R >>");
    assert_eq!(with, without);
    assert!(names.iter().any(|n| n == b"PA"), "{names:?}");
}

#[test]
fn default_gray_cmyk_drawn() {
    // Бриф S1-49, посадка 2: `/DefaultGray` Separation и `/DefaultCMYK` DeviceN рисуются
    // (прежде — «R5+: default_space (DefaultGray/DefaultCMYK: K → CMYK)»): серое значение —
    // оттенок PA, CMYK — краски PA…PD (запасное — нули: эквивалент не мешает).
    for key in ["DefaultGray", "DefaultCMYK"] {
        let content = if key == "DefaultGray" {
            "0.5 g 10 10 50 50 re f"
        } else {
            "0 0 0 1 k 10 10 50 50 re f"
        };
        let space = if key == "DefaultGray" {
            "[/Separation /PA /DeviceCMYK 64 0 R]"
        } else {
            "[/DeviceN [/PA /PB /PC /PD] /DeviceCMYK 65 0 R]"
        };
        let bytes = page(&format!("/ColorSpace << /{key} {space} >>"), content, &[]);
        let twin = page(
            &format!("/ColorSpace << /X {space} >>"),
            &content
                .replace("0.5 g", "/X cs 0.5 scn")
                .replace("0 0 0 1 k", "/X cs 0 0 0 1 scn"),
            &[],
        );
        let own = render(&bytes, false);
        assert_eq!(own.hash, render(&twin, false).hash, "{key}: ≠ двойнику");
        assert!(
            own.plates.iter().any(|p| p == b"PA"),
            "{key}: нет пластины PA"
        );
        assert!(
            own.features.contains(&Feature::DefaultSpace),
            "{key}: признак"
        );
        assert_eq!(render(&bytes, true).hash, own.hash, "{key}: режим gs");
    }
}

#[test]
fn shared_indexed_takes_each_stream_default() {
    // Indexed по ссылке (13) в странице и в форме: у каждого потока свой `/DefaultRGB`.
    let more = "/XObject << /F 20 0 R >>";
    let indexed = (13, "[/Indexed /DeviceRGB 1 <000000 FF8040>]".to_string());
    let page_res = res(true, more).replace(">>", "/I 13 0 R >>");
    let draw = "/I cs 1 sc 10 10 30 30 re f";
    let bytes = page(
        &page_res,
        &format!("{draw} /F Do"),
        &[
            indexed.clone(),
            form(
                Some("/ColorSpace << /DefaultRGB 62 0 R /I 13 0 R >>"),
                "/I cs 1 sc 50 50 30 30 re f",
            ),
        ],
    );
    let twin = page(
        &res(true, more).replace(">>", "/I [/Indexed 61 0 R 1 <000000 FF8040>] >>"),
        &format!("{draw} /F Do"),
        &[form(
            Some("/ColorSpace << /I [/Indexed 62 0 R 1 <000000 FF8040>] >>"),
            "/I cs 1 sc 50 50 30 30 re f",
        )],
    );
    let own = render(&bytes, false);
    assert_eq!(own.hash, render(&twin, false).hash, "общий Indexed");
    for plate in [&b"PA"[..], b"FA"] {
        assert!(own.plates.iter().any(|p| p == plate), "нет пластины");
    }
}
