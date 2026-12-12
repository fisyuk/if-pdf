//! S1-131 P1, T1: reference chains, loops and single-reference members under the page tree, the
//! page keys `/Contents`, `/Resources`, `/Annots` and resource entries. The cases follow
//! `docs/tasks/S1-131/method/s1131_gen.py`: page 1 `[0 0 100 60]`, page 2 the subject; a chain is
//! 20 -> 21 -> end, a loop 20 -> 21 -> 20, a member is member 10 of the object stream 7.
mod common;

use std::collections::BTreeMap;

use common::{build, stream};
use ifpdf_model::{
    Bytes, Category, Chain, Document, Error, Limits, ObjId, Object, Place, Put, Repair, Warning,
};

const BOX: &str = "/MediaBox [0 0 100 60]";
const TALL: &str = "/MediaBox [0 0 50 100]";
const CONTENT: &str =
    "0 0 0 0.2 k 0 0 2000 2000 re f 0 0 0 1 k 0 0 10 10 re f 0 0 0 0.5 k 30 20 10 10 re f";
const X0: &str = "<< /XObject << /X0 5 0 R >> >>";
const ANNOT: &str =
    "<< /Type /Annot /Subtype /Square /Rect [40 10 60 30] /F 4 /AP << /N 23 0 R >> >>";

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn pg(own: &str, res: &str, contents: &str) -> String {
    format!("<< /Type /Page /Parent 2 0 R /Resources {res} /Contents {contents} {own} >>")
}

/// The objects shared by both builders: the content 4, the form 5 and the stream 6 (`/X0 Do`).
fn base() -> BTreeMap<u32, String> {
    BTreeMap::from([
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (4, stream("", CONTENT)),
        (
            5,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 2000 2000]",
                CONTENT,
            ),
        ),
        (6, stream("", "/X0 Do")),
        (
            23,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
                "0 g 0 0 20 20 re f",
            ),
        ),
    ])
}

/// `two` of `s1125_gen.py`: the root 2 `/Kids [10 0 R 11 0 R]`, page 1 is 10, page 2 is 11 with
/// `own`, `res` and `contents`; `more` replaces or adds bodies.
fn two(own: &str, res: &str, contents: &str, more: &[(u32, &str)]) -> Vec<u8> {
    let mut bodies = base();
    bodies.insert(
        2,
        String::from("<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 2 >>"),
    );
    bodies.insert(10, pg(BOX, "<< >>", "4 0 R"));
    bodies.insert(11, pg(own, res, contents));
    for (number, body) in more {
        bodies.insert(*number, (*body).to_owned());
    }
    build("1.7", &bodies.into_iter().collect::<Vec<_>>(), "", &[])
}

/// `two_os` of `s1125_gen.py`: the root 2 `/Kids [3 0 R 12 0 R]`, page 1 is 3, page 2 is 12; the
/// member 10 of the object stream 7 is `member`, the cross-reference is a stream.
fn two_os(own: &str, member: &str, res: &str, contents: &str, more: &[(u32, &str)]) -> Vec<u8> {
    let mut bodies = base();
    bodies.insert(
        2,
        String::from("<< /Type /Pages /Kids [3 0 R 12 0 R] /Count 2 >>"),
    );
    bodies.insert(3, pg(BOX, "<< >>", "4 0 R"));
    bodies.insert(12, pg(own, res, contents));
    for (number, body) in more {
        bodies.insert(*number, (*body).to_owned());
    }
    with_member(bodies, member)
}

/// The bodies with the member 10 of the object stream 7 and a cross-reference stream.
fn with_member(mut bodies: BTreeMap<u32, String>, member: &str) -> Vec<u8> {
    let header = "10 0 ";
    bodies.insert(
        7,
        format!(
            "<< /Type /ObjStm /N 1 /First {} /Length {} >>\nstream\n{header}{member}\nendstream",
            header.len(),
            header.len() + member.len()
        ),
    );
    let xref = bodies.keys().max().copied().unwrap_or(12) as usize + 1;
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

fn open(bytes: Vec<u8>) -> Result<Document, Error> {
    Document::open(Bytes::from(bytes), &Limits::default())
}

fn open_gs(bytes: Vec<u8>) -> Result<Document, Error> {
    Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
}

fn open_stop(bytes: Vec<u8>) -> Result<Document, Error> {
    Document::open_gs_reading_stop(Bytes::from(bytes), &Limits::default(), Repair::off())
}

fn boxes(doc: &Document) -> Vec<[f64; 4]> {
    (1..=doc.page_count())
        .map(|number| {
            let media = doc.page(number).unwrap().unwrap().media_box();
            [media.left, media.bottom, media.right, media.top]
        })
        .collect()
}

fn streams(doc: &Document, number: usize) -> Result<(Vec<Option<ObjId>>, Vec<Warning>), Error> {
    let page = doc.page(number).unwrap()?;
    let read = page.contents()?;
    Ok((
        read.value.iter().map(|value| value.id()).collect(),
        read.warnings,
    ))
}

fn codes<'a>(warnings: &'a [Warning], code: &str) -> Vec<&'a str> {
    warnings
        .iter()
        .filter(|warning| warning.code == code)
        .map(|warning| warning.text.as_str())
        .collect()
}

/// D1: `/Contents` by a two-link chain is the stream at its end.
#[test]
fn contents_by_a_chain_is_the_stream_at_its_end() {
    let doc = open(two(
        BOX,
        "<< >>",
        "20 0 R",
        &[(20, "21 0 R"), (21, "4 0 R")],
    ))
    .unwrap();
    let (ids, _) = streams(&doc, 2).unwrap();
    assert_eq!(ids, vec![Some(id(4))]);
}

/// D1: a `/Kids` item by a chain is the page at its end, page 2 held by object 11.
#[test]
fn a_kids_item_by_a_chain_is_the_page_at_its_end() {
    let more = [
        (2, "<< /Type /Pages /Kids [10 0 R 20 0 R] /Count 2 >>"),
        (20, "21 0 R"),
        (21, "11 0 R"),
    ];
    let doc = open(two(TALL, "<< >>", "4 0 R", &more)).unwrap();
    assert_eq!(
        boxes(&doc),
        vec![[0.0, 0.0, 100.0, 60.0], [0.0, 0.0, 50.0, 100.0]]
    );
    assert_eq!(doc.page(2).unwrap().unwrap().holder(), id(11));
    // S1-143 T4 (D4): the stop variant reads it by the standard too (§7.3.10); gs follows no
    // such item and exits 1 under `-dPDFSTOPONERROR` (`s1130_pw125`, `gsstop`, `pwstop`).
    let doc = open_stop(kid_chain()).unwrap();
    assert_eq!(
        boxes(&doc),
        vec![[0.0, 0.0, 100.0, 60.0], [0.0, 0.0, 50.0, 100.0]]
    );
}

/// D1: the root's `/Kids` and the catalog `/Pages` by chains.
#[test]
fn kids_and_pages_by_chains_give_the_pages() {
    let more = [
        (1, "<< /Type /Catalog /Pages 30 0 R >>"),
        (30, "31 0 R"),
        (31, "2 0 R"),
        (2, "<< /Type /Pages /Kids 20 0 R /Count 2 >>"),
        (20, "21 0 R"),
        (21, "22 0 R"),
        (22, "[10 0 R 11 0 R]"),
    ];
    let doc = open(two(TALL, "<< >>", "4 0 R", &more)).unwrap();
    assert_eq!(
        boxes(&doc),
        vec![[0.0, 0.0, 100.0, 60.0], [0.0, 0.0, 50.0, 100.0]]
    );
}

/// D1: the page `/Resources` by a chain.
#[test]
fn resources_by_a_chain_hold_the_form() {
    let more = [(20, "21 0 R"), (21, "22 0 R"), (22, X0)];
    let doc = open(two(BOX, "20 0 R", "6 0 R", &more)).unwrap();
    let page = doc.page(2).unwrap().unwrap();
    let found = page.resources().lookup(Category::XObject, b"X0").unwrap();
    assert_eq!(found.value.and_then(|value| value.id()), Some(id(5)));
}

/// D1: `/Annots` by a chain and an `/Annots` item by a chain.
#[test]
fn annots_by_a_chain_and_an_item_by_a_chain() {
    let key = [
        (20, "21 0 R"),
        (21, "30 0 R"),
        (30, "[22 0 R]"),
        (22, ANNOT),
    ];
    let item = [(20, "21 0 R"), (21, "22 0 R"), (22, ANNOT)];
    for (annots, more) in [("20 0 R", &key[..]), ("[20 0 R]", &item[..])] {
        let own = format!("{BOX} /Annots {annots}");
        let doc = open(two(&own, "<< >>", "4 0 R", more)).unwrap();
        let page = doc.page(2).unwrap().unwrap();
        assert_eq!(page.annotations().unwrap().value.len(), 1, "{annots}");
    }
    // An appearance `/BBox` by a two-link chain places the annotation as the array itself
    // (`Annotation::placement`, `geometry::resolve`, shared with `transfer/form.rs`).
    let form = |bbox: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /Resources << >> /BBox {bbox}"),
            "0 g 0 0 20 20 re f",
        )
    };
    let place = |bbox: &str, more: &[(u32, &str)]| {
        let mut more = more.to_vec();
        let body = form(bbox);
        more.extend([(22, ANNOT), (23, body.as_str())]);
        let own = format!("{BOX} /Annots [22 0 R]");
        let doc = open(two(&own, "<< >>", "4 0 R", &more)).unwrap();
        let page = doc.page(2).unwrap().unwrap();
        let annots = page.annotations().unwrap().value;
        annots[0].placement(&doc).unwrap()
    };
    let chained = place("20 0 R", &[(20, "21 0 R"), (21, "[0 0 20 20]")]);
    assert!(matches!(chained, Place::Stamp { .. }), "{chained:?}");
    assert_eq!(chained, place("[0 0 20 20]", &[]));
}

/// D1: a chain that ends at null or at an undefined object is that value.
#[test]
fn a_chain_to_null_or_to_an_undefined_object_is_no_contents() {
    let doc = open(two(BOX, "<< >>", "20 0 R", &[(20, "21 0 R"), (21, "null")])).unwrap();
    assert_eq!(streams(&doc, 2).unwrap().0, Vec::new());
    let doc = open(two(
        BOX,
        "<< >>",
        "20 0 R",
        &[(20, "21 0 R"), (21, "99 0 R")],
    ))
    .unwrap();
    let (ids, warnings) = streams(&doc, 2).unwrap();
    assert_eq!(ids, Vec::new());
    assert_eq!(codes(&warnings, "pdf.missing_object").len(), 1);
}

/// The `/Kids` item file of [`a_kids_item_by_a_chain_is_the_page_at_its_end`].
fn kid_chain() -> Vec<u8> {
    let more = [
        (2, "<< /Type /Pages /Kids [10 0 R 20 0 R] /Count 2 >>"),
        (20, "21 0 R"),
        (21, "11 0 R"),
    ];
    two(TALL, "<< >>", "4 0 R", &more)
}

/// D1, edits: the inner link of a chain read at open is watched; the end memo is emptied at the
/// end of `Document::batch` and `Document::edit_pages` and on a rollback.
#[test]
fn an_edit_of_an_inner_link_rebuilds_the_view() {
    let mut doc = open(kid_chain()).unwrap();
    let looped = doc.batch(|batch| batch.put(id(21), Put::Object(Object::Ref(id(20)))));
    assert!(looped.is_err(), "the rebuild refuses the loop");
    assert_eq!(doc.follow(id(20)).unwrap(), Chain::End(id(11)));
    doc.batch(|batch| batch.put(id(21), Put::Object(Object::Ref(id(10)))))
        .unwrap();
    assert_eq!(boxes(&doc), vec![[0.0, 0.0, 100.0, 60.0]; 2]);
    // The same edit through `edit_pages`, which does not pass `Document::batch`.
    let mut doc = open(kid_chain()).unwrap();
    doc.edit_pages(|edit| edit.batch().put(id(21), Put::Object(Object::Ref(id(10)))))
        .unwrap();
    assert_eq!(doc.follow(id(20)).unwrap(), Chain::End(id(10)));
    assert_eq!(boxes(&doc), vec![[0.0, 0.0, 100.0, 60.0]; 2]);
}

/// D1: a page move on trees read past chains (`edit/pages.rs`).
#[test]
fn a_page_moves_in_trees_read_past_chains() {
    let key = [
        (2, "<< /Type /Pages /Kids 20 0 R /Count 2 >>"),
        (20, "21 0 R"),
        (21, "22 0 R"),
        (22, "[10 0 R 11 0 R]"),
    ];
    for bytes in [two(TALL, "<< >>", "4 0 R", &key), kid_chain()] {
        let mut doc = open(bytes).unwrap();
        doc.move_page(2, 1).unwrap();
        assert_eq!(
            boxes(&doc),
            vec![[0.0, 0.0, 50.0, 100.0], [0.0, 0.0, 100.0, 60.0]]
        );
    }
}

const LOOP: [(u32, &str); 2] = [(20, "21 0 R"), (21, "20 0 R")];
const P3: &str =
    "<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 4 0 R /MediaBox [0 0 70 50] >>";

fn stopped(error: &Error) -> bool {
    error.message.ends_with(ifpdf_model::GS_STOP)
}

/// D2: a `/Contents` item by a chain is read, with one note; an intermediate node's `/Kids` item
/// by a chain is followed with none.
#[test]
fn chained_items_note_where_gs_departs_and_only_there() {
    let more = [(20, "21 0 R"), (21, "4 0 R")];
    for (contents, count) in [("[20 0 R]", 1), ("[4 0 R 20 0 R]", 2)] {
        let doc = open(two(BOX, "<< >>", contents, &more)).unwrap();
        let (ids, warnings) = streams(&doc, 2).unwrap();
        assert_eq!(ids.len(), count, "{contents}");
        assert_eq!(codes(&warnings, "pdf.by_standard").len(), 1, "{contents}");
    }
    let deep = [
        (2, "<< /Type /Pages /Kids [10 0 R 30 0 R] /Count 2 >>"),
        (
            30,
            "<< /Type /Pages /Parent 2 0 R /Kids [20 0 R] /Count 1 >>",
        ),
        (20, "21 0 R"),
        (21, "11 0 R"),
    ];
    let doc = open(two(TALL, "<< >>", "4 0 R", &deep)).unwrap();
    assert_eq!(doc.page_count(), 2);
    assert_eq!(codes(doc.warnings(), "pdf.by_standard"), Vec::<&str>::new());
}

/// D3: under the stop variant the page's own `/Resources`, `/Annots` and an `/Annots` item by a
/// chain refuse; an ancestor's `/Resources` does not; the gs reading reads them with no note.
#[test]
fn the_stop_variant_refuses_chains_gs_stops_on() {
    let none = two(BOX, "20 0 R", "4 0 R", &[(20, "21 0 R"), (21, X0)]);
    let error = open_stop(none.clone())
        .unwrap()
        .page(2)
        .unwrap()
        .unwrap_err();
    assert!(stopped(&error), "{error}");
    let page_ok = open_gs(none)
        .unwrap()
        .page(2)
        .unwrap()
        .unwrap()
        .warnings()
        .to_vec();
    assert!(
        page_ok
            .iter()
            .all(|w| w.code != "pdf.by_standard" && w.code != "pdf.gs_repair")
    );
    let root = [
        (
            2,
            "<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 2 /Resources 20 0 R >>",
        ),
        (
            11,
            "<< /Type /Page /Parent 2 0 R /Contents 6 0 R /MediaBox [0 0 100 60] >>",
        ),
        (20, "21 0 R"),
        (21, X0),
    ];
    assert!(
        open_stop(two(BOX, "<< >>", "4 0 R", &root))
            .unwrap()
            .page(2)
            .unwrap()
            .is_ok()
    );
    let key = [(20, "21 0 R"), (21, "[22 0 R]"), (22, ANNOT)];
    let item = [(20, "21 0 R"), (21, "22 0 R"), (22, ANNOT)];
    for (annots, more) in [("20 0 R", &key[..]), ("[20 0 R]", &item[..])] {
        let own = format!("{BOX} /Annots {annots}");
        let doc = open_stop(two(&own, "<< >>", "4 0 R", more)).unwrap();
        let error = doc.page(2).unwrap().unwrap().annotations().unwrap_err();
        assert!(stopped(&error), "{annots}: {error}");
    }
}

/// D4: a loop refuses in the default reading, named by the object the walk meets again, also when
/// an earlier read walked the cycle from another object. An item of the root's `/Kids` that loops
/// is skipped in every reading since S1-157 D1 (a), its note naming that object.
#[test]
fn a_loop_refuses_naming_the_object_met_again() {
    let names = |error: Error, at: &str| {
        assert!(
            error.message.contains(&format!("loops at object {at}")),
            "{error}"
        );
    };
    let annots = format!("{BOX} /Annots 21 0 R");
    let doc = open(two(&annots, "<< >>", "20 0 R", &LOOP)).unwrap();
    let page = doc.page(2).unwrap().unwrap();
    names(page.contents().unwrap_err(), "20 0");
    names(page.annotations().unwrap_err(), "21 0");
    let doc = open(two(BOX, "20 0 R", "4 0 R", &LOOP)).unwrap();
    names(doc.page(2).unwrap().unwrap_err(), "20 0");
    let kids = [
        (2, "<< /Type /Pages /Kids [10 0 R 20 0 R] /Count 2 >>"),
        LOOP[0],
        LOOP[1],
    ];
    let doc = open(two(TALL, "<< >>", "4 0 R", &kids)).unwrap();
    let notes = codes(doc.warnings(), "pdf.gs_repair");
    assert!(
        notes.len() == 1 && notes[0].contains("loops at object 20 0"),
        "{notes:?}"
    );
}

/// D5 (a): a member or a loop as `/Contents` is no content under the gs reading.
#[test]
fn an_unusable_contents_entry_is_no_content_under_the_gs_reading() {
    let member = two_os(BOX, "4 0 R", "<< >>", "10 0 R", &[]);
    let cycle = two(BOX, "<< >>", "20 0 R", &LOOP);
    for bytes in [member.clone(), cycle] {
        let doc = open_gs(bytes.clone()).unwrap();
        let (ids, warnings) = streams(&doc, 2).unwrap();
        assert_eq!(ids, Vec::new());
        let notes = codes(&warnings, "pdf.gs_repair");
        assert!(
            notes.len() == 1 && notes[0].ends_with("no content is drawn, as gs does"),
            "{notes:?}"
        );
        let error = streams(&open_stop(bytes).unwrap(), 2).unwrap_err();
        assert!(stopped(&error), "{error}");
    }
    assert!(
        streams(&open(member).unwrap(), 2)
            .unwrap_err()
            .is_single_reference()
    );
}

/// D5 (b): a member as a `/Contents` item is skipped; a loop item refuses.
#[test]
fn a_member_contents_item_is_skipped_under_the_gs_reading() {
    let doc = open_gs(two_os(BOX, "4 0 R", "<< >>", "[10 0 R 4 0 R]", &[])).unwrap();
    let (ids, warnings) = streams(&doc, 2).unwrap();
    assert_eq!(ids, vec![Some(id(4))]);
    assert_eq!(codes(&warnings, "pdf.gs_repair").len(), 1, "{warnings:?}");
    assert_eq!(codes(&warnings, "pdf.beyond_gs").len(), 1, "{warnings:?}");
    let doc = open_gs(two_os(BOX, "4 0 R", "<< >>", "[4 0 R 10 0 R]", &[])).unwrap();
    let (ids, warnings) = streams(&doc, 2).unwrap();
    assert_eq!(ids, vec![Some(id(4))]);
    assert_eq!(codes(&warnings, "pdf.beyond_gs"), Vec::<&str>::new());
    let doc = open_gs(two(BOX, "<< >>", "[20 0 R 4 0 R]", &LOOP)).unwrap();
    assert!(streams(&doc, 2).is_err());
}

/// D5 (c): the page's own `/Resources` as a member or a loop is read as `<< >>`, nothing inherited.
#[test]
fn unusable_own_resources_inherit_nothing() {
    let root = format!("<< /Type /Pages /Kids [3 0 R 12 0 R] /Count 2 /Resources {X0} >>");
    let member = two_os(BOX, "21 0 R", "10 0 R", "6 0 R", &[(2, &root), (21, X0)]);
    let root = format!("<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 2 /Resources {X0} >>");
    let cycle = two(BOX, "20 0 R", "6 0 R", &[(2, &root), LOOP[0], LOOP[1]]);
    for bytes in [member, cycle] {
        let doc = open_gs(bytes).unwrap();
        let page = doc.page(2).unwrap().unwrap();
        let found = page.resources().lookup(Category::XObject, b"X0").unwrap();
        assert!(found.value.is_none());
        let notes = codes(page.warnings(), "pdf.gs_repair");
        assert!(
            notes.len() == 1 && notes[0].ends_with("read as no resources, as gs does"),
            "{notes:?}"
        );
    }
}

/// D5 (e): a member or a loop as the middle item of the root's `/Kids` is skipped; deeper it
/// refuses.
#[test]
fn an_unusable_root_kids_item_is_skipped() {
    let mut bodies = base();
    bodies.insert(
        2,
        String::from("<< /Type /Pages /Kids [3 0 R 10 0 R 13 0 R] /Count 3 >>"),
    );
    bodies.insert(3, pg(BOX, "<< >>", "4 0 R"));
    bodies.insert(12, pg(TALL, "<< >>", "4 0 R"));
    bodies.insert(13, P3.to_owned());
    let member = with_member(bodies.clone(), "12 0 R");
    let kids = [
        (
            2,
            "<< /Type /Pages /Kids [10 0 R 20 0 R 13 0 R] /Count 3 >>",
        ),
        (13, P3),
        LOOP[0],
        LOOP[1],
    ];
    let cycle = two(TALL, "<< >>", "4 0 R", &kids);
    for bytes in [member, cycle] {
        let doc = open_gs(bytes.clone()).unwrap();
        assert_eq!(
            boxes(&doc),
            vec![[0.0, 0.0, 100.0, 60.0], [0.0, 0.0, 70.0, 50.0]]
        );
        let notes = codes(doc.warnings(), "pdf.gs_repair");
        assert!(
            notes.len() == 1 && notes[0].ends_with("the item is skipped, as gs does"),
            "{notes:?}"
        );
        assert!(!codes(doc.warnings(), "pdf.beyond_gs").is_empty());
        assert!(stopped(&open_stop(bytes).unwrap_err()));
    }
    bodies.insert(
        2,
        String::from("<< /Type /Pages /Kids [3 0 R 30 0 R] /Count 2 >>"),
    );
    bodies.insert(
        30,
        String::from("<< /Type /Pages /Parent 2 0 R /Kids [10 0 R] /Count 1 >>"),
    );
    bodies.remove(&13);
    assert!(open_gs(with_member(bodies, "12 0 R")).is_err());
}

/// S1-159 T5 (D2, D6, D8): under the gs reading a `/Contents` stream under a filter the engine
/// cannot read is no part, alone or as an array item, and an abbreviation stays read; a direct
/// integer `/Contents` is no content and a direct integer `/Resources` is no resources, not
/// inherited. A `/Contents` stream whose external file gives no data is no part under the gs
/// reading and stays listed without it (the interpreter skips it then: `ifpdf-content`
/// `gs_stop.rs`, coordinator ruling 4 (1)). Without the gs reading the others refuse as before; the
/// stop variant refuses each.
#[test]
fn contents_skipped_and_direct_integers_as_gs() {
    let folder = std::env::temp_dir().join(format!(
        "contents_skipped_and_direct_integers_as_gs-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    let xxx = stream("/Filter /XXXDecode", "junk");
    let fl = stream("/Filter /Fl", "junk");
    let missing = stream("/F (missing.bin)", "junk");
    let more = [
        (30, xxx.as_str()),
        (31, fl.as_str()),
        (32, missing.as_str()),
    ];
    let page = |res: &str, contents: &str| two(BOX, res, contents, &more);
    let with_folder = |opened: Result<Document, Error>| {
        opened.map(|mut doc| {
            doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
            doc
        })
    };
    let read = |opened: Result<Document, Error>| streams(&with_folder(opened)?, 2);
    // D2: alone and as an array item; the abbreviation `/Fl` is read.
    for (contents, kept) in [
        ("30 0 R", vec![]),
        ("[4 0 R 30 0 R 6 0 R]", vec![Some(id(4)), Some(id(6))]),
    ] {
        let (got, warnings) = read(open_gs(page("<< >>", contents))).unwrap();
        assert_eq!(got, kept, "{contents}");
        let notes = codes(&warnings, "pdf.gs_repair");
        assert!(
            notes.len() == 1
                && notes[0] == "/Contents: stream with the filter /XXXDecode skipped, as gs does",
            "{notes:?}"
        );
        assert_eq!(
            read(open(page("<< >>", contents))).unwrap().0.len(),
            kept.len() + 1
        );
        assert!(stopped(
            &read(open_stop(page("<< >>", contents))).unwrap_err()
        ));
    }
    let (got, _) = read(open_gs(page("<< >>", "31 0 R"))).unwrap();
    assert_eq!(got, vec![Some(id(31))]);
    // D6: a direct integer `/Contents`.
    let (got, warnings) = read(open_gs(page("<< >>", "5"))).unwrap();
    assert!(got.is_empty() && codes(&warnings, "pdf.gs_repair").len() == 1);
    assert!(read(open(page("<< >>", "5"))).is_err());
    assert!(stopped(&read(open_stop(page("<< >>", "5"))).unwrap_err()));
    // D6: a direct integer `/Resources` under a parent with `/Resources`.
    let root = format!("<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 2 /Resources {X0} >>");
    let integer = two(BOX, "7", "6 0 R", &[(2, &root)]);
    let doc = open_gs(integer.clone()).unwrap();
    let got = doc.page(2).unwrap().unwrap();
    let found = got.resources().lookup(Category::XObject, b"X0").unwrap();
    assert!(found.value.is_none());
    let notes = codes(got.warnings(), "pdf.gs_repair");
    assert!(
        notes.len() == 1 && notes[0].ends_with("read as no resources, as gs does"),
        "{notes:?}"
    );
    assert!(open(integer.clone()).unwrap().page(2).unwrap().is_err());
    let stop = open_stop(integer).unwrap();
    assert!(stopped(&stop.page(2).unwrap().unwrap_err()));
    // D8: an external file that gives no data: no part under the gs reading, listed without it.
    let (got, warnings) = read(open_gs(page("<< >>", "32 0 R"))).unwrap();
    assert!(got.is_empty());
    assert_eq!(
        codes(&warnings, "pdf.external_file").len(),
        1,
        "{warnings:?}"
    );
    let (got, warnings) = read(open(page("<< >>", "32 0 R"))).unwrap();
    assert_eq!(got, vec![Some(id(32))]);
    assert!(codes(&warnings, "pdf.external_file").is_empty());
    assert!(stopped(
        &read(open_stop(page("<< >>", "32 0 R"))).unwrap_err()
    ));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Removes a test's temporary folder when the test ends, also when an assertion fails first
/// (a rollback run of the S1-159 tests fails them on purpose).
struct Cleanup(std::path::PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
