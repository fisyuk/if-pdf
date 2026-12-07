//! Бриф S1-31, A1, A3, A4: работа прогона страницы не зависит от устройства дерева
//! страниц. Одна и та же страница в разных деревьях: прямое значение страницы в чужом
//! держателе (узел `/Pages`) списывается своим поддеревом, а не всем узлом (Р1).
//!
//! Откаты R1–R8 и что они роняют — в `docs/tasks/S1-31/result.md`.
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{build, form, stream};
use ifpdf_content::{ColorSpace, Feature, Inks, Interpreter, NoSink, Options, Outcome, Spent};
use ifpdf_model::{Bytes, Document, Limits, Name, ObjId, Page, Warning};

/// Содержимое страницы: пространство, ExtGState и форма из ресурсов по имени.
const CONTENT: &[u8] = b"/CS0 cs 1 sc 0 0 10 10 re f /G gs /F Do";

/// Ресурсы D: прямые подсловари категорий, форма 9 по ссылке.
const D: &str = "<</ColorSpace <</CS0 [/Separation /SpotA /DeviceCMYK <</FunctionType 2 \
                 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]>> /ExtGState <</G \
                 <</CA 1>>>> /XObject <</F 9 0 R>>>>";

/// Прямые `/Group` и `/Annots` в словаре страницы всех вариантов: пути `/Group`
/// (`run.rs`) и аннотаций (`memo.rs`) при чужом держателе.
const EXTRA: &str = "/Group <</S /Transparency>> /Annots [<</Type /Annot /Subtype /Square \
                     /Rect [0 0 1 1] /F 4 /AP <</N 9 0 R>>>>]";

/// Первая косвенная страница.
const FIRST: u32 = 1000;

/// Словарь страницы: `/Parent`, свой `/Resources` (или нет ключа) и `extra`.
fn page(parent: &str, resources: Option<&str>, extra: &str) -> String {
    let own = resources.map_or(String::new(), |found| format!(" /Resources {found}"));
    format!(
        "<</Type /Page /Parent {parent} /MediaBox [0 0 100 100] /Contents 4 0 R{own} {EXTRA}{extra}>>"
    )
}

/// Каталог 1, содержимое 4, форма 9 со своим `/Resources <<>>`.
fn base() -> BTreeMap<u32, Vec<u8>> {
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(4, stream(b"", CONTENT));
    objects.insert(9, form(b"0 0 1 1 re f", Some(b"<<>>"), b""));
    objects
}

/// Узел 2 с `count` косвенными страницами с `FIRST`; `node` — прочие ключи узла.
fn indirect(count: u32, node: &str, resources: Option<&str>) -> BTreeMap<u32, Vec<u8>> {
    let mut objects = base();
    let kids: String = (0..count)
        .map(|index| format!("{} 0 R ", FIRST + index))
        .collect();
    objects.insert(
        2,
        format!("<</Type /Pages /Kids [{kids}] /Count {count} {node}>>").into_bytes(),
    );
    for index in 0..count {
        objects.insert(FIRST + index, page("2 0 R", resources, "").into_bytes());
    }
    objects
}

/// Узел 2 с `count` прямыми словарями страниц в `/Kids`; `node` — прочие ключи узла.
fn direct(count: u32, node: &str, resources: Option<&str>, extra: &str) -> BTreeMap<u32, Vec<u8>> {
    let mut objects = base();
    let kids: String = (0..count)
        .map(|_| page("2 0 R", resources, extra) + " ")
        .collect();
    objects.insert(
        2,
        format!("<</Type /Pages /Kids [{kids}] /Count {count} {node}>>").into_bytes(),
    );
    objects
}

/// Варианты A1: имя, файл, число страниц.
fn variants() -> Vec<(&'static str, Vec<u8>, u32)> {
    let resources = format!("/Resources {D}");
    let mut v2 = indirect(1, "", Some("30 0 R"));
    v2.insert(30, D.as_bytes().to_vec());
    let mut v4 = indirect(1, "/Resources 30 0 R", None);
    v4.insert(30, D.as_bytes().to_vec());
    let mut v5 = base();
    v5.insert(
        2,
        format!("<</Type /Pages /Kids [3 0 R] /Count 1 {resources}>>").into_bytes(),
    );
    v5.insert(
        3,
        b"<</Type /Pages /Parent 2 0 R /Kids [1000 0 R] /Count 1>>".to_vec(),
    );
    v5.insert(FIRST, page("3 0 R", None, "").into_bytes());
    let mut v8 = base();
    v8.insert(
        2,
        format!(
            "<</Type /Pages /Kids [<</Type /Pages /Parent 2 0 R /Kids [1000 0 R] /Count 1 \
             {resources}>>] /Count 1>>"
        )
        .into_bytes(),
    );
    v8.insert(FIRST, page("2 0 R", None, "").into_bytes());
    vec![
        ("V1", build(&indirect(1, "", Some(D)), b""), 1),
        ("V2", build(&v2, b""), 1),
        ("V6(1)", build(&direct(1, "", Some(D), ""), b""), 1),
        ("V6(2000)", build(&direct(2000, "", Some(D), ""), b""), 2000),
        ("V3(1)", build(&indirect(1, &resources, None), b""), 1),
        (
            "V3(2000)",
            build(&indirect(2000, &resources, None), b""),
            2000,
        ),
        ("V4", build(&v4, b""), 1),
        ("V5", build(&v5, b""), 1),
        ("V7", build(&direct(1, &resources, None, ""), b""), 1),
        ("V8", build(&v8, b""), 1),
    ]
}

/// Варианты со своим `/Resources` у словаря страницы и с унаследованным.
const OWN: [&str; 4] = ["V1", "V2", "V6(1)", "V6(2000)"];
const INHERITED: [&str; 6] = ["V3(1)", "V3(2000)", "V4", "V5", "V7", "V8"];

fn open(bytes: &[u8], cached: bool) -> Document {
    let limits = if cached {
        Limits::default()
    } else {
        Limits {
            cache_items: 0,
            ..Limits::default()
        }
    };
    Document::open(Bytes::from(bytes.to_vec()), &limits).expect("файл открывается")
}

/// Прогоны, которые сравниваются.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Mode {
    Inks,
    Census,
    Run,
}

const MODES: [Mode; 3] = [Mode::Inks, Mode::Census, Mode::Run];

fn measured(interpreter: &Interpreter<'_>, page: &Page<'_>, mode: Mode) -> (Outcome, Spent) {
    let (result, spent) = match mode {
        Mode::Inks => interpreter.inks_measured(page),
        Mode::Census => interpreter.census_measured(page, &mut NoSink),
        Mode::Run => interpreter.run_measured(page, &mut NoSink),
    };
    let outcome = result.expect("прогон без отказа");
    assert_eq!(outcome.spent, spent);
    (outcome, spent)
}

/// Предупреждения без места: место у вариантов разное (`pdf.annots` — держатель
/// страницы и смещение его в файле), правка его не меняет.
fn texts(list: &[Warning]) -> Vec<(&'static str, String)> {
    list.iter()
        .map(|warning| (warning.code, warning.text.clone()))
        .collect()
}

/// Краски без места значений: `First` сравнивает и место тинт-функции
/// (`Src::same`: держатель и номер), а оно у вариантов разное по устройству — объект
/// 30, страница, узел. Сравнивается содержание: имена, ёмкость, компонента, намерение,
/// семейство, альтернативное пространство и значение функции.
type InksKey = (
    Vec<Name>,
    Vec<Name>,
    bool,
    Option<usize>,
    Vec<Option<(usize, Name, String)>>,
);

fn inks_key(inks: &Inks) -> InksKey {
    let first = inks
        .first
        .iter()
        .map(|first| {
            first.as_ref().map(|first| {
                let space = match first.space.as_ref() {
                    ColorSpace::Separation {
                        name,
                        alternate,
                        tint,
                    } => format!("Separation {name:?} {alternate:?} {:?}", tint.object()),
                    other => format!("иное {other:?}"),
                };
                (first.component, first.intent.clone(), space)
            })
        })
        .collect();
    (
        inks.spots.clone(),
        inks.dropped.clone(),
        inks.all,
        inks.capacity,
        first,
    )
}

/// Итог прогона страницы `number` без места предупреждений и значений красок.
#[derive(Clone, Debug, PartialEq)]
struct Got {
    spent: Spent,
    inks: InksKey,
    features: BTreeSet<Feature>,
    warnings: Vec<(&'static str, String)>,
    repairs: Vec<(&'static str, String)>,
}

fn got(bytes: &[u8], number: usize, mode: Mode, cached: bool) -> Got {
    let doc = open(bytes, cached);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("слои")
        .value;
    let page = doc
        .page(number)
        .expect("страница")
        .expect("страница читается");
    let (outcome, spent) = measured(&interpreter, &page, mode);
    // `pdf.annots` о прямой аннотации — в держателе страницы.
    for warning in outcome.warnings.iter().filter(|w| w.code == "pdf.annots") {
        assert_eq!(warning.object, Some(page.holder()), "{warning:?}");
    }
    Got {
        spent,
        inks: inks_key(&outcome.inks),
        features: outcome.features,
        warnings: texts(&outcome.warnings),
        repairs: texts(&outcome.repairs),
    }
}

/// Итоги всех вариантов (страница 1) по прогонам, с кешем и без.
fn table() -> BTreeMap<(&'static str, Mode, bool), Got> {
    let mut table = BTreeMap::new();
    for (name, bytes, _) in variants() {
        for mode in MODES {
            for cached in [true, false] {
                table.insert((name, mode, cached), got(&bytes, 1, mode, cached));
            }
        }
    }
    table
}

/// A1: `items` по группам, `held`, `memory`, без кеша, итог прогона.
#[test]
fn a1_tree_shape_does_not_change_page_work() {
    let table = table();
    for ((name, mode, cached), found) in &table {
        let spent = found.spent;
        eprintln!(
            "{name:9} {mode:?} кеш {cached:5}: items {} held {} memory {}",
            spent.items, spent.held, spent.memory
        );
    }
    for mode in MODES {
        let get = |name: &'static str| &table[&(name, mode, true)];
        // Группы: прямое = по ссылке, прямая страница = косвенная, ширина и глубина
        // дерева ни при чём (Р4).
        let own = get(OWN[0]).spent.items;
        for name in OWN {
            assert_eq!(get(name).spent.items, own, "{name} {mode:?}");
        }
        let inherited = get(INHERITED[0]).spent.items;
        for name in INHERITED {
            assert_eq!(get(name).spent.items, inherited, "{name} {mode:?}");
        }
        // Между группами — ровно пара `/Resources` словаря страницы.
        assert_eq!(own, inherited + 1, "{mode:?}");
        // `held` равен во всех вариантах: множество чужих держателей в него не входит.
        let held = get("V1").spent.held;
        for (name, _, _) in variants() {
            assert_eq!(get(name).spent.held, held, "held {name} {mode:?}");
        }
        // Память не зависит от ширины узла.
        assert_eq!(
            get("V3(1)").spent.memory,
            get("V3(2000)").spent.memory,
            "{mode:?}"
        );
        assert_eq!(
            get("V6(1)").spent.memory,
            get("V6(2000)").spent.memory,
            "{mode:?}"
        );
        // Итог прогона: краски — по содержанию, признаки — равны; предупреждения и
        // починки — по коду и тексту.
        let first = get("V1");
        for (name, _, _) in variants() {
            let other = get(name);
            assert_eq!(other.inks, first.inks, "{name} {mode:?}");
            assert_eq!(other.features, first.features, "{name} {mode:?}");
            assert_eq!(other.warnings, first.warnings, "{name} {mode:?}");
            assert_eq!(other.repairs, first.repairs, "{name} {mode:?}");
        }
        assert_eq!(first.inks.0.len(), 1, "{:?}", first.inks);
        assert!(first.inks.4[0].is_some(), "{:?}", first.inks);
        // Путь аннотаций пройден: прямая аннотация в `/Annots` даёт `pdf.annots`.
        assert!(
            first.warnings.iter().any(|(code, _)| *code == "pdf.annots"),
            "{:?}",
            first.warnings
        );
    }
    // Без кеша — тот же итог и та же работа.
    for ((name, mode, cached), found) in &table {
        if !cached {
            assert_eq!(
                found,
                &table[&(*name, *mode, true)],
                "{name} {mode:?} без кеша"
            );
        }
    }
}

/// A1, порядок: страницы K, 1, K одного интерпретатора подряд и в двух потоках дают
/// ту же работу, что страница 1 отдельно.
#[test]
fn a1_order_and_threads_do_not_change_page_work() {
    for (name, bytes, count) in variants() {
        if count == 1 {
            continue;
        }
        for mode in MODES {
            let alone = got(&bytes, 1, mode, true).spent;
            let doc = open(&bytes, true);
            let interpreter = Interpreter::new(&doc, Options::default())
                .expect("слои")
                .value;
            let last = count as usize;
            let run = |number: usize| {
                let page = doc.page(number).expect("страница").expect("страница");
                measured(&interpreter, &page, mode).1
            };
            for number in [last, 1, last] {
                assert_eq!(run(number), alone, "{name} {mode:?} стр. {number}");
            }
            std::thread::scope(|scope| {
                let handles = [last, 1].map(|first| {
                    let run = &run;
                    scope.spawn(move || [first, 1 + last - first].map(run))
                });
                for handle in handles {
                    for spent in handle.join().expect("поток") {
                        assert_eq!(spent, alone, "{name} {mode:?} потоки");
                    }
                }
            });
        }
    }
}

/// A3: форма с `/Resources 2 0 R` на сам узел — узел списывается целиком (Р1 (в)),
/// ровно как его байтовая копия отдельным объектом 41.
///
/// Расчёт: страница + поддерево D (по правилу (б)) + весь объект ресурсов формы 40.
/// `Parsed::items(2)` = `Parsed::items(41)`: тела побайтно равны. Поэтому
/// `items(A3) = items(A3′)`. Пропуск узла (R3) даёт A3 < A3′, двойное списание —
/// A3 > A3′.
#[test]
fn a3_reference_to_foreign_holder_reads_it_whole() {
    let content = [CONTENT, b" /H Do".as_slice()].concat();
    let resources = D.replace("/F 9 0 R", "/F 9 0 R /H 40 0 R");
    let node = format!("/Resources {resources}");
    let mut a3 = indirect(2000, &node, None);
    a3.insert(4, stream(b"", &content));
    let mut copy = a3.clone();
    a3.insert(40, form(b"0 0 1 1 re f", Some(b"2 0 R"), b""));
    copy.insert(40, form(b"0 0 1 1 re f", Some(b"41 0 R"), b""));
    let body = copy[&2].clone();
    copy.insert(41, body);
    for mode in MODES {
        for cached in [true, false] {
            let self_ref = got(&build(&a3, b""), 1, mode, cached).spent.items;
            let copied = got(&build(&copy, b""), 1, mode, cached).spent.items;
            eprintln!("A3 {mode:?} кеш {cached}: A3 {self_ref}, A3′ {copied}");
            assert_eq!(self_ref, copied, "{mode:?} кеш {cached}");
            // Узел с 2 000 ссылок в `/Kids` здесь действительно читается целиком.
            assert!(self_ref > 2000, "{self_ref}");
        }
    }
}

/// Работа страницы 1 без сверки места предупреждений: у копии держателя `pdf.annots`
/// стоит в копии, а не в `page.holder()`.
fn spent(bytes: &[u8], mode: Mode, cached: bool) -> Spent {
    let doc = open(bytes, cached);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("слои")
        .value;
    let page = doc.page(1).expect("страница").expect("страница читается");
    measured(&interpreter, &page, mode).1
}

/// Ревью диффа, С1: `/Kids 7 0 R` — прямые страницы в косвенном массиве 7, и у каждой
/// `/Annots 7 0 R` — тот же массив; словари страниц заодно аннотации Square с видом 9.
/// Модель разыменует `/Annots` сама, и прогон видит только прямые значения массива 7.
/// Массив читается целиком (Р1 (в)), ровно как его байтовая копия 8 в `/Annots 8 0 R`.
///
/// Расчёт: поддерево словаря страницы (б) + весь массив, `Parsed::items(7)` =
/// `Parsed::items(8)`: тела побайтно равны. Пропуск массива даёт меньше, двойное
/// списание — больше; аннотации исполняются в обоих файлах все.
#[test]
fn c1_page_reference_to_foreign_holder_reads_it_whole() {
    let file = |count: usize, annots: u32| {
        let one = format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources {D} /Subtype /Square /Rect [0 0 1 1] /F 4 /AP <</N 9 0 R>> \
             /Annots {annots} 0 R>> "
        );
        let array = format!("[{}]", one.repeat(count)).into_bytes();
        let mut objects = base();
        objects.insert(
            2,
            format!("<</Type /Pages /Kids 7 0 R /Count {count}>>").into_bytes(),
        );
        if annots != 7 {
            objects.insert(annots, array.clone());
        }
        objects.insert(7, array);
        build(&objects, b"")
    };
    for count in [1, 200] {
        let (shared, copied) = (file(count, 7), file(count, 8));
        for mode in MODES {
            for cached in [true, false] {
                let found = spent(&shared, mode, cached);
                let copy = spent(&copied, mode, cached);
                eprintln!(
                    "С1 K {count} {mode:?} кеш {cached}: items {} / {}, memory {} / {}",
                    found.items, copy.items, found.memory, copy.memory
                );
                assert_eq!(found, copy, "K {count} {mode:?} кеш {cached}");
                // Массив из K словарей по 45 элементов здесь действительно прочитан.
                assert!(found.items > 20 * count, "{}", found.items);
            }
        }
    }
}

/// Ревью диффа, Ж1: запись категории `/N 2 0 R` на сам узел и `/N gs` — узел
/// списывается целиком через `hold` (Р1 (в)), ровно как его байтовая копия 41 в
/// `/N 41 0 R`. Расчёт — как у A3, без формы 40: страница + поддерево D′ + весь
/// объект `/N`.
#[test]
fn a3_category_entry_to_foreign_holder_reads_it_whole() {
    let content = [CONTENT, b" /N gs".as_slice()].concat();
    let tree = |target: u32| {
        let resources = D.replace("<</CA 1>>", &format!("<</CA 1>> /N {target} 0 R"));
        let mut objects = indirect(2000, &format!("/Resources {resources}"), None);
        objects.insert(4, stream(b"", &content));
        objects
    };
    let self_ref = build(&tree(2), b"");
    let mut copy = tree(41);
    let body = copy[&2].clone();
    copy.insert(41, body);
    let copy = build(&copy, b"");
    for mode in MODES {
        for cached in [true, false] {
            let found = spent(&self_ref, mode, cached);
            let copied = spent(&copy, mode, cached);
            eprintln!(
                "Ж1 {mode:?} кеш {cached}: items {} / {}, memory {} / {}",
                found.items, copied.items, found.memory, copied.memory
            );
            assert_eq!(
                (found.items, found.memory),
                (copied.items, copied.memory),
                "{mode:?} кеш {cached}"
            );
            // Узел с 2 000 ссылок в `/Kids` здесь действительно читается целиком.
            assert!(found.items > 2000, "{}", found.items);
        }
    }
}

fn duplicate(warnings: &[Warning]) -> Vec<&Warning> {
    warnings
        .iter()
        .filter(|warning| warning.code == "pdf.duplicate_key")
        .collect()
}

/// A4: предупреждения разбора держателя прогон не повторяет (Р4).
#[test]
fn a4_holder_parse_warnings_stay_in_document() {
    // Повтор ключа в узле `/Pages`: прямой D у узла (как V3) и D по ссылке (как V4).
    let resources = format!("/Count 2 /Resources {D}");
    let mut by_ref = indirect(1, "/Count 2 /Resources 30 0 R", None);
    by_ref.insert(30, D.as_bytes().to_vec());
    for mode in MODES {
        let mut seen = Vec::new();
        for objects in [indirect(1, &resources, None), by_ref.clone()] {
            let bytes = build(&objects, b"");
            let doc = open(&bytes, true);
            assert_eq!(duplicate(doc.warnings()).len(), 1, "{mode:?}");
            let found = got(&bytes, 1, mode, true);
            assert!(
                !found
                    .warnings
                    .iter()
                    .any(|(code, _)| *code == "pdf.duplicate_key"),
                "{mode:?}: {:?}",
                found.warnings
            );
            seen.push(found.warnings);
        }
        assert_eq!(seen[0], seen[1], "{mode:?}");
    }
    // Повтор ключа в словаре страницы: у косвенной страницы предупреждение разбора её
    // объекта есть в итоге прогона; у прямой — только в предупреждениях документа.
    let mut indirect_page = indirect(1, "", Some(D));
    indirect_page.insert(FIRST, page("2 0 R", Some(D), " /X 1 /X 2").into_bytes());
    let direct_page = direct(1, "", Some(D), " /X 1 /X 2");
    for mode in MODES {
        let bytes = build(&indirect_page, b"");
        let doc = open(&bytes, true);
        let interpreter = Interpreter::new(&doc, Options::default())
            .expect("слои")
            .value;
        let page = doc.page(1).expect("страница").expect("страница");
        let (outcome, _) = measured(&interpreter, &page, mode);
        let found = duplicate(&outcome.warnings);
        assert_eq!(found.len(), 1, "{mode:?}: {:?}", outcome.warnings);
        assert_eq!(found[0].object, Some(ObjId::new(FIRST, 0)));

        let bytes = build(&direct_page, b"");
        let doc = open(&bytes, true);
        assert_eq!(duplicate(doc.warnings()).len(), 1, "{mode:?}");
        let found = got(&bytes, 1, mode, true);
        assert!(
            !found
                .warnings
                .iter()
                .any(|(code, _)| *code == "pdf.duplicate_key"),
            "{mode:?}: {:?}",
            found.warnings
        );
    }
}
