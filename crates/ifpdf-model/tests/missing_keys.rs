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
/// passed entry: different values on the two paths — a refusal; equal ones — it opens and both
/// pages read the value.
#[test]
fn repeated_page_compares_the_taken_entries() {
    for (key, own, a, b) in [
        ("Rotate", "null", "90", "180"),
        ("Resources", "6 0 R", "50 0 R", "51 0 R"),
    ] {
        let page = format!("/{key} {own}");
        let differ = Document::open(
            Bytes::from(twice(&page, &format!("/{key} {a}"), &format!("/{key} {b}"))),
            &Limits::default(),
        )
        .err()
        .map(|error| error.message);
        assert!(
            differ
                .as_deref()
                .is_some_and(|text| text.contains(&format!("/{key} differs on its paths"))),
            "/{key}: {differ:?}"
        );
        let doc = open(twice(&page, &format!("/{key} {a}"), &format!("/{key} {a}")));
        for number in [1, 2] {
            let page = doc.page(number).expect("page").expect("page reads");
            match key {
                "Rotate" => assert_eq!(page.rotate(), 90, "/{key} page {number}"),
                _ => assert!(
                    page.resources().dict().contains_key(b"ProcSet"),
                    "/{key} page {number}"
                ),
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

/// How many `pdf.gs_repair`, `pdf.missing_object` and `pdf.by_standard` notes `warnings` hold.
fn item_notes(warnings: &[Warning]) -> [usize; 3] {
    ["pdf.gs_repair", "pdf.missing_object", "pdf.by_standard"]
        .map(|code| texts(warnings, code).len())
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

/// The page tree shapes of the measure `s1102_p2_kids`: the root 2 with the keys `root`, the pages
/// 3, 10 and 13, and the node 11 with the keys `node` if any; 9 is a free entry.
fn tree_doc(root: &str, node: Option<&str>) -> Vec<u8> {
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

/// S1-102 P2, M1: under the gs reading a null item of `/Annots`, `/AS`, `/OutputIntents`,
/// `/Contents` and `/Kids` (a direct null, a reference to a free entry, to a number outside the
/// table or to a number in use with another generation) is read by the rule of its array, with at
/// most one note of each code per array read; the shapes gs loses content on stay refusals that
/// name their kind; the default reading keeps its texts; a document with the gs reading refuses
/// edits and transfers.
#[test]
fn null_items_under_the_gs_reading() {
    // /Annots: skipped wherever they stand, one note per code for four null items.
    let doc = open_gs(annots_doc("[null 5 0 R null 9 0 R 12 0 R 13 0 R]")).expect("opens");
    let read = first(&doc).annotations().expect("annotations");
    assert_eq!(read.value.len(), 2);
    assert_eq!(item_notes(&read.warnings), [1, 1, 0], "{:?}", read.warnings);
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
    assert_eq!(item_notes(&read.warnings), [0, 1, 1], "{:?}", read.warnings);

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
        (format!("null {ENTRY}"), [1, 0, 0]),
        (format!("9 0 R {ENTRY}"), [1, 1, 0]),
        (format!("500 0 R {ENTRY}"), [0, 1, 1]),
        (format!("{ENTRY} 500 0 R"), [1, 1, 0]),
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
    assert_eq!(item_notes(&read.warnings), [1, 0, 0], "{:?}", read.warnings);

    // /Contents: null items are skipped only when no stream follows them in the array.
    let contents = |items: &str| {
        let doc = open_gs(contents_doc(items)).expect("opens");
        first(&doc)
            .contents()
            .map(|read| {
                let ids: Vec<u32> = read
                    .value
                    .iter()
                    .filter_map(|s| s.id())
                    .map(|id| id.num)
                    .collect();
                (ids, item_notes(&read.warnings))
            })
            .map_err(|error| error.message)
    };
    assert_eq!(contents("[4 0 R null null]"), Ok((vec![4], [1, 0, 0])));
    assert_eq!(contents("[null]"), Ok((vec![], [1, 0, 0])));
    assert_eq!(
        contents("[null 4 0 R]"),
        Err(String::from(
            "/Contents item 0 is a null item (null) and a stream follows it: not supported"
        ))
    );
    assert_eq!(
        contents("[4 0 R 9 0 R 5 0 R]"),
        Err(String::from(
            "/Contents item 1 is a null item (a reference to a missing object 9 0) and a stream \
             follows it: not supported"
        ))
    );

    // /Kids: the trees where the `/Kids` order and the gs numbering by `/Count` give the same
    // pages under the same numbers.
    let node = Some("/Kids [3 0 R null] /Count 1");
    let hole = Some("/Kids [3 0 R null] /Count 2");
    for (name, root, node, pages) in [
        ("kids_m_last", "/Kids [3 0 R 9 0 R] /Count 2", None, vec![3]),
        (
            "kids_n_last_c1",
            "/Kids [3 0 R null] /Count 1",
            None,
            vec![3],
        ),
        (
            "kids_nest_last_c",
            "/Kids [11 0 R 10 0 R] /Count 2",
            node,
            vec![3, 10],
        ),
        (
            "kids_nest_end",
            "/Kids [10 0 R 11 0 R] /Count 3",
            hole,
            vec![10, 3],
        ),
    ] {
        let (found, warnings) = pages_of(tree_doc(root, node)).expect(name);
        assert_eq!(found, pages, "{name}");
        assert_eq!(item_notes(&warnings)[0], 1, "{name}: {warnings:?}");
    }
    let (found, warnings) =
        pages_of(tree_doc("/Kids [3 0 R 10 1 R] /Count 2", None)).expect("kids_g_last");
    assert_eq!(found, vec![3]);
    assert_eq!(item_notes(&warnings), [0, 1, 1], "{warnings:?}");
    let after_hole = "page tree: a page follows a node whose /Count counts a skipped /Kids item: \
                      gs gives it another page number or does not draw it; not supported";
    for (name, root, node, refusal) in [
        (
            "kids_n_mid",
            "/Kids [3 0 R null 10 0 R] /Count 3",
            None,
            "/Kids item 1 is a null item (null) and an item follows it: not supported",
        ),
        (
            "kids_nest_last",
            "/Kids [11 0 R 10 0 R] /Count 3",
            hole,
            after_hole,
        ),
        (
            "kids_nest_last_r2",
            "/Kids [11 0 R 10 0 R] /Count 2",
            hole,
            after_hole,
        ),
        (
            "a node with a skipped item twice",
            "/Kids [11 0 R 11 0 R] /Count 2",
            node,
            "page tree: node 11 0 with a skipped /Kids item stands in the tree more than once: \
             not supported",
        ),
        (
            "null items in two nodes",
            "/Kids [11 0 R null] /Count 1",
            node,
            "page tree: null /Kids items in more than one node (11 0 and 2 0): not supported",
        ),
        (
            "kids_n_only",
            "/Kids [null] /Count 1",
            None,
            "no pages in the page tree",
        ),
    ] {
        let found = pages_of(tree_doc(root, node)).map(|(pages, _)| pages);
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
    let mut two = open_gs(tree_doc("/Kids [3 0 R 10 0 R] /Count 2", None)).expect("opens");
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
