//! A2 S1-19 (часть 2): правила шейдингов типов 2 и 3 без gs — отношения, а не числа.
//! Откаты правил по хешам — `docs/tasks/S1-19/method/rollbacks.py`.

#[allow(dead_code)]
#[path = "shading/cases.rs"]
mod cases;
mod common;
#[allow(dead_code)]
#[path = "shading/meshes.rs"]
mod meshes;

use cases::{FL, pattern_page, sh_page, t2, t3};
use common::*;
use ifpdf_render::{ColorKind, Error, Options, Rendered, Samples, render};

const MB: &str = "0 0 100 100";

fn draw(pdf: &[u8], draft: bool) -> Result<Rendered, Error> {
    draw_kind(pdf, draft, None)
}

/// [`draw`] с видом S1-50 `kind` в наборе (правило gs вида).
fn draw_kind(pdf: &[u8], draft: bool, kind: Option<ColorKind>) -> Result<Rendered, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    let mut o = Options::new(72);
    o.draft = draft;
    if let Some(kind) = kind {
        o.color_gs = o.color_gs.with(kind);
    }
    render(&doc, &page, &o)
}

/// Пиксели с краской на пластине `name`.
fn covered(r: &Rendered, name: &[u8]) -> Vec<bool> {
    let plate = r
        .plates
        .planes
        .iter()
        .find(|p| p.name.as_bytes() == name)
        .unwrap_or_else(|| panic!("нет пластины {}", String::from_utf8_lossy(name)));
    match &plate.samples {
        Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
        Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
    }
}

/// §3.4: паттерн-шейдинг с `Extend` в обе стороны и ненулевыми цветами, заливка путём —
/// то же множество пикселей, что сплошная заливка тем же путём.
#[test]
fn pattern_covers_like_solid_fill() {
    let paths = [
        "10.3 12.7 60.6 50.2 re f",
        "10 10 m 90 15.5 l 45.25 88.8 l h f",
        "10 50 m 10 100 90 0 90 50 c 90 90 10 90 10 50 c f",
        "10 10 m 90 10 l 50 90 l h 30 30 m 70 30 l 50 70 l h f*",
    ];
    for (i, path) in paths.iter().enumerate() {
        for shading in [
            t2("/DeviceCMYK", "20 20 80 70", "true true", FL, ""),
            t3("/DeviceCMYK", "50 50 5 60 50 30", "true true", FL, ""),
        ] {
            let pattern = pattern_page(MB, &format!("/Pattern cs /P0 scn {path}"), "", &shading);
            let solid = Pdf::new(MB, &format!("1 0 0 0 k {path}")).bytes();
            let a = covered(&draw(&pattern, false).unwrap(), b"Cyan");
            let b = covered(&draw(&solid, false).unwrap(), b"Cyan");
            assert!(b.iter().any(|&x| x), "путь {i} пуст");
            assert_eq!(a, b, "путь {i}: покрытие паттерна ≠ сплошной заливки");
        }
    }
}

/// «Черновик» (Р9) готовую плитку не выбрасывает (S1-49, посадка 3: отказа «R9 плитки» у
/// заливки пути больше нет): страница «шейдинг + плитка» рисуется без «черновика» и в нём
/// одинаково, а плитка — те же 16 квадратов 5 × 5, что сплошная заливка `re f` поверх
/// того же шейдинга (ячейки 10 × 10 от начала страницы, область 20…60).
#[test]
fn draft_keeps_ready_tiling() {
    let shading = t2("/DeviceCMYK", "10 0 90 0", "false false", FL, "");
    let squares: String = (0..4)
        .flat_map(|i| (0..4).map(move |j| format!("{} {} 5 5 re ", 20 + 10 * i, 20 + 10 * j)))
        .collect();
    let solid = sh_page(
        MB,
        &format!("/Sh0 sh 0 1 0 0 k {squares}f"),
        &shading,
        Vec::new(),
        "",
    );
    let mut with_tile = Pdf::new(MB, "/Sh0 sh /Pattern cs /T0 scn 20 20 40 40 re f");
    with_tile.resources = "/Shading << /Sh0 5 0 R >> /Pattern << /T0 6 0 R >>".into();
    with_tile.objects.push(shading.as_bytes().to_vec());
    with_tile.objects.push(stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 \
         /Resources << >>",
        b"0 1 0 0 k 0 0 5 5 re f",
    ));
    let with_tile = with_tile.bytes();
    let hash = |r: &Rendered| plates_hash(&to_gsref(&r.plates));
    let plain = draw(&with_tile, false).expect("плитка рисуется без «черновика»");
    let draft = draw(&with_tile, true).unwrap();
    let squares = draw(&solid, false).unwrap();
    assert_eq!(hash(&plain), hash(&squares), "плитка = 16 квадратов `re f`");
    assert_eq!(
        hash(&plain),
        hash(&draft),
        "«черновик» плитку не выбрасывает"
    );
}

/// Р8: жалоба gs на словарь — отказ до выдачи плоскостей, вид — в отказе; Р11 —
/// `NotReady` «R9 приближённо», в «черновике» нарисовано с `render.shade_approx`.
#[test]
fn refusals_and_approximate_branch() {
    // Функция с 1 выходом на CMYK (случай 8).
    let broken = t2(
        "/DeviceCMYK",
        "10 0 90 0",
        "false false",
        "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>",
        "",
    );
    match draw(&sh_page(MB, "", &broken, Vec::new(), ""), false) {
        Err(Error::NotReady(missing)) => {
            let m = missing.iter().find(|m| m.task == "Ilya").expect("«Илья»");
            assert!(m.kinds.iter().any(|k| k.contains("shading")), "{m:?}");
        }
        other => panic!("ждали NotReady «Илья», вышло {:?}", other.map(|_| ())),
    }
    // Кубическая табличная — ветка Р11 (б), вид «Ос3» (Lab с `Range` по умолчанию готов
    // с S1-28, Р4).
    let cubic = t2("/DeviceCMYK", "10 0 90 0", "false false", "6 0 R", "");
    let page = sh_page(
        MB,
        "",
        &cubic,
        vec![table(&[5], 4, &bump(5, 4), " /Order 3")],
        "",
    );
    match draw(&page, false) {
        Err(Error::NotReady(missing)) => {
            assert!(
                missing.iter().any(|m| m.task == "R9 approximate"),
                "{missing:?}"
            )
        }
        other => panic!(
            "ждали NotReady «R9 приближённо», вышло {:?}",
            other.map(|_| ())
        ),
    }
    let drafted = draw(&page, true).unwrap();
    assert!(
        drafted
            .warnings
            .iter()
            .any(|w| w.code == "render.shade_approx"),
        "{:?}",
        drafted.warnings
    );
    assert!(drafted.plates.planes.iter().any(|p| match &p.samples {
        Samples::U8(v) => v.iter().any(|&x| x != 0),
        Samples::U16(v) => v.iter().any(|&x| x != 0),
    }));
}

/// §7.6: слагаемые §1.1 вне `fixed` (CTM с большими гасящими членами), сумма — на
/// странице. Осевой без `Extend` закрашивает те же пиксели, что тот же шейдинг без
/// такой CTM (ось в устройстве — та же), и без `pdf.gs_limit` (деление не глубже 32).
#[test]
fn huge_terms_cover_like_plain_axis() {
    let shading = t2("/DeviceCMYK", "0 50 0 150", "false false", FL, "");
    let far = sh_page(
        "0 0 200 200",
        "1000000 0 -1000000 1 0 0 cm /Sh0 sh",
        &shading,
        Vec::new(),
        "",
    );
    let plain = sh_page("0 0 200 200", "", &shading, Vec::new(), "");
    let a = draw(&far, false).unwrap();
    let b = draw(&plain, false).unwrap();
    assert!(
        !a.warnings.iter().any(|w| w.code == "pdf.gs_limit"),
        "{:?}",
        a.warnings
    );
    let (ca, cb) = (covered(&a, b"Cyan"), covered(&b, b"Cyan"));
    assert!(cb.iter().any(|&x| x));
    assert_eq!(ca, cb);
}

/// §19.7 п. 2–3 (s76-002), решение координатора по второму кругу (`review.md`): под
/// обтравкой, у которой нижний край рамки `R` выше 0, gs сравнивает рамку в fixed с углами
/// в пикселях и не рисует ничего. Свой рендер рисует по стандарту — те же пиксели, что тот
/// же шейдинг без огромной CTM под той же обтравкой, — и пишет `pdf.by_standard`; без
/// обтравки (рамка от 0, gs рисует) — без него.
#[test]
fn huge_terms_under_clip_by_standard() {
    let shading = t2("/DeviceCMYK", "0 50 0 150", "false false", FL, "");
    let page = |content: &str| sh_page("0 0 200 200", content, &shading, Vec::new(), "");
    let far = draw(
        &page("20 30 100 120 re W n 1000000 0 -1000000 1 0 0 cm /Sh0 sh"),
        false,
    )
    .unwrap();
    let plain = draw(&page("20 30 100 120 re W n /Sh0 sh"), false).unwrap();
    let open = draw(&page("1000000 0 -1000000 1 0 0 cm /Sh0 sh"), false).unwrap();
    let by_standard =
        |r: &ifpdf_render::Rendered| r.warnings.iter().any(|w| w.code == "pdf.by_standard");
    assert!(by_standard(&far), "{:?}", far.warnings);
    assert!(!by_standard(&open), "{:?}", open.warnings);
    let (ca, cb) = (covered(&far, b"Cyan"), covered(&plain, b"Cyan"));
    assert!(cb.iter().any(|&x| x));
    assert_eq!(ca, cb);
}

/// Пластина `name` как уровни 0…255 (пустая — нули).
fn levels(r: &Rendered, name: &[u8]) -> Vec<u8> {
    let n = (r.plates.width * r.plates.height) as usize;
    let plate = r.plates.planes.iter().find(|p| p.name.as_bytes() == name);
    match plate.map(|p| &p.samples) {
        Some(Samples::U8(v)) if v.len() == n => v.clone(),
        Some(Samples::U16(v)) if v.len() == n => v.iter().map(|&x| (x >> 8) as u8).collect(),
        _ => vec![0; n],
    }
}

/// Решение координатора по третьему кругу, п. 7 (`research/26` §20.6): s76 — осевой с
/// огромной CTM под запасным путём §7.6. Рендер сверяется с точной формулой ISO 32000-1
/// §8.7.4.5.3 (t — проекция точки на ось, `Extend` — зажим, Cyan = 0,2 + 0,6·t) до ±1
/// уровня во всех пикселях, центр которых дальше пикселя от края обтравки и от
/// незажатого конца оси; там, где шейдинга нет, — 0. s76-003 и s76-004, где gs рисует
/// вопреки стандарту, — с `pdf.by_standard`; s76-001 (gs = формула ±1) — без него.
///
/// Полный набор в debug идёт минуты (запасной путь делит до тысяч частей): здесь он
/// `#[ignore]` и идёт в release в A-проверках, а в `cargo test` — выборка
/// [`far_terms_by_standard_formula_sample`] (ответ координатора на `stop.md` c90860ac, п. 3).
#[test]
#[ignore]
fn far_terms_by_standard_formula() {
    let failures = far_formula(&["s76-001", "s76-003", "s76-004"], 72, false);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Выборка [`far_terms_by_standard_formula`] для `cargo test` (≈ 6 с в debug): s76-001
/// (без `pdf.by_standard`) и s76-004 (с ним, под обтравкой) при 9 dpi; пиксель — 8 pt, и
/// цвет сверяется с формулой по всему пикселю ±1. Подрезка частей запасного пути как у gs
/// (откат §20.6) даёт у s76-004 10 пикселей не по формуле (`measurements.md` §18).
#[test]
fn far_terms_by_standard_formula_sample() {
    let failures = far_formula(&["s76-001", "s76-004"], 9, true);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Сверка случаев s76 `names` при `dpi` с формулой (`whole_pixel` — допуск по всему
/// пикселю, а не по центру); итог — список расхождений.
fn far_formula(names: &[&str], dpi: u32, whole_pixel: bool) -> Vec<String> {
    let mut failures = Vec::new();
    for case in cases::far() {
        let k = case.name.as_str();
        if !names.contains(&k) {
            continue; // s76-002 под обтравкой с рамкой выше 0 — `huge_terms_under_clip_by_standard`.
        }
        let (cm, axis, extend, clip): ([f64; 6], [f64; 4], [bool; 2], Option<[f64; 4]>) = match k {
            "s76-001" => (
                [1e6, 0.0, -1e6, 1.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 200.0],
                [true, true],
                None,
            ),
            "s76-003" => (
                [1e6, 1e6, -1e6, -999_999.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 200.0],
                [true, true],
                None,
            ),
            _ => (
                [1e6, 1e6, -1e6, -999_999.0, 0.0, 0.0],
                [0.0, 20.0, 0.0, 180.0],
                [false, true],
                Some([35.5, 10.0, 155.5, 160.25]),
            ),
        };
        let r = {
            let doc = open(&case.pdf);
            let page = doc.page(1).unwrap().unwrap();
            render(&doc, &page, &Options::new(dpi)).unwrap()
        };
        let cyan = levels(&r, b"Cyan");
        // Пиксель в единицах страницы.
        let px = 72.0 / f64::from(dpi);
        let (w, h) = (r.plates.width as usize, r.plates.height as usize);
        let [a, b, c, d, e, f] = cm;
        let det = a * d - b * c;
        let [x0, y0, x1, y1] = axis;
        let len2 = (x1 - x0).powi(2) + (y1 - y0).powi(2);
        // t в точке страницы и его изменение на пиксель (по x и y страницы).
        let t_at = |x: f64, y: f64| {
            let u = (d * (x - e) - c * (y - f)) / det;
            let v = (-b * (x - e) + a * (y - f)) / det;
            ((u - x0) * (x1 - x0) + (v - y0) * (y1 - y0)) / len2
        };
        let (gx, gy) = (
            t_at(px, 0.0) - t_at(0.0, 0.0),
            t_at(0.0, px) - t_at(0.0, 0.0),
        );
        let step = gx.abs().max(gy.abs());
        // Разброс t по пикселю вокруг центра: при `whole_pixel` цвет пикселя — формула в
        // любой его точке (крупный пиксель меняет уровень больше чем на 1), иначе — в центре.
        let half = if whole_pixel {
            (gx.abs() + gy.abs()) / 2.0
        } else {
            0.0
        };
        let level = |t: f64| (255.0 * (0.2 + 0.6 * t.clamp(0.0, 1.0))).round() as i32;
        let (mut checked, mut bad) = (0usize, Vec::new());
        for j in 0..h {
            for i in 0..w {
                let (x, y) = ((i as f64 + 0.5) * px, (h as f64 - (j as f64 + 0.5)) * px);
                if let Some([cx0, cy0, cx1, cy1]) = clip {
                    let margin = (x - cx0).min(cx1 - x).min(y - cy0).min(cy1 - y);
                    if margin.abs() < px {
                        continue;
                    }
                    if margin < 0.0 {
                        if cyan[j * w + i] != 0 {
                            bad.push((i, j, cyan[j * w + i], 0));
                        }
                        continue;
                    }
                }
                let t = t_at(x, y);
                let open = (t < 0.0 && !extend[0]) || (t > 1.0 && !extend[1]);
                if (!extend[0] && t.abs() < step) || (!extend[1] && (t - 1.0).abs() < step) {
                    continue;
                }
                let (lo, hi) = if open {
                    (0, 0)
                } else {
                    (level(t - half), level(t + half))
                };
                checked += 1;
                let got = i32::from(cyan[j * w + i]);
                let slack = i32::from(!open);
                if got < lo.min(hi) - slack || got > lo.max(hi) + slack {
                    bad.push((i, j, cyan[j * w + i], level(t)));
                }
            }
        }
        // Не меньше 1 000 проверенных пикселей при 72 dpi — в пересчёте на `dpi`.
        if checked * 72 * 72 <= 1000 * (dpi * dpi) as usize {
            failures.push(format!("{k}: проверено {checked}"));
        }
        if !bad.is_empty() {
            failures.push(format!(
                "{k}: {} пикселей не по формуле, первые: {:?}",
                bad.len(),
                &bad[..bad.len().min(8)]
            ));
        }
        let by_standard = r.warnings.iter().any(|w| w.code == "pdf.by_standard");
        if by_standard != (k != "s76-001") {
            failures.push(format!(
                "{k}: pdf.by_standard {by_standard}: {:?}",
                r.warnings
            ));
        }
    }
    failures
}

/// Шейдинг при включённом компоновщике прозрачности (S1-20, шаг 5г): `sh` и заливка
/// паттерн-шейдингом идут в буфер компоновщика. Без своей прозрачности (`ca` в ресурсах
/// включает компоновщик, рисунок его не берёт) — те же пластины, что без компоновщика; с
/// `ca 0.5` — рисуется (`Ok`, не «шаг 5»).
#[test]
fn shading_in_compositor_equals_plain() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    let gs = " /ExtGState << /G0 << /ca 0.5 >> >>";
    // Заливка путём паттерн-шейдингом: паттерн — объект 5, шейдинг — 6.
    let pattern = |content: &str, ext: &str| {
        let mut pdf = Pdf::new("0 0 200 200", content);
        pdf.resources = format!("/Pattern << /P0 5 0 R >>{ext}");
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.bytes()
    };
    let fill = "/Pattern cs /P0 scn 10 10 180 180 re f";
    let pages = [
        (
            sh_page("0 0 200 200", "/Sh0 sh", &shading, Vec::new(), gs),
            sh_page("0 0 200 200", "/Sh0 sh", &shading, Vec::new(), ""),
            sh_page("0 0 200 200", "/G0 gs /Sh0 sh", &shading, Vec::new(), gs),
        ),
        (
            pattern(fill, gs),
            pattern(fill, ""),
            pattern(&format!("/G0 gs {fill}"), gs),
        ),
    ];
    for (k, (composed, plain, alpha)) in pages.iter().enumerate() {
        let composed = draw(composed, false).unwrap_or_else(|e| panic!("{k}: {e}"));
        let plain = draw(plain, false).unwrap_or_else(|e| panic!("{k}: {e}"));
        assert_eq!(
            plates_hash(&to_gsref(&composed.plates)),
            plates_hash(&to_gsref(&plain.plates)),
            "{k}"
        );
        assert!(draw(alpha, false).is_ok(), "{k}");
    }
}

/// Пластины рендера по именам, 8 бит; невыделенная плоскость — нули.
fn planes8(r: &Rendered) -> Vec<(Vec<u8>, Vec<u8>)> {
    let area = r.plates.width as usize * r.plates.height as usize;
    r.plates
        .planes
        .iter()
        .map(|p| {
            let samples = match &p.samples {
                Samples::U8(v) if v.len() == area => v.clone(),
                Samples::U8(_) => vec![0; area],
                Samples::U16(_) => panic!("ждали 8 бит"),
            };
            (p.name.as_bytes().to_vec(), samples)
        })
        .collect()
}

/// Шейдинги типов 1, 4–7 (S1-19, часть 3) при включённом компоновщике (S1-20, шаг 5г;
/// сведение с частью 3): отрезки всех типов идут в его буфер. Без своей прозрачности
/// (`ca` в ресурсах включает компоновщик, рисунок его не берёт) — те же пластины, что без
/// компоновщика; с `ca 0.5` в белом — половина отсчёта без компоновщика (±1 на
/// округление, Normal: B·(1 − α) + S·α при B = 0), в том числе там, где треугольники и
/// патчи перекрываются: выбивающая группа шейдинга не копит альфу (`research/27` §7.4).
#[test]
fn mesh_in_compositor_equals_plain() {
    let page = |shading: &[u8], objects: &[Vec<u8>], content: &str, ext: &str| {
        let mut pdf = Pdf::new("0 0 200 200", content);
        pdf.resources = format!("/Shading << /Sh0 5 0 R >>{ext}");
        pdf.objects.push(shading.to_vec());
        pdf.objects.extend(objects.iter().cloned());
        pdf.bytes()
    };
    let cm = meshes::cm;
    // Тип 1: функция двух входов (§17, 74).
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 2 copy mul 3 1 roll pop 0 0 }",
    );
    let t1 = b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
               /Matrix [180 0 0 180 10 10] /Function 6 0 R >>"
        .to_vec();
    // Тип 4: два перекрытых треугольника с разными цветами вершин (§17, 80, 88).
    let t4 = meshes::Mesh::cmyk(4).stream(&meshes::triangles(&[
        [
            ((20.0, 20.0), cm(0.0, 1.0)),
            ((180.0, 30.0), cm(1.0, 0.2)),
            ((100.0, 180.0), cm(0.5, 0.0)),
        ],
        [
            ((20.0, 180.0), cm(0.8, 0.1)),
            ((180.0, 170.0), cm(0.1, 0.9)),
            ((100.0, 20.0), cm(0.4, 0.4)),
        ],
    ]));
    // Тип 5: решётка 3 × 3 (§17, 97).
    let lattice: Vec<meshes::Record> = (0..3)
        .map(|j| meshes::Record {
            flag: None,
            points: (0..3)
                .map(|i| (20.0 + 80.0 * f64::from(i), 20.0 + 80.0 * f64::from(j)))
                .collect(),
            colors: (0..3)
                .map(|i| {
                    cm(
                        f64::from((7 * i + 3 * j) % 5) / 4.0,
                        f64::from((3 * i + 5 * j) % 4) / 3.0,
                    )
                })
                .collect(),
        })
        .collect();
    let t5 = meshes::Mesh {
        extra: " /VerticesPerRow 3".into(),
        ..meshes::Mesh::cmyk(5)
    }
    .stream(&lattice);
    // Типы 6, 7: два перекрытых патча, второй — сверху (§17, 99, 109).
    let patches = |kind: u8| {
        let patch = |x0: f64, y0: f64, x1: f64, y1: f64, colors: Vec<Vec<f64>>| {
            let mut points = meshes::rect_points(x0, y0, x1, y1);
            if kind == 7 {
                points.extend(meshes::rect_inner(x0, y0, x1, y1));
            }
            meshes::Record {
                flag: Some(0),
                points,
                colors,
            }
        };
        meshes::Mesh::cmyk(kind).stream(&[
            patch(
                20.0,
                20.0,
                140.0,
                140.0,
                vec![cm(0.0, 0.0), cm(1.0, 0.0), cm(1.0, 1.0), cm(0.0, 1.0)],
            ),
            patch(
                60.0,
                60.0,
                180.0,
                180.0,
                vec![cm(0.2, 0.9), cm(0.9, 0.2), cm(0.5, 0.5), cm(0.1, 0.1)],
            ),
        ])
    };
    let shadings: [(u8, Vec<u8>, Vec<Vec<u8>>); 5] = [
        (1, t1, vec![function]),
        (4, t4, Vec::new()),
        (5, t5, Vec::new()),
        (6, patches(6), Vec::new()),
        (7, patches(7), Vec::new()),
    ];
    let gs = " /ExtGState << /G0 << /ca 0.5 >> >>";
    for (kind, shading, objects) in &shadings {
        let render = |content: &str, ext: &str| {
            draw(&page(shading, objects, content, ext), false)
                .unwrap_or_else(|e| panic!("тип {kind}: {e}"))
        };
        let plain = render("/Sh0 sh", "");
        let composed = render("/Sh0 sh", gs);
        assert_eq!(
            plates_hash(&to_gsref(&composed.plates)),
            plates_hash(&to_gsref(&plain.plates)),
            "тип {kind}"
        );
        let half = render("/G0 gs /Sh0 sh", gs);
        let (plain, half) = (planes8(&plain), planes8(&half));
        assert_eq!(plain.len(), half.len(), "тип {kind}");
        let mut inked = 0usize;
        for ((name, full), (_, part)) in plain.iter().zip(&half) {
            for (i, (&f, &p)) in full.iter().zip(part).enumerate() {
                inked += usize::from(f != 0);
                assert!(
                    (i32::from(p) - i32::from(f) / 2).abs() <= 1,
                    "тип {kind}, {}, отсчёт {i}: без компоновщика {f}, при ca 0.5 {p}",
                    String::from_utf8_lossy(name)
                );
            }
        }
        assert!(inked > 1000, "тип {kind}: краски почти нет ({inked})");
    }
}

/// Обводка текста паттерном-шейдингом под компоновщиком (бриф S1-73 П2, Т4, Т5): рисуется
/// объектом шейдинга без отказа (до П2 — «R10 (S1-20, шаг 5)»), как сплошной цвет; `Tr` 2
/// in the implicit group §11.7.4.4 (`ca` 0.5) draws too (brief S1-85, R4).
#[test]
fn text_stroke_by_shading_in_compositor_draws() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    // Шрифт — объекты 5, 6 (`dots_pdf`); паттерн — 7, его шейдинг — 8.
    let page = |content: &str| {
        let mut pdf = dots_pdf("0 0 200 200", content);
        pdf.resources
            .push_str(" /Pattern << /P0 7 0 R >> /ExtGState << /G0 << /ca 0.5 >> >>");
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 8 0 R >>".to_vec());
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.bytes()
    };
    let text = |pre: &str, stroke: &str, mode: u8| {
        page(&format!(
            "{pre} {stroke} 2 w BT /F1 100 Tf {mode} Tr 20 50 Td (A) Tj ET"
        ))
    };
    // Охват — как у сплошного цвета: сцены d3 = d1 (`text_pattern.rs`); здесь — без
    // отказа (глиф `dots.ttf` при `Tr` 1 не отмечает пикселей и сплошным цветом).
    for mode in [1, 2] {
        if let Err(e) = draw(&text("", "/Pattern CS /P0 SCN", mode), false) {
            panic!("Tr {mode}: {e}");
        }
        assert!(
            draw(&text("", "0 0 0 1 K", mode), false).is_ok(),
            "Tr {mode}"
        );
    }
    for stroke in ["/Pattern CS /P0 SCN", "0 0 0 1 K"] {
        if let Err(e) = draw(&text("/G0 gs", stroke, 2), false) {
            panic!("Tr 2, ca 0.5, {stroke}: {e}");
        }
    }
}

/// `/SM` в `/ExtGState` паттерна вне [0, 1] — `pdf.content`, как у `/SM` в операторе
/// `gs` (ревью диффа части 2, п. 13); в [0, 1] — без него.
#[test]
fn pattern_smoothness_outside_unit_warns() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    let page = |sm: &str| {
        pattern_page(
            "0 0 200 200",
            "/Pattern cs /P0 scn 10 10 180 180 re f",
            &format!(" /ExtGState << /SM {sm} >>"),
            &shading,
        )
    };
    let content = |sm: &str| {
        draw(&page(sm), false)
            .unwrap()
            .warnings
            .iter()
            .any(|w| w.code == "pdf.content" && w.text.contains("/SM"))
    };
    assert!(content("2"));
    assert!(content("-0.5"));
    assert!(!content("0.5"));
}

/// Шейдинг в профиле файла под группой со своим пространством (S1-20, шаг 5г): цвета идут
/// связью группы, связь в пластины берёт только проверка линейности (`research/26` §6.9).
/// Связей на странице столько же при 200 `sh`, сколько при двух (до правки — новая связь
/// на каждый `sh` и `Limit` `links` после 128).
#[test]
fn shading_file_link_once_under_group() {
    // sRGB фикстуры с другим байтом даты создания: профиль файла, не «свой» профиль набора.
    let mut icc = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-color/profiles/sRGB.icc"
    ))
    .unwrap();
    icc[24] ^= 1;
    let shading = t3(
        "[/ICCBased 6 0 R]",
        "20 20 0 30 30 40",
        "false false",
        "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0.5 1] /N 1 >>",
        "",
    );
    let page = |n: usize| {
        let content: String = (0..n)
            .map(|i| {
                format!(
                    "q 1 0 0 1 {} {} cm /Sh0 sh Q\n",
                    (i % 10) * 55,
                    (i / 10) * 40
                )
            })
            .collect();
        let mut pdf = Pdf::new("0 0 595 842", &content);
        pdf.page += " /Group << /S /Transparency /CS /DeviceRGB >>";
        pdf.resources = "/Shading << /Sh0 5 0 R >> /ExtGState << /G0 << /ca 0.5 >> >>".into();
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.objects.push(stream("/N 3", &icc));
        pdf.bytes()
    };
    let few = draw(&page(2), false).unwrap();
    let many = draw(&page(200), false).unwrap_or_else(|e| panic!("{e}"));
    assert!(few.spent.color.links > 0);
    assert_eq!(few.spent.color.links, many.spent.color.links);
}

/// Хеш пластин рендера страницы сетки (обычный режим, 72 dpi).
fn mesh_hash(pdf: &[u8]) -> String {
    let r = draw(pdf, false).expect("рендер сетки");
    plates_hash(&to_gsref(&r.plates))
}

/// Треугольник типа 4 (§17, 80) с цветами вершин `colors`.
fn tri(colors: [Vec<f64>; 3]) -> Vec<meshes::Record> {
    let [a, b, c] = colors;
    meshes::triangles(&[[((20.0, 20.0), a), ((180.0, 30.0), b), ((100.0, 180.0), c)]])
}

/// Indexed у сеток (§10.2): индекс — `trunc` декодированного числа. Код 217 при
/// `Decode [0 2]` и 8 битах — 1,70…: рисуется как индекс 1, не 2.
#[test]
fn mesh_indexed_index_is_truncated() {
    let space = "[/Indexed /DeviceCMYK 2 <00000000 FF000000 00FF0000>]";
    let mesh = |top: f64| meshes::Mesh {
        space: space.into(),
        bpcm: 8,
        cdec: vec![(0.0, top)],
        ..meshes::Mesh::cmyk(4)
    };
    let page = |top: f64, index: f64| {
        let m = mesh(top);
        meshes::sh_page(
            m.stream(&tri([vec![index], vec![index], vec![index]])),
            Vec::new(),
        )
    };
    let fraction = mesh_hash(&page(2.0, 1.7));
    assert_eq!(fraction, mesh_hash(&page(255.0, 1.0)));
    assert_ne!(fraction, mesh_hash(&page(255.0, 2.0)));
}

/// `Decode` сетки короче на пару (замер З2, `measurements.md` §1 и «Часть 3»): компонента
/// без пары — 0, как gs; данные K ≠ 0 при `Decode` без пары K рисуются как K = 0.
#[test]
fn mesh_decode_without_pair_is_zero() {
    let m = meshes::Mesh::cmyk(4);
    let with_k = m.stream(&tri([
        vec![0.2, 0.6, 0.4, 0.8],
        vec![1.0, 0.2, 0.6, 0.8],
        vec![0.5, 0.0, 0.2, 0.8],
    ]));
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);
    let full = b"0 1 0 1 0 1 0 1]";
    let at = find(&with_k, full).expect("Decode");
    let mut short = with_k[..at].to_vec();
    short.extend_from_slice(b"0 1 0 1 0 1]");
    short.extend_from_slice(&with_k[at + full.len()..]);
    let without_k = m.stream(&tri([
        vec![0.2, 0.6, 0.4, 0.0],
        vec![1.0, 0.2, 0.6, 0.0],
        vec![0.5, 0.0, 0.2, 0.0],
    ]));
    assert_eq!(
        mesh_hash(&meshes::sh_page(short, Vec::new())),
        mesh_hash(&meshes::sh_page(without_k, Vec::new()))
    );
}

/// Обводка текста паттерном-шейдингом (`Tr` 1 и 2) рисуется (бриф S1-73 П2, Т1; до П2 —
/// отказ «R9 обводка текста»): та же область, что у сплошного цвета обводки; обводка
/// пути тем же паттерном — тоже.
#[test]
fn text_stroke_by_shading_draws() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    // Шрифт — объекты 5, 6 (`dots_pdf`); паттерн — 7, его шейдинг — 8.
    let page = |content: &str| {
        let mut pdf = dots_pdf("0 0 200 200", content);
        pdf.resources.push_str(" /Pattern << /P0 7 0 R >>");
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 8 0 R >>".to_vec());
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.bytes()
    };
    let text = |stroke: &str, mode: u8| {
        page(&format!(
            "{stroke} 2 w BT /F1 100 Tf {mode} Tr 20 50 Td (A) Tj ET"
        ))
    };
    for mode in [1, 2] {
        let shaded = draw(&text("/Pattern CS /P0 SCN", mode), false)
            .unwrap_or_else(|e| panic!("Tr {mode}: {e}"));
        let solid = draw(&text("1 0 0 0 K", mode), false).expect("сплошной");
        // Глиф `dots.ttf` — одноточечные контуры: охват сверяется на сценах
        // `tests/text_pattern.rs`, здесь — рисование и равенство областей.
        let cyan = covered(&shaded, b"Cyan");
        assert!(
            cyan == covered(&solid, b"Cyan"),
            "Tr {mode}: область ≠ сплошной"
        );
    }
    assert!(draw(&page("/Pattern CS /P0 SCN 10 w 20 20 m 180 180 l S"), false).is_ok());
}

/// Табличная функция `size`, отсчёты `samples` (8 бит), `outputs` выходов, `/Range [0 1 …]`,
/// прочие ключи — `extra`.
fn table(size: &[u32], outputs: usize, samples: &[u8], extra: &str) -> Vec<u8> {
    let domain = vec!["0 1"; size.len()].join(" ");
    let range = vec!["0 1"; outputs].join(" ");
    let size: Vec<String> = size.iter().map(u32::to_string).collect();
    stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [{range}] /Size [{}] /BitsPerSample 8{extra}",
            size.join(" ")
        ),
        samples,
    )
}

/// Отсчёты `n` узлов × `outputs`: горб по первому выходу.
fn bump(n: usize, outputs: usize) -> Vec<u8> {
    (0..n)
        .flat_map(|k| {
            (0..outputs).map(move |j| {
                if j == 0 {
                    [0u8, 200, 90, 255, 30][k % 5]
                } else {
                    0
                }
            })
        })
        .collect()
}

/// Итог обычного рендера: `None` — готово, иначе вид отказа «R9 приближённо».
fn approx_kind(pdf: &[u8]) -> Option<String> {
    match draw(pdf, false) {
        Ok(_) => None,
        Err(Error::NotReady(missing)) => {
            let m = missing
                .iter()
                .find(|m| m.task == "R9 approximate")
                .unwrap_or_else(|| panic!("нет «R9 приближённо»: {missing:?}"));
            Some(m.kinds.join(","))
        }
        Err(e) => panic!("рендер: {e}"),
    }
}

/// S1-28, Р2: кубическая табличная (после правила `Size` < 4) — `NotReady` «R9
/// приближённо» с видом, в том числе внутри сшитой и массива; Ц9 (`Order 1`, 9 выходов)
/// и Ф1 (два входа `Order 1`) готовы.
#[test]
fn lattice_kinds() {
    let axial = |function: &str, objects: Vec<Vec<u8>>| {
        sh_page(
            MB,
            "",
            &t2("/DeviceCMYK", "10 0 90 0", "false false", function, ""),
            objects,
            "",
        )
    };
    let cubic = table(&[5], 4, &bump(5, 4), " /Order 3");
    assert_eq!(
        approx_kind(&axial("6 0 R", vec![cubic.clone()])).as_deref(),
        Some("Os3")
    );
    // Внутри сшитой.
    let stitched = "<< /FunctionType 3 /Domain [0 1] /Functions [6 0 R << /FunctionType 2 \
                    /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>] /Bounds [0.5] \
                    /Encode [0 1 0 1] >>";
    assert_eq!(
        approx_kind(&axial(stitched, vec![cubic.clone()])).as_deref(),
        Some("Os3")
    );
    // В массиве: одна из четырёх.
    let one = table(&[5], 1, &bump(5, 1), " /Order 3");
    let flat = table(&[2], 1, &[0, 0], "");
    assert_eq!(
        approx_kind(&axial(
            "[6 0 R 7 0 R 7 0 R 7 0 R]",
            vec![one.clone(), flat.clone()]
        ))
        .as_deref(),
        Some("Os3")
    );
    // `Encode` не по умолчанию.
    let encoded = table(&[5], 4, &bump(5, 4), " /Order 3 /Encode [0 3]");
    assert_eq!(
        approx_kind(&axial("6 0 R", vec![encoded])).as_deref(),
        Some("Order 3 with Encode")
    );
    // Паттерн.
    let mut pdf = Pdf::new(MB, "/Pattern cs /P0 scn 0 0 100 100 re f");
    pdf.resources = "/Pattern << /P0 5 0 R >>".into();
    pdf.objects
        .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
    pdf.objects
        .push(t2("/DeviceCMYK", "10 0 90 0", "false false", "7 0 R", "").into_bytes());
    pdf.objects.push(cubic.clone());
    assert_eq!(
        approx_kind(&pdf.bytes()).as_deref(),
        Some("pattern with Order 3")
    );
    // Тип 1: два входа `Order 3` — Ф3; `Order 1` — готов (Ф1).
    let type1 = |f: Vec<u8>| {
        let shading = "<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
                       /Matrix [100 0 0 100 0 0] /Function 6 0 R >>";
        sh_page(MB, "", shading, vec![f], "")
    };
    let grid = bump(16, 4);
    assert_eq!(
        approx_kind(&type1(table(&[4, 4], 4, &grid, " /Order 3"))).as_deref(),
        Some("F3")
    );
    assert_eq!(approx_kind(&type1(table(&[4, 4], 4, &grid, ""))), None);
    // Кубика по одному входу из двух (`Size [5 2]`, у второго входа `Size` < 4) — тоже Ф3.
    assert_eq!(
        approx_kind(&type1(table(&[5, 2], 4, &bump(10, 4), " /Order 3"))).as_deref(),
        Some("F3")
    );
    // Сетка 4 с функцией `Order 3` — С3.
    let mesh = meshes::Mesh::with_function(4, "6 0 R");
    let records = meshes::triangles(&[[
        ((10.0, 10.0), vec![0.0]),
        ((90.0, 10.0), vec![1.0]),
        ((50.0, 90.0), vec![0.5]),
    ]]);
    let mut pdf = Pdf::new(MB, "/Sh0 sh");
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects.push(mesh.stream(&records));
    pdf.objects.push(cubic.clone());
    assert_eq!(approx_kind(&pdf.bytes()).as_deref(), Some("C3"));
    // Сетка 6 с функцией `Order 3` — тоже С3.
    let patch = [meshes::Record {
        flag: Some(0),
        points: meshes::rect_points(10.0, 10.0, 90.0, 90.0),
        colors: vec![vec![0.0], vec![0.4], vec![1.0], vec![0.7]],
    }];
    let mut pdf = Pdf::new(MB, "/Sh0 sh");
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects
        .push(meshes::Mesh::with_function(6, "6 0 R").stream(&patch));
    pdf.objects.push(cubic.clone());
    assert_eq!(approx_kind(&pdf.bytes()).as_deref(), Some("C3"));
    // DeviceN на 9 красок: `Order 3` — Ц9-3; `Order 1` — готов (Ц9).
    let names: Vec<String> = (0..9).map(|j| format!("/N9x{j}")).collect();
    let alternate = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1] \
         /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop pop pop pop pop pop pop pop 0 0 0 0 }",
    );
    let devicen = |extra: &str| {
        sh_page(
            MB,
            "",
            &t2(
                &format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", names.join(" ")),
                "10 0 90 0",
                "false false",
                "6 0 R",
                "",
            ),
            vec![table(&[5], 9, &bump(5, 9), extra), alternate.clone()],
            "",
        )
    };
    assert_eq!(approx_kind(&devicen(" /Order 3")).as_deref(), Some("Ts9-3"));
    assert_eq!(approx_kind(&devicen("")), None);
}

/// Свой рендер страницы с осевым шейдингом `space` и функцией типа 2 с концами `c0`, `c1`
/// и ключами `extra`.
fn axial_in(space: &str, c0: &str, c1: &str, extra: &str, objects: Vec<Vec<u8>>) -> Rendered {
    axial_kind(space, c0, c1, extra, objects, None)
}

/// [`axial_in`] с видом S1-50 `kind` в наборе.
fn axial_kind(
    space: &str,
    c0: &str,
    c1: &str,
    extra: &str,
    objects: Vec<Vec<u8>>,
    kind: Option<ColorKind>,
) -> Rendered {
    let function = format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1{extra} >>");
    let shading = t2(space, "10 0 90 0", "false false", &function, "");
    draw_kind(&sh_page(MB, "", &shading, objects, ""), false, kind).unwrap()
}

fn gs_limit(r: &Rendered) -> bool {
    r.warnings.iter().any(|w| w.code == "pdf.gs_limit")
}

/// S1-28 Р4: Lab с `Range` a, b шире [−128, 127] — ограничение в [−128, 127] с
/// `pdf.gs_limit`, нормировка — по `Range` словаря. Рендер = рендер страницы, где функция
/// сама ограничена `/Range` в [−128, 127] (двойник, у gs он не заворачивает), у двойника
/// предупреждения нет; с `Range` словаря [−100, 100] ограничение — по нему, молча.
///
/// S1-50, посадка 2: белая D65 — с видом Ц2 в наборе (Lab как D50, правило gs) всё как
/// прежде; по стандарту (Bradford к D50 после зажима к `Range`) у своего рендера и двойника
/// ещё общий зажим после адаптации к кодированию lcms, а ограничение по `Range` словаря —
/// по-прежнему лишнее предупреждение своего рендера, рендеры равны.
#[test]
fn lab_wide_range_clamps_like_twin() {
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089] /Range [{range}] >>]");
    let hash = |r: &Rendered| plates_hash(&to_gsref(&r.plates));
    let limits = |r: &Rendered| -> std::collections::BTreeSet<String> {
        r.warnings
            .iter()
            .filter(|w| w.code == "pdf.gs_limit")
            .map(|w| w.text.to_string())
            .collect()
    };
    for kind in [Some(ColorKind::LabWhite), None] {
        let wide = lab("-200 200 -200 200");
        let own = axial_kind(&wide, "50 -150 0", "50 150 0", "", Vec::new(), kind);
        let twin = axial_kind(
            &wide,
            "50 -150 0",
            "50 150 0",
            " /Range [0 100 -128 127 -128 127]",
            Vec::new(),
            kind,
        );
        assert_eq!(hash(&own), hash(&twin), "{kind:?}");
        assert!(gs_limit(&own), "{kind:?}: {:?}", own.warnings);
        assert_eq!(
            limits(&own).difference(&limits(&twin)).count(),
            1,
            "{kind:?}: {:?} / {:?}",
            own.warnings,
            twin.warnings
        );
        if kind.is_some() {
            assert!(!gs_limit(&twin), "{:?}", twin.warnings);
        }
        let narrow = lab("-100 100 -100 100");
        let own = axial_kind(&narrow, "50 -150 0", "50 150 0", "", Vec::new(), kind);
        let twin = axial_kind(
            &narrow,
            "50 -150 0",
            "50 150 0",
            " /Range [0 100 -100 100 -100 100]",
            Vec::new(),
            kind,
        );
        assert_eq!(hash(&own), hash(&twin), "{kind:?}");
        assert_eq!(limits(&own), limits(&twin), "{kind:?}");
        if kind.is_some() {
            assert!(!gs_limit(&own), "{:?}", own.warnings);
        }
    }
}

/// S1-28 Р4: ICCBased не на Lab с `Range` шире [0, 1] — ограничение в [0, 1] с
/// `pdf.gs_limit` (`Range` ≠ профиля — молча), нормировка — по `Range` словаря: рендер =
/// рендер двойника с `/Range [0 1 …]` у функции; без выхода за [0, 1] — без предупреждения.
#[test]
fn icc_wide_range_clamps_like_twin() {
    let profile = || vec![stream("/N 3 /Range [0 2 0 2 0 2]", SRGB)];
    let space = "[/ICCBased 6 0 R]";
    let own = axial_in(space, "0 0 0", "2 2 2", "", profile());
    let twin = axial_in(space, "0 0 0", "2 2 2", " /Range [0 1 0 1 0 1]", profile());
    let hash = |r: &Rendered| plates_hash(&to_gsref(&r.plates));
    assert_eq!(hash(&own), hash(&twin));
    assert!(gs_limit(&own), "{:?}", own.warnings);
    assert!(!gs_limit(&twin), "{:?}", twin.warnings);
    let inside = axial_in(space, "0 0 0", "1 1 1", "", profile());
    assert!(!gs_limit(&inside), "{:?}", inside.warnings);
}

/// S1-28 Р4, ICC шире: ограничение в [0, 1] действует не только на цвет вершин (его
/// перевод S1-15 зажимает и сам), но и на деление. При `/SM 0.2` кусок через v = 1 с
/// ограничением — излом функции в пределах допуска, как у двойника с `/Range [0 1 …]` у
/// функции; без ограничения проверка пространства видит 16-битный код за 65535
/// (`research/26` §22.2 п. 2) и делит иначе. Рендер = рендер двойника при 72 и 300 dpi,
/// `Range` словаря [0 2] и [−0.5 1.5].
#[test]
fn icc_wide_range_clamp_drives_division() {
    let at = |range: &str, c0: &str, c1: &str, extra: &str, dpi: u32| {
        let function =
            format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1{extra} >>");
        let shading = t2(
            "[/ICCBased 6 0 R]",
            "10 0 90 0",
            "false false",
            &function,
            "",
        );
        let profile = stream(&format!("/N 3 /Range [{range}]"), SRGB);
        let pdf = sh_page(
            MB,
            "/S1 gs",
            &shading,
            vec![profile],
            " /ExtGState << /S1 << /SM 0.2 >> >>",
        );
        let doc = open(&pdf);
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, &Options::new(dpi)).unwrap()
    };
    let twin = " /Range [0 1 0 1 0 1]";
    for (range, c0, c1) in [
        ("0 2 0 2 0 2", "0 0.2 0.4", "2 1.6 1.2"),
        ("-0.5 1.5 -0.5 1.5 -0.5 1.5", "-0.5 0 1.5", "1.5 1 -0.5"),
    ] {
        for dpi in [72, 300] {
            let own = at(range, c0, c1, "", dpi);
            let tw = at(range, c0, c1, twin, dpi);
            assert_eq!(
                hash_of(&own),
                hash_of(&tw),
                "Range [{range}], {dpi} dpi: рендер ≠ двойнику"
            );
            assert!(gs_limit(&own), "{:?}", own.warnings);
            assert!(!gs_limit(&tw), "{:?}", tw.warnings);
        }
    }
}

/// Страница: паттерн-шейдинг (осевой CMYK, функция с `N 3` — нелинейно) с ключами `ext` в
/// `/ExtGState` паттерна (пусто — без него); `before` и `after` — операторы до и после
/// `scn` (`/S1` — `/SM 0.2` состояния).
fn pattern_with(ext: &str, before: &str, after: &str) -> Vec<u8> {
    let mut pdf = Pdf::new(
        MB,
        &format!("{before} /Pattern cs /P0 scn {after} 0 0 100 100 re f"),
    );
    pdf.resources = "/Pattern << /P0 5 0 R >> /ExtGState << /S1 << /SM 0.2 >> >>".into();
    let ext = if ext.is_empty() {
        String::new()
    } else {
        format!(" /ExtGState << {ext} >>")
    };
    pdf.objects
        .push(format!("<< /PatternType 2 /Shading 6 0 R{ext} >>").into_bytes());
    pdf.objects.push(
        t2(
            "/DeviceCMYK",
            "10 0 90 0",
            "false false",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.5 0 0] /N 3 >>",
            "",
        )
        .into_bytes(),
    );
    pdf.bytes()
}

fn hash_of(r: &Rendered) -> String {
    plates_hash(&to_gsref(&r.plates))
}

/// S1-28 Р5: белый список `/ExtGState` паттерна. Разрешённые ключи (нейтральные значения
/// ключей компоновщика) — как без `/ExtGState`; `/TR /Default` — так же, с `pdf.content`;
/// любой другой ключ или значение — `NotReady` «R9 ExtGState паттерна» с ключом, в
/// «черновике» ключ не действует (`render.shade_approx`).
#[test]
fn pattern_ext_gstate_whitelist() {
    let plain = hash_of(&draw(&pattern_with("", "", ""), false).unwrap());
    for ext in [
        "/Type /ExtGState",
        "/FL 1",
        "/TR /Identity",
        "/TR2 /Identity",
        "/TR2 /Default",
        "/BM /Normal",
        "/CA 1",
        "/ca 1",
        "/SMask /None",
    ] {
        let r = draw(&pattern_with(ext, "", ""), false).unwrap();
        assert_eq!(hash_of(&r), plain, "{ext}");
        assert!(
            !r.warnings.iter().any(|w| w.code == "pdf.content"),
            "{ext}: {:?}",
            r.warnings
        );
    }
    let r = draw(&pattern_with("/TR /Default", "", ""), false).unwrap();
    assert_eq!(hash_of(&r), plain);
    assert!(
        r.warnings.iter().any(|w| w.code == "pdf.content"),
        "{:?}",
        r.warnings
    );
    let f = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2 >>";
    let refused: Vec<(&str, String)> = vec![
        ("TR", format!("/TR {f}")),
        ("TR", format!("/TR [{f} {f} {f} {f}]")),
        ("TR", "/TR /Foo".into()),
        ("TR2", format!("/TR2 {f}")),
        ("TR2", format!("/TR2 [{f} {f} {f} {f}]")),
        ("OP", "/OP true".into()),
        ("op", "/op true".into()),
        ("OPM", "/OPM 1".into()),
        ("BG", format!("/BG {f}")),
        ("BG2", "/BG2 /Default".into()),
        ("UCR", format!("/UCR {f}")),
        ("UCR2", "/UCR2 /Default".into()),
        ("HT", "/HT /Default".into()),
        ("RI", "/RI /Perceptual".into()),
        ("LW", "/LW 2".into()),
        ("LC", "/LC 1".into()),
        ("LJ", "/LJ 1".into()),
        ("ML", "/ML 5".into()),
        ("D", "/D [[3] 0]".into()),
        ("SA", "/SA true".into()),
        ("Font", "/Font [7 0 R 12]".into()),
        ("AIS", "/AIS true".into()),
        ("TK", "/TK false".into()),
        ("Xyz", "/Xyz 1".into()),
    ];
    for (key, ext) in refused {
        let pdf = pattern_with(&ext, "", "");
        match draw(&pdf, false) {
            Err(Error::NotReady(missing)) => {
                let m = missing
                    .iter()
                    .find(|m| m.task == "R9 ExtGState of a pattern")
                    .unwrap_or_else(|| panic!("{ext}: {missing:?}"));
                assert_eq!(m.kinds, [key], "{ext}");
            }
            other => panic!(
                "{ext}: ждали NotReady, вышло {:?}",
                other.map(|r| r.warnings)
            ),
        }
        let drafted = draw(&pdf, true).unwrap();
        assert_eq!(hash_of(&drafted), plain, "{ext}");
        assert!(
            drafted
                .warnings
                .iter()
                .any(|w| w.code == "render.shade_approx"),
            "{ext}: {:?}",
            drafted.warnings
        );
    }
}

/// З5 S1-19 (С11–С14): у паттерна-шейдинга действует только `/SM` его `/ExtGState`
/// (С11 — отличается от умолчания); `/SM 0.2` состояния страницы — ни до `scn` (С12), ни
/// после него (С14) — не действует.
#[test]
fn pattern_ignores_state_smoothness() {
    let hash = |pdf: Vec<u8>| hash_of(&draw(&pdf, false).unwrap());
    let plain = hash(pattern_with("", "", ""));
    assert_ne!(hash(pattern_with("/SM 0.2", "", "")), plain, "С11");
    assert_eq!(hash(pattern_with("", "/S1 gs", "")), plain, "С12");
    assert_eq!(hash(pattern_with("", "", "/S1 gs")), plain, "С14");
}

/// Ревью диффа S1-28, п. 2: Lab с `/Range` не из 4 чисел (и не массивом чисел) — вход
/// битый (ISO 32000-1 §8.6.5.4; gs жалуется и не рисует, `measurements.md` §14): `NotReady`
/// «R9 приближённо», вид «Lab с битым /Range». «Черновик» читает `/Range` так же, как
/// сплошная заливка S1-15 (`Converter::lab_range`: не 4 числа — умолчание [−100, 100]):
/// рендер = рендер того же шейдинга без `/Range`, с `render.shade_approx`.
#[test]
fn lab_broken_range_refused() {
    let page = |range: &str| {
        let space = format!("[/Lab << /WhitePoint [0.9505 1 1.089]{range} >>]");
        let function = "<< /FunctionType 2 /Domain [0 1] /C0 [40 -60 40] /C1 [80 60 -40] /N 1 >>";
        sh_page(
            MB,
            "",
            &t2(&space, "10 0 90 0", "false false", function, ""),
            Vec::new(),
            "",
        )
    };
    let plain = hash_of(&draw(&page(""), false).unwrap());
    assert_eq!(approx_kind(&page(" /Range [-50 50 -50 50]")), None);
    for bad in [
        " /Range [-50 50]",
        " /Range [-50 50 -50 50 0]",
        " /Range 5",
        " /Range [-50 50 /a 50]",
    ] {
        assert_eq!(
            approx_kind(&page(bad)).as_deref(),
            Some("Lab with a broken /Range"),
            "{bad}"
        );
        let draft = draw(&page(bad), true).unwrap();
        assert_eq!(hash_of(&draft), plain, "{bad}");
        assert!(
            draft
                .warnings
                .iter()
                .any(|w| w.code == "render.shade_approx"),
            "{bad}: {:?}",
            draft.warnings
        );
    }
}

/// Ревью диффа S1-28, п. 1 (`measurements.md` §14): Indexed у сетки (тип 4, два сплошных
/// треугольника, таблица ревьюера). База Lab — по стандарту (ISO 32000-1 §8.6.6.3: байт в
/// `/Range` базы): рендер = рендер тех же цветов прямо в Lab, с `pdf.by_standard` (у
/// двойника — без). База ICCBased не на Lab с `/Range` шире [0, 1] — как gs и сплошная
/// заливка S1-15: запись b/255 (= прямые цвета b/255 в sRGB без `/Range`), с
/// `pdf.content`; с `/Range` [0, 1] — без предупреждения. `/Range`, не накрывающий [0, 1]
/// (gs запись не ограничивает, перевод вершины S1-15 зажимает), — `NotReady` с видом.
///
/// S1-50, посадка 2: база Lab D65 — с видом Ц2 в наборе как прежде; по стандарту у обоих
/// рендеров ещё запись Ц2 (счёт > 0), а запись правила Indexed — только у своего.
#[test]
fn mesh_indexed_bases() {
    let warned = |r: &Rendered, code: &str| r.warnings.iter().any(|w| w.code == code);
    let not_lab = |r: &Rendered| {
        r.warnings.iter().any(|w| {
            w.code == "pdf.by_standard" && !w.text.starts_with(ifpdf_render::LAB_BY_STANDARD)
        })
    };
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089]{range} >>]");
    for kind in [Some(ColorKind::LabWhite), None] {
        for (range, a) in [
            ("", (-100.0, 100.0)),
            (" /Range [-128 127 -128 127]", (-128.0, 127.0)),
        ] {
            let (indexed, twin) =
                meshes::indexed_pair(&lab(range), &lab(range), &[(0.0, 100.0), a, a]);
            let own = draw_kind(&meshes::sh_page(indexed, Vec::new()), false, kind).unwrap();
            let twin = draw_kind(&meshes::sh_page(twin, Vec::new()), false, kind).unwrap();
            assert_eq!(hash_of(&own), hash_of(&twin), "Lab{range} {kind:?}");
            assert!(not_lab(&own), "Lab{range} {kind:?}: {:?}", own.warnings);
            assert!(!not_lab(&twin), "{kind:?}: {:?}", twin.warnings);
            if kind.is_some() {
                assert!(!warned(&twin, "pdf.by_standard"), "{:?}", twin.warnings);
            } else {
                for r in [&own, &twin] {
                    let lab_white = r.spent.color_gs_differs[ColorKind::LabWhite.index()];
                    assert!(lab_white > 0, "Lab{range}: {:?}", r.spent.color_gs_differs);
                }
            }
        }
    }
    let plain = "[/ICCBased 7 0 R]";
    let unit = [(0.0, 1.0); 3];
    let profiles = |range: &str| {
        vec![
            stream(&format!("/N 3 /Range [{range}]"), SRGB),
            stream("/N 3", SRGB),
        ]
    };
    for range in ["0.2 0.8 0.2 0.8 0.2 0.8", "0 2 0 0.5 0 1"] {
        let (indexed, _) = meshes::indexed_pair("[/ICCBased 6 0 R]", plain, &unit);
        assert_eq!(
            approx_kind(&meshes::sh_page(indexed, profiles(range))).as_deref(),
            Some("Indexed with an ICCBased base: /Range is narrower than [0, 1]"),
            "ICC {range}"
        );
    }
    for range in ["0 2 0 2 0 2", "-0.5 1.5 0 1 0 3"] {
        let (indexed, twin) = meshes::indexed_pair("[/ICCBased 6 0 R]", plain, &unit);
        let own = draw(&meshes::sh_page(indexed, profiles(range)), false).unwrap();
        let twin = draw(&meshes::sh_page(twin, profiles(range)), false).unwrap();
        assert_eq!(hash_of(&own), hash_of(&twin), "ICC {range}");
        assert!(
            warned(&own, "pdf.content"),
            "ICC {range}: {:?}",
            own.warnings
        );
        assert!(
            !warned(&own, "pdf.gs_limit"),
            "ICC {range}: {:?}",
            own.warnings
        );
    }
    let (indexed, _) = meshes::indexed_pair("[/ICCBased 6 0 R]", plain, &unit);
    let own = draw(&meshes::sh_page(indexed, vec![stream("/N 3", SRGB)]), false).unwrap();
    assert!(own.warnings.is_empty(), "{:?}", own.warnings);
}

/// Ревью диффа S1-28, п. 3 (`measurements.md` §14): в мягкой маске (`/S /Luminosity`,
/// группа `/CS /DeviceGray`) Lab — готов (в том числе `/Range` шире ±128), ICCBased не на
/// Lab с `/Range` за [0, 1] — `NotReady` «R9 приближённо» с видом (свой ≠ gs двойника);
/// с `/Range` внутри [0, 1] — готов.
#[test]
fn shading_in_soft_mask_kinds() {
    let masked = |space: &str, c0: &str, c1: &str, profile: Option<Vec<u8>>| {
        let mut pdf = Pdf::new(MB, "/M0 gs 0 0 0 1 k 0 0 100 100 re f");
        pdf.resources =
            "/ExtGState << /M0 << /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >> >>".into();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency \
             /CS /DeviceGray >> /Resources << /Shading << /Sh0 6 0 R >> >>",
            b"/Sh0 sh",
        ));
        let f = format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>");
        pdf.objects
            .push(t2(space, "10 0 90 0", "false false", &f, "").into_bytes());
        pdf.objects.extend(profile);
        pdf.bytes()
    };
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089] /Range [{range}] >>]");
    assert_eq!(
        approx_kind(&masked(
            &lab("-100 100 -100 100"),
            "90 -60 40",
            "30 60 -40",
            None
        )),
        None
    );
    assert_eq!(
        approx_kind(&masked(
            &lab("-200 200 -200 200"),
            "50 -150 0",
            "50 150 0",
            None
        )),
        None
    );
    let icc = |range: &str| Some(stream(&format!("/N 3 /Range [{range}]"), SRGB));
    for range in ["0 2 0 2 0 2", "-0.5 1 0 1 0 1"] {
        assert_eq!(
            approx_kind(&masked(
                "[/ICCBased 7 0 R]",
                "0 0.2 0.8",
                "0.9 0.9 0",
                icc(range)
            ))
            .as_deref(),
            Some("ICC with a Range outside [0, 1] in a soft mask"),
            "{range}"
        );
    }
    assert_eq!(
        approx_kind(&masked(
            "[/ICCBased 7 0 R]",
            "0.3 0.2 0.8",
            "0.6 0.5 0.4",
            icc("0.2 0.8 0.2 0.8 0.2 0.8")
        )),
        None
    );
}

/// Ревью диффа S1-28, п. 8 (`measurements.md` §9): значение функции в вершине сетки типа 5
/// вне [0, 1] — ограничение по стандарту (ISO 32000-1 табл. 83); `pdf.by_standard` — у
/// DeviceCMYK (gs значение не ограничивает и заворачивает), у DeviceGray и DeviceRGB — нет
/// (перевод в устройство зажимает сам, разницы с gs нет).
#[test]
fn mesh_vertex_limit_warns_where_visible() {
    for (space, c1, warn) in [
        ("/DeviceCMYK", "1.5 0 0 0", true),
        ("/DeviceRGB", "1.5 0 0", false),
        ("/DeviceGray", "1.5", false),
    ] {
        let zeros = vec!["0"; c1.split(' ').count()].join(" ");
        let f = format!("<< /FunctionType 2 /Domain [0 1] /C0 [{zeros}] /C1 [{c1}] /N 1 >>");
        let mut m = meshes::Mesh::with_function(5, &f);
        m.space = space.into();
        m.extra = " /VerticesPerRow 2".into();
        let row = |y: f64, a: f64, b: f64| meshes::Record {
            flag: None,
            points: vec![(20.0, y), (180.0, y)],
            colors: vec![vec![a], vec![b]],
        };
        let pdf = meshes::sh_page(
            m.stream(&[row(20.0, 0.0, 0.5), row(180.0, 0.7, 1.0)]),
            Vec::new(),
        );
        let r = draw(&pdf, false).unwrap();
        // Записи вида Ц1 (бриф S1-50, посадка 1: DeviceGray шейдинга — K = 1 − g, событие
        // по таблице функции) — не о пределе вершин: здесь не считаются.
        let gray = |t: &str| {
            t.starts_with(ifpdf_render::GRAY_BY_STANDARD)
                || t.starts_with(ifpdf_render::GRAY_FIRST_BY_STANDARD)
        };
        assert_eq!(
            r.warnings
                .iter()
                .any(|w| w.code == "pdf.by_standard" && !gray(&w.text)),
            warn,
            "{space}: {:?}",
            r.warnings
        );
    }
}

// S1-70, снимок страниц (`docs/tasks/S1-70/design.md` §3): 2 000 случайных страниц
// шейдингов типов 2, 3, 4–7 с поворотом CTM и обтравкой, 8 и 16 бит, малое разрешение, и
// 200 страниц дальнего пути (§7.6); рендер по стандарту и в режиме gs, выход — пластины и
// записи. Сверка двух выходов — классы отличий (решение 2026-11-27 об эталоне: краевой
// пиксель или ±1 уровень). Пути — из переменных окружения, тесты `#[ignore]`.

/// Splitmix64 снимка: закреплённое зерно — те же входы.
struct SnapRng(u64);

impl SnapRng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> usize {
        (self.next() % n) as usize
    }

    /// Равномерно в [a, b).
    fn f(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * ((self.next() >> 11) as f64 / (1u64 << 53) as f64)
    }
}

fn snap_dir(var: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var(var).unwrap_or_else(|_| panic!("нет {var}")))
}

fn snap_num(v: f64) -> String {
    format!("{v:.4}")
}

/// Функция типа 2 CMYK со случайными концами и показателем.
fn snap_function(g: &mut SnapRng) -> String {
    let c: Vec<String> = (0..8).map(|_| snap_num(g.f(0.0, 1.0))).collect();
    let n = ["1", "2", "0.5"][g.below(3)];
    format!(
        "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N {n} >>",
        c[..4].join(" "),
        c[4..].join(" ")
    )
}

fn snap_color(g: &mut SnapRng, func: bool) -> Vec<f64> {
    if func {
        vec![g.f(0.0, 1.0)]
    } else {
        (0..4).map(|_| g.f(0.0, 1.0)).collect()
    }
}

/// Сетка типа 4–7: случайные треугольники, решётка с дрожью, патчи-прямоугольники с дрожью
/// контрольных точек; цвета CMYK или параметр функции.
fn snap_mesh(g: &mut SnapRng, kind: u8) -> Vec<u8> {
    let func = g.below(3) == 0;
    let mut mesh = if func {
        meshes::Mesh::with_function(kind, &snap_function(g))
    } else {
        meshes::Mesh::cmyk(kind)
    };
    let mut records = Vec::new();
    match kind {
        4 => {
            for _ in 0..3 * (1 + g.below(4)) {
                records.push(meshes::Record {
                    flag: Some(0),
                    points: vec![(g.f(0.0, 255.0), g.f(0.0, 255.0))],
                    colors: vec![snap_color(g, func)],
                });
            }
        }
        5 => {
            let (cols, rows) = (2 + g.below(3), 2 + g.below(3));
            mesh.extra = format!(" /VerticesPerRow {cols}");
            let (mut points, mut colors) = (Vec::new(), Vec::new());
            for r in 0..rows {
                for c in 0..cols {
                    let x = 10.0 + 180.0 * c as f64 / (cols - 1) as f64 + g.f(-15.0, 15.0);
                    let y = 10.0 + 180.0 * r as f64 / (rows - 1) as f64 + g.f(-15.0, 15.0);
                    points.push((x.clamp(0.0, 255.0), y.clamp(0.0, 255.0)));
                    colors.push(snap_color(g, func));
                }
            }
            records.push(meshes::Record {
                flag: None,
                points,
                colors,
            });
        }
        _ => {
            for _ in 0..1 + g.below(3) {
                let (x0, y0) = (g.f(0.0, 150.0), g.f(0.0, 150.0));
                let (x1, y1) = (x0 + g.f(10.0, 100.0), y0 + g.f(10.0, 100.0));
                let mut points = meshes::rect_points(x0, y0, x1, y1);
                if kind == 7 {
                    points.extend(meshes::rect_inner(x0, y0, x1, y1));
                }
                let j = g.f(0.0, 30.0);
                for p in &mut points {
                    p.0 = (p.0 + g.f(-j, j)).clamp(0.0, 255.0);
                    p.1 = (p.1 + g.f(-j, j)).clamp(0.0, 255.0);
                }
                let colors = (0..4).map(|_| snap_color(g, func)).collect();
                records.push(meshes::Record {
                    flag: Some(0),
                    points,
                    colors,
                });
            }
        }
    }
    mesh.stream(&records)
}

fn snap_shading(g: &mut SnapRng, kind: u8) -> Vec<u8> {
    let ext = ["false false", "true false", "false true", "true true"][g.below(4)];
    match kind {
        2 => {
            let c: Vec<String> = (0..4).map(|_| snap_num(g.f(-50.0, 250.0))).collect();
            t2("/DeviceCMYK", &c.join(" "), ext, &snap_function(g), "").into_bytes()
        }
        3 => {
            let c: Vec<String> = [
                (-20.0, 220.0),
                (-20.0, 220.0),
                (0.0, 60.0),
                (-20.0, 220.0),
                (-20.0, 220.0),
                (0.0, 150.0),
            ]
            .iter()
            .map(|&(a, b)| snap_num(g.f(a, b)))
            .collect();
            t3("/DeviceCMYK", &c.join(" "), ext, &snap_function(g), "").into_bytes()
        }
        _ => snap_mesh(g, kind),
    }
}

fn snap_clip(g: &mut SnapRng) -> String {
    let c: Vec<String> = [(-20.0, 150.0), (-20.0, 150.0), (5.0, 150.0), (5.0, 150.0)]
        .iter()
        .map(|&(a, b)| snap_num(g.f(a, b)))
        .collect();
    format!("{} re W n ", c.join(" "))
}

/// Обтравка до CTM, поворот с масштабом вокруг центра страницы, обтравка после.
fn snap_env(g: &mut SnapRng) -> String {
    let mut env = String::new();
    if g.below(2) == 0 {
        env += &snap_clip(g);
    }
    if g.below(3) != 0 {
        let a = if g.below(3) == 0 {
            g.below(4) as f64 * std::f64::consts::FRAC_PI_2
        } else {
            g.f(0.0, std::f64::consts::TAU)
        };
        let s = g.f(0.5, 2.0);
        let (c, sn) = (s * a.cos(), s * a.sin());
        let (tx, ty) = (
            100.0 - 100.0 * c + 100.0 * sn,
            100.0 - 100.0 * sn - 100.0 * c,
        );
        let m = [c, sn, -sn, c, tx, ty].map(snap_num);
        env += &format!("{} cm ", m.join(" "));
    }
    if g.below(3) == 0 {
        env += &snap_clip(g);
    }
    env
}

fn snap_pdf(content: &str, shading: Vec<u8>) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 200 200", content);
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects.push(shading);
    pdf.bytes()
}

/// Дальний путь: осевой при CTM `[s b −s d 0 0]` (как s76 и `huge_terms_*`), s от 10⁴ до
/// 2·10⁷ (прежний код при больших s идёт минуты на страницу), с обтравкой и без.
fn snap_far(g: &mut SnapRng) -> Vec<u8> {
    let s = 10f64.powf(g.f(4.0, 7.3)).round();
    snap_far_at(g, s)
}

/// Страница дальнего пути при масштабе `s`.
fn snap_far_at(g: &mut SnapRng, s: f64) -> Vec<u8> {
    let cm = match g.below(3) {
        0 => [s, 0.0, -s, 1.0],
        1 => [s, s, -s, -(s - 1.0)],
        _ => [s, g.below(2) as f64, -s, 1.0 + g.below(2) as f64],
    };
    let x = |g: &mut SnapRng| snap_num(g.f(-2.0, 2.0));
    let y = |g: &mut SnapRng| snap_num(g.f(-20.0, 220.0));
    let axis = format!("{} {} {} {}", x(g), y(g), x(g), y(g));
    let ext = ["false false", "true false", "false true", "true true"][g.below(4)];
    let function = if g.below(2) == 0 {
        cases::FL.to_string()
    } else {
        snap_function(g)
    };
    let clip = if g.below(2) == 0 {
        snap_clip(g)
    } else {
        String::new()
    };
    let content = format!(
        "{clip}{} {} {} {} 0 0 cm /Sh0 sh",
        cm[0], cm[1], cm[2], cm[3]
    );
    snap_pdf(
        &content,
        t2("/DeviceCMYK", &axis, ext, &function, "").into_bytes(),
    )
}

/// Генератор входов: `pages/p<n>_t<тип>_d<dpi>_b<бит>.pdf` (2 000) и
/// `far/f<n>_d<dpi>_b<бит>.pdf` (200).
#[test]
#[ignore]
fn snap_pages_inputs() {
    let root = snap_dir("SNAP_IN");
    let (pages, far) = (root.join("pages"), root.join("far"));
    std::fs::create_dir_all(&pages).unwrap();
    std::fs::create_dir_all(&far).unwrap();
    let mut g = SnapRng(0x5170_0003);
    for i in 0..2000 {
        let kind = [2u8, 3, 4, 5, 6, 7][g.below(6)];
        let env = snap_env(&mut g);
        let pdf = snap_pdf(&format!("q {env}/Sh0 sh Q"), snap_shading(&mut g, kind));
        let dpi = [9, 18, 24, 36, 50][g.below(5)];
        let bits = [8, 16][g.below(2)];
        let name = format!("p{i:04}_t{kind}_d{dpi}_b{bits}.pdf");
        std::fs::write(pages.join(name), pdf).unwrap();
    }
    for i in 0..200 {
        let pdf = snap_far(&mut g);
        let dpi = [9, 18, 36][g.below(3)];
        let bits = [8, 16][g.below(2)];
        std::fs::write(far.join(format!("f{i:03}_d{dpi}_b{bits}.pdf")), pdf).unwrap();
    }
}

/// Выход страницы: `err …`, или `ok W H`, пластины (`plane имя байт-на-отсчёт длина` и
/// отсчёты LE) и записи (`warn …`).
fn snap_render(pdf: &[u8], dpi: u32, sixteen: bool, gs: bool) -> Vec<u8> {
    let mut o = Options::new(dpi);
    if sixteen {
        o.bits = ifpdf_render::Bits::Sixteen;
    }
    o.gs_mode = gs;
    o.threads = 1;
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    let mut out = Vec::new();
    match render(&doc, &page, &o) {
        Err(e) => out.extend_from_slice(format!("err {e:?}\n").as_bytes()),
        Ok(r) => {
            out.extend_from_slice(
                format!("ok {} {}\n", r.plates.width, r.plates.height).as_bytes(),
            );
            for p in &r.plates.planes {
                let (wide, bytes): (u8, Vec<u8>) = match &p.samples {
                    Samples::U8(v) => (1, v.clone()),
                    Samples::U16(v) => (2, v.iter().flat_map(|x| x.to_le_bytes()).collect()),
                };
                let name = String::from_utf8_lossy(p.name.as_bytes()).into_owned();
                out.extend_from_slice(format!("plane {name} {wide} {}\n", bytes.len()).as_bytes());
                out.extend_from_slice(&bytes);
                out.push(b'\n');
            }
            for w in &r.warnings {
                out.extend_from_slice(format!("warn {w:?}\n").as_bytes());
            }
        }
    }
    out
}

/// Рендер всех входов `$SNAP_IN` в `$SNAP_OUT` (`<имя>.std.bin`, `<имя>.gs.bin`);
/// `$SNAP_SET` — только `pages` или `far`, `$SNAP_THREADS` — потоков (4).
#[test]
#[ignore]
fn snap_pages() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (input, output) = (snap_dir("SNAP_IN"), snap_dir("SNAP_OUT"));
    let only = std::env::var("SNAP_SET").ok();
    let mut jobs = Vec::new();
    for set in ["pages", "far"] {
        if only.as_deref().is_some_and(|o| o != set) {
            continue;
        }
        let Ok(list) = std::fs::read_dir(input.join(set)) else {
            continue;
        };
        std::fs::create_dir_all(output.join(set)).unwrap();
        let mut names: Vec<_> = list.map(|e| e.unwrap().path()).collect();
        names.sort();
        jobs.extend(names.into_iter().map(|p| (set, p)));
    }
    let threads = std::env::var("SNAP_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4);
    let next = AtomicUsize::new(0);
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some((set, path)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let stem = path.file_stem().unwrap().to_str().unwrap();
                    let field = |c: char| {
                        stem.split('_')
                            .find_map(|f| f.strip_prefix(c)?.parse::<u32>().ok())
                            .unwrap()
                    };
                    let (dpi, bits) = (field('d'), field('b'));
                    let pdf = std::fs::read(path).unwrap();
                    for (mode, gs) in [("std", false), ("gs", true)] {
                        let t = std::time::Instant::now();
                        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            snap_render(&pdf, dpi, bits == 16, gs)
                        }))
                        .unwrap_or_else(|_| b"panic\n".to_vec());
                        let file = output.join(set).join(format!("{stem}.{mode}.bin"));
                        std::fs::write(file, out).unwrap();
                        let ms = t.elapsed().as_millis();
                        if ms > 5000 {
                            eprintln!("{stem}.{mode}: {ms} мс");
                        }
                    }
                }
            });
        }
    });
    std::panic::set_hook(hook);
}

/// Разобранный выход страницы.
struct SnapOut {
    head: String,
    planes: Vec<(String, usize, Vec<u8>)>,
    warns: Vec<String>,
}

fn snap_parse(b: &[u8]) -> SnapOut {
    let mut i = 0;
    let line = |i: &mut usize| {
        let e = b[*i..]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(b.len(), |p| *i + p);
        let s = String::from_utf8_lossy(&b[*i..e]).into_owned();
        *i = (e + 1).min(b.len());
        s
    };
    let head = line(&mut i);
    let (mut planes, mut warns) = (Vec::new(), Vec::new());
    while i < b.len() {
        let l = line(&mut i);
        if let Some(rest) = l.strip_prefix("plane ") {
            let mut it = rest.rsplitn(3, ' ');
            let len: usize = it.next().unwrap().parse().unwrap();
            let wide: usize = it.next().unwrap().parse().unwrap();
            let name = it.next().unwrap().to_string();
            planes.push((name, wide, b[i..i + len].to_vec()));
            i += len + 1;
        } else {
            warns.push(l);
        }
    }
    SnapOut {
        head,
        planes,
        warns,
    }
}

/// Отсчёт `k` пластины в единицах 8 бит ×257 (16 бит — как есть).
fn snap_sample(p: &(String, usize, Vec<u8>), k: usize) -> i64 {
    if p.1 == 2 {
        i64::from(u16::from_le_bytes([p.2[2 * k], p.2[2 * k + 1]]))
    } else {
        i64::from(p.2[k]) * 257
    }
}

/// Сверка `$SNAP_BEFORE` с `$SNAP_OUT` по каждому выходу: пиксели равные, отличные на
/// ±1 уровень (≤ 257 в 16 битах), краевые (у края закрашенного в одном из выходов) и
/// прочие; наибольшая разница; отличие записей. Итог — `$SNAP_OUT/compare.txt`.
#[test]
#[ignore]
fn snap_pages_compare() {
    let (before, after) = (snap_dir("SNAP_BEFORE"), snap_dir("SNAP_OUT"));
    let mut report = String::new();
    // Выходов, равных побайтно, с отличием, пикселей ±1, краевых, прочих; записей.
    let mut total = [0u64; 7];
    for set in ["pages", "far"] {
        let Ok(list) = std::fs::read_dir(before.join(set)) else {
            continue;
        };
        let mut names: Vec<_> = list.map(|e| e.unwrap().file_name()).collect();
        names.sort();
        for name in names {
            let a = std::fs::read(before.join(set).join(&name)).unwrap();
            let b = std::fs::read(after.join(set).join(&name)).unwrap_or_default();
            total[0] += 1;
            if a == b {
                total[1] += 1;
                continue;
            }
            total[2] += 1;
            let (pa, pb) = (snap_parse(&a), snap_parse(&b));
            let label = format!("{set}/{}", name.to_string_lossy());
            if pa.head != pb.head || !pa.head.starts_with("ok ") {
                report += &format!("{label}: голова «{}» → «{}»\n", pa.head, pb.head);
                total[5] += 1;
                continue;
            }
            let dims: Vec<usize> = pa.head[3..]
                .split(' ')
                .map(|v| v.parse().unwrap())
                .collect();
            let (w, h) = (dims[0], dims[1]);
            let mut names: Vec<&String> =
                pa.planes.iter().chain(&pb.planes).map(|p| &p.0).collect();
            names.sort();
            names.dedup();
            let get = |o: &SnapOut, n: &String, k: usize| {
                o.planes
                    .iter()
                    .find(|p| &p.0 == n)
                    .map_or(0, |p| snap_sample(p, k))
            };
            let cov = |o: &SnapOut, k: usize| names.iter().any(|n| get(o, n, k) != 0);
            let (ca, cb): (Vec<bool>, Vec<bool>) =
                (0..w * h).map(|k| (cov(&pa, k), cov(&pb, k))).unzip();
            let edge = |k: usize| {
                let (x, y) = ((k % w) as i64, (k / w) as i64);
                ca[k] != cb[k]
                    || (-1..=1).any(|dy| {
                        (-1..=1).any(|dx| {
                            let (nx, ny) = (x + dx, y + dy);
                            if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                                return false;
                            }
                            let q = ny as usize * w + nx as usize;
                            ca[q] != ca[k] || cb[q] != cb[k]
                        })
                    })
            };
            let (mut one, mut edges, mut other, mut max) = (0u64, 0u64, 0u64, 0i64);
            for k in 0..w * h {
                let d = names
                    .iter()
                    .map(|n| (get(&pa, n, k) - get(&pb, n, k)).abs())
                    .max()
                    .unwrap_or(0);
                if d == 0 {
                    continue;
                }
                max = max.max(d);
                if d <= 257 {
                    one += 1;
                } else if edge(k) {
                    edges += 1;
                } else {
                    other += 1;
                }
            }
            let warns = pa.warns != pb.warns;
            total[3] += one;
            total[4] += edges;
            total[5] += other;
            total[6] += u64::from(warns);
            report += &format!(
                "{label}: ±1 {one}, краевых {edges}, прочих {other}, наиб. {max}{}\n",
                if warns {
                    ", записи отличны"
                } else {
                    ""
                }
            );
        }
    }
    let head = format!(
        "выходов {}, равных {}, отличных {}; пикселей ±1 {}, краевых {}, прочих {}; \
         выходов с другими записями {}\n",
        total[0], total[1], total[2], total[3], total[4], total[5], total[6]
    );
    print!("{head}");
    std::fs::write(after.join("compare.txt"), head + &report).unwrap();
}

/// Решения координатора (`review.md`, вопросы `stop.md` третьего и четвёртого заходов):
/// дальний путь при s от 2·10⁷ до 10¹² — только новым кодом, без сверки с «до». Пять страниц
/// `far5/w<n>_d<dpi>_b<бит>.pdf`, s = 2·10⁷, 10⁸, 10⁹, 10¹⁰, 10¹².
#[test]
#[ignore]
fn snap_far_wide_inputs() {
    let dir = snap_dir("SNAP_IN").join("far5");
    std::fs::create_dir_all(&dir).unwrap();
    let mut g = SnapRng(0x5170_0005);
    for (i, s) in [2e7, 1e8, 1e9, 1e10, 1e12].into_iter().enumerate() {
        let pdf = snap_far_at(&mut g, s);
        let dpi = [9, 18, 36][g.below(3)];
        let bits = [8, 16][g.below(2)];
        std::fs::write(dir.join(format!("w{i:02}_d{dpi}_b{bits}.pdf")), pdf).unwrap();
    }
}

/// Исход страниц `$SNAP_IN/far5/` в режимах `$SNAP_MODE` (`std`, `gs`; нет — оба): время,
/// `panic`, `err …`, `drawn` или `empty`, записи `pdf.gs_limit` и `pdf.by_standard`; сторож —
/// `$SNAP_WATCH` секунд на рендер (нет — 60; дольше — `hang`). Итог — `$SNAP_OUT/far5.txt` и
/// счёт исходов.
#[test]
#[ignore]
fn snap_far_wide() {
    let (input, output) = (snap_dir("SNAP_IN").join("far5"), snap_dir("SNAP_OUT"));
    let only = std::env::var("SNAP_MODE").ok();
    let watch = std::env::var("SNAP_WATCH")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(60);
    std::fs::create_dir_all(&output).unwrap();
    let mut names: Vec<_> = std::fs::read_dir(&input)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    names.sort();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let mut report = String::new();
    let mut count = std::collections::BTreeMap::<String, u32>::new();
    let mut slowest = 0u128;
    for path in names {
        let stem = path.file_stem().unwrap().to_str().unwrap().to_string();
        let field = |c: char| {
            stem.split('_')
                .find_map(|f| f.strip_prefix(c)?.parse::<u32>().ok())
                .unwrap()
        };
        let (dpi, bits) = (field('d'), field('b'));
        let pdf = std::fs::read(&path).unwrap();
        for (mode, gs) in [("std", false), ("gs", true)] {
            if only.as_deref().is_some_and(|m| m != mode) {
                continue;
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let pdf = pdf.clone();
            let t = std::time::Instant::now();
            std::thread::spawn(move || {
                let out = std::panic::catch_unwind(|| {
                    let mut o = Options::new(dpi);
                    if bits == 16 {
                        o.bits = ifpdf_render::Bits::Sixteen;
                    }
                    o.gs_mode = gs;
                    o.threads = 1;
                    let doc = open(&pdf);
                    let page = doc.page(1).unwrap().unwrap();
                    match render(&doc, &page, &o) {
                        Err(Error::Limit { what, .. }) => format!("err Limit({what})"),
                        Err(e) => format!("err {e:?}"),
                        Ok(r) => {
                            let drawn = r.plates.planes.iter().any(|p| match &p.samples {
                                Samples::U8(v) => v.iter().any(|&x| x != 0),
                                Samples::U16(v) => v.iter().any(|&x| x != 0),
                            });
                            let mut s = if drawn { "drawn" } else { "empty" }.to_string();
                            for code in ["pdf.gs_limit", "pdf.by_standard"] {
                                if r.warnings.iter().any(|w| w.code == code) {
                                    s += &format!(" {code}");
                                }
                            }
                            s
                        }
                    }
                })
                .unwrap_or_else(|_| "panic".to_string());
                let _ = tx.send(out);
            });
            let out = rx
                .recv_timeout(std::time::Duration::from_secs(watch))
                .unwrap_or_else(|_| "hang".to_string());
            let ms = t.elapsed().as_millis();
            slowest = slowest.max(ms);
            *count.entry(format!("{mode} {out}")).or_default() += 1;
            report += &format!("{stem}.{mode} {ms} мс {out}\n");
        }
    }
    std::panic::set_hook(hook);
    let mut head = format!("наибольшее время {slowest} мс\n");
    for (k, v) in &count {
        head += &format!("{v} × {k}\n");
    }
    print!("{head}");
    std::fs::write(output.join("far5.txt"), head + &report).unwrap();
}

/// Ревью диффа S1-70, п. 3: страницы для исключения зон подрезки сплошного куска рамкой
/// (`research/26` §20.2 п. 5), редкого на случайных страницах снимка: оба ребра полосы
/// уходят влево, левое пересекает левую вертикаль рамки и положе 1 : 128. Осевой (тип 2)
/// с осью поперёк почти горизонтальных полос и радиальный (тип 3) с низом или верхом
/// окружностей у левого края страницы; CTM — поворот на 0° или 180° с наклоном
/// tg θ = ±1/k (k от 130 до 4 000) и масштабом вокруг центра страницы; края страницы
/// (иногда обтравки) пересекают куски. Входы — `$SNAP_IN/pages/q<n>_t<тип>_d<dpi>_b<бит>.pdf`;
/// рендер и сверка — [`snap_pages`], [`snap_pages_compare`].
#[test]
#[ignore]
fn snap_frame_inputs() {
    let pages = snap_dir("SNAP_IN").join("pages");
    std::fs::create_dir_all(&pages).unwrap();
    let mut g = SnapRng(0x5170_0008);
    for i in 0..1500 {
        let kind = [2u8, 3][g.below(2)];
        let flip = g.below(2) == 1;
        let k = 10f64.powf(g.f(130f64.log10(), 4000f64.log10()));
        let sign = if g.below(2) == 0 { 1.0 } else { -1.0 };
        let a = if flip { std::f64::consts::PI } else { 0.0 } + sign * (1.0 / k).atan();
        let s = g.f(0.8, 1.6);
        let (c, sn) = (s * a.cos(), s * a.sin());
        let (tx, ty) = (
            100.0 - 100.0 * c + 100.0 * sn,
            100.0 - 100.0 * sn - 100.0 * c,
        );
        let m = [c, sn, -sn, c, tx, ty].map(snap_num).join(" ");
        // Левый край страницы до CTM.
        let edge = if flip {
            100.0 + 100.0 / s
        } else {
            100.0 - 100.0 / s
        };
        let ext = ["false false", "true false", "false true", "true true"][g.below(4)];
        let function = snap_function(&mut g);
        let shading = if kind == 2 {
            let x = snap_num(g.f(0.0, 200.0));
            let y0 = g.f(-20.0, 220.0);
            let y1 = y0 + sign * g.f(2.0, 60.0);
            t2(
                "/DeviceCMYK",
                &format!("{x} {} {x} {}", snap_num(y0), snap_num(y1)),
                ext,
                &function,
                "",
            )
        } else {
            let r1 = g.f(40.0, 400.0);
            let low = g.f(100.0 - 100.0 / s, 100.0 + 100.0 / s);
            let cy = if g.below(2) == 0 { low + r1 } else { low - r1 };
            let cx = edge + g.f(-15.0, 15.0);
            let c: Vec<String> = [
                cx + g.f(-3.0, 3.0),
                cy + g.f(-3.0, 3.0),
                r1 * g.f(0.0, 0.95),
                cx,
                cy,
                r1,
            ]
            .map(snap_num)
            .to_vec();
            t3("/DeviceCMYK", &c.join(" "), ext, &function, "")
        };
        let clip = if g.below(4) == 0 {
            snap_clip(&mut g)
        } else {
            String::new()
        };
        let content = format!("q {clip}{m} cm /Sh0 sh Q");
        let pdf = snap_pdf(&content, shading.into_bytes());
        let dpi = [72, 100, 150][g.below(3)];
        let bits = [8, 16][g.below(2)];
        let name = format!("q{i:04}_t{kind}_d{dpi}_b{bits}.pdf");
        std::fs::write(pages.join(name), pdf).unwrap();
    }
}
