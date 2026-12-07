//! Обнаружение по приложению Q ISO 32000-2 (бриф S1-59, П1а, шаг 2; Т1, Т15) и исход
//! сведения: прозрачная страница — растр (П1б) с проверками (а) и (б), при нарисованной
//! прозрачной аннотации и `Keep` — `flatten.annotation`; непрозрачная — нейтрализация с
//! проверками (а′) и (б). Случаи §2 `measurements.md` и «Проверки» П1а.
mod common;

use common::{id, limits, neutralized, obj, open, params, refused, single};
use ifpdf_cos::testing::stream_object;
use ifpdf_flatten::{Detection, Reason, detect, error};
use ifpdf_model::Name;

fn detected(objects: &[Vec<u8>]) -> Detection {
    detect(&open(objects), 0, &limits()).expect("обнаружение")
}

/// Прозрачная страница: обнаружение и сведение страницы 0 — растр с (а) и (б) (П1б); при
/// нарисованной прозрачной аннотации (`Keep`) — отказ `flatten.annotation` со страницей 0.
fn transparent(objects: &[Vec<u8>]) -> Detection {
    let detection = detected(objects);
    assert!(detection.transparent(), "{detection:?}");
    if detection.annotations.iter().any(|a| a.drawn_transparent) {
        let error = refused(objects, &params());
        assert_eq!(error.code, error::ANNOTATION);
        assert_eq!(pages_of(&error), vec![0]);
    } else {
        assert_eq!(flattened_pages(objects), vec![0]);
    }
    detection
}

fn pages_of(error: &ifpdf_flatten::Error) -> Vec<u32> {
    error.pages.iter().map(|(page, _)| *page).collect()
}

/// Сведённые страницы (проверки выхода — `common::flattened`).
fn flattened_pages(objects: &[Vec<u8>]) -> Vec<u32> {
    let (report, _) = common::flattened(objects, &params());
    report.pages.iter().map(|page| page.page).collect()
}

/// Непрозрачная страница: обнаружение и нейтрализованные ключи.
fn opaque(objects: &[Vec<u8>]) -> (Detection, Vec<(u32, String)>) {
    let detection = detected(objects);
    assert!(!detection.transparent(), "{detection:?}");
    let (report, _) = neutralized(objects);
    let keys = report
        .neutralized
        .iter()
        .map(|(holder, key)| {
            (
                holder.num,
                String::from_utf8_lossy(key.as_bytes()).into_owned(),
            )
        })
        .collect();
    (detection, keys)
}

fn state(entries: &str) -> Vec<Vec<u8>> {
    vec![obj(&format!("<< /Type /ExtGState {entries} >>"))]
}

const STATE: &str = "/Resources << /ExtGState << /G 5 0 R >> >>";

#[test]
fn group_only_is_opaque() {
    // §2 `group_only`: группа страницы — не признак (Q её не называет); её не трогаем (Т2).
    let objects = single(
        "",
        "/Group << /S /Transparency /CS /DeviceRGB /I true >>",
        "0 0 0 1 k 10 10 50 50 re f",
        Vec::new(),
    );
    let (_, keys) = opaque(&objects);
    assert!(keys.is_empty());
}

#[test]
fn null_state_is_opaque() {
    let objects = single(
        "",
        STATE,
        "/G gs 0 0 0 1 k 10 10 50 50 re f",
        state("/ca 1 /CA 1.0 /BM /Normal /SMask /None"),
    );
    let (_, keys) = opaque(&objects);
    assert!(
        keys.is_empty(),
        "нейтральные значения не правятся: {keys:?}"
    );
}

#[test]
fn ca_zero_is_transparent() {
    let objects = single(
        "",
        STATE,
        "/G gs 0 0 0 1 k 10 10 50 50 re f",
        state("/ca 0"),
    );
    let detection = transparent(&objects);
    assert_eq!(
        detection.content,
        vec![Reason::Alpha {
            stream: Some(id(4))
        }]
    );
}

#[test]
fn unused_state_is_neutralized() {
    // §2 `unused`: признак — при рисовании (Q.2), неиспользуемый ключ — нейтрализуется.
    let objects = single("", STATE, "0 0 0 1 k 10 10 50 50 re f", state("/ca 0.5"));
    let (detection, keys) = opaque(&objects);
    assert!(!detection.idle);
    assert_eq!(keys, vec![(5, "ca".to_string())]);
}

#[test]
fn state_without_painting_is_opaque() {
    // `gs` без рисования: `n` не рисует.
    let objects = single("", STATE, "/G gs 10 10 50 50 re n", state("/ca 0.5"));
    let (detection, keys) = opaque(&objects);
    assert!(detection.idle, "{detection:?}");
    assert_eq!(keys, vec![(5, "ca".to_string())]);
}

#[test]
fn fill_under_stroke_alpha_is_transparent() {
    // Q.2 буквально: `CA` < 1 — признак и у заливки без обводки.
    let objects = single(
        "",
        STATE,
        "/G gs 0 0 0 1 k 10 10 50 50 re f",
        state("/CA 0.5"),
    );
    transparent(&objects);
}

#[test]
fn compatible_blend_is_opaque() {
    // §11.3.5: Compatible — «как Normal»; 15930-4 §6.16 его разрешает (Т1).
    let objects = single(
        "",
        STATE,
        "/G gs 0 0 0 1 k 10 10 50 50 re f",
        state("/BM /Compatible"),
    );
    let (_, keys) = opaque(&objects);
    assert!(keys.is_empty(), "{keys:?}");
}

#[test]
fn blend_array_takes_first_known_mode() {
    let objects = single(
        "",
        STATE,
        "/G gs 0 0 0 1 k 10 10 50 50 re f",
        state("/BM [/NoSuchMode /Multiply /Normal]"),
    );
    let detection = transparent(&objects);
    assert_eq!(
        detection.content,
        vec![Reason::Blend {
            stream: Some(id(4))
        }]
    );
}

fn group_form() -> Vec<u8> {
    stream_object(
        b"0 0 0 1 k 0 0 40 40 re f",
        "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Group << /S /Transparency >> \
         /Resources << >>",
    )
}

#[test]
fn called_group_form_is_transparent() {
    // §2 `form_group`, Q.3: группа прозрачности — признак и при непрозрачном внутри.
    let objects = single(
        "",
        "/Resources << /XObject << /F 5 0 R >> >>",
        "/F Do",
        vec![group_form()],
    );
    let detection = transparent(&objects);
    assert_eq!(detection.content, vec![Reason::Group { form: id(5) }]);
}

#[test]
fn group_form_not_called_is_neutralized() {
    let objects = single(
        "",
        "/Resources << /XObject << /F 5 0 R >> >>",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![group_form()],
    );
    let (_, keys) = opaque(&objects);
    assert_eq!(keys, vec![(5, "Group".to_string())]);
}

fn masked_image() -> Vec<Vec<u8>> {
    vec![
        stream_object(
            &[0x80],
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /SMask 6 0 R",
        ),
        stream_object(
            &[0x80],
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
        ),
    ]
}

#[test]
fn drawn_masked_image_is_transparent() {
    // §2 `smask_img`, Q.4.
    let objects = single(
        "",
        "/Resources << /XObject << /I 5 0 R >> >>",
        "q 50 0 0 50 10 10 cm /I Do Q",
        masked_image(),
    );
    let detection = transparent(&objects);
    assert_eq!(detection.content, vec![Reason::ImageMask { image: id(5) }]);
}

#[test]
fn unused_masked_image_is_neutralized() {
    let objects = single(
        "",
        "/Resources << /XObject << /I 5 0 R >> >>",
        "0 0 0 1 k 10 10 50 50 re f",
        masked_image(),
    );
    let (_, keys) = opaque(&objects);
    assert_eq!(keys, vec![(5, "SMask".to_string())]);
}

#[test]
fn tiling_pattern_with_alpha_is_transparent() {
    // Q.2: ячейка узора — как форма, судится по своему рисованию.
    let objects = single(
        "",
        "/Resources << /Pattern << /P 5 0 R >> >>",
        "/Pattern cs /P scn 10 10 50 50 re f",
        vec![
            stream_object(
                b"/G gs 0 0 0 1 k 0 0 5 5 re f",
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] \
                 /XStep 10 /YStep 10 /Resources << /ExtGState << /G 6 0 R >> >>",
            ),
            obj("<< /Type /ExtGState /ca 0.5 >>"),
        ],
    );
    transparent(&objects);
}

fn shading_pattern() -> Vec<u8> {
    obj(
        "<< /Type /Pattern /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
         /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [0 0 0 1] /N 1 >> >> /ExtGState << /ca 0.5 >> >>",
    )
}

#[test]
fn used_shading_pattern_state_is_transparent() {
    // Т1: `/ExtGState` используемого узора-шейдинга — признак.
    let objects = single(
        "",
        "/Resources << /Pattern << /P 5 0 R >> >>",
        "/Pattern cs /P scn 10 10 50 50 re f",
        vec![shading_pattern()],
    );
    let detection = transparent(&objects);
    assert_eq!(
        detection.content,
        vec![Reason::PatternState {
            pattern: Some(id(5))
        }]
    );
}

#[test]
fn unused_shading_pattern_state_is_neutralized() {
    let objects = single(
        "",
        "/Resources << /Pattern << /P 5 0 R >> >>",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![shading_pattern()],
    );
    let (_, keys) = opaque(&objects);
    assert_eq!(keys, vec![(5, "ca".to_string())]);
}

#[test]
fn type3_glyph_with_alpha_is_transparent() {
    // Q.5: глиф Type 3 — как форма.
    let objects = single(
        "",
        "/Resources << /Font << /F 5 0 R >> >>",
        "BT /F 10 Tf 10 10 Td (a) Tj ET",
        vec![
            obj("<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] \
                 /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /a 6 0 R >> \
                 /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 \
                 /LastChar 97 /Widths [10] /Resources << /ExtGState << /G 7 0 R >> >> >>"),
            stream_object(b"10 0 d0 /G gs 0 0 0 1 k 0 0 10 10 re f", ""),
            obj("<< /Type /ExtGState /ca 0.5 >>"),
        ],
    );
    let detection = transparent(&objects);
    assert_eq!(
        detection.content,
        vec![Reason::Alpha {
            stream: Some(id(6))
        }]
    );
}

#[test]
fn hidden_layer_only_is_neutralized_with_warning() {
    // Т15: содержимое скрытого слоя не рисуется — не признак; его ключ нейтрализуется.
    let objects = single(
        "/OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >>",
        "/Resources << /ExtGState << /G 5 0 R >> /Properties << /L 6 0 R >> >>",
        "/OC /L BDC /G gs 0 0 0 1 k 10 10 50 50 re f EMC",
        vec![
            obj("<< /Type /ExtGState /ca 0.5 >>"),
            obj("<< /Type /OCG /Name (L) >>"),
        ],
    );
    let (detection, keys) = opaque(&objects);
    assert_eq!(
        detection.hidden,
        vec![Reason::Alpha {
            stream: Some(id(4))
        }]
    );
    assert_eq!(keys, vec![(5, "ca".to_string())]);
    let mut doc = open(&objects);
    let report = ifpdf_flatten::flatten(&mut doc, &params(), &limits()).expect("сведение");
    let codes: Vec<_> = report.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, vec![error::LAYERS]);
}

#[test]
fn two_pages_only_transparent_is_named() {
    // §2 `two`: сводимая — только стр. 0.
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R \
             /Resources << /ExtGState << /G 7 0 R >> >> >>",
        ),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R >>"),
        stream_object(b"/G gs 0 0 0 1 k 10 10 50 50 re f", ""),
        stream_object(b"0 0 0 1 k 10 10 50 50 re f", ""),
        obj("<< /Type /ExtGState /ca 0.5 >>"),
    ];
    let doc = open(&objects);
    assert!(detect(&doc, 0, &limits()).expect("стр. 0").transparent());
    assert!(!detect(&doc, 1, &limits()).expect("стр. 1").transparent());
    assert_eq!(flattened_pages(&objects), vec![0]);
}

#[test]
fn annotation_view_alpha_is_transparent() {
    // §2 `annot`: нарисованный поток вида судится при рисовании.
    let objects = single(
        "",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj("<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /AP << /N 6 0 R >> >>"),
            common::form(
                "<< /ExtGState << /G 7 0 R >> >>",
                "/G gs 0 0 0 1 k 0 0 40 40 re f",
            ),
            obj("<< /Type /ExtGState /ca 0.5 >>"),
        ],
    );
    let detection = transparent(&objects);
    assert!(detection.content.is_empty());
    let annotation = &detection.annotations[0];
    assert!(annotation.drawn && annotation.drawn_transparent);
    assert_eq!(
        annotation.reason,
        Some(Reason::Alpha {
            stream: Some(id(6))
        })
    );
}

#[test]
fn annotation_dictionary_alpha_is_not_a_sign() {
    // §2 `annot_ca`: `/CA` словаря при виде не применяется (§12.5.2) — не признак (Т1),
    // нейтрализуется.
    let objects = single(
        "",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /CA 0.5 \
                 /AP << /N 6 0 R >> >>",
            ),
            common::form("<< >>", "0 0 0 1 k 0 0 40 40 re f"),
        ],
    );
    let (_, keys) = opaque(&objects);
    assert_eq!(keys, vec![(5, "CA".to_string())]);
    let (_, output) = neutralized(&objects);
    let annotation = output.get(id(5)).expect("чтение").expect("аннотация");
    let ifpdf_model::Body::Object(ifpdf_model::Object::Dict(dict)) = &annotation.body else {
        panic!("словарь аннотации");
    };
    assert_eq!(dict.get(b"CA"), Some(&ifpdf_model::Object::Int(1)));
    assert_eq!(
        dict.get(b"Subtype").and_then(ifpdf_model::Object::as_name),
        Some(Name::new("Square").as_bytes())
    );
}

#[test]
fn shared_transparent_form_is_seen_on_every_page() {
    // Один интерпретатор на документ: повтор формы на другой странице не теряет событий —
    // обе страницы прозрачны.
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R \
             /Resources 6 0 R >>",
        ),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R \
             /Resources 6 0 R >>",
        ),
        stream_object(b"/F Do", ""),
        obj("<< /XObject << /F 7 0 R >> >>"),
        common::form(
            "<< /ExtGState << /G 8 0 R >> >>",
            "/G gs 0 0 0 1 k 0 0 40 40 re f",
        ),
        obj("<< /Type /ExtGState /ca 0.5 >>"),
    ];
    assert_eq!(flattened_pages(&objects), vec![0, 1]);
}

#[test]
fn repeated_form_under_alpha_is_transparent() {
    // Ревью диффа П1а, Ср1 (отклонение 5): повтор формы под прозрачным состоянием перепись
    // пропускает (ключ области без `alpha`) — прозрачность даёт запись на `Do`.
    let objects = single(
        "",
        "/Resources << /XObject << /F 5 0 R >> /ExtGState << /G 6 0 R >> >>",
        "/F Do /G gs /F Do",
        vec![
            common::form("<< >>", "0 0 0 1 k 0 0 40 40 re f"),
            obj("<< /Type /ExtGState /ca 0.5 >>"),
        ],
    );
    let detection = transparent(&objects);
    assert_eq!(
        detection.content,
        vec![Reason::Alpha {
            stream: Some(id(4))
        }]
    );
}

#[test]
fn empty_form_under_alpha_is_opaque() {
    // Ревью диффа П1а, М1: форма исполнилась и ничего не нарисовала — прозрачного элемента
    // нет; состояние нейтрализуется.
    let objects = single(
        "",
        "/Resources << /XObject << /E 5 0 R >> /ExtGState << /G 6 0 R >> >>",
        "0 0 0 1 k 10 10 50 50 re f /G gs /E Do",
        vec![
            common::form("<< >>", ""),
            obj("<< /Type /ExtGState /ca 0.5 >>"),
        ],
    );
    let (detection, keys) = opaque(&objects);
    assert!(detection.idle, "{detection:?}");
    assert_eq!(keys, vec![(6, "ca".to_string())]);
}
