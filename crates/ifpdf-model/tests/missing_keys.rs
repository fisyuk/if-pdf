//! S1-95 P2, T1: a key that is absent, `null` or a reference to an undefined object (§7.3.7,
//! §7.3.10), where no row of the case tables sees the reader. Each row builds three documents from
//! one template; the reader's value and warning codes are compared between them.
mod common;

use common::{MARK, build, objects, stream};
use ifpdf_model::{
    Appearance, BoxKind, Bytes, Category, Document, ErrorKind, Limits, ObjId, Object, Put, Repair,
    Resources, SaveOptions, Transfer, Warning,
};

/// The object the `missing` document refers to: a free entry.
const FREE: u32 = 9;

/// A page 3 with content 4 under the root 2: the catalog keys `catalog`, the root keys `root`,
/// the page keys `page` and the bodies `extra`; object 9 is a free entry.
fn doc(catalog: &str, root: &str, page: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let mut list = objects(&[
        (1, &format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (
            2,
            &format!("<< /Type /Pages /Count 1 /Kids [3 0 R] {root} >>"),
        ),
        (
            3,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] {page} /Contents 4 0 R >>"
            ),
        ),
    ]);
    list.push((4, stream("", MARK)));
    list.extend(objects(extra));
    build("1.7", &list, "", &[FREE])
}

fn open(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &Limits::default()).expect("the document opens")
}

/// A reader's result: its value as text and its warnings.
struct Out {
    value: String,
    warnings: Vec<Warning>,
}

impl Out {
    fn new(value: impl std::fmt::Debug, warnings: &[Warning]) -> Self {
        Self {
            value: format!("{value:?}"),
            warnings: warnings.to_vec(),
        }
    }

    fn codes(&self) -> Vec<&'static str> {
        let mut codes: Vec<_> = self.warnings.iter().map(|warning| warning.code).collect();
        codes.sort_unstable();
        codes
    }

    /// The codes without `pdf.missing_object`, and the texts of that code.
    fn split(&self) -> (Vec<&'static str>, Vec<&str>) {
        let codes = self
            .codes()
            .into_iter()
            .filter(|code| *code != "pdf.missing_object")
            .collect();
        let missing = self
            .warnings
            .iter()
            .filter(|warning| warning.code == "pdf.missing_object")
            .map(|warning| warning.text.as_str())
            .collect();
        (codes, missing)
    }
}

/// What `null` gives: the value of the absent key, or a null rule's own value and codes.
enum Null {
    Absent,
    Rule(&'static str, &'static [&'static str]),
}

struct Row {
    name: &'static str,
    /// The document with `entry` (empty for the absent key, else `<key> null` or `<key> 9 0 R`).
    template: fn(&str) -> Vec<u8>,
    key: &'static str,
    read: fn(&Document) -> Out,
    null: Null,
}

fn first(doc: &Document) -> ifpdf_model::Page<'_> {
    doc.page(1).expect("page 1").expect("page 1 reads")
}

fn rows() -> Vec<Row> {
    vec![
        // A5: `own_box` and `gs_box`, the page's own boxes.
        Row {
            name: "A5 /BleedBox declared",
            template: |entry| doc("", "", &format!("/Resources << >> {entry}"), &[]),
            key: "/BleedBox",
            read: |doc| {
                let read = first(doc).declared(BoxKind::Bleed).expect("declared");
                Out::new(read.value, &read.warnings)
            },
            null: Null::Absent,
        },
        Row {
            name: "A5 /TrimBox gs_box",
            template: |entry| doc("", "", &format!("/Resources << >> {entry}"), &[]),
            key: "/TrimBox",
            read: |doc| {
                let read = first(doc).gs_box(BoxKind::Trim).expect("gs_box");
                Out::new(read.value, &read.warnings)
            },
            null: Null::Absent,
        },
        // A8: `group`.
        Row {
            name: "A8 /Group",
            template: |entry| doc("", "", &format!("/Resources << >> {entry}"), &[]),
            key: "/Group",
            read: |doc| {
                let read = first(doc).group().expect("group");
                Out::new(read.value.is_some(), &read.warnings)
            },
            null: Null::Absent,
        },
        // A3 with an ancestor: null is the absent key, the page inherits (§7.3.7, §7.7.3.4;
        // S1-103 P2); gs does not, so `pdf.by_standard`.
        Row {
            name: "A3 /Rotate, the root holds 90",
            template: |entry| doc("", "/Rotate 90", &format!("/Resources << >> {entry}"), &[]),
            key: "/Rotate",
            read: |doc| {
                let page = first(doc);
                Out::new(page.rotate(), page.warnings())
            },
            null: Null::Rule("90", &["pdf.by_standard"]),
        },
        Row {
            name: "A3 /CropBox, the root holds a box",
            template: |entry| {
                doc(
                    "",
                    "/CropBox [10 10 190 90]",
                    &format!("/Resources << >> {entry}"),
                    &[],
                )
            },
            key: "/CropBox",
            read: |doc| {
                let page = first(doc);
                Out::new(page.crop_box(), page.warnings())
            },
            null: Null::Rule(
                "Rect { left: 10.0, bottom: 10.0, right: 190.0, top: 90.0 }",
                &["pdf.by_standard"],
            ),
        },
        // B1: `Resources::of`, the resources of a form XObject.
        Row {
            name: "B1 /Resources of a form",
            template: |entry| {
                let form = stream(
                    &format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] {entry}"),
                    "",
                );
                doc(
                    "",
                    "",
                    "/Resources << /XObject << /Fm0 5 0 R >> >>",
                    &[(5, &form)],
                )
            },
            key: "/Resources",
            read: |doc| {
                let page = first(doc);
                let form = page
                    .resources()
                    .lookup(Category::XObject, b"Fm0")
                    .expect("lookup")
                    .value
                    .expect("the form");
                let read = Resources::of(doc, &form).expect("Resources::of");
                Out::new(read.value.is_some(), &read.warnings)
            },
            null: Null::Absent,
        },
        // C1: `/Kids` of a node that is not the root; the root holds the page and the node.
        Row {
            name: "C1 /Kids of a second node",
            template: |entry| {
                let mut list = objects(&[
                    (1, "<< /Type /Catalog /Pages 2 0 R >>"),
                    (2, "<< /Type /Pages /Count 1 /Kids [3 0 R 5 0 R] >>"),
                    (
                        3,
                        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> /Contents 4 0 R >>",
                    ),
                    (
                        5,
                        &format!("<< /Type /Pages /Parent 2 0 R /Count 0 {entry} >>"),
                    ),
                ]);
                list.push((4, stream("", MARK)));
                build("1.7", &list, "", &[FREE])
            },
            key: "/Kids",
            read: |doc| Out::new(doc.page_count(), doc.warnings()),
            null: Null::Absent,
        },
        // E2: `/F` of an annotation.
        Row {
            name: "E2 /F",
            template: |entry| annotated(&format!("/Subtype /Square /Rect [0 0 10 10] {entry}")),
            key: "/F",
            read: annotations,
            null: Null::Absent,
        },
        // E3: `/Rect`, `/AP`, `/N` of `/AP`, `/AS`.
        Row {
            name: "E3 /Rect",
            template: |entry| annotated(&format!("/Subtype /Square /F 4 {entry}")),
            key: "/Rect",
            read: annotations,
            null: Null::Absent,
        },
        Row {
            name: "E3 /AP",
            template: |entry| {
                annotated(&format!("/Subtype /Square /Rect [0 0 10 10] /F 4 {entry}"))
            },
            key: "/AP",
            read: annotations,
            null: Null::Absent,
        },
        Row {
            name: "E3 /N of /AP",
            template: |entry| {
                annotated(&format!(
                    "/Subtype /Square /Rect [0 0 10 10] /F 4 /AP << {entry} /D 6 0 R >>"
                ))
            },
            key: "/N",
            read: annotations,
            null: Null::Absent,
        },
        Row {
            name: "E3 /AS",
            template: |entry| {
                annotated(&format!(
                    "/Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N << /On 6 0 R >> >> {entry}"
                ))
            },
            key: "/AS",
            read: annotations,
            null: Null::Absent,
        },
        // E4: the `/Parent` chain of a widget without its own `/T`. The chain reads `/Parent` only
        // while `/FT` or `/T` is not found, so its end is the refusal of the absent key
        // (`widget_parent_a`), and the refusal drops `pdf.missing_object`.
        Row {
            name: "E4 widget /Parent",
            template: |entry| {
                annotated(&format!(
                    "/Subtype /Widget /FT /Btn /Rect [0 0 10 10] /F 4 /AP << /N 6 0 R >> {entry}"
                ))
            },
            key: "/Parent",
            read: annotations,
            null: Null::Absent,
        },
        // F1, S1-103: `/ON` and `/OFF` in `/D`, null is the absent key: no group ON, no group OFF
        // (Table 99); gs reads them so too (`s1103_oc` `on_*`, `off_*`).
        Row {
            name: "F1 /ON in /D",
            template: |entry| layered(&format!("/BaseState /OFF {entry}"), OCG, &[]),
            key: "/ON",
            read: |doc| group_seen(doc, 7),
            null: Null::Absent,
        },
        Row {
            name: "F1 /OFF in /D",
            template: |entry| layered(entry, OCG, &[]),
            key: "/OFF",
            read: |doc| group_seen(doc, 7),
            null: Null::Absent,
        },
        // F3, S1-103: `/Intent` in `/D`, null is the absent key, View: a Design group in `/OFF`
        // does not affect visibility (§8.11.2.3), where gs hides it (`pdf.by_standard`, `s1103_oc`
        // `dint_*`).
        Row {
            name: "F3 /Intent in /D",
            template: |entry| {
                layered(
                    &format!("/OFF [7 0 R] {entry}"),
                    "<< /Type /OCG /Name (L) /Intent /Design >>",
                    &[],
                )
            },
            key: "/Intent",
            read: |doc| group_seen(doc, 7),
            null: Null::Absent,
        },
        // F3, S1-103: OCG `/Intent`, null is the absent key, View (Table 96); gs alike (`gint_*`).
        Row {
            name: "F3 OCG /Intent",
            template: |entry| layered("", &format!("<< /Type /OCG /Name (L) {entry} >>"), &[]),
            key: "/Intent",
            read: |doc| group_seen(doc, 7),
            null: Null::Absent,
        },
        // F3, S1-103: `/Event` of an `/AS` entry, null is the absent key: the required key is
        // missing, the entry is not applied (Table 101); gs alike (`ev_*`).
        Row {
            name: "F3 /Event of /AS",
            template: |entry| {
                layered(
                    &format!("/OFF [7 0 R] /AS [<< {entry} /Category [/Print] /OCGs [7 0 R] >>]"),
                    "<< /Type /OCG /Name (L) /Usage << /Print << /PrintState /ON >> >> >>",
                    &[],
                )
            },
            key: "/Event",
            read: |doc| group_seen(doc, 7),
            null: Null::Absent,
        },
        // F3, S1-103: OCMD `/OCGs`, null is the absent key: `/P` has no effect, the OCMD is
        // visible (Table 97), where gs reads it by `/BaseState /OFF` (`pdf.by_standard`,
        // `s1103_oc` `ocgs_*`).
        Row {
            name: "F3 OCMD /OCGs",
            template: |entry| {
                layered(
                    "/BaseState /OFF",
                    OCG,
                    &[(8, &format!("<< /Type /OCMD {entry} >>"))],
                )
            },
            key: "/OCGs",
            read: |doc| group_seen(doc, 8),
            null: Null::Rule("true", &["pdf.by_standard", "pdf.oc"]),
        },
        // F4: `/AS` in `/D` and the `/OCGs` of an `/AS` entry.
        Row {
            name: "F4 /AS in /D",
            template: |entry| layered(&format!("/OFF [7 0 R] {entry}"), OCG, &[]),
            key: "/AS",
            read: |doc| group_seen(doc, 7),
            null: Null::Absent,
        },
        Row {
            name: "F4 /OCGs of an /AS entry",
            template: |entry| {
                layered(
                    &format!("/OFF [7 0 R] /AS [<< /Event /Print /Category [/Print] {entry} >>]"),
                    "<< /Type /OCG /Name (L) /Usage << /Print << /PrintState /ON >> >> >>",
                    &[],
                )
            },
            key: "/OCGs",
            read: |doc| group_seen(doc, 7),
            null: Null::Absent,
        },
        // G1: the keys of an output intent; the absent `/S` is `pdf.output_intent`.
        Row {
            name: "G1 /S",
            template: |entry| intent(&format!("/OutputConditionIdentifier (X) {entry}")),
            key: "/S",
            read: intents,
            null: Null::Absent,
        },
        Row {
            name: "G1 /OutputConditionIdentifier",
            template: |entry| intent(&format!("/S /GTS_PDFX {entry}")),
            key: "/OutputConditionIdentifier",
            read: intents,
            null: Null::Absent,
        },
        Row {
            name: "G1 /DestOutputProfile",
            template: |entry| {
                intent(&format!(
                    "/S /GTS_PDFX /OutputConditionIdentifier (X) {entry}"
                ))
            },
            key: "/DestOutputProfile",
            read: intents,
            null: Null::Absent,
        },
    ]
}

/// A catalog with one output intent with the keys `keys`.
fn intent(keys: &str) -> Vec<u8> {
    doc(
        &format!("/OutputIntents [<< /Type /OutputIntent {keys} >>]"),
        "",
        "/Resources << >>",
        &[],
    )
}

/// The output intents: subtype, condition and profile.
fn intents(doc: &Document) -> Out {
    let read = doc.output_intents().expect("output intents");
    let value: Vec<String> = read
        .value
        .iter()
        .map(|intent| {
            format!(
                "{:?} {:?} {:?}",
                intent.subtype, intent.condition_identifier, intent.profile
            )
        })
        .collect();
    Out::new(value, &read.warnings)
}

/// An OCG 7 without `/Usage` and `/Intent`.
const OCG: &str = "<< /Type /OCG /Name (L) >>";

/// A page whose catalog has `/OCProperties << /OCGs [7 0 R] /D << {d} >> >>`, OCG 7 `ocg` and the
/// bodies `extra`.
fn layered(d: &str, ocg: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let mut list = vec![(7, ocg)];
    list.extend_from_slice(extra);
    doc(
        &format!("/OCProperties << /OCGs [7 0 R] /D << {d} >> >>"),
        "",
        "/Resources << >>",
        &list,
    )
}

/// The visibility of the object `number` (an OCG or an OCMD), with the warnings of `layers()`
/// and of `visible()`.
fn group_seen(doc: &Document, number: u32) -> Out {
    let layers = match doc.layers() {
        Ok(layers) => layers,
        Err(error) => return Out::new(format!("refusal: {}", error.message), &[]),
    };
    let read = layers
        .visible(&Object::Ref(ObjId::new(number, 0)))
        .expect("visible");
    let mut warnings = layers.warnings().to_vec();
    warnings.extend(read.warnings);
    Out::new(read.value, &warnings)
}

/// A page with one annotation 5 with the keys `annotation`; 6 is a form XObject.
fn annotated(annotation: &str) -> Vec<u8> {
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10]", MARK);
    doc(
        "",
        "",
        "/Resources << >> /Annots [5 0 R]",
        &[(5, &format!("<< /Type /Annot {annotation} >>")), (6, &form)],
    )
}

/// The page's annotations: flags, printing, the box, what is drawn and the gs repair. A refusal
/// is its text, without warnings: the refusal drops the step's warnings.
fn annotations(doc: &Document) -> Out {
    let read = match first(doc).annotations() {
        Ok(read) => read,
        Err(error) => return Out::new(format!("refusal: {}", error.message), &[]),
    };
    let value: Vec<String> = read
        .value
        .iter()
        .map(|annotation| {
            let drawn = match annotation.appearance() {
                Appearance::Stream(stream) => format!("stream {:?}", stream.id()),
                Appearance::Own => String::from("own"),
                Appearance::Empty => String::from("empty"),
            };
            format!(
                "{} {} {:?} {drawn} {:?}",
                annotation.flags,
                annotation.printed(),
                annotation.rect,
                annotation.repair()
            )
        })
        .collect();
    Out::new(value, &read.warnings)
}

/// Each row: `null` gives the value and codes of the absent key or of its null rule; a reference
/// to the free entry 9 gives the same plus exactly one `pdf.missing_object` naming `9 0`.
#[test]
fn null_and_missing_read_as_the_reader_reads_null() {
    let mut failures = Vec::new();
    for row in rows() {
        let read = |entry: &str| (row.read)(&open((row.template)(entry)));
        let absent = read("");
        let null = read(&format!("{} null", row.key));
        let missing = read(&format!("{} {FREE} 0 R", row.key));
        let (value, codes) = match row.null {
            Null::Absent => (absent.value.clone(), absent.codes()),
            Null::Rule(value, codes) => (value.to_string(), codes.to_vec()),
        };
        if null.value != value || null.codes() != codes {
            failures.push(format!(
                "{}: null gives {} {:?}, expected {value} {codes:?}",
                row.name,
                null.value,
                null.codes()
            ));
        }
        let (rest, texts) = missing.split();
        let names = matches!(texts.as_slice(), [text] if text.contains(&format!("{FREE} 0")))
            || (absent.value.starts_with("\"refusal") && texts.is_empty());
        if missing.value != value || rest != codes || !names {
            failures.push(format!(
                "{}: missing gives {} {:?} {texts:?}, expected {value} {codes:?} and one pdf.missing_object naming {FREE} 0",
                row.name, missing.value, rest
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A font `/F0` in the resources of the root (`<< /Font << /F0 … >> >>`).
const ROOT_FONT: &str =
    "/Resources << /Font << /F0 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>";

/// The page's resources: the holder of `/F0` (`None` — not found) and the page's warning codes.
fn font_holder(bytes: Vec<u8>) -> (Option<u32>, Vec<&'static str>) {
    let doc = open(bytes);
    let page = first(&doc);
    let found = page
        .resources()
        .lookup(Category::Font, b"F0")
        .expect("lookup")
        .value
        .map(|value| value.holder().num);
    let mut codes: Vec<_> = page.warnings().iter().map(|warning| warning.code).collect();
    codes.sort_unstable();
    (found, codes)
}

/// A page 3 under a middle node 5 with the keys `middle`, under the root 2 with `root`.
fn deep(root: &str, middle: &str, page: &str) -> Vec<u8> {
    deep_in("/MediaBox [0 0 200 100]", root, middle, page)
}

/// [`deep`] with the page's own `/MediaBox` entry `media` (empty: none).
fn deep_in(media: &str, root: &str, middle: &str, page: &str) -> Vec<u8> {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            &format!("<< /Type /Pages /Count 1 /Kids [5 0 R] {root} >>"),
        ),
        (
            3,
            &format!("<< /Type /Page /Parent 5 0 R {media} {page} /Contents 4 0 R >>"),
        ),
        (
            5,
            &format!("<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] {middle} >>"),
        ),
        (6, "null"),
    ]);
    list.push((4, stream("", MARK)));
    build("1.7", &list, "", &[FREE])
}

/// A2 (N5): page `/Resources` that is null or refers to a null or an undefined object is the
/// absent key, so the page inherits along the `/Kids` path (§7.3.7, §7.3.10, §7.7.3.4); gs does
/// not, so a value taken past such an entry gives one `pdf.by_standard`.
#[test]
fn resources_inherit_past_null_and_missing() {
    let (control, control_codes) = font_holder(deep(ROOT_FONT, "", ""));
    assert_eq!(control, Some(2), "the control inherits the root's /F0");
    let with = |extra: &[&'static str]| {
        let mut codes = control_codes.clone();
        codes.extend_from_slice(extra);
        codes.sort_unstable();
        codes
    };
    let shapes = [
        // (a) the page null, the root holds.
        (
            "a",
            deep(ROOT_FONT, "", "/Resources null"),
            Some(2),
            with(&["pdf.by_standard"]),
        ),
        // (b) the page refers to the free entry 9.
        (
            "b",
            deep(ROOT_FONT, "", "/Resources 9 0 R"),
            Some(2),
            with(&["pdf.by_standard", "pdf.missing_object"]),
        ),
        // (c) the page null, the middle node missing, the root holds.
        (
            "c",
            deep(ROOT_FONT, "/Resources 9 0 R", "/Resources null"),
            Some(2),
            with(&["pdf.by_standard", "pdf.missing_object"]),
        ),
        // (d) the page refers to object 6, whose value is null.
        (
            "d",
            deep(ROOT_FONT, "", "/Resources 6 0 R"),
            Some(2),
            with(&["pdf.by_standard"]),
        ),
    ];
    for (name, bytes, holder, codes) in shapes {
        assert_eq!(font_holder(bytes), (holder, codes), "shape ({name})");
    }
    // (f) as (d), with `/Rotate` reading object 6 first: the codes of that `/Rotate` alone and one
    // `pdf.by_standard`.
    let (_, mut rotate) = font_holder(deep(ROOT_FONT, "", "/Rotate 6 0 R"));
    rotate.push("pdf.by_standard");
    rotate.sort_unstable();
    assert_eq!(
        font_holder(deep(ROOT_FONT, "", "/Rotate 6 0 R /Resources 6 0 R")),
        (Some(2), rotate),
        "shape (f)"
    );
    // (e) the page null, no ancestor holds: the "nowhere" rule, as gs.
    let (nowhere, _) = font_holder(deep("", "", ""));
    assert_eq!(
        font_holder(deep("", "", "/Resources null")),
        (nowhere, vec!["pdf.resources"]),
        "shape (e)"
    );
}

/// The page attribute `key` of page 1 (`Rotate`, `CropBox`, `MediaBox`) and its sorted warning
/// codes; a refusal is its text.
fn attribute(bytes: Vec<u8>, key: &str) -> (String, Vec<&'static str>) {
    let doc = open(bytes);
    let page = match doc.page(1).expect("page 1") {
        Ok(page) => page,
        Err(error) => return (format!("refusal: {}", error.message), Vec::new()),
    };
    let value = match key {
        "Rotate" => format!("{}", page.rotate()),
        "CropBox" => format!("{:?}", page.crop_box()),
        _ => format!("{:?}", page.media_box()),
    };
    let codes = page.warnings().iter().map(|warning| warning.code).collect();
    (value, sorted(codes))
}

/// T2 (S1-103 P2): `/Rotate`, `/CropBox`, `/MediaBox` past a null page entry and a middle node
/// that refers to a missing object (c), past a reference to a null object (d): the root's value,
/// as the control without the passed entries, plus one `pdf.by_standard` (and one
/// `pdf.missing_object` for the missing one). No ancestor holds (e): the absent rule. The root holds
/// the value gs gives (f): no `pdf.by_standard`.
#[test]
fn attributes_inherit_past_null_and_missing() {
    let plus = |(value, codes): (String, Vec<&'static str>), extra: &[&'static str]| {
        let mut codes = codes;
        codes.extend_from_slice(extra);
        (value, sorted(codes))
    };
    // (key, the page's own MediaBox, the root's value, the value gs gives at the root).
    let keys = [
        ("Rotate", "/MediaBox [0 0 200 100]", "90", Some("0")),
        (
            "CropBox",
            "/MediaBox [0 0 200 100]",
            "[10 10 190 90]",
            Some("[0 0 200 100]"),
        ),
        ("MediaBox", "", "[0 0 200 100]", None),
    ];
    for (key, media, value, gs) in keys {
        let root = format!("/{key} {value}");
        let control = attribute(deep_in(media, &root, "", ""), key);
        assert!(
            !control.0.starts_with("refusal"),
            "/{key}: the control opens"
        );
        let null = format!("/{key} null");
        assert_eq!(
            attribute(deep_in(media, &root, &format!("/{key} 9 0 R"), &null), key),
            plus(control.clone(), &["pdf.by_standard", "pdf.missing_object"]),
            "/{key} (c)"
        );
        assert_eq!(
            attribute(deep_in(media, &root, "", &format!("/{key} 6 0 R")), key),
            plus(control, &["pdf.by_standard"]),
            "/{key} (d)"
        );
        let nowhere = attribute(deep_in(media, "", "", ""), key);
        let alone = attribute(deep_in(media, "", "", &null), key);
        if key == "MediaBox" {
            assert_eq!(
                alone.0,
                "refusal: the page and its ancestors have no /MediaBox but null or a missing object (§7.3.7, §7.3.10)",
                "/{key} (e)"
            );
        } else {
            assert_eq!(alone, nowhere, "/{key} (e)");
        }
        if let Some(gs) = gs {
            let root = format!("/{key} {gs}");
            assert_eq!(
                attribute(deep_in(media, &root, "", &null), key),
                attribute(deep_in(media, &root, "", ""), key),
                "/{key} (f)"
            );
        }
    }
}

/// A page 3 standing in the `/Kids` of nodes 5 and 7 under the root 2: the page keys `page`, the
/// node keys `first` and `second`; object 6 is `null`, 50 and 51 are resource dictionaries.
fn twice(page: &str, first: &str, second: &str) -> Vec<u8> {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [5 0 R 7 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (
            3,
            &format!("<< /Type /Page /Parent 5 0 R {page} /Contents 4 0 R >>"),
        ),
        (
            5,
            &format!("<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] {first} >>"),
        ),
        (6, "null"),
        (
            7,
            &format!("<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] {second} >>"),
        ),
        (50, "<< /ProcSet [/PDF] >>"),
        (51, "<< /ProcSet [/Text] >>"),
    ]);
    list.push((4, stream("", MARK)));
    build("1.7", &list, "", &[FREE])
}

/// T3 (S1-103 P3): a page standing twice compares the entry each path's page takes, past its own
/// passed entry: different values on the two paths — the open with one `pdf.gs_repair` note and
/// both pages the value of the first path, by the run (S1-134 D1); equal ones — it opens with no
/// note and both pages read the value.
#[test]
fn repeated_page_compares_the_taken_entries() {
    for (key, own, a, b) in [
        ("Rotate", "null", "90", "180"),
        ("Resources", "6 0 R", "50 0 R", "51 0 R"),
    ] {
        let page = format!("/{key} {own}");
        for (second, notes) in [(b, 1), (a, 0)] {
            let doc = open(twice(
                &page,
                &format!("/{key} {a}"),
                &format!("/{key} {second}"),
            ));
            let found = doc
                .warnings()
                .iter()
                .filter(|warning| {
                    warning.code == "pdf.gs_repair"
                        && warning
                            .text
                            .contains(&format!("/{key} differs on its paths"))
                })
                .count();
            assert_eq!(found, notes, "/{key} {second}: {:?}", doc.warnings());
            for number in [1, 2] {
                let page = doc.page(number).expect("page").expect("page reads");
                match key {
                    "Rotate" => assert_eq!(page.rotate(), 90, "/{key} {second} page {number}"),
                    // 50 0 R holds `/ProcSet [/PDF]`, 51 0 R `/ProcSet [/Text]`.
                    _ => {
                        let procset = match page.resources().dict().get(b"ProcSet") {
                            Some(Object::Array(items)) => {
                                items.iter().filter_map(Object::as_name).collect()
                            }
                            _ => Vec::new(),
                        };
                        assert_eq!(procset, [b"PDF"], "/{key} {second} page {number}");
                    }
                }
            }
        }
    }
}

/// Second diff review of S1-103 P1, finding 2: a page standing twice in one node takes one
/// `/Resources` entry on both paths whatever its reference holds, so the open does not read the
/// object: the `#00` name inside it is not an open warning, as before the task.
#[test]
fn page_repeated_in_one_node_reads_no_resources_at_open() {
    let list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [3 0 R 3 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R /Resources 5 0 R >>"),
        (5, "<< /Font << /F#00A 6 0 R >> >>"),
        (6, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ]);
    let doc = open(build("1.7", &list, "", &[]));
    assert_eq!(doc.page_count(), 2);
    let codes: Vec<_> = doc.warnings().iter().map(|warning| warning.code).collect();
    assert!(!codes.contains(&"pdf.name_nul"), "{codes:?}");
}

/// F6 (N3): an `/AS` item that refers to a missing object keeps the refusal of a null `/AS` item.
#[test]
fn as_item_missing_stays_a_refusal() {
    let out = group_seen(&open(layered("/AS [9 0 R]", OCG, &[])), 7);
    assert_eq!(
        out.value,
        format!("{:?}", "refusal: /AS item refers to a missing object 9 0")
    );
}

/// The visibility of object `number` and the codes of `layers()` and `visible()`.
fn seen(bytes: Vec<u8>, number: u32) -> (String, Vec<&'static str>) {
    let out = group_seen(&open(bytes), number);
    (out.value.clone(), out.codes())
}

fn sorted(mut codes: Vec<&'static str>) -> Vec<&'static str> {
    codes.sort_unstable();
    codes
}

/// T5 (S1-103 P5, P6): `/BaseState` and OCMD `/P` that are null or refer to a null object are the
/// absent key, as a missing reference is: ON then `/OFF`, and AnyOn; `pdf.by_standard` only where
/// gs draws otherwise (it draws the groups of `/OFF` and the OCMD), no `pdf.oc`.
#[test]
fn base_state_and_policy_null() {
    for value in ["null", "6 0 R"] {
        let null = [(6, "null")];
        assert_eq!(
            seen(
                layered(&format!("/BaseState {value} /OFF [7 0 R]"), OCG, &null),
                7
            ),
            (String::from("false"), vec!["pdf.by_standard"]),
            "/BaseState {value}, /OFF names 7"
        );
        assert_eq!(
            seen(layered(&format!("/BaseState {value}"), OCG, &null), 7),
            (String::from("true"), Vec::new()),
            "/BaseState {value}, no /OFF"
        );
        let ocmd = format!("<< /Type /OCMD /OCGs [7 0 R] /P {value} >>");
        let extra = [(6, "null"), (8, ocmd.as_str())];
        assert_eq!(
            seen(layered("/OFF [7 0 R]", OCG, &extra), 8),
            (String::from("false"), vec!["pdf.by_standard"]),
            "OCMD /P {value}, 7 in /OFF"
        );
        assert_eq!(
            seen(layered("", OCG, &extra), 8),
            (String::from("true"), Vec::new()),
            "OCMD /P {value}, 7 not in /OFF"
        );
    }
}

/// F5 (N5): `/BaseState` and OCMD `/P` that refer to a missing object are the absent key, read by
/// the standard where gs draws the group (`pdf.by_standard`); `/Usage`, its `/Print` and
/// `/PrintState`, null or missing, are the absent key of the gs `/AS` rule, as gs.
#[test]
fn base_state_policy_and_usage_missing() {
    // `/BaseState 9 0 R`: ON, then `/OFF` hides 7.
    assert_eq!(
        seen(layered("/BaseState 9 0 R /OFF [7 0 R]", OCG, &[]), 7),
        (
            String::from("false"),
            sorted(vec!["pdf.missing_object", "pdf.by_standard"])
        ),
        "/BaseState missing, /OFF names 7"
    );
    assert_eq!(
        seen(layered("/BaseState 9 0 R", OCG, &[]), 7),
        (String::from("true"), vec!["pdf.missing_object"]),
        "/BaseState missing, no /OFF"
    );
    // OCMD 8 with `/P 9 0 R`: AnyOn over `/OCGs [7 0 R]`.
    let ocmd = [(8, "<< /Type /OCMD /OCGs [7 0 R] /P 9 0 R >>")];
    assert_eq!(
        seen(layered("/OFF [7 0 R]", OCG, &ocmd), 8),
        (
            String::from("false"),
            sorted(vec!["pdf.missing_object", "pdf.by_standard"])
        ),
        "OCMD /P missing, 7 in /OFF"
    );
    assert_eq!(
        seen(layered("", OCG, &ocmd), 8),
        (String::from("true"), vec!["pdf.missing_object"]),
        "OCMD /P missing, 7 not in /OFF"
    );
    // A print `/AS` entry over OCG 7 in `/OFF`: as OCG 7 without `/Usage`.
    let print = "/OFF [7 0 R] /AS [<< /Event /Print /Category [/Print] /OCGs [7 0 R] >>]";
    let (value, codes) = seen(layered(print, OCG, &[]), 7);
    assert_eq!(
        value, "true",
        "the control: no /Usage is ON in a print /AS entry"
    );
    for usage in [
        "/Usage {}",
        "/Usage << /Print {} >>",
        "/Usage << /Print << /PrintState {} >> >>",
    ] {
        for (value_of, extra) in [("null", None), ("9 0 R", Some("pdf.missing_object"))] {
            let ocg = format!(
                "<< /Type /OCG /Name (L) {} >>",
                usage.replace("{}", value_of)
            );
            let mut want = codes.clone();
            want.extend(extra);
            assert_eq!(
                seen(layered(print, &ocg, &[]), 7),
                (value.clone(), sorted(want)),
                "{usage} with {value_of}"
            );
        }
    }
    // An OCMD whose `/OCGs` is one group reads that group's `/PrintState`: missing, it is the
    // OCMD over OCG 7 without `/Usage`, plus one `pdf.missing_object`.
    let single = [(8, "<< /Type /OCMD /OCGs 7 0 R >>")];
    let (value, mut codes) = seen(layered("", OCG, &single), 8);
    codes.push("pdf.missing_object");
    let usage = "<< /Type /OCG /Name (L) /Usage << /Print << /PrintState 9 0 R >> >> >>";
    assert_eq!(
        seen(layered("", usage, &single), 8),
        (value, sorted(codes)),
        "OCMD /OCGs 7 0 R, /PrintState missing"
    );
}

/// S1-102 P2, M1: a document for drawing and reporting, with the gs reading.
fn open_gs(bytes: Vec<u8>) -> Result<Document, ifpdf_model::Error> {
    Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
}

/// The texts of the warnings with the code `code`.
fn texts<'a>(warnings: &'a [Warning], code: &str) -> Vec<&'a str> {
    warnings
        .iter()
        .filter(|warning| warning.code == code)
        .map(|warning| warning.text.as_str())
        .collect()
}

/// How many `pdf.gs_repair`, `pdf.missing_object`, `pdf.by_standard` and `pdf.beyond_gs` notes
/// `warnings` hold.
fn item_notes(warnings: &[Warning]) -> [usize; 4] {
    [
        "pdf.gs_repair",
        "pdf.missing_object",
        "pdf.by_standard",
        "pdf.beyond_gs",
    ]
    .map(|code| texts(warnings, code).len())
}

/// The S1-102 P3 note of an array read beyond gs: `count` as "1 null item" or "N null items".
fn beyond(array: &str, count: &str, first: usize) -> String {
    format!(
        "{array}: {count} skipped, the first at index {first}; the items after it are read, gs \
         reads none of them"
    )
}

/// The S1-102 P3 note of a tree whose pages follow a hole.
const TREE_NOTE: &str = "page tree: pages follow a node whose /Count counts a skipped /Kids item: \
                         they are numbered by the pages found, gs numbers them by /Count";

/// The object numbers of the notes with the code `code`, in order.
fn noted(warnings: &[Warning], code: &str) -> Vec<u32> {
    warnings
        .iter()
        .filter(|warning| warning.code == code)
        .filter_map(|warning| warning.object.map(|id| id.num))
        .collect()
}

/// Annotations 5 and 13 (a link each) on the page with `/Annots {annots}`; 9 is a free entry of
/// generation 1, 12 a free entry of generation 0.
fn annots_doc(annots: &str) -> Vec<u8> {
    let link = "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] >>";
    doc(
        "",
        "",
        &format!("/Resources << >> /Annots {annots}"),
        &[(5, link), (13, link)],
    )
}

/// The print entry of `/AS` for the OCG 7.
const ENTRY: &str = "<< /Event /Print /OCGs [7 0 R] /Category [/Print] >>";

/// An OCG 7 that is ON by `/D` and OFF when the print entry of `/AS` applies.
fn as_doc(d: &str) -> Vec<u8> {
    let ocg = "<< /Type /OCG /Name (L) /Usage << /Print << /PrintState /OFF >> >> >>";
    layered(d, ocg, &[])
}

/// A page 3 with `/Contents {contents}` over the streams 4 and 5; 9 is a free entry.
fn contents_doc(contents: &str) -> Vec<u8> {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        (
            3,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents {contents} >>"
            ),
        ),
    ]);
    list.push((4, stream("", MARK)));
    list.push((5, stream("", MARK)));
    build("1.7", &list, "", &[FREE])
}

/// The page tree shapes of the measures `s1102_p2_kids` and `s1102_p3_kids`: the root 2 with the
/// keys `root`, the pages 3, 10 and 13, and the nodes 11 and 14 with the keys `node` and `other`
/// if any; 9 is a free entry.
fn tree_doc(root: &str, node: Option<&str>, other: Option<&str>) -> Vec<u8> {
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >>";
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, &format!("<< /Type /Pages {root} >>")),
        (3, page),
        (10, page),
        (13, page),
    ]);
    if let Some(node) = node {
        list.push((11, format!("<< /Type /Pages /Parent 2 0 R {node} >>")));
    }
    if let Some(other) = other {
        list.push((14, format!("<< /Type /Pages /Parent 2 0 R {other} >>")));
    }
    list.push((4, stream("", MARK)));
    build("1.7", &list, "", &[FREE])
}

/// The object numbers of the pages in order, or the refusal text of the open.
fn pages_of(bytes: Vec<u8>) -> Result<(Vec<u32>, Vec<Warning>), String> {
    let doc = open_gs(bytes).map_err(|error| error.message)?;
    let numbers: Vec<u32> = (1..=doc.page_count())
        .map(|number| {
            let page = doc.page(number).expect("a page").expect("the page reads");
            page.id().expect("an indirect page").num
        })
        .collect();
    Ok((numbers, doc.warnings().to_vec()))
}

/// S1-102 P2 and P3, M1: under the gs reading a null item of `/Annots`, `/AS`, `/OutputIntents`,
/// `/Contents` and `/Kids` (a direct null, a reference to a free entry, to a number outside the
/// table or to a number in use with another generation) is read by the rule of its array, with at
/// most one note of each code per array read; in `/Contents` and `/Kids` the items after a null
/// item are read, with `pdf.beyond_gs` where gs reads none of them, and the pages are the leaves
/// found; the default reading keeps its texts; a document with the gs reading refuses edits and
/// transfers.
#[test]
fn null_items_under_the_gs_reading() {
    // /Annots: skipped wherever they stand, one note per code for four null items.
    let doc = open_gs(annots_doc("[null 5 0 R null 9 0 R 12 0 R 13 0 R]")).expect("opens");
    let read = first(&doc).annotations().expect("annotations");
    assert_eq!(read.value.len(), 2);
    assert_eq!(
        item_notes(&read.warnings),
        [1, 1, 0, 0],
        "{:?}",
        read.warnings
    );
    let repair = texts(&read.warnings, "pdf.gs_repair")[0];
    assert!(
        repair.contains("4 null items skipped, the first at index 0"),
        "{repair}"
    );
    let missing = texts(&read.warnings, "pdf.missing_object")[0];
    assert!(
        missing.contains("missing object 9 0") && missing.contains("1 more item"),
        "{missing}"
    );
    // Another generation: null by the standard, not as gs.
    let doc = open_gs(annots_doc("[5 0 R 13 1 R]")).expect("opens");
    let read = first(&doc).annotations().expect("annotations");
    assert_eq!(read.value.len(), 1);
    assert_eq!(
        item_notes(&read.warnings),
        [0, 1, 1, 0],
        "{:?}",
        read.warnings
    );

    // /AS: the later entry applies; `pdf.by_standard` only for a number outside the table that
    // stands before an entry, where gs applies no later entry.
    let seen = |d: String| {
        let doc = open_gs(as_doc(&d)).expect("opens");
        let out = group_seen(&doc, 7);
        (out.value.clone(), item_notes(&out.warnings))
    };
    let (applied, _) = seen(format!("/AS [{ENTRY}]"));
    let (idle, _) = seen(String::new());
    assert_ne!(applied, idle);
    for (items, notes) in [
        (format!("null {ENTRY}"), [1, 0, 0, 0]),
        (format!("9 0 R {ENTRY}"), [1, 1, 0, 0]),
        (format!("500 0 R {ENTRY}"), [0, 1, 1, 0]),
        (format!("{ENTRY} 500 0 R"), [1, 1, 0, 0]),
    ] {
        let (value, found) = seen(format!("/AS [{items}]"));
        assert_eq!(value, applied, "{items}");
        assert_eq!(found, notes, "{items}");
    }

    // /OutputIntents: the null item gives no intent and one note.
    let one = "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) >>";
    let catalog = format!("/OutputIntents [null {one}]");
    let doc = open_gs(self::doc(&catalog, "", "/Resources << >>", &[])).expect("opens");
    let read = doc.output_intents().expect("output intents");
    assert_eq!(read.value.len(), 1);
    assert_eq!(
        item_notes(&read.warnings),
        [1, 0, 0, 0],
        "{:?}",
        read.warnings
    );

    // /Contents: every null item is skipped and every stream is read in array order; the note
    // is `pdf.gs_repair` when no stream follows the first null item, `pdf.beyond_gs` otherwise.
    let contents = |items: &str| {
        let doc = open_gs(contents_doc(items)).expect("opens");
        let read = first(&doc).contents().expect(items);
        let ids: Vec<u32> = read
            .value
            .iter()
            .filter_map(|s| s.id())
            .map(|id| id.num)
            .collect();
        let texts: Vec<String> = texts(&read.warnings, "pdf.beyond_gs")
            .into_iter()
            .map(String::from)
            .collect();
        (ids, item_notes(&read.warnings), texts)
    };
    let one = |count: &str, first: usize| vec![beyond("/Contents", count, first)];
    for (items, streams, notes, text) in [
        ("[4 0 R null null]", vec![4], [1, 0, 0, 0], vec![]),
        ("[null]", vec![], [1, 0, 0, 0], vec![]),
        ("[null 4 0 R]", vec![4], [0, 0, 0, 1], one("1 null item", 0)),
        (
            "[4 0 R 9 0 R 5 0 R null]",
            vec![4, 5],
            [0, 1, 0, 1],
            one("2 null items", 1),
        ),
        // The stream after the null item is a repeat.
        (
            "[4 0 R null 4 0 R]",
            vec![4, 4],
            [0, 0, 0, 1],
            one("1 null item", 1),
        ),
        // Another generation: gs does not stop at it.
        ("[4 0 R 5 1 R 5 0 R]", vec![4, 5], [0, 1, 1, 0], vec![]),
    ] {
        assert_eq!(contents(items), (streams, notes, text), "{items}");
    }

    // /Kids: every null item is skipped, the pages are the leaves found in `/Kids` order. Each
    // row: the pages, the four note counts, the nodes of the `pdf.gs_repair` notes, the nodes of
    // the `pdf.beyond_gs` array notes, and whether the tree note is written.
    let node = Some("/Kids [3 0 R null] /Count 1");
    let hole = Some("/Kids [3 0 R null] /Count 2");
    type KidsRow = (
        &'static str,
        &'static str,
        Option<&'static str>,
        Option<&'static str>,
        Vec<u32>,
        [usize; 4],
        Vec<u32>,
        Vec<u32>,
        bool,
    );
    let rows: Vec<KidsRow> = vec![
        // The trees gs reads as the engine does (S1-102 P2).
        (
            "kids_m_last",
            "/Kids [3 0 R 9 0 R] /Count 2",
            None,
            None,
            vec![3],
            [1, 1, 0, 0],
            vec![2],
            vec![],
            false,
        ),
        (
            "kids_n_last_c1",
            "/Kids [3 0 R null] /Count 1",
            None,
            None,
            vec![3],
            [1, 0, 0, 0],
            vec![2],
            vec![],
            false,
        ),
        (
            "kids_nest_last_c",
            "/Kids [11 0 R 10 0 R] /Count 2",
            node,
            None,
            vec![3, 10],
            [1, 0, 0, 0],
            vec![11],
            vec![],
            false,
        ),
        (
            "kids_nest_end",
            "/Kids [10 0 R 11 0 R] /Count 3",
            hole,
            None,
            vec![10, 3],
            [1, 0, 0, 0],
            vec![11],
            vec![],
            false,
        ),
        (
            "kids_g_last",
            "/Kids [3 0 R 10 1 R] /Count 2",
            None,
            None,
            vec![3],
            [0, 1, 1, 0],
            vec![],
            vec![],
            false,
        ),
        // An item after a null item, no hole: the array note only.
        (
            "kids_nest_mid_c",
            "/Kids [11 0 R 10 0 R] /Count 3",
            Some("/Kids [3 0 R null 13 0 R] /Count 2"),
            None,
            vec![3, 13, 10],
            [0, 0, 0, 1],
            vec![],
            vec![11],
            false,
        ),
        // A page after a hole, no item after the null item: the tree note only.
        (
            "kids_nest_last",
            "/Kids [11 0 R 10 0 R] /Count 3",
            hole,
            None,
            vec![3, 10],
            [1, 0, 0, 1],
            vec![11],
            vec![],
            true,
        ),
        // A node with a skipped item stands twice: walked once, one note.
        (
            "rep_tail",
            "/Kids [11 0 R 11 0 R] /Count 2",
            node,
            None,
            vec![3, 3],
            [1, 0, 0, 0],
            vec![11],
            vec![],
            false,
        ),
        // The item after the null item is a repeat.
        (
            "rep_null",
            "/Kids [3 0 R null 3 0 R] /Count 2",
            None,
            None,
            vec![3, 3],
            [0, 0, 0, 1],
            vec![],
            vec![2],
            false,
        ),
        // Null items in two nodes: a collector each.
        (
            "two_tail",
            "/Kids [11 0 R null] /Count 1",
            node,
            None,
            vec![3],
            [2, 0, 0, 0],
            vec![11, 2],
            vec![],
            false,
        ),
        (
            "two_sib",
            "/Kids [11 0 R 14 0 R] /Count 3",
            node,
            Some("/Kids [null 10 0 R 13 0 R] /Count 2"),
            vec![3, 10, 13],
            [1, 0, 0, 1],
            vec![11],
            vec![14],
            false,
        ),
        // A `/Count` above the leaves found, above a node with a skipped item; no page follows.
        (
            "over_root",
            "/Kids [11 0 R 10 0 R] /Count 5",
            node,
            None,
            vec![3, 10],
            [1, 0, 0, 0],
            vec![11],
            vec![],
            false,
        ),
        // The surplus stands at node 14, one node above the null item; a page follows.
        (
            "over_mid",
            "/Kids [14 0 R 10 0 R] /Count 4",
            node,
            Some("/Kids [11 0 R] /Count 3"),
            vec![3, 10],
            [1, 0, 0, 1],
            vec![11],
            vec![],
            true,
        ),
        // Another generation: skipped by the standard; gs reads the object, so no code that
        // says where gs stops, and a surplus it explains is no hole.
        (
            "g_mid",
            "/Kids [3 0 R 10 1 R 13 0 R] /Count 3",
            None,
            None,
            vec![3, 13],
            [0, 1, 1, 0],
            vec![],
            vec![],
            false,
        ),
        (
            "g_hole",
            "/Kids [11 0 R 10 0 R] /Count 3",
            Some("/Kids [3 0 R 13 1 R] /Count 2"),
            None,
            vec![3, 10],
            [0, 1, 1, 0],
            vec![],
            vec![],
            false,
        ),
    ];
    for (name, root, node, other, pages, notes, repaired, arrays, tree) in rows {
        let (found, warnings) = pages_of(tree_doc(root, node, other)).expect(name);
        assert_eq!(found, pages, "{name}");
        assert_eq!(item_notes(&warnings), notes, "{name}: {warnings:?}");
        assert_eq!(noted(&warnings, "pdf.gs_repair"), repaired, "{name}");
        let (tree_notes, array_notes): (Vec<&Warning>, Vec<&Warning>) = warnings
            .iter()
            .filter(|warning| warning.code == "pdf.beyond_gs")
            .partition(|warning| warning.text == TREE_NOTE);
        let at: Vec<u32> = array_notes
            .iter()
            .filter_map(|warning| warning.object.map(|id| id.num))
            .collect();
        assert_eq!(at, arrays, "{name}: {array_notes:?}");
        for note in array_notes {
            assert!(note.text.starts_with("/Kids: "), "{name}: {}", note.text);
        }
        let roots: Vec<u32> = tree_notes
            .iter()
            .filter_map(|warning| warning.object.map(|id| id.num))
            .collect();
        let expected = if tree { vec![2] } else { vec![] };
        assert_eq!(roots, expected, "{name}");
    }
    for (name, root, refusal) in [
        (
            "below",
            "/Kids [3 0 R null 10 0 R] /Count 1",
            "node /Count 1 is below the number of its leaves 2 (a /Kids item is skipped at or \
             below the node)",
        ),
        (
            "kids_n_only",
            "/Kids [null] /Count 1",
            "no pages in the page tree",
        ),
    ] {
        let found = pages_of(tree_doc(root, None, None)).map(|(pages, _)| pages);
        assert_eq!(found, Err(String::from(refusal)), "{name}");
    }

    // The default reading keeps its texts.
    let out = group_seen(&open(as_doc(&format!("/AS [null {ENTRY}]"))), 7);
    assert_eq!(
        out.value,
        format!("{:?}", "refusal: /AS item is not a dictionary: null")
    );
    let default = open(self::doc(&catalog, "", "/Resources << >>", &[]));
    let refusal = default.output_intents().expect_err("a refusal").message;
    assert_eq!(refusal, "/OutputIntents item is not a dictionary: null");

    // A document with the gs reading is for drawing and reporting: three write paths, three
    // guards.
    let guard = "the document is opened with the gs reading, for drawing and reporting: edits \
                 and transfers are not supported";
    let refused = |error: ifpdf_model::Error| {
        assert_eq!(error.kind, ErrorKind::Unsupported);
        assert_eq!(error.message, guard);
    };
    let control = || annots_doc("[5 0 R 13 0 R]");
    let mut doc = open_gs(control()).expect("opens");
    refused(
        doc.batch(|batch| batch.add(Put::Object(Object::Null)))
            .expect_err("batch"),
    );
    // Two pages: the removal of one passes the argument checks and reaches `edit_pages`.
    let mut two = open_gs(tree_doc("/Kids [3 0 R 10 0 R] /Count 2", None, None)).expect("opens");
    refused(two.remove_pages(&[1]).expect_err("edit_pages"));
    let mut target = open(control());
    refused(
        Transfer::new(&doc)
            .pages(&mut target, &[1], 1)
            .expect_err("transfer"),
    );
    // A save refuses without any edit: the guard is keyed on the reading.
    refused(doc.save(&SaveOptions::default()).expect_err("save"));
    // A drawing copy: the edit passes, the write exits stay closed.
    doc.edits_for_drawing();
    doc.batch(|batch| batch.add(Put::Object(Object::Null)))
        .expect("an edit of a drawing copy");
    refused(
        doc.save(&SaveOptions::default())
            .expect_err("save of a drawing copy"),
    );
    refused(
        Transfer::new(&doc)
            .pages(&mut target, &[1], 1)
            .expect_err("transfer from a drawing copy"),
    );
}

/// S1-119: page 3 in the `/Kids` of the nodes 11, 12 and 13 (`objs3` of `s1119_more_gen.py`): the
/// root `/Kids` and `/Count` `kids` and keys `root`, the node keys `nodes`, the page keys `page`;
/// the forms 5, 6 and 7 and the bodies `extra`.
fn objs3(kids: &str, root: &str, nodes: [&str; 3], page: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let form = |mark: &str| stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", mark);
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, &format!("<< /Type /Pages {kids} {root} >>")),
        (
            3,
            &format!("<< /Type /Page /Parent 11 0 R {page} /Contents 4 0 R >>"),
        ),
    ]);
    list.push((4, stream("", MARK)));
    list.push((5, form(MARK)));
    list.push((6, form(MARK)));
    list.push((7, form(MARK)));
    for (number, keys) in [11, 12, 13].into_iter().zip(nodes) {
        list.push((
            number,
            format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 {keys} >>"),
        ));
    }
    list.extend(objects(extra));
    build("1.7", &list, "", &[FREE])
}

/// The three-node shape with the root `/Kids [11 0 R 12 0 R 13 0 R] /Count 3`.
fn rp3(root: &str, nodes: [&str; 3], page: &str) -> Vec<u8> {
    let kids = "/Kids [11 0 R 12 0 R 13 0 R] /Count 3";
    objs3(kids, root, nodes, page, &[])
}

/// The node 13 holding the pages `pages` in the `/Kids` of the nodes 11 and 12 (`rn_media` of
/// `s1119_more_gen.py`, `rn2_media` of `s1119_rev_gen.py`): the root `/MediaBox [0 0 100 60]`,
/// the node 12 `/MediaBox [0 0 60 100]`; the pages 3 and 5 have no `/MediaBox`.
fn node_twice(pages: &[u32]) -> Vec<u8> {
    let kids: Vec<String> = pages.iter().map(|page| format!("{page} 0 R")).collect();
    let (kids, count) = (kids.join(" "), pages.len());
    let page = "<< /Type /Page /Parent 13 0 R /Resources << >> /Contents 4 0 R >>";
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            &format!(
                "<< /Type /Pages /Kids [11 0 R 12 0 R] /Count {} /MediaBox [0 0 100 60] >>",
                2 * count
            ),
        ),
        (3, page),
        (5, page),
        (
            11,
            &format!("<< /Type /Pages /Parent 2 0 R /Kids [13 0 R] /Count {count} >>"),
        ),
        (
            12,
            &format!(
                "<< /Type /Pages /Parent 2 0 R /Kids [13 0 R] /Count {count} /MediaBox [0 0 60 100] >>"
            ),
        ),
        (
            13,
            &format!("<< /Type /Pages /Parent 11 0 R /Kids [{kids}] /Count {count} >>"),
        ),
    ]);
    list.push((4, stream("", MARK)));
    build("1.7", &list, "", &[])
}

/// The width and height of each page `numbers` of `doc`.
fn sizes(doc: &Document, numbers: &[usize]) -> Vec<(f64, f64)> {
    numbers
        .iter()
        .map(|&number| {
            let page = doc.page(number).expect("a page").expect("the page reads");
            let media = page.media_box();
            (media.right - media.left, media.top - media.bottom)
        })
        .collect()
}

/// The rotation of each page `numbers` of `doc`.
fn rotations(doc: &Document, numbers: &[usize]) -> Vec<u16> {
    numbers
        .iter()
        .map(|&number| doc.page(number).expect("a page").expect("reads").rotate())
        .collect()
}

/// T1, D1 (S1-119): under the gs reading a page object standing more than once, an inheritable
/// attribute differing on its paths, takes per occurrence the value of the first occurrence in the
/// run whose own path gives one (`s1119_more`, `s1119_rev`: gs code, dims and raster).
#[test]
fn repeated_page_takes_the_first_value_of_the_run() {
    const WIDE: (f64, f64) = (100.0, 60.0);
    const TALL: (f64, f64) = (60.0, 100.0);
    let own = "/Resources << >>";
    let boxes = [
        "/MediaBox [0 0 100 60]",
        "/MediaBox [0 0 60 100]",
        "/MediaBox [0 0 80 80]",
    ];
    // rp3_media: the first occurrence of the run stores its node's box.
    let mut doc = open_gs(rp3("", boxes, own)).expect("rp3_media opens");
    assert_eq!(sizes(&doc, &[1, 2, 3]), [WIDE; 3]);
    let notes = texts(doc.warnings(), "pdf.gs_repair");
    assert_eq!(
        notes,
        [
            "page tree: object 3 0 stands more than once and /MediaBox differs on its paths: each \
             occurrence takes the value of the first occurrence in the run whose path gives one, \
             as gs does"
        ]
    );
    doc.set_run(&[2, 3]);
    assert_eq!(sizes(&doc, &[2, 3]), [TALL; 2]);
    doc.set_run(&[3]);
    assert_eq!(sizes(&doc, &[3]), [(80.0, 80.0)]);

    // rp3_rot: a path with no /Rotate gives no value; rp3_rot0: an explicit 0 is a value.
    let wide = "/MediaBox [0 0 100 60]";
    let mut doc = open_gs(rp3(wide, ["", "/Rotate 90", "/Rotate 180"], own)).expect("rp3_rot");
    assert_eq!(rotations(&doc, &[1, 2, 3]), [0, 90, 90]);
    doc.set_run(&[1, 3]);
    assert_eq!(rotations(&doc, &[1, 3]), [0, 180]);
    let doc = open_gs(rp3(wide, ["/Rotate 0", "/Rotate 90", "/Rotate 180"], own)).expect("rot0");
    assert_eq!(rotations(&doc, &[1, 2, 3]), [0, 0, 0]);

    // rp3_res: the resources of node 11 on every occurrence.
    let res = |form: u32| format!("/Resources << /XObject << /X0 {form} 0 R >> >>");
    let nodes = [res(5), res(6), res(7)];
    let nodes = [nodes[0].as_str(), nodes[1].as_str(), nodes[2].as_str()];
    let doc = open_gs(rp3("/MediaBox [0 0 100 100]", nodes, "")).expect("rp3_res");
    for number in [1, 2, 3] {
        let page = doc.page(number).expect("a page").expect("reads");
        let form = match page.resources().dict().get(b"XObject") {
            Some(Object::Dict(xobjects)) => xobjects.get(b"X0").and_then(Object::as_ref_id),
            _ => None,
        };
        assert_eq!(form.map(|id| id.num), Some(5), "rp3_res page {number}");
    }

    // rn_media, rn2_media: a node standing twice; the value is stored per page object.
    let doc = open_gs(node_twice(&[3])).expect("rn_media");
    assert_eq!(sizes(&doc, &[1, 2]), [WIDE; 2]);
    let mut doc = open_gs(node_twice(&[3, 5])).expect("rn2_media");
    assert_eq!(noted(doc.warnings(), "pdf.gs_repair"), [3, 5]);
    doc.set_run(&[2, 3]);
    assert_eq!(sizes(&doc, &[2, 3]), [WIDE, TALL]);
}

/// S1-119 `rp_<attr>_p<N>` (`tree` of `s1119_gen.py`): page 3 stands in the `/Kids` of the nodes 11
/// and 12 under the root 2 (`/Kids [11 0 R 12 0 R] /Count 2`): the root keys `root`, the node keys
/// `n11` and `n12`, the page keys `page`; 5 and 6 are forms (the LL and UR forms there).
fn rp(root: &str, n11: &str, n12: &str, page: &str) -> Vec<u8> {
    let node =
        |keys: &str| format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 {keys} >>");
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100]";
    let list = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (
            2,
            format!("<< /Type /Pages /Kids [11 0 R 12 0 R] /Count 2 {root} >>"),
        ),
        (3, format!("<< /Type /Page {page} /Contents 4 0 R >>")),
        (4, stream("", MARK)),
        (5, stream(form, MARK)),
        (6, stream(form, MARK)),
        (11, node(n11)),
        (12, node(n12)),
    ];
    build("1.7", &list, "", &[])
}

/// The object `/X0` of the page resources names, per page `numbers`.
fn forms(doc: &Document, numbers: &[usize]) -> Vec<Option<u32>> {
    numbers
        .iter()
        .map(|&number| {
            let page = doc.page(number).expect("a page").expect("the page reads");
            match page.resources().dict().get(b"XObject") {
                Some(Object::Dict(xobjects)) => xobjects
                    .get(b"X0")
                    .and_then(Object::as_ref_id)
                    .map(|id| id.num),
                _ => None,
            }
        })
        .collect()
}

/// The `pdf.gs_repair` note of a page object 3 whose `/{key}` differs on its paths (S1-119 D1).
fn repeat_note(key: &str) -> String {
    format!(
        "page tree: object 3 0 stands more than once and /{key} differs on its paths: each \
         occurrence takes the value of the first occurrence in the run whose path gives one, as gs \
         does"
    )
}

/// T1 (S1-134 D1): under the default reading a page object standing more than once, an
/// inheritable attribute differing on its paths, opens with one note per object and key and reads
/// the value of the run (S1-119 `measurements.md`: `rp_media_p12`, `rp_res_p11`, `rn_media`); an
/// edit of an occurrence still refuses.
#[test]
fn repeated_page_reads_the_run_under_the_default_reading() {
    const WIDE: (f64, f64) = (100.0, 60.0);
    const TALL: (f64, f64) = (60.0, 100.0);
    let res = |form: u32| format!("/Resources << /XObject << /X0 {form} 0 R >> >>");
    // rp_media_p12: node 11 gives 100 x 60, node 12 60 x 100; the run of all pages stores 100 x 60.
    let mut doc = open(rp(
        "",
        "/MediaBox [0 0 100 60]",
        "/MediaBox [0 0 60 100]",
        "/Parent 12 0 R /Resources << >>",
    ));
    assert_eq!(
        texts(doc.warnings(), "pdf.gs_repair"),
        [repeat_note("MediaBox")]
    );
    assert_eq!(sizes(&doc, &[1, 2]), [WIDE; 2]);
    doc.set_run(&[2]);
    assert_eq!(sizes(&doc, &[2]), [TALL]);
    let refusal = doc
        .remove_pages(&[1])
        .expect_err("an occurrence is not edited");
    assert!(
        refusal
            .message
            .contains("stands in the tree more than once"),
        "{}",
        refusal.message
    );

    // rp_res_p11: the LL form of node 11 on both pages; page 2 alone reads node 12's UR form.
    let mut doc = open(rp(
        "/MediaBox [0 0 100 100]",
        &res(5),
        &res(6),
        "/Parent 11 0 R",
    ));
    assert_eq!(
        texts(doc.warnings(), "pdf.gs_repair"),
        [repeat_note("Resources")]
    );
    assert_eq!(forms(&doc, &[1, 2]), [Some(5), Some(5)]);
    doc.set_run(&[2]);
    assert_eq!(forms(&doc, &[2]), [Some(6)]);

    // rn_media: node 13 stands under the nodes 11 and 12; the page reads the root's box first.
    let mut doc = open(node_twice(&[3]));
    assert_eq!(
        texts(doc.warnings(), "pdf.gs_repair"),
        [repeat_note("MediaBox")]
    );
    assert_eq!(sizes(&doc, &[1, 2]), [WIDE; 2]);
    doc.set_run(&[2]);
    assert_eq!(sizes(&doc, &[2]), [TALL]);
}

/// The pages 3 (the keys `first`), 10 (`/MediaBox {middle}`) and 13 (`/MediaBox [0 0 60 100]`)
/// under the root 2 with the keys `root` (`mi_<shape>_mid`, `mi_root` of `s1119_more_gen.py`).
fn three(root: &str, first: &str, middle: &str) -> Vec<u8> {
    let page = |keys: &str| {
        format!("<< /Type /Page /Parent 2 0 R {keys} /Resources << >> /Contents 4 0 R >>")
    };
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            &format!("<< /Type /Pages /Kids [3 0 R 10 0 R 13 0 R] /Count 3 {root} >>"),
        ),
    ]);
    list.push((3, page(first)));
    list.push((10, page(&format!("/MediaBox {middle}"))));
    list.push((13, page("/MediaBox [0 0 60 100]")));
    list.push((4, stream("", MARK)));
    build("1.7", &list, "", &[FREE])
}

/// Page 3 in the `/Kids` of the nodes 11 and 12 with the keys `first` and `second` (`two` of
/// `s1119_rev_gen.py`); the page has no `/MediaBox`.
fn two_nodes(first: &str, second: &str) -> Vec<u8> {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [11 0 R 12 0 R] /Count 2 >>"),
        (
            3,
            "<< /Type /Page /Parent 11 0 R /Resources << >> /Contents 4 0 R >>",
        ),
        (
            11,
            &format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 {first} >>"),
        ),
        (
            12,
            &format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 {second} >>"),
        ),
    ]);
    list.push((4, stream("", MARK)));
    build("1.7", &list, "", &[FREE])
}

/// The pages `skipped_by_gs` names among the first `count`, and the text of the first note.
fn skipped(doc: &Document, count: usize) -> (Vec<usize>, Option<String>) {
    let notes: Vec<(usize, Warning)> = (1..=count)
        .filter_map(|number| doc.skipped_by_gs(number).map(|note| (number, note)))
        .collect();
    let text = notes.first().map(|(_, note)| note.text.clone());
    (notes.into_iter().map(|(number, _)| number).collect(), text)
}

/// The refusal text of the page `number`.
fn page_refusal(doc: &Document, number: usize) -> String {
    doc.page(number)
        .expect("a page")
        .expect_err("a refusal")
        .message
}

/// T1, D2 and D3 (S1-119): under the gs reading a `/MediaBox` with an item that is a direct `null`
/// or refers to an undefined object names a page gs does not draw (`mi_*`, `rp_mi_*`: gs draws no
/// such page, code 0); such a `/CropBox` item gives the MediaBox (`cb_*`: gs draws at the
/// MediaBox). Unmeasured shapes keep the refusal of the default reading.
#[test]
fn null_box_items_under_the_gs_reading() {
    let wide = "/MediaBox [0 0 100 100]";
    // mi_n_mid, mi_root: the bad page only; the page itself still refuses.
    let doc = open_gs(three("", wide, "[0 0 null 60]")).expect("mi_n_mid");
    let (pages, text) = skipped(&doc, 3);
    assert_eq!(pages, [2]);
    assert_eq!(
        text.as_deref(),
        Some(
            "page 2: /MediaBox item 2 is null or refers to an undefined object: the page is not \
             drawn, as gs does"
        )
    );
    assert_eq!(page_refusal(&doc, 2), "/MediaBox item is not a number");
    let doc = open_gs(three("/MediaBox [0 0 100 null]", "", "[0 0 60 100]")).expect("mi_root");
    assert_eq!(skipped(&doc, 3).0, [1]);

    // rp_mi_first: the stored box counts, not the own path.
    let mut doc = open_gs(two_nodes(
        "/MediaBox [0 0 null 60]",
        "/MediaBox [0 0 60 100]",
    ))
    .expect("rp_mi_first");
    assert_eq!(skipped(&doc, 2).0, [1, 2]);
    doc.set_run(&[2]);
    assert_eq!(doc.skipped_by_gs(2), None);
    assert_eq!(sizes(&doc, &[2]), [(60.0, 100.0)]);

    // cb_n, cb_b: the MediaBox with one note; a /CropBox above the entry keeps the refusal.
    for item in ["null", "99 0 R"] {
        let crop = format!("/CropBox [0 0 {item} 60]");
        let doc = open_gs(self::doc("", "", &crop, &[])).expect("cb");
        let page = first(&doc);
        assert_eq!(page.crop_box(), page.media_box(), "{item}");
        assert_eq!(
            texts(page.warnings(), "pdf.gs_repair"),
            [
                "/CropBox item 2 is null or refers to an undefined object: the media box is used, as gs does"
            ],
            "{item}"
        );
        let above = self::doc("", "/CropBox [0 0 100 100]", &crop, &[]);
        let refusal = page_refusal(&open(above.clone()), 1);
        assert_eq!(page_refusal(&open_gs(above).expect("opens"), 1), refusal);
        // The default reading keeps its refusal.
        let default = page_refusal(&open(self::doc("", "", &crop, &[])), 1);
        assert!(default.starts_with("/CropBox item "), "{default}");
    }

    // An item of another type, written as null in the open view: the refusal of the default
    // reading, no page skipped.
    let doc = open_gs(three("", wide, "[0 0 (x) 60]")).expect("opens");
    assert_eq!(skipped(&doc, 3).0, Vec::<usize>::new());
    let default = open(three("", wide, "[0 0 (x) 60]"));
    assert_eq!(page_refusal(&doc, 2), page_refusal(&default, 2));
    let crop = "/CropBox [0 0 (x) 60]";
    let refusal = page_refusal(&open(self::doc("", "", crop, &[])), 1);
    let doc = open_gs(self::doc("", "", crop, &[])).expect("opens");
    assert_eq!(page_refusal(&doc, 1), refusal);

    // A D3 item on a page whose /CropBox differs on its paths: unmeasured, the page refusal.
    let doc = open_gs(two_nodes(
        &format!("{wide} /CropBox [0 0 null 60]"),
        &format!("{wide} /CropBox [0 0 60 60]"),
    ))
    .expect("opens");
    for number in [1, 2] {
        assert_eq!(page_refusal(&doc, number), "/CropBox item is not a number");
    }

    // The default reading: no page skipped.
    let doc = open(three("", wide, "[0 0 null 60]"));
    assert_eq!(doc.skipped_by_gs(2), None);
}

/// S1-119 D4: a document with the stop variant of the gs reading.
fn open_stop(bytes: Vec<u8>) -> Result<Document, ifpdf_model::Error> {
    Document::open_gs_reading_stop(Bytes::from(bytes), &Limits::default(), Repair::off())
}

/// The tail of a refusal under the stop variant.
const STOP: &str = "; gs stops on it under -dPDFSTOPONERROR";

/// T1, D4 (S1-119): under the stop variant a null item of `/Kids` and `/Contents` refuses as in the
/// default reading, with the tail (gs exits 1, `kids_*`, `ci_*`); `/AS` and a repeated page read
/// as under the gs reading (gs exits 0, `as_m_then`, `rp3_*`); a page gs does not draw refuses
/// (gs exits 1 on `mi_*`). A view rebuilt after an edit keeps the run.
#[test]
fn stop_variant_of_the_gs_reading() {
    let kids = || tree_doc("/Kids [3 0 R null 10 0 R] /Count 2", None, None);
    let default = Document::open(Bytes::from(kids()), &Limits::default())
        .expect_err("refused")
        .message;
    let stop = open_stop(kids()).expect_err("kids_n_mid refuses").message;
    assert_eq!(stop, format!("{default}{STOP}"));

    let contents = || contents_doc("[4 0 R null 5 0 R]");
    let default = first(&open(contents()))
        .contents()
        .expect_err("refused")
        .message;
    let doc = open_stop(contents()).expect("ci_n_mid opens");
    let stop = first(&doc).contents().expect_err("refused").message;
    assert_eq!(stop, format!("{default}{STOP}"));

    let layered = || as_doc(&format!("/AS [9 0 R {ENTRY}]"));
    let gs = group_seen(&open_gs(layered()).expect("opens"), 7).value;
    let doc = open_stop(layered()).expect("as_m_then opens");
    assert_eq!(group_seen(&doc, 7).value, gs);

    let own = "/Resources << >>";
    let boxes = [
        "/MediaBox [0 0 100 60]",
        "/MediaBox [0 0 60 100]",
        "/MediaBox [0 0 80 80]",
    ];
    let doc = open_stop(rp3("", boxes, own)).expect("rp3_media opens");
    assert!(doc.gs_reading());
    assert_eq!(sizes(&doc, &[1, 2, 3]), [(100.0, 60.0); 3]);

    let wide = "/MediaBox [0 0 100 100]";
    let doc = open_stop(three("", wide, "[0 0 null 60]")).expect("mi_n_mid opens");
    assert_eq!(page_refusal(&doc, 2), "/MediaBox item is not a number");
    assert_eq!(doc.skipped_by_gs(2), None);

    // Rebuild: an edit of a page standing once keeps the run of the gs reading.
    let fourth = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /UserUnit 2 \
                  /Resources << >> /Contents 4 0 R >>";
    let kids = "/Kids [11 0 R 12 0 R 13 0 R 8 0 R] /Count 4";
    let mut doc = open_gs(objs3(kids, "", boxes, own, &[(8, fourth)])).expect("opens");
    doc.set_run(&[2, 3]);
    doc.edits_for_drawing();
    doc.remove_user_units(&[4]).expect("the edit");
    assert_eq!(sizes(&doc, &[2]), [(60.0, 100.0)]);
    let page = doc.page(4).expect("a page").expect("reads");
    assert_eq!(page.user_unit(), 1.0);
}

/// T4 of S1-121 (D6; measures `s1121_stop`, `p95`, `n117`): under the stop variant the keys gs
/// stops on refuse where they are read, with the tail, and read without the variant; a free entry
/// of `/Contents` and `/Info`, an absent `/AP` and the page's own undefined `/Rotate` do not stop.
/// Catches a key left unread by the stop variant, a free entry refused, and the inherited
/// `/Rotate` stop applied to the page's own key: seven read sites, each a different function.
/// T2 of S1-130 (D4, table rows 10 and 11): an undefined `/AS` and an undefined widget `/Parent`
/// give their texts with the tail (gs `pdfwrite` stops, `annot_as_m`, `widget_parent_m`), the
/// absent keys keep their texts (it does not, `annot_as_a`, `widget_parent_a`).
#[test]
fn stop_variant_refuses_the_keys_gs_stops_on() {
    type Read = fn(&Document) -> Result<(), String>;
    let page: Read = |doc| {
        doc.page(1)
            .expect("a page")
            .map(|_| ())
            .map_err(|e| e.message)
    };
    let contents: Read = |doc| first(doc).contents().map(|_| ()).map_err(|e| e.message);
    let group: Read = |doc| first(doc).group().map(|_| ()).map_err(|e| e.message);
    let annots: Read = |doc| first(doc).annotations().map(|_| ()).map_err(|e| e.message);
    let opened: Read = |_| Ok(());
    // The repair note of the annotation as the refusal it is under the stop variant.
    let state: Read = |doc| {
        let read = first(doc).annotations().map_err(|e| e.message)?;
        match read
            .value
            .first()
            .and_then(|annotation| annotation.repair())
        {
            Some(text) if text == ifpdf_model::ANNOT_NO_AS => Ok(()),
            Some(text) => Err(text.to_owned()),
            None => Err(String::from("no repair")),
        }
    };
    // The absent chain refuses in every reading: here it is the text kept.
    let widget: Read = |doc| match first(doc).annotations() {
        Err(e) if e.message == ifpdf_model::WIDGET_NO_FIELD => Ok(()),
        other => other.map(|_| ()).map_err(|e| e.message),
    };
    let square = |keys: &str| annotated(&format!("/Subtype /Square /F 4 {keys}"));
    let states = |keys: &str| {
        square(&format!(
            "/Rect [0 0 10 10] /AP << /N << /On 6 0 R >> >> {keys}"
        ))
    };
    let field = |keys: &str| {
        annotated(&format!(
            "/Subtype /Widget /F 4 /Rect [0 0 10 10] /AP << /N 6 0 R >> {keys}"
        ))
    };
    let info = |value: &str| {
        let list = objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
            (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] >>"),
        ]);
        build("1.7", &list, &format!("/Info {value}"), &[FREE])
    };
    let rows: Vec<(&str, Vec<u8>, Read, bool)> = vec![
        ("group_n", doc("", "", "/Group null", &[]), group, true),
        ("group_m", doc("", "", "/Group 9 0 R", &[]), group, true),
        ("contents_n", contents_doc("null"), contents, true),
        ("contents_beyond", contents_doc("99 0 R"), contents, true),
        ("contents_m", contents_doc("9 0 R"), contents, false),
        ("info_n", info("null"), opened, true),
        ("info_m", info("9 0 R"), opened, false),
        ("annots_n", annots_doc("null"), annots, true),
        ("annots_m", annots_doc("9 0 R"), annots, true),
        (
            "annot_rect_n",
            square("/Rect null /AP << /N 6 0 R >>"),
            annots,
            true,
        ),
        (
            "annot_rect_m",
            square("/Rect 9 0 R /AP << /N 6 0 R >>"),
            annots,
            true,
        ),
        (
            "annot_ap_n",
            square("/Rect [0 0 10 10] /AP null"),
            annots,
            true,
        ),
        (
            "annot_ap_m",
            square("/Rect [0 0 10 10] /AP 9 0 R"),
            annots,
            true,
        ),
        ("annot_ap_a", square("/Rect [0 0 10 10]"), annots, false),
        ("annot_as_m", states("/AS 9 0 R"), state, true),
        ("annot_as_a", states(""), state, false),
        ("widget_parent_m", field("/Parent 9 0 R"), widget, true),
        ("widget_parent_a", field(""), widget, false),
        (
            "rot_anc_m",
            deep("", "/Rotate 9 0 R", "/Resources << >>"),
            page,
            true,
        ),
        (
            "rot_m",
            deep("", "", "/Resources << >> /Rotate 9 0 R"),
            page,
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, bytes, read, stops) in rows {
        let gs = open_gs(bytes.clone())
            .map_err(|e| e.message)
            .and_then(|doc| read(&doc));
        let stop = open_stop(bytes)
            .map_err(|e| e.message)
            .and_then(|doc| read(&doc));
        let refused = matches!(&stop, Err(text) if text.ends_with(STOP));
        if gs.is_err() || refused != stops || (!stops && stop.is_err()) {
            wrong.push(format!("{name}: gs {gs:?}, stop {stop:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// S1-122: the box of the first page of the `s1122_gen.py` shapes.
const BOX: &str = "/MediaBox [0 0 100 60]";

/// S1-122 (`s1122_gen.py`): the pages 10, 11, … under the root 2 with the keys `owns`, the root keys
/// `root`, the content 4.
fn run_doc(owns: &[&str], root: &str) -> Vec<u8> {
    let kids: Vec<String> = (0..owns.len()).map(|i| format!("{} 0 R", 10 + i)).collect();
    let mut list = objects(&[(1, "<< /Type /Catalog /Pages 2 0 R >>")]);
    list.push((
        2,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} {root} >>",
            kids.join(" "),
            owns.len()
        ),
    ));
    list.push((4, stream("", MARK)));
    for (number, own) in (10..).zip(owns) {
        list.push((
            number,
            format!("<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 4 0 R {own} >>"),
        ));
    }
    build("1.7", &list, "", &[])
}

/// S1-122 (`chain_os` of `s1122_gen.py`): the pages 3 (`BOX`) and 12 (keys `own`) under the root 2
/// (keys `root`); object 10 is a member of the object stream 7 whose value is `11 0 R`, object 11
/// is `[0 0 50 100]`. The object stream and the cross-reference stream 13 are unfiltered (§7.5.7,
/// §7.5.8).
fn object_stream_doc(root: &str, own: &str) -> Vec<u8> {
    let page = |keys: &str| {
        format!("<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 4 0 R {keys} >>")
    };
    let (header, member) = ("10 0 ", "11 0 R");
    let bodies = [
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (
            2,
            format!("<< /Type /Pages /Kids [3 0 R 12 0 R] /Count 2 {root} >>"),
        ),
        (3, page(BOX)),
        (4, stream("", MARK)),
        (
            7,
            format!(
                "<< /Type /ObjStm /N 1 /First {} /Length {} >>\nstream\n{header}{member}\nendstream",
                header.len(),
                header.len() + member.len()
            ),
        ),
        (11, "[0 0 50 100]".to_owned()),
        (12, page(own)),
    ];
    // Rows of `/W [1 4 2]`: the type, the offset or the object stream, the generation or index.
    let row = |kind: u8, field: usize, last: u16| {
        let mut row = vec![kind];
        row.extend(u32::try_from(field).expect("small").to_be_bytes());
        row.extend(last.to_be_bytes());
        row
    };
    let mut rows = vec![row(0, 0, 0); 14];
    rows[0] = row(0, 0, 65535);
    rows[10] = row(2, 7, 0);
    let mut out = b"%PDF-1.7\n".to_vec();
    for (number, body) in &bodies {
        rows[*number] = row(1, out.len(), 0);
        out.extend(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let at = out.len();
    rows[13] = row(1, at, 0);
    let data = rows.concat();
    out.extend(
        format!(
            "13 0 obj\n<< /Type /XRef /Size 14 /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            data.len()
        )
        .as_bytes(),
    );
    out.extend(&data);
    out.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
    out
}

/// The corners of the normalized media box of the page `number`.
fn media(doc: &Document, number: usize) -> [f64; 4] {
    let page = doc.page(number).expect("a page").expect("the page reads");
    let media = page.media_box();
    [media.left, media.bottom, media.right, media.top]
}

/// The `pdf.gs_repair` notes of the page `number`.
fn repairs(doc: &Document, number: usize) -> Vec<String> {
    let page = doc.page(number).expect("a page").expect("the page reads");
    texts(page.warnings(), "pdf.gs_repair")
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// T1, L1 (S1-122): under the gs reading a page with no `/MediaBox` on its path is drawn at the
/// current page size S: the size on the device of the previous page drawn in the run, Letter at the
/// start (`s1122_size`: gs code, dims and raster); its own `/Rotate` and `/UserUnit` then apply.
#[test]
fn page_with_no_media_box_takes_the_current_page_size() {
    let gs = |owns: &[&str]| open_gs(run_doc(owns, "")).expect("opens");
    let mut doc = gs(&[BOX, ""]);
    assert_eq!(media(&doc, 2), [0.0, 0.0, 100.0, 60.0]);
    assert_eq!(
        repairs(&doc, 2),
        ["page has no /MediaBox: the current page size 100 x 60 is used, as gs does"]
    );
    doc.set_run(&[2]);
    assert_eq!(media(&doc, 2), [0.0, 0.0, 612.0, 792.0]);

    let rotp = format!("{BOX} /Rotate 90");
    assert_eq!(media(&gs(&[&rotp, ""]), 2), [0.0, 0.0, 60.0, 100.0]);
    let uup = format!("{BOX} /UserUnit 2");
    assert_eq!(media(&gs(&[&uup, ""]), 2), [0.0, 0.0, 200.0, 120.0]);

    let doc = gs(&[BOX, "/Rotate 90"]);
    assert_eq!(media(&doc, 2), [0.0, 0.0, 100.0, 60.0]);
    assert_eq!(rotations(&doc, &[2]), [90]);
    let doc = gs(&[BOX, "/UserUnit 2"]);
    assert_eq!(media(&doc, 2), [0.0, 0.0, 100.0, 60.0]);
    let page = doc.page(2).expect("a page").expect("reads");
    assert_eq!(page.user_unit(), 2.0);

    assert_eq!(
        media(&gs(&[BOX, "/Rotate 90", ""]), 3),
        [0.0, 0.0, 60.0, 100.0]
    );
    let mut doc = gs(&[BOX, "/MediaBox [0 0 80 80]", ""]);
    doc.set_run(&[1, 3]);
    assert_eq!(media(&doc, 3), [0.0, 0.0, 100.0, 60.0]);

    // The stop variant reads it as the gs reading (`gsstop` code 0).
    let doc = open_stop(run_doc(&[BOX, ""], "")).expect("opens");
    assert_eq!(media(&doc, 2), [0.0, 0.0, 100.0, 60.0]);

    // A page whose `/MediaBox` differs on its paths and one path gives none (S1-119 `rp_media`
    // without the box of node 11): the first occurrence reads its own path, which gives none, so
    // it takes the current page size, Letter at the start (S1-125 D4, `rp_nb1`).
    let boxes = ["", "/MediaBox [0 0 60 100]", "/MediaBox [0 0 80 80]"];
    let doc = open_gs(rp3("", boxes, "/Resources << >>")).expect("opens");
    assert_eq!(media(&doc, 1), [0.0, 0.0, 612.0, 792.0]);
    assert_eq!(
        repairs(&doc, 1),
        ["page has no /MediaBox: the current page size 612 x 792 is used, as gs does"]
    );
}

/// T1 (S1-122): `set_page_sizes` keeps S from its start along the run, stores it page by page, keeps
/// the canvas under `fixed`; a view rebuilt after an edit keeps the sizes.
#[test]
fn page_sizes_follow_the_start_the_canvas_and_the_rebuild() {
    let media_box = |_: &ifpdf_model::Page<'_>| BoxKind::Media;
    let mut doc = open_gs(run_doc(&[BOX, "", ""], "")).expect("opens");
    doc.set_run(&[2, 3]);
    doc.set_page_sizes([595.0, 842.0], false, true, &media_box);
    assert_eq!(media(&doc, 3), [0.0, 0.0, 595.0, 842.0]);

    let mut doc = open_gs(run_doc(&[BOX, ""], "")).expect("opens");
    doc.set_page_sizes([400.0, 300.0], true, true, &media_box);
    assert_eq!(media(&doc, 2), [0.0, 0.0, 400.0, 300.0]);

    let third = "/MediaBox [0 0 100 100] /UserUnit 2";
    let mut doc = open_gs(run_doc(&[BOX, "/UserUnit 2", third], "")).expect("opens");
    doc.set_run(&[2, 3]);
    doc.set_page_sizes([595.0, 842.0], false, true, &media_box);
    doc.edits_for_drawing();
    doc.remove_user_units(&[2, 3]).expect("the edit");
    assert_eq!(media(&doc, 2), [0.0, 0.0, 595.0, 842.0]);
    let page = doc.page(2).expect("a page").expect("reads");
    assert_eq!(page.user_unit(), 1.0);
}

/// T1, L2 (S1-122): a `/MediaBox` that refers to a member of an object stream whose value is a
/// single reference reads as no `/MediaBox` under the gs reading, without inheriting past it
/// (`nr_os`, `nr_os_root`: gs 100 × 60 twice); the default reading keeps its refusal.
#[test]
fn single_reference_media_box_reads_as_none() {
    let note = "/MediaBox refers to object 10 0, a compressed object that is a single reference: \
                read as no /MediaBox; the current page size 100 x 60 is used, as gs does";
    let shapes = [
        ("/MediaBox [0 0 80 80]", "/MediaBox 10 0 R"),
        ("/MediaBox 10 0 R", ""),
    ];
    for (root, own) in shapes {
        let doc = open_gs(object_stream_doc(root, own)).expect("opens");
        assert_eq!(media(&doc, 2), [0.0, 0.0, 100.0, 60.0], "{root} {own}");
        assert_eq!(repairs(&doc, 2), [note], "{root} {own}");
    }
    let (root, own) = shapes[0];
    let doc = Document::open(
        Bytes::from(object_stream_doc(root, own)),
        &Limits::default(),
    )
    .expect("opens");
    assert!(
        page_refusal(&doc, 2).contains("single reference"),
        "{}",
        page_refusal(&doc, 2)
    );
}

/// S1-125: the root `/MediaBox` of the `s1125_gen.py` shapes.
const ROOT80: &str = "/MediaBox [0 0 80 80]";

/// S1-125 (`two` of `s1125_gen.py`): the pages 10 (`BOX`) and 11 (keys `own`) under the root 2
/// (keys `root`), the content 4 and the bodies `extra`.
fn two(own: &str, root: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let page = |keys: &str| {
        format!("<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 4 0 R {keys} >>")
    };
    let mut list = objects(extra);
    list.extend([
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (
            2,
            format!("<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 2 {root} >>"),
        ),
        (4, stream("", MARK)),
        (10, page(BOX)),
        (11, page(own)),
    ]);
    build("1.7", &list, "", &[])
}

/// S1-125 (`two_os` of `s1125_gen.py`): the pages 3 (`BOX`) and 12 (keys `own`) under the root 2,
/// the content 4 and the bodies `extra`; object 10 is the member `member` of the object stream 7.
/// The object stream and the cross-reference stream are unfiltered (§7.5.7, §7.5.8).
fn two_os(own: &str, member: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let page = |keys: &str| {
        format!("<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 4 0 R {keys} >>")
    };
    let header = "10 0 ";
    let mut bodies = objects(extra);
    bodies.extend([
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (2, "<< /Type /Pages /Kids [3 0 R 12 0 R] /Count 2 >>".to_owned()),
        (3, page(BOX)),
        (4, stream("", MARK)),
        (
            7,
            format!(
                "<< /Type /ObjStm /N 1 /First {} /Length {} >>\nstream\n{header}{member}\nendstream",
                header.len(),
                header.len() + member.len()
            ),
        ),
        (12, page(own)),
    ]);
    let xref = bodies.iter().map(|(number, _)| *number).max().unwrap_or(12) as usize + 1;
    // Rows of `/W [1 4 2]`: the type, the offset or the object stream, the generation or index.
    let row = |kind: u8, field: usize, last: u16| {
        let mut row = vec![kind];
        row.extend(u32::try_from(field).expect("small").to_be_bytes());
        row.extend(last.to_be_bytes());
        row
    };
    let mut rows = vec![row(0, 0, 0); xref + 1];
    rows[0] = row(0, 0, 65535);
    rows[10] = row(2, 7, 0);
    let mut out = b"%PDF-1.7\n".to_vec();
    for (number, body) in &bodies {
        rows[*number as usize] = row(1, out.len(), 0);
        out.extend(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let at = out.len();
    rows[xref] = row(1, at, 0);
    let data = rows.concat();
    out.extend(
        format!(
            "{xref} 0 obj\n<< /Type /XRef /Size {} /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            xref + 1,
            data.len()
        )
        .as_bytes(),
    );
    out.extend(&data);
    out.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
    out
}

/// S1-125 (`repeat` of `s1125_gen.py`): the root 2 with `/Kids [{kids}] /Count 3`; the page 3 with
/// no box of its own stands in the `/Kids` of the nodes 11 (`BOX`) and 12 (keys `node12`); the page
/// 6 is `/MediaBox [0 0 70 50]`.
fn repeat(kids: &str, node12: &str) -> Vec<u8> {
    let page = |parent: u32, keys: &str| {
        format!("<< /Type /Page /Parent {parent} 0 R /Resources << >> /Contents 4 0 R {keys} >>")
    };
    let node =
        |keys: &str| format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 {keys} >>");
    let list = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (2, format!("<< /Type /Pages /Kids [{kids}] /Count 3 >>")),
        (3, page(11, "")),
        (4, stream("", MARK)),
        (6, page(2, "/MediaBox [0 0 70 50]")),
        (11, node(BOX)),
        (12, node(node12)),
    ];
    build("1.7", &list, "", &[])
}

/// A shape of a page entry: the page's own keys, the bodies beside, the word of the value's type.
type Shape<'a> = (&'a str, &'a [(u32, &'a str)], &'a str);

/// The texts of the warnings with the code `code` on the page `number`.
fn page_notes(doc: &Document, number: usize, code: &str) -> Vec<String> {
    let page = doc.page(number).expect("a page").expect("the page reads");
    texts(page.warnings(), code)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// The `pdf.gs_repair` note of a page with no `/MediaBox` as gs reads it: `why`, then the size.
fn no_box_note(why: &str, size: &str) -> String {
    format!("{why}: read as no /MediaBox; the current page size {size} is used, as gs does")
}

/// The `pdf.by_standard` note of a page's own entry `what` that refers to the chain 20 -> 21.
fn chain_note(what: &str, gs: &str) -> String {
    format!(
        "standard: {what} refers to object 20 0, whose value is a reference: the value is object \
         21 0 at the chain's end (§7.3.10); gs reads the page's own entry as absent: {gs}"
    )
}

/// T1, D1 (S1-125 P1): a page box of another type than an array is read as absent, not inheriting
/// past it, as gs reads it (`s1125_box`: `mt_*`, `cb_*`, `bb_int`). `/MediaBox` under the gs
/// reading: the page takes the current page size (L3); the other four boxes in every reading.
#[test]
fn page_box_of_another_type_reads_as_absent() {
    // D1a: a direct value; an object of the open view; a stream by reference. Each catches a code
    // path of the record left out: the root's 80 x 80 inherited past the entry, or a refusal.
    let shapes: [Shape<'_>; 3] = [
        ("/MediaBox 5", &[], "integer"),
        ("/MediaBox 20 0 R", &[(20, "5")], "integer"),
        (
            "/MediaBox 20 0 R",
            &[(20, "<< /Length 11 >>\nstream\n0 0 50 100\nendstream")],
            "stream",
        ),
    ];
    for (own, extra, kind) in shapes {
        let doc = open_gs(two(own, ROOT80, extra)).expect("opens");
        assert_eq!(media(&doc, 2), [0.0, 0.0, 100.0, 60.0], "{own} {kind}");
        let why = format!("/MediaBox is not an array: {kind}");
        assert_eq!(
            repairs(&doc, 2),
            [no_box_note(&why, "100 x 60")],
            "{own} {kind}"
        );
    }
    // `mt_anc`: an intermediate node's entry. Catches only the page's own entry judged.
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [10 0 R 30 0 R] /Count 2 /MediaBox [0 0 80 80] >>",
        ),
        (
            11,
            "<< /Type /Page /Parent 30 0 R /Resources << >> /Contents 4 0 R >>",
        ),
        (
            30,
            "<< /Type /Pages /Parent 2 0 R /Kids [11 0 R] /Count 1 /MediaBox 5 >>",
        ),
    ]);
    list.push((4, stream("", MARK)));
    list.push((
        10,
        format!("<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 4 0 R {BOX} >>"),
    ));
    let doc = open_gs(build("1.7", &list, "", &[])).expect("opens");
    assert_eq!(media(&doc, 2), [0.0, 0.0, 100.0, 60.0]);

    // D1b in the default reading. `cb_int`, `cb_rstm`: catch the refusal kept, or kept in the
    // stream branch.
    let crop = |kind: &str| {
        format!(
            "/CropBox is not an array: {kind} (ISO 32000-2 Table 31: a rectangle): read as no \
             /CropBox, as gs does"
        )
    };
    let shapes: [Shape<'_>; 2] = [
        ("/CropBox 5", &[], "integer"),
        (
            "/CropBox 20 0 R",
            &[(20, "<< /Length 11 >>\nstream\n10 10 60 50\nendstream")],
            "stream",
        ),
    ];
    for (own, extra, kind) in shapes {
        let doc = open(two(&format!("{BOX} {own}"), "", extra));
        let page = doc.page(2).expect("a page").expect("reads");
        assert_eq!(page.crop_box(), page.media_box(), "{own}");
        assert_eq!(
            texts(page.warnings(), "pdf.gs_reading"),
            [crop(kind)],
            "{own}"
        );
    }
    // `cb_root`: catches the root's `/CropBox` inherited past the page's entry.
    let doc = open(two(
        &format!("{BOX} /CropBox 5"),
        "/CropBox [10 10 60 50]",
        &[],
    ));
    let rect = doc.page(2).expect("a page").expect("reads").crop_box();
    assert_eq!(
        [rect.left, rect.bottom, rect.right, rect.top],
        [0.0, 0.0, 100.0, 60.0]
    );
    // `bb_int`: catches `own_box` and `gs_box`, which read the box apart, disagreeing.
    let doc = open(two(&format!("{BOX} /BleedBox 5"), "", &[]));
    let page = doc.page(2).expect("a page").expect("reads");
    assert_eq!(page.declared(BoxKind::Bleed).expect("reads").value, None);
    assert_eq!(page.gs_box(BoxKind::Bleed).expect("reads").value, None);
    let effective = page.effective(BoxKind::Bleed).expect("reads").value;
    assert_eq!(effective, page.crop_box());
}

/// T1, D2 (S1-125 P1): a reference to an object whose value is a reference is the object at the
/// chain's end (ISO 32000-2 §7.3.10), in every reading, under the page box keys, `/Rotate`,
/// `/UserUnit` and the box items; `pdf.by_standard` on the page's own entry, which gs reads as
/// absent (`s1125_box`: `ch_*`). A loop refuses, but under `/Rotate` and `/UserUnit` and, under the
/// gs reading, the page's own `/MediaBox`.
#[test]
fn reference_chains_are_followed_to_their_end() {
    fn chain(end: &str) -> [(u32, &str); 2] {
        [(20, "21 0 R"), (21, end)]
    }
    let array = chain("[0 0 50 100]");
    // `ch_mb`: catches the chain not followed.
    let doc = open(two("/MediaBox 20 0 R", ROOT80, &array));
    assert_eq!(media(&doc, 2), [0.0, 0.0, 50.0, 100.0]);
    assert_eq!(
        page_notes(&doc, 2, "pdf.by_standard"),
        [chain_note(
            "/MediaBox",
            "its current page size with an error"
        )]
    );
    // `ch_mb3`: catches one link followed, not the chain.
    let three = [(20, "21 0 R"), (21, "22 0 R"), (22, "[0 0 50 100]")];
    let doc = open(two("/MediaBox 20 0 R", ROOT80, &three));
    assert_eq!(media(&doc, 2), [0.0, 0.0, 50.0, 100.0]);
    // `ch_mb_root`: catches the note on an ancestor's chain, where gs agrees.
    let doc = open(two("", "/MediaBox 20 0 R", &array));
    assert_eq!(media(&doc, 2), [0.0, 0.0, 50.0, 100.0]);
    assert!(page_notes(&doc, 2, "pdf.by_standard").is_empty());
    // `ch_mb_null`: catches the null end not judged as a passed entry.
    let doc = open(two("/MediaBox 20 0 R", ROOT80, &chain("null")));
    assert_eq!(media(&doc, 2), [0.0, 0.0, 80.0, 80.0]);
    assert_eq!(
        page_notes(&doc, 2, "pdf.by_standard"),
        [
            "standard: /MediaBox null is an absent key (§7.3.7), /MediaBox is inherited from an \
             ancestor (§7.7.3.4); gs does not inherit past it: its current page size with an error"
        ]
    );
    // `ch_mb_cyc`: catches the loop read as null.
    let cycle = chain("20 0 R");
    let doc = open(two("/MediaBox 20 0 R", ROOT80, &cycle));
    assert_eq!(
        page_refusal(&doc, 2),
        "/MediaBox refers to a reference chain that loops at object 20 0"
    );
    let doc = open_gs(two("/MediaBox 20 0 R", ROOT80, &cycle)).expect("opens");
    assert_eq!(media(&doc, 2), [0.0, 0.0, 100.0, 60.0]);
    let why = "/MediaBox refers to a reference chain that loops at object 20 0";
    assert_eq!(repairs(&doc, 2), [no_box_note(why, "100 x 60")]);
    // `ch_rot_cyc`, `ch_uu_cyc` on one page: catches the loop refusal applied to these keys.
    let own = format!("{BOX} /Rotate 20 0 R /UserUnit 20 0 R");
    let doc = open(two(&own, "", &cycle));
    let page = doc.page(2).expect("a page").expect("reads");
    assert_eq!((page.rotate(), page.user_unit()), (0, 1.0));
    assert_eq!(
        texts(page.warnings(), "pdf.rotate"),
        ["/Rotate refers to a reference chain that loops at object 20 0: rotation 0"]
    );
    assert_eq!(
        texts(page.warnings(), "pdf.user_unit"),
        ["/UserUnit refers to a reference chain that loops at object 20 0: 1.0"]
    );
    // `ch_crop`, `ch_uu`: catch the chain followed under `/MediaBox` only, and the note missing in
    // one reader.
    let doc = open(two(
        &format!("{BOX} /CropBox 20 0 R"),
        "",
        &chain("[10 10 60 50]"),
    ));
    let page = doc.page(2).expect("a page").expect("reads");
    let rect = page.crop_box();
    assert_eq!(
        [rect.left, rect.bottom, rect.right, rect.top],
        [10.0, 10.0, 60.0, 50.0]
    );
    assert_eq!(
        texts(page.warnings(), "pdf.by_standard"),
        [chain_note("/CropBox", "no CropBox")]
    );
    let doc = open(two(&format!("{BOX} /UserUnit 20 0 R"), "", &chain("2")));
    let page = doc.page(2).expect("a page").expect("reads");
    assert_eq!(page.user_unit(), 2.0);
    assert_eq!(
        texts(page.warnings(), "pdf.by_standard"),
        [chain_note("/UserUnit", "1.0")]
    );
    // `ch_rot`, `ch_rot_root`: catch the old "as gs does" text kept, and the note at an ancestor.
    let doc = open(two(&format!("{BOX} /Rotate 20 0 R"), "", &chain("90")));
    let page = doc.page(2).expect("a page").expect("reads");
    assert_eq!(page.rotate(), 90);
    assert_eq!(
        texts(page.warnings(), "pdf.by_standard"),
        [chain_note("/Rotate", "rotation 0")]
    );
    assert!(texts(page.warnings(), "pdf.rotate").is_empty());
    let doc = open(two(BOX, "/Rotate 20 0 R", &chain("90")));
    let page = doc.page(2).expect("a page").expect("reads");
    assert_eq!(page.rotate(), 90);
    assert!(texts(page.warnings(), "pdf.by_standard").is_empty());
    assert!(texts(page.warnings(), "pdf.rotate").is_empty());
    // `ch_bleed`: catches `own_box` or `gs_box`, which read the box apart, not following.
    let doc = open(two(
        &format!("{BOX} /BleedBox 20 0 R"),
        "",
        &chain("[0 0 90 55]"),
    ));
    let page = doc.page(2).expect("a page").expect("reads");
    let declared = page.declared(BoxKind::Bleed).expect("reads").value;
    assert_eq!(
        declared.map(|corners| corners.0),
        Some([0.0, 0.0, 90.0, 55.0])
    );
    let gs = page.gs_box(BoxKind::Bleed).expect("reads").value;
    assert_eq!(gs.map(|gs| gs.corners), Some([0.0, 0.0, 90.0, 55.0]));
    // `ch_mb_item`: catches items not followed.
    let doc = open(two("/MediaBox [0 0 20 0 R 100]", ROOT80, &chain("50")));
    assert_eq!(media(&doc, 2), [0.0, 0.0, 50.0, 100.0]);
}

/// T1, D3 (S1-125 P1): under the gs reading a member of an object stream that is a single
/// reference `21 0 R` reads as the integer 21 under `/UserUnit`, a box item and `/BleedBox`, as gs
/// reads it (`s1125_box`: `os_uu`, `os_item`, `os_bleed`); the default reading keeps the refusal.
#[test]
fn single_reference_member_reads_as_its_number() {
    let note = "object 10 0 is a compressed object that is a single reference to 21 0: read as \
                the integer 21, as gs does";
    // `os_uu`: catches the member refused, or a wrong N (21 holds 2).
    let uu = two_os(&format!("{BOX} /UserUnit 10 0 R"), "21 0 R", &[(21, "2")]);
    let doc = open_gs(uu.clone()).expect("opens");
    let page = doc.page(2).expect("a page").expect("reads");
    assert_eq!(page.user_unit(), 21.0);
    assert_eq!(texts(page.warnings(), "pdf.gs_repair"), [note]);
    // `os_item`: catches the item path.
    let item = two_os("/MediaBox [0 0 10 0 R 100]", "21 0 R", &[(21, "50")]);
    let doc = open_gs(item).expect("opens");
    assert_eq!(media(&doc, 2), [0.0, 0.0, 21.0, 100.0]);
    // `os_bleed`: catches `gs_box` refusing; the page read does not touch `/BleedBox`.
    let bleed = two_os(
        &format!("{BOX} /BleedBox 10 0 R"),
        "21 0 R",
        &[(21, "[0 0 90 55]")],
    );
    let doc = open_gs(bleed).expect("opens");
    let page = doc.page(2).expect("a page").expect("reads");
    let read = page.gs_box(BoxKind::Bleed).expect("reads");
    assert_eq!(read.value, None);
    assert_eq!(texts(&read.warnings, "pdf.gs_repair"), [note]);
    // `os_uu` in the default reading: catches D3 without the reading check.
    let doc = open(uu);
    let refusal = page_refusal(&doc, 2);
    assert!(refusal.contains("single reference"), "{refusal}");
    // `/UserUnit` by a chain 20 -> 10 that ends at the member, not measured in gs: catches D3
    // applied at a chain's end; it keeps the refusal (§7.5.7).
    let chain = two_os(
        &format!("{BOX} /UserUnit 20 0 R"),
        "21 0 R",
        &[(20, "10 0 R"), (21, "2")],
    );
    let doc = open_gs(chain).expect("opens");
    let refusal = page_refusal(&doc, 2);
    assert!(refusal.contains("single reference"), "{refusal}");
}

/// T1, D4 (S1-125 P1): under the gs reading an occurrence of a repeated page whose `/MediaBox`
/// differs on its paths, reading a chain that holds no `/MediaBox` (L1) or one of another type
/// (L3), takes the current page size, judged on each run (`s1125_box`, `s1125_rp`: `rp_nb*`).
#[test]
fn repeated_page_with_no_media_box_on_its_path() {
    let sizes = |doc: &Document| (1..=3).map(|number| media(doc, number)).collect::<Vec<_>>();
    // `rp_nb1`: catches today's refusal.
    let doc = open_gs(repeat("6 0 R 12 0 R 11 0 R", "")).expect("opens");
    assert_eq!(
        sizes(&doc),
        [
            [0.0, 0.0, 70.0, 50.0],
            [0.0, 0.0, 70.0, 50.0],
            [0.0, 0.0, 100.0, 60.0]
        ]
    );
    assert_eq!(
        repairs(&doc, 2),
        ["page has no /MediaBox: the current page size 70 x 50 is used, as gs does"]
    );
    // `rp_nb2` with the run 2, 3: catches the record judged once at open from the page's own
    // chain, where page 3 reads node 11's box.
    let mut doc = open_gs(repeat("11 0 R 6 0 R 12 0 R", "")).expect("opens");
    doc.set_run(&[2, 3]);
    assert_eq!(media(&doc, 3), [0.0, 0.0, 70.0, 50.0]);
    // `rp_nb3`: catches the L3 path counted as not giving (page 3 would read node 11's 100 x 60),
    // or the later occurrence refusing.
    let doc = open_gs(repeat("6 0 R 12 0 R 11 0 R", "/MediaBox 5")).expect("opens");
    assert_eq!(sizes(&doc), [[0.0, 0.0, 70.0, 50.0]; 3]);
    let note = no_box_note("/MediaBox is not an array: integer", "70 x 50");
    assert_eq!(repairs(&doc, 2), std::slice::from_ref(&note));
    assert_eq!(repairs(&doc, 3), [note]);
}
