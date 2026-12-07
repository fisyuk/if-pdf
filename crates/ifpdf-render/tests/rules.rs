//! A2: правила без gs — отношения (бриф S1-14): «черновик», 8 и 16 бит, обтравка больше
//! страницы, охранная рамка, отказ, детерминизм (A7). Откаты правил — по хешам
//! синтетики (`tests/synthetic.rs`), таблица — в `result.md`.

mod common;

use std::collections::BTreeSet;

use common::*;
use ifpdf_render::{Bits, Error, Options, Rendered, Samples, render};

fn run(pdf: &Pdf, options: &Options) -> Result<Rendered, Error> {
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, options)
}

fn hash(rendered: &Rendered) -> String {
    plates_hash(&to_gsref(&rendered.plates))
}

fn draft(dpi: u32) -> Options {
    let mut o = Options::new(dpi);
    o.draft = true;
    o
}

const RECT: &str = "0 0 0 1 k 10 10 30 20 re f 1 0 0 0 k 25 15 20 20 re f";

/// «Черновик» страницы «прямоугольник + текст» = обычный рендер страницы «прямоугольник».
/// Пропущенное — в `skipped` и предупреждении `render.draft`. Текст неготов шрифтом `/Type0` с
/// неизвестной CMap (как `S1-41-cmap-unknown`, бриф S1-41, Р5; невстроенный ZapfDingbats с S1-74
/// рисуется подстановкой Type 1, прочие невстроенные простые — с S1-41, бриф Р6); невстроенная
/// Helvetica с S1-18 рисуется картой. Обводка готова (бриф S1-24, Р12; до неё — пропуск, у `B`, `b`
/// — только заливка): «черновик» страницы с обводкой и `B`, `b` = обычный рендер, без пропущенного.
#[test]
fn draft_skips_unready() {
    let plain = run(&Pdf::new("0 0 60 60", RECT), &Options::new(72)).unwrap();
    assert!(plain.skipped.is_empty());
    let mut text = Pdf::new(
        "0 0 60 60",
        &format!("{RECT} BT /F1 12 Tf 5 40 Td <0041> Tj ET"),
    );
    text.resources = "/Font << /F1 << /Type /Font /Subtype /Type0 /BaseFont /PdfeTest \
                      /Encoding /UniAKR-UTF16-H /DescendantFonts [<< /Type /Font \
                      /Subtype /CIDFontType2 /BaseFont /PdfeTest /CIDSystemInfo << \
                      /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>] >> >>"
        .into();
    let Err(Error::NotReady(_)) = run(&text, &Options::new(72)) else {
        panic!("текст: без «черновика» — NotReady")
    };
    let rendered = run(&text, &draft(72)).unwrap();
    assert_eq!(hash(&rendered), hash(&plain));
    assert!(!rendered.skipped.is_empty());
    assert!(rendered.warnings.iter().any(|w| w.code == "render.draft"));
    let path = "0 0 0 1 k 10 10 m 50 15 l 30 50 l 20 30 l";
    let mut pages = vec![("обводка".to_string(), format!("{RECT} 2 w 0 0 m 60 60 l S"))];
    for b in ["B", "B*", "b", "b*"] {
        pages.push((b.to_string(), format!("{path} 1 0 0 0 K 3 w {b}")));
    }
    for (name, content) in pages {
        let pdf = Pdf::new("0 0 60 60", &content);
        let normal = run(&pdf, &Options::new(72)).unwrap();
        let rough = run(&pdf, &draft(72)).unwrap();
        assert_eq!(hash(&rough), hash(&normal), "{name}");
        assert_ne!(hash(&normal), hash(&plain), "{name}");
        assert!(rough.skipped.is_empty(), "{name}");
        assert!(!rough.warnings.iter().any(|w| w.code == "render.draft"));
    }
}

/// Множество закрашенных пикселей пути одного цвета без обтравки (краска 100 %)
/// одинаково при 8 и 16 битах.
#[test]
fn eight_and_sixteen_paint_same_pixels() {
    let pdf = Pdf::new(
        "0 0 60 60",
        "0 0 0 1 k 3.3 4.7 m 55.1 12.9 l 40 58.25 l 7 33 l h 30 30 m 50 50 20 60 10 10 c f*",
    );
    let painted = |bits: Bits| -> Vec<bool> {
        let mut o = Options::new(150);
        o.bits = bits;
        let r = run(&pdf, &o).unwrap();
        match &r.plates.planes[3].samples {
            Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
            Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
        }
    };
    let eight = painted(Bits::Eight);
    assert!(eight.iter().any(|&p| p));
    assert_eq!(eight, painted(Bits::Sixteen));
}

/// `W n` прямоугольником больше страницы = без обтравки.
#[test]
fn page_sized_clip_changes_nothing() {
    let body = "0 0 0 1 k 3.3 4.7 m 55.1 12.9 l 40 58.25 l h f";
    let a = run(&Pdf::new("0 0 60 60", body), &Options::new(300)).unwrap();
    let b = run(
        &Pdf::new("0 0 60 60", &format!("-10 -10 300 300 re W n {body}")),
        &Options::new(300),
    )
    .unwrap();
    assert_eq!(hash(&a), hash(&b));
}

/// Охранная рамка (Р4): путь из отрезков с точками за ±2²³ px — те же пиксели, что
/// путь, заранее обрезанный тестом внутри диапазона; кривые за пределом — без паники,
/// два прогона равны.
#[test]
fn guard_frame_relations() {
    // Страница 64 × 64 pt при 72 dpi: матрица [1 0 0 −1 0 64], точки устройства во
    // `f32` точны. Вершина (32, 32), рёбра с наклонами ±½ уходят на 2²⁵ px (за 2²³) —
    // и те же прямые до 2²⁰ px.
    let far = Pdf::new(
        "0 0 64 64",
        "0 0 0 1 k -33554400 -16777184 m 32 32 l 33554464 -16777184 l h f",
    );
    let near = Pdf::new(
        "0 0 64 64",
        "0 0 0 1 k -1048544 -524256 m 32 32 l 1048608 -524256 l h f",
    );
    let a = run(&far, &Options::new(72)).unwrap();
    let b = run(&near, &Options::new(72)).unwrap();
    assert!(a.spent.pixels > 0);
    assert_eq!(hash(&a), hash(&b));
    let curves = Pdf::new(
        "0 0 60 60",
        "0 0 0 1 k 10 10 m 90000000 -5 -70000000 80000000 50 50 c \
         1000000000 0 0 1000000000 0 0 cm 0 0 m 1 2 3 -4 5 6 c f",
    );
    let a = run(&curves, &Options::new(300)).unwrap();
    let b = run(&curves, &Options::new(300)).unwrap();
    assert_eq!(hash(&a), hash(&b));
}

/// Путь внутри диапазона ±2²³ px — в том числе кривая с опорой между охранной рамкой
/// (страница ± 2¹⁶ px) и 2²³ — рамка не трогает: на странице 60 × 60 pt те же пиксели,
/// что в первых 60 столбцах страницы шириной 200 000 pt, где те же точки внутри рамки.
#[test]
fn guard_frame_leaves_in_range_paths() {
    // Опоры и вершины с x = 100 000 px — за рамкой узкой страницы (60 + 2¹⁶) и внутри
    // рамки широкой (200 000 + 2¹⁶); по y — внутри обеих. Кривая — в K, клин — в C.
    let body = "0 0 0 1 k 10 10 m 100000 -5 -60000 60000 50 50 c h f \
                1 0 0 0 k 30 30 m 100000 65000 l 100000 0 l h f";
    let render_planes = |media: &str| -> (u32, Vec<Vec<u8>>) {
        let r = run(&Pdf::new(media, body), &Options::new(72)).unwrap();
        assert!(!r.warnings.iter().any(|w| w.code == "pdf.gs_limit"));
        let planes = r.plates.planes[..4]
            .iter()
            .map(|p| match &p.samples {
                Samples::U8(v) => v.clone(),
                Samples::U16(_) => panic!("8 бит"),
            })
            .collect();
        (r.plates.width, planes)
    };
    let (w, narrow) = render_planes("0 0 60 60");
    let (wide_w, wide) = render_planes("0 0 200000 60");
    assert_eq!(w, 60);
    for (k, (a, b)) in narrow.iter().zip(&wide).enumerate() {
        let cropped: Vec<u8> = b
            .chunks(wide_w as usize)
            .flat_map(|row| row[..60].to_vec())
            .collect();
        assert_eq!(*a, cropped, "пластина {k}");
    }
    assert!(narrow[0].iter().any(|&v| v != 0) && narrow[3].iter().any(|&v| v != 0));
}

/// Отказ `NotReady` — со списком по задачам, до выделения плоскостей: пустой растр не
/// строится, работа рендера нулевая. DeviceRGB теперь готов (R5, S1-15); неготовый вид
/// — функция переноса `/TR` (`R5+`; ожидание сменено по A1 брифа S1-15); обводка готова
/// (S1-24; ожидание сменено по Р12 её брифа).
#[test]
fn not_ready_before_planes() {
    let mut pdf = Pdf::new(
        "0 0 6000 6000",
        "/T gs 1 0 0 rg 0 0 10 10 re f 2 w 0 0 m 9 9 l S",
    );
    pdf.resources = "/ExtGState << /T << /TR 5 0 R >> >>".into();
    pdf.objects = vec![b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2 >>".to_vec()];
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let page = doc.page(1).unwrap().unwrap();
    let (result, spent, content) = ifpdf_render::render_measured(&doc, &page, &Options::new(600));
    let Err(Error::NotReady(missing)) = result else {
        panic!("NotReady")
    };
    let tasks: Vec<&str> = missing.iter().map(|m| m.task).collect();
    assert_eq!(tasks, ["R5+"]);
    assert_eq!(spent.memory, 0);
    assert_eq!(spent.pixels, 0);
    assert!(content.operators > 0);
}

/// A7: два рендера — равные хеши; рендер одной страницы в четырёх потоках — те же.
#[test]
fn deterministic_across_threads() {
    let pdf = Pdf::new(
        "0 0 100 100",
        "0 0 0 1 k 20 20 m 120 80 -20 80 80 20 c h f* 0.5 g q 10 10 50 50 re W n \
         50 10 m 72.09 10 90 27.91 90 50 c 90 72.09 72.09 90 50 90 c f Q",
    );
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let one = {
        let page = doc.page(1).unwrap().unwrap();
        hash(&render(&doc, &page, &Options::new(300)).unwrap())
    };
    let hashes: BTreeSet<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let page = doc.page(1).unwrap().unwrap();
                    hash(&render(&doc, &page, &Options::new(300)).unwrap())
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(hashes, BTreeSet::from([one]));
}

/// Предел работы страницы (рёбра плюс записи): на единицу меньше работы страницы —
/// отказ `work`; ровно она — `Ok` с тем же счётом.
#[test]
fn page_work_limit() {
    let pdf = Pdf::new(
        "0 0 60 60",
        "0 0 0 1 k 10 10 30 30 re W n 3 4 m 55 12 l 40 58 l h f 0 0 m 60 0 l 30 60 l h f",
    );
    let full = run(&pdf, &Options::new(150)).unwrap();
    let work = full.spent.work;
    assert!(work > 0);
    let mut o = Options::new(150);
    o.limits.work = work;
    assert_eq!(run(&pdf, &o).unwrap().spent.work, work);
    o.limits.work = work - 1;
    let Err(Error::Limit { what, limit, .. }) = run(&pdf, &o) else {
        panic!("предел work")
    };
    assert_eq!((what, limit), ("work", work - 1));
}

// ---------- S1-15: устройство (Р2, Р3, Р9, Р13, Р14) ----------

const K_FN: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>";

fn spots(content: &str, names: &[&str]) -> Pdf {
    let mut pdf = Pdf::new("0 0 10 10", content);
    let spaces: String = names
        .iter()
        .map(|n| format!("/{n} [/Separation /{n} /DeviceCMYK 5 0 R] "))
        .collect();
    pdf.resources = format!("/ColorSpace << {spaces}>>");
    pdf.objects = vec![K_FN.as_bytes().to_vec()];
    pdf
}

fn samples(s: &Samples) -> Vec<u16> {
    match s {
        Samples::U8(v) => v.iter().map(|&x| u16::from(x)).collect(),
        Samples::U16(v) => v.clone(),
    }
}

/// Р3: ёмкость S — плашки ресурсов, свободных мест min(S, 60) − плашек; общий буфер
/// свободных мест есть только при `All` и пишется тоном `All` — тем же, что и прочие
/// плоскости.
#[test]
fn shared_buffer_only_with_all() {
    // SpotA, SpotB, SpotC в ресурсах; регистрируется только SpotA.
    let names = ["SpotA", "SpotB", "SpotC", "All"];
    let plain = run(
        &spots("/SpotA cs 1 scn 0 0 10 10 re f", &names),
        &Options::new(72),
    )
    .unwrap()
    .plates;
    assert_eq!((plain.capacity, plain.free), (3, 2));
    assert!(plain.shared.is_none());
    let all = run(
        &spots("/SpotA cs /All cs 0.5 scn 0 0 10 10 re f", &names),
        &Options::new(72),
    )
    .unwrap()
    .plates;
    assert_eq!((all.capacity, all.free), (3, 2));
    let names: Vec<&[u8]> = all.planes.iter().map(|p| p.name.as_bytes()).collect();
    assert_eq!(
        names,
        [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black", b"SpotA"]
    );
    let shared = all.shared.as_ref().expect("общий буфер при All");
    assert_eq!(samples(shared), samples(&all.planes[4].samples));
    assert_eq!(samples(shared), samples(&all.planes[0].samples));
    assert!(samples(shared).iter().all(|&v| v == 127));
}

/// Р9: оверпринт на растре — под флагом с OPM 1 нулевая компонента DeviceCMYK не
/// рисуется: K подложки остаётся, C — от второй заливки. Без флага — выбивает.
#[test]
fn overprint_keeps_unpainted_planes() {
    let under = "0 0 0 1 k 0 0 10 10 re f";
    let over = "1 0 0 0 k 0 0 10 10 re f";
    let mut flagged = Pdf::new("0 0 10 10", &format!("{under} /OP gs {over}"));
    flagged.resources = "/ExtGState << /OP << /OP true /op true /OPM 1 >> >>".into();
    let mut plain = flagged.clone();
    plain.content = format!("{under} {over}").into_bytes();
    let base = run(&Pdf::new("0 0 10 10", under), &Options::new(72)).unwrap();
    let top = run(&Pdf::new("0 0 10 10", over), &Options::new(72)).unwrap();
    let flagged = run(&flagged, &Options::new(72)).unwrap();
    let plain = run(&plain, &Options::new(72)).unwrap();
    let plane = |r: &Rendered, i: usize| samples(&r.plates.planes[i].samples);
    assert_eq!(plane(&flagged, 3), plane(&base, 3), "K подложки сохранён");
    assert_eq!(plane(&flagged, 0), plane(&top, 0));
    assert_eq!(hash(&plain), hash(&top), "без флага — выбивает");
}

/// Р14, Р2: работа перевода цвета — в `Spent::color`, память кешей цвета — слагаемым
/// `Spent::memory`; пределы `Options::color` действуют: на единицу меньше работы
/// функций — `Limit`.
#[test]
fn color_work_is_spent_and_limited() {
    let mut pdf = Pdf::new("0 0 10 10", "/X cs 0.5 scn 0 0 10 10 re f");
    pdf.resources = "/ColorSpace << /X [/Separation /Non /DeviceCMYK 5 0 R] >>".into();
    pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup 0.5 mul exch dup mul 0 0 }",
    )];
    let full = run(&pdf, &means(72)).unwrap();
    let color = full.spent.color;
    assert!(color.function_ops > 0);
    // Та же заливка в DeviceGray: рендер без кешей цвета тот же, разница памяти — кеши.
    let gray = run(&Pdf::new("0 0 10 10", "0 0 10 10 re f"), &means(72))
        .unwrap()
        .spent;
    assert!(color.memory > gray.color.memory);
    assert_eq!(
        full.spent.memory - color.memory,
        gray.memory - gray.color.memory
    );
    let mut o = means(72);
    o.color.function_ops = color.function_ops;
    assert!(run(&pdf, &o).is_ok());
    o.color.function_ops = color.function_ops - 1;
    let Err(Error::Limit { what, .. }) = run(&pdf, &o) else {
        panic!("предел function_ops")
    };
    assert_eq!(what, "function_ops");
}

/// Р14: память плоскостей до выделения — W·H·(4 + плашки)·байт отсчёта: предел на
/// единицу меньше — `Limit` до прогона.
#[test]
fn planes_memory_counts_spots() {
    let pdf = spots(
        "/SpotA cs 1 scn 0 0 5 5 re f /SpotB cs 1 scn 5 5 5 5 re f",
        &["SpotA", "SpotB"],
    );
    let need = 10 * 10 * (4 + 2);
    let mut o = Options::new(72);
    o.limits.memory = need;
    let rendered = run(&pdf, &o);
    assert!(
        !matches!(rendered, Err(Error::Limit { need: n, .. }) if n == need),
        "ровно по пределу — без отказа по плоскостям"
    );
    o.limits.memory = need - 1;
    let Err(Error::Limit { what, need: n, .. }) = run(&pdf, &o) else {
        panic!("предел memory")
    };
    assert_eq!((what, n), ("memory", need));
}

/// Н1 (короткое повторное ревью S1-18): путь текстовой обтравки сверяется с остатком
/// памяти по ходу, до растра. Цена глифа — сегменты × 112 байт и `Move` × 320 (подпуть и
/// первый буфер элементов); у глифа «A» `dots.ttf` [`DOTS`] контуров по одному `Move`.
/// Предел за первым глифом — `need` = память до текста (не меньше плоскостей) + цена
/// одного; за вторым — та же память + цена двух; ровно по пределу — без этого отказа.
#[test]
fn text_clip_path_is_memory_limited() {
    const SEGMENT: u64 = 2 * (3 * 16 + 8);
    const MOVE: u64 = 2 * 48 + 4 * 56;
    let pdf = dots_pdf(
        "0 0 100 100",
        "BT /F1 100 Tf 7 Tr (AA) Tj ET 0 0 100 100 re f",
    );
    let planes = 100 * 100 * 4;
    let glyph = DOTS * (SEGMENT + MOVE);
    let mut o = Options::new(72);
    let mut needs = Vec::new();
    for k in 1..=2 {
        o.limits.memory = planes + k * glyph - 1;
        let rendered = run(&pdf, &o);
        let Err(Error::Limit { what, need, limit }) = rendered else {
            panic!(
                "предел memory за глифом {k}: {:?}",
                rendered.map(|r| r.warnings)
            )
        };
        assert_eq!((what, limit), ("memory", o.limits.memory));
        needs.push(need);
    }
    assert_eq!(needs[1] - needs[0], glyph, "цена одного глифа");
    let now = needs[0] - glyph;
    assert!(
        now >= planes,
        "память до текста {now} < плоскостей {planes}"
    );
    o.limits.memory = now + 2 * glyph;
    let rendered = run(&pdf, &o);
    assert!(
        !matches!(rendered, Err(Error::Limit { need, .. }) if need == now + 2 * glyph),
        "ровно по пределу — без отказа по пути обтравки"
    );
}

/// Н2 (короткое повторное ревью S1-18): отказ модели в программе шрифта при ширине
/// скрытого глифа — не ошибка страницы, а `pdf.gs_reading` «ширина скрытого глифа
/// неизвестна»; тот же глиф видимым — ошибка страницы. Программа — `/FontFile2` с битым
/// FlateDecode, `/Widths` нет: ширина — из программы. Скрытое содержимое — R11, рендер
/// «черновиком».
#[test]
fn hidden_glyph_program_error_is_warning() {
    let page = |content: &str| {
        let mut pdf = Pdf::new("0 0 100 100", content);
        pdf.resources = "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /Broken \
                         /FontDescriptor 6 0 R >> >> /Properties << /oc1 7 0 R >>"
            .into();
        pdf.objects = vec![
            stream("/Filter /FlateDecode", b"not a zlib stream"),
            b"<< /Type /FontDescriptor /FontName /Broken /Flags 32 /FontBBox [0 0 1000 1000] \
               /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 \
               /FontFile2 5 0 R >>"
                .to_vec(),
            b"<< /Type /OCG /Name (L) >>".to_vec(),
        ];
        pdf.catalog = " /OCProperties << /OCGs [7 0 R] /D << /OFF [7 0 R] >> >>".into();
        pdf
    };
    let hidden = run(
        &page("/OC /oc1 BDC BT /F1 10 Tf 10 10 Td (A) Tj ET EMC"),
        &draft(72),
    );
    let warnings = match &hidden {
        Ok(rendered) => &rendered.warnings,
        Err(e) => panic!("скрытый глиф: {e}"),
    };
    assert!(
        warnings
            .iter()
            .any(|w| w.code == "pdf.gs_reading" && w.text.contains("width of a hidden glyph")),
        "{warnings:?}"
    );
    let visible = run(&page("BT /F1 10 Tf 10 10 Td (A) Tj ET"), &draft(72));
    assert!(
        matches!(visible, Err(Error::Pdf(_))),
        "{:?}",
        visible.map(|r| r.warnings)
    );
}

/// Закрашенные пиксели плоскости `k`.
fn painted_plane(rendered: &Rendered, k: usize) -> Vec<bool> {
    match &rendered.plates.planes[k].samples {
        Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
        Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
    }
}

/// Н3 (ревью диффа S1-18 шага 4, сведение с S1-17): текст поверх изображения с
/// `/Interpolate` снимает «плавный цвет» (`Rendered::smooth`) ровно с пикселей глифа —
/// тех, что закрашены на странице с одним текстом; остальные пиксели изображения в маске.
#[test]
fn text_clears_smooth_mask() {
    let text = "0 0 0 1 k BT /F1 60 Tf 10 25 Td (H) Tj ET";
    let page = |content: &str| {
        let mut pdf = Pdf::new("0 0 100 100", content);
        pdf.resources = "/XObject << /Im 5 0 R >> /Font << /F1 << /Type /Font /Subtype /Type1 \
                         /BaseFont /Helvetica >> >>"
            .into();
        pdf.objects = vec![stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            &[0, 128, 255, 64],
        )];
        pdf
    };
    let mut o = Options::new(72);
    o.smooth_mask = true;
    let glyph = painted_plane(&run(&page(text), &o).unwrap(), 3);
    assert!(glyph.iter().any(|&p| p));
    let both = run(&page(&format!("q 100 0 0 100 0 0 cm /Im Do Q {text}")), &o).unwrap();
    let mask = both.smooth.expect("маска ведётся");
    assert_eq!(mask.sources.len(), glyph.len());
    for (k, (source, &under)) in mask.sources.iter().zip(&glyph).enumerate() {
        assert_eq!(source.is_none(), under, "пиксель {k}: {source:?}");
    }
}

/// Н3 (сведение с S1-17): маска изображения внутри глифа Type 3 `d1` режется рамкой
/// глифа, как заливка: глиф с маской 1 × 1 на 1 000 × 1 000 единиц и глиф с
/// прямоугольником тех же размеров закрашивают одни пиксели (рамка `d1` — 500 × 500).
#[test]
fn image_in_type3_is_cut_by_glyph_frame() {
    let glyph = |proc: &[u8]| {
        let mut pdf = Pdf::new("0 0 100 100", "0 0 0 1 k BT /T3 50 Tf 10 10 Td (a) Tj ET");
        pdf.resources = "/Font << /T3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                         /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> \
                         /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 \
                         /LastChar 97 /Widths [1000] >> >>"
            .into();
        let mut body = b"500 0 0 0 500 500 d1 ".to_vec();
        body.extend_from_slice(proc);
        pdf.objects = vec![stream("", &body)];
        painted_plane(&run(&pdf, &Options::new(72)).unwrap(), 3)
    };
    let rect = glyph(b"0 0 1000 1000 re f");
    let image = glyph(b"1000 0 0 1000 0 0 cm BI /IM true /W 1 /H 1 /BPC 1 ID \x00 EI");
    let count = |v: &[bool]| v.iter().filter(|&&p| p).count();
    assert!(count(&rect) > 0);
    assert_eq!(count(&image), count(&rect));
    assert_eq!(image, rect);
}

/// Р13: профили — из `Options::profiles`; выходной профиль не CMYK — ошибка модели
/// `pdf.unsupported` до прогона, а не паника.
#[test]
fn engine_profiles_are_checked() {
    let mut o = Options::new(72);
    o.profiles =
        ifpdf_render::Profiles::new(GREY.into(), SRGB.into(), ISOCOATED.into(), GREY.into());
    let Err(Error::Pdf(error)) = run(&Pdf::new("0 0 10 10", "0.5 g 0 0 10 10 re f"), &o) else {
        panic!("отказ профиля")
    };
    assert_eq!(error.kind.code(), "pdf.unsupported");
}

/// «Черновик» S1-15: пространства R5, оверпринт и параметры устройства рисуются, как в
/// обычном режиме (у S1-14 «черновик» их пропускал; ожидание сменено по A1 брифа
/// S1-15): хеш тот же, пропусков нет.
#[test]
fn draft_draws_colour() {
    let mut pdf = spots(
        "1 0 0 rg 0 0 5 5 re f /SpotA cs 0.5 scn 5 0 5 5 re f \
         /OP gs 0 0 1 0 k 0 0 10 5 re f /P gs 0.5 g 0 5 10 5 re f",
        &["SpotA"],
    );
    pdf.resources.push_str(
        " /ExtGState << /OP << /OP true /op true /OPM 1 >> /P << /HT /Default /TR /Identity >> >>",
    );
    let plain = run(&pdf, &Options::new(72)).unwrap();
    let rough = run(&pdf, &draft(72)).unwrap();
    assert_eq!(hash(&rough), hash(&plain));
    assert!(rough.skipped.is_empty(), "{:?}", rough.skipped);
    assert!(!rough.warnings.iter().any(|w| w.code == "render.draft"));
}

/// Поток zlib из несжатых блоков deflate (RFC 1951, §3.2.4) с adler32 (RFC 1950).
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = data.chunks(65_535).collect();
    for (k, chunk) in chunks.iter().enumerate() {
        out.push(u8::from(k + 1 == chunks.len()));
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

/// Замер В5: поток таблицы Indexed и отсчётов типа 0 длиннее нужного — берутся первые
/// нужные байты, лишнее не действует (у gs клетки равны клеткам потока точной длины,
/// жалоб нет): страница с хвостом 100 000 байт — без фильтра и во FlateDecode — равна
/// странице с потоками точной длины.
#[test]
fn longer_streams_take_first_bytes() {
    let mut lcg = Lcg(1505);
    let table: Vec<u8> = (0..8 * 4).map(|_| lcg.below(256) as u8).collect();
    let samples: Vec<u8> = [0u8, 90, 170, 255]
        .iter()
        .flat_map(|&s| [s, 0, 0, 0])
        .collect();
    let tail: Vec<u8> = (0..100_000).map(|_| lcg.below(256) as u8).collect();
    let content: String = (0..8)
        .map(|i| format!("/I cs {i} sc {i} 0 1 5 re f "))
        .chain(
            ["0", "0.2", "0.5", "0.77", "1"]
                .iter()
                .enumerate()
                .map(|(k, t)| format!("/F cs {t} scn {k} 5 1 5 re f ")),
        )
        .collect();
    let page = |extra: &[u8], flate: bool| -> String {
        let body = |data: &[u8]| -> (Vec<u8>, &str) {
            let mut all = data.to_vec();
            all.extend_from_slice(extra);
            if flate {
                (zlib_stored(&all), "/Filter /FlateDecode ")
            } else {
                (all, "")
            }
        };
        let (t, t_filter) = body(&table);
        let (f, f_filter) = body(&samples);
        let mut pdf = Pdf::new("0 0 10 10", &content);
        pdf.resources = "/ColorSpace << /I [/Indexed /DeviceCMYK 7 5 0 R] \
                         /F [/Separation /Non /DeviceCMYK 6 0 R] >>"
            .to_string();
        pdf.objects = vec![
            stream(t_filter, &t),
            stream(
                &format!(
                    "{f_filter}/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] \
                     /Size [4] /BitsPerSample 8"
                ),
                &f,
            ),
        ];
        let rendered = run(&pdf, &means(72)).expect("Ok");
        hash(&rendered)
    };
    let exact = page(&[], false);
    assert_eq!(page(&[], true), exact, "точная, Flate");
    assert_eq!(page(&tail, false), exact, "хвост");
    assert_eq!(page(&tail, true), exact, "хвост, Flate");
}

/// A7 (бриф S1-15): страница с цветом — Separation и DeviceN напрямую, Separation с
/// именем-префиксом `None` (`/Non`) через запасное (тип 0), ICCBased PSO (связь файла) и sRGB,
/// Lab, Indexed, оверпринт и намерение — в четырёх потоках с общими параметрами (связи
/// умолчания общие): те же хеши и `Spent`, что у рендера в одном потоке.
#[test]
fn color_deterministic_across_threads() {
    let mut pdf = Pdf::new(
        "0 0 100 100",
        "/S cs 0.6 scn 10 10 60 60 re f /OP gs /N cs 0.4 0.9 scn 30 30 60 60 re f \
         /Perceptual ri /I cs 0.8 0.3 0.1 sc 0 50 40 40 re f /L cs 50 30 -40 sc 50 0 30 30 re f \
         /X cs 2 sc 60 60 30 30 re f /T cs 0.35 scn 5 80 90 10 re f 0.2 0 0.1 0 k 0 0 20 20 re f \
         /P cs 0.1 0.6 0.2 0.05 sc 70 20 25 25 re f /R cs 0.2 0.5 0.9 sc 40 40 10 10 re f",
    );
    pdf.resources = "/ColorSpace << /S [/Separation /SpotA /DeviceCMYK 5 0 R] \
                     /N [/DeviceN [/SpotB /Orange] /DeviceCMYK 6 0 R] /I [/ICCBased 7 0 R] \
                     /L [/Lab << /WhitePoint [0.9505 1 1.089] >>] \
                     /X [/Indexed /DeviceRGB 2 <FF0000 00FF00 0000FF>] \
                     /T [/Separation /Non /DeviceRGB 8 0 R] /P [/ICCBased 9 0 R] \
                     /R [/ICCBased 7 0 R] >> \
                     /ExtGState << /OP << /OP true /op true /OPM 1 >> >>"
        .to_string();
    pdf.objects = vec![
        K_FN.as_bytes().to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ 0.5 mul exch 0.3 mul exch 0 0 }",
        ),
        stream("/N 3", SRGB),
        stream(
            "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1] /Size [3] /BitsPerSample 8",
            &[0, 255, 40, 128, 0, 200, 255, 10, 0],
        ),
        stream("/N 4", PSO),
    ];
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let options = means(150);
    let once = |doc: &ifpdf_model::Document| {
        let page = doc.page(1).unwrap().unwrap();
        let rendered = render(doc, &page, &options).expect("Ok");
        (hash(&rendered), rendered.spent)
    };
    let one = once(&doc);
    assert_eq!(one, once(&doc), "два рендера");
    assert!(
        one.1.color.links > 0 && one.1.color.function_ops > 0,
        "{:?}",
        one.1.color
    );
    let all: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4).map(|_| scope.spawn(|| once(&doc))).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(all.iter().all(|x| *x == one), "{all:?} против {one:?}");
}

/// `research/25` §24 (бриф S1-18, шаг 6; решение координатора по §24): gs подгоняет
/// страницу под формат своей таблицы, если f32((Pw − mw)² + (Ph − mh)²) ≤ f32(0,001), и
/// сдвигает содержимое к центру формата; движок по ISO 32000-1 (табл. 30, §14.11.2) — нет:
/// растр от MediaBox, содержимое на месте, запись `pdf.by_standard` с форматом. Случаи —
/// границы замера e20 (§24.6): 0,01 pt от A4 по ширине и 595,02 × 842,02 (d = 0,0008) —
/// в правиле; 0,04 pt и 595,02 × 842,025 (d = 0,001025), альбомная около A4 — вне.
/// Отношение: рендер страницы в правиле равен рендеру той же страницы шире на 0,04 pt
/// (вне правила) там, где растры одного размера, — подгонки нет. Левый край
/// прямоугольника 10,0824 pt — 42,01 px при 300 dpi: сдвиг gs (595 − 595,01)/2 pt =
/// −0,0208 px закрасил бы столбец 41 (ревью диффа шага 6, п. 5).
#[test]
fn gs_page_format_is_recognized_not_applied() {
    let content = "0 0 0 1 k 10.0824 20.004 30 20 re f";
    let format = |media: &str, dpi: u32| {
        let pdf = Pdf::new(media, content);
        let bytes = pdf.bytes();
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let read = ifpdf_render::geometry(&page, &Options::new(dpi)).unwrap();
        (read.value, read.warnings)
    };
    for (media, name) in [
        ("0 0 595.01 842", Some("a4")),
        ("0 0 594.99 841.99", Some("a4")),
        ("0 0 595.02 842.02", Some("a4")),
        ("0 0 612.03 792", Some("letter")),
        ("0 0 595.04 842", None),
        ("0 0 595.02 842.025", None),
        ("0 0 842.01 595", None),
        ("0 0 595 842", None),
    ] {
        let (geometry, warnings) = format(media, 300);
        assert_eq!(geometry.gs_media.map(|m| m.name), name, "{media}");
        let said: Vec<_> = warnings
            .iter()
            .filter(|w| w.code == "pdf.by_standard")
            .collect();
        assert_eq!(said.len(), usize::from(name.is_some()), "{media}: {said:?}");
        if let Some(name) = name {
            assert!(said[0].text.contains("§14.11.2"), "{}", said[0].text);
            assert!(said[0].text.contains(name), "{}", said[0].text);
        }
    }
    // Растр — от MediaBox: при 600 dpi 595,02 × 841,98 — 4959 × 7016 (формат A4 был бы
    // 4958 × 7017, §24.6 e20).
    let (geometry, _) = format("0 0 595.02 841.98", 600);
    assert_eq!((geometry.width, geometry.height), (4959, 7016));
    // Содержимое на месте: при 300 dpi у 595,01 × 842 и 595,04 × 842 растр 2479 × 3508.
    let near = run(&Pdf::new("0 0 595.01 842", content), &Options::new(300)).unwrap();
    let off = run(&Pdf::new("0 0 595.04 842", content), &Options::new(300)).unwrap();
    assert_eq!(hash(&near), hash(&off));
    // Первый закрашенный столбец — 42; содержимое, сдвинутое, как сдвинул бы gs, — 41:
    // проверка выше сдвиг ловит.
    let first = |r: &Rendered| {
        let width = r.plates.width as usize;
        painted_plane(r, 3)
            .iter()
            .enumerate()
            .filter(|&(_, &p)| p)
            .map(|(i, _)| i % width)
            .min()
    };
    assert_eq!(first(&near), Some(42));
    let shifted = format!("1 0 0 1 -0.005 0 cm {content}");
    let moved = run(&Pdf::new("0 0 595.01 842", &shifted), &Options::new(300)).unwrap();
    assert_eq!(first(&moved), Some(41));
    assert_ne!(hash(&moved), hash(&near));
    assert!(
        near.warnings
            .iter()
            .any(|w| w.code == "pdf.by_standard" && w.text.contains("a4"))
    );
    assert!(!off.warnings.iter().any(|w| w.code == "pdf.by_standard"));
}

/// Параметры рендера, где имена (а) S1-50 Ц5а (`/Non`) — средство пути запасного: краски
/// нет на устройстве (`unavailable`), функция запасного вычисляется, как прежде.
fn means(dpi: u32) -> Options {
    let mut options = Options::new(dpi);
    options.unavailable = common::names_means();
    options
}
