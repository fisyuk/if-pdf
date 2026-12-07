//! Враждебное дерево страниц: время и память не растут произведением частей файла
//! (принцип 7).
use std::time::{Duration, Instant};

use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::{Bytes, Category, Document, ErrorKind, Limits, ObjId, Object};

/// Корень с `/Kids` из `kids` и тела `bodies` (номер, тело); каталог 1, корень 2.
fn tree(kids: &str, count: usize, bodies: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let mut rows = vec![
        (0, Row::Free(65535)),
        (
            1,
            Row::At(file.obj(1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"), 0),
        ),
        (
            2,
            Row::At(
                file.obj(
                    2,
                    0,
                    format!("<< /Type /Pages /Count {count} /Kids [{kids}] >>").as_bytes(),
                ),
                0,
            ),
        ),
    ];
    for (number, body) in bodies {
        rows.push((*number, Row::At(file.obj(*number, 0, body), 0)));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = file.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    file.startxref(xref);
    file.0
}

/// 300 000 страниц без `/Parent` — 300 000 разных `pdf.page_tree`: повтор
/// предупреждения ищется по множеству, открытие не квадратично (ревью безопасности
/// S1-11; так же, как 300 000 ключей словаря в S1-10).
#[test]
fn hundreds_of_thousands_of_warnings_are_collected_in_linear_time() {
    const PAGES: u32 = 300_000;
    let bodies = (3..3 + PAGES)
        .map(|number| (number, b"<< /Type /Page /MediaBox [0 0 1 1] >>".to_vec()))
        .collect::<Vec<_>>();
    let kids = (3..3 + PAGES)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let pdf = tree(&kids, PAGES as usize, &bodies);
    let limits = Limits {
        entries: 1_000_000,
        chain_entries: 1_000_000,
        ..Limits::default()
    };
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &limits).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(document.page_count(), PAGES as usize);
    let warnings = document
        .warnings()
        .iter()
        .filter(|warning| warning.code == "pdf.page_tree")
        .count();
    assert_eq!(warnings, PAGES as usize);
    // Порог с запасом на медленную машину CI; откат — 179 с в --release.
    assert!(elapsed < Duration::from_secs(60), "{elapsed:?}");
}

/// Повторные ссылки в `/Kids` считаются против `Limits::entries`, как и первые: корень
/// из 100 001 ссылки на пустой узел и одной страницы — `Limit` при обходе.
#[test]
fn repeated_kids_references_count_against_entries() {
    let limits = Limits::default();
    let mut kids = "5 0 R ".repeat(limits.entries + 1);
    kids.push_str("3 0 R");
    let bodies = vec![
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] >>".to_vec(),
        ),
        (
            5,
            b"<< /Type /Pages /Parent 2 0 R /Count 0 /Kids [] >>".to_vec(),
        ),
    ];
    let pdf = tree(&kids, 1, &bodies);
    let started = Instant::now();
    let error = Document::open(Bytes::from(pdf), &limits).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(
        error
            .message
            .contains("too many /Kids items in the page tree with repeats"),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(20));
    // Ровно `entries` ссылок проходят.
    let mut kids = "5 0 R ".repeat(limits.entries - 1);
    kids.push_str("3 0 R");
    let pdf = tree(&kids, 1, &bodies);
    let document = Document::open(Bytes::from(pdf), &limits).unwrap();
    assert_eq!(document.page_count(), 1);
}

/// Бомба из узлов без листьев: узел `k` — `/Kids [k+1 k+1]`, последний пуст, рядом одна
/// страница. Ссылок `/Kids` и листьев мало, проверку `/Count` дерево проходит, а
/// раскрытие путей удваивается на каждом уровне. Посещений узлов при раскрытии не
/// больше `Limits::entries`: 17 уровней — 131 071 посещение при пределе 100 000.
#[test]
fn a_bomb_of_empty_nodes_is_a_limit() {
    let limits = Limits::default();
    let levels = 17u32;
    let mut bodies = vec![(
        3,
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] >>".to_vec(),
    )];
    for level in 0..levels {
        let number = 5 + level;
        let kids = if level + 1 == levels {
            String::new()
        } else {
            format!("{0} 0 R {0} 0 R", number + 1)
        };
        bodies.push((
            number,
            format!("<< /Type /Pages /Parent 2 0 R /Count 0 /Kids [{kids}] >>").into_bytes(),
        ));
    }
    let pdf = tree("5 0 R 3 0 R", 1, &bodies);
    let started = Instant::now();
    let Err(error) = Document::open(Bytes::from(pdf), &limits) else {
        panic!("бомба из пустых узлов открылась без Limit");
    };
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(
        error
            .message
            .contains("too many page tree nodes with repeats"),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// Файл из тел `bodies` (номер, тело); каталог — объект 1.
fn flat_file(bodies: &[(u32, String)]) -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let mut sorted = bodies.to_vec();
    sorted.sort_by_key(|(number, _)| *number);
    for (number, body) in &sorted {
        rows.push((*number, Row::At(file.obj(*number, 0, body.as_bytes()), 0)));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = file.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    file.startxref(xref);
    file.0
}

/// Каталог 1 с ключами `catalog`, корень 2, страница 3 с ключами `page`.
fn with_page(catalog: &str, page: &str, mut bodies: Vec<(u32, String)>) -> Vec<u8> {
    bodies.extend([
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (2, String::from("<< /Type /Pages /Count 1 /Kids [3 0 R] >>")),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> {page} >>"
            ),
        ),
    ]);
    flat_file(&bodies)
}

/// 1 000 OCG с `/PrintState /OFF`, номера 1000…1999, и массив 15 ссылок на них.
fn print_off_groups() -> Vec<(u32, String)> {
    let mut bodies = (1000..2000)
        .map(|number| {
            (
                number,
                String::from(
                    "<< /Type /OCG /Name (g) /Usage << /Print << /PrintState /OFF >> >> >>",
                ),
            )
        })
        .collect::<Vec<_>>();
    let refs = (1000..2000)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    bodies.push((15, format!("[{refs}]")));
    bodies
}

/// 100 000 записей `/AS` — ссылки на один словарь с `/OCGs` из 1 000 OCG: запись и
/// состояние OCG читаются один раз, а не 10^8 раз (ревью безопасности S1-11).
#[test]
fn as_entries_sharing_one_dictionary_are_read_once() {
    let mut bodies = print_off_groups();
    bodies.push((
        14,
        String::from("<< /Event /Print /OCGs 15 0 R /Category [/Print] >>"),
    ));
    let entries = "14 0 R ".repeat(100_000);
    let pdf = with_page(
        &format!("/OCProperties << /OCGs 15 0 R /D << /AS [{entries}] >> >>"),
        "",
        bodies,
    );
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let layers = document.layers().unwrap();
    let elapsed = started.elapsed();
    assert_eq!(layers.groups().len(), 1_000);
    assert!(layers.groups().iter().all(|id| !layers.is_on(*id)));
    assert!(layers.groups().iter().all(|id| layers.is_on_default(*id)));
    // Порог с запасом на медленную машину CI; откат — 179 с в --release.
    assert!(elapsed < Duration::from_secs(60), "{elapsed:?}");
}

/// Пар «запись `/AS`, OCG» больше `Limits::items` — `Limit`.
#[test]
fn as_pairs_beyond_items_are_a_limit() {
    let mut bodies = print_off_groups();
    bodies.push((
        14,
        String::from("<< /Event /Print /OCGs 15 0 R /Category [/Print] >>"),
    ));
    bodies.push((
        16,
        String::from("<< /Event /Print /OCGs 17 0 R /Category [/Print] >>"),
    ));
    let refs = (1000..2000)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    bodies.push((17, format!("[{refs}]")));
    let pdf = with_page(
        "/OCProperties << /OCGs 15 0 R /D << /AS [14 0 R 16 0 R] >> >>",
        "",
        bodies,
    );
    let document = Document::open(Bytes::from(pdf.clone()), &Limits::default()).unwrap();
    document.layers().unwrap();
    let limits = Limits {
        items: 1_500,
        ..Limits::default()
    };
    let document = Document::open(Bytes::from(pdf), &limits).unwrap();
    let error = document.layers().unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(error.message.contains("too many pairs"), "{error}");
}

/// 200 000 ссылок в `/Annots` на один виджет с цепочкой `/Parent` в 60 узлов:
/// аннотация разбирается один раз (ревью безопасности S1-11).
#[test]
fn a_repeated_annotation_is_read_once() {
    let mut bodies = Vec::new();
    for level in 0..60u32 {
        let number = 100 + level;
        let parent = if level == 59 {
            String::from("/FT /Tx /T (f)")
        } else {
            format!("/Parent {} 0 R", number + 1)
        };
        bodies.push((number, format!("<< {parent} >>")));
    }
    bodies.push((
        21,
        String::from("<< /Type /Annot /Subtype /Widget /Rect [0 0 10 10] /F 4 /Parent 100 0 R >>"),
    ));
    bodies.push((20, format!("[{}]", "21 0 R ".repeat(200_000))));
    let pdf = with_page("", "/Annots 20 0 R", bodies);
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let annotations = page.annotations().unwrap().value;
    let elapsed = started.elapsed();
    eprintln!("200 000 аннотаций: {elapsed:?}");
    assert_eq!(annotations.len(), 200_000);
    assert!(annotations.iter().all(|annotation| annotation.printed()));
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// `count` ключей-пустышек одной длины: словарь велик, а нужный ключ — в конце.
fn junk(count: usize) -> String {
    (0..count)
        .map(|index| format!("/J{index:07} 0"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Предел без кеша `ifpdf-cos`: каждый `get` разбирает объект заново, общий объект
/// внутри вызова читается один раз только за счёт памяти модели.
fn no_cache() -> Limits {
    Limits {
        cache_items: 0,
        ..Limits::default()
    }
}

/// Поток содержимого с меткой.
const CONTENT: &str = "<< /Length 18 >>\nstream\n0 g 0 0 20 20 re f\nendstream";

/// Пустая форма для ресурсов и внешнего вида.
const FORM: &str =
    "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Length 0 >>\nstream\n\nendstream";

/// Ревью диффа S1-11, п. 1: `/Contents` из 50 000 ссылок после 50 000 ключей в словаре
/// страницы. Каждый элемент — шаг пути по словарю страницы: с индексом ключей
/// `ifpdf-cos` это O(log n), без него — 1,25·10⁹ сравнений имён.
#[test]
fn contents_after_many_keys_are_read_in_linear_time() {
    let page = format!("{} /Contents [{}]", junk(50_000), "4 0 R ".repeat(50_000));
    let pdf = with_page("", &page, vec![(4, String::from(CONTENT))]);
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let contents = page.contents().unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(contents.len(), 50_000);
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Ревью диффа S1-11, п. 2: `entries` категории из 100 000 имён — один проход по
/// парам подсловаря.
#[test]
fn entries_of_a_large_category_are_read_in_one_pass() {
    let names = (0..100_000)
        .map(|index| format!("/X{index:07} 5 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![(5, String::from(FORM))];
    bodies.push((
        3,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /XObject << {names} >> >> >>"
        ),
    ));
    bodies.extend([
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (2, String::from("<< /Type /Pages /Count 1 /Kids [3 0 R] >>")),
    ]);
    let pdf = flat_file(&bodies);
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let entries = page.resources().entries(Category::XObject).unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(entries.len(), 100_000);
    assert!(
        entries
            .iter()
            .all(|(_, value)| value.id() == Some(ObjId::new(5, 0)))
    );
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Ревью диффа S1-11, п. 3: 5 000 элементов `/OutputIntents` — ссылки на один intent
/// с 50 000 ключей; кеша нет. Intent читается один раз за вызов.
#[test]
fn a_shared_output_intent_is_read_once_per_call() {
    let intent = format!(
        "<< /Type /OutputIntent {} /S /GTS_PDFX /OutputConditionIdentifier (x) >>",
        junk(50_000)
    );
    let catalog = format!("/OutputIntents [{}]", "6 0 R ".repeat(5_000));
    let pdf = with_page(&catalog, "", vec![(6, intent)]);
    let document = Document::open(Bytes::from(pdf), &no_cache()).unwrap();
    let started = Instant::now();
    let intents = document.output_intents().unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(intents.len(), 5_000);
    assert!(
        intents
            .iter()
            .all(|intent| intent.condition_identifier.as_deref() == Some(&b"x"[..]))
    );
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Ревью диффа S1-11, п. 3: 5 000 прямых виджетов с общим `/Parent` из 50 000 ключей;
/// кеша нет. Цепочка `/Parent` проходится один раз за вызов.
#[test]
fn a_shared_widget_parent_is_read_once_per_call() {
    let parent = format!("<< {} /FT /Tx /T (f) >>", junk(50_000));
    let widgets = "<< /Subtype /Widget /F 4 /Rect [0 0 1 1] /Parent 7 0 R >> ".repeat(5_000);
    let pdf = with_page("", &format!("/Annots [{widgets}]"), vec![(7, parent)]);
    let document = Document::open(Bytes::from(pdf), &no_cache()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let annotations = page.annotations().unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(annotations.len(), 5_000);
    assert!(annotations.iter().all(|annotation| annotation.printed()));
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Ревью диффа S1-11, п. 3: 5 000 аннотаций с общим `/AP`, в `/N` которого 50 000
/// состояний; кеша нет. `/AP` и состояние читаются один раз за вызов.
#[test]
fn a_shared_appearance_is_read_once_per_call() {
    let states = (0..50_000)
        .map(|index| format!("/S{index:07} 5 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let annots = "<< /Subtype /Square /F 4 /Rect [0 0 1 1] /AP 8 0 R /AS /Z >> ".repeat(5_000);
    let pdf = with_page(
        "",
        &format!("/Annots [{annots}]"),
        vec![
            (5, String::from(FORM)),
            (8, format!("<< /N << {states} /Z 5 0 R >> >>")),
        ],
    );
    let document = Document::open(Bytes::from(pdf), &no_cache()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let annotations = page.annotations().unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(annotations.len(), 5_000);
    assert!(annotations.iter().all(|annotation| {
        annotation.appearance.as_ref().and_then(|value| value.id()) == Some(ObjId::new(5, 0))
    }));
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Ревью диффа S1-11, п. 4: 1 000 страниц, `/Rotate` и `/UserUnit` каждой — ссылки на
/// массивы из 200 000 нулей; кеша нет. Ссылки разыменовываются при открытии один раз
/// на объект; отказа нет — `pdf.rotate` и `pdf.user_unit` на шаге `page`.
#[test]
fn attribute_references_are_read_once_at_open() {
    let heavy = format!("[{}]", "0 ".repeat(200_000));
    let mut bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (8, heavy.clone()),
        (9, heavy),
    ];
    let kids = (0..1_000)
        .map(|index| format!("{} 0 R", 100 + index))
        .collect::<Vec<_>>()
        .join(" ");
    bodies.push((
        2,
        format!("<< /Type /Pages /Count 1000 /Kids [{kids}] /MediaBox [0 0 200 100] >>"),
    ));
    for index in 0..1_000u32 {
        bodies.push((
            100 + index,
            String::from(
                "<< /Type /Page /Parent 2 0 R /Resources << >> /Rotate 8 0 R /UserUnit 9 0 R >>",
            ),
        ));
    }
    let pdf = flat_file(&bodies);
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &no_cache()).unwrap();
    for number in 1..=document.page_count() {
        let page = document.page(number).unwrap().unwrap();
        assert_eq!((page.rotate(), page.user_unit()), (0, 1.0));
        let codes = page
            .warnings()
            .iter()
            .map(|warning| warning.code)
            .collect::<Vec<_>>();
        assert_eq!(codes, ["pdf.rotate", "pdf.user_unit"]);
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Предел с `file_bytes` в 1 000 000 байт: копии повторов в итоге вызова — не больше.
fn small_copies() -> Limits {
    Limits {
        file_bytes: 1_000_000,
        ..Limits::default()
    }
}

/// Найдено по пути (ревью диффа S1-11): повтор ссылки на аннотацию с `/Subtype` длиной
/// 200 000 байт копирует имя в каждый элемент итога. 4 повтора — 800 000 байт, в
/// пределе; 100 повторов — 20 МБ при `file_bytes` в 1 000 000 — `Limit`, а не память
/// по числу элементов.
#[test]
fn copies_of_a_repeated_annotation_are_bounded() {
    let name = "A".repeat(200_000);
    let annotation = format!("<< /Subtype /{name} /F 4 /Rect [0 0 1 1] >>");
    for (repeats, refused) in [(4, false), (100, true)] {
        let annots = format!("/Annots [{}]", "7 0 R ".repeat(repeats));
        let pdf = with_page("", &annots, vec![(7, annotation.clone())]);
        let document = Document::open(Bytes::from(pdf), &small_copies()).unwrap();
        let page = document.page(1).unwrap().unwrap();
        match page.annotations() {
            Ok(read) => {
                assert!(!refused, "{repeats}");
                assert_eq!(read.value.len(), repeats);
            }
            Err(error) => {
                assert!(refused, "{repeats}: {error}");
                assert_eq!(error.kind, ErrorKind::Limit, "{error}");
                assert!(
                    error.message.contains("copies of names and strings"),
                    "{error}"
                );
            }
        }
    }
}

/// То же для `/OutputIntents`: `/OutputConditionIdentifier` длиной 200 000 байт.
#[test]
fn copies_of_a_repeated_output_intent_are_bounded() {
    let identifier = "x".repeat(200_000);
    let intent =
        format!("<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier ({identifier}) >>");
    for (repeats, refused) in [(4, false), (100, true)] {
        let catalog = format!("/OutputIntents [{}]", "6 0 R ".repeat(repeats));
        let pdf = with_page(&catalog, "", vec![(6, intent.clone())]);
        let document = Document::open(Bytes::from(pdf), &small_copies()).unwrap();
        match document.output_intents() {
            Ok(read) => {
                assert!(!refused, "{repeats}");
                assert_eq!(read.value.len(), repeats);
            }
            Err(error) => {
                assert!(refused, "{repeats}: {error}");
                assert_eq!(error.kind, ErrorKind::Limit, "{error}");
                assert!(
                    error.message.contains("copies of names and strings"),
                    "{error}"
                );
            }
        }
    }
}

/// Перепроверка ревью диффа S1-11, п. 1: прямые аннотации с `/Subtype` — ссылкой на
/// одно имя длиной 200 000 байт. Каждая аннотация копирует имя в свой итог: 4 — в
/// пределе, 100 — `Limit` при `file_bytes` в 1 000 000, а не 20 МБ копий.
#[test]
fn copies_of_a_shared_subtype_are_bounded() {
    let name = format!("/{}", "A".repeat(200_000));
    for (count, refused) in [(4, false), (100, true)] {
        let annots = "<< /Subtype 9 0 R /F 4 /Rect [0 0 1 1] >> ".repeat(count);
        let pdf = with_page("", &format!("/Annots [{annots}]"), vec![(9, name.clone())]);
        let document = Document::open(Bytes::from(pdf), &small_copies()).unwrap();
        let page = document.page(1).unwrap().unwrap();
        match page.annotations() {
            Ok(read) => {
                assert!(!refused, "{count}");
                assert_eq!(read.value.len(), count);
            }
            Err(error) => {
                assert!(refused, "{count}: {error}");
                assert_eq!(error.kind, ErrorKind::Limit, "{error}");
            }
        }
    }
}

/// Перепроверка ревью диффа S1-11, п. 1: прямые output intents с
/// `/OutputConditionIdentifier` — ссылкой на одну строку длиной 200 000 байт.
#[test]
fn copies_of_a_shared_condition_identifier_are_bounded() {
    let identifier = format!("({})", "x".repeat(200_000));
    for (count, refused) in [(4, false), (100, true)] {
        let intents = "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier 9 0 R >> "
            .repeat(count);
        let pdf = with_page(
            &format!("/OutputIntents [{intents}]"),
            "",
            vec![(9, identifier.clone())],
        );
        let document = Document::open(Bytes::from(pdf), &small_copies()).unwrap();
        match document.output_intents() {
            Ok(read) => {
                assert!(!refused, "{count}");
                assert_eq!(read.value.len(), count);
            }
            Err(error) => {
                assert!(refused, "{count}: {error}");
                assert_eq!(error.kind, ErrorKind::Limit, "{error}");
            }
        }
    }
}

/// 20 000 страниц и `/Rotate` из `rotate` у корня или у каждой страницы.
fn pages_with_rotate(root: &str, page: &str, bodies: Vec<(u32, String)>) -> Vec<u8> {
    let kids = (0..20_000)
        .map(|index| format!("{} 0 R", 100 + index))
        .collect::<Vec<_>>()
        .join(" ");
    let mut all = bodies;
    all.push((1, String::from("<< /Type /Catalog /Pages 2 0 R >>")));
    all.push((
        2,
        format!(
            "<< /Type /Pages /Count 20000 /Kids [{kids}] /MediaBox [0 0 200 100] /Resources << >> {root} >>"
        ),
    ));
    for index in 0..20_000u32 {
        all.push((
            100 + index,
            format!("<< /Type /Page /Parent 2 0 R {page} >>"),
        ));
    }
    flat_file(&all)
}

/// `open` и `page(n)` всех страниц; у каждой — `pdf.rotate` и поворот 0.
fn open_all_pages(pdf: Vec<u8>) -> Duration {
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    for number in 1..=document.page_count() {
        let page = document.page(number).unwrap().unwrap();
        assert_eq!(page.rotate(), 0);
        assert_eq!(page.warnings().len(), 1);
    }
    started.elapsed()
}

/// Перепроверка ревью диффа S1-11, п. 2: `/Rotate` корня — имя в 10 000 000 байт,
/// 20 000 страниц. Атрибут берётся из записи без копии: иначе 200 ГБ копий.
#[test]
fn a_huge_inherited_name_is_not_copied_per_page() {
    let name = format!("/Rotate /{}", "A".repeat(10_000_000));
    let elapsed = open_all_pages(pages_with_rotate(&name, "", Vec::new()));
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Перепроверка ревью диффа S1-11, п. 2: `/Rotate` каждой из 20 000 страниц — ссылка на
/// одно имя в 10 000 000 байт. Объект читается при `open` один раз и не копируется ни
/// на запись, ни на страницу.
#[test]
fn a_huge_referenced_name_is_not_copied_per_record() {
    let name = format!("/{}", "A".repeat(10_000_000));
    let pdf = pages_with_rotate("", "/Rotate 7 0 R", vec![(7, name)]);
    let elapsed = open_all_pages(pdf);
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Перепроверка ревью диффа S1-11, п. 2: страница под двумя узлами с равным `/Rotate`
/// — именем в 10 000 000 байт; 49 990 повторов пары. Пара узлов сравнивается один раз,
/// иначе 500 ГБ сравнений.
#[test]
fn equal_huge_attributes_are_compared_once() {
    let name = format!("/{}", "A".repeat(10_000_000));
    let pairs = 49_990;
    let bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (
            2,
            format!(
                "<< /Type /Pages /Count {} /Kids [{}] /MediaBox [0 0 200 100] /Resources << >> >>",
                2 * pairs,
                "5 0 R 6 0 R ".repeat(pairs)
            ),
        ),
        (
            5,
            format!("<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [7 0 R] /Rotate {name} >>"),
        ),
        (
            6,
            format!("<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [7 0 R] /Rotate {name} >>"),
        ),
        (7, String::from("<< /Type /Page /Parent 5 0 R >>")),
    ];
    let pdf = flat_file(&bodies);
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(document.page_count(), 2 * pairs);
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Перепроверка ревью диффа S1-11, тот же класс в модели: `/Type` словаря `/OC` —
/// ссылкой на имя в 5 000 000 байт; 50 000 вызовов `visible` не копируют его, иначе
/// 250 ГБ копий.
#[test]
fn a_huge_oc_type_name_is_not_copied_per_call() {
    let name = format!("/{}", "A".repeat(5_000_000));
    let pdf = with_page(
        "",
        "",
        vec![(9, name), (10, String::from("<< /Type 9 0 R >>"))],
    );
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let layers = document.layers().unwrap();
    let oc = Object::Ref(ObjId::new(10, 0));
    let started = Instant::now();
    for _ in 0..50_000 {
        assert!(layers.visible(&oc).unwrap().value);
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Перепроверка ревью диффа S1-11, тот же класс в модели: 20 000 аннотаций с общим
/// `/AP` и `/AS` — ссылкой на одно имя в 20 000 000 байт. Состояние ищется один раз на
/// пару «словарь `/N`, объект `/AS`», а не сравнением имени на каждой аннотации.
#[test]
fn a_huge_shared_state_name_is_looked_up_once() {
    let name = format!("/{}", "A".repeat(20_000_000));
    let annots = "<< /Subtype /Square /F 4 /Rect [0 0 1 1] /AP 8 0 R /AS 9 0 R >> ".repeat(20_000);
    let pdf = with_page(
        "",
        &format!("/Annots [{annots}]"),
        vec![
            (5, String::from(FORM)),
            (8, String::from("<< /N << /Off 5 0 R >> >>")),
            (9, name),
        ],
    );
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let annotations = page.annotations().unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(annotations.len(), 20_000);
    assert!(
        annotations
            .iter()
            .all(|annotation| annotation.appearance.is_none())
    );
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Перепроверка ревью диффа S1-11, тот же класс в модели: `/OCGs` словаря OCMD —
/// массив по ссылке со строкой в 5 000 000 байт. 50 000 вызовов `visible` отказывают,
/// не копируя массив, иначе 250 ГБ копий.
#[test]
fn ocgs_items_are_not_copied_per_call() {
    let text = format!("({})", "x".repeat(5_000_000));
    let pdf = with_page(
        "",
        "",
        vec![
            (9, format!("[{text}]")),
            (10, String::from("<< /Type /OCMD /OCGs 9 0 R >>")),
        ],
    );
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let layers = document.layers().unwrap();
    let oc = Object::Ref(ObjId::new(10, 0));
    let started = Instant::now();
    for _ in 0..50_000 {
        let error = layers.visible(&oc).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Перепроверка ревью диффа S1-11, тот же класс в модели: 50 000 прямых записей `/AS`
/// в `/D` с `/Event` — ссылкой на одно имя в 5 000 000 байт. Имя сравнивается без
/// копии, иначе 250 ГБ копий.
#[test]
fn a_huge_shared_event_name_is_not_copied_per_entry() {
    let name = format!("/{}", "A".repeat(5_000_000));
    let entries = "<< /Event 9 0 R /OCGs [] >> ".repeat(50_000);
    let pdf = with_page(
        &format!("/OCProperties << /OCGs [] /D << /AS [{entries}] >> >>"),
        "",
        vec![(9, name)],
    );
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let started = Instant::now();
    let layers = document.layers().unwrap();
    let elapsed = started.elapsed();
    assert!(layers.groups().is_empty());
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Перепроверка ревью диффа S1-11, решение координатора: `/Resources` 20 000 страниц —
/// ссылка на объект с повтором ключа в 10 000 000 байт. Предупреждение
/// `pdf.duplicate_key` ленивого объекта идёт в каждую страницу; цитата ключа в нём
/// ограничена 64 байтами, иначе 200 ГБ копий текста.
#[test]
fn a_huge_duplicate_key_is_not_quoted_per_page() {
    let key = format!("/{}", "K".repeat(10_000_000));
    let resources = format!("<< /Font << {key} 1 {key} 2 >> >>");
    let pdf = pages_with_rotate("", "/Resources 9 0 R", vec![(9, resources)]);
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let started = Instant::now();
    for number in 1..=document.page_count() {
        let page = document.page(number).unwrap().unwrap();
        let codes: Vec<_> = page.warnings().iter().map(|warning| warning.code).collect();
        assert_eq!(codes, ["pdf.duplicate_key"]);
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Перепроверка ревью диффа S1-11, бомба `b13`: общий `/Resources` 1 000 страниц —
/// словарь с ключом `/A` 499 000 раз. Предупреждений о повторе в значении — 16 и одно
/// сводное; иначе каждая страница повторяла бы 498 999 предупреждений.
#[test]
fn duplicate_key_warnings_of_shared_resources_are_capped() {
    let pages = 1_000;
    let kids = (0..pages)
        .map(|index| format!("{} 0 R", 100 + index))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (
            2,
            format!("<< /Type /Pages /Count {pages} /Kids [{kids}] /MediaBox [0 0 200 100] >>"),
        ),
        (7, format!("<< {}>>", "/A 0 ".repeat(499_000))),
    ];
    for index in 0..pages {
        bodies.push((
            100 + index,
            String::from("<< /Type /Page /Parent 2 0 R /Resources 7 0 R >>"),
        ));
    }
    let document = Document::open(Bytes::from(flat_file(&bodies)), &Limits::default()).unwrap();
    let started = Instant::now();
    for number in 1..=document.page_count() {
        let page = document.page(number).unwrap().unwrap();
        assert_eq!(page.warnings().len(), 17);
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}
