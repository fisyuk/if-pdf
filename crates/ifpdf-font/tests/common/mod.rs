//! Общее тестов `ifpdf-font`: PDF с одним шрифтом, шрифты страницы через
//! интерпретатор `ifpdf-content`, фикстуры.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use ifpdf_content::{Flow, Font, Interpreter, Options, Paint, PaintKind, Sink};
use ifpdf_model::{Bytes, Document, Limits};

pub fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Копия TrueType с таблицей `post` версии 3.0: имён глифов нет (FreeType снимает
/// `FT_FACE_FLAG_GLYPH_NAMES` при `FormatType` 3.0, `src/sfnt/sfobjs.c` 2.15.0); прочее
/// как есть (контрольные суммы FreeType не проверяет).
pub fn post3(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    let tables = usize::from(u16::from_be_bytes([data[4], data[5]]));
    for k in 0..tables {
        let at = 12 + 16 * k;
        if &data[at..at + 4] == b"post" {
            let offset = u32::from_be_bytes(data[at + 8..at + 12].try_into().unwrap()) as usize;
            out[offset..offset + 4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
            return out;
        }
    }
    panic!("нет таблицы post");
}

pub fn liberation(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fonts/liberation-2.1.5")
        .join(format!("{name}.ttf"));
    std::fs::read(&path).unwrap()
}

/// Поток: словарь `dict` и данные.
pub fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<<{dict} /Length {}>>stream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Программа шрифта: ключ дескриптора (`FontFile`, `FontFile2`, `FontFile3`),
/// доп. ключи потока и байты.
#[derive(Clone)]
pub struct Embed {
    pub key: &'static str,
    pub extra: String,
    pub data: Vec<u8>,
}

impl Embed {
    pub fn new(key: &'static str, extra: &str, data: Vec<u8>) -> Self {
        Self {
            key,
            extra: extra.to_string(),
            data,
        }
    }
}

/// Шрифт страницы.
#[derive(Clone)]
pub struct FontSpec {
    /// Ключи словаря шрифта сверх `/Type /Font` и `/FontDescriptor` (у Type0 —
    /// ключи CIDFont-потомка в `cid`).
    pub dict: String,
    /// `/Flags` дескриптора; `None` — без дескриптора.
    pub flags: Option<u32>,
    pub embed: Option<Embed>,
    /// Type0: ключи потомка (`/Subtype /CIDFontType2 …`); `None` — простой шрифт.
    pub cid: Option<String>,
}

impl FontSpec {
    pub fn simple(dict: &str, flags: u32, embed: Option<Embed>) -> Self {
        Self {
            dict: dict.to_string(),
            flags: Some(flags),
            embed,
            cid: None,
        }
    }

    pub fn type0(base: &str, cid: &str, embed: Option<Embed>) -> Self {
        Self {
            dict: format!("/Subtype /Type0 /BaseFont /{base} /Encoding /Identity-H"),
            flags: Some(4),
            embed,
            cid: Some(cid.to_string()),
        }
    }
}

/// PDF из одной страницы `width × height` pt с шрифтом `/F1` и содержимым.
pub fn pdf(font: &FontSpec, content: &str, width: u32, height: u32) -> Vec<u8> {
    pdf_with(font, content, width, height, &[])
}

/// Как [`pdf`], и ещё объекты `extra` (номера с 9).
pub fn pdf_with(
    font: &FontSpec,
    content: &str,
    width: u32,
    height: u32,
    extra: &[(u32, Vec<u8>)],
) -> Vec<u8> {
    let mut objects: BTreeMap<u32, Vec<u8>> = extra.iter().cloned().collect();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] \
             /Resources <</Font <</F1 5 0 R>>>> /Contents 4 0 R>>"
        )
        .into_bytes(),
    );
    objects.insert(4, stream("", content.as_bytes()));
    let descriptor = font.flags.map(|flags| {
        let file = font
            .embed
            .as_ref()
            .map(|e| format!(" /{} 7 0 R", e.key))
            .unwrap_or_default();
        format!(
            "<</Type /FontDescriptor /FontName /F /Flags {flags} /FontBBox [-200 -300 1200 1000] \
             /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80{file}>>"
        )
    });
    if let Some(d) = &descriptor {
        objects.insert(6, d.clone().into_bytes());
    }
    if let Some(e) = &font.embed {
        objects.insert(7, stream(&e.extra, &e.data));
    }
    let fd = if descriptor.is_some() {
        " /FontDescriptor 6 0 R"
    } else {
        ""
    };
    match &font.cid {
        None => {
            objects.insert(5, format!("<</Type /Font {}{fd}>>", font.dict).into_bytes());
        }
        Some(cid) => {
            objects.insert(
                5,
                format!("<</Type /Font {} /DescendantFonts [8 0 R]>>", font.dict).into_bytes(),
            );
            objects.insert(
                8,
                format!(
                    "<</Type /Font {cid} /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>>{fd}>>"
                )
                .into_bytes(),
            );
        }
    }
    build(&objects)
}

/// PDF из одной страницы 200 × 100 pt со шрифтами `/F0`, `/F1`… — словари `fonts`
/// (объекты с номера 1000); содержимое показывает каждым шрифтом строку `show`.
/// `extra` — прочие объекты (номера 5…999).
pub fn pdf_fonts(fonts: &[String], show: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut objects: BTreeMap<u32, Vec<u8>> = extra.iter().cloned().collect();
    let names: String = (0..fonts.len())
        .map(|i| format!("/F{i} {} 0 R ", 1000 + i))
        .collect();
    let content: String = (0..fonts.len())
        .map(|i| format!("/F{i} 12 Tf {show} Tj "))
        .collect();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] \
             /Resources <</Font <<{names}>>>> /Contents 4 0 R>>"
        )
        .into_bytes(),
    );
    objects.insert(4, stream("", format!("BT 10 15 Td {content}ET").as_bytes()));
    for (i, font) in fonts.iter().enumerate() {
        objects.insert(1000 + i as u32, font.clone().into_bytes());
    }
    build(&objects)
}

/// Дескриптор с программой `pdfetest-sans.ttf` (объекты 6 и 7) для [`pdf_fonts`].
pub fn shared_program() -> Vec<(u32, Vec<u8>)> {
    vec![
        (
            6,
            b"<</Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 \
              /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
              /CapHeight 700 /StemV 80 /FontFile2 7 0 R>>"
                .to_vec(),
        ),
        (7, stream("", &fixture("pdfetest-sans.ttf"))),
    ]
}

/// Карта RunLengthDecode × 2 (ISO 32000-1 §7.4.5): промежуточное звено — `inner`
/// байт пар (0, 0) («один байт 0») и EOD, итог — `inner / 2` нулей.
pub fn double_run_length(inner: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut n = inner;
    while n > 0 {
        let k = n.min(128);
        out.extend_from_slice(&[(257 - k) as u8, 0]);
        n -= k;
    }
    out.extend_from_slice(&[0, 128, 128]);
    out
}

/// Type0 с CIDFontType2-потомком `descendant` (программа — [`shared_program`]).
pub fn type0_with(descendant: u32) -> String {
    format!(
        "<</Type /Font /Subtype /Type0 /BaseFont /PdfeTestSans /Encoding /Identity-H \
         /DescendantFonts [{descendant} 0 R]>>"
    )
}

/// CIDFontType2-потомок с картой `map` (объект) или без неё.
pub fn cid_descendant(map: Option<u32>) -> Vec<u8> {
    let map = map
        .map(|m| format!(" /CIDToGIDMap {m} 0 R"))
        .unwrap_or_default();
    format!(
        "<</Type /Font /Subtype /CIDFontType2 /BaseFont /PdfeTestSans \
         /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> \
         /FontDescriptor 6 0 R{map}>>"
    )
    .into_bytes()
}

/// Шрифты показов страницы 1 в порядке первого показа.
pub fn page_fonts(doc: &Document) -> Vec<Arc<Font>> {
    let interpreter = Interpreter::new(doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Collect::default();
    interpreter.run(&page, &mut sink).unwrap();
    sink.fonts
}

fn build(objects: &BTreeMap<u32, Vec<u8>>) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let size = objects.keys().max().map_or(1, |m| m + 1);
    let mut offsets = BTreeMap::new();
    for (n, body) in objects {
        offsets.insert(*n, out.len());
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f\r\n").as_bytes());
    for n in 1..size {
        match offsets.get(&n) {
            Some(o) => out.extend_from_slice(format!("{o:010} 00000 n\r\n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f\r\n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

pub fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

#[derive(Default)]
struct Collect {
    fonts: Vec<Arc<Font>>,
}

impl Sink for Collect {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, .. } = &paint.kind
            && !self.fonts.iter().any(|f| Arc::ptr_eq(f, font))
        {
            self.fonts.push(Arc::clone(font));
        }
        Flow::Continue
    }
}

/// Шрифт первого показа страницы 1.
pub fn first_font(doc: &Document) -> Arc<Font> {
    let interpreter = Interpreter::new(doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Collect::default();
    let outcome = interpreter.run(&page, &mut sink).unwrap();
    match sink.fonts.into_iter().next() {
        Some(font) => font,
        None => panic!("показ текста на странице: {outcome:?}"),
    }
}
