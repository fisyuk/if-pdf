//! A page as a form XObject (brief S1-33, A3, model): geometry, content, group, page data, source,
//! version, repeat, annotations — the form XObject structure. The plates are in
//! `ifpdf-render/tests/transfer.rs`.
use std::collections::BTreeSet;

use ifpdf_cos::testing::{ascii85, flat, lzw_encode, zlib};
use ifpdf_model::filter::Work;
use ifpdf_model::{
    Body, BoxKind, Bytes, Dict, Document, ErrorKind, Form, FormGroup, FormOptions, Layout, Limits,
    Moved, ObjId, Object, SaveOptions, Stamp, Transfer, Version,
};

const V17: Version = Version { major: 1, minor: 7 };

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn stream(entries: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// The source of version `version`: catalog 1 (`catalog` — extra entries), tree 2, page 3 with the
/// entries `page`, the other bodies `extra`.
fn source(version: &str, catalog: &str, page: &str, extra: &[(u32, Vec<u8>)]) -> Document {
    let cat = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let pg = format!("<< /Type /Page /Parent 2 0 R {page} >>");
    let mut objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, cat.as_bytes()),
        (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, 0, pg.as_bytes()),
    ];
    objects.extend(extra.iter().map(|(n, b)| (*n, 0, b.as_slice())));
    open(&flat(version, &objects))
}

fn simple(page: &str, extra: &[(u32, Vec<u8>)]) -> Document {
    source("1.7", "", page, extra)
}

fn fresh() -> Document {
    Document::new(V17, &Limits::default()).unwrap()
}

fn changed(doc: &Document) -> BTreeSet<ObjId> {
    doc.store().changed().collect()
}

fn form(
    src: &Document,
    target: &mut Document,
    group: FormGroup,
) -> Result<Moved<Vec<Form>>, ifpdf_model::Error> {
    Transfer::new(src).forms(target, &[1], &FormOptions::new(group))
}

/// A stream dictionary and the decompressed data.
fn stream_of(doc: &Document, at: ObjId) -> (Dict, Vec<u8>) {
    let Body::Stream(stream) = doc.get(at).unwrap().unwrap().body.clone() else {
        panic!("not a stream");
    };
    let mut data = Vec::new();
    doc.decode(&stream, usize::MAX, &mut Work::new(usize::MAX), |chunk| {
        data.extend_from_slice(chunk)
    })
    .unwrap();
    (stream.dict, data)
}

fn deref(doc: &Document, object: &Object) -> Object {
    match object {
        Object::Ref(at) => match doc.get(*at).unwrap().unwrap().body.clone() {
            Body::Object(object) => object,
            Body::Stream(stream) => Object::Dict(stream.dict),
        },
        other => other.clone(),
    }
}

fn sub(doc: &Document, dict: &Dict, key: &[u8]) -> Dict {
    match deref(doc, dict.get(key).unwrap_or(&Object::Null)) {
        Object::Dict(dict) => dict,
        other => panic!(
            "{} is not a dictionary: {other:?}",
            String::from_utf8_lossy(key)
        ),
    }
}

fn numbers(object: &Object) -> Vec<f64> {
    let Object::Array(items) = object else {
        panic!("not an array: {object:?}");
    };
    items
        .iter()
        .map(|item| match item {
            Object::Int(v) => *v as f64,
            Object::Real(r) => r.value(),
            other => panic!("{other:?}"),
        })
        .collect()
}

fn apply(m: &[f64], x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn keys(dict: &Dict) -> Vec<String> {
    dict.iter()
        .map(|(k, _)| String::from_utf8_lossy(k.as_bytes()).into_owned())
        .collect()
}

const MARK: &[u8] = b"0 g 0 0 20 20 re f";

/// Geometry (R6): rotations × a shifted CropBox × `/UserUnit` 1 and 2. `/BBox` is the box in page
/// coordinates; `/Matrix` maps the box to `[0 0 size]`, and the lower left corner of the box to the
/// display corner by the rotation (clockwise: 0 — (0,0), 90 — (0,H), 180 — (W,H), 270 — (W,0)); the
/// boxes are in the form XObject space.
#[test]
fn geometry_follows_rotate_crop_and_user_unit() {
    for rotate in [0, 90, 180, 270] {
        for unit in [1.0, 2.0] {
            let page = format!(
                "/MediaBox [0 0 200 100] /CropBox [10 5 150 95] /TrimBox [20 10 140 90] /Rotate {rotate} /UserUnit {unit} /Contents 4 0 R"
            );
            let src = simple(&page, &[(4, stream("", MARK))]);
            let mut target = fresh();
            let moved = form(&src, &mut target, FormGroup::Drop).unwrap();
            let f = &moved.value[0];
            let (dict, _) = stream_of(&target, f.id);
            assert_eq!(
                numbers(dict.get(b"BBox").unwrap()),
                [10.0, 5.0, 150.0, 95.0]
            );
            let m = numbers(dict.get(b"Matrix").unwrap());
            let (w, h) = (140.0 * unit, 90.0 * unit);
            let size = if rotate % 180 == 0 { (w, h) } else { (h, w) };
            assert_eq!(f.size, size, "r {rotate} u {unit}");
            let corner = apply(&m, 10.0, 5.0);
            let expected = match rotate {
                0 => (0.0, 0.0),
                90 => (0.0, size.1),
                180 => (size.0, size.1),
                _ => (size.0, 0.0),
            };
            assert_eq!(corner, expected, "r {rotate} u {unit}");
            let far = apply(&m, 150.0, 95.0);
            assert!(
                [far.0, far.1] == [size.0 - expected.0, size.1 - expected.1],
                "opposite corner"
            );
            assert_eq!(
                (
                    f.boxes.crop.left,
                    f.boxes.crop.bottom,
                    f.boxes.crop.right,
                    f.boxes.crop.top
                ),
                (0.0, 0.0, size.0, size.1)
            );
            let trim = f.boxes.trim;
            assert_eq!(
                (trim.right - trim.left, trim.top - trim.bottom),
                if rotate % 180 == 0 {
                    (120.0 * unit, 80.0 * unit)
                } else {
                    (80.0 * unit, 120.0 * unit)
                }
            );
            // The Trim position — the source corners through `/Matrix` (M7 of the diff review).
            let (a, b) = (apply(&m, 20.0, 10.0), apply(&m, 140.0, 90.0));
            assert_eq!(
                (trim.left, trim.bottom, trim.right, trim.top),
                (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)),
                "Trim r {rotate} u {unit}"
            );
        }
    }
}

/// `clip` Media, Crop, Trim — `/BBox` by the box; the identity — without `/Matrix`.
#[test]
fn clip_and_identity() {
    let src = simple(
        "/MediaBox [0 0 200 100] /TrimBox [20 10 140 90] /Contents 4 0 R",
        &[(4, stream("", MARK))],
    );
    for (clip, bbox) in [
        (BoxKind::Media, [0.0, 0.0, 200.0, 100.0]),
        (BoxKind::Crop, [0.0, 0.0, 200.0, 100.0]),
        (BoxKind::Trim, [20.0, 10.0, 140.0, 90.0]),
    ] {
        let mut target = fresh();
        let options = FormOptions {
            clip,
            ..FormOptions::new(FormGroup::Drop)
        };
        let moved = Transfer::new(&src)
            .forms(&mut target, &[1], &options)
            .unwrap();
        let (dict, _) = stream_of(&target, moved.value[0].id);
        assert_eq!(numbers(dict.get(b"BBox").unwrap()), bbox);
        assert_eq!(
            dict.get(b"Matrix").is_some(),
            clip == BoxKind::Trim,
            "{clip:?}"
        );
    }
}

/// One stream: raw bytes and filter keys (Flate, LZW with a predictor, A85 + Flate).
#[test]
fn single_stream_is_a_raw_slice() {
    let flate = zlib(MARK);
    let lzw = lzw_encode(MARK, true, 0).bytes;
    let both = ascii85(&zlib(MARK));
    for (entries, data) in [
        ("/Filter /FlateDecode", flate),
        (
            "/Filter /LZWDecode /DecodeParms << /Predictor 1 /EarlyChange 1 >>",
            lzw,
        ),
        ("/Filter [/ASCII85Decode /FlateDecode] /DL 18", both),
    ] {
        let src = simple(
            "/MediaBox [0 0 50 50] /Contents 4 0 R",
            &[(4, stream(entries, &data))],
        );
        let mut target = fresh();
        let moved = form(&src, &mut target, FormGroup::Drop).unwrap();
        let Body::Stream(raw) = target.get(moved.value[0].id).unwrap().unwrap().body.clone() else {
            panic!("not a stream");
        };
        assert_eq!(&raw.data[..], &data[..], "{entries}");
        let Body::Stream(orig) = src.get(id(4)).unwrap().unwrap().body.clone() else {
            panic!();
        };
        for key in [&b"Filter"[..], b"DecodeParms", b"DL"] {
            assert_eq!(raw.dict.get(key), orig.dict.get(key));
        }
        assert_eq!(
            keys(&raw.dict),
            ["Type", "Subtype", "BBox", "Resources"]
                .into_iter()
                .chain(
                    ["Filter", "DecodeParms", "DL"]
                        .into_iter()
                        .filter(|k| orig.dict.contains_key(k.as_bytes()))
                )
                .chain(["Length"])
                .collect::<Vec<_>>()
        );
        let (_, decoded) = stream_of(&target, moved.value[0].id);
        assert_eq!(decoded, MARK);
    }
}

/// An array of three parts where `1 0 0` is in the first and `rg` in the second: a join by LF.
/// Without `/Contents` — an empty form XObject; without `/Resources` — `<< >>`; `q` without `Q` —
/// as is.
#[test]
fn parts_are_joined_and_unbalanced_content_is_kept() {
    let src = simple(
        "/MediaBox [0 0 50 50] /Contents [4 0 R 5 0 R 6 0 R]",
        &[
            (4, stream("/Filter /FlateDecode", &zlib(b"1 0 0"))),
            (5, stream("", b"rg 0 0 10")),
            (6, stream("", b"10 re f")),
        ],
    );
    let mut target = fresh();
    let moved = form(&src, &mut target, FormGroup::Drop).unwrap();
    let (dict, data) = stream_of(&target, moved.value[0].id);
    assert_eq!(data, b"1 0 0\nrg 0 0 10\n10 re f");
    assert!(!dict.contains_key(b"Filter"));
    assert_eq!(dict.get(b"Resources"), Some(&Object::Dict(Dict::default())));

    let empty = simple("/MediaBox [0 0 50 50]", &[]);
    let mut target2 = fresh();
    let moved = form(&empty, &mut target2, FormGroup::Drop).unwrap();
    assert!(stream_of(&target2, moved.value[0].id).1.is_empty());

    let open_q = simple(
        "/MediaBox [0 0 50 50] /Contents 4 0 R /Resources 5 0 R",
        &[
            (4, stream("", b"q 1 0 0 rg 0 0 5 5 re f")),
            (5, b"<< /ProcSet [/PDF] >>".to_vec()),
        ],
    );
    let mut target3 = fresh();
    let moved = form(&open_q, &mut target3, FormGroup::Drop).unwrap();
    let (dict, data) = stream_of(&target3, moved.value[0].id);
    assert_eq!(data, b"q 1 0 0 rg 0 0 5 5 re f");
    assert!(
        matches!(dict.get(b"Resources"), Some(Object::Ref(_))),
        "indirect resources — by reference"
    );
}

/// The group (R8): `Isolate` without `/Group` — `<< /S /Transparency /I true >>`; a copy of
/// `/Group` — a direct dictionary with `/I true` in place; `Drop` — without a group, with a count;
/// `AsIs` — as in the source; `/S /Foo` and without `/S` — not a transparency group.
#[test]
fn group_by_choice() {
    let page = |group: &str| {
        simple(
            &format!("/MediaBox [0 0 50 50] /Contents 4 0 R {group}"),
            &[
                (4, stream("", MARK)),
                (
                    5,
                    b"<< /S /Transparency /I false /CS /DeviceRGB /K true >>".to_vec(),
                ),
            ],
        )
    };
    let group_of = |src: &Document, choice: FormGroup| {
        let mut target = fresh();
        let moved = form(src, &mut target, choice).unwrap();
        let (dict, _) = stream_of(&target, moved.value[0].id);
        (
            dict.get(b"Group").map(|g| deref(&target, g)),
            dict.get(b"Group").cloned(),
            moved,
        )
    };
    let fresh = Object::Dict(
        Dict::from_pairs(vec![
            (
                ifpdf_model::Name::new("S"),
                Object::Name(ifpdf_model::Name::new("Transparency")),
            ),
            (ifpdf_model::Name::new("I"), Object::Bool(true)),
        ])
        .unwrap(),
    );
    let none = page("");
    let (group, _, moved) = group_of(&none, FormGroup::Isolate);
    assert_eq!(group, Some(fresh.clone()));
    assert_eq!(moved.value[0].isolated, Some(true));

    let rgb = page("/Group 5 0 R");
    let (group, raw, moved) = group_of(&rgb, FormGroup::Isolate);
    assert!(
        matches!(raw, Some(Object::Dict(_))),
        "the copy of /Group is a direct dictionary"
    );
    let Some(Object::Dict(group)) = group else {
        panic!()
    };
    assert_eq!(keys(&group), ["S", "I", "CS", "K"]);
    assert_eq!(group.get(b"I"), Some(&Object::Bool(true)));
    assert_eq!(moved.report.groups_dropped, 0);

    let (group, _, moved) = group_of(&rgb, FormGroup::Drop);
    assert_eq!(group, None);
    assert_eq!(moved.report.groups_dropped, 1);
    assert_eq!(moved.value[0].isolated, None);

    let (group, raw, moved) = group_of(&rgb, FormGroup::AsIs);
    assert!(matches!(raw, Some(Object::Ref(_))));
    let Some(Object::Dict(group)) = group else {
        panic!()
    };
    assert_eq!(group.get(b"I"), Some(&Object::Bool(false)));
    assert_eq!(
        group.get(b"CS"),
        Some(&Object::Name(ifpdf_model::Name::new("DeviceRGB")))
    );
    assert_eq!(moved.value[0].isolated, Some(false));

    for odd in [
        "/Group << /S /Foo /CS /DeviceRGB >>",
        "/Group << /CS /DeviceRGB >>",
    ] {
        let src = page(odd);
        assert_eq!(
            group_of(&src, FormGroup::Isolate).0,
            Some(fresh.clone()),
            "{odd}"
        );
        let (group, _, moved) = group_of(&src, FormGroup::Drop);
        assert_eq!((group, moved.report.groups_dropped), (None, 1), "{odd}");
        let (group, _, _) = group_of(&src, FormGroup::AsIs);
        assert!(group.is_some(), "{odd}: as in the source");
    }
}

/// The join of `/Contents` parts is from one call budget (the target's `file_bytes`), uncompressed
/// parts are charged too: 20 uncompressed parts of 100,000 bytes at a limit of 1,000,000 — `Limit`,
/// the target is not touched; the same with twenty references to one part.
#[test]
fn unfiltered_parts_are_charged() {
    const PART: usize = 100_000;
    let limits = Limits {
        file_bytes: 1_000_000,
        ..Limits::default()
    };
    let part = |k: u32| {
        let mut data = vec![b' '; PART];
        data[0] = b'0' + (k % 10) as u8;
        stream("", &data)
    };
    for shared in [false, true] {
        let numbers: Vec<u32> = (0..20).map(|k| if shared { 10 } else { 10 + k }).collect();
        let contents: String = numbers.iter().map(|n| format!("{n} 0 R ")).collect();
        let mut extra: Vec<(u32, Vec<u8>)> = Vec::new();
        for &n in &numbers {
            if !extra.iter().any(|(m, _)| *m == n) {
                extra.push((n, part(n)));
            }
        }
        let src = simple(
            &format!("/MediaBox [0 0 10 10] /Contents [{contents}]"),
            &extra,
        );
        let mut target = Document::new(V17, &limits).unwrap();
        let before = changed(&target);
        let error = form(&src, &mut target, FormGroup::Drop)
            .map(|_| ())
            .unwrap_err();
        assert!(decode_limit(&error), "{shared}: {error:?}");
        assert_eq!(changed(&target), before);
    }
}

/// Transfer decompression budget refusal, not Store edit memory.
fn decode_limit(error: &ifpdf_model::Error) -> bool {
    error.kind == ErrorKind::Limit && error.message.contains("budget")
}

/// A source of pages with a group `/CS [/ICCBased …]`: page k — the profile `profile(k)` (`None` —
/// the profile of page 0).
fn grouped(count: u32, limits: &Limits, profile: impl Fn(u32) -> Option<Vec<u8>>) -> Document {
    let kids: String = (0..count).map(|k| format!("{} 0 R ", 10 + k)).collect();
    let mut bodies: Vec<(u32, Vec<u8>)> = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>").into_bytes(),
        ),
    ];
    for k in 0..count {
        let at = match profile(k) {
            Some(body) => {
                bodies.push((100 + k, body));
                100 + k
            }
            None => 100,
        };
        bodies.push((
            10 + k,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Group << /S \
                 /Transparency /CS [/ICCBased {at} 0 R] >> >>"
            )
            .into_bytes(),
        ));
    }
    let objects: Vec<(u32, u16, &[u8])> =
        bodies.iter().map(|(n, b)| (*n, 0, b.as_slice())).collect();
    Document::open(Bytes::from(flat("1.7", &objects)), limits).unwrap()
}

/// Zh1 of the diff review: for a group profile the header is read, not the whole profile: a 2 MB
/// profile (Flate) with the source `file_bytes` of 1 MB is transferred.
#[test]
fn group_profile_header_only() {
    let limits = Limits {
        file_bytes: 1_000_000,
        ..Limits::default()
    };
    let mut data = vec![0u8; 2_000_000];
    data[16..20].copy_from_slice(b"RGB ");
    let source = grouped(1, &limits, |_| {
        Some(stream("/N 3 /Filter /FlateDecode", &zlib(&data)))
    });
    let mut target = fresh();
    let moved = Transfer::new(&source)
        .forms(&mut target, &[1], &FormOptions::new(FormGroup::Isolate))
        .unwrap();
    assert_eq!(moved.value[0].isolated, Some(true));
}

/// A Flate stream: `empty` empty stored blocks (5 bytes, no output), then `data`.
fn slow_flate(empty: usize, data: &[u8]) -> Vec<u8> {
    let packed = zlib(data);
    let mut out = packed[..2].to_vec();
    for _ in 0..empty {
        out.extend_from_slice(&[0, 0, 0, 0xFF, 0xFF]);
    }
    out.extend_from_slice(&packed[2..]);
    out
}

/// Security review Zh1: the fast reads of group profile headers charge the input and output against
/// the call budget (the source's `file_bytes`). 20 pages, each with its own profile: 10⁴ empty
/// blocks (50 KB without output), then 300 KB — each separately within the limit, together — a
/// decompression budget refusal, the target is not touched; one profile for all pages —
/// transferred.
#[test]
fn group_profile_reads_share_the_call_budget() {
    let limits = Limits {
        file_bytes: 2_000_000,
        ..Limits::default()
    };
    let profile = |k: u32| {
        let mut data = vec![0u8; 300_000];
        data[16..20].copy_from_slice(b"RGB ");
        data[299_999] = k as u8;
        stream("/N 3 /Filter /FlateDecode", &slow_flate(10_000, &data))
    };
    let pages: Vec<usize> = (1..=20).collect();
    let options = FormOptions::new(FormGroup::Isolate);
    let source = grouped(20, &limits, |k| (k == 0).then(|| profile(0)));
    let mut target = fresh();
    Transfer::new(&source)
        .forms(&mut target, &pages, &options)
        .unwrap();
    let source = grouped(20, &limits, |k| Some(profile(k)));
    let mut target = fresh();
    let before = changed(&target);
    let error = Transfer::new(&source)
        .forms(&mut target, &pages, &options)
        .map(|_| ())
        .unwrap_err();
    assert!(decode_limit(&error), "{error:?}");
    assert_eq!(changed(&target), before);
}

/// A group profile whose header cannot be collected by the fast read (a predictor row of 70,001
/// bytes) is decompressed whole from one call budget (the source's `file_bytes`), each once: ten
/// pages on one profile of ~280 KB are transferred, on ten different ones — a decompression budget
/// refusal (`Store` does not see such profiles: the compressed ones are small), the target is not
/// touched.
#[test]
fn group_profiles_share_one_budget() {
    const COLUMNS: usize = 70_000;
    let limits = Limits {
        file_bytes: 1_000_000,
        ..Limits::default()
    };
    let profile = |k: u32| {
        let mut rows = Vec::new();
        for row in 0..4 {
            let mut line = vec![0u8; COLUMNS + 1];
            if row == 0 {
                line[17..21].copy_from_slice(b"RGB ");
            }
            line[COLUMNS] = k as u8;
            rows.extend_from_slice(&line);
        }
        stream(
            &format!(
                "/N 3 /Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns {COLUMNS} >>"
            ),
            &zlib(&rows),
        )
    };
    let pages: Vec<usize> = (1..=10).collect();
    let options = FormOptions::new(FormGroup::Isolate);
    let source = grouped(10, &limits, |k| (k == 0).then(|| profile(0)));
    let mut target = fresh();
    Transfer::new(&source)
        .forms(&mut target, &pages, &options)
        .unwrap();
    let source = grouped(10, &limits, |k| Some(profile(k)));
    let mut target = fresh();
    let before = changed(&target);
    let error = Transfer::new(&source)
        .forms(&mut target, &pages, &options)
        .map(|_| ())
        .unwrap_err();
    assert!(decode_limit(&error), "{error:?}");
    assert_eq!(changed(&target), before);
}

/// A forbidden `/CS` of an isolated group — `Unsupported`, the target as before; ICCBased `RGB `
/// and CalRGB — the form XObject exists; a profile shorter than 20 bytes — `Malformed`.
#[test]
fn forbidden_group_spaces() {
    let profile = |space: &[u8; 4]| {
        let mut header = vec![0u8; 128];
        header[16..20].copy_from_slice(space);
        stream("/N 3 /Filter /FlateDecode", &zlib(&header))
    };
    type Case = (&'static str, Vec<(u32, Vec<u8>)>, Option<ErrorKind>);
    let cases: [Case; 11] = [
        (
            "/Lab << /WhitePoint [0.9505 1 1.089] >>",
            vec![],
            Some(ErrorKind::Unsupported),
        ),
        (
            "/ICCBased 6 0 R",
            vec![(6, profile(b"Lab "))],
            Some(ErrorKind::Unsupported),
        ),
        (
            "/ICCBased 6 0 R",
            vec![(6, profile(b"HSV "))],
            Some(ErrorKind::Unsupported),
        ),
        ("/ICCBased 6 0 R", vec![(6, profile(b"RGB "))], None),
        (
            "/ICCBased 6 0 R",
            vec![(6, stream("/N 3", b"short"))],
            Some(ErrorKind::Malformed),
        ),
        (
            "/Separation /Spot /DeviceCMYK 7 0 R",
            vec![(
                7,
                b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>".to_vec(),
            )],
            Some(ErrorKind::Unsupported),
        ),
        (
            "/DeviceN [/A] /DeviceCMYK 7 0 R",
            vec![(
                7,
                b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>".to_vec(),
            )],
            Some(ErrorKind::Unsupported),
        ),
        (
            "/DeviceN [/A /B] /DeviceCMYK 7 0 R",
            vec![(
                7,
                b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>".to_vec(),
            )],
            Some(ErrorKind::Unsupported),
        ),
        (
            "/Indexed /DeviceRGB 0 <000000>",
            vec![],
            Some(ErrorKind::Unsupported),
        ),
        ("/Pattern", vec![], Some(ErrorKind::Unsupported)),
        ("/CalRGB << /WhitePoint [0.9505 1 1.089] >>", vec![], None),
    ];
    for (space, extra, expected) in cases {
        let mut bodies = vec![(4, stream("", MARK))];
        bodies.extend(extra);
        let cs = if space == "/Pattern" {
            "/Pattern".to_string()
        } else {
            format!("[{space}]")
        };
        let src = simple(
            &format!(
                "/MediaBox [0 0 50 50] /Contents 4 0 R /Group << /S /Transparency /CS {cs} >>"
            ),
            &bodies,
        );
        let mut target = fresh();
        let before = changed(&target);
        let result = form(&src, &mut target, FormGroup::Isolate);
        match expected {
            None => assert!(result.is_ok(), "{space}: {result:?}"),
            Some(kind) => {
                assert_eq!(result.unwrap_err().kind, kind, "{space}");
                assert_eq!(changed(&target), before, "{space}: the target is as before");
            }
        }
        // `Drop` and `AsIs` do not check the space.
        assert!(
            form(
                &src,
                &mut Document::new(V17, &Limits::default()).unwrap(),
                FormGroup::Drop
            )
            .is_ok()
        );
    }
}

/// The page data (R10): by default none, `page_data_left` = 1 (also for a reference to a broken
/// object); with `page_data` — present. The page's `/OutputIntents` —
/// `transfer.page_output_intent`.
#[test]
fn page_data_and_page_output_intents() {
    let src = simple(
        "/MediaBox [0 0 50 50] /Contents 4 0 R /Metadata 5 0 R /PieceInfo << /App << /LastModified (D:2020) /Private 6 0 R >> >> /LastModified (D:2020) /OutputIntents [7 0 R]",
        &[
            (4, stream("", MARK)),
            (5, stream("/Type /Metadata /Subtype /XML", b"<x/>")),
            (6, b"<< /Big true >>".to_vec()),
            (
                7,
                b"<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) >>".to_vec(),
            ),
        ],
    );
    let mut target = fresh();
    let moved = form(&src, &mut target, FormGroup::Drop).unwrap();
    let (dict, _) = stream_of(&target, moved.value[0].id);
    for key in [&b"Metadata"[..], b"PieceInfo", b"LastModified"] {
        assert!(!dict.contains_key(key));
    }
    assert_eq!(moved.report.page_data_left, 1);
    assert_eq!(moved.report.copied, 1, "form only");
    assert!(
        moved
            .warnings
            .iter()
            .any(|w| w.code == "transfer.page_output_intent")
    );

    // §7.3.7: `null` — no key.
    let nulls = simple(
        "/MediaBox [0 0 50 50] /Contents 4 0 R /Metadata null /PieceInfo 9 0 R /LastModified \
         null /OutputIntents null",
        &[(4, stream("", MARK))],
    );
    let mut target = fresh();
    let moved = form(&nulls, &mut target, FormGroup::Drop).unwrap();
    assert_eq!(moved.report.page_data_left, 0);
    assert!(
        !moved
            .warnings
            .iter()
            .any(|w| w.code == "transfer.page_output_intent")
    );

    // Zh-2 of the re-review of the edits: an object by reference is not read — the key is there,
    // the page is transferred.
    let broken = simple(
        "/MediaBox [0 0 50 50] /Contents 4 0 R /PieceInfo 9 0 R",
        &[
            (4, stream("", MARK)),
            (9, b"<< /Private -3.05176e-05 >>".to_vec()),
        ],
    );
    assert!(broken.get(id(9)).is_err(), "object 9 is broken");
    let mut target = fresh();
    let moved = form(&broken, &mut target, FormGroup::Drop).unwrap();
    assert_eq!(moved.report.page_data_left, 1);

    let mut target = fresh();
    let options = FormOptions {
        page_data: true,
        ..FormOptions::new(FormGroup::Drop)
    };
    let moved = Transfer::new(&src)
        .forms(&mut target, &[1], &options)
        .unwrap();
    let (dict, _) = stream_of(&target, moved.value[0].id);
    assert_eq!(
        keys(&dict),
        [
            "Type",
            "Subtype",
            "BBox",
            "Resources",
            "Metadata",
            "PieceInfo",
            "LastModified",
            "Length"
        ]
    );
    assert_eq!(moved.report.page_data_left, 0);
}

/// The source: `/Collection` and `/NeedsRendering true` — `Unsupported` at `forms`.
#[test]
fn collection_and_needs_rendering_are_refused() {
    for catalog in [
        "/Collection << /Type /Collection >>",
        "/NeedsRendering true",
    ] {
        let src = source("1.7", catalog, "/MediaBox [0 0 50 50]", &[]);
        let mut target = fresh();
        let error = form(&src, &mut target, FormGroup::Drop).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported, "{catalog}");
    }
}

/// The target version (R3): source 2.0 → target 2.0, the output `%PDF-2.0` with `/ID`; an error at
/// the third page — the version as before.
#[test]
fn version_is_raised_by_forms() {
    let src = source(
        "2.0",
        "",
        "/MediaBox [0 0 50 50] /Contents 4 0 R",
        &[(4, stream("", MARK))],
    );
    let mut target = fresh();
    form(&src, &mut target, FormGroup::Drop).unwrap();
    assert_eq!(target.version(), Version { major: 2, minor: 0 });
    insert_sheet(&mut target);
    let saved = target
        .save(&SaveOptions {
            layout: Layout::Classic,
            ..SaveOptions::default()
        })
        .unwrap();
    assert!(saved.bytes.starts_with(b"%PDF-2.0"));
    assert!(open(&saved.bytes).store().trailer().contains_key(b"ID"));

    // Three pages, the third has `/BM /Multiply` in the dictionary of a printable annotation.
    let pages = flat(
        "2.0",
        &[
            (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
            (2, 0, b"<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>"),
            (3, 0, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] >>"),
            (4, 0, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] >>"),
            (5, 0, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Annots [6 0 R] >>"),
            (6, 0, b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /BM /Multiply /AP << /N 7 0 R >> >>"),
            (7, 0, b"<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << >> /Length 0 >>\nstream\n\nendstream"),
        ],
    );
    let src = open(&pages);
    let mut target = fresh();
    let error = Transfer::new(&src)
        .forms(&mut target, &[1, 2, 3], &FormOptions::new(FormGroup::Drop))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert_eq!(target.version(), V17);
    assert!(
        changed(&target).len() == 2,
        "only the objects of the new document"
    );
}

/// A sheet with one page so that the document can be written.
fn insert_sheet(doc: &mut Document) {
    doc.insert_pages(
        1,
        &[ifpdf_model::PageSpec::new(ifpdf_model::Rect {
            left: 0.0,
            bottom: 0.0,
            right: 10.0,
            top: 10.0,
        })],
    )
    .unwrap();
}

/// Repeat: a page twice in a call and in two calls — one form XObject without new objects; other
/// parameters — a new form XObject over the same closure.
#[test]
fn repeated_forms_are_reused() {
    let src = simple(
        "/MediaBox [0 0 50 50] /Contents 4 0 R /Resources 5 0 R",
        &[
            (4, stream("", MARK)),
            (5, b"<< /ExtGState << /G 6 0 R >> >>".to_vec()),
            (6, b"<< /CA 1 >>".to_vec()),
        ],
    );
    let mut target = fresh();
    let mut transfer = Transfer::new(&src);
    let options = FormOptions::new(FormGroup::Drop);
    let first = transfer.forms(&mut target, &[1, 1], &options).unwrap();
    assert_eq!(first.value[0], first.value[1]);
    assert_eq!(first.report.copied, 3, "form, resources, ExtGState");
    let again = transfer.forms(&mut target, &[1], &options).unwrap();
    assert_eq!(again.value[0], first.value[0]);
    assert_eq!(again.report.copied, 0);
    let other = transfer
        .forms(&mut target, &[1], &FormOptions::new(FormGroup::Isolate))
        .unwrap();
    assert_ne!(other.value[0].id, first.value[0].id);
    assert_eq!(other.report.copied, 1, "only the new form");
    assert_eq!(other.report.reused, 1, "resources from the map");
}

/// 100 placements of one page on a sheet — the output is larger than a single one by no more than 8
/// KB (principle 3: a repeat by reference).
#[test]
fn hundred_placements_cost_references() {
    let data = zlib(&b"0 0 1 rg 0 0 10 10 re f\n".repeat(400));
    let src = simple(
        "/MediaBox [0 0 50 50] /Contents 4 0 R",
        &[(4, stream("/Filter /FlateDecode", &data))],
    );
    let size = |count: usize| {
        let mut sheet = fresh();
        insert_sheet(&mut sheet);
        let mut transfer = Transfer::new(&src);
        let options = FormOptions::new(FormGroup::Drop);
        let forms = transfer
            .forms(&mut sheet, &vec![1; count], &options)
            .unwrap()
            .value;
        sheet
            .edit_pages(|edit| {
                let name = edit.add_resource(
                    1,
                    ifpdf_model::Category::XObject,
                    Object::Ref(forms[0].id),
                    None,
                    &BTreeSet::new(),
                )?;
                let mut ops = Vec::new();
                for k in 0..count {
                    ops.extend(
                        format!(
                            "q 1 0 0 1 {} 0 cm /{} Do Q\n",
                            k,
                            String::from_utf8_lossy(name.as_bytes())
                        )
                        .into_bytes(),
                    );
                }
                let part = edit.batch().add(ifpdf_model::Put::Stream {
                    dict: Dict::default(),
                    data: ifpdf_model::StreamData::Plain(Bytes::from(ops)),
                })?;
                edit.set_contents(1, &[part])
            })
            .unwrap();
        sheet.save(&SaveOptions::default()).unwrap().bytes.len()
    };
    let (one, hundred) = (size(1), size(100));
    assert!(hundred <= one + 8 * 1024, "{one} → {hundred}");
}

// Annotations (R9): the structure of the outer form XObject.

/// A page with a printable annotation: appearance 8 (`app`), annotation dictionary 7 (`annot`).
fn annotated(
    page_extra: &str,
    annot: &str,
    app: &str,
    app_data: &[u8],
    extra: &[(u32, Vec<u8>)],
) -> Document {
    let mut bodies = vec![
        (4, stream("", MARK)),
        (7, format!("<< /Type /Annot {annot} >>").into_bytes()),
        (8, stream(app, app_data)),
    ];
    bodies.extend(extra.iter().cloned());
    simple(
        &format!("/MediaBox [0 0 200 200] /Contents 4 0 R /Annots [7 0 R] {page_extra}"),
        &bodies,
    )
}

const SQUARE: &str = "/Subtype /Square /Rect [50 60 90 80] /F 4 /AP << /N 8 0 R >>";
const VIEW: &str = "/Type /XObject /Subtype /Form /BBox [0 0 40 20] /Resources << >>";

/// The outer form XObject: a group on it, `/C` has none; content — `/C`, then the appearance.
#[test]
fn stamped_annotation_lives_in_the_outer_form() {
    let src = annotated(
        "/Group << /S /Transparency /CS /DeviceRGB >> /Resources << /ExtGState << /A << /ca 0.5 >> >> >>",
        SQUARE,
        VIEW,
        b"0 0 0 1 k 0 0 40 20 re f",
        &[],
    );
    let mut target = fresh();
    let moved = form(&src, &mut target, FormGroup::Isolate).unwrap();
    assert_eq!(moved.report.stamped.values().sum::<usize>(), 1);
    let (outer, data) = stream_of(&target, moved.value[0].id);
    assert!(outer.contains_key(b"Group"));
    let resources = sub(&target, &outer, b"Resources");
    assert_eq!(keys(&resources), ["ExtGState", "XObject"]);
    let xobjects = sub(&target, &resources, b"XObject");
    assert_eq!(keys(&xobjects), ["pdfe1", "pdfe2"]);
    let Some(Object::Ref(inner)) = xobjects.get(b"pdfe1") else {
        panic!()
    };
    let (inner_dict, inner_data) = stream_of(&target, *inner);
    assert!(!inner_dict.contains_key(b"Group") && !inner_dict.contains_key(b"Matrix"));
    assert_eq!(inner_data, MARK);
    let text = String::from_utf8(data).unwrap();
    assert_eq!(text, "q\n/pdfe1 Do\nQ\nq\n1 0 0 1 50 60 cm\n/pdfe2 Do\nQ\n");
}

/// The names `pdfeN`: the page has `/pdfe3`, the appearance `/pdfe7` → `/C` = `/pdfe8`, the
/// appearance `/pdfe9`. Form XObject 9 has its own empty `/Resources`: `forms` does not transfer a
/// form XObject without them (part Ts6 of S1-50, T5;
/// [`bare_form_in_closure_is_refused_by_forms_only`]).
#[test]
fn own_names_follow_the_model_convention() {
    let src = annotated(
        "/Resources << /XObject << /pdfe3 9 0 R >> >>",
        SQUARE,
        "/Type /XObject /Subtype /Form /BBox [0 0 40 20] /Resources << /XObject << /pdfe7 9 0 R >> >>",
        b"/pdfe7 Do",
        &[(
            9,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << >>",
                b"",
            ),
        )],
    );
    let mut target = fresh();
    let moved = form(&src, &mut target, FormGroup::Drop).unwrap();
    let (outer, data) = stream_of(&target, moved.value[0].id);
    let xobjects = sub(&target, &sub(&target, &outer, b"Resources"), b"XObject");
    assert_eq!(keys(&xobjects), ["pdfe3", "pdfe8", "pdfe9"]);
    assert!(String::from_utf8(data).unwrap().contains("/pdfe8 Do"));
}

/// Modified copies: an appearance without `/Type` and `/Subtype` — they are added; the appearance's
/// `/Group` is removed under `Drop`, stays under `Isolate`; `/StructParents` is removed from the
/// modified copy too (R4).
#[test]
fn edited_appearance_copies() {
    let src = annotated(
        "",
        SQUARE,
        "/BBox [0 0 40 20] /Resources << >> /StructParents 5 /Group << /S /Transparency /CS \
         /DeviceRGB /I true >>",
        b"0 0 0 1 k 0 0 40 20 re f",
        &[],
    );
    let mut target = fresh();
    let moved = form(&src, &mut target, FormGroup::Drop).unwrap();
    assert_eq!(moved.report.appearance_subtypes_added, 1);
    assert_eq!(moved.report.appearance_groups_dropped, 1);
    let (outer, _) = stream_of(&target, moved.value[0].id);
    let xobjects = sub(&target, &sub(&target, &outer, b"Resources"), b"XObject");
    let view = deref(&target, xobjects.get(b"pdfe2").unwrap());
    let Object::Dict(view) = view else { panic!() };
    assert_eq!(
        keys(&view),
        ["Type", "Subtype", "BBox", "Resources", "Length"]
    );

    let mut target = fresh();
    let moved = form(&src, &mut target, FormGroup::Isolate).unwrap();
    assert_eq!(moved.report.appearance_groups_dropped, 0);
    let (outer, _) = stream_of(&target, moved.value[0].id);
    let xobjects = sub(&target, &sub(&target, &outer, b"Resources"), b"XObject");
    let Object::Dict(view) = deref(&target, xobjects.get(b"pdfe2").unwrap()) else {
        panic!()
    };
    assert!(view.contains_key(b"Group"));
    assert!(!view.contains_key(b"StructParents"));
}

/// Security review: an appearance with data in an external file (`/F`, `/FFilter`, `/FDecodeParms`,
/// §7.3.8.2) is transferred neither as a modified copy (`/Type` and `/Subtype` added; `/Group`
/// removed under `Drop`) nor as a copy as is — the same `Unsupported`, the target is not touched.
#[test]
fn external_appearance_is_unsupported() {
    let group = "/Group << /S /Transparency /CS /DeviceRGB >>";
    for external in [
        "/F (outside.bin)",
        "/FFilter /FlateDecode",
        "/FDecodeParms << >>",
    ] {
        for (app, choice) in [
            (
                format!("/BBox [0 0 40 20] /Resources << >> {external}"),
                FormGroup::Drop,
            ),
            (format!("{VIEW} {group} {external}"), FormGroup::Drop),
            (format!("{VIEW} {external}"), FormGroup::Isolate),
        ] {
            let src = annotated("", SQUARE, &app, b"0 0 0 1 k 0 0 40 20 re f", &[]);
            let mut target = fresh();
            let before = changed(&target);
            let error = form(&src, &mut target, choice).map(|_| ()).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unsupported, "{app}: {error:?}");
            assert!(error.message.contains("external file"), "{app}: {error:?}");
            assert_eq!(changed(&target), before, "{app}");
        }
    }
}

/// Re-review of the edits of part 1: data in an external file of a content stream (a raw slice
/// would take only `/Filter`, `/DecodeParms`, `/DL`) and of the ICCBased profile of a page group
/// (`Isolate` reads its header before the walk) — the same `Unsupported` as for an appearance, the
/// target is not touched.
#[test]
fn external_contents_and_group_profile_are_unsupported() {
    let mut header = vec![0u8; 128];
    header[16..20].copy_from_slice(b"RGB ");
    for external in [
        "/F (outside.bin)",
        "/FFilter /FlateDecode",
        "/FDecodeParms << >>",
    ] {
        for (page, extra, choice) in [
            (
                "/MediaBox [0 0 50 50] /Contents 4 0 R",
                vec![(4, stream(external, MARK))],
                FormGroup::Drop,
            ),
            (
                "/MediaBox [0 0 50 50] /Group << /S /Transparency /CS [/ICCBased 6 0 R] >>",
                vec![(6, stream(&format!("/N 3 {external}"), &header))],
                FormGroup::Isolate,
            ),
        ] {
            let src = simple(page, &extra);
            let mut target = fresh();
            let before = changed(&target);
            let error = form(&src, &mut target, choice).map(|_| ()).unwrap_err();
            assert_eq!(
                error.kind,
                ErrorKind::Unsupported,
                "{page} {external}: {error:?}"
            );
            assert!(
                error.message.contains("external file"),
                "{page} {external}: {error:?}"
            );
            assert_eq!(changed(&target), before, "{page} {external}");
        }
    }
}

/// Not flattened: zero area (`/Rect` of zero width, by `f32`, a BBox of zero area), non-printable,
/// without an appearance, `Stamp::None`; a count by subtype and a warning.
#[test]
fn dropped_annotations_are_counted() {
    for (annot, app) in [
        (
            "/Subtype /Square /Rect [50 60 50 80] /F 4 /AP << /N 8 0 R >>",
            VIEW,
        ),
        (
            "/Subtype /Square /Rect [100 0 100.000000001 10] /F 4 /AP << /N 8 0 R >>",
            VIEW,
        ),
        (
            SQUARE,
            "/Type /XObject /Subtype /Form /BBox [0 0 0 20] /Resources << >>",
        ),
        (
            "/Subtype /Square /Rect [50 60 90 80] /AP << /N 8 0 R >>",
            VIEW,
        ),
        ("/Subtype /Square /Rect [50 60 90 80] /F 4", VIEW),
    ] {
        let src = annotated("", annot, app, b"0 g 0 0 1 1 re f", &[]);
        let mut target = fresh();
        let moved = form(&src, &mut target, FormGroup::Drop).unwrap();
        assert_eq!(
            moved.report.dropped.values().sum::<usize>(),
            1,
            "{annot} {app}"
        );
        assert!(moved.report.stamped.is_empty());
        assert!(
            moved
                .warnings
                .iter()
                .any(|w| w.code == "transfer.annotations")
        );
    }
    let src = annotated("", SQUARE, VIEW, b"0 g 0 0 1 1 re f", &[]);
    let mut target = fresh();
    let options = FormOptions {
        annotations: Stamp::None,
        ..FormOptions::new(FormGroup::Drop)
    };
    let moved = Transfer::new(&src)
        .forms(&mut target, &[1], &options)
        .unwrap();
    assert_eq!(moved.report.copied, 1, "one form");
    assert_eq!(moved.report.dropped.values().sum::<usize>(), 1);
}

/// Flattening refusals (R9): `/BM` in the annotation dictionary, `TrapNet`, an appearance without
/// `/Resources`, NoRotate on a rotated page; a dangling reference in `/Annots` — `Malformed` also
/// with `Stamp::None`. The target as before.
#[test]
fn refused_annotations_leave_the_target() {
    let cases = [
        (
            "",
            "/Subtype /Square /Rect [50 60 90 80] /F 4 /BM /Multiply /AP << /N 8 0 R >>",
            VIEW,
            ErrorKind::Unsupported,
        ),
        (
            "",
            "/Subtype /TrapNet /Rect [50 60 90 80] /F 4 /AP << /N 8 0 R >>",
            VIEW,
            ErrorKind::Unsupported,
        ),
        (
            "",
            SQUARE,
            "/Type /XObject /Subtype /Form /BBox [0 0 40 20]",
            ErrorKind::Unsupported,
        ),
        (
            "/Rotate 90",
            "/Subtype /Square /Rect [50 60 90 80] /F 20 /AP << /N 8 0 R >>",
            VIEW,
            ErrorKind::Unsupported,
        ),
    ];
    for (page, annot, app, kind) in cases {
        let src = annotated(page, annot, app, b"0 g 0 0 1 1 re f", &[]);
        let mut target = fresh();
        let before = changed(&target);
        assert_eq!(
            form(&src, &mut target, FormGroup::Drop).unwrap_err().kind,
            kind,
            "{annot}"
        );
        assert_eq!(changed(&target), before);
    }
    let src = simple("/MediaBox [0 0 50 50] /Annots [99 0 R]", &[]);
    for stamp in [Stamp::Printed, Stamp::None] {
        let mut target = fresh();
        let options = FormOptions {
            annotations: stamp,
            ..FormOptions::new(FormGroup::Drop)
        };
        let error = Transfer::new(&src)
            .forms(&mut target, &[1], &options)
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed);
        assert_eq!(changed(&target).len(), 2);
    }
}

/// The annotation's `/OC`: with the source's `/OCProperties` — `BDC /OC /pdfeN`; without them and
/// with `/OCProperties null` (§7.3.7: no key) — no `BDC`, no own `/Properties`.
#[test]
fn annotation_oc_needs_oc_properties() {
    let oc = "/Subtype /Square /Rect [50 60 90 80] /F 4 /OC 9 0 R /AP << /N 8 0 R >>";
    let ocg = (9, b"<< /Type /OCG /Name (L) >>".to_vec());
    let with = source(
        "1.7",
        "/OCProperties << /OCGs [9 0 R] /D << /OFF [9 0 R] >> >>",
        "/MediaBox [0 0 200 200] /Contents 4 0 R /Annots [7 0 R]",
        &[
            (4, stream("", MARK)),
            (7, format!("<< /Type /Annot {oc} >>").into_bytes()),
            (8, stream(VIEW, b"0 g 0 0 1 1 re f")),
            ocg.clone(),
        ],
    );
    let mut target = fresh();
    let moved = form(&with, &mut target, FormGroup::Drop).unwrap();
    let (outer, data) = stream_of(&target, moved.value[0].id);
    let text = String::from_utf8(data).unwrap();
    assert!(text.contains("/OC /pdfe1 BDC"), "{text}");
    let properties = sub(&target, &sub(&target, &outer, b"Resources"), b"Properties");
    assert_eq!(keys(&properties), ["pdfe1"]);

    let null = source(
        "1.7",
        "/OCProperties null",
        "/MediaBox [0 0 200 200] /Contents 4 0 R /Annots [7 0 R]",
        &[
            (4, stream("", MARK)),
            (7, format!("<< /Type /Annot {oc} >>").into_bytes()),
            (8, stream(VIEW, b"0 g 0 0 1 1 re f")),
            ocg.clone(),
        ],
    );
    let without = annotated("", oc, VIEW, b"0 g 0 0 1 1 re f", &[ocg]);
    for src in [&without, &null] {
        let mut target = fresh();
        let moved = form(src, &mut target, FormGroup::Drop).unwrap();
        let (outer, data) = stream_of(&target, moved.value[0].id);
        assert!(!String::from_utf8(data).unwrap().contains("BDC"));
        assert!(!sub(&target, &outer, b"Resources").contains_key(b"Properties"));
        assert_eq!(moved.report.layers, 0);
        assert!(
            !moved
                .warnings
                .iter()
                .any(|w| w.code == "transfer.oc_revived")
        );
    }
}

/// The page's `/DefaultRGB` — in the `/ColorSpace` of the outer form XObject (R9, R18).
#[test]
fn page_defaults_reach_the_outer_form() {
    let src = annotated(
        "/Resources << /ColorSpace << /DefaultRGB [/DeviceN [/A /B /C] /DeviceCMYK 9 0 R] >> >>",
        SQUARE,
        VIEW,
        b"1 0 0 rg 0 0 40 20 re f",
        &[(
            9,
            b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>".to_vec(),
        )],
    );
    let mut target = fresh();
    let moved = form(&src, &mut target, FormGroup::Drop).unwrap();
    let (outer, _) = stream_of(&target, moved.value[0].id);
    let spaces = sub(&target, &sub(&target, &outer, b"Resources"), b"ColorSpace");
    assert!(spaces.contains_key(b"DefaultRGB"));
}

/// Determinism (A10): the same call on fresh documents — the same bytes.
#[test]
fn same_forms_same_bytes() {
    let src = annotated(
        "/Rotate 90 /UserUnit 1.5",
        SQUARE,
        VIEW,
        b"0 g 0 0 1 1 re f",
        &[],
    );
    let run = || {
        let mut target = fresh();
        form(&src, &mut target, FormGroup::Isolate).unwrap();
        insert_sheet(&mut target);
        let options = SaveOptions {
            layout: Layout::Classic,
            ..SaveOptions::default()
        };
        let saved = target.save(&options).unwrap().bytes.to_vec();
        let again = open(&saved).save(&options).unwrap().bytes.to_vec();
        (saved, again)
    };
    let (first, reread) = run();
    assert_eq!(run().0, first);
    assert_eq!(reread, first);
    // A10: 8 threads at once transfer the same page from one `&Document`, each with its own target
    // — the bytes equal the single-threaded ones.
    let threads: Vec<Vec<u8>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8).map(|_| scope.spawn(|| run().0)).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(threads.iter().all(|bytes| *bytes == first));
}

/// Part Ts6 of S1-50, T5: a form XObject without its own `/Resources` (a `Do` call or the `/G` of a
/// soft mask) in the closure of the page resources — `forms` refuses (`Unsupported`, the form
/// XObject number in the text), the target as before: after the transfer the form XObject would
/// take the resources of the carrier page (ISO 32000-2 §7.8.3). The same page through `pages` is
/// transferred, the form XObject copy is the data and dictionary of the source; a form XObject with
/// its own `/Resources` — the form XObject exists.
#[test]
fn bare_form_in_closure_is_refused_by_forms_only() {
    let bare = stream("/Type /XObject /Subtype /Form /BBox [0 0 20 20]", MARK);
    let own = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
        MARK,
    );
    let page = |res: &str, content: &[u8]| {
        (
            format!("/MediaBox [0 0 20 20] /Resources << {res} >> /Contents 4 0 R"),
            stream("", content),
        )
    };
    let smask = "/ExtGState << /G1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity \
                 /G 6 0 R >> >> >>";
    for (what, res, content, body, refused) in [
        (
            "Do",
            "/XObject << /X1 6 0 R >>",
            &b"/X1 Do"[..],
            &bare,
            true,
        ),
        ("/G", smask, &b"/G1 gs 0 0 20 20 re f"[..], &bare, true),
        (
            "свои /Resources",
            "/XObject << /X1 6 0 R >>",
            &b"/X1 Do"[..],
            &own,
            false,
        ),
    ] {
        let (entries, contents) = page(res, content);
        let src = simple(&entries, &[(4, contents), (6, body.clone())]);
        let mut target = fresh();
        let before = changed(&target);
        let result = form(&src, &mut target, FormGroup::Drop);
        match refused {
            true => {
                let error = result.err().unwrap_or_else(|| panic!("{what}: refusal"));
                assert_eq!(error.kind, ErrorKind::Unsupported, "{what}: {error:?}");
                assert!(
                    error.to_string().contains("form 6 0 R without /Resources"),
                    "{what}: {error}"
                );
                assert_eq!(changed(&target), before, "{what}: the target is as before");
            }
            false => assert!(result.is_ok(), "{what}: {result:?}"),
        }
        // Page transfer: the form XObject copy is the dictionary and data of the source.
        let mut target = fresh();
        let before = changed(&target);
        let moved = Transfer::new(&src).pages(&mut target, &[1], 1);
        assert!(moved.is_ok(), "{what}: pages {moved:?}");
        let (src_dict, src_data) = stream_of(&src, id(6));
        let copies: Vec<ObjId> = changed(&target)
            .into_iter()
            .filter(|at| !before.contains(at))
            .filter(|at| {
                matches!(target.get(*at), Ok(Some(parsed)) if matches!(parsed.body, Body::Stream(_)))
                    && stream_of(&target, *at).1 == src_data
            })
            .collect();
        assert_eq!(copies.len(), 1, "{what}: one copy of the form");
        let (dict, _) = stream_of(&target, copies[0]);
        assert_eq!(
            keys(&dict),
            keys(&src_dict),
            "{what}: dictionary of the copy"
        );
    }
}

/// S1-134 T6: the transfer of a page as a form keeps refusing an annotation appearance without
/// `/Resources`, `/Type` and `/Subtype`: the form is used on another page, whose resources the
/// appearance would take (the page entry of the placement stamps it, D7).
#[test]
fn appearance_without_resources_refuses_in_a_form() {
    let src = simple(
        "/MediaBox [0 0 50 50] /Annots [6 0 R]",
        &[
            (
                6,
                b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N 7 0 R >> >>"
                    .to_vec(),
            ),
            (7, stream("/BBox [0 0 10 10]", b"0 0 1 rg 0 0 10 10 re f")),
        ],
    );
    let mut target = fresh();
    let error = form(&src, &mut target, FormGroup::Drop).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(
        error.message.contains("appearance without /Resources"),
        "{}",
        error.message
    );
}
