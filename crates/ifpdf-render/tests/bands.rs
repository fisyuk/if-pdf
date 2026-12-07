//! Бриф S1-36, посадка 3: закраска полосами (устройство II) — пределы на все полосы.

mod common;

use common::*;
use ifpdf_render::{Error, Options};

/// Ревью безопасности посадки 3: стеки компоновщика всех полос живут весь проход, и
/// бюджет памяти компоновщика — на все полосы (сумма пиков), а не на каждую: страница,
/// буфер которой не помещается в предел, отказывает `memory` и полосами, хотя буфер
/// каждой полосы помещается.
#[test]
fn compose_memory_is_for_all_bands() {
    let mut pdf = Pdf::new("0 0 200 200", "/G gs 0 0 1 0 k 10 10 180 180 re f");
    pdf.resources = "/ExtGState << /G << /ca 0.5 /BM /Multiply >> >>".into();
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("страница 1").expect("страница");
    // Пластины 200 × 200 × 4 = 160 000 байт — в пределе 180 000; буфер страницы
    // компоновщика 200 × 200 × (4 + 1) = 200 000 — нет; полосы по 8 строк — 8 000 на
    // полосу (откат суммы пиков — полосы рисуют, тест падает).
    for (memory, fits) in [(180_000, false), (1 << 20, true)] {
        let mut options = Options::new(72);
        options.limits.memory = memory;
        let one = ifpdf_render::render(&doc, &page, &options);
        assert_eq!(
            one.is_ok(),
            fits,
            "одна полоса, memory {memory}: {:?}",
            one.err()
        );
        for threads in [1, 4] {
            let mut banded = options.clone();
            banded.band_rows = 8;
            banded.threads = threads;
            match ifpdf_render::render(&doc, &page, &banded) {
                Ok(_) => assert!(fits, "полосы, потоков {threads}: рисует сверх memory"),
                Err(Error::Limit {
                    what: "memory",
                    limit,
                    ..
                }) => {
                    assert!(!fits, "полосы, потоков {threads}: отказ в пределе");
                    assert_eq!(limit, memory);
                }
                Err(e) => panic!("полосы, потоков {threads}: {e:?}"),
            }
        }
    }
}

/// Р4 «флаги первого события»: метка базового буфера (первое событие — покраска) решает
/// страница — фаза А, а не полоса. Метка — в верхних строках, изолированная группа
/// (`Normal`, без плашек, с маской и без — быстрый путь компоновщика §19.7) — ниже,
/// дважды, между ними — заливка под второй группой: полоса без строк метки сама решила
/// бы «первое событие — группа» и вторую группу над заливкой сложила бы медленным путём
/// (откат: `Recorder::first_event` не пишет команду — тест падает).
#[test]
fn first_event_is_decided_by_page() {
    let group = "/A gs 0.2 0.7 0.1 0.05 k 0 0 100 60 re f /B gs 0.6 0.1 0.3 0.2 k 10 20 80 70 re f";
    let mask = "0.8 g 0 0 100 50 re f 0.3 g 0 50 100 40 re f";
    for bits in [ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen] {
        for masked in [false, true] {
            let mut pdf = Pdf::new(
                "0 0 100 100",
                &format!(
                    "0 0 0 1 k 0 96 100 4 re f q /{x} gs /G Do Q \
                     0.1 0.25 0.35 0.4 k 0 0 100 90 re f q /{x} gs /G Do Q",
                    x = if masked { "M" } else { "N" }
                ),
            );
            pdf.resources = "/ExtGState << /N << /ca 0.6 >> /M << /ca 0.6 /SMask << /S \
                             /Luminosity /G 6 0 R >> >> >> /XObject << /G 5 0 R >>"
                .into();
            pdf.objects = vec![
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                     /Transparency /I true >> /Resources << /ExtGState << /A << /ca 0.45 >> \
                     /B << /ca 0.7 >> >> >>",
                    group.as_bytes(),
                ),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                     /Transparency /CS /DeviceGray >>",
                    mask.as_bytes(),
                ),
            ];
            let doc = open(&pdf.bytes());
            let page = doc.page(1).expect("страница 1").expect("страница");
            let mut options = Options::new(72);
            options.bits = bits;
            let one = ifpdf_render::render(&doc, &page, &options).expect("одна полоса");
            for threads in [1, 4] {
                for rows in [1, 3, 8] {
                    let mut banded = options.clone();
                    banded.band_rows = rows;
                    banded.threads = threads;
                    let got = ifpdf_render::render(&doc, &page, &banded).expect("полосы");
                    assert!(
                        got.plates == one.plates && got.spent.pixels == one.spent.pixels,
                        "{bits:?}, маска {masked}, полосы по {rows}, потоков {threads}: \
                         пластины или pixels ≠ одной полосе"
                    );
                }
            }
        }
    }
}

/// Решение координатора (посадка 3, A2 на корпусе, п. 1): отказ пределом А
/// (`function_ops`) посреди страницы с прозрачностью — видимая ошибка целиком (код, текст,
/// предел, `need`) одна и та же у одной полосы и у полос при T = 1 и 18, полосе по плану
/// (0) и явной, в памяти и проходами, в трёх повторах. `pixels` (аддитивный счётчик Б) на
/// момент отказа зависит от того, сколько закраски успело пройти, и не сравнивается (Р4,
/// расширено на любой отказ).
#[test]
fn refusal_by_function_ops_is_same_in_bands() {
    // Восемь масок яркости сверху вниз, у каждой — своя функция `/TR` (тип 4), между ними
    // — заливки `Multiply`: составления до отказа и после него.
    let mut content = String::new();
    let mut gstates = String::from("/T << /ca 0.5 /BM /Multiply >> ");
    let mut objects = vec![stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Group << /S /Transparency \
         /CS /DeviceGray >>",
        b"0.8 g 0 0 200 120 re f 0.3 g 0 120 200 80 re f",
    )];
    for i in 0..8u32 {
        let y = 180 - 25 * i;
        gstates.push_str(&format!(
            "/M{i} << /SMask << /S /Luminosity /G 5 0 R /TR {} 0 R >> >> ",
            6 + i
        ));
        content.push_str(&format!(
            "q /T gs 0 0.4 0.6 0 k 0 {y} 200 25 re f Q q /M{i} gs 0.2 0.5 0.1 0 k 10 {y} 180 \
             20 re f Q "
        ));
        objects.push(stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1]",
            format!("{{ 0.{} mul }}", 9 - i).as_bytes(),
        ));
    }
    let mut pdf = Pdf::new("0 0 200 200", &content);
    pdf.resources = format!("/ExtGState << {gstates}>>");
    pdf.objects = objects;
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("страница 1").expect("страница");
    let mut options = Options::new(150);
    let full = ifpdf_render::render(&doc, &page, &options).expect("без предела");
    // Предел — половина работы функций страницы: отказ посреди страницы, после составлений.
    options.color.function_ops = full.spent.color.function_ops / 2;
    let mut one = options.clone();
    (one.band_rows, one.threads) = (u32::MAX, 1);
    let want = ifpdf_render::render(&doc, &page, &one).expect_err("отказ одной полосой");
    match &want {
        Error::Limit {
            what: "function_ops",
            limit,
            ..
        } => assert_eq!(*limit, options.color.function_ops),
        other => panic!("одна полоса: {other:?}"),
    }
    for turn in 0..3 {
        for threads in [1, 18] {
            for rows in [0, 7] {
                for whole in [true, false] {
                    let mut o = options.clone();
                    (o.band_rows, o.threads) = (rows, threads);
                    let got = if whole {
                        ifpdf_render::render(&doc, &page, &o)
                    } else {
                        o.pass_rows = 50;
                        ifpdf_render::render_rows(&doc, &page, &o, &mut |_, _| Ok(()))
                    }
                    .expect_err("отказ полосами");
                    assert_eq!(
                        got.to_string(),
                        want.to_string(),
                        "повтор {turn}, потоков {threads}, полосы {rows}, в памяти {whole}"
                    );
                }
            }
        }
    }
}

/// A10 брифа S1-36 (Р4): аддитивный предел Б — работа `pixels` компоновщика — общий на
/// страницу, а не на полосу. Страница с прозрачностью и пределом в половину своей работы
/// отказывает `pixels` одной полосой — и полосами по 7 строк при T = 1 и 4, в памяти и
/// проходами, хотя работа каждой полосы в пределе.
#[test]
fn compose_pixels_limit_is_for_page_not_band() {
    let mut content = String::new();
    for i in 0..6u32 {
        content.push_str(&format!(
            "q /T gs 0.{} 0.3 0 0 k 0 0 200 200 re f Q ",
            i + 2
        ));
    }
    let mut pdf = Pdf::new("0 0 200 200", &content);
    pdf.resources = "/ExtGState << /T << /ca 0.5 /BM /Multiply >> >>".into();
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("страница 1").expect("страница");
    let mut options = Options::new(150);
    let full = ifpdf_render::render(&doc, &page, &options).expect("без предела");
    options.limits.pixels = full.spent.pixels / 2;
    let mut one = options.clone();
    (one.band_rows, one.threads) = (u32::MAX, 1);
    let want = ifpdf_render::render(&doc, &page, &one).expect_err("отказ одной полосой");
    for threads in [1, 4] {
        for whole in [true, false] {
            let mut o = options.clone();
            (o.band_rows, o.threads) = (7, threads);
            let got = if whole {
                ifpdf_render::render(&doc, &page, &o)
            } else {
                o.pass_rows = 150;
                ifpdf_render::render_rows(&doc, &page, &o, &mut |_, _| Ok(()))
            }
            .expect_err("отказ полосами");
            for error in [&want, &got] {
                match error {
                    Error::Limit {
                        what: "pixels",
                        limit,
                        ..
                    } => assert_eq!(*limit, options.limits.pixels),
                    other => panic!("потоков {threads}, в памяти {whole}: {other:?}"),
                }
            }
        }
    }
}

/// Пределы с малой памятью фазы А (Р3: оценка по потолкам кешей и буферов), чтобы план
/// проходов был виден на малой странице.
fn small_a(options: &mut Options) {
    options.limits.image_cache = 1 << 10;
    options.limits.image_bytes = 1 << 10;
    options.limits.codec_memory = 1 << 10;
    options.fonts.cache = 1 << 10;
    options.fonts.memory = 1 << 10;
    options.color.cache = 1 << 10;
    options.limits.clip_cache = 1 << 10;
}

/// A3 (Р3): потоковый рендер при памяти от наименьшей до всей страницы — те же строки,
/// что у рендера в памяти, при любом числе потоков; отказ `memory` — только ниже
/// наименьшей памяти (память А и две строки), до прохода; больше памяти — не больше
/// проходов. Густой путь во всю высоту — рабочая память заливки живая: проход, которому
/// её не хватает, повторяется с R / 2.
#[test]
fn passes_by_memory_give_same_rows() {
    let mut content = String::from("/G gs 0 0 1 0 k 0 0 200 300 re f 0.2 0.5 0 0.1 k ");
    // Густой путь: зубцы во всю высоту.
    content.push_str("5 2 m ");
    for i in 0..300 {
        let x = if i % 2 == 0 { 195 } else { 5 };
        content.push_str(&format!("{x} {} l ", 2 + i));
    }
    content.push_str("h f");
    for composing in [false, true] {
        let mut pdf = Pdf::new("0 0 200 300", &content);
        pdf.resources = if composing {
            "/ExtGState << /G << /ca 0.5 /BM /Multiply >> >>".into()
        } else {
            "/ExtGState << /G << >> >>".into()
        };
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("страница 1").expect("страница");
        let mut options = Options::new(72);
        small_a(&mut options);
        let whole = ifpdf_render::render(&doc, &page, &options).expect("в памяти");
        let page_bytes = 200 * 300 * 4u64;
        // Рабочая память фазы А сверх пластин (заливка густого пути, кеши) — живая.
        let live = whole.spent.memory.saturating_sub(page_bytes);
        // Наименьшая память (Р3): память А (здесь — 7 потолков по 1 КиБ) и две строки
        // прохода. Строка прохода (S1-75 П3, Р3) — пластины с запасом вдвое (4 пластины по
        // байту, 8) и буфер компоновщика без запаса (`device::compose::pixel_bytes`: 4
        // процессных канала и альфа по байту, 5 байт на пиксель).
        let row = 200 * (2 * 4 + if composing { 5 } else { 0 });
        let least = 7 * 1024 + 2 * row;
        let mut refused_below = 0u64;
        let mut drawn_from = u64::MAX;
        let mut last_passes = u32::MAX;
        let mut most_passes = 0u32;
        let mut levels = vec![4_000u64, least - 1, least, least + live];
        levels.extend([
            least + live + 2 * row,
            least + live + 50 * row,
            200_000,
            page_bytes,
        ]);
        levels.push(1 << 20);
        // По возрастанию: строка компоновщика по `pixel_bytes` (S1-75 П3, Р3) длиннее
        // прежней, и `least + live + 50 * row` с ним — выше 200 000.
        levels.sort_unstable();
        for memory in levels {
            for threads in [1, 4] {
                let mut o = options.clone();
                o.limits.memory = memory;
                o.threads = threads;
                let mut passes = 0u32;
                let (result, _, _) = {
                    let mut count = |_: u32, _: ifpdf_render::Plates| {
                        passes += 1;
                        Ok(())
                    };
                    ifpdf_render::render_rows_measured(&doc, &page, &o, &mut count)
                };
                match result {
                    Ok(_) => {
                        let (got, _, _) = rows_measured(&doc, &page, &o);
                        let got = got.expect("строки");
                        assert!(
                            got.plates == whole.plates,
                            "компоновщик {composing}, memory {memory}, потоков {threads}: \
                             строки ≠ рендеру в памяти"
                        );
                        assert!(
                            passes <= last_passes || threads == 4,
                            "memory {memory}: проходов {passes} > {last_passes}"
                        );
                        if threads == 1 {
                            last_passes = passes;
                        }
                        drawn_from = drawn_from.min(memory);
                        most_passes = most_passes.max(passes);
                    }
                    Err(Error::Limit { what: "memory", .. }) => {
                        assert_eq!(passes, 0, "отказ memory после строк");
                        refused_below = refused_below.max(memory);
                    }
                    Err(e) => panic!("memory {memory}: {e:?}"),
                }
            }
        }
        assert!(
            refused_below < drawn_from && refused_below < least + live,
            "компоновщик {composing}: отказ memory при {refused_below}, рисует от \
             {drawn_from}; наименьшая память {least}, рабочая А {live}"
        );
        assert!(refused_below >= least - 1, "ниже наименьшей памяти — отказ");
        assert!(last_passes == 1, "вся страница в пределе — один проход");
        assert!(most_passes >= 3, "проходов не больше {most_passes}");
    }
}

/// Ч2 S1-75 П3 (Р3): один проход — только если в `memory` входят пластины, буфер страницы
/// компоновщика (при нём) и память А. Предел между «пластины + А» и «пластины +
/// компоновщик + А» (с группой прозрачности) и между «пластины» и «пластины + А» (без
/// неё): проходов больше одного, столько же, сколько в плане `passes` (повторов R / 2
/// нет), строки — как у рендера в памяти; 4 потока. Откат О3 (в проверке одного прохода
/// нет компоновщика и А) — проход один, тест падает.
#[test]
fn plan_counts_compositor_and_a() {
    let body = "0 0 1 0 k 0 0 200 300 re f 0.2 0.5 0 0.1 k 20 20 100 250 re f";
    // Пластины 200 × 300 × 4 = 240 000 байт; буфер страницы компоновщика — 4 процессных
    // канала и альфа по байту: 200 × 300 × 5 = 300 000; память А — 7 потолков по 1 КиБ
    // (`small_a`).
    let (plates, compositor, a) = (240_000u64, 300_000u64, 7 * 1024u64);
    for (composing, memory) in [(true, 400_000u64), (false, plates + a / 2)] {
        assert!(memory > plates + if composing { a } else { 0 });
        assert!(memory < plates + a + if composing { compositor } else { 0 });
        let mut pdf = Pdf::new("0 0 200 300", &format!("/G gs {body}"));
        pdf.resources = if composing {
            "/ExtGState << /G << /ca 0.5 /BM /Multiply >> >>".into()
        } else {
            "/ExtGState << /G << >> >>".into()
        };
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("страница 1").expect("страница");
        let mut options = Options::new(72);
        small_a(&mut options);
        let whole = ifpdf_render::render(&doc, &page, &options).expect("в памяти");
        options.limits.memory = memory;
        options.threads = 4;
        let outcome = census(&doc, &page, &options);
        let plan = ifpdf_render::passes(&doc, &page, &options, &outcome).expect("план");
        let mut passes = 0u32;
        let (result, _, _) = {
            let mut count = |_: u32, _: ifpdf_render::Plates| {
                passes += 1;
                Ok(())
            };
            ifpdf_render::render_rows_measured(&doc, &page, &options, &mut count)
        };
        result.expect("проходами");
        assert!(passes > 1, "компоновщик {composing}: проход один");
        assert_eq!(
            passes, plan,
            "компоновщик {composing}: проходов не по плану"
        );
        let (got, _, _) = rows_measured(&doc, &page, &options);
        assert!(
            got.expect("строки").plates == whole.plates,
            "компоновщик {composing}: строки ≠ рендеру в памяти"
        );
    }
}

/// Густой путь (зубцы во всю высоту) и `n` прямоугольников — работа интерпретатора и
/// заливки на каждом проходе.
fn heavy_content(n: usize) -> String {
    let mut content = String::from("0 0 1 0 k 5 2 m ");
    for i in 0..300 {
        let x = if i % 2 == 0 { 195 } else { 5 };
        content.push_str(&format!("{x} {} l ", 2 + i));
    }
    content.push_str("h f 0.2 0.5 0 0.1 k ");
    for i in 0..n {
        content.push_str(&format!("{} {} 3 3 re f ", i % 190, (i * 7) % 290));
    }
    content
}

/// Работа потокового рендера (решение координатора 2026-12-02): фаза А повторяется на
/// каждом проходе, и работа интерпретатора и фазы А — сумма по проходам, а работа полос
/// (`pixels`) — один раз за страницу; итог `Rendered` — как у рендера одним проходом.
#[test]
fn passes_spend_work_of_every_pass() {
    let pdf = Pdf::new("0 0 200 300", &heavy_content(50));
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("страница 1").expect("страница");
    let options = Options::new(72);
    let (one, spent, content) = ifpdf_render::render_measured(&doc, &page, &options);
    let one = one.expect("одним проходом");
    assert!(spent.work > 0 && content.operators > 0 && spent.pixels > 0);
    for parts in [2u32, 3, 7] {
        let mut o = options.clone();
        o.pass_rows = 300u32.div_ceil(parts);
        let mut passes = 0u64;
        let (rows, total, total_content) = {
            let mut count = |_: u32, _: ifpdf_render::Plates| {
                passes += 1;
                Ok(())
            };
            ifpdf_render::render_rows_measured(&doc, &page, &o, &mut count)
        };
        let rows = rows.expect("проходами");
        assert_eq!(passes, u64::from(parts));
        let mut page_spent = rows.spent;
        page_spent.memory = one.spent.memory;
        assert_eq!(page_spent, one.spent, "{parts}: итог страницы");
        assert_eq!(rows.content, one.content, "{parts}: итог страницы");
        let p = u64::from(parts);
        assert_eq!(total_content.operators, p * content.operators, "{parts}");
        assert_eq!(total_content.bytes, p * content.bytes, "{parts}");
        assert_eq!(total.work, p * spent.work, "{parts}");
        assert_eq!(
            total.pixels, spent.pixels,
            "{parts}: полосы — раз за страницу"
        );
    }
}

/// Страница-бомба при малой памяти (решение координатора 2026-12-02): каждый проход
/// тратит работу интерпретатора из бюджета страницы — работа одного прохода в пределе,
/// а проходов много: отказ пределом работы до прохода, который бы его превысил, а не
/// работа в N раз дольше; сумма работы — не больше предела.
#[test]
fn pass_bomb_refuses_by_work() {
    let pdf = Pdf::new("0 0 200 300", &heavy_content(2000));
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("страница 1").expect("страница");
    let mut options = Options::new(72);
    let (_, _, content) = ifpdf_render::render_measured(&doc, &page, &options);
    // Предел — два с половиной прохода.
    options.content.operators = content.operators * 5 / 2;
    ifpdf_render::render(&doc, &page, &options).expect("одним проходом — в пределе");
    for rows in [1u32, 10, 100] {
        let mut o = options.clone();
        o.pass_rows = rows;
        let mut passes = 0u32;
        let (result, _, total) = {
            let mut count = |_: u32, _: ifpdf_render::Plates| {
                passes += 1;
                Ok(())
            };
            ifpdf_render::render_rows_measured(&doc, &page, &o, &mut count)
        };
        match result {
            Err(Error::Limit {
                what: "operators",
                need,
                limit,
            }) => {
                assert_eq!(limit, o.content.operators);
                assert_eq!(need, 3 * content.operators, "проходы по {rows}");
            }
            other => panic!("проходы по {rows}: {other:?}"),
        }
        assert_eq!(passes, 2, "проходы по {rows}");
        assert!(total.operators <= o.content.operators, "проходы по {rows}");
    }
}

/// План проходов без рендера (решение координатора 2026-12-02, п. 1): страница
/// 14 400 × 14 400 pt при 300 dpi (60 000² px, пластины больше 4 ГиБ) при `memory`
/// 4 ГиБ — проходы, а не отказ; при памяти на всю страницу — один проход.
#[test]
fn plan_of_large_page_is_passes() {
    let pdf = Pdf::new("0 0 14400 14400", "");
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("страница 1").expect("страница");
    let mut options = Options::new(300);
    let outcome = census(&doc, &page, &options);
    let geometry = ifpdf_render::geometry(&page, &options)
        .expect("геометрия")
        .value;
    assert_eq!((geometry.width, geometry.height), (60_000, 60_000));
    let plates = 4 * u64::from(geometry.width) * u64::from(geometry.height);
    assert!(plates > 4 << 30);
    let passes = ifpdf_render::passes(&doc, &page, &options, &outcome).expect("план");
    assert!(passes > 1, "{passes}");
    let rows = geometry.height.div_ceil(passes);
    assert!(
        2 * u64::from(rows) * 4 * u64::from(geometry.width) <= options.limits.memory,
        "{passes} проходов по {rows} строк"
    );
    // Один проход (S1-75 П3, Р3) — когда в `memory` входят пластины и память А: потолки
    // кешей и буферов фазы А по пределам (как `a_memory`); одних пластин мало.
    options.limits.memory = plates + phase_a(&options);
    assert_eq!(
        ifpdf_render::passes(&doc, &page, &options, &outcome).expect("план"),
        1
    );
    options.limits.memory = plates;
    let passes = ifpdf_render::passes(&doc, &page, &options, &outcome).expect("план");
    assert!(passes > 1, "одни пластины: {passes}");
    options.limits.memory = 1 << 20;
    assert!(matches!(
        ifpdf_render::passes(&doc, &page, &options, &outcome),
        Err(Error::Limit { what: "memory", .. })
    ));
}

/// S1-75 P3, fix after bundle 14 CI: a `memory` limit below phase A (the sum of its
/// ceilings — here of the default limits, over 2 GiB) leaves no pass plan. A page whose
/// buffers (plates and, with the compositor, its page buffer) fit the limit is one pass,
/// by the plan and by the render, rows as in memory; a byte below the buffers — a `memory`
/// refusal before the pass, `need` = the buffers, the plan and the render alike. Rollback
/// (no one-pass fallback below phase A) — a refusal at 1 MiB, `need` over 2 GiB.
#[test]
fn plan_below_a_draws_page_buffers() {
    let body = "0 0 1 0 k 0 0 200 300 re f 0.2 0.5 0 0.1 k 20 20 100 250 re f";
    for composing in [false, true] {
        let mut pdf = Pdf::new("0 0 200 300", &format!("/G gs {body}"));
        pdf.resources = if composing {
            "/ExtGState << /G << /ca 0.5 /BM /Multiply >> >>".into()
        } else {
            "/ExtGState << /G << >> >>".into()
        };
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(72);
        let whole = ifpdf_render::render(&doc, &page, &options).expect("in memory");
        // Plates 200 × 300 × 4 bytes; the compositor page buffer: 4 process channels and
        // alpha, a byte each (`device::compose::pixel_bytes`), 200 × 300 × 5.
        let buffers = 240_000u64 + if composing { 300_000 } else { 0 };
        // 1 MiB holds the buffers and the live memory of the page with room (the peak in
        // memory is below it; the stream may ask more than the peak — a retry with R / 2);
        // phase A holds `image_bytes` and more.
        let (peak, room) = (whole.spent.memory, 1u64 << 20);
        assert!(
            buffers < room && peak < room && room < options.limits.image_bytes,
            "compositor {composing}: peak {peak}"
        );
        for (memory, fits) in [(room, true), (buffers - 1, false)] {
            options.limits.memory = memory;
            let outcome = census(&doc, &page, &options);
            let plan = ifpdf_render::passes(&doc, &page, &options, &outcome);
            let mut passes = 0u32;
            let (result, _, _) = {
                let mut count = |_: u32, _: ifpdf_render::Plates| {
                    passes += 1;
                    Ok(())
                };
                ifpdf_render::render_rows_measured(&doc, &page, &options, &mut count)
            };
            if fits {
                result.expect("one pass");
                assert_eq!(
                    (plan.expect("plan"), passes),
                    (1, 1),
                    "compositor {composing}: plan and passes"
                );
                let (got, _, _) = rows_measured(&doc, &page, &options);
                assert!(
                    got.expect("rows").plates == whole.plates,
                    "compositor {composing}: rows ≠ render in memory"
                );
                continue;
            }
            assert_eq!(passes, 0, "compositor {composing}: rows before the refusal");
            for (side, got) in [("plan", plan.map(|_| ())), ("render", result.map(|_| ()))] {
                assert!(
                    matches!(
                        got,
                        Err(Error::Limit {
                            what: "memory",
                            need,
                            limit,
                        }) if need == buffers && limit == memory
                    ),
                    "compositor {composing}, {side}: {got:?}"
                );
            }
        }
        // Phase A and two plate rows fit, two rows with the compositor row do not (S1-75 P3,
        // second diff review, 1): a plate row is 200 × 4 × 2 = 1 600 bytes (twofold margin),
        // a compositor row 200 × 5 = 1 000, so A + 4 000 lies in [A + 3 200, A + 5 200).
        // Without the compositor the render plans R = 2 rows; with it no pass plan fits and
        // the buffers do — one pass. The plan counts the render's passes either way.
        // Rollback (the early one-pass check of `passes` with the compositor row only) —
        // the plan is one pass without the compositor.
        options.limits.memory = phase_a(&options) + 4_000;
        let outcome = census(&doc, &page, &options);
        let plan = ifpdf_render::passes(&doc, &page, &options, &outcome);
        let mut passes = 0u32;
        let (result, _, _) = {
            let mut count = |_: u32, _: ifpdf_render::Plates| {
                passes += 1;
                Ok(())
            };
            ifpdf_render::render_rows_measured(&doc, &page, &options, &mut count)
        };
        result.expect("render at A + 4 000");
        assert_eq!(
            (passes > 1, plan.expect("plan at A + 4 000")),
            (!composing, passes),
            "compositor {composing}: render passes {passes} and the plan at A + 4 000"
        );
    }
}

/// Phase A memory of the plan: the ceilings of the phase A caches and buffers by the limits,
/// summed as `a_memory` of `ifpdf-render` does (S1-75 P3, R3).
fn phase_a(options: &Options) -> u64 {
    [
        options.limits.clip_cache,
        options.fonts.cache as u64,
        options.fonts.memory as u64,
        options.limits.image_cache,
        options.color.cache as u64,
        options.limits.image_bytes,
        options.limits.codec_memory,
    ]
    .iter()
    .sum()
}

/// Перепись страницы для плана проходов — как у вызывающего [`ifpdf_render::passes`]
/// (`Interpreter::inks` с теми же пределами и матрицей устройства).
fn census(
    doc: &ifpdf_model::Document,
    page: &ifpdf_model::Page<'_>,
    options: &Options,
) -> ifpdf_content::Outcome {
    let geometry = ifpdf_render::geometry(page, options)
        .expect("геометрия")
        .value;
    ifpdf_content::Interpreter::new(
        doc,
        ifpdf_content::Options {
            limits: options.content,
            annotations: options.annotations,
            device: geometry.device,
        },
    )
    .expect("интерпретатор")
    .value
    .inks(page)
    .expect("перепись")
}

// ---------- Ч1 S1-75 П3 (Р2): одна распаковка изображения на страницу ----------

/// zlib без сжатия (RFC 1950; блоки «stored» RFC 1951, §3.2.4).
fn zlib(data: &[u8]) -> Vec<u8> {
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

/// Изображение DeviceCMYK 8 бит 50 × 60 во FlateDecode; данных — на `rows` строк.
fn flate_image(rows: u32, seed: u64) -> Vec<u8> {
    let mut lcg = Lcg(seed);
    let data: Vec<u8> = (0..50 * rows * 4).map(|_| lcg.below(256) as u8).collect();
    stream(
        "/Type /XObject /Subtype /Image /Width 50 /Height 60 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /Filter /FlateDecode",
        &zlib(&data),
    )
}

/// Страница 200 × 300 с изображениями `/A` (объект 5) и `/B` (объект 6).
fn image_doc(content: &str, a: &[u8], b: &[u8]) -> ifpdf_model::Document {
    let mut pdf = Pdf::new("0 0 200 300", content);
    pdf.resources = "/XObject << /A 5 0 R /B 6 0 R >>".into();
    pdf.objects = vec![a.to_vec(), b.to_vec()];
    open(&pdf.bytes())
}

const WHOLE_A: &str = "q 200 0 0 300 0 0 cm /A Do Q ";
const SMALL_A: &str = "q 100 0 0 150 50 70 cm /A Do Q ";
const WHOLE_B: &str = "q 0 -300 200 0 0 300 cm /B Do Q ";

/// Работа `image_work` страницы одним проходом.
fn image_work(doc: &ifpdf_model::Document, options: &Options) -> u64 {
    let page = doc.page(1).expect("страница 1").expect("страница");
    let (rendered, spent, _) = ifpdf_render::render_measured(doc, &page, options);
    rendered.expect("одним проходом");
    spent.image_work
}

/// Ч1 (Р2): изображение Flate на всю страницу и тот же поток вторым `Do`. Проходами по 7 и
/// 64 строк — строки, `Rendered::spent` (кроме `memory`), предупреждения и починки как у
/// одного прохода; `image_work` суммы проходов — одна распаковка потока (страница с одним
/// `Do`). Изображение больше остатка `image_bytes` кеш не берёт: оно распаковывается на
/// каждом проходе. Короткие данные Flate: заметки — как у одного прохода. Откат О1 (кеш
/// выключен) — распаковок больше одной.
#[test]
fn image_cache_decodes_once() {
    let (a, b) = (flate_image(60, 7501), flate_image(60, 7502));
    let short = flate_image(30, 7503);
    let options = Options::new(72);
    let one_a = image_work(&image_doc(WHOLE_A, &a, &b), &options);
    let one_b = image_work(&image_doc(WHOLE_B, &a, &b), &options);
    assert!(one_a > 0 && one_b > 0);
    // Изображение 50 × 60 × 4 = 12 000 байт: `image_bytes` берёт одно в кеш, второе — нет.
    let mut tight = options.clone();
    tight.limits.image_bytes = 18_000;
    // Короткие данные — вид Г: страница рисуется черновиком, починки — в итоге.
    let mut draft = options.clone();
    draft.draft = true;
    // Имя, содержимое, поток `/A`, пределы, `Do` потока `/A`, `Do` потока `/B`.
    let cases = [
        (
            "два Do одного потока",
            format!("{WHOLE_A}{SMALL_A}"),
            &a,
            &options,
            2,
            0,
        ),
        (
            "второе больше остатка",
            format!("{WHOLE_A}{WHOLE_B}"),
            &a,
            &tight,
            1,
            1,
        ),
        (
            "короткие данные",
            format!("{WHOLE_A}{SMALL_A}"),
            &short,
            &draft,
            2,
            0,
        ),
    ];
    for (name, content, a, options, a_dos, b_every) in cases {
        let doc = image_doc(&content, a, &b);
        let page = doc.page(1).expect("страница 1").expect("страница");
        let (one, spent, _) = ifpdf_render::render_measured(&doc, &page, options);
        let one = one.expect("одним проходом");
        let first = image_work(&image_doc(WHOLE_A, a, &b), options);
        if name == "короткие данные" {
            assert!(
                !one.repairs.is_empty(),
                "{name}: нет починки коротких данных"
            );
        } else {
            assert_eq!(spent.image_work, a_dos * first + b_every * one_b, "{name}");
        }
        for rows in [7u32, 64] {
            let mut o = options.clone();
            o.pass_rows = rows;
            let (got, total, _) = rows_measured(&doc, &page, &o);
            let got = got.expect("проходами");
            assert!(
                got.plates == one.plates,
                "{name}, {rows}: строки ≠ одному проходу"
            );
            let mut page_spent = got.spent;
            page_spent.memory = one.spent.memory;
            assert_eq!(page_spent, one.spent, "{name}, {rows}: итог страницы");
            assert_eq!(got.warnings, one.warnings, "{name}, {rows}");
            assert_eq!(got.repairs, one.repairs, "{name}, {rows}");
            let passes = u64::from(300u32.div_ceil(rows));
            assert_eq!(
                total.image_work,
                first + b_every * passes * one_b,
                "{name}, {rows}: распаковок не одна на поток в кеше"
            );
        }
    }
}

/// Ч1 (Р2): Flate в кеше, затем густая заливка, которой память хватает только без кеша:
/// кеш сброшен, проход повторён с тем же R (R / 2 нет) — диапазоны строк по плану, выход
/// тот же. Откат О4 (кеш не сбрасывается) — повтор с R / 2, диапазонов больше.
#[test]
fn image_cache_yields_to_memory() {
    let a = flate_image(60, 7504);
    let mut content = format!("{WHOLE_A}0 0 1 0 k 5 2 m ");
    for i in 0..300 {
        let x = if i % 2 == 0 { 195 } else { 5 };
        content.push_str(&format!("{x} {} l ", 2 + i));
    }
    content.push_str("h f");
    let doc = image_doc(&content, &a, &a);
    let page = doc.page(1).expect("страница 1").expect("страница");
    let mut options = Options::new(72);
    small_a(&mut options);
    options.limits.image_bytes = 1 << 20;
    let (one, _, one_content) = ifpdf_render::render_measured(&doc, &page, &options);
    let one = one.expect("одним проходом");
    options.pass_rows = 100;
    let (got, with_cache, _) = rows_measured(&doc, &page, &options);
    assert!(got.expect("проходами").plates == one.plates);
    // Пик с кешем (12 000 байт изображения) — на заливке; на байт ниже — только без кеша.
    options.limits.memory = with_cache.memory - 1;
    let mut ranges = Vec::new();
    let (result, _, content) = {
        let mut sink = |y0: u32, rows: ifpdf_render::Plates| {
            ranges.push((y0, rows.height));
            Ok(())
        };
        ifpdf_render::render_rows_measured(&doc, &page, &options, &mut sink)
    };
    result.expect("проходами без кеша");
    assert_eq!(
        ranges,
        [(0, 100), (100, 100), (200, 100)],
        "диапазоны не по плану"
    );
    assert_eq!(
        content.operators,
        4 * one_content.operators,
        "три прохода и один повтор"
    );
    let (got, _, _) = rows_measured(&doc, &page, &options);
    assert!(
        got.expect("строки").plates == one.plates,
        "строки ≠ одному проходу"
    );
}

/// Трафарет `/ImageMask` 1 бит 50 × 60 во FlateDecode.
fn flate_mask(seed: u64) -> Vec<u8> {
    let mut lcg = Lcg(seed);
    let data: Vec<u8> = (0..7 * 60).map(|_| lcg.below(256) as u8).collect();
    stream(
        "/Type /XObject /Subtype /Image /Width 50 /Height 60 /ImageMask true \
         /BitsPerComponent 1 /Filter /FlateDecode",
        &zlib(&data),
    )
}

/// Ч1 (Р2, решение координатора по шагу 5): изображение, открытое без чтения строк (ранний
/// выход: трафарет цветом `Separation /None` рисовать нечем — ISO 32000-2 §8.6.6.4), кеш не
/// берёт; тот же поток, видимый потом — во всю страницу в том же проходе или в нижней полосе,
/// то есть в следующих проходах, — проходами по 7 и 100 строк рисуется, как одним проходом
/// без кеша. Откат (в кеш идёт и запись без чтения строк) — второй `Do` пуст.
#[test]
fn image_cache_skips_unread_image() {
    let a = flate_mask(7505);
    let none = "/NN cs 1 scn q 200 0 0 300 0 0 cm /A Do Q ";
    let cases = [
        ("во всю страницу", "q 200 0 0 300 0 0 cm /A Do Q"),
        ("в нижней полосе", "q 100 0 0 50 50 10 cm /A Do Q"),
    ];
    let options = Options::new(72);
    let doc_of = |content: &str| {
        let mut pdf = Pdf::new("0 0 200 300", content);
        pdf.resources = "/XObject << /A 5 0 R >> /ColorSpace << /NN [/Separation /None \
             /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>] >>"
            .into();
        pdf.objects = vec![a.clone()];
        open(&pdf.bytes())
    };
    let render = |doc: &ifpdf_model::Document| {
        let page = doc.page(1).expect("страница 1").expect("страница");
        let (one, _, _) = ifpdf_render::render_measured(doc, &page, &options);
        one.expect("одним проходом")
    };
    let blank = render(&doc_of(none));
    for (name, visible) in cases {
        let doc = doc_of(&format!("{none}0 g {visible}"));
        let one = render(&doc);
        assert!(one.plates != blank.plates, "{name}: трафарет не виден");
        let page = doc.page(1).expect("страница 1").expect("страница");
        for rows in [7u32, 100] {
            let mut o = options.clone();
            o.pass_rows = rows;
            let (got, _, _) = rows_measured(&doc, &page, &o);
            assert!(
                got.expect("проходами").plates == one.plates,
                "{name}, {rows}: строки ≠ одному проходу"
            );
        }
    }
}

/// Ч2 (Р3; ревью диффа П3, 1): устройства серого и RGB, страница с группой
/// `/CS /DeviceCMYK` — буфер компоновщика по каналам группы (4 и альфа), а не вывода.
/// Предел — пластины + буфер по плоскостям вывода (они и альфа) + А с запасом 20 000: буфер
/// группы в него не помещается — план больше одного прохода, и рендер идёт столько же
/// проходов, без отказа `memory` и повтора R / 2; строки — как у рендера в памяти. Откат
/// (компоновщик в плане по плоскостям вывода) — план один проход, рендер — больше.
#[test]
fn plan_counts_page_group_channels() {
    let body = "0 0 1 0 k 0 0 200 300 re f 0.2 0.5 0 0.1 k 20 20 100 250 re f";
    for (process, planes) in [
        (ifpdf_render::Process::Gray, 1u64),
        (ifpdf_render::Process::Rgb, 3),
    ] {
        let mut pdf = Pdf::new("0 0 200 300", &format!("/G gs {body}"));
        pdf.page
            .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
        pdf.resources = "/ExtGState << /G << /ca 0.5 /BM /Multiply >> >>".into();
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("страница 1").expect("страница");
        let mut options = common::robust::on_device(&Options::new(72), process);
        small_a(&mut options);
        let whole = ifpdf_render::render(&doc, &page, &options).expect("в памяти");
        // Пластины 200 × 300 × `planes`; буфер по плоскостям вывода — они и альфа по байту:
        // 200 × 300 × (`planes` + 1), буфер группы — 200 × 300 × 5; память А — 7 потолков
        // по 1 КиБ (`small_a`).
        let (plates, output, group, a) = (
            60_000 * planes,
            60_000 * (planes + 1),
            300_000u64,
            7 * 1024u64,
        );
        options.limits.memory = plates + output + a + 20_000;
        assert!(options.limits.memory < plates + group + a);
        let outcome = census(&doc, &page, &options);
        let plan = ifpdf_render::passes(&doc, &page, &options, &outcome).expect("план");
        let mut passes = 0u32;
        let (result, _, _) = {
            let mut count = |_: u32, _: ifpdf_render::Plates| {
                passes += 1;
                Ok(())
            };
            ifpdf_render::render_rows_measured(&doc, &page, &options, &mut count)
        };
        result.expect("проходами");
        assert!(plan > 1, "{process:?}: план — один проход");
        assert_eq!(passes, plan, "{process:?}: проходов не по плану");
        let (got, _, _) = rows_measured(&doc, &page, &options);
        assert!(
            got.expect("строки").plates == whole.plates,
            "{process:?}: строки ≠ рендеру в памяти"
        );
    }
}

/// Ч1 (Р2; ревью диффа П3, 4): серое изображение Flate 50 × 60 с `/SMask` того же
/// размера и других данных — у маски свой ключ кеша (её поток): проходами по 7 и 64
/// строк строки как у одного прохода, `image_work` суммы проходов — как у одного прохода.
/// Откат «ключ маски = ключ изображения» — строки ≠ одному проходу.
#[test]
fn image_cache_keys_mask_apart() {
    let mut lcg = Lcg(7505);
    let mut gray = |extra: &str| {
        let data: Vec<u8> = (0..50 * 60).map(|_| lcg.below(256) as u8).collect();
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 50 /Height 60 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /Filter /FlateDecode{extra}"
            ),
            &zlib(&data),
        )
    };
    let image = gray(" /SMask 6 0 R");
    let mask = gray("");
    let doc = image_doc(WHOLE_A, &image, &mask);
    let page = doc.page(1).expect("страница 1").expect("страница");
    let options = Options::new(72);
    let (one, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
    let one = one.expect("одним проходом");
    for rows in [7u32, 64] {
        let mut o = options.clone();
        o.pass_rows = rows;
        let (got, total, _) = rows_measured(&doc, &page, &o);
        let got = got.expect("проходами");
        assert!(got.plates == one.plates, "{rows}: строки ≠ одному проходу");
        assert_eq!(
            total.image_work, spent.image_work,
            "{rows}: распаковок не одна на поток"
        );
    }
}

// ---------- C15 S1-75 P4c (E2): the mask of "smooth colour" by passes ----------

/// A page 60 × 48 with the three sources of the mask: a function shading (type 1) drawn
/// plainly, a Coons patch (type 6) and an image with `/Interpolate true` drawn larger than its
/// samples. With `group` the same shading is drawn once more under a transparency group with
/// `ca` 0.5: the page then has a compositor (also when the group is only in its resources),
/// and a composed object gives no source to the mask, so that page is a second fixture, not a
/// part of the first.
fn smooth_doc(group: bool) -> ifpdf_model::Document {
    let (content, resources) = if group {
        (
            "q 0 0 30 24 re W n /Sh1 sh Q \
             /G gs q 1 0 0 1 30 0 cm /Fm Do Q /G0 gs",
            "/ExtGState << /G << /ca 0.5 >> /G0 << /ca 1 >> >> \
             /Shading << /Sh1 5 0 R >> /XObject << /Fm 7 0 R >>",
        )
    } else {
        (
            "q 0 0 30 24 re W n /Sh1 sh Q \
             /Sh2 sh \
             q 24 0 0 20 32 26 cm /Im Do Q",
            "/Shading << /Sh1 5 0 R /Sh2 6 0 R >> /XObject << /Im 8 0 R >>",
        )
    };
    let mut pdf = Pdf::new("0 0 60 48", content);
    pdf.resources = resources.into();
    // A Coons patch (ISO 32000-2, 8.7.4.5.7, shading type 6): flag 0, 12 points round the
    // square 0–255 from its lower left corner, four corner colours.
    let mut patch = vec![0u8];
    for (x, y) in [
        (0u8, 0u8),
        (0, 85),
        (0, 170),
        (0, 255),
        (85, 255),
        (170, 255),
        (255, 255),
        (255, 170),
        (255, 85),
        (255, 0),
        (170, 0),
        (85, 0),
    ] {
        patch.extend([x, y]);
    }
    patch.extend([0u8, 80, 160, 255]);
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 0 }",
    );
    pdf.objects = vec![
        // 5: function shading over the left part of the page.
        b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] /Matrix [30 0 0 24 0 0] \
           /Function 9 0 R >>"
            .to_vec(),
        // 6: Coons patch in the upper left part.
        stream(
            "/ShadingType 6 /ColorSpace /DeviceGray /BitsPerCoordinate 8 /BitsPerComponent 8 \
             /BitsPerFlag 8 /Decode [2 28 26 46 0 1]",
            &patch,
        ),
        // 7: transparency group with the function shading.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 30 24] \
             /Group << /S /Transparency /CS /DeviceCMYK >> \
             /Resources << /Shading << /Sh1 5 0 R >> >>",
            b"/Sh1 sh",
        ),
        // 8: image 3 × 2, interpolated.
        stream(
            "/Type /XObject /Subtype /Image /Width 3 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            &[0, 128, 255, 255, 128, 0],
        ),
        function,
    ];
    open(&pdf.bytes())
}

/// The rows and masks of `render_rows_masked_measured`, joined: plates with samples, the
/// mask, sink calls.
fn masked(
    doc: &ifpdf_model::Document,
    page: &ifpdf_model::Page<'_>,
    options: &Options,
) -> (ifpdf_render::Rendered, u32) {
    let mut calls = 0u32;
    let mut parts: Vec<(ifpdf_render::Plates, Option<ifpdf_render::SmoothMask>)> = Vec::new();
    let (result, _, _) = {
        let mut sink =
            |y0: u32, rows: ifpdf_render::Plates, mask: Option<ifpdf_render::SmoothMask>| {
                assert_eq!(
                    y0,
                    parts.iter().map(|(rows, _)| rows.height).sum::<u32>(),
                    "rows in order"
                );
                if let Some(mask) = &mask {
                    assert_eq!(
                        (mask.width, mask.height, mask.sources.len()),
                        (rows.width, rows.height, (rows.width * rows.height) as usize),
                        "the mask of a call has the height of its rows"
                    );
                }
                calls += 1;
                parts.push((rows, mask));
                Ok(())
            };
        ifpdf_render::render_rows_masked_measured(doc, page, options, &mut sink)
    };
    let mut rendered = result.expect("by passes");
    assert!(rendered.smooth.is_none(), "the outcome keeps no mask");
    for (index, plane) in rendered.plates.planes.iter_mut().enumerate() {
        for (part, _) in &parts {
            match (&mut plane.samples, &part.planes[index].samples) {
                (ifpdf_render::Samples::U8(all), ifpdf_render::Samples::U8(rows)) => {
                    all.extend_from_slice(rows)
                }
                (ifpdf_render::Samples::U16(all), ifpdf_render::Samples::U16(rows)) => {
                    all.extend_from_slice(rows)
                }
                _ => panic!("bit depth of the passes"),
            }
        }
    }
    if parts.iter().any(|(_, mask)| mask.is_some()) {
        assert!(
            parts.iter().all(|(_, mask)| mask.is_some()),
            "a mask per call"
        );
        rendered.smooth = Some(ifpdf_render::SmoothMask {
            width: rendered.plates.width,
            height: parts.iter().map(|(rows, _)| rows.height).sum(),
            sources: parts
                .iter()
                .flat_map(|(_, mask)| mask.iter().flat_map(|mask| mask.sources.clone()))
                .collect(),
        });
    }
    (rendered, calls)
}

/// C15: `render` against `render_rows_masked` at pass rows 1 and ⌈H / 3⌉, band rows 1 and 7,
/// threads 1 and 4: plates, joined mask, warnings, repairs and `Spent` are equal; the sink is
/// called ⌈H / pass rows⌉ times, each mask of its call's height. Rollback R10 (the sink
/// gets no mask): the joined mask is `None`. Rollback R11 (the plan keeps the whole height
/// under `smooth_mask`): one sink call. Both fixtures of [`smooth_doc`]: the three sources,
/// and the shading under a transparency group.
#[test]
fn mask_by_passes_is_mask_of_render() {
    for group in [false, true] {
        let doc = smooth_doc(group);
        let page = doc.page(1).expect("страница 1").expect("страница");
        let mut options = Options::new(72);
        options.smooth_mask = true;
        let whole = ifpdf_render::render(&doc, &page, &options).expect("in memory");
        let mask = whole.smooth.as_ref().expect("the mask of render");
        let height = whole.plates.height;
        assert_eq!((mask.width, mask.height), (whole.plates.width, height));
        if !group {
            // The fixture holds what it says: every source is in the mask, and pixels
            // outside it.
            for source in [
                Some(ifpdf_render::Smooth::Shade),
                Some(ifpdf_render::Smooth::Patch),
                Some(ifpdf_render::Smooth::Interpolate),
                None,
            ] {
                assert!(mask.sources.contains(&source), "no pixel of {source:?}");
            }
        }
        let view = |r: &ifpdf_render::Rendered| {
            let mut spent = r.spent;
            spent.memory = 0;
            format!("{:?} {:?} {:?} {spent:?}", r.warnings, r.repairs, r.skipped)
        };
        for pass_rows in [1, height.div_ceil(3)] {
            for band_rows in [1, 7] {
                for threads in [1, 4] {
                    let mut o = options.clone();
                    o.pass_rows = pass_rows;
                    o.band_rows = band_rows;
                    o.threads = threads;
                    let (got, calls) = masked(&doc, &page, &o);
                    let case = format!(
                        "group {group}, pass rows {pass_rows}, band rows {band_rows}, \
                         threads {threads}"
                    );
                    assert_eq!(calls, height.div_ceil(pass_rows), "{case}: sink calls");
                    assert!(got.plates == whole.plates, "{case}: plates");
                    assert!(got.smooth == whole.smooth, "{case}: the joined mask");
                    assert_eq!(view(&got), view(&whole), "{case}");
                }
            }
        }
    }
}

/// C15: with `pass_rows` 0 and `limits.memory` holding the page without the mask and not
/// with it, the plan gives passes: R = ⌊(memory − phase A) / row bytes⌋, a row being the
/// plates with the twofold margin and the mask's byte per pixel. Without `smooth_mask` the
/// same limit is one pass. Rollback R15 (mask bytes left out of the row bytes): R is larger
/// and the calls are fewer.
#[test]
fn plan_counts_mask_bytes() {
    let doc = smooth_doc_plain();
    let page = doc.page(1).expect("страница 1").expect("страница");
    let mut options = Options::new(72);
    small_a(&mut options);
    let whole = ifpdf_render::render(&doc, &page, &options).expect("in memory");
    let (width, height) = (u64::from(whole.plates.width), whole.plates.height);
    let planes = whole.plates.planes.len() as u64;
    // The page without the mask fits exactly: plates and phase A.
    options.limits.memory = width * u64::from(height) * planes + phase_a(&options);
    let (plain, calls) = masked(&doc, &page, &options);
    assert_eq!(calls, 1, "without the mask the page is one pass");
    assert!(plain.smooth.is_none() && plain.plates == whole.plates);
    options.smooth_mask = true;
    let (got, calls) = masked(&doc, &page, &options);
    let rows = (options.limits.memory - phase_a(&options)) / (width * (planes * 2 + 1));
    assert!(calls >= 2, "the mask does not fit: passes, got {calls}");
    assert_eq!(
        calls,
        height.div_ceil(rows as u32),
        "passes by the plan with the mask byte in the row"
    );
    assert!(got.plates == whole.plates, "the rows of render");
    options.limits.memory = u64::MAX;
    let mask = ifpdf_render::render(&doc, &page, &options)
        .expect("with the mask")
        .smooth;
    assert!(mask.is_some() && got.smooth == mask, "the mask of render");
}

/// A page 40 × 36 with one function shading and no transparency: the plan has no
/// compositor term.
fn smooth_doc_plain() -> ifpdf_model::Document {
    let mut pdf = Pdf::new("0 0 40 36", "/Sh1 sh");
    pdf.resources = "/Shading << /Sh1 5 0 R >>".into();
    pdf.objects = vec![
        b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] /Matrix [40 0 0 36 0 0] \
           /Function 6 0 R >>"
            .to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ 0 0 }",
        ),
    ];
    open(&pdf.bytes())
}

/// C15: `render_rows` with `smooth_mask` runs the planned passes and returns no mask (the
/// one output change of S1-75 P4c: the mask goes out only through `render_rows_masked`).
#[test]
fn render_rows_drops_the_mask() {
    let doc = smooth_doc(false);
    let page = doc.page(1).expect("страница 1").expect("страница");
    let mut options = Options::new(72);
    options.smooth_mask = true;
    options.pass_rows = 5;
    let mut calls = 0u32;
    let rendered = ifpdf_render::render_rows(&doc, &page, &options, &mut |_, _| {
        calls += 1;
        Ok(())
    })
    .expect("by passes");
    assert!(rendered.smooth.is_none(), "render_rows keeps no mask");
    assert_eq!(
        calls,
        rendered.plates.height.div_ceil(5),
        "the planned passes"
    );
}
