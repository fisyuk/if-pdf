//! A3 брифа S1-32: вызовы модели читают общий объект один раз за вызов — места 2–12
//! таблицы Р1. M = 3 общих объекта, R = 50 повторов по кругу; контейнеры прямые, если
//! случай не говорит иного (косвенный контейнер дал бы +1 разбор). Разборов `File::get`
//! за вызов при `cache_items: 0` и итог вызова — расчётом в комментариях; равенство с
//! кешем по умолчанию — дополнительно.
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::{
    Annotation, Appearance, Bytes, Category, Document, ErrorKind, Limits, ObjId, Object, Read,
    Warning,
};

const M: u32 = 3;
const R: u32 = 50;
/// Мусор в общих объектах: тест считает разборы, а не время.
const J: usize = 10;

/// Файл из тел (номер, тело).
fn file(bodies: &[(u32, String)]) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let mut sorted = bodies.to_vec();
    sorted.sort_by_key(|(number, _)| *number);
    for (number, body) in &sorted {
        rows.push((
            *number,
            Row::At(builder.obj(*number, 0, body.as_bytes()), 0),
        ));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = builder.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    builder.startxref(xref);
    builder.0
}

/// Каталог 1 (`catalog` — свои ключи), корень 2, содержимое 4, страница 5 с `/Contents`
/// и `/Resources` из аргументов и ключами `page`; `objects` — прочие тела.
fn pdf(
    catalog: &str,
    contents: &str,
    resources: &str,
    page: &str,
    objects: &[(u32, String)],
) -> Vec<u8> {
    let mut bodies = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (2, "<< /Type /Pages /Kids [5 0 R] /Count 1 >>".to_string()),
        (4, stream("0 g 0 0 1 1 re f", "")),
        (
            5,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {contents} /Resources {resources} {page} >>"
            ),
        ),
    ];
    bodies.extend(objects.iter().cloned());
    file(&bodies)
}

fn stream(data: &str, entries: &str) -> String {
    format!(
        "<< /Length {} {entries} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

fn junk(items: usize) -> String {
    format!("[{}]", "0 ".repeat(items))
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// M × R ссылок по кругу на объекты `first`, `first + 1`, … `first + M − 1`.
fn circle(first: u32) -> String {
    (0..M * R)
        .map(|index| format!("{} 0 R", first + index % M))
        .collect::<Vec<_>>()
        .join(" ")
}

/// M ссылок на объекты `first`…: по одной.
fn once(first: u32) -> String {
    (first..first + M)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Номер элемента `index` круга.
fn nth(first: u32, index: usize) -> ObjId {
    id(first + index as u32 % M)
}

fn open(pdf: &[u8], limits: &Limits) -> Document {
    Document::open(Bytes::from(pdf.to_vec()), limits).unwrap()
}

fn uncached() -> Limits {
    Limits {
        cache_items: 0,
        ..Limits::default()
    }
}

/// Разборов `File::get` за `call`.
fn counted<T>(doc: &Document, call: impl FnOnce() -> T) -> (T, usize) {
    let parses = || doc.store().file().map_or(0, |file| file.parse_count());
    let before = parses();
    let value = call();
    (value, parses() - before)
}

/// Предупреждение по (`code`, `text`, `object`).
type Warned = (&'static str, String, Option<ObjId>);

fn warnings(warnings: &[Warning]) -> Vec<Warned> {
    warnings
        .iter()
        .map(|warning| (warning.code, warning.text.clone(), warning.object))
        .collect()
}

/// Итог вызова одной строкой: для равенства с кешем по умолчанию.
fn view(annotation: &Annotation) -> String {
    match annotation.appearance() {
        Appearance::Stream(stream) => format!("поток {:?}", stream.id()),
        Appearance::Own => "свой".into(),
        Appearance::Empty => "ничего".into(),
    }
}

fn annotations_summary(read: &Read<Vec<Annotation>>) -> String {
    let items: Vec<String> = read
        .value
        .iter()
        .map(|annotation| {
            format!(
                "{:?} {:?} {} {:?} {} {:?} {}",
                annotation.id,
                annotation.subtype,
                annotation.flags,
                annotation.rect,
                view(annotation),
                annotation.repair(),
                annotation.printed()
            )
        })
        .collect();
    format!("{items:?} {:?}", read.warnings)
}

/// `annotations()` страницы 1: итог и разборов за вызов.
fn annotations(doc: &Document) -> (Read<Vec<Annotation>>, usize) {
    let page = doc.page(1).unwrap().unwrap();
    counted(doc, || page.annotations().unwrap())
}

/// Итог `annotations()` с кешем по умолчанию равен итогу без кеша.
fn annotations_same_with_cache(pdf: &[u8], uncached: &Read<Vec<Annotation>>) {
    let doc = open(pdf, &Limits::default());
    let (cached, _) = annotations(&doc);
    assert_eq!(annotations_summary(&cached), annotations_summary(uncached));
}

const DIRECT_ANNOTATION: &str =
    "direct annotation dictionary in /Annots instead of an indirect reference (Table 30)";

/// Место 2: `/Annots` из M × R ссылок на M косвенных аннотаций. Разборов M = 3, без
/// проверки до разбора — M × R = 150. Итог: M × R аннотаций, `id` по кругу 10, 11, 12,
/// 10, …
#[test]
fn place_2_annotations_by_reference() {
    let objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| {
            (
                number,
                format!(
                    "<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /Junk {} >>",
                    junk(J)
                ),
            )
        })
        .collect();
    let pdf = pdf(
        "",
        "4 0 R",
        "<< >>",
        &format!("/Annots [{}]", circle(10)),
        &objects,
    );
    let doc = open(&pdf, &uncached());
    let (read, parses) = annotations(&doc);
    assert_eq!(parses, M as usize);
    assert_eq!(read.value.len(), (M * R) as usize);
    for (index, annotation) in read.value.iter().enumerate() {
        assert_eq!(annotation.id, Some(nth(10, index)), "{index}");
    }
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    annotations_same_with_cache(&pdf, &read);
}

/// Место 3: M × R прямых аннотаций, у каждой прямой `/AP << /N k 0 R >>` по кругу на
/// M потоков вида. Разборов M, без памяти — M × R. Итог: вид каждой — поток k по кругу.
#[test]
fn place_3_appearance_streams_by_reference() {
    let objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| {
            (
                number,
                stream(
                    "",
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Junk {}",
                        junk(J)
                    ),
                ),
            )
        })
        .collect();
    let annots: String = (0..(M * R) as usize)
        .map(|index| {
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /N {} 0 R >> >> ",
                nth(10, index).num
            )
        })
        .collect();
    let pdf = pdf(
        "",
        "4 0 R",
        "<< >>",
        &format!("/Annots [{annots}]"),
        &objects,
    );
    let doc = open(&pdf, &uncached());
    let (read, parses) = annotations(&doc);
    assert_eq!(parses, M as usize);
    assert_eq!(read.value.len(), (M * R) as usize);
    for (index, annotation) in read.value.iter().enumerate() {
        assert_eq!(
            view(annotation),
            format!("поток {:?}", Some(nth(10, index)))
        );
    }
    assert_eq!(
        warnings(&read.warnings),
        [("pdf.annots", DIRECT_ANNOTATION.to_string(), Some(id(5)))]
    );
    annotations_same_with_cache(&pdf, &read);
}

/// Место 4: `/Contents` из M × R ссылок на M потоков. Разборов M, без памяти — M × R.
/// Итог: M × R потоков, номера по кругу.
#[test]
fn place_4_contents() {
    let objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| (number, stream("", &format!("/Junk {}", junk(J)))))
        .collect();
    let pdf = pdf("", &format!("[{}]", circle(10)), "<< >>", "", &objects);
    let run = |doc: &Document| {
        let page = doc.page(1).unwrap().unwrap();
        counted(doc, || page.contents().unwrap())
    };
    let doc = open(&pdf, &uncached());
    let (read, parses) = run(&doc);
    assert_eq!(parses, M as usize);
    let ids: Vec<Option<ObjId>> = read.value.iter().map(|value| value.id()).collect();
    let expected: Vec<Option<ObjId>> = (0..(M * R) as usize)
        .map(|index| Some(nth(10, index)))
        .collect();
    assert_eq!(ids, expected);
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    let (cached, _) = run(&open(&pdf, &Limits::default()));
    assert_eq!(format!("{cached:?}"), format!("{read:?}"));
}

/// Место 5: `/ColorSpace` из M × R имён на M массивов по кругу. `Resources::entries` и
/// `ResourceCategory::entries` — M разборов на вызов, без памяти — M × R. Итог: M × R
/// пар, имена `/C0`, `/C1`, … в порядке файла, номера по кругу.
#[test]
fn place_5_resource_entries() {
    let objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| {
            (
                number,
                format!("[/Separation /S{number} /DeviceGray 9 0 R {}]", junk(J)),
            )
        })
        .chain([(
            9,
            "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>".to_string(),
        )])
        .collect();
    let spaces: String = (0..(M * R) as usize)
        .map(|index| format!("/C{index} {} 0 R ", nth(10, index).num))
        .collect();
    let pdf = pdf(
        "",
        "4 0 R",
        &format!("<< /ColorSpace << {spaces} >> >>"),
        "",
        &objects,
    );
    let expected: Vec<(String, Option<ObjId>)> = (0..(M * R) as usize)
        .map(|index| (format!("C{index}"), Some(nth(10, index))))
        .collect();
    let run = |doc: &Document| {
        let page = doc.page(1).unwrap().unwrap();
        let resources = page.resources().clone();
        let (whole, first) = counted(doc, || resources.entries(Category::ColorSpace).unwrap());
        let category = resources
            .category(Category::ColorSpace)
            .unwrap()
            .value
            .unwrap();
        let (sub, second) = counted(doc, || category.entries().unwrap());
        (whole, first, sub, second)
    };
    let doc = open(&pdf, &uncached());
    let (whole, first, sub, second) = run(&doc);
    assert_eq!((first, second), (M as usize, M as usize));
    for read in [&whole, &sub] {
        let got: Vec<(String, Option<ObjId>)> = read
            .value
            .iter()
            .map(|(name, value)| {
                (
                    String::from_utf8_lossy(name.as_bytes()).into_owned(),
                    value.id(),
                )
            })
            .collect();
        assert_eq!(got, expected);
        assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    }
    let (cached, _, cached_sub, _) = run(&open(&pdf, &Limits::default()));
    assert_eq!(format!("{cached:?}"), format!("{whole:?}"));
    assert_eq!(format!("{cached_sub:?}"), format!("{sub:?}"));
}

/// OCG `number`: `/Usage` из `usage`.
fn ocg(number: u32, usage: &str) -> (u32, String) {
    (
        number,
        format!(
            "<< /Type /OCG /Name (L{number}) {usage} /Junk {} >>",
            junk(J)
        ),
    )
}

/// `doc.layers()`: итог одной строкой (группы, состояния, предупреждения) и разборов.
fn layers(doc: &Document) -> (String, Vec<Warned>, usize) {
    let (layers, parses) = counted(doc, || doc.layers().unwrap());
    let states: Vec<(ObjId, bool, bool)> = (10..10 + M)
        .map(|number| {
            (
                id(number),
                layers.is_on(id(number)),
                layers.is_on_default(id(number)),
            )
        })
        .collect();
    (
        format!("{:?} {states:?}", layers.groups()),
        warnings(layers.warnings()),
        parses,
    )
}

/// `doc.layers()` без кеша и с кешем по умолчанию: итоги равны; итог без кеша.
fn layers_both(pdf: &[u8]) -> (String, Vec<Warned>, usize) {
    let uncached = layers(&open(pdf, &uncached()));
    let cached = layers(&open(pdf, &Limits::default()));
    assert_eq!((&cached.0, &cached.1), (&uncached.0, &uncached.1));
    uncached
}

/// Место 6: `/OCGs` из M × R ссылок. Разборов M, без проверки до разбора — M × R.
/// Итог: `groups()` — M номеров; все OCG `ON`.
#[test]
fn place_6_ocgs() {
    let objects: Vec<(u32, String)> = (10..10 + M).map(|number| ocg(number, "")).collect();
    let catalog = format!("/OCProperties << /OCGs [{}] /D << >> >>", circle(10));
    let pdf = pdf(&catalog, "4 0 R", "<< >>", "", &objects);
    let (summary, warnings, parses) = layers_both(&pdf);
    assert_eq!(parses, M as usize);
    let states: Vec<(ObjId, bool, bool)> = (10..10 + M)
        .map(|number| (id(number), true, true))
        .collect();
    assert_eq!(
        summary,
        format!("{:?} {states:?}", [id(10), id(11), id(12)])
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// Места 7 и 11: `/OCGs [M]`, `/D << /BaseState /OFF /ON [M × R] /OFF [M × R] >>`.
/// `/ON` и `/OFF` берут номера, прочитанные `read_groups`: разборов M. Без места 11
/// (множество на каждый массив) — 3M, без мест 7 и 11 — M + 2·M·R. Итог: `is_on` —
/// ложь (`/OFF` после `/ON`, как gs), `is_on_default` — истина (§8.11.4.5 b) у всех M;
/// предупреждение `/BaseState /OFF` и M `pdf.gs_reading`.
#[test]
fn places_7_and_11_on_and_off() {
    let objects: Vec<(u32, String)> = (10..10 + M).map(|number| ocg(number, "")).collect();
    let catalog = format!(
        "/OCProperties << /OCGs [{}] /D << /BaseState /OFF /ON [{}] /OFF [{}] >> >>",
        once(10),
        circle(10),
        circle(10)
    );
    let pdf = pdf(&catalog, "4 0 R", "<< >>", "", &objects);
    let (summary, warnings, parses) = layers_both(&pdf);
    assert_eq!(parses, M as usize);
    let states: Vec<(ObjId, bool, bool)> = (10..10 + M)
        .map(|number| (id(number), false, true))
        .collect();
    assert_eq!(
        summary,
        format!("{:?} {states:?}", [id(10), id(11), id(12)])
    );
    let mut expected = vec![(
        "pdf.oc",
        "/BaseState /OFF in /D (Table 101: ON in /D): all OCGs are OFF, then /ON".to_string(),
        Some(id(1)),
    )];
    expected.extend((10..10 + M).map(|number| {
        (
            "pdf.gs_reading",
            "standard: with /BaseState /OFF only /ON is applied (§8.11.4.5 b), OCG ON; \
             gs: /OFF is applied after /ON, OCG OFF"
                .to_string(),
            Some(id(number)),
        )
    }));
    assert_eq!(warnings, expected);
}

/// Место 8: `/AS` из M × R ссылок на M записей без `/Event /Print`. Разборов M, без
/// проверки до разбора — M × R. Итог: печатных состояний нет, все OCG `ON`.
#[test]
fn place_8_usage_entries() {
    let objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| {
            (
                number,
                format!("<< /Event /View /Category [/View] /Junk {} >>", junk(J)),
            )
        })
        .collect();
    let catalog = format!("/OCProperties << /OCGs [] /D << /AS [{}] >> >>", circle(10));
    let pdf = pdf(&catalog, "4 0 R", "<< >>", "", &objects);
    let (summary, warnings, parses) = layers_both(&pdf);
    assert_eq!(parses, M as usize);
    let states: Vec<(ObjId, bool, bool)> = (10..10 + M)
        .map(|number| (id(number), true, true))
        .collect();
    assert_eq!(summary, format!("[] {states:?}"));
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// Место 9: OCMD 8 с `/OCGs` из M × R ссылок; `layers()` взят до замера. `visible(8 0 R)`
/// — разборов M + 1 (OCMD и M OCG), без проверки до разбора — M × R + 1. Итог: видно
/// (все OCG `ON`, `/P /AnyOn`).
#[test]
fn place_9_ocmd_members() {
    let mut objects: Vec<(u32, String)> = (10..10 + M).map(|number| ocg(number, "")).collect();
    objects.push((8, format!("<< /Type /OCMD /OCGs [{}] >>", circle(10))));
    let catalog = format!("/OCProperties << /OCGs [{}] /D << >> >>", once(10));
    let pdf = pdf(&catalog, "4 0 R", "<< >>", "", &objects);
    let run = |doc: &Document| {
        let layers = doc.layers().unwrap();
        counted(doc, || layers.visible(&Object::Ref(id(8))).unwrap())
    };
    let (read, parses) = run(&open(&pdf, &uncached()));
    assert_eq!(parses, M as usize + 1);
    assert!(read.value);
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    let (cached, _) = run(&open(&pdf, &Limits::default()));
    assert_eq!(cached, read);
}

/// Место 10: M × R прямых аннотаций `/AP << /N 9 0 R >> /AS k 0 R`, `/AS` по кругу на M
/// имён; 9 — словарь состояний «имя → поток» на M потоков 20…. Разборов 2M + 1: 9, M
/// имён, M потоков; без проверки до чтения `/AS` — M × R + M + 1. Итог: вид каждой —
/// поток своего имени по кругу.
#[test]
fn place_10_appearance_state_by_reference() {
    let mut objects: Vec<(u32, String)> = (0..M)
        .map(|index| (10 + index, format!("/S{index}")))
        .collect();
    objects.extend((0..M).map(|index| {
        (
            20 + index,
            stream("", "/Type /XObject /Subtype /Form /BBox [0 0 1 1]"),
        )
    }));
    let states: String = (0..M)
        .map(|index| format!("/S{index} {} 0 R ", 20 + index))
        .collect();
    objects.push((9, format!("<< {states}>>")));
    let annots: String = (0..(M * R) as usize)
        .map(|index| {
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /N 9 0 R >> /AS {} 0 R >> ",
                nth(10, index).num
            )
        })
        .collect();
    let pdf = pdf(
        "",
        "4 0 R",
        "<< >>",
        &format!("/Annots [{annots}]"),
        &objects,
    );
    let doc = open(&pdf, &uncached());
    let (read, parses) = annotations(&doc);
    assert_eq!(parses, 2 * M as usize + 1);
    assert_eq!(read.value.len(), (M * R) as usize);
    for (index, annotation) in read.value.iter().enumerate() {
        assert_eq!(
            view(annotation),
            format!("поток {:?}", Some(nth(20, index)))
        );
    }
    assert_eq!(
        warnings(&read.warnings),
        [("pdf.annots", DIRECT_ANNOTATION.to_string(), Some(id(5)))]
    );
    annotations_same_with_cache(&pdf, &read);
}

/// Каталог: `/OCGs [M]` и `/D << /AS [entries] >>`; OCG с `/PrintState /OFF`.
fn usage_pdf(entries: &str, more: &[(u32, String)]) -> Vec<u8> {
    let mut objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| ocg(number, "/Usage << /Print << /PrintState /OFF >> >>"))
        .collect();
    objects.extend(more.iter().cloned());
    let catalog = format!(
        "/OCProperties << /OCGs [{}] /D << /AS [{entries}] >> >>",
        once(10)
    );
    pdf(&catalog, "4 0 R", "<< >>", "", &objects)
}

/// Итог `usage_pdf`: M печатных состояний `OFF` — `is_on` ложь, `is_on_default` истина;
/// M `pdf.gs_reading` о `/AS`.
fn assert_print_states(summary: &str, warnings: &[Warned]) {
    let states: Vec<(ObjId, bool, bool)> = (10..10 + M)
        .map(|number| (id(number), false, true))
        .collect();
    assert_eq!(
        summary,
        format!("{:?} {states:?}", [id(10), id(11), id(12)])
    );
    let expected: Vec<Warned> = (10..10 + M)
        .map(|number| {
            (
                "pdf.gs_reading",
                "standard: a printing application does not apply /AS (§8.11.4.5), OCG ON; gs: \
                 /AS with /Event /Print is applied, OCG OFF"
                    .to_string(),
                Some(id(number)),
            )
        })
        .collect();
    assert_eq!(warnings, expected.as_slice());
}

/// Предел пар «запись `/AS`, OCG» (`Limits::items`): для каждого `(items, refused)` —
/// `layers()` проходит или даёт прежний отказ.
fn assert_pairs(pdf: &[u8], cases: &[(usize, bool)]) {
    for &(items, refused) in cases {
        let limits = Limits {
            items,
            cache_items: 0,
            ..Limits::default()
        };
        let doc = open(pdf, &limits);
        match doc.layers() {
            Ok(_) => assert!(!refused, "items = {items}: отказа нет"),
            Err(error) => {
                assert!(refused, "items = {items}: {error}");
                assert_eq!(error.kind, ErrorKind::Limit, "{error}");
                assert!(
                    error
                        .message
                        .contains("too many pairs 'entry of /AS, OCG' in /D"),
                    "{error}"
                );
            }
        }
    }
}

/// Место 11: E = R прямых записей `/AS` с `/Event /Print` и прямым `/OCGs [M]` на те же
/// M OCG. `references` берёт номера, прочитанные `read_groups`: разборов 2M —
/// `read_groups` и `print_state`; без места 11 — M + E·M + M. Итог: M печатных
/// состояний, пар E·M.
#[test]
fn place_11_usage_groups_shared_by_entries() {
    let entry = format!(
        "<< /Event /Print /Category [/Print] /OCGs [{}] >> ",
        once(10)
    );
    let pdf = usage_pdf(&entry.repeat(R as usize), &[]);
    let (summary, warnings, parses) = layers_both(&pdf);
    assert_eq!(parses, 2 * M as usize);
    assert_print_states(&summary, &warnings);
    let pairs = (R * M) as usize;
    assert_pairs(&pdf, &[(pairs, false), (pairs - 1, true)]);
}

/// Место 12: E = R прямых записей `/AS` с `/Event /Print` и `/OCGs 30 0 R`, 30 = `[M]`.
/// Общий массив узнаётся по номеру до чтения: разборов 2M + 1; без проверки до чтения —
/// 2M + E. Итог: M печатных состояний, пар M — общий массив обходится один раз. Пар
/// меньше E·M: при `items = E·M − 1` отказа нет (`items` меньше E — `/AS` не прочесть,
/// поэтому ровно M этим пределом не проверить).
#[test]
fn place_12_usage_shared_groups_array() {
    let entry = "<< /Event /Print /Category [/Print] /OCGs 30 0 R >> ";
    let pdf = usage_pdf(
        &entry.repeat(R as usize),
        &[(30, format!("[{}]", once(10)))],
    );
    let (summary, warnings, parses) = layers_both(&pdf);
    assert_eq!(parses, 2 * M as usize + 1);
    assert_print_states(&summary, &warnings);
    assert_pairs(&pdf, &[((R * M) as usize - 1, false)]);
}

/// Пары `/AS` (решение 3 ревью, по образцу `tests/hostile.rs`): две записи с
/// `/Event /Print` и разными косвенными `/OCGs` 30 и 31, в каждом M × R ссылок по кругу.
/// Повторы в `references` остаются: пар 2·M·R = 300, при `items = 299` — прежний отказ,
/// при `items = 300` — нет.
#[test]
fn usage_pairs_count_repeats() {
    let entries = "<< /Event /Print /OCGs 30 0 R >> << /Event /Print /OCGs 31 0 R >>";
    let pdf = usage_pdf(
        entries,
        &[
            (30, format!("[{}]", circle(10))),
            (31, format!("[{}]", circle(10))),
        ],
    );
    let pairs = (2 * M * R) as usize;
    assert!(J < pairs - 1);
    assert_pairs(&pdf, &[(pairs, false), (pairs - 1, true)]);
}
