//! Посадка П2 (бриф S1-59, «Проверки»): `Annotations::Render`, `unavailable`, слои и
//! структура. (а) при `Render`, «без двойной печати», (б) и нетронутое — `common::flattened`.
mod common;

use common::{changed, flattened, flattened_with, id, obj, open, params, refused, saved};
use ifpdf_cos::testing::stream_object;
use ifpdf_flatten::{AnnotRef, Annotations, Flatten, Report, error};
use ifpdf_model::{Document, Name, Object};

const ALPHA: &str = "<< /Type /ExtGState /ca 0.5 /CA 0.5 >>";
/// Процесс и прозрачный прямоугольник (`/G` — объект 5).
const PAINT: &str = "0.2 0.4 0 0 k 0 0 100 100 re f /G gs 0 0 0.7 0.1 k 5 5 40 40 re f";
const OPAQUE: &str = "0.2 0.4 0 0 k 0 0 100 100 re f";

fn render() -> Flatten {
    let mut flatten = params();
    flatten.annotations = Annotations::Render;
    flatten
}

/// `Render` при заданном разрешении (бриф, «Проверки»: 72 и 150 dpi).
fn render_at(dpi: u32) -> Flatten {
    let mut flatten = render();
    flatten.dpi = dpi;
    flatten
}

/// Одна страница 100×100: каталог 1 (`catalog` — доп. ключи), дерево 2, страница 3
/// (`resources` — доп. ключи `/Resources` рядом с `/ExtGState << /G 5 0 R >>`, `page` — доп.
/// ключи), содержимое 4, `ALPHA` — 5, `rest` — с 6.
fn doc(
    catalog: &str,
    resources: &str,
    page: &str,
    content: &str,
    rest: Vec<Vec<u8>>,
) -> Vec<Vec<u8>> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        obj("<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /ExtGState << /G 5 0 R >> {resources} >> {page} >>"
        )
        .into_bytes(),
        stream_object(content.as_bytes(), ""),
        obj(ALPHA),
    ];
    objects.extend(rest);
    objects
}

/// Непрозрачный вид 20×20.
fn view() -> Vec<u8> {
    stream_object(
        b"0 0 1 0 k 0 0 20 20 re f",
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
    )
}

/// Прозрачный вид 20×20.
fn view_alpha() -> Vec<u8> {
    stream_object(
        b"/H gs 0 0 1 0 k 0 0 20 20 re f",
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
         /Resources << /ExtGState << /H << /ca 0.5 >> >> >>",
    )
}

fn square(rect: &str, rest: &str) -> Vec<u8> {
    format!("<< /Type /Annot /Subtype /Square /Rect [{rect}] {rest} >>").into_bytes()
}

fn at(index: usize, num: Option<u32>) -> AnnotRef {
    AnnotRef {
        page: 0,
        index,
        id: num.map(id),
    }
}

fn annots(doc: &Document, page: usize) -> Option<Object> {
    let page = doc.page(page).expect("стр.").expect("читается");
    page.dict().get(b"Annots").cloned()
}

fn refs(nums: &[u32]) -> Option<Object> {
    Some(Object::Array(
        nums.iter().map(|num| Object::Ref(id(*num))).collect(),
    ))
}

fn codes(report: &Report, code: &str) -> usize {
    report.warnings.iter().filter(|w| w.code == code).count()
}

#[test]
fn printed_annotation_is_rendered_and_dropped() {
    // `/F 4` — впечатана и снята; `/F 0`, `/F 6` и `Link` без вида с рамкой 0 — остаются,
    // словари не тронуты (нейтрализации нет: `flattened` проверяет изменённые объекты).
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R 8 0 R 9 0 R 10 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 4 /AP << /N 7 0 R >>"),
            view(),
            square("50 50 70 70", "/F 0 /AP << /N 7 0 R >>"),
            square("50 10 70 30", "/F 6 /AP << /N 7 0 R >>"),
            obj("<< /Type /Annot /Subtype /Link /Rect [60 60 90 90] /F 4 /Border [0 0 0] >>"),
        ],
    );
    for dpi in [72, 150] {
        let (report, output) = flattened(&objects, &render_at(dpi));
        let page = &report.pages[0];
        assert_eq!(page.rendered_annotations, vec![at(0, Some(6))], "{dpi}");
        assert!(page.rendered_popups.is_empty() && report.dropped_annotations.is_empty());
        assert!(report.neutralized.is_empty());
        assert_eq!(annots(&output, 1), refs(&[8, 9, 10]));
    }
}

#[test]
fn self_drawn_views_are_refused_by_render() {
    // Р4: свой вид gs («R11+») — `flatten.render`, документ прежний.
    let link = obj("<< /Type /Annot /Subtype /Link /Rect [60 60 90 90] /F 4 >>");
    let popup = obj("<< /Type /Annot /Subtype /Popup /Rect [60 60 90 90] /Open true /F 4 >>");
    for annotation in [link, popup] {
        let objects = doc("", "", "/Annots [6 0 R]", PAINT, vec![annotation]);
        assert_eq!(refused(&objects, &render()).code, error::RENDER);
    }
    // Файл 2.0: `/CA` словаря нарисованной аннотации.
    let objects = doc(
        "/Version /2.0",
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 4 /CA 0.5 /AP << /N 7 0 R >>"),
            view(),
        ],
    );
    assert_eq!(refused(&objects, &render()).code, error::RENDER);
}

#[test]
fn closed_popup_goes_with_its_markup() {
    // Разметка `/F 4` и её закрытая всплывающая — обе сняты; недостижимое уходит при
    // записи (файл без структуры и `/IRT`).
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R 8 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 4 /AP << /N 7 0 R >> /Popup 8 0 R"),
            view(),
            obj("<< /Type /Annot /Subtype /Popup /Rect [40 40 90 90] /Parent 6 0 R /Open false >>"),
        ],
    );
    for dpi in [72, 150] {
        let (report, output) = flattened(&objects, &render_at(dpi));
        assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(6))]);
        assert_eq!(report.pages[0].rendered_popups, vec![at(1, Some(8))]);
        assert_eq!(annots(&output, 1), None, "пустой /Annots убран");
        for num in [6, 7, 8] {
            assert!(
                output.get(id(num)).expect("чтение").is_none(),
                "объект {num}, {dpi} dpi"
            );
        }
    }
}

#[test]
fn drawn_popup_of_dropped_markup_is_only_dropped() {
    // Родитель снят П1а (непечатный, вид прозрачен), его нарисованная всплывающая — с ним,
    // только в `dropped_annotations` (Р8).
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R 8 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 0 /AP << /N 9 0 R >> /Popup 8 0 R"),
            view(),
            obj(
                "<< /Type /Annot /Subtype /Popup /Rect [40 40 60 60] /Parent 6 0 R /Open true \
                 /F 4 /AP << /N 7 0 R >> >>",
            ),
            view_alpha(),
        ],
    );
    let (report, output) = flattened(&objects, &render());
    assert_eq!(
        report.dropped_annotations,
        vec![at(0, Some(6)), at(1, Some(8))]
    );
    assert!(report.pages[0].rendered_annotations.is_empty());
    assert!(report.pages[0].rendered_popups.is_empty());
    assert_eq!(annots(&output, 1), None);
}

#[test]
fn drawn_popup_of_kept_markup_is_unlinked() {
    // П4, D5: the painted popup goes into the raster and leaves `/Annots`; its markup
    // (`/F 0`, opaque view) stays and loses `/Popup`; other keys of the parent stay.
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R 8 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 0 /AP << /N 7 0 R >> /Popup 8 0 R"),
            view(),
            obj(
                "<< /Type /Annot /Subtype /Popup /Rect [40 40 60 60] /Parent 6 0 R /Open true \
                 /F 4 /AP << /N 7 0 R >> >>",
            ),
        ],
    );
    let source = open(&objects);
    let (report, output) = flattened_with(&objects, &render(), &[6]);
    assert_eq!(report.pages[0].rendered_annotations, vec![at(1, Some(8))]);
    assert_eq!(annots(&output, 1), refs(&[6]));
    let parent = |doc: &Document| match &doc.get(id(6)).expect("read").expect("6").body {
        ifpdf_model::Body::Object(Object::Dict(dict)) => dict.clone(),
        other => panic!("{other:?}"),
    };
    let mut expected = parent(&source);
    expected.remove(b"Popup");
    assert_eq!(parent(&output), expected);
    assert!(report.fields.is_empty());
}

#[test]
fn popup_of_rendered_markup_is_unlinked_from_other_markup() {
    // П4, D5, D7: two markups share popup 8 by `/Popup`. Markup 6 is painted, so its popup
    // leaves with it (`RenderedPopup`) and goes to `unlink`; markup 9 (`/F 0`, opaque view)
    // stays and loses `/Popup`, its other keys stay.
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R 8 0 R 9 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 4 /AP << /N 7 0 R >> /Popup 8 0 R"),
            view(),
            obj("<< /Type /Annot /Subtype /Popup /Rect [40 40 90 90] /Parent 6 0 R /Open false >>"),
            square("50 50 70 70", "/F 0 /AP << /N 7 0 R >> /Popup 8 0 R"),
        ],
    );
    let source = open(&objects);
    let (report, output) = flattened_with(&objects, &render(), &[9]);
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(6))]);
    assert_eq!(report.pages[0].rendered_popups, vec![at(1, Some(8))]);
    assert_eq!(annots(&output, 1), refs(&[9]));
    let markup = |doc: &Document| match &doc.get(id(9)).expect("read").expect("9").body {
        ifpdf_model::Body::Object(Object::Dict(dict)) => dict.clone(),
        other => panic!("{other:?}"),
    };
    let mut expected = markup(&source);
    expected.remove(b"Popup");
    assert_eq!(markup(&output), expected);
    assert!(report.fields.is_empty());
}

#[test]
fn annotation_in_hidden_layer_stays() {
    let catalog = "/OCProperties << /OCGs [8 0 R] /D << /OFF [8 0 R] >> >>";
    let ocg = obj("<< /Type /OCG /Name (x) >>");
    let annotation = square("10 10 30 30", "/F 4 /OC 8 0 R /AP << /N 7 0 R >>");
    // Вид непрозрачен: осталась, не тронута, без `flatten.layers`.
    let objects = doc(
        catalog,
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![annotation.clone(), view(), ocg.clone()],
    );
    let (report, output) = flattened(&objects, &render());
    assert!(report.pages[0].rendered_annotations.is_empty());
    assert!(report.neutralized.is_empty());
    assert_eq!(codes(&report, error::LAYERS), 0);
    assert_eq!(annots(&output, 1), refs(&[6]));
    // Вид прозрачен: осталась, вид нейтрализован, `flatten.layers` (П1а).
    let objects = doc(
        catalog,
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![annotation, view_alpha(), ocg],
    );
    let (report, output) = flattened(&objects, &render());
    assert!(
        report
            .neutralized
            .iter()
            .any(|(holder, _)| *holder == id(7))
    );
    assert_eq!(codes(&report, error::LAYERS), 1);
    assert_eq!(annots(&output, 1), refs(&[6]));
}

#[test]
fn direct_annotation_is_dropped_without_number() {
    let objects = doc(
        "",
        "",
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 \
         /AP << /N 6 0 R >> >>]",
        PAINT,
        vec![view()],
    );
    let (report, _) = flattened(&objects, &render());
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, None)]);
}

/// Две страницы с общим косвенным `/Annots` 7: стр. 1 (3) — содержимое 4 `first`, стр. 2
/// (6) — содержимое 9 `OPAQUE`; в массиве — косвенная 8 и прямой словарь `direct`; вид — 10.
fn shared(first: &str, direct: &str) -> Vec<Vec<u8>> {
    vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 6 0 R] >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /ExtGState << /G 5 0 R >> >> /Annots 7 0 R >>",
        ),
        stream_object(first.as_bytes(), ""),
        obj(ALPHA),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 9 0 R \
             /Annots 7 0 R >>",
        ),
        format!("[8 0 R << /Type /Annot /Subtype /Square /Rect [60 60 80 80] {direct} >>]")
            .into_bytes(),
        square("10 10 30 30", "/F 4 /AP << /N 10 0 R >>"),
        stream_object(OPAQUE.as_bytes(), ""),
        view(),
    ]
}

#[test]
fn shared_annots_array_of_other_page_is_untouched() {
    // Общий косвенный `/Annots` сводимой и несводимой страниц: сводимая получает свой
    // массив, массив несводимой — байт в байт (`flattened`: объект 7 не изменён).
    let objects = shared(PAINT, "/F 4 /AP << /N 10 0 R >>");
    let (report, output) = flattened(&objects, &render());
    assert_eq!(
        report.pages[0].rendered_annotations,
        vec![at(0, Some(8)), at(1, None)]
    );
    assert_eq!(annots(&output, 1), None);
    assert_eq!(annots(&output, 2), Some(Object::Ref(id(7))));
}

#[test]
fn shared_annots_array_kept_by_other_page_is_edited_in_place() {
    // Р9: ветка `kept` в `move_to_pages` — прямой словарь с `/CA` снят со сводимой
    // страницы и остался на несводимой: его правка — в самом массиве 7, его держит стр. 2.
    let objects = shared(PAINT, "/F 4 /CA 0.5 /AP << /N 10 0 R >>");
    let mut doc = open(&objects);
    let report = ifpdf_flatten::flatten(&mut doc, &render(), &common::limits()).expect("сведение");
    assert!(report.neutralized.contains(&(id(7), Name::new("CA"))));
    assert!(changed(&doc).contains(&id(7)));
    let output = saved(&doc);
    assert_eq!(annots(&output, 2), Some(Object::Ref(id(7))));
    assert_eq!(common::residual(&output), Vec::<String>::new());
}

#[test]
fn shared_annots_array_with_direct_dict_has_own_text() {
    // Р9: один массив `/Annots` у двух несводимых страниц с прямым словарём — свой текст.
    let objects = shared(OPAQUE, "/F 4 /CA 0.5 /AP << /N 10 0 R >>");
    let error = refused(&objects, &params());
    assert_eq!(error.code, error::NOT_READY);
    assert!(
        error.text.contains("one /Annots array on two pages"),
        "{error}"
    );
}

/// Widget `name` (`/F flags`, view 7 on one page, `view` on two) with extra keys `rest`.
fn widget(name: &str, flags: u32, view: u32, rest: &str) -> Vec<u8> {
    format!(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T ({name}) /Rect [10 10 30 30] /F {flags} \
         /AP << /N {view} 0 R >> {rest} >>"
    )
    .into_bytes()
}

/// Value of `key` of the catalog.
fn catalog_key(doc: &Document, key: &str) -> Option<Object> {
    doc.catalog().get(key.as_bytes()).cloned()
}

/// Value of `key` of dictionary object `num`.
fn key_of(doc: &Document, num: u32, key: &str) -> Option<Object> {
    match &doc.get(id(num)).expect("read").expect("object").body {
        ifpdf_model::Body::Object(Object::Dict(dict)) => dict.get(key.as_bytes()).cloned(),
        other => panic!("object {num}: {other:?}"),
    }
}

#[test]
fn drawn_widget_leaves_with_its_field() {
    // П4, D7: painted widgets go into the raster and leave `/Annots` and the field tree;
    // `/Fields` is emptied, so `/AcroForm` leaves the catalog (gs, `measurements.md` §3,
    // case `widget`).
    let objects = doc(
        "/AcroForm << /Fields [6 0 R 8 0 R] >>",
        "",
        "/Annots [6 0 R 8 0 R]",
        PAINT,
        vec![widget("a", 4, 7, ""), view(), widget("b", 4, 7, "")],
    );
    let (report, output) = flattened_with(&objects, &render(), &[1]);
    assert_eq!(
        report.pages[0].rendered_annotations,
        vec![at(0, Some(6)), at(1, Some(8))]
    );
    assert_eq!(annots(&output, 1), None);
    assert_eq!(catalog_key(&output, "AcroForm"), None);
    assert_eq!(report.fields, vec![id(6), id(8)]);
    assert!(report.acroform_removed);
    assert_eq!(codes(&report, error::FORM), 1);
    assert_eq!(codes(&report, error::NEED_APPEARANCES), 0);
    // A widget not painted (`/F 0`) stays, and so does its field.
    let objects = doc(
        "/AcroForm << /Fields [6 0 R] >>",
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![widget("a", 0, 7, ""), view()],
    );
    let (report, output) = flattened(&objects, &render());
    assert_eq!(annots(&output, 1), refs(&[6]));
    assert_eq!(
        catalog_key(&output, "AcroForm"),
        catalog_key(&open(&objects), "AcroForm")
    );
    assert!(report.fields.is_empty());
    assert_eq!(codes(&report, error::FORM), 0);
}

/// Two pages 100×100: catalog 1 (`catalog` — extra keys), tree 2; page 3 (`/Annots
/// first`, content 4 `PAINT`, `/G` 5 transparent: flattened); page 6 (`/Annots second`,
/// content 7 `OPAQUE`: not flattened unless `swap`); view 8; `rest` from 9.
fn two(catalog: &str, first: &str, second: &str, swap: bool, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let (one, other) = if swap {
        (OPAQUE, PAINT)
    } else {
        (PAINT, OPAQUE)
    };
    let page = |annots: &str, content: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {content} 0 R \
             /Resources << /ExtGState << /G 5 0 R >> >> /Annots {annots} >>"
        )
        .into_bytes()
    };
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 6 0 R] >>"),
        page(first, 4),
        stream_object(one.as_bytes(), ""),
        obj(ALPHA),
        page(second, 7),
        stream_object(other.as_bytes(), ""),
        view(),
    ];
    objects.extend(rest);
    objects
}

#[test]
fn field_of_page_not_flattened_stays() {
    // Field `a` (9) on the flattened page leaves `/Fields`, field `b` (10) of page 2 stays
    // with `/AcroForm`.
    let objects = two(
        "/AcroForm << /Fields [9 0 R 10 0 R] /DA (/Helv 0 Tf 0 g) >>",
        "[9 0 R]",
        "[10 0 R]",
        false,
        vec![widget("a", 4, 8, ""), widget("b", 4, 8, "")],
    );
    let (report, output) = flattened_with(&objects, &render(), &[1]);
    assert_eq!(report.pages.len(), 1);
    assert_eq!(report.fields, vec![id(9)]);
    assert!(!report.acroform_removed);
    assert_eq!(annots(&output, 1), None);
    assert_eq!(annots(&output, 2), refs(&[10]));
    let form = catalog_key(&output, "AcroForm").expect("/AcroForm stays");
    let form = form.as_dict().expect("dict");
    assert_eq!(form.get(b"Fields"), refs(&[10]).as_ref());
    assert_eq!(
        form.get(b"DA"),
        Some(&Object::Str(b"/Helv 0 Tf 0 g".to_vec()))
    );
    assert_eq!(codes(&report, error::FORM), 1);
}

#[test]
fn terminal_field_keeps_its_widget_on_other_page() {
    // Field 9 `/Kids [10 11]`: widget 10 on the flattened page leaves, widget 11 of page 2
    // stays with the field.
    let objects = two(
        "/AcroForm << /Fields [9 0 R] >>",
        "[10 0 R]",
        "[11 0 R]",
        false,
        vec![
            obj("<< /FT /Tx /T (t) /Kids [10 0 R 11 0 R] >>"),
            widget("k1", 4, 8, "/Parent 9 0 R"),
            widget("k2", 4, 8, "/Parent 9 0 R"),
        ],
    );
    let (report, output) = flattened_with(&objects, &render(), &[9]);
    assert_eq!(report.fields, vec![id(10)]);
    assert!(!report.acroform_removed);
    assert_eq!(key_of(&output, 9, "Kids"), refs(&[11]));
    assert_eq!(annots(&output, 2), refs(&[11]));
    assert_eq!(
        catalog_key(&output, "AcroForm"),
        catalog_key(&open(&objects), "AcroForm")
    );
}

#[test]
fn need_appearances_with_painted_widget_is_reported() {
    let objects = doc(
        "/AcroForm << /Fields [6 0 R] /NeedAppearances true >>",
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![widget("a", 4, 7, ""), view()],
    );
    let (report, _) = flattened_with(&objects, &render(), &[1]);
    assert_eq!(codes(&report, error::NEED_APPEARANCES), 1);
    let warning = report
        .warnings
        .iter()
        .find(|w| w.code == error::NEED_APPEARANCES)
        .expect("warning");
    assert_eq!(warning.page, None);
}

#[test]
fn widget_with_kids_is_not_ready() {
    // Widget 9 of page 2 (flattened) is also a parent (`/Kids [10]`): `annots.widget_kids`
    // of `unlink` — `flatten.not_ready` on page 2 (from 0: 1), object 9; document unchanged.
    let objects = two(
        "/AcroForm << /Fields [9 0 R] >>",
        "[]",
        "[9 0 R]",
        true,
        vec![
            widget("p", 4, 8, "/Kids [10 0 R]"),
            obj("<< /Type /Annot /Subtype /Widget /Parent 9 0 R /Rect [0 0 1 1] >>"),
        ],
    );
    let error = refused(&objects, &render());
    assert_eq!(error.code, error::NOT_READY, "{error}");
    assert_eq!(error.object, Some(id(9)));
    assert_eq!(error.pages.first().map(|(page, _)| *page), Some(1));
    assert!(error.text.starts_with("annots.widget_kids: "), "{error}");
}

#[test]
fn keep_leaves_painted_widget_and_field() {
    // `Keep`: an opaque painted widget of a flattened page stays, its field too.
    let objects = doc(
        "/AcroForm << /Fields [6 0 R] >>",
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![widget("a", 4, 7, ""), view()],
    );
    let (report, output) = flattened(&objects, &params());
    assert_eq!(annots(&output, 1), refs(&[6]));
    assert_eq!(
        catalog_key(&output, "AcroForm"),
        catalog_key(&open(&objects), "AcroForm")
    );
    assert!(report.fields.is_empty());
    assert!(!report.acroform_removed);
    assert_eq!(codes(&report, error::FORM), 0);
}

#[test]
fn forced_page_drops_printed_annotation() {
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R]",
        OPAQUE,
        vec![square("10 10 30 30", "/F 4 /AP << /N 7 0 R >>"), view()],
    );
    let mut flatten = render();
    flatten.force = vec![0];
    let (report, _) = flattened(&objects, &flatten);
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(6))]);
}

/// Separation `name` с запасным DeviceCMYK.
fn separation(name: &str) -> String {
    format!(
        "[/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [0 0.6 1 0] /N 1 >>]"
    )
}

#[test]
fn spot_only_in_annotation_view_is_a_channel() {
    // Перепись — с аннотациями (Р1): плашка вида — канал DeviceN; ёмкости нет —
    // `flatten.spots` до рендера.
    let spot_view = stream_object(
        b"/S cs 1 scn 0 0 20 20 re f",
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << /ColorSpace << /S {} \
             >> >>",
            separation("Spot")
        ),
    );
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![square("10 10 30 30", "/F 4 /AP << /N 7 0 R >>"), spot_view],
    );
    let (report, _) = flattened(&objects, &render());
    assert_eq!(report.pages[0].spots, vec![Name::new("Spot")]);
    let mut flatten = render();
    flatten.max_channels = 4;
    assert_eq!(refused(&objects, &flatten).code, error::SPOTS);
    // Отказ — переписью до рендера: рендер отказал бы своим кодом на `Link` без вида
    // (Р4), перепись без аннотаций пропустила бы плашку.
    let mut objects = objects;
    objects[2] = String::from_utf8(objects[2].clone())
        .expect("utf-8")
        .replace("/Annots [6 0 R]", "/Annots [6 0 R 8 0 R]")
        .into_bytes();
    objects.push(obj(
        "<< /Type /Annot /Subtype /Link /Rect [60 60 90 90] /F 4 >>",
    ));
    assert_eq!(refused(&objects, &flatten).code, error::SPOTS);
}

#[test]
fn unavailable_spots_go_through_alternate() {
    // [S] при плашках S и T: каналы CMYK и T, (а) — против исходника с [S]; краска списка,
    // которой нет на странице (U), в отчёт не попадает; несводимая стр. 2 с S — байт в
    // байт (`flattened`).
    let colors = format!(
        "/ColorSpace << /S {} /T {} >>",
        separation("S"),
        separation("T")
    );
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 6 0 R] >>"),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /ExtGState << /G 5 0 R >> {colors} >> >>"
        )
        .into_bytes(),
        stream_object(
            b"/S cs 1 scn 0 0 50 50 re f /G gs /T cs 1 scn 30 30 50 50 re f",
            "",
        ),
        obj(ALPHA),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 7 0 R \
             /Resources << {colors} >> >>"
        )
        .into_bytes(),
        stream_object(b"/S cs 1 scn 0 0 50 50 re f", ""),
    ];
    let mut flatten = params();
    flatten.unavailable = vec![Name::new("U"), Name::new("S"), Name::new("S")];
    let (report, _) = flattened(&objects, &flatten);
    assert_eq!(report.pages.len(), 1);
    assert_eq!(report.pages[0].spots, vec![Name::new("T")]);
    assert_eq!(report.pages[0].unavailable, vec![Name::new("S")]);
}

#[test]
fn unavailable_spots_are_not_counted() {
    // 5 плашек, 2 в списке, `max_channels` 7 — DeviceN из 7 каналов; без списка —
    // `flatten.spots`.
    let names = ["A", "B", "C", "D", "E"];
    let colors: String = names
        .iter()
        .map(|name| format!("/{name} {} ", separation(name)))
        .collect();
    let content: String = names
        .iter()
        .enumerate()
        .map(|(i, name)| format!("/{name} cs 1 scn {} 0 10 100 re f ", i * 10))
        .collect();
    let objects = doc(
        "",
        &format!("/ColorSpace << {colors} >>"),
        "",
        &format!("{content} /G gs 0 0 0 1 k 60 60 20 20 re f"),
        Vec::new(),
    );
    let mut flatten = params();
    flatten.max_channels = 7;
    assert_eq!(refused(&objects, &flatten).code, error::SPOTS);
    flatten.unavailable = vec![Name::new("B"), Name::new("D")];
    let (report, _) = flattened(&objects, &flatten);
    assert_eq!(
        report.pages[0].spots,
        vec![Name::new("A"), Name::new("C"), Name::new("E")]
    );
    assert_eq!(report.pages[0].unavailable.len(), 2);
}

/// Страница со слоями: `/a` выключен, `/b` включён (OCG 6 и 7); `rest` — с 8.
fn layered(content: &str, page: &str, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut objects = vec![
        obj("<< /Type /OCG /Name (a) >>"),
        obj("<< /Type /OCG /Name (b) >>"),
    ];
    objects.extend(rest);
    doc(
        "/OCProperties << /OCGs [6 0 R 7 0 R] /D << /OFF [6 0 R] /ON [7 0 R] >> >>",
        "/Properties << /a 6 0 R /b 7 0 R >>",
        page,
        content,
        objects,
    )
}

#[test]
fn layers_on_flattened_page_are_reported() {
    // Р6: `/OFF` — `flatten.layers`, в растре его нет (по (а)); только `/ON` — тоже; без
    // `/OC` — нет. `/OCProperties` не тронуты (`flattened`: каталог не изменён).
    for (content, expected) in [
        (
            format!("{PAINT} /OC /a BDC 0 0 1 0 k 60 60 20 20 re f EMC"),
            1,
        ),
        (
            format!("{PAINT} /OC /b BDC 0 0 1 0 k 60 60 20 20 re f EMC"),
            1,
        ),
        (PAINT.to_string(), 0),
    ] {
        for dpi in [72, 150] {
            let (report, _) = flattened(&layered(&content, "", Vec::new()), &render_at(dpi));
            assert_eq!(
                codes(&report, error::LAYERS),
                expected,
                "{content}, {dpi} dpi"
            );
        }
    }
    // `Keep`: слой в содержимом — `flatten.layers`; слой только в виде аннотации — нет
    // (вид не в растре), при `Render` — есть.
    let content = format!("{PAINT} /OC /b BDC 0 0 1 0 k 60 60 20 20 re f EMC");
    let (report, _) = flattened(&layered(&content, "", Vec::new()), &params());
    assert_eq!(codes(&report, error::LAYERS), 1);
    let layered_view = stream_object(
        b"/OC /b BDC 0 0 1 0 k 0 0 20 20 re f EMC",
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
         /Resources << /Properties << /b 7 0 R >> >>",
    );
    let objects = layered(
        PAINT,
        "/Annots [8 0 R]",
        vec![
            square("10 10 30 30", "/F 4 /AP << /N 9 0 R >>"),
            layered_view,
        ],
    );
    let (report, _) = flattened(&objects, &params());
    assert_eq!(codes(&report, error::LAYERS), 0, "Keep");
    let (report, _) = flattened(&objects, &render());
    assert_eq!(codes(&report, error::LAYERS), 1, "Render");
    // Нарисованная аннотация с `/OC` словаря на включённый слой: при `Render` — есть
    // (ревью диффа П2, п. 3).
    let objects = layered(
        PAINT,
        "/Annots [8 0 R]",
        vec![
            square("10 10 30 30", "/F 4 /OC 7 0 R /AP << /N 9 0 R >>"),
            view(),
        ],
    );
    let (report, _) = flattened(&objects, &render());
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(8))]);
    assert_eq!(codes(&report, error::LAYERS), 1, "/OC словаря");
}

#[test]
fn hidden_transparency_in_kept_view_is_reported() {
    // Ревью диффа П2, п. 1. `Keep`, сведённая страница: в виде оставленной нарисованной
    // `/F 4` прозрачный кусок скрыт слоем — вид нейтрализован, один `flatten.layers` (П1а).
    // `Render`: аннотация снята, нейтрализации нет, один `flatten.layers` (Р6).
    let hidden_view = stream_object(
        b"/OC /a BDC /H gs 0 0 1 0 k 0 0 20 20 re f EMC",
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
         /Resources << /Properties << /a 6 0 R >> /ExtGState << /H << /ca 0.5 >> >> >>",
    );
    let objects = layered(
        PAINT,
        "/Annots [8 0 R]",
        vec![
            square("10 10 30 30", "/F 4 /AP << /N 9 0 R >>"),
            hidden_view,
        ],
    );
    let (report, output) = flattened(&objects, &params());
    assert!(
        report
            .neutralized
            .iter()
            .any(|(holder, _)| *holder == id(9))
    );
    assert_eq!(codes(&report, error::LAYERS), 1, "Keep");
    assert_eq!(annots(&output, 1), refs(&[8]));
    let (report, output) = flattened(&objects, &render());
    assert!(report.neutralized.is_empty());
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(8))]);
    assert_eq!(codes(&report, error::LAYERS), 1, "Render");
    assert_eq!(annots(&output, 1), None);
}

#[test]
fn structure_on_flattened_page_is_reported() {
    // Р7: тегированная — `flatten.structure`, дерево не тронуто (`flattened`: объекты 6, 7
    // и каталог не изменены), `/StructParents` страницы на месте.
    let objects = doc(
        "/StructTreeRoot 6 0 R /MarkInfo << /Marked true >>",
        "",
        "/StructParents 0",
        &format!("/P << /MCID 0 >> BDC {PAINT} EMC"),
        vec![
            obj("<< /Type /StructTreeRoot /K 7 0 R /ParentTree << /Nums [0 [7 0 R]] >> >>"),
            obj("<< /Type /StructElem /S /P /P 6 0 R /Pg 3 0 R /K 0 >>"),
        ],
    );
    let (report, output) = flattened(&objects, &render());
    assert_eq!(codes(&report, error::STRUCTURE), 1);
    let page = output.page(1).expect("стр.").expect("читается");
    assert_eq!(page.dict().get(b"StructParents"), Some(&Object::Int(0)));
    // Изображение с `/StructParent` на странице без `/StructParents`.
    let image = stream_object(
        &[0, 0, 0, 255],
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /StructParent 0",
    );
    let objects = doc(
        "",
        "/XObject << /Im 6 0 R >>",
        "",
        &format!("{PAINT} q 20 0 0 20 60 60 cm /Im Do Q"),
        vec![image],
    );
    let (report, _) = flattened(&objects, &render());
    assert_eq!(codes(&report, error::STRUCTURE), 1);
    // Нарисованная аннотация с `/StructParent` на странице без `/StructParents`: при `Render`
    // снята — есть, при `Keep` осталась — нет (ревью диффа П2, п. 3).
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 4 /StructParent 0 /AP << /N 7 0 R >>"),
            view(),
        ],
    );
    let (report, _) = flattened(&objects, &render());
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(6))]);
    assert_eq!(codes(&report, error::STRUCTURE), 1, "Render");
    let (report, _) = flattened(&objects, &params());
    assert_eq!(codes(&report, error::STRUCTURE), 0, "Keep");
    // Нетегированная — нет.
    let (report, _) = flattened(&doc("", "", "", PAINT, Vec::new()), &render());
    assert_eq!(codes(&report, error::STRUCTURE), 0);
}

#[test]
fn broken_annots_is_an_error() {
    // Принцип 7: `/Annots` не массив на сводимой странице при `Render` — не паника.
    let objects = doc("", "", "/Annots 6 0 R", PAINT, vec![obj("(not an array)")]);
    let mut doc = open(&objects);
    let result = ifpdf_flatten::flatten(&mut doc, &render(), &common::limits());
    let error = result.expect_err("битый /Annots — ошибка");
    assert!(changed(&doc).is_empty(), "{error}");
}
