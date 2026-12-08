//! Common to the tests with gs: a skip outside macOS, temporary folders, synthetic PDFs.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gsref::inputs::{Resolved, Row, Store};
use gsref::{Cache, Input, Options};

/// Whether a test with gs runs. Outside macOS — a skip with a line in stderr; on macOS — only
/// `PDFE_GSREF_SKIP=1`. On macOS without gs or with a foreign manifest the test fails.
pub fn gs_ready(test: &str) -> bool {
    if !cfg!(target_os = "macos") {
        eprintln!("{test}: skipped — the gs reference is computed only on macOS");
        return false;
    }
    if std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("{test}: skipped — PDFE_GSREF_SKIP=1");
        return false;
    }
    true
}

pub const GS: &str = "/opt/homebrew/bin/gs";

/// A temporary folder, removed at the end of the test.
pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new(name: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("gsref-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(fs::canonicalize(&dir).unwrap())
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn cache(temp: &Temp, options: Options) -> Cache {
    Cache::open(&temp.path("cache"), Path::new(GS), options).unwrap()
}

/// Put a PDF into the input store of the temporary folder.
pub fn input(temp: &Temp, name: &str, pdf: &[u8]) -> Input {
    let source = temp.path(&format!("src/{name}.pdf"));
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, pdf).unwrap();
    let store = Store::open(&temp.path("inputs")).unwrap();
    let row = Row {
        line: 1,
        path: source,
        label: Some(name.to_string()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    };
    match store.resolve(&row).unwrap() {
        Resolved::Ready(input) => input,
        Resolved::Changed { .. } => unreachable!(),
    }
}

/// A PDF name: bytes outside the printable ones and delimiters — `#XX`.
fn pdf_name(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &c in name {
        if (0x21..=0x7e).contains(&c) && !b"#()<>[]{}/%".contains(&c) {
            out.push(c);
        } else {
            out.extend_from_slice(format!("#{c:02X}").as_bytes());
        }
    }
    out
}

/// A PDF from ready objects (numbers from 1) and a trailer dictionary without `/Size`. `xref_shift`
/// shifts `startxref`: gs repairs the table and complains.
pub fn assemble(objects: &[Vec<u8>], trailer: &str, xref_shift: usize) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (k, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        out.extend_from_slice(object);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} {trailer} >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            xref + xref_shift
        )
        .as_bytes(),
    );
    out
}

fn stream(data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A PDF with pages `pages` (content), of size `w` × `h` pt and spot colourants `spots` (`/CS<k>`:
/// Separation with an alternate CMYK) in `/Resources` of each page.
pub fn pdf(pages: &[&str], w: u32, h: u32, spots: &[&[u8]]) -> Vec<u8> {
    let mut objects: Vec<Vec<u8>> = Vec::new();
    let mut spaces = Vec::new();
    for (k, name) in spots.iter().enumerate() {
        objects.push(
            b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>".to_vec(),
        );
        let function = objects.len();
        let mut space = b"[/Separation /".to_vec();
        space.extend_from_slice(&pdf_name(name));
        space.extend_from_slice(format!(" /DeviceCMYK {function} 0 R]").as_bytes());
        objects.push(space);
        spaces.push(format!("/CS{k} {} 0 R", objects.len()));
    }
    let resources = format!("<< /ColorSpace << {} >> >>", spaces.join(" "));
    let mut contents = Vec::new();
    for page in pages {
        objects.push(stream(page.as_bytes()));
        contents.push(objects.len());
    }
    let pages_id = objects.len() + contents.len() + 1;
    let mut kids = Vec::new();
    for content in contents {
        objects.push(
            format!(
                "<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {w} {h}] /Resources {resources} /Contents {content} 0 R >>"
            )
            .into_bytes(),
        );
        kids.push(format!("{} 0 R", objects.len()));
    }
    objects.push(
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            kids.len()
        )
        .into_bytes(),
    );
    objects.push(format!("<< /Type /Catalog /Pages {pages_id} 0 R >>").into_bytes());
    assemble(&objects, &format!("/Root {} 0 R", objects.len()), 0)
}

/// Content: the rectangle of the spot colourant `/CS<k>` with tint `tint`.
pub fn spot_rect(k: usize, tint: f32, x: u32, y: u32, w: u32, h: u32) -> String {
    format!("/CS{k} cs {tint} scn {x} {y} {w} {h} re f\n")
}

/// A 220 × 40 page with text in a non-embedded font `base`.
pub fn font_pdf(base: &str) -> Vec<u8> {
    let content = b"BT /F1 24 Tf 5 10 Td (Hamburgefonts) Tj ET";
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 220 40] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream(content),
        format!("<< /Type /Font /Subtype /TrueType /BaseFont /{base} /Encoding /WinAnsiEncoding >>").into_bytes(),
    ];
    assemble(&objects, "/Root 1 0 R", 0)
}

/// Two pages, `/Info` with `/Producer` and a shifted `startxref`: gs repairs and prints a summary
/// with `Producer` (Z4).
pub fn broken_info_pdf() -> Vec<u8> {
    let objects = vec![
        stream(b"0 0 0 1 k 10 10 20 20 re f"),
        stream(b"0 1 0 0 k 0 0 5 5 re f"),
        b"<< /Type /Page /Parent 5 0 R /MediaBox [0 0 100 100] /Contents 1 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 5 0 R /MediaBox [0 0 100 100] /Contents 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Catalog /Pages 5 0 R >>".to_vec(),
    ];
    assemble(
        &objects,
        "/Info << /Producer (SecretProducer 1.0) /Title (SecretTitle) >> /Root 6 0 R",
        7,
    )
}

/// All files under the folder (recursively).
pub fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(files_under(&path));
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Whether any file under the folder contains the substring, ignoring ASCII case.
pub fn any_file_contains(dir: &Path, needle: &str) -> Option<PathBuf> {
    let needle = needle.to_ascii_lowercase().into_bytes();
    files_under(dir).into_iter().find(|path| {
        fs::read(path)
            .map(|bytes| {
                bytes
                    .to_ascii_lowercase()
                    .windows(needle.len())
                    .any(|w| w == needle.as_slice())
            })
            .unwrap_or(false)
    })
}
