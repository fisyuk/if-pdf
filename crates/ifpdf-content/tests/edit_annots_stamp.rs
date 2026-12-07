//! Впечатывание аннотаций (бриф S1-57, «Проверки П2»): отказы (документ прежний), место
//! `GsRepair`, вид нулевой площади, `annots.dr` (Т5), строение выхода.
#[path = "edit_annots_inputs/mod.rs"]
mod inputs;

use std::collections::BTreeSet;

use ifpdf_content::edit::annots::{self, Annotations, GsKeys, Purpose, Report, Types};
use ifpdf_content::{Interpreter, NoSink, Options};
use ifpdf_model::{Body, Bytes, Document, EditOptions, ErrorKind, Limits, Name, ObjId, Object};
use inputs::{Doc, Input, stream};

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("вход открывается")
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

/// Режим gs `-dPreserveAnnots=false` (`purpose` — печать или экран).
fn gs(purpose: Purpose) -> Annotations {
    let mut plan = Annotations::gs(&GsKeys {
        preserve: false,
        ..GsKeys::default()
    });
    plan.purpose = purpose;
    plan
}

fn run(bytes: &[u8], plan: &Annotations) -> (Document, Result<Report, ifpdf_model::Error>) {
    let mut doc = open(bytes);
    let result = annots::apply(&mut doc, plan, &EditOptions::default());
    (doc, result)
}

/// Отказ: `Unsupported`, первая строка — `code`, документ прежний; перечень называет
/// объекты `ids`.
fn refused(name: &str, bytes: &[u8], plan: &Annotations, code: &str, ids: &[u32]) -> String {
    let (doc, result) = run(bytes, plan);
    let error = result.expect_err(name);
    assert_eq!(error.kind, ErrorKind::Unsupported, "{name}: {error:?}");
    assert!(
        error.message.starts_with(&format!("{code}: ")),
        "{name}: {}",
        error.message
    );
    for id in ids {
        assert!(
            error.message.contains(&format!("object {id} 0")),
            "{name}: объект {id} не в перечне: {}",
            error.message
        );
    }
    assert!(changed(&doc).is_empty(), "{name}: документ менялся");
    error.message
}

/// Одна аннотация `body` (подтип `subtype`) с видом; `page_extra`, `version`.
fn one(subtype: &str, extra: &str, page_extra: &str, version: &str) -> Input {
    let mut d = Doc::new();
    d.page_extra = page_extra.to_string();
    d.version = version.to_string();
    let ap = d.ap(1, "");
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /{subtype} /Rect [40 50 60 70] {extra} \
             /AP << /N {ap} 0 R >> >>"
        ),
        subtype,
        Some(1),
        true,
    );
    d.build("")
}

/// «Отказы» П2: ошибка, `Store::changed` пуст.
#[test]
fn refusals_leave_document_unchanged() {
    let print = gs(Purpose::Print);
    let flags = inputs::flags();
    refused(
        "flags: Link без вида с рамкой",
        &flags.bytes,
        &print,
        "annots.own_view",
        &[flags.by_subtype("Link")],
    );
    let widgets = inputs::widgets();
    let noap = widgets
        .annots
        .iter()
        .find(|a| a.subtype == "Widget" && a.view.is_none())
        .map(|a| a.id)
        .expect("поле без вида");
    refused(
        "widgets: Tx без вида с /V",
        &widgets.bytes,
        &print,
        "annots.own_view",
        &[noap],
    );
    let input = one("Square", "/F 20", "/Rotate 90", "1.7");
    refused(
        "NoRotate на повёрнутой",
        &input.bytes,
        &print,
        "annots.unsupported",
        &[input.annots[0].id],
    );
    for version in ["1.7", "2.0"] {
        let input = one("Square", "/F 4 /BM /Multiply", "", version);
        refused(
            &format!("/BM аннотации, PDF {version}"),
            &input.bytes,
            &print,
            "annots.unsupported",
            &[input.annots[0].id],
        );
    }
    let input = one("Square", "/F 4 /CA 0.5", "", "2.0");
    refused(
        "/CA 0.5 в PDF 2.0",
        &input.bytes,
        &print,
        "annots.unsupported",
        &[input.annots[0].id],
    );
    let zero = inputs::zero();
    refused(
        "zero: /Rect нулевой ширины",
        &zero.bytes,
        &print,
        "annots.zero_rect",
        &[zero.by_view(12)],
    );
    // Экран: `Link` без `/AP`, `/F` и `/Border` — рендер её при печати не исполняет.
    let mut d = Doc::new();
    let link = d.annot(
        String::from(
            "<< /Type /Annot /Subtype /Link /Rect [40 50 60 70] /A << /S /URI /URI (http://e.x) >> >>",
        ),
        "Link",
        None,
        true,
    );
    refused(
        "экран: Link без /AP, /F, /Border",
        &d.build("").bytes,
        &gs(Purpose::View),
        "annots.own_view",
        &[link],
    );
    // `BDC` без `EMC` на странице — план изоляции отказывает.
    let mut d = Doc::with_content(b"/OC /x BDC 0 g 0 190 200 2 re f\n");
    let ap = d.ap(1, "");
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [40 50 60 70] /F 4 /AP << /N {ap} 0 R >> >>"
        ),
        "Square",
        Some(1),
        true,
    );
    let message = refused(
        "BDC без EMC",
        &d.build("").bytes,
        &print,
        "annots.isolate",
        &[],
    );
    assert!(message.contains("page 1"), "{message}");
}

/// Вид с `/BBox` нулевой ширины (`zero` только с видом 13) — `stamped_empty`, не отказ.
#[test]
fn flat_bbox_is_stamped_empty() {
    let input = inputs::zero_without(&[12]);
    let (doc, result) = run(&input.bytes, &gs(Purpose::Print));
    let report = result.expect("операция");
    assert_eq!(
        report.stamped_empty.values().sum::<usize>(),
        1,
        "{report:?}"
    );
    assert_eq!(report.stamped.values().sum::<usize>(), 0, "{report:?}");
    assert!(report.pages.is_empty(), "содержимое не менялось");
    assert!(!changed(&doc).is_empty());
}

/// Т5: вид поля берёт шрифт только из `/AcroForm /DR` — впечатан, `annots.dr` с числом.
#[test]
fn dr_only_view_warns() {
    let input = inputs::widgets_with(false);
    let (_, result) = run(&input.bytes, &gs(Purpose::Print));
    let report = result.expect("операция");
    let dr: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.code == "annots.dr")
        .collect();
    assert_eq!(dr.len(), 1, "{report:?}");
    assert!(dr[0].text.ends_with(": 1"), "{}", dr[0].text);
    // Без `/DR` того же имени — предупреждения нет.
    let (_, result) = run(&inputs::flags_with(false).bytes, &gs(Purpose::Print));
    let report = result.expect("операция");
    assert!(report.warnings.iter().all(|w| w.code != "annots.dr"));
}

/// Поле со своим видом `Empty`: свой `/FT /Tx`, без `/AP`, `/Parent` и `/V`, `/MK` без
/// `/BG` и `/BC`; шрифт `/DA` — `font`.
fn empty_widget(d: &mut Doc, rect: &str, font: &str) -> u32 {
    let n = d.annot(
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (e{}) /F 4 /Rect {rect} /MK << >> \
             /DA (/{font} 10 Tf 0 g) >>",
            d.objs.len() + 1
        ),
        "Widget",
        None,
        true,
    );
    d.fields.push(n);
    n
}

/// Страница с `pdf.gs_repair` содержимого (`Do` отсутствующего ресурса) и `/DR` со
/// шрифтом `/Helv`.
fn repair_page() -> Doc {
    let mut d = Doc::with_content(b"0 g 0 190 200 2 re f /Missing Do\n");
    d.cat_extra = String::new();
    d
}

/// Места заметок `pdf.gs_repair` прогона страницы 1 (`annotations: true`, как у операции).
fn repairs(bytes: &[u8]) -> Vec<(Option<u32>, String)> {
    let doc = open(bytes);
    let page = doc.page(1).expect("страница").expect("читается");
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    let outcome = interpreter.census(&page, &mut NoSink).expect("прогон");
    outcome
        .repairs
        .iter()
        .map(|note| (note.object.map(|id| id.num), note.text.clone()))
        .collect()
}

fn build_dr(mut d: Doc) -> Vec<u8> {
    let font = d.add(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    d.build(&format!("/DR << /Font << /Helv {font} 0 R >> >>"))
        .bytes
}

/// «Место `GsRepair`» (Т6): починка содержимого страницы — не повод отказать виду
/// `Empty`; починка своего вида с местом виджета и сводная запись страницы — отказ.
#[test]
fn gs_repair_by_place() {
    let print = gs(Purpose::Print);
    // Шрифт `/DA` находится, починка — только содержимого страницы.
    let mut d = repair_page();
    let widget = empty_widget(&mut d, "[40 50 100 70]", "Helv");
    let bytes = build_dr(d);
    let notes = repairs(&bytes);
    assert!(!notes.is_empty(), "контроль: содержимое даёт pdf.gs_repair");
    assert!(
        notes.iter().all(|(place, _)| *place != Some(widget)),
        "{notes:?}"
    );
    let (_, result) = run(&bytes, &print);
    let report = result.expect("починка содержимого не отказ");
    assert_eq!(
        report.stamped_empty.values().sum::<usize>(),
        1,
        "{report:?}"
    );
    // Шрифт `/DA` не найден — починка своего вида с местом виджета.
    let mut d = repair_page();
    let widget = empty_widget(&mut d, "[40 50 100 70]", "Nope");
    let bytes = build_dr(d);
    assert!(
        repairs(&bytes)
            .iter()
            .any(|(place, _)| *place == Some(widget)),
        "контроль: починка с местом виджета"
    );
    refused(
        "font of /DA not found",
        &bytes,
        &print,
        "annots.own_view",
        &[widget],
    );
    // 18 виджетов с ненайденным шрифтом — сводная запись; виджет `Empty` — в перечне.
    let mut d = repair_page();
    for i in 0..18 {
        empty_widget(&mut d, &inputs::rect(i), "Nope");
    }
    let widget = empty_widget(&mut d, "[10 150 60 170]", "Helv");
    let bytes = build_dr(d);
    let notes = repairs(&bytes);
    assert!(
        notes
            .iter()
            .any(|(place, text)| place.is_none() || text.contains("more such cases")),
        "контроль: сводная запись: {notes:?}"
    );
    assert!(
        notes.iter().all(|(place, _)| *place != Some(widget)),
        "{notes:?}"
    );
    refused(
        "18 починок и виджет Empty",
        &bytes,
        &print,
        "annots.own_view",
        &[widget],
    );
}

/// Две страницы с одним видом и незакрытым `q`: приставка и хвост — общие объекты.
fn two_pages() -> (Vec<u8>, u32) {
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> \
          /Contents 5 0 R /Annots [7 0 R] >>"
            .to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> \
          /Contents 5 0 R /Annots [8 0 R] >>"
            .to_vec(),
        stream("", b"q 2 0 0 2 0 0 cm 0 g 0 90 100 1 re f\n"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
            b"0.25 0.5 0.75 rg 2 2 16 16 re f",
        ),
        b"<< /Type /Annot /Subtype /Square /Rect [40 50 60 70] /F 4 /AP << /N 6 0 R >> >>".to_vec(),
        b"<< /Type /Annot /Subtype /Stamp /Rect [80 50 100 70] /F 4 /AP << /N 6 0 R >> >>".to_vec(),
    ];
    (inputs::pdf(&objs, "1.7"), 6)
}

fn contents(doc: &Document, page: u32) -> Vec<Object> {
    match doc.get(ObjId::new(page, 0)).unwrap().unwrap().body.clone() {
        Body::Object(Object::Dict(dict)) => match dict.get(b"Contents") {
            Some(Object::Array(parts)) => parts.to_vec(),
            other => panic!("/Contents: {other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// «Строение»: приставка и хвост — общие объекты страниц; поток вида — прежний объект;
/// `Store::changed` ⊆ {страницы} ∪ новые части.
#[test]
fn structure_of_stamped_output() {
    let (bytes, view) = two_pages();
    let (doc, result) = run(&bytes, &gs(Purpose::Print));
    let report = result.expect("операция");
    assert_eq!(report.pages, vec![1, 2]);
    let (one, two) = (contents(&doc, 3), contents(&doc, 4));
    assert_eq!(one.len(), two.len(), "{one:?} {two:?}");
    let original = Object::Ref(ObjId::new(5, 0));
    let at = one
        .iter()
        .position(|part| *part == original)
        .expect("прежняя часть");
    assert_eq!(two.iter().position(|part| *part == original), Some(at));
    // Все части, кроме последней (впечатывание страницы), — общие.
    let last = one.len() - 1;
    assert!(last > at, "часть впечатывания после прежнего содержимого");
    assert_eq!(
        one[..last],
        two[..last],
        "приставка и хвост — общие объекты"
    );
    assert_ne!(one[last], two[last], "части впечатывания — свои");
    let fresh: BTreeSet<u32> = changed(&doc).into_iter().filter(|n| *n > 8).collect();
    let old: BTreeSet<u32> = changed(&doc).into_iter().filter(|n| *n <= 8).collect();
    assert_eq!(
        old,
        BTreeSet::from([3, 4]),
        "из прежних меняются только страницы"
    );
    assert!(!fresh.is_empty());
    assert!(
        !changed(&doc).contains(&view),
        "поток вида — прежний объект"
    );
    // Вид — по ссылке на прежний объект в `/XObject` страницы.
    for page in [3, 4] {
        let Body::Object(Object::Dict(dict)) =
            doc.get(ObjId::new(page, 0)).unwrap().unwrap().body.clone()
        else {
            panic!("страница");
        };
        let Some(Object::Dict(resources)) = dict.get(b"Resources") else {
            panic!("/Resources");
        };
        let Some(Object::Dict(xobjects)) = resources.get(b"XObject") else {
            panic!("/XObject");
        };
        assert!(
            xobjects
                .iter()
                .any(|(_, value)| *value == Object::Ref(ObjId::new(view, 0))),
            "{xobjects:?}"
        );
    }
}

/// Неразборчивая `options.modified` (API, Т14): разбор — в `touch_contents` внутри
/// `commit` (отклонение посадки 2: в `prepare` разбора нет), у `apply` транзакция
/// откатывается — ошибка `Argument`, документ прежний. Та же операция с разборчивой
/// датой впечатывает.
#[test]
fn unreadable_modified_leaves_document_unchanged() {
    let input = one("Square", "/F 4", "", "1.7");
    let plan = gs(Purpose::Print);
    let with = |date: &[u8]| {
        let mut doc = open(&input.bytes);
        let options = EditOptions {
            modified: Some(date.to_vec()),
        };
        let result = annots::apply(&mut doc, &plan, &options);
        (doc, result)
    };
    let (doc, result) = with(b"D:20261205120000Z");
    assert_eq!(result.expect("разборчивая дата").pages, vec![1]);
    assert!(!changed(&doc).is_empty());
    let (doc, result) = with(b"not a date");
    let error = result.expect_err("неразборчивая дата");
    assert_eq!(error.kind, ErrorKind::Argument, "{error:?}");
    assert!(changed(&doc).is_empty(), "документ менялся");
}

/// Одна страница со `Square` (вид — объект 5): `catalog`, `page` — ключи каталога и
/// страницы; 7 — поток, 8 — `null`, 9 — словарь; `info` — трейлерный `/Info`.
fn piece(catalog: &str, page: &str, info: &str) -> Vec<u8> {
    let objs = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> \
             /Contents 4 0 R /Annots [6 0 R] {page} >>"
        )
        .into_bytes(),
        stream("", b"0 g 0 90 100 1 re f\n"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
            b"0.25 0.5 0.75 rg 2 2 16 16 re f",
        ),
        b"<< /Type /Annot /Subtype /Square /Rect [40 50 60 70] /F 4 /AP << /N 5 0 R >> >>".to_vec(),
        stream("", b"x"),
        b"null".to_vec(),
        b"<< /Producer (p) >>".to_vec(),
    ];
    let bytes = inputs::pdf(&objs, "1.7");
    if info.is_empty() {
        return bytes;
    }
    // Трейлер — после таблицы ссылок: смещения объектов прежние.
    let at = bytes
        .windows(11)
        .rposition(|w| w == b"/Root 1 0 R")
        .expect("трейлер");
    let mut out = bytes[..at + 11].to_vec();
    out.extend_from_slice(format!(" /Info {info}").as_bytes());
    out.extend_from_slice(&bytes[at + 11..]);
    out
}

/// Т14, ревью диффа П2 (Д2): на чём откажет `touch_contents`, отказывает уже `prepare` —
/// `Malformed annots.piece_info`; `apply` — та же ошибка, документ прежний. Годный
/// `/PieceInfo` и `/Info` — впечатывание идёт. Трейлерный `/Info` не ссылкой, ссылкой
/// на отсутствующий или на `null` отвергает уже `Document::open` (замер этого теста).
#[test]
fn touch_contents_refusals_come_from_prepare() {
    let plan = gs(Purpose::Print);
    let cases = [
        ("/PieceInfo страницы — число", piece("", "/PieceInfo 7", "")),
        (
            "/PieceInfo страницы — поток",
            piece("", "/PieceInfo 7 0 R", ""),
        ),
        (
            "/PieceInfo каталога — поток",
            piece("/PieceInfo 7 0 R", "", ""),
        ),
    ];
    for (name, bytes) in &cases {
        let doc = open(bytes);
        let error = annots::prepare(&doc, &plan, &EditOptions::default())
            .err()
            .unwrap_or_else(|| panic!("{name}: prepare без отказа"));
        assert_eq!(error.kind, ErrorKind::Malformed, "{name}: {error:?}");
        assert!(
            error.message.starts_with("annots.piece_info"),
            "{name}: {}",
            error.message
        );
        let (doc, result) = run(bytes, &plan);
        assert_eq!(result.expect_err(name).kind, ErrorKind::Malformed, "{name}");
        assert!(changed(&doc).is_empty(), "{name}: документ менялся");
    }
    for (name, bytes) in [
        (
            "/Info — словарь",
            piece("/PieceInfo << >>", "/PieceInfo 8 0 R", "9 0 R"),
        ),
        (
            "/PieceInfo — на null",
            piece("/PieceInfo 8 0 R", "/PieceInfo null", ""),
        ),
    ] {
        let (_, result) = run(&bytes, &plan);
        assert_eq!(result.expect(name).pages, vec![1], "{name}");
    }
}

/// Т7, Т8, Т10, ревью диффа П2 (Д8): вид без `/Subtype` правится на месте (номер прежний,
/// `/Subtype /Form`, `/Type` прежний), вид без одного `/Type` не правится; `Redact` —
/// `annots.redact`; `TrapNet` оставлена на странице с впечатыванием — `annots.trapnet_stale`.
#[test]
fn subtype_redact_trapnet() {
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> \
          /Contents 4 0 R /Annots [8 0 R 9 0 R 10 0 R 11 0 R] >>"
            .to_vec(),
        stream("", b"0 g 0 90 100 1 re f\n"),
        stream(
            "/Type /XObject /BBox [0 0 20 20] /Resources << >>",
            b"0 0 1 rg 2 2 16 16 re f",
        ),
        stream(
            "/Subtype /Form /BBox [0 0 20 20] /Resources << >>",
            b"1 0 0 rg 2 2 16 16 re f",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
            b"0 g 2 2 16 16 re f",
        ),
        b"<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 /AP << /N 5 0 R >> >>".to_vec(),
        b"<< /Type /Annot /Subtype /Stamp /Rect [40 10 60 30] /F 4 /AP << /N 6 0 R >> >>".to_vec(),
        b"<< /Type /Annot /Subtype /Redact /Rect [70 10 90 30] /F 4 /AP << /N 7 0 R >> >>".to_vec(),
        b"<< /Type /Annot /Subtype /TrapNet /Rect [0 0 200 200] /F 4 /LastModified (D:2026) \
          /Version [] /AnnotStates [] >>"
            .to_vec(),
    ];
    let bytes = inputs::pdf(&objs, "1.7");
    let plan = Annotations {
        keep: Types::Only([Name::new("TrapNet")].into_iter().collect()),
        stamp: Types::All,
        purpose: Purpose::Print,
    };
    let (doc, result) = run(&bytes, &plan);
    let report = result.expect("операция");
    assert_eq!(report.pages, vec![1]);
    assert_eq!(report.stamped.values().sum::<usize>(), 3, "{report:?}");
    let codes: BTreeSet<&str> = report.warnings.iter().map(|w| w.code).collect();
    for code in [
        "annots.appearance_subtype",
        "annots.redact",
        "annots.trapnet_stale",
    ] {
        assert!(codes.contains(code), "{code}: {codes:?}");
    }
    let view = |n: u32| match doc.get(ObjId::new(n, 0)).unwrap().unwrap().body.clone() {
        Body::Stream(stream) => stream.dict,
        other => panic!("{other:?}"),
    };
    assert!(
        changed(&doc).contains(&5),
        "вид без /Subtype правится на месте"
    );
    let dict = view(5);
    assert_eq!(dict.get(b"Subtype"), Some(&Object::Name(Name::new("Form"))));
    assert_eq!(dict.get(b"Type"), Some(&Object::Name(Name::new("XObject"))));
    assert!(
        !changed(&doc).contains(&6),
        "вид без одного /Type не правится"
    );
    assert!(view(6).get(b"Type").is_none());
    assert!(!changed(&doc).contains(&7));
}

/// Страница: две крошечные `Square` по углам (объемлющий прямоугольник — 10⁴ × 10⁴) и
/// `strips` пар тонких полос по всей ширине в одной полосе высоты: `Square`, затем
/// `Stamp` выше неё; `/Rect` не пересекаются.
fn strips(strips: u32) -> Vec<u8> {
    let mut d = Doc::new();
    let ap = d.ap(1, "");
    let add = |d: &mut Doc, subtype: &str, rect: String| {
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /{subtype} /Rect [{rect}] /F 4 \
                 /AP << /N {ap} 0 R >> >>"
            ),
            subtype,
            Some(1),
            true,
        );
    };
    add(&mut d, "Square", String::from("0 0 1 1"));
    add(&mut d, "Square", String::from("10000 10000 10001 10001"));
    for i in 0..strips {
        let y = 5000.0 + f64::from(i) * 0.02;
        add(
            &mut d,
            "Square",
            format!("100 {y:.3} 9900 {:.3}", y + 0.005),
        );
        add(
            &mut d,
            "Stamp",
            format!("100 {:.3} 9900 {:.3}", y + 0.01, y + 0.015),
        );
    }
    d.build("").bytes
}

/// Т7, ревью диффа П2 (Р1): `annots.order` в пределе работы страницы — точный (тонкие
/// полосы не пересекаются — предупреждения нет); сверх предела число — оценка сверху по
/// объемлющему прямоугольнику оставленных, и текст это говорит.
#[test]
fn order_estimate_is_marked() {
    let mut plan = gs(Purpose::Print);
    plan.keep = Types::Only(BTreeSet::from([Name::new("Square")]));
    plan.stamp = Types::All;
    let (_, result) = run(&strips(20), &plan);
    let report = result.expect("операция");
    assert!(
        report.warnings.iter().all(|w| w.code != "annots.order"),
        "{:?}",
        report.warnings
    );
    let (_, result) = run(&strips(500), &plan);
    let report = result.expect("операция");
    let order: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.code == "annots.order")
        .collect();
    assert_eq!(order.len(), 1, "{:?}", report.warnings);
    assert!(
        order[0].text.contains("upper estimate"),
        "{}",
        order[0].text
    );
    let n: usize = order[0]
        .text
        .rsplit(": ")
        .next()
        .and_then(|n| n.parse().ok())
        .expect("число");
    assert!((1..=500).contains(&n), "{n}");
}

/// Ревью диффа П2 (Р2): вид обращается к `/pdfe1` (`XObject`) и `/pdfe2` (`Properties`),
/// которых нет в его `/Resources`, — их ищут в ресурсах страницы и до, и после
/// впечатывания; новые имена страницы их не занимают (такие имена уже среди занятых
/// `taken_names`: вид — привязанный кадр).
#[test]
fn missing_view_names_stay_free() {
    let mut d = Doc::new();
    let ap = d.add(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
        b"/pdfe1 Do /OC /pdfe2 BDC EMC 0 0 10 10 re f",
    ));
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Stamp /Rect [40 50 60 70] /F 4 /AP << /N {ap} 0 R >> >>"
        ),
        "Stamp",
        Some(1),
        true,
    );
    let bytes = d.build("").bytes;
    let (doc, result) = run(&bytes, &gs(Purpose::Print));
    let report = result.expect("операция");
    assert_eq!(report.pages, vec![1], "{report:?}");
    let Body::Object(Object::Dict(page)) = doc.get(ObjId::new(3, 0)).unwrap().unwrap().body.clone()
    else {
        panic!("страница");
    };
    let Some(Object::Dict(resources)) = page.get(b"Resources") else {
        panic!("/Resources");
    };
    let Some(Object::Dict(xobjects)) = resources.get(b"XObject") else {
        panic!("/XObject");
    };
    let names: Vec<&[u8]> = xobjects
        .iter()
        .filter(|(_, value)| **value == Object::Ref(ObjId::new(ap, 0)))
        .map(|(name, _)| name.as_bytes())
        .collect();
    assert_eq!(names.len(), 1, "{xobjects:?}");
    assert!(
        names[0] != b"pdfe1" && names[0] != b"pdfe2",
        "{:?}",
        String::from_utf8_lossy(names[0])
    );
}
