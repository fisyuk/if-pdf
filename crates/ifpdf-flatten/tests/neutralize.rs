//! Нейтрализация остаточных ключей (бриф S1-59, П1а, шаг 3; Т2, Т12), отказы вызова,
//! детерминизм, пределы обхода на документ.
mod common;

use common::{form, limits, neutralized, obj, open, params, refused, saved, single};
use ifpdf_cos::testing::stream_object;
use ifpdf_flatten::{Annotations, Limits, Report, detect, error};
use ifpdf_model::{Bytes, Document, Name};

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

const OPAQUE: &str = "0 0 0 1 k 10 10 50 50 re f";

#[test]
fn shared_resources_of_two_pages_are_neutralized_once() {
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R /Resources 7 0 R >>",
        ),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R /Resources 7 0 R >>",
        ),
        stream_object(OPAQUE.as_bytes(), ""),
        stream_object(OPAQUE.as_bytes(), ""),
        obj("<< /ExtGState << /G 8 0 R >> >>"),
        obj("<< /Type /ExtGState /ca 0.5 /SMask << /S /Luminosity /G 9 0 R >> >>"),
        form("<< >>", OPAQUE),
    ];
    let (report, _) = neutralized(&objects);
    assert_eq!(
        keys(&report),
        vec![(8, "SMask".to_string()), (8, "ca".to_string())]
    );
}

#[test]
fn direct_resources_are_neutralized_in_page() {
    let objects = single(
        "",
        "/Resources << /ExtGState << /G << /CA 0.25 /BM /Screen >> >> >>",
        OPAQUE,
        Vec::new(),
    );
    let (report, _) = neutralized(&objects);
    assert_eq!(
        keys(&report),
        vec![(3, "BM".to_string()), (3, "CA".to_string())]
    );
}

#[test]
fn inherited_resources_are_neutralized_in_their_node() {
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 1 /Kids [3 0 R] \
             /Resources << /ExtGState << /G << /ca 0.5 >> >> >> >>"),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >>"),
        stream_object(OPAQUE.as_bytes(), ""),
    ];
    let (report, _) = neutralized(&objects);
    assert_eq!(keys(&report), vec![(2, "ca".to_string())]);
}

#[test]
fn opaque_document_is_untouched() {
    // Нечего править — ни одного изменённого объекта (принцип 1).
    let objects = single("", "", OPAQUE, Vec::new());
    let (report, _) = neutralized(&objects);
    assert_eq!(report, Report::default());
}

#[test]
fn call_errors_are_refused_before_detection() {
    let objects = single("", "", OPAQUE, Vec::new());
    for components in [3, 33] {
        let mut flatten = params();
        flatten.max_channels = components;
        assert_eq!(refused(&objects, &flatten).code, error::INPUT);
    }
    let mut flatten = params();
    flatten.force = vec![1];
    assert_eq!(refused(&objects, &flatten).code, error::INPUT);
    let mut flatten = params();
    flatten.dpi = 0;
    assert_eq!(refused(&objects, &flatten).code, error::DPI);
    let mut flatten = params();
    flatten.color.output = flatten.color.rgb.clone();
    assert_eq!(refused(&objects, &flatten).code, error::TARGET);
    // П2, Р5: процессные краски, `All` и `None` в `unavailable` — не плашки.
    for name in ["Cyan", "Black", "All", "None"] {
        let mut flatten = params();
        flatten.annotations = Annotations::Render;
        flatten.unavailable = vec![Name::new("Spot"), Name::new(name)];
        assert_eq!(refused(&objects, &flatten).code, error::INPUT, "{name}");
    }
}

#[test]
fn forced_page_is_flattened() {
    // Т19: страница из `force` сводится без признака — растр (П1б).
    let objects = single("", "", OPAQUE, Vec::new());
    let mut flatten = params();
    flatten.force = vec![0];
    let (report, _) = common::flattened(&objects, &flatten);
    assert_eq!(report.pages.len(), 1);
    assert!(report.pages[0].forced && report.pages[0].reasons.is_empty());
}

/// Документ с ключами во всех местах обхода.
fn rich() -> Vec<Vec<u8>> {
    single(
        "/AcroForm << /Fields [] /DR << /ExtGState << /D << /ca 0.3 >> >> >> >>",
        "/Resources << /ExtGState << /G 5 0 R >> /XObject << /F 6 0 R /I 7 0 R >> \
         /Pattern << /P 9 0 R >> >> /Annots [10 0 R 11 0 R]",
        OPAQUE,
        vec![
            obj("<< /Type /ExtGState /ca 0.5 /BM /Multiply >>"),
            stream_object(
                OPAQUE.as_bytes(),
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40] \
                 /Group << /S /Transparency >> /Resources << /ExtGState << /H 5 0 R >> >>",
            ),
            stream_object(
                &[0x80],
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /SMask 8 0 R",
            ),
            stream_object(
                &[0x80],
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8",
            ),
            obj(
                "<< /Type /Pattern /PatternType 2 /Shading << /ShadingType 2 \
                 /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Function << /FunctionType 2 \
                 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >> >> \
                 /ExtGState << /CA 0.5 >> >>",
            ),
            obj(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /ca 0.5 \
                 /AP << /N 12 0 R >> >>",
            ),
            obj("<< /Type /Annot /Subtype /Square /Rect [60 60 90 90] /F 0 \
                 /AP << /N 13 0 R >> >>"),
            form("<< >>", OPAQUE),
            form("<< /ExtGState << /G 5 0 R >> >>", "/G gs 0 0 40 40 re f"),
        ],
    )
}

#[test]
fn every_place_of_the_walk_is_neutralized() {
    let (report, _) = neutralized(&rich());
    assert_eq!(
        keys(&report),
        vec![
            (1, "ca".to_string()),
            (5, "BM".to_string()),
            (5, "ca".to_string()),
            (6, "Group".to_string()),
            (7, "SMask".to_string()),
            (9, "CA".to_string()),
            (10, "ca".to_string()),
        ]
    );
    assert_eq!(report.dropped_annotations.len(), 1);
}

#[test]
fn output_is_deterministic() {
    // Принцип 5: одинаковый вход и параметры — одинаковые байты.
    let write = || {
        let mut doc = open(&rich());
        ifpdf_flatten::flatten(&mut doc, &params(), &limits()).expect("сведение");
        let output = saved(&doc);
        output
            .save(&ifpdf_model::SaveOptions::default())
            .expect("запись")
            .bytes
    };
    assert_eq!(write(), write());
}

/// Документ из `count` непечатных аннотаций: у каждой свой поток вида с ресурсами
/// `resources(i)`; `extra` — объекты с номера `5 + 2 * count`.
fn many(count: u32, resources: impl Fn(u32) -> String, extra: Vec<Vec<u8>>) -> Document {
    let annots: Vec<String> = (0..count).map(|i| format!("{} 0 R", 5 + 2 * i)).collect();
    let mut objects = single(
        "",
        &format!("/Annots [{}]", annots.join(" ")),
        OPAQUE,
        Vec::new(),
    );
    for i in 0..count {
        objects.push(obj(&format!(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /AP << /N {} 0 R >> >>",
            6 + 2 * i
        )));
        objects.push(form(&resources(i), OPAQUE));
    }
    objects.extend(extra);
    Document::open(
        Bytes::from(ifpdf_cos::testing::document(&objects)),
        &ifpdf_model::Limits::default(),
    )
    .expect("синтетика")
}

/// Словарь `/ExtGState` из `count` прямых нейтральных состояний.
fn states(count: u32) -> String {
    let entries: Vec<String> = (0..count).map(|i| format!("/S{i} << /LW 1 >>")).collect();
    format!("<< /ExtGState << {} >> >>", entries.join(" "))
}

fn walk(budget: usize) -> Limits {
    Limits {
        walk: budget,
        ..limits()
    }
}

#[test]
fn shared_clean_resources_are_walked_once() {
    // Бомба: 300 потоков вида, общий чистый словарь ресурсов из 300 состояний. Суждение «по
    // наличию» обходит его один раз: 300 × 600 элементов больше предела 10 000, один
    // обход и по 5 элементов на поток — меньше.
    let count = 300;
    let shared = 5 + 2 * count;
    let mut doc = many(count, |_| format!("{shared} 0 R"), vec![obj(&states(300))]);
    let report = ifpdf_flatten::flatten(&mut doc, &params(), &walk(10_000)).expect("сведение");
    assert!(report.neutralized.is_empty() && report.dropped_annotations.is_empty());
}

#[test]
fn walk_limit_is_per_document() {
    // 100 потоков вида со своими ресурсами по ~100 элементов: каждый меньше предела 5 000,
    // вместе — больше: предел — на документ, а не на поток.
    let doc = many(100, |_| states(50), Vec::new());
    let error = detect(&doc, 0, &walk(5_000)).expect_err("предел");
    assert_eq!(error.code, error::LIMIT);
    detect(&doc, 0, &walk(50_000)).expect("в пределе");
}

#[test]
fn place_search_limit_is_per_document() {
    // Прямой словарь страницы в `/Kids` и 100 прямых аннотаций с `/CA`: место каждой
    // ищется в узле дерева страниц; поиски делят один предел на документ.
    let annots: Vec<String> = (0..100)
        .map(|i| format!("<< /Type /Annot /Subtype /Square /Rect [{i} 0 50 50] /F 0 /CA 0.5 >>"))
        .collect();
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj(&format!(
            "<< /Type /Pages /Count 1 /Kids [<< /Type /Page /Parent 2 0 R \
             /MediaBox [0 0 100 100] /Contents 3 0 R /Annots [{}] >>] >>",
            annots.join(" ")
        )),
        stream_object(OPAQUE.as_bytes(), ""),
    ];
    let mut doc = open(&objects);
    let error = ifpdf_flatten::flatten(&mut doc, &params(), &walk(20_000)).expect_err("предел");
    assert_eq!(error.code, error::LIMIT);
    let report = ifpdf_flatten::flatten(&mut doc, &params(), &walk(200_000)).expect("в пределе");
    assert_eq!(report.neutralized, vec![(common::id(2), Name::new("CA"))]);
}

#[test]
fn appearance_states_count_toward_walk_limit() {
    // Ревью диффа П1а, С1 (б): пары словаря состояний `/AP /N` идут в счёт предела. 20
    // аннотаций с общим словарём из 1 000 состояний — 20 020 элементов, больше предела
    // 10 000; обход самих 1 000 потоков (без пар) — меньше.
    let states = 25;
    let annots: Vec<String> = (0..20).map(|i| format!("{} 0 R", 5 + i)).collect();
    let mut objects = single(
        "",
        &format!("/Annots [{}]", annots.join(" ")),
        OPAQUE,
        Vec::new(),
    );
    for _ in 0..20 {
        objects.push(obj(&format!(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /AP << /N {states} 0 R >> >>"
        )));
    }
    let entries: Vec<String> = (0..1_000)
        .map(|i| format!("/S{i} {} 0 R", states + 1 + i))
        .collect();
    objects.push(obj(&format!("<< {} >>", entries.join(" "))));
    for _ in 0..1_000 {
        objects.push(form("<< >>", OPAQUE));
    }
    let doc = open(&objects);
    let error = detect(&doc, 0, &walk(10_000)).expect_err("предел");
    assert_eq!(error.code, error::LIMIT);
    detect(&doc, 0, &walk(100_000)).expect("в пределе");
}

#[test]
fn one_place_for_two_direct_dictionaries_is_not_ready() {
    // Ревью диффа П1а, М2: место прямого словаря ищется по равенству. Две прямые страницы в
    // `/Kids` с одинаковыми прямыми аннотациями — одно место двум аннотациям: правка второй
    // потерялась бы — `flatten.not_ready`, документ прежний.
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 3 0 R \
                /Annots [<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /CA 0.5 >>] >>";
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj(&format!(
            "<< /Type /Pages /Count 2 /Kids [{page} {page}] >>"
        )),
        stream_object(OPAQUE.as_bytes(), ""),
    ];
    let error = refused(&objects, &params());
    assert_eq!(error.code, error::NOT_READY, "{error}");
    assert_eq!(
        error
            .pages
            .iter()
            .map(|(page, _)| *page)
            .collect::<Vec<_>>(),
        vec![1]
    );
    // Одни унаследованные ресурсы двух страниц — один владелец, отказа нет.
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] \
             /Resources << /ExtGState << /G << /ca 0.5 >> >> >> >>"),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R >>"),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R >>"),
        stream_object(OPAQUE.as_bytes(), ""),
    ];
    let (report, _) = neutralized(&objects);
    assert_eq!(keys(&report), vec![(2, "ca".to_string())]);
}

/// Две страницы: первая пустая, у второй — `/Resources` `resources` и `/Annots` `annots`;
/// `extra` — объекты с номера 6.
fn second_page(resources: &str, annots: &str, extra: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R >>"),
        obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R \
             /Resources {resources} /Annots [{annots}] >>"
        )),
        stream_object(OPAQUE.as_bytes(), ""),
    ];
    objects.extend(extra);
    open(&objects)
}

#[test]
fn limit_error_names_its_count_and_page() {
    // Ревью диффа П1а, М5: отказ по пределу называет исчерпанный счёт и страницу.
    let mut annots = Vec::new();
    let mut extra = Vec::new();
    for i in 0..100 {
        annots.push(format!("{} 0 R", 6 + 2 * i));
        extra.push(obj(&format!(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /AP << /N {} 0 R >> >>",
            7 + 2 * i
        )));
        extra.push(form(&states(50), OPAQUE));
    }
    let doc = second_page("<< >>", &annots.join(" "), extra);
    let error = detect(&doc, 1, &walk(5_000)).expect_err("предел");
    assert_eq!(error.code, error::LIMIT);
    assert!(error.text.contains("by presence"), "{error}");
    assert_eq!(
        error.pages.first().map(|(page, _)| *page),
        Some(1),
        "{error}"
    );

    let mut doc = second_page(&states(2_000), "", Vec::new());
    let error = ifpdf_flatten::flatten(&mut doc, &params(), &walk(1_000)).expect_err("предел");
    assert_eq!(error.code, error::LIMIT);
    assert!(error.text.contains("neutralisation walk"), "{error}");
    assert_eq!(
        error.pages.first().map(|(page, _)| *page),
        Some(1),
        "{error}"
    );
}
