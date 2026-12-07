//! A6 и A7 S1-19 (часть 2: типы 2 и 3). Устойчивость: без паники, итог — `Ok` или `Err`.
//! Детерминизм: два рендера и рендер в четырёх потоках дают те же хеши пластин.
//! Часть 3: типы 1, 4–7 — случайные словари и сетки, замены байта потока сетки,
//! детерминизм с маской «плавного цвета»; «черновик» `prod-1…3` — `corpus.rs`.

#[allow(dead_code)]
#[path = "shading/cases.rs"]
mod cases;
mod common;
#[allow(dead_code)]
#[path = "shading/families.rs"]
mod families;
#[allow(dead_code)]
#[path = "shading/mesh_families.rs"]
mod mesh_families;
#[allow(dead_code)]
#[path = "shading/meshes.rs"]
mod meshes;

use common::*;
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Options, render};

/// Рендер первой страницы: открытие и рендер могут отказать, но не упасть.
fn exercise(bytes: &[u8], options: &Options) -> Option<Result<String, String>> {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).ok()?;
    let page = doc.page(1)?.ok()?;
    Some(
        render(&doc, &page, options)
            .map(|r| plates_hash(&to_gsref(&r.plates)))
            .map_err(|e| e.code().to_string()),
    )
}

/// Число десятичной записью, |v| до 10³⁰ (экспоненту лексер не читает).
fn number(rng: &mut Lcg) -> String {
    match rng.below(7) {
        0 => format!("{}", rng.below(60) as i64 - 10),
        1 => format!("{:.3}", rng.unit() * 60.0 - 10.0),
        2 => format!("{:.0}", (rng.unit() - 0.5) * 1e30),
        3 => format!("{:.0}", (rng.unit() - 0.5) * 2e9),
        4 => format!("-{:.9}", rng.unit()),
        5 => "0".into(),
        _ => format!("{:.7}", rng.unit() * 1e7),
    }
}

fn numbers(rng: &mut Lcg, n: u64) -> String {
    (0..n).map(|_| number(rng)).collect::<Vec<_>>().join(" ")
}

/// Значение ключа: верного или неверного типа и длины.
fn value(rng: &mut Lcg, want: u64) -> String {
    match rng.below(10) {
        0 => "/Name".into(),
        1 => "(text)".into(),
        2 => number(rng),
        3 => {
            let n = rng.below(8);
            format!("[{}]", numbers(rng, n))
        }
        4 => "<< >>".into(),
        5 => "true".into(),
        _ => format!("[{}]", numbers(rng, want)),
    }
}

fn function(rng: &mut Lcg) -> String {
    match rng.below(6) {
        0 => format!(
            "<< /FunctionType 2 /Domain {} /C0 {} /C1 {} /N {} >>",
            value(rng, 2),
            value(rng, 4),
            value(rng, 4),
            number(rng)
        ),
        1 => "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>".into(),
        2 => format!(
            "<< /FunctionType 3 /Domain [0 1] /Functions [{} {}] /Bounds {} /Encode {} >>",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 1 0 0] /C1 [0 0 1 0] /N 2 >>",
            value(rng, 1),
            value(rng, 4)
        ),
        3 => "6 0 R".into(),
        4 => value(rng, 1),
        _ => "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>".into(),
    }
}

/// Случайный словарь типа 2 или 3.
fn shading(rng: &mut Lcg) -> String {
    let kind = 2 + rng.below(2);
    let want = if kind == 2 { 4 } else { 6 };
    let space = [
        "/DeviceCMYK",
        "/DeviceRGB",
        "/DeviceGray",
        "/Nope",
        "[/Separation /S /DeviceCMYK 6 0 R]",
    ][rng.below(5) as usize];
    let mut out = format!(
        "<< /ShadingType {kind} /ColorSpace {space} /Coords {} /Function {}",
        value(rng, want),
        function(rng)
    );
    for (key, n) in [
        ("/Extend", 2),
        ("/Domain", 2),
        ("/BBox", 4),
        ("/Background", 4),
    ] {
        if rng.below(3) == 0 {
            out.push_str(&format!(" {key} {}", value(rng, n)));
        }
    }
    out.push_str(" >>");
    out
}

/// Случайные словари типов 2 и 3 (зерно в тесте): 3 000 — в обычном прогоне.
#[test]
fn random_dictionaries() {
    random_dictionaries_n(3_000);
}

/// 100 000 случайных словарей (бриф A6) — release:
/// `cargo test --release -p ifpdf-render --test shading_robust -- --ignored`.
#[test]
#[ignore]
fn random_dictionaries_100k() {
    random_dictionaries_n(100_000);
}

/// Страница 20 × 20 pt при 72 dpi, CTM и обтравка — случайные; паттерн — у каждой
/// пятой; «черновик» — у каждой четвёртой.
fn random_dictionaries_n(count: u32) {
    let mut rng = Lcg(0x5119_a6a6);
    let (mut ok, mut err) = (0u32, 0u32);
    let tint = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup 0.5 mul 0 0 }",
    );
    for k in 0..count {
        let sh = shading(&mut rng);
        let cm = if rng.below(3) == 0 {
            format!("{} cm ", numbers(&mut rng, 6))
        } else {
            String::new()
        };
        let clip = if rng.below(3) == 0 {
            format!("{} re W n ", numbers(&mut rng, 4))
        } else {
            String::new()
        };
        let bytes = if k % 5 == 4 {
            cases::pattern_page(
                "0 0 20 20",
                &format!("{cm}/Pattern cs /P0 scn {clip}0 0 20 20 re f"),
                "",
                &sh,
            )
        } else {
            cases::sh_page(
                "0 0 20 20",
                &format!("{cm}{clip}/Sh0 sh"),
                &sh,
                vec![tint.clone()],
                "",
            )
        };
        let mut options = common::gs_options(72);
        options.draft = k % 4 == 3;
        match exercise(&bytes, &options) {
            Some(Ok(_)) => ok += 1,
            Some(Err(_)) | None => err += 1,
        }
    }
    assert!(
        ok > count / 10 && err > count / 100,
        "отрисовано {ok}, отказов {err}"
    );
}

/// A7: два рендера — те же хеши; рендер одной страницы в четырёх потоках сразу — те же.
#[test]
fn deterministic_and_thread_safe() {
    let picked: Vec<cases::Case> = cases::all()
        .into_iter()
        .chain(families::all())
        .filter(|c| matches!(c.expect, cases::Expect::Match))
        .step_by(7)
        .collect();
    assert!(picked.len() > 30);
    for case in &picked {
        let options = common::gs_options(150);
        let first = exercise(&case.pdf, &options).expect("файл открывается");
        let second = exercise(&case.pdf, &options).expect("файл открывается");
        assert_eq!(first, second, "{}", case.name);
        let threads: Vec<_> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..4)
                .map(|_| s.spawn(|| exercise(&case.pdf, &options).expect("файл открывается")))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for got in threads {
            assert_eq!(got, first, "{} в потоке", case.name);
        }
    }
}

// ---------- часть 3: типы 1, 4–7 ----------

/// Рендер первой страницы с маской «плавного цвета»: хеш пластин и маски.
fn exercise_mask(bytes: &[u8], options: &Options) -> Option<Result<(String, String), String>> {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).ok()?;
    let page = doc.page(1)?.ok()?;
    let mut options = options.clone();
    options.smooth_mask = true;
    Some(
        render(&doc, &page, &options)
            .map(|r| {
                let mask: Vec<u8> = r
                    .smooth
                    .as_ref()
                    .map(|m| {
                        m.sources
                            .iter()
                            .map(|s| match s {
                                None => 0,
                                Some(ifpdf_render::Smooth::Shade) => 1,
                                Some(ifpdf_render::Smooth::Patch) => 2,
                                Some(_) => 3,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                (
                    plates_hash(&to_gsref(&r.plates)),
                    gsref::hex(&gsref::sha256(&mask)),
                )
            })
            .map_err(|e| e.code().to_string()),
    )
}

/// Случайный словарь сетки (типы 4–7) и её данные: ключи верного и неверного типа и
/// длины, данные 0…4 КБ; у трети — данные из правильных вершин.
fn mesh_shading(rng: &mut Lcg) -> (String, Vec<u8>) {
    let kind = 4 + rng.below(4);
    let space = [
        "/DeviceCMYK",
        "/DeviceGray",
        "[/Indexed /DeviceCMYK 2 <00000000FF00000000FF0000>]",
        "/Nope",
        "[/Separation /S /DeviceCMYK 6 0 R]",
    ][rng.below(5) as usize];
    let bits = |rng: &mut Lcg| {
        if rng.below(4) == 0 {
            number(rng)
        } else {
            ["1", "2", "4", "8", "12", "16", "24", "32"][rng.below(8) as usize].to_string()
        }
    };
    let comps = 1 + rng.below(4);
    let mut d = format!(
        "/ShadingType {kind} /ColorSpace {space} /BitsPerCoordinate {} /BitsPerComponent {} \
         /BitsPerFlag {} /Decode {}",
        bits(rng),
        bits(rng),
        ["2", "4", "8", "1", "0"][rng.below(5) as usize],
        value(rng, 4 + 2 * comps)
    );
    if kind == 5 || rng.below(5) == 0 {
        d.push_str(&format!(" /VerticesPerRow {}", number(rng)));
    }
    if rng.below(3) == 0 {
        d.push_str(&format!(" /Function {}", function(rng)));
    }
    for (key, n) in [("/BBox", 4), ("/Background", 4)] {
        if rng.below(4) == 0 {
            d.push_str(&format!(" {key} {}", value(rng, n)));
        }
    }
    let len = rng.below(4097) as usize;
    let data = (0..len).map(|_| rng.next() as u8).collect();
    (d, data)
}

/// Случайный словарь типа 1.
fn functional(rng: &mut Lcg) -> String {
    let f = match rng.below(4) {
        0 => "6 0 R".to_string(),
        1 => "7 0 R".to_string(),
        _ => function(rng),
    };
    let mut out = format!("<< /ShadingType 1 /ColorSpace /DeviceCMYK /Function {f}");
    for (key, n) in [("/Domain", 4), ("/Matrix", 6), ("/BBox", 4)] {
        if rng.below(2) == 0 {
            out.push_str(&format!(" {key} {}", value(rng, n)));
        }
    }
    out.push_str(" >>");
    out
}

/// Случайные словари типов 1, 4–7 и сетки 0…4 КБ: 3 000 — в обычном прогоне.
#[test]
fn random_meshes() {
    random_meshes_n(3_000);
}

/// 100 000 случайных словарей типов 1, 4–7 (бриф A6) — release:
/// `cargo test --release -p ifpdf-render --test shading_robust -- --ignored`.
#[test]
#[ignore]
fn random_meshes_100k() {
    random_meshes_n(100_000);
}

/// Страница 20 × 20 pt при 72 dpi, CTM — случайная у трети; паттерн — у каждой пятой;
/// «черновик» — у каждой четвёртой.
fn random_meshes_n(count: u32) {
    let mut rng = Lcg(0x5119_a6a7);
    let (mut ok, mut err) = (0u32, 0u32);
    let tint = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup 0.5 mul 0 0 }",
    );
    let two = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 2 copy mul 3 1 roll pop 0 0 }",
    );
    for k in 0..count {
        let cm = if rng.below(3) == 0 {
            format!("{} cm ", numbers(&mut rng, 6))
        } else {
            String::new()
        };
        let shading = if rng.below(5) == 0 {
            functional(&mut rng).into_bytes()
        } else {
            let (d, data) = mesh_shading(&mut rng);
            stream(&d, &data)
        };
        let mut pdf = if k % 5 == 4 {
            let mut pdf = Pdf::new(
                "0 0 20 20",
                &format!("{cm}/Pattern cs /P0 scn 0 0 20 20 re f"),
            );
            pdf.resources = "/Pattern << /P0 8 0 R >>".into();
            pdf
        } else {
            let mut pdf = Pdf::new("0 0 20 20", &format!("{cm}/Sh0 sh"));
            pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
            pdf
        };
        pdf.objects.push(shading);
        pdf.objects.push(tint.clone());
        pdf.objects.push(two.clone());
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 5 0 R >>".to_vec());
        let mut options = common::gs_options(72);
        options.draft = k % 4 == 3;
        match exercise(&pdf.bytes(), &options) {
            Some(Ok(_)) => ok += 1,
            Some(Err(_)) | None => err += 1,
        }
    }
    assert!(
        ok > count / 10 && err > count / 100,
        "отрисовано {ok}, отказов {err}"
    );
}

/// Замены байта потока сетки у пяти файлов синтетики (§17: 74 — тип 1, словарь; 80 —
/// тип 4; 97 — тип 5; 99 — тип 6; 100 — тип 7): `per_file` позиций на файл.
fn byte_replacements(per_file: u32) {
    let picked = ["r26-080", "r26-097", "r26-099", "r26-100", "r26-074"];
    let cases: Vec<cases::Case> = meshes::research26()
        .into_iter()
        .filter(|c| picked.contains(&c.name.as_str()))
        .collect();
    assert_eq!(cases.len(), picked.len());
    let mut rng = Lcg(0x5119_a6a8);
    for case in &cases {
        let pdf = &case.pdf;
        let find = |needle: &[u8]| pdf.windows(needle.len()).position(|w| w == needle);
        // Поток объекта 5 — первый `stream` файла; у типа 1 — словарь объекта 5.
        let (from, to) = match (find(b"stream\n"), find(b"\nendstream")) {
            (Some(a), Some(b)) => (a + 7, b),
            _ => {
                let a = find(b"5 0 obj").expect("объект 5");
                (a, (a + 200).min(pdf.len()))
            }
        };
        for _ in 0..per_file {
            let mut bytes = pdf.clone();
            let at = from + rng.below((to - from).max(1) as u64) as usize;
            bytes[at] = rng.next() as u8;
            let mut options = common::gs_options(72);
            options.draft = rng.below(2) == 0;
            let _ = exercise(&bytes, &options);
        }
    }
}

/// Замены байта: по 500 позиций — в обычном прогоне.
#[test]
fn mesh_byte_replacements() {
    byte_replacements(500);
}

/// Замены байта: по 10 000 позиций (бриф A6) — release.
#[test]
#[ignore]
fn mesh_byte_replacements_10k() {
    byte_replacements(10_000);
}

/// A7, часть 3: случаи «плавного цвета» (§17 типов 1, 4–7 и семейства) — два рендера и
/// четыре потока дают те же пластины и ту же маску.
#[test]
fn smooth_deterministic_and_thread_safe() {
    let picked: Vec<cases::Case> = meshes::research26()
        .into_iter()
        .chain(mesh_families::all())
        .filter(|c| matches!(c.expect, cases::Expect::Smooth { .. }))
        .step_by(5)
        .collect();
    assert!(picked.len() > 20);
    for case in &picked {
        let options = common::gs_options(150);
        let first = exercise_mask(&case.pdf, &options).expect("файл открывается");
        assert!(
            first.as_ref().is_ok_and(|(_, m)| !m.is_empty()),
            "{}: {first:?}",
            case.name
        );
        let second = exercise_mask(&case.pdf, &options).expect("файл открывается");
        assert_eq!(first, second, "{}", case.name);
        let threads: Vec<_> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..4)
                .map(|_| s.spawn(|| exercise_mask(&case.pdf, &options).expect("файл открывается")))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for got in threads {
            assert_eq!(got, first, "{} в потоке", case.name);
        }
    }
}

// ---------- S1-28: решётка, Lab и ICC с `Range` вне [0, 1], `/ExtGState` паттерна ----------

/// Пара чисел области: обычная, обратная или до 10³⁰.
fn pair(rng: &mut Lcg) -> String {
    match rng.below(8) {
        0 => "1 0".into(),
        1 => format!("{} {}", number(rng), number(rng)),
        2 => format!("-{:.0} {:.0}", rng.unit() * 1e30, rng.unit() * 1e30),
        _ => "0 1".into(),
    }
}

/// Табличная функция: m входов 1–3, n выходов 1–64, `Size` 1–64 (отсчётов не больше 2¹²),
/// `Order` 1 или 3, случайные `Encode`, `Decode`, `Range`; данные — случайные, иногда
/// короче нужного.
fn r11_table(rng: &mut Lcg, m: u64, n: u64) -> Vec<u8> {
    let mut sizes = Vec::new();
    let mut total = 1u64;
    for _ in 0..m {
        let s = (rng.below(64) + 1).min((4096 / total).max(1));
        total *= s;
        sizes.push(s);
    }
    let bits = [1u64, 2, 4, 8, 12, 16, 24, 32][rng.below(8) as usize];
    let list = |rng: &mut Lcg, k: u64| (0..k).map(|_| pair(rng)).collect::<Vec<_>>().join(" ");
    let mut dict = format!(
        "/FunctionType 0 /Domain [{}] /Range [{}] /Size [{}] /BitsPerSample {bits}",
        vec!["0 1"; m as usize].join(" "),
        list(rng, n),
        sizes
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    );
    if rng.below(4) == 0 {
        dict.push_str(" /Order 3");
    }
    if rng.below(4) == 0 {
        dict.push_str(&format!(" /Encode [{}]", list(rng, m)));
    }
    if rng.below(4) == 0 {
        dict.push_str(&format!(" /Decode [{}]", list(rng, n)));
    }
    let mut len = (total * n * bits).div_ceil(8) as usize;
    if rng.below(10) == 0 {
        len /= 2;
    }
    let data: Vec<u8> = (0..len).map(|_| rng.below(256) as u8).collect();
    stream(&dict, &data)
}

/// Пространство на n компонент: Lab и ICC со случайным `Range`, DeviceN (объект 8 —
/// запасная функция на 64 входа), прочие — устройства.
fn r11_space(rng: &mut Lcg, n: u64) -> (String, Option<Vec<u8>>) {
    match n {
        1 => ("/DeviceGray".into(), None),
        3 if rng.below(3) == 0 => (
            format!(
                "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [{} {}] >>]",
                pair(rng),
                pair(rng)
            ),
            None,
        ),
        3 | 4 if rng.below(2) == 0 => {
            let profile = if n == 3 { SRGB } else { ISOCOATED };
            let range = (0..n).map(|_| pair(rng)).collect::<Vec<_>>().join(" ");
            (
                "[/ICCBased 8 0 R]".into(),
                Some(stream(&format!("/N {n} /Range [{range}]"), profile)),
            )
        }
        3 => ("/DeviceRGB".into(), None),
        4 => ("/DeviceCMYK".into(), None),
        _ => {
            let names: Vec<String> = (0..n).map(|j| format!("/Rn{j}")).collect();
            let tint = stream(
                &format!(
                    "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
                    vec!["0 1"; n as usize].join(" ")
                ),
                format!("{{ {}}}", "pop ".repeat(n as usize - 4)).as_bytes(),
            );
            (
                format!("[/DeviceN [{}] /DeviceCMYK 8 0 R]", names.join(" ")),
                Some(tint),
            )
        }
    }
}

/// `/ExtGState` паттерна: случайные ключи белого списка и вне его со случайными значениями.
fn r11_ext(rng: &mut Lcg) -> String {
    const KEYS: [&str; 16] = [
        "Type", "SM", "FL", "BM", "CA", "ca", "SMask", "TR", "TR2", "OP", "op", "OPM", "HT", "LW",
        "Font", "Xyz",
    ];
    let k = rng.below(4);
    let mut out = String::new();
    for _ in 0..k {
        let key = KEYS[rng.below(KEYS.len() as u64) as usize];
        let v = match rng.below(5) {
            0 => "/Identity".into(),
            1 => "/Default".into(),
            2 => "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2 >>".into(),
            _ => value(rng, 1),
        };
        out.push_str(&format!(" /{key} {v}"));
    }
    format!(" /ExtGState <<{out} >>")
}

/// Случайная страница S1-28: шейдинг (тип 1 при m = 2, иначе 2 или 3) с табличной
/// функцией (объект 6), иногда паттерном со случайным `/ExtGState`.
fn r11_page(rng: &mut Lcg) -> Vec<u8> {
    let m = [1u64, 1, 1, 2, 2, 2, 3][rng.below(7) as usize];
    let n = [1u64, 3, 3, 4, 4, 9, 32, 64][rng.below(8) as usize];
    let function = r11_table(rng, m, n);
    let (space, extra) = r11_space(rng, n);
    let sh = match (m, rng.below(2)) {
        (2, _) | (3, 0) => format!(
            "<< /ShadingType 1 /ColorSpace {space} /Domain [0 1 0 1] \
             /Matrix [20 0 0 20 0 0] /Function 6 0 R >>"
        ),
        (_, 0) => cases::t2(&space, "0 0 20 0", "true true", "6 0 R", ""),
        _ => cases::t3(&space, "5 5 1 12 12 9", "true false", "6 0 R", ""),
    };
    let mut objects = vec![function, b"null".to_vec()];
    objects.push(extra.unwrap_or_else(|| b"null".to_vec()));
    if rng.below(4) == 0 {
        let mut pdf = Pdf::new("0 0 20 20", "/Pattern cs /P0 scn 0 0 20 20 re f");
        pdf.resources = "/Pattern << /P0 9 0 R >>".into();
        pdf.objects = vec![sh.into_bytes()];
        pdf.objects.extend(objects);
        let ext = r11_ext(rng);
        pdf.objects
            .push(format!("<< /PatternType 2 /Shading 5 0 R{ext} >>").into_bytes());
        return pdf.bytes();
    }
    cases::sh_page("0 0 20 20", "/Sh0 sh", &sh, objects, "")
}

#[test]
fn random_r11() {
    random_r11_n(2_000);
}

/// 100 000 случайных входов S1-28 (бриф A6) — release:
/// `cargo test --release -p ifpdf-render --test shading_robust -- --ignored random_r11_100k`.
#[test]
#[ignore]
fn random_r11_100k() {
    random_r11_n(100_000);
}

/// Без паники, итог — `Ok` или `Err`; у каждого 50-го — два рендера и четыре потока с теми
/// же хешами; «черновик» — у каждой третьей.
fn random_r11_n(count: u32) {
    let mut rng = Lcg(0x5128_a6a6);
    let (mut ok, mut err) = (0u32, 0u32);
    for k in 0..count {
        let bytes = r11_page(&mut rng);
        let mut options = common::gs_options(72);
        options.draft = k % 3 == 2;
        let first = exercise(&bytes, &options);
        match &first {
            Some(Ok(_)) => ok += 1,
            Some(Err(_)) | None => err += 1,
        }
        if k % 50 == 0 {
            assert_eq!(exercise(&bytes, &options), first, "вход {k}");
            let threads: Vec<_> = std::thread::scope(|s| {
                let handles: Vec<_> = (0..4)
                    .map(|_| s.spawn(|| exercise(&bytes, &options)))
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            for got in threads {
                assert_eq!(got, first, "вход {k} в потоке");
            }
        }
    }
    eprintln!("S1-28 A6: отрисовано {ok}, отказов {err}");
    assert!(
        ok > count / 10 && err > count / 100,
        "отрисовано {ok}, отказов {err}"
    );
}
