//! Аннотации на несводимой странице (бриф S1-59, П1а, шаги 2–3; Т2, Т10, Т15): потоки вида,
//! которые рендер не рисует, судятся по наличию ключей; ненарисованная прозрачная снимается,
//! кроме Widget, Popup и скрытой слоем; оставленные нейтрализуются.
mod common;

use common::{form, id, limits, neutralized, obj, open, single};
use ifpdf_flatten::{AnnotRef, Report, detect, error};
use ifpdf_model::{Body, Document, Object};

fn transparent_form() -> Vec<u8> {
    form(
        "<< /ExtGState << /G 8 0 R >> >>",
        "/G gs 0 0 0 1 k 0 0 40 40 re f",
    )
}

fn opaque_form() -> Vec<u8> {
    form("<< >>", "0 0 0 1 k 0 0 40 40 re f")
}

fn alpha() -> Vec<u8> {
    obj("<< /Type /ExtGState /ca 0.5 >>")
}

fn codes(report: &Report) -> Vec<&'static str> {
    report.warnings.iter().map(|w| w.code).collect()
}

/// `/Annots` первой страницы выхода.
fn annots(doc: &Document) -> Option<Vec<Object>> {
    let page = doc.page(1).expect("страница").expect("страница читается");
    match page.dict().get(b"Annots")? {
        Object::Array(items) => Some(items.clone()),
        Object::Ref(target) => match &doc.get(*target).expect("чтение")?.body {
            Body::Object(Object::Array(items)) => Some(items.clone()),
            _ => None,
        },
        _ => None,
    }
}

fn refs(ids: &[u32]) -> Option<Vec<Object>> {
    Some(ids.iter().map(|num| Object::Ref(id(*num))).collect())
}

fn keys(report: &Report) -> Vec<(u32, String)> {
    report
        .neutralized
        .iter()
        .map(|(holder, key)| {
            (
                holder.num,
                String::from_utf8_lossy(key.as_bytes()).into_owned(),
            )
        })
        .collect()
}

#[test]
fn transparent_down_view_is_neutralized_with_warning() {
    // Q.2: все потоки вида; `/D` рендер не рисует — по наличию (Т10), нейтрализуется.
    let objects = single(
        "",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj("<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 \
                 /AP << /N 6 0 R /D 7 0 R >> >>"),
            opaque_form(),
            transparent_form(),
            alpha(),
        ],
    );
    let detection = detect(&open(&objects), 0, &limits()).expect("обнаружение");
    assert!(!detection.transparent());
    let annotation = &detection.annotations[0];
    assert!(annotation.drawn && !annotation.drawn_transparent);
    assert_eq!(annotation.other_transparent, vec![id(7)]);
    let (report, output) = neutralized(&objects);
    assert_eq!(keys(&report), vec![(8, "ca".to_string())]);
    assert_eq!(codes(&report), vec![error::ANNOTATION_VIEW]);
    assert_eq!(annots(&output), refs(&[5]));
}

#[test]
fn unprinted_transparent_annotation_is_dropped_with_its_popup() {
    // Т10: ненарисованная с прозрачным видом снимается; всплывающая — вместе с ней
    // (`remove_annotation`); прочие остаются.
    let objects = single(
        "",
        "/Annots [5 0 R 9 0 R 10 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /Popup 10 0 R \
                 /AP << /N 6 0 R >> >>",
            ),
            transparent_form(),
            opaque_form(),
            alpha(),
            obj("<< /Type /Annot /Subtype /Square /Rect [60 60 90 90] /F 4 /AP << /N 7 0 R >> >>"),
            obj("<< /Type /Annot /Subtype /Popup /Rect [60 10 90 40] /Parent 5 0 R >>"),
        ],
    );
    let (report, output) = neutralized(&objects);
    assert_eq!(
        report.dropped_annotations,
        vec![
            AnnotRef {
                page: 0,
                index: 0,
                id: Some(id(5))
            },
            AnnotRef {
                page: 0,
                index: 2,
                id: Some(id(10))
            },
        ]
    );
    assert_eq!(
        codes(&report),
        vec![error::ANNOTATION_DROPPED, error::ANNOTATION_DROPPED]
    );
    // Ревью диффа П1а, М3: у всплывающей — свой текст (вид у неё не прозрачен).
    let texts: Vec<&str> = report.warnings.iter().map(|w| w.text.as_str()).collect();
    assert!(texts[0].contains("appearance is transparent"), "{texts:?}");
    assert!(
        texts[1].contains("popup annotation 2")
            && texts[1].contains("markup 0")
            && !texts[1].contains("appearance is transparent"),
        "{texts:?}"
    );
    assert!(report.neutralized.is_empty(), "{:?}", report.neutralized);
    assert_eq!(annots(&output), refs(&[9]));
}

#[test]
fn unprinted_direct_annotation_is_dropped() {
    let objects = single(
        "",
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 \
         /AP << /N 5 0 R >> >> 7 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            form(
                "<< /ExtGState << /G 6 0 R >> >>",
                "/G gs 0 0 0 1 k 0 0 40 40 re f",
            ),
            alpha(),
            obj("<< /Type /Annot /Subtype /Square /Rect [60 60 90 90] /F 4 /AP << /N 8 0 R >> >>"),
            opaque_form(),
        ],
    );
    let (report, output) = neutralized(&objects);
    assert_eq!(
        report.dropped_annotations,
        vec![AnnotRef {
            page: 0,
            index: 0,
            id: None
        }]
    );
    assert_eq!(codes(&report), vec![error::ANNOTATION_DROPPED]);
    assert_eq!(annots(&output), refs(&[7]));
}

#[test]
fn unprinted_widget_and_popup_stay_neutralized() {
    // Т10: Widget (поле `/AcroForm`) и Popup (`/Popup` родителя) не снимаются, их вид
    // нейтрализуется; `/AcroForm /DR` — тоже.
    let objects = single(
        "/AcroForm << /Fields [5 0 R] /DR << /ExtGState << /D 9 0 R >> >> >>",
        "/Annots [5 0 R 7 0 R 10 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj(
                "<< /Type /Annot /Subtype /Widget /FT /Btn /T (f) /Rect [10 10 50 50] /F 0 \
                 /P 3 0 R /AP << /N 6 0 R >> >>",
            ),
            transparent_form(),
            obj(
                "<< /Type /Annot /Subtype /Text /Rect [60 60 80 80] /F 4 /Popup 10 0 R \
                 /AP << /N 11 0 R >> >>",
            ),
            alpha(),
            obj("<< /Type /ExtGState /CA 0.5 >>"),
            obj(
                "<< /Type /Annot /Subtype /Popup /Rect [60 10 90 40] /F 0 /Parent 7 0 R \
                 /AP << /N 6 0 R >> >>",
            ),
            opaque_form(),
        ],
    );
    let (report, output) = neutralized(&objects);
    assert!(report.dropped_annotations.is_empty());
    assert_eq!(
        keys(&report),
        vec![(8, "ca".to_string()), (9, "CA".to_string())]
    );
    assert_eq!(
        codes(&report),
        vec![error::ANNOTATION_VIEW, error::ANNOTATION_VIEW]
    );
    assert_eq!(annots(&output), refs(&[5, 7, 10]));
}

#[test]
fn annotation_hidden_by_layer_stays_neutralized() {
    // Т15: печатная, скрытая выключенным слоем `/OC`, остаётся; вид нейтрализуется.
    let objects = single(
        "/OCProperties << /OCGs [9 0 R] /D << /OFF [9 0 R] >> >>",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /OC 9 0 R \
                 /AP << /N 6 0 R >> >>",
            ),
            transparent_form(),
            obj("<< >>"),
            alpha(),
            obj("<< /Type /OCG /Name (L) >>"),
        ],
    );
    let detection = detect(&open(&objects), 0, &limits()).expect("обнаружение");
    let annotation = &detection.annotations[0];
    assert!(!annotation.drawn && annotation.layer_hidden);
    assert_eq!(annotation.other_transparent, vec![id(6)]);
    let (report, output) = neutralized(&objects);
    assert!(report.dropped_annotations.is_empty());
    assert_eq!(keys(&report), vec![(8, "ca".to_string())]);
    assert_eq!(codes(&report), vec![error::LAYERS]);
    assert_eq!(annots(&output), refs(&[5]));
}

#[test]
fn unused_state_in_kept_view_is_neutralized() {
    let objects = single(
        "",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj("<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /AP << /N 6 0 R >> >>"),
            form(
                "<< /ExtGState << /G 7 0 R >> >>",
                "0 0 0 1 k 0 0 40 40 re f",
            ),
            alpha(),
        ],
    );
    let (report, _) = neutralized(&objects);
    assert_eq!(keys(&report), vec![(7, "ca".to_string())]);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn annotation_without_view_keys_warn() {
    // Т2: ключи словаря аннотации без вида — нейтрализуются с `flatten.annotation_view`.
    // Непечатная: вид без `/AP` рендер ещё не строит (R11+), (а′) иначе не проверить.
    let objects = single(
        "",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![obj(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /CA 0.5 /BM /Multiply >>",
        )],
    );
    let (report, _) = neutralized(&objects);
    assert_eq!(
        keys(&report),
        vec![(5, "BM".to_string()), (5, "CA".to_string())]
    );
    assert_eq!(codes(&report), vec![error::ANNOTATION_VIEW]);
}

#[test]
fn direct_annotation_is_neutralized_in_its_holder() {
    // Прямой словарь в `/Annots` правится в держателе — словаре страницы (API П1а).
    let objects = single(
        "",
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /CA 0.5 \
         /AP << /N 5 0 R >> >>]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![opaque_form()],
    );
    let (report, output) = neutralized(&objects);
    assert_eq!(keys(&report), vec![(3, "CA".to_string())]);
    let Some(items) = annots(&output) else {
        panic!("/Annots");
    };
    let Some(Object::Dict(dict)) = items.first() else {
        panic!("прямой словарь");
    };
    assert_eq!(dict.get(b"CA"), Some(&Object::Int(1)));
}

#[test]
fn direct_annotation_in_rewritten_indirect_annots_is_held_by_page() {
    // Ревью диффа П1а, Ср2: снятие переписывает косвенный `/Annots` прямым массивом в
    // словаре страницы (как `remove_annotation`) — правка прямого словаря аннотации
    // оказывается там, держатель в `neutralized` — страница, а не срезанный массив.
    let objects = single(
        "",
        "/Annots 5 0 R",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj(
                "[<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /CA 0.5 \
                 /AP << /N 6 0 R >> >> 7 0 R]",
            ),
            opaque_form(),
            obj("<< /Type /Annot /Subtype /Square /Rect [60 60 90 90] /F 0 /AP << /N 8 0 R >> >>"),
            form(
                "<< /ExtGState << /G 9 0 R >> >>",
                "/G gs 0 0 0 1 k 0 0 40 40 re f",
            ),
            alpha(),
        ],
    );
    let (report, output) = neutralized(&objects);
    assert_eq!(keys(&report), vec![(3, "CA".to_string())]);
    assert_eq!(
        report.dropped_annotations,
        vec![AnnotRef {
            page: 0,
            index: 1,
            id: Some(id(7))
        }]
    );
    let page = output
        .page(1)
        .expect("страница")
        .expect("страница читается");
    let Some(Object::Array(items)) = page.dict().get(b"Annots") else {
        panic!("прямой /Annots");
    };
    let [Object::Dict(dict)] = items.as_slice() else {
        panic!("одна прямая аннотация: {items:?}");
    };
    assert_eq!(dict.get(b"CA"), Some(&Object::Int(1)));
    assert!(
        output.get(id(5)).expect("чтение").is_none(),
        "массив срезан"
    );
}
