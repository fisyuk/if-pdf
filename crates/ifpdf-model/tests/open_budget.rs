//! A1 брифа S1-32: работа сборки вида открытия. Счёт разборов `File::get` при
//! `cache_items: 0` (сборка разбирает каждый объект, кроме объектов листьев, не больше
//! одного раза), бюджет `Limits::open_items` — логические чтения без объектов листьев,
//! переполнение не глотается, ленивые шаги бюджета не несут, пересборка вида после
//! правки — несёт. Ожидаемые числа — расчётом в комментариях.
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::{Bytes, Document, Error, ErrorKind, Limits, Name, ObjId, Object, Put, Warning};

/// Файл из тел (номер, тело); каталог — объект 1.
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

fn junk(items: usize) -> String {
    format!("[{}]", "0 ".repeat(items))
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// Кеш по умолчанию и без кеша: итог открытия от кеша не зависит.
const CACHES: [usize; 2] = [4_000_000, 0];

fn limits(cache_items: usize, open_items: usize) -> Limits {
    Limits {
        cache_items,
        open_items,
        ..Limits::default()
    }
}

fn open(pdf: &[u8], limits: &Limits) -> Result<Document, Error> {
    Document::open(Bytes::from(pdf.to_vec()), limits)
}

/// Разборов `File::get` с открытия файла. `File::open` сам `get` не зовёт: после
/// `Document::open` это разборы сборки вида.
fn parses(doc: &Document) -> usize {
    doc.store().file().map_or(0, |file| file.parse_count())
}

fn uncached() -> Limits {
    limits(0, Limits::default().open_items)
}

/// Круговой обход узлов: корень `/Kids` — K = 5 узлов по кругу R = 80 раз (400 ссылок),
/// у узла `/Resources << >>`, `/Junk [J]` и одна косвенная страница. Повтор узла
/// узнаётся по номеру до чтения: разборов 1 (каталог) + 1 (корень) + 5 узлов +
/// 5 страниц = 12, а не 2 + 400 + 5 = 407.
#[test]
fn round_robin_nodes_are_parsed_once() {
    const K: u32 = 5;
    const R: u32 = 80;
    let kids = (0..R)
        .flat_map(|_| 3..3 + K)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", K * R),
        ),
    ];
    for node in 3..3 + K {
        let page = node + K;
        bodies.push((
            node,
            format!(
                "<< /Type /Pages /Parent 2 0 R /Kids [{page} 0 R] /Count 1 /Resources << >> /Junk {} >>",
                junk(100)
            ),
        ));
        bodies.push((
            page,
            format!("<< /Type /Page /Parent {node} 0 R /MediaBox [0 0 1 1] >>"),
        ));
    }
    let doc = open(&file(&bodies), &uncached()).unwrap();
    assert_eq!(parses(&doc), 12);
    assert_eq!(doc.page_count(), (K * R) as usize);
}

/// Круговой обход листьев: корень `/Kids` — 5 косвенных страниц по кругу R = 80 раз.
/// Объект листа сборка не держит, поэтому повтор ловит только проверка номера до
/// чтения: разборов 1 + 1 + 5 = 7, а не 2 + 400 = 402.
#[test]
fn round_robin_leaves_are_parsed_once() {
    const K: u32 = 5;
    const R: u32 = 80;
    let kids = (0..R)
        .flat_map(|_| 3..3 + K)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", K * R),
        ),
    ];
    for page in 3..3 + K {
        bodies.push((
            page,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Junk {} >>",
                junk(100)
            ),
        ));
    }
    let doc = open(&file(&bodies), &uncached()).unwrap();
    assert_eq!(parses(&doc), 7);
    assert_eq!(doc.page_count(), (K * R) as usize);
}

/// Фикстура бюджета (таблица A1 брифа). Вес — `Parsed::items`: пара словаря и элемент
/// массива — 1.
///
/// | № | Тело | Вес |
/// |---|---|---|
/// | 1 | каталог `/Type /Pages /OCProperties` | 3 |
/// | 2 | корень `/Type /Kids [3 4] /Count` | 3 + 2 = 5 |
/// | 3, 4 | узлы `/Type /Parent /Kids 6 0 R /Count` | 4 и 4 |
/// | 5 | страница — лист | не считается |
/// | 6 | `[5 0 R]` — общий `/Kids` узлов 3 и 4 | 1, читается дважды |
/// | 7 | `[0 0 1 1]` — `/MediaBox 7 0 R` страницы, читается в `derefs` | 4 |
/// | 8–11 | поток содержимого, `/OCProperties`, аннотация, OCG | открытие не читает |
///
/// Логические чтения: 1, 2, 3, 6, (5 — лист), 4, 6 (память сборки), 7.
/// P = 3 + 5 + 4 + 1 + 4 + 1 + 4 = 22. Разборов без кеша — 7: 1, 2, 3, 6, 5, 4, 7.
fn budget_bodies() -> Vec<(u32, String)> {
    vec![
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /OCProperties 9 0 R >>".into(),
        ),
        (2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into()),
        (
            3,
            "<< /Type /Pages /Parent 2 0 R /Kids 6 0 R /Count 1 >>".into(),
        ),
        (
            4,
            "<< /Type /Pages /Parent 2 0 R /Kids 6 0 R /Count 1 >>".into(),
        ),
        (
            5,
            "<< /Type /Page /Parent 3 0 R /MediaBox 7 0 R /Contents 8 0 R /Annots [10 0 R] >>"
                .into(),
        ),
        (6, "[5 0 R]".into()),
        (7, "[0 0 1 1]".into()),
        (
            8,
            "<< /Length 18 >>\nstream\n0 g 0 0 20 20 re f\nendstream".into(),
        ),
        (9, "<< /OCGs [11 0 R] >>".into()),
        (
            10,
            "<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] >>".into(),
        ),
        (11, "<< /Type /OCG /Name (L) >>".into()),
    ]
}

/// Сумма логических чтений фикстуры бюджета.
const P: usize = 22;

/// Бюджет равен логическому счёту: с `open_items = P` файл открывается, с `P − 1` —
/// `Limit` на объекте 7, где сумма переходит предел. Это чтение — в `derefs`, которое
/// ошибку чтения глотает; сборка всё равно возвращает переполнение. Итог от кеша не
/// зависит.
#[test]
fn budget_is_the_logical_read_count() {
    let pdf = file(&budget_bodies());
    let mut refusals = Vec::new();
    for cache in CACHES {
        let doc = open(&pdf, &limits(cache, P)).unwrap();
        assert_eq!(doc.page_count(), 2);
        if cache == 0 {
            assert_eq!(parses(&doc), 7);
        }
        let error = open(&pdf, &limits(cache, P - 1)).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{error}");
        assert_eq!(error.kind.code(), "pdf.limit");
        assert_eq!(error.object, Some(id(7)), "{error}");
        assert_eq!(error.offset, doc.store().offset_of(id(7)), "{error}");
        assert!(error.message.contains("Limits::open_items"), "{error}");
        refusals.push(error);
    }
    assert_eq!(refusals[0], refusals[1]);
}

/// Ленивые шаги бюджета не несут: после открытия с `open_items = P` страницы,
/// аннотации, `/Contents` и слои читаются в обоих режимах кеша.
#[test]
fn lazy_steps_do_not_spend_the_budget() {
    let pdf = file(&budget_bodies());
    for cache in CACHES {
        let doc = open(&pdf, &limits(cache, P)).unwrap();
        let first = doc.page(1).unwrap().unwrap();
        let second = doc.page(2).unwrap().unwrap();
        assert_eq!(first.id(), Some(id(5)));
        assert_eq!(second.id(), Some(id(5)));
        assert_eq!(first.annotations().unwrap().value.len(), 1);
        assert_eq!(first.contents().unwrap().value.len(), 1);
        assert_eq!(doc.layers().unwrap().groups(), &[id(11)]);
    }
}

/// Пересборка вида после правки несёт бюджет: пара `/Foo 1` в каталоге — вес 4, сумма
/// пересборки P + 1 = 23, отказ на объекте 7. Правка откатывается, документ прежний.
#[test]
fn rebuild_after_edit_spends_the_budget() {
    let pdf = file(&budget_bodies());
    for cache in CACHES {
        let mut doc = open(&pdf, &limits(cache, P)).unwrap();
        let warnings: Vec<Warning> = doc.warnings().to_vec();
        let catalog = doc.get(id(1)).unwrap().unwrap();
        let error = doc
            .edit(id(1), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.insert(Name::new("Foo"), Object::Int(1));
                }
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{error}");
        assert_eq!(error.object, Some(id(7)), "{error}");
        let after = doc.store().get(id(1)).unwrap().unwrap();
        assert_eq!(after.body, catalog.body);
        assert_eq!(doc.page_count(), 2);
        assert_eq!(doc.warnings(), warnings.as_slice());
        assert!(doc.page(1).unwrap().is_ok());
    }
}

/// После переполнения сборка больше ничего не читает (ревью диффа S1-32, С1): `derefs`
/// глотает ошибку чтения, но следующие записи не разбирают свои значения и не держат
/// их в памяти сборки. K = 5 косвенных страниц, у i-й `/MediaBox Bi 0 R`,
/// Bi = `[0 0 1 1]` (номера 3 + K … 2 + 2K).
///
/// Вес: каталог 2, корень 3 + K, страницы — листья, Bi по 4. Открытие с
/// `open_items` = P = 2 + (3 + K) + 4K = 5 + 5K = 30 проходит. Правка каталога —
/// `/Foo` с массивом из 4K − 1 нулей, вес 4K: до B1 сумма пересборки
/// 2 + 4K + (3 + K) = P, на B1 — P + 4, отказ на B1.
///
/// Разборов `File::get` без кеша за неудачную правку: каталог правкой, корень, K
/// страниц, B1 — K + 3 = 8. Чтение после переполнения добавило бы B2 … BK: 2K + 2 = 12.
#[test]
fn rebuild_stops_reading_after_the_overflow() {
    const K: u32 = 5;
    let first_box = 3 + K;
    let mut bodies = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!(
                "<< /Type /Pages /Kids [{}] /Count {K} >>",
                (3..3 + K)
                    .map(|number| format!("{number} 0 R"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        ),
    ];
    for page in 3..3 + K {
        bodies.push((
            page,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox {} 0 R >>", page + K),
        ));
        bodies.push((page + K, "[0 0 1 1]".to_string()));
    }
    let pdf = file(&bodies);
    let budget = 5 + 5 * K as usize;
    for cache in CACHES {
        let mut doc = open(&pdf, &limits(cache, budget)).unwrap();
        assert_eq!(doc.page_count(), K as usize);
        let before = parses(&doc);
        let error = doc
            .edit(id(1), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    let zeros = vec![Object::Int(0); 4 * K as usize - 1];
                    dict.insert(Name::new("Foo"), Object::Array(zeros));
                }
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{error}");
        assert_eq!(error.object, Some(id(first_box)), "{error}");
        if cache == 0 {
            assert_eq!(parses(&doc) - before, K as usize + 3);
        }
        assert_eq!(doc.page_count(), K as usize);
        assert!(doc.page(1).unwrap().is_ok());
    }
}

/// Проверка номера до чтения сохраняет прежние итоги: цикл через повтор (`[A]`,
/// A → `[A]`) — отказ «цикл в /Kids»; повтор узла — одно предупреждение
/// `pdf.page_tree` «стоит в дереве не один раз», страницы — ещё раз.
#[test]
fn cycle_and_repeat_after_the_early_check() {
    let cycle = file(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
        (
            3,
            "<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 >>".into(),
        ),
    ]);
    let repeat = file(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        (2, "<< /Type /Pages /Kids [3 0 R 3 0 R] /Count 2 >>".into()),
        (
            3,
            "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R] /Count 1 >>".into(),
        ),
        (
            4,
            "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 1 1] >>".into(),
        ),
    ]);
    for cache in CACHES {
        let limits = limits(cache, Limits::default().open_items);
        let error = open(&cycle, &limits).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
        assert!(
            error.message.contains("cycle in /Kids: node 3 0"),
            "{error}"
        );
        let doc = open(&repeat, &limits).unwrap();
        assert_eq!(doc.page_count(), 2);
        let warnings: Vec<(&str, &str, Option<ObjId>)> = doc
            .warnings()
            .iter()
            .map(|warning| (warning.code, warning.text.as_str(), warning.object))
            .collect();
        assert_eq!(
            warnings,
            [(
                "pdf.page_tree",
                "object 3 0 stands in the page tree more than once",
                Some(id(3))
            )]
        );
    }
}
