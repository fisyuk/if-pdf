//! Probe of `run` with colour and flattening on a file (brief S1-59 P3, step 4; checks 8, 9).
//!
//! `cargo run --release -p ifpdf-transform --example flatten_probe -- <input> <output.pdf>
//! [--colors] [--flatten] [--dpi N]`
//!
//! - `--colors` — CMYK on P (`crates/ifpdf-color/profiles/ISOcoated_v2_bas.ICC`), sources are
//!   `sGrey-v4.icc`, `sRGB.icc`; `bpc: true` (gs mode, brief P3, R4 (6)), `output_intent: Keep`,
//!   `blend: Keep`, `image_encode: Flate` (as stand S1-52 `transform_stand`);
//! - `--flatten` — `Flatten` of gs mode (T17): `Render`, 32 components, the profiles are the same;
//!   `--dpi` — raster resolution, 150 by default.
//!
//! The write is `strip_unreachable: true`. A TSV line on stdout:
//! 1. the refusal code or `ok`;
//! 2. sha256 of the output (`-` on refusal);
//! 3. images of `Report::flatten.images` in order: sha256 of the decoded data and, if
//!    the space has a function (DeviceN), `/` and sha256 of its decoded data (a stream)
//!    or of the dictionary text; separated by commas, `-` — none;
//! 4. residual transparency keys on the output (bypass of check 2 (b): a copy of
//!    `tests/common::residual` of `ifpdf-flatten`);
//! 5. flattened pages (from 1) separated by commas, `-` — none;
//! 6. refusal places separated by commas, `-` — none; then the refusal text.
//!
//! SHA-256 is our own (FIPS 180-4), so as not to add a dependency: cross-check — `shasum -a 256`
//! of the output (`docs/tasks/S1-59/measurements.md`, 'Part 3').
use std::collections::BTreeSet;
use std::process::ExitCode;
use std::sync::Arc;

use ifpdf_flatten::{Annotations, Color, Flatten};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Bytes, Chain, Document, ObjId, Object, SaveOptions, Stream};
use ifpdf_transform::{
    Blend, ColorTarget, ImageEncode, Limits, OutputIntentRule, Plan, Sources, run,
};

/// Limit of unpacking an image and a function.
const DECODE: usize = 1 << 31;

fn profile(name: &str) -> Arc<[u8]> {
    let path = format!(
        "{}/../ifpdf-color/profiles/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    match std::fs::read(&path) {
        Ok(bytes) => bytes.into(),
        Err(e) => {
            eprintln!("{path}: {e}");
            std::process::exit(2);
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(input), Some(output)) = (args.first(), args.get(1)) else {
        eprintln!("flatten_probe <input> <output.pdf> [--colors] [--flatten] [--dpi N]");
        return ExitCode::from(2);
    };
    let mut ppi = 150;
    let mut with_colors = false;
    let mut with_flatten = false;
    let mut rest = args.iter().skip(2);
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--colors" => with_colors = true,
            "--flatten" => with_flatten = true,
            "--dpi" => match rest.next().and_then(|value| value.parse().ok()) {
                Some(value) => ppi = value,
                None => {
                    eprintln!("--dpi N");
                    return ExitCode::from(2);
                }
            },
            other => {
                eprintln!("key {other}?");
                return ExitCode::from(2);
            }
        }
    }
    let gray = profile("sGrey-v4.icc");
    let rgb = profile("sRGB.icc");
    let p = profile("ISOcoated_v2_bas.ICC");
    let mut plan = Plan::default();
    if with_colors {
        let mut target = ColorTarget::new(
            p.clone(),
            Sources::new(gray.clone(), rgb.clone(), p.clone()),
        );
        target.bpc = true;
        target.output_intent = Some(OutputIntentRule::Drop);
        target.blend = Some(Blend::Keep);
        target.image_encode = Some(ImageEncode::Flate);
        plan.colors = Some(target);
    }
    if with_flatten {
        plan.flatten = Some(Flatten {
            ppi,
            color: Color {
                gray,
                rgb,
                output: p,
            },
            annotations: Annotations::Render,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 32,
        });
    }
    let bytes = match std::fs::read(input) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("{input}: {e}");
            return ExitCode::from(2);
        }
    };
    let mut doc = match Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()) {
        Ok(doc) => doc,
        Err(e) => {
            println!("{}\t-\t-\t-\t-\t-\t{}", e.code(), e.message);
            return ExitCode::SUCCESS;
        }
    };
    let report = match run(&mut doc, &plan, &Limits::default()) {
        Ok(report) => report,
        Err(e) => {
            let places = if e.places.is_empty() {
                "-".to_string()
            } else {
                e.places.join(",")
            };
            println!("{}\t-\t-\t-\t-\t{places}\t{}", e.code, e.message);
            return ExitCode::SUCCESS;
        }
    };
    let saved = match doc.save(&SaveOptions {
        strip_unreachable: true,
        ..SaveOptions::default()
    }) {
        Ok(saved) => saved.bytes.to_vec(),
        Err(e) => {
            println!("{}\t-\t-\t-\t-\t-\tsave: {}", e.code(), e.message);
            return ExitCode::SUCCESS;
        }
    };
    if let Err(e) = std::fs::write(output, &saved) {
        eprintln!("{output}: {e}");
        return ExitCode::from(2);
    }
    let images: Vec<String> = report
        .flatten
        .as_ref()
        .map(|flatten| {
            flatten
                .images
                .iter()
                .map(|id| image_hash(&doc, *id))
                .collect()
        })
        .unwrap_or_default();
    let pages: Vec<String> = report
        .flatten
        .as_ref()
        .map(|flatten| {
            flatten
                .pages
                .iter()
                .map(|page| (u64::from(page.page) + 1).to_string())
                .collect()
        })
        .unwrap_or_default();
    let residual = match Document::open(Bytes::from(saved.clone()), &ifpdf_model::Limits::default())
    {
        Ok(out) => residual(&out).len().to_string(),
        Err(e) => format!("open: {}", e.code()),
    };
    println!(
        "ok\t{}\t{}\t{residual}\t{}\t-",
        hex(&sha256(&saved)),
        dash(&images),
        dash(&pages)
    );
    ExitCode::SUCCESS
}

fn dash(items: &[String]) -> String {
    if items.is_empty() {
        "-".to_string()
    } else {
        items.join(",")
    }
}

/// sha256 of the decoded data of an image and of the function of its space.
fn image_hash(doc: &Document, id: ObjId) -> String {
    let Some(stream) = stream(doc, id) else {
        return "нет".to_string();
    };
    let mut out = decoded_hash(doc, &stream);
    if let Some(Object::Array(space)) = stream.dict.get(b"ColorSpace") {
        // `[/DeviceN names alternate function]` (ISO 32000-2 §8.6.6.5).
        match space.get(3) {
            Some(Object::Ref(function)) => {
                if let Some(function) = self::stream(doc, *function) {
                    out.push('/');
                    out.push_str(&decoded_hash(doc, &function));
                }
            }
            Some(other) => {
                out.push('/');
                out.push_str(&hex(&sha256(format!("{other:?}").as_bytes())));
            }
            None => {}
        }
    }
    out
}

fn stream(doc: &Document, id: ObjId) -> Option<Stream> {
    match doc.get(id).ok()??.body.clone() {
        Body::Stream(stream) => Some(stream),
        Body::Object(_) => None,
    }
}

fn decoded_hash(doc: &Document, stream: &Stream) -> String {
    let mut bytes = Vec::new();
    let mut work = Work::new(DECODE);
    match doc.decode(stream, DECODE, &mut work, |chunk| {
        bytes.extend_from_slice(chunk)
    }) {
        Ok(_) => hex(&sha256(&bytes)),
        Err(e) => format!("decode:{}", e.code()),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 per FIPS 180-4, §6.2.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (t, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[t] = u32::from_be_bytes(*word);
        }
        for t in 16..64 {
            let s0 = w[t - 15].rotate_right(7) ^ w[t - 15].rotate_right(18) ^ (w[t - 15] >> 3);
            let s1 = w[t - 2].rotate_right(17) ^ w[t - 2].rotate_right(19) ^ (w[t - 2] >> 10);
            w[t] = w[t - 16]
                .wrapping_add(s0)
                .wrapping_add(w[t - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for t in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[t])
                .wrapping_add(w[t]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, value) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut out = [0u8; 32];
    for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Transparency keys of ISO 15930-4 §6.16 and `/CA`, `/ca`, `/BM` of annotation dictionaries
/// throughout everything reachable from the pages (except the `/Group` of the page dictionary): a
/// copy of `tests/common::residual` of `ifpdf-flatten` without panics (a broken one is skipped).
fn residual(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    let mut stack: Vec<(String, Object)> = Vec::new();
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        stack.push((format!("стр. {number}"), Object::Dict(page.dict().clone())));
        stack.push((
            format!("resources of page {number}"),
            Object::Dict(page.resources().dict().clone()),
        ));
    }
    while let Some((at, object)) = stack.pop() {
        match object {
            Object::Ref(target) => {
                if !seen.insert(target) {
                    continue;
                }
                let Ok(Some(parsed)) = doc.get(target) else {
                    continue;
                };
                let place = format!("{} {}", target.num, target.r#gen);
                match &parsed.body {
                    Body::Object(object) => stack.push((place, object.clone())),
                    Body::Stream(stream) => stack.push((place, Object::Dict(stream.dict.clone()))),
                }
            }
            Object::Dict(dict) => {
                let page = dict.get(b"Type").and_then(Object::as_name) == Some(b"Page");
                for key in [&b"CA"[..], b"ca"] {
                    if let Some(value) = held(doc, dict.get(key))
                        && number(&value).is_some_and(|value| value != 1.0)
                    {
                        out.push(format!("{at}: /{}", String::from_utf8_lossy(key)));
                    }
                }
                if let Some(blend) = held(doc, dict.get(b"BM"))
                    && !matches!(blend.as_name(), Some(b"Normal" | b"Compatible"))
                {
                    out.push(format!("{at}: /BM"));
                }
                if let Some(mask) = held(doc, dict.get(b"SMask"))
                    && mask.as_name() != Some(b"None")
                {
                    out.push(format!("{at}: /SMask"));
                }
                // A meaning for a JPX image alone (ISO 32000-2, Table 87).
                if let Some(flag) = held(doc, dict.get(b"SMaskInData"))
                    && number(&flag) != Some(0.0)
                    && held(doc, dict.get(b"Filter")).is_some_and(|filter| jpx(doc, &filter))
                {
                    out.push(format!("{at}: /SMaskInData"));
                }
                if !page
                    && let Some(Object::Dict(group)) = held(doc, dict.get(b"Group"))
                    && held(doc, group.get(b"S"))
                        .as_ref()
                        .and_then(Object::as_name)
                        == Some(b"Transparency")
                {
                    out.push(format!("{at}: /Group /S /Transparency"));
                }
                for (_, value) in dict.iter() {
                    stack.push((at.clone(), value.clone()));
                }
            }
            Object::Array(items) => {
                for item in items {
                    stack.push((at.clone(), item));
                }
            }
            _ => {}
        }
    }
    out.sort();
    out
}

/// The value of a key at the end of its references, of a stream its dictionary; `None` — no key
/// (a `null`, an undefined object, a ring of references) or an object that cannot be read.
fn held(doc: &Document, value: Option<&Object>) -> Option<Object> {
    let object = match value? {
        Object::Ref(target) => {
            let Ok(Chain::End(end)) = doc.follow(*target) else {
                return None;
            };
            match &doc.get(end).ok()??.body {
                Body::Object(object) => object.clone(),
                Body::Stream(stream) => Object::Dict(stream.dict.clone()),
            }
        }
        value => value.clone(),
    };
    (object != Object::Null).then_some(object)
}

/// The last filter is `JPXDecode`.
fn jpx(doc: &Document, filter: &Object) -> bool {
    let last = match filter {
        Object::Array(items) => held(doc, items.last()),
        filter => Some(filter.clone()),
    };
    last.as_ref().and_then(Object::as_name) == Some(b"JPXDecode")
}

fn number(value: &Object) -> Option<f64> {
    match value {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}
