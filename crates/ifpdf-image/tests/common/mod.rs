//! Shared parts of the `ifpdf-image` tests: a page with one image, an interpreter run, opening the
//! image of an event and its rows.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use ifpdf_content::{Flow, Image, Interpreter, Options, Paint, PaintKind, Sink};
use ifpdf_image::{Error, Layout, Limits, Notes};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Document, Limits as DocLimits};

pub fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn stream(dict: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = b"<<".to_vec();
    out.extend_from_slice(dict);
    out.extend_from_slice(format!(" /Length {}>>stream\n", data.len()).as_bytes());
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// The file: catalog 1, pages 2, page 3, content 4, other objects.
pub fn pdf(content: &[u8], resources: &[u8], objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut all: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    all.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    all.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    let mut page =
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources ".to_vec();
    page.extend_from_slice(resources);
    page.extend_from_slice(b">>");
    all.insert(3, page);
    all.insert(4, stream(b"", content));
    for (number, body) in objects {
        all.insert(*number, body.clone());
    }
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let size = all.keys().max().map_or(1, |max| max + 1);
    let mut offsets = BTreeMap::new();
    for (number, body) in &all {
        offsets.insert(*number, out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
    out.extend_from_slice(b"0000000000 65535 f\r\n");
    for number in 1..size {
        match offsets.get(&number) {
            Some(offset) => out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f\r\n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// The images from the draw events.
#[derive(Default)]
struct Grab(Vec<Image>);

impl Sink for Grab {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Image(image) = paint.kind {
            self.0.push(image.clone());
        }
        Flow::Continue
    }
}

pub fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &DocLimits::default()).expect("the file opens")
}

/// The images of the first page.
pub fn images(doc: &Document) -> Vec<Image> {
    try_images(doc).expect("page run")
}

/// The images of the first page; a run failure is `None`.
pub fn try_images(doc: &Document) -> Option<Vec<Image>> {
    let interpreter = Interpreter::new(doc, Options::default()).ok()?.value;
    let page = doc.page(1)?.ok()?;
    let mut grab = Grab::default();
    interpreter.run(&page, &mut grab).ok()?;
    Some(grab.0)
}

/// The result of opening one image and its rows.
pub struct Got {
    pub layout: Layout,
    pub rows: Vec<Vec<u8>>,
    pub notes: Notes,
}

/// The rows of the image `index` of the page.
pub fn rows_of(doc: &Document, image: &Image, limits: &Limits) -> Result<Got, Error> {
    let mut work = Work::new(usize::MAX);
    let mut opened = ifpdf_image::open(doc, image, image.inline_data(), limits, &mut work)?;
    let layout = opened.layout();
    let mut rows = Vec::new();
    let notes = opened.rows(&mut work, |_, row| {
        rows.push(row.to_vec());
        Flow::Continue
    })?;
    Ok(Got {
        layout,
        rows,
        notes,
    })
}

/// An image XObject with the dictionary `dict` and the data `data`: rows.
pub fn xobject(dict: &[u8], data: &[u8]) -> Result<Got, Error> {
    xobject_with(dict, data, &[], &Limits::default())
}

pub fn xobject_with(
    dict: &[u8],
    data: &[u8],
    objects: &[(u32, Vec<u8>)],
    limits: &Limits,
) -> Result<Got, Error> {
    let mut all = vec![(
        11,
        stream(
            &[b"/Type /XObject /Subtype /Image ".as_slice(), dict].concat(),
            data,
        ),
    )];
    all.extend_from_slice(objects);
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &all,
    );
    let doc = open(&bytes);
    let found = images(&doc);
    let image = found.first().expect("the image is drawn");
    rows_of(&doc, image, limits)
}

/// An inline image: rows.
pub fn inline(dict: &[u8], data: &[u8]) -> Result<Got, Error> {
    let content = [
        b"q 10 0 0 10 0 0 cm BI ".as_slice(),
        dict,
        b" ID ",
        data,
        b"\nEI Q",
    ]
    .concat();
    let bytes = pdf(&content, b"<<>>", &[]);
    let doc = open(&bytes);
    let found = images(&doc);
    let image = found.first().expect("the image is drawn");
    rows_of(&doc, image, &Limits::default())
}

/// The rows of a `.tsv` fixture: fields separated by tabs, no comments.
pub fn tsv(name: &str) -> Vec<Vec<String>> {
    std::fs::read_to_string(fixtures().join(name))
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

/// zlib without compression (RFC 1950, 'stored' blocks).
pub fn zlib(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = if data.is_empty() {
        vec![&[]]
    } else {
        data.chunks(65535).collect()
    };
    for (i, chunk) in chunks.iter().enumerate() {
        out.push(u8::from(i + 1 == chunks.len()));
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}
