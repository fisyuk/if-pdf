//! S1-95 P2, T1: a key that is absent, `null` or a reference to an undefined object (§7.3.7,
//! §7.3.10), where no row of the case tables sees the reader. Each row builds three documents from
//! one template; the reader's value and warning codes are compared between them.
mod common;

use common::{MARK, build, objects, stream};
use ifpdf_model::{
    Appearance, BoxKind, Bytes, Category, Document, Limits, ObjId, Object, Resources, Warning,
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
        // A3 with an ancestor: the null rule of gs (S1-11), null stops inheritance.
        Row {
            name: "A3 /Rotate, the root holds 90",
            template: |entry| doc("", "/Rotate 90", &format!("/Resources << >> {entry}"), &[]),
            key: "/Rotate",
            read: |doc| {
                let page = first(doc);
                Out::new(page.rotate(), page.warnings())
            },
            null: Null::Rule("0", &["pdf.gs_reading"]),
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
                "Rect { left: 0.0, bottom: 0.0, right: 200.0, top: 100.0 }",
                &["pdf.gs_reading"],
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
        // F1: `/OFF` in `/D`, the null rule: not an array, the key has no effect (`pdf.oc`).
        Row {
            name: "F1 /OFF in /D",
            template: |entry| layered(entry, OCG, &[]),
            key: "/OFF",
            read: |doc| group_seen(doc, 7),
            null: Null::Rule("true", &["pdf.oc"]),
        },
        // F3: `/Intent` in `/D`, the null rule: not `/View`, OCG intents are not read (`pdf.oc`).
        Row {
            name: "F3 /Intent in /D",
            template: |entry| layered(entry, OCG, &[]),
            key: "/Intent",
            read: |doc| group_seen(doc, 7),
            null: Null::Rule("true", &["pdf.oc"]),
        },
        // F3: OCG `/Intent`, the null rule: neither View nor Design, not read (`pdf.oc`).
        Row {
            name: "F3 OCG /Intent",
            template: |entry| layered("", &format!("<< /Type /OCG /Name (L) {entry} >>"), &[]),
            key: "/Intent",
            read: |doc| group_seen(doc, 7),
            null: Null::Rule("true", &["pdf.oc"]),
        },
        // F3: `/Event` of an `/AS` entry, the null rule: not `/Print`, the entry is not applied.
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
            null: Null::Rule("false", &[]),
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
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            &format!("<< /Type /Pages /Count 1 /Kids [5 0 R] {root} >>"),
        ),
        (
            3,
            &format!(
                "<< /Type /Page /Parent 5 0 R /MediaBox [0 0 200 100] {page} /Contents 4 0 R >>"
            ),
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
