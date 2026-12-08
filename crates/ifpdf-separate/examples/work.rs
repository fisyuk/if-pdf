//! The measurement for the limit [`ifpdf_separate::Work`] (diff review of step 3, item 1): how much
//! interpreter work whole corpus documents give and how much time the call limit costs.
//!
//! ```sh
//! cargo run --release -p ifpdf-separate --example work -- corpus-private/s114/model_list.txt
//! ```
//!
//! 1. The corpus (the list is a path per line): the sum of `Interpreter::inks` over all pages of
//!    the document at 72 dpi — what the census of the operation counts, and the sum of the whole
//!    call as the operation counts it: census + 2 × `Rendered::content` (`render_measured`; for a
//!    page that is not ready — its census). Into the output — only numbers, no paths and `/Info`.
//! 2. Speed: synthetic pages — a Flate stream of 64 MiB of spaces (decompression and the lexer) and
//!    a form `q Q` of 1 MiB called 64 times (operators and the lexer with repeats); the time of one
//!    pass (the best of three) and the time in which a call exhausts the limit.

use std::io::Write;
use std::time::Instant;

use ifpdf_content::{Interpreter, Spent};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Options, geometry, render_measured};
use ifpdf_separate::Work;

fn add(total: &mut Spent, spent: &Spent, k: u64) {
    total.operators += k * spent.operators;
    total.bytes += k * spent.bytes;
    total.decoded += k as usize * spent.decoded;
}

/// Pages, the sum of the census and the sum of the call.
fn census(doc: &Document) -> Option<(usize, Spent, Spent)> {
    let mut total = Spent::default();
    let mut call = Spent::default();
    let count = doc.page_count();
    for number in 1..=count {
        let page = doc.page(number)?.ok()?;
        let device = geometry(&page, &Options::new(72))
            .map(|g| g.value.device)
            .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let interpreter = Interpreter::new(
            doc,
            ifpdf_content::Options {
                device,
                ..Default::default()
            },
        )
        .ok()?
        .value;
        let (outcome, spent) = interpreter.inks_measured(&page);
        let spent = outcome.map(|o| o.spent).unwrap_or(spent);
        add(&mut total, &spent, 1);
        add(&mut call, &spent, 1);
        let (_, _, content) = render_measured(doc, &page, &Options::new(72));
        add(&mut call, &content, 2);
    }
    Some((count, total, call))
}

fn assemble(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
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
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut s = format!("<< /Length {} {dict} >>\nstream\n", data.len()).into_bytes();
    s.extend_from_slice(data);
    s.extend_from_slice(b"\nendstream");
    s
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(data).expect("zlib");
    encoder.finish().expect("zlib")
}

fn one_page(resources: &str, content: Vec<u8>, extra: Vec<Vec<u8>>) -> Vec<u8> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /MediaBox [0 0 10 10] /Resources {resources} /Contents 4 0 R >>")
            .into_bytes(),
        content,
    ];
    objects.extend(extra);
    assemble(&objects)
}

/// The best of three times of one pass of the census of page 1 and its work.
fn pass(pdf: Vec<u8>) -> (f64, Spent) {
    let doc = Document::open(Bytes::from(pdf), &Limits::default()).expect("PDF");
    let page = doc.page(1).expect("page 1").expect("page 1");
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("interpreter")
        .value;
    let mut best = f64::MAX;
    let mut spent = Spent::default();
    for _ in 0..3 {
        let started = Instant::now();
        spent = interpreter.inks(&page).expect("census").spent;
        best = best.min(started.elapsed().as_secs_f64());
    }
    (best, spent)
}

fn main() {
    let limit = Work::default();
    let lists: Vec<String> = std::env::args().skip(1).collect();
    let mut docs = 0usize;
    let mut failed = 0usize;
    let mut pages = 0usize;
    let mut max = (0u64, 0u64, 0u64);
    let mut call_max = (0u64, 0u64, 0u64);
    let mut max_pages = 0usize;
    for list in &lists {
        let text = std::fs::read_to_string(list).expect("list");
        for path in text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let Ok(bytes) = std::fs::read(path) else {
                failed += 1;
                continue;
            };
            let Ok(doc) = Document::open(Bytes::from(bytes), &Limits::default()) else {
                failed += 1;
                continue;
            };
            let Some((count, total, call)) = census(&doc) else {
                failed += 1;
                continue;
            };
            docs += 1;
            pages += count;
            max_pages = max_pages.max(count);
            max.0 = max.0.max(total.operators);
            max.1 = max.1.max(total.bytes);
            max.2 = max.2.max(total.decoded as u64);
            call_max.0 = call_max.0.max(call.operators);
            call_max.1 = call_max.1.max(call.bytes);
            call_max.2 = call_max.2.max(call.decoded as u64);
        }
    }
    if !lists.is_empty() {
        println!(
            "corpus: documents {docs} ({pages} pages, the largest — {max_pages}), did not open or page refusal {failed}"
        );
        for (what, most, call, l) in [
            ("операторов", max.0, call_max.0, limit.operators),
            ("lexer bytes", max.1, call_max.1, limit.bytes),
            ("decoded bytes", max.2, call_max.2, limit.decoded),
        ] {
            println!(
                "  {what}: the largest census sum of a document {most} (estimate before the raster ×3 — {}), of a call {call}; limit {l}, reserve {:.0}×",
                most * 3,
                l as f64 / (most * 3).max(call).max(1) as f64
            );
        }
    }

    // Speed.
    let spaces = 64usize << 20;
    let flate = one_page(
        "<< >>",
        stream("/Filter /FlateDecode", &deflate(&vec![b' '; spaces])),
        vec![],
    );
    let (t_flate, s_flate) = pass(flate);
    let form: Vec<u8> = b"q Q ".repeat(1 << 18);
    let calls: Vec<u8> = b"/F Do ".repeat(64);
    let forms = one_page(
        "<< /XObject << /F 5 0 R >> >>",
        stream("", &calls),
        vec![stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Filter /FlateDecode",
            &deflate(&form),
        )],
    );
    let (t_forms, s_forms) = pass(forms);
    println!(
        "Flate 64 MiB of spaces: pass {t_flate:.3} s; unpacking {} B, lexer {} B; the call unpacking limit — {:.1} s",
        s_flate.decoded,
        s_flate.bytes,
        t_flate * limit.decoded as f64 / s_flate.decoded.max(1) as f64
    );
    println!(
        "form q Q 1 MiB × 64: pass {t_forms:.3} s; operators {}, lexer {} B; the call operators limit — {:.1} s, the lexer limit (by the speed of spaces) — {:.1} s",
        s_forms.operators,
        s_forms.bytes,
        t_forms * limit.operators as f64 / s_forms.operators.max(1) as f64,
        t_flate * limit.bytes as f64 / s_flate.bytes.max(1) as f64
    );
}
