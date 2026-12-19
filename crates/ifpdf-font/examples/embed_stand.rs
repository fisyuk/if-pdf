//! Font embedding stand (brief S1-58).
//!
//! `cargo run -p ifpdf-font --example embed_stand -- compare <a.pdf> <b.pdf> [--dpi
//! 72,150,300,600]` — the render of the engine (`ifpdf-render`, 8 bit) of two files page by page:
//! differing pixels (a place where at least one plate differs) at each resolution. Measurements of
//! step 0 of P1 (T3, T4).
//!
//! `… -- run <set> <file>…` — embedding of all non-embedded fonts (`Embed::new(vec![], Keep)`) per
//! file: census by the `prepare` report (new features of step 0), `run`, bytes before and after,
//! time; (a) — the engine render of all pages at 150 ppi (differing and distant pixels;
//! `S158_NO_RENDER` — without (a)); non-interference — the input objects, except the edited ones,
//! are the same (service entries that disappeared — separately); a descriptor edited in place — all
//! input objects that reference it are embedded targets with one program `FontFile2` (T7); for CID
//! targets (P2) — the conditions of class (a) 'subset autohinter without bytecode': (i) the 'whole
//! file' check (`Limits::whole_cid`) on pages with differences, (ii) outlines, (iii) widths and
//! `hmtx` (`cid_glyphs`). The output (`Layout::Classic`) and the expectations (d) — into the folder
//! `$S158_OUT` (if set) for (b)–(e): `method/s158_stand.py`.
//! Prints only the file number in the set and numbers (the production-file rule).
//!
//! `… -- gs <a.pdf> <b.pdf> [--dpi 150]` — (b) of the stand: a gs 10.08.0 render with the engine
//! map (`gsref`), all pages, per page — differing and distant pixels and colourant pixels.

use std::process::ExitCode;

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Options, Samples};

fn open(path: &str) -> Result<Document, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    Document::open(Bytes::from(bytes), &Limits::default()).map_err(|e| format!("{path}: {e}"))
}

/// Render of page `number` at `ppi`: the plates row by row, one byte per pixel and plate (16 bit —
/// the high byte).
fn raster(doc: &Document, number: usize, ppi: u32) -> Result<(usize, usize, Vec<Vec<u8>>), String> {
    let page = doc
        .page(number)
        .ok_or("нет страницы")?
        .map_err(|e| e.to_string())?;
    let plates = ifpdf_render::render(doc, &page, &Options::new(ppi))
        .map(|r| r.plates)
        .map_err(|e| format!("{e:?}"))?;
    let planes = plates
        .planes
        .iter()
        .map(|p| match &p.samples {
            Samples::U8(v) => v.clone(),
            Samples::U16(v) => v.iter().map(|s| (s >> 8) as u8).collect(),
        })
        .collect();
    Ok((plates.width as usize, plates.height as usize, planes))
}

/// Differing pixels between renders and of them the 'distant' ones: the pixel value of one raster
/// is not found among the 3×3 neighbours in the other (an edge shift of more than a pixel). The
/// tolerance of the classes (a) of the brief — `measurements.md`, 'Part 1, step 0'. The third — the
/// colourant pixels in `a`.
pub fn differing(
    a: &Document,
    b: &Document,
    number: usize,
    ppi: u32,
) -> Result<(u64, u64, u64), String> {
    let (wa, ha, pa) = raster(a, number, ppi)?;
    let (wb, hb, pb) = raster(b, number, ppi)?;
    if (wa, ha) != (wb, hb) || pa.len() != pb.len() {
        return Err("different sizes or plates".into());
    }
    Ok(diff_planes(wa, ha, &pa, &pb))
}

/// Differing, distant and colourant (in `pa`) pixels of two rasters `w × h` of plates; 0 — no
/// colourant.
fn diff_planes(wa: usize, ha: usize, pa: &[Vec<u8>], pb: &[Vec<u8>]) -> (u64, u64, u64) {
    let at = |planes: &[Vec<u8>], i: usize| -> Vec<u8> {
        planes
            .iter()
            .map(|p| p.get(i).copied().unwrap_or(0))
            .collect()
    };
    let near = |planes: &[Vec<u8>], x: usize, y: usize, value: &[u8]| -> bool {
        (y.saturating_sub(1)..=(y + 1).min(ha - 1)).any(|yy| {
            (x.saturating_sub(1)..=(x + 1).min(wa - 1)).any(|xx| at(planes, yy * wa + xx) == value)
        })
    };
    let (mut n, mut far, mut ink) = (0u64, 0u64, 0u64);
    for i in 0..wa * ha {
        let (va, vb) = (at(pa, i), at(pb, i));
        if va.iter().any(|v| *v != 0) {
            ink += 1;
        }
        if va == vb {
            continue;
        }
        n += 1;
        let (x, y) = (i % wa, i / wa);
        if !(near(pb, x, y, &va) && near(pa, x, y, &vb)) {
            far += 1;
        }
    }
    (n, far, ink)
}

/// PGM (`pgmraw` of gs): width, height, samples.
fn pgm(data: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let mut fields = Vec::new();
    let mut pos = 0;
    while fields.len() < 4 {
        let end = pos + data.get(pos..)?.iter().position(|b| *b == b'\n')?;
        let line = data.get(pos..end)?;
        let line = line.split(|b| *b == b'#').next().unwrap_or_default();
        fields.extend(
            line.split(|b| b.is_ascii_whitespace())
                .filter(|f| !f.is_empty())
                .map(|f| String::from_utf8_lossy(f).to_string()),
        );
        pos = end + 1;
    }
    let w = fields.get(1)?.parse().ok()?;
    let h = fields.get(2)?.parse().ok()?;
    Some((w, h, data.get(pos..)?.to_vec()))
}

/// (b) of the stand: gs 10.08.0 with the engine map (`gsref::fonts::prepare`, as in the tests),
/// `pgmraw`, all pages of two files; per page — differing, distant, colourant.
fn gs(args: &[String]) -> Result<(), String> {
    let [a, b, rest @ ..] = args else {
        return Err("gs <a.pdf> <b.pdf> [--dpi 150]".into());
    };
    let ppi: u32 = match rest {
        [flag, d] if flag == "--dpi" => d.parse().map_err(|_| format!("ppi: {d}"))?,
        _ => 150,
    };
    let dir = std::env::temp_dir().join(format!("pdfe-s158-stand-gs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let result = (|| {
        let (map, _) = gsref::fonts::prepare(&dir).map_err(|e| format!("{e:?}"))?;
        let mut pages = Vec::new();
        for (side, pdf) in [("a", a), ("b", b)] {
            let status = std::process::Command::new("gs")
                .args(["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-dNONATIVEFONTMAP"])
                .arg(format!("-sFONTMAP={}", map.display()))
                .arg(format!("--permit-file-read={}/", dir.display()))
                .args(["-sDEVICE=pgmraw", &format!("-r{ppi}"), "-o"])
                .arg(dir.join(format!("{side}-%d.pgm")))
                .arg(pdf)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map_err(|e| e.to_string())?;
            if !status.success() {
                return Err(format!("gs {side}: {status}"));
            }
        }
        for number in 1.. {
            let (Ok(da), Ok(db)) = (
                std::fs::read(dir.join(format!("a-{number}.pgm"))),
                std::fs::read(dir.join(format!("b-{number}.pgm"))),
            ) else {
                break;
            };
            let (Some((wa, ha, ra)), Some((wb, hb, rb))) = (pgm(&da), pgm(&db)) else {
                return Err(format!("страница {number}: pgm"));
            };
            if (wa, ha) != (wb, hb) {
                return Err(format!("page {number}: different sizes"));
            }
            // 255 — white; colourant — not 255: one 'plate' with inversion.
            let inv = |r: Vec<u8>| vec![r.into_iter().map(|v| 255 - v).collect::<Vec<u8>>()];
            pages.push(diff_planes(wa, ha, &inv(ra), &inv(rb)));
        }
        Ok(pages)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    for (i, (n, far, ink)) in result?.into_iter().enumerate() {
        println!(
            "page {}: differing {n}, distant {far}, colourant {ink}",
            i + 1
        );
    }
    Ok(())
}

fn compare(args: &[String]) -> Result<(), String> {
    let [a, b, rest @ ..] = args else {
        return Err("compare <a.pdf> <b.pdf> [--dpi 72,150,300,600]".into());
    };
    let mut ppis = vec![72, 150, 300, 600];
    if let [flag, list] = rest
        && flag == "--dpi"
    {
        ppis = list
            .split(',')
            .map(|d| d.parse().map_err(|_| format!("ppi: {d}")))
            .collect::<Result<_, _>>()?;
    }
    let (da, db) = (open(a)?, open(b)?);
    for number in 1..=da.page_count() {
        for &ppi in &ppis {
            let (n, far, ink) = differing(&da, &db, number, ppi)?;
            println!(
                "page {number}, {ppi} ppi: differing pixels {n}, distant {far}, colourant {ink}"
            );
        }
    }
    Ok(())
}

/// Service entry: 0 — an object stream or a reference stream, 1 — a linearization dictionary, 2 — a
/// possible hint stream (a stream without `/Type` and `/Subtype`, with `/S`; counted only in a
/// linearized file).
fn service(doc: &Document, n: u32) -> Option<u8> {
    let parsed = doc.get(ifpdf_model::ObjId::new(n, 0)).ok()??;
    match &parsed.body {
        ifpdf_model::Body::Stream(s) => {
            let ty = s.dict.get(b"Type").and_then(|t| t.as_name());
            if matches!(ty, Some(b"ObjStm" | b"XRef")) {
                Some(0)
            } else {
                (ty.is_none() && s.dict.contains_key(b"S") && !s.dict.contains_key(b"Subtype"))
                    .then_some(2)
            }
        }
        ifpdf_model::Body::Object(o) => o
            .as_dict()
            .is_some_and(|d| d.contains_key(b"Linearized"))
            .then_some(1),
    }
}

/// Back references of the input: an object → the objects whose values reference it (all entries).
fn referrers(
    doc: &Document,
) -> std::collections::BTreeMap<ifpdf_model::ObjId, std::collections::BTreeSet<ifpdf_model::ObjId>>
{
    fn refs(o: &ifpdf_model::Object, out: &mut Vec<ifpdf_model::ObjId>) {
        match o {
            ifpdf_model::Object::Ref(id) => out.push(*id),
            ifpdf_model::Object::Array(items) => items.iter().for_each(|i| refs(i, out)),
            ifpdf_model::Object::Dict(d) => d.iter().for_each(|(_, v)| refs(v, out)),
            _ => {}
        }
    }
    let mut map = std::collections::BTreeMap::<_, std::collections::BTreeSet<_>>::new();
    for n in 1..doc.store().next_id().num {
        let id = ifpdf_model::ObjId::new(n, 0);
        let Some(parsed) = doc.get(id).ok().flatten() else {
            continue;
        };
        let mut out = Vec::new();
        match &parsed.body {
            ifpdf_model::Body::Object(o) => refs(o, &mut out),
            ifpdf_model::Body::Stream(s) => {
                refs(&ifpdf_model::Object::Dict(s.dict.clone()), &mut out)
            }
        }
        for child in out {
            map.entry(child).or_default().insert(id);
        }
    }
    map
}

fn objects(doc: &Document) -> std::collections::BTreeMap<u32, String> {
    (1..doc.store().next_id().num)
        .filter_map(|n| {
            let parsed = doc.get(ifpdf_model::ObjId::new(n, 0)).ok()??;
            Some((
                n,
                match &parsed.body {
                    ifpdf_model::Body::Stream(s) => format!("{:?} {:?}", s.dict, &*s.data),
                    other => format!("{other:?}"),
                },
            ))
        })
        .collect()
}

/// Target codes by the render choice (`Fonts::pick_glyph`): a visible `.notdef` (GID 0, drawn) and
/// without drawing — the expectations (d) for `s158_check.py`.
fn slots(
    doc: &Document,
    ids: &std::collections::BTreeSet<ifpdf_model::ObjId>,
) -> std::collections::BTreeMap<u32, (Vec<u8>, Vec<u8>)> {
    use ifpdf_content::{Flow, Font, Interpreter, Paint, PaintKind, Sink};
    use std::sync::Arc;
    struct Collect(std::collections::BTreeMap<ifpdf_model::ObjId, Arc<Font>>);
    impl Sink for Collect {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Text { font, .. } = &paint.kind
                && let Some(id) = font.value.id()
            {
                self.0.entry(id).or_insert_with(|| Arc::clone(font));
            }
            Flow::Continue
        }
    }
    let mut out = std::collections::BTreeMap::new();
    let options = ifpdf_content::Options {
        annotations: true,
        ..ifpdf_content::Options::default()
    };
    let Ok(interpreter) = Interpreter::new(doc, options) else {
        return out;
    };
    let mut seen = Collect(std::collections::BTreeMap::new());
    for number in 1..=doc.page_count() {
        if let Some(Ok(page)) = doc.page(number) {
            let _ = interpreter.value.run(&page, &mut seen);
        }
    }
    let limits = ifpdf_font::Limits::default();
    let Ok(library) = ifpdf_freetype::Library::new(&limits.freetype) else {
        return out;
    };
    for (id, font) in &seen.0 {
        if !ids.contains(id) {
            continue;
        }
        let Ok(mut fonts) = ifpdf_font::Fonts::new(doc, &library, &limits) else {
            continue;
        };
        let (mut notdef, mut empty) = (Vec::new(), Vec::new());
        for code in 0..=255u8 {
            match fonts.pick_glyph(font, u32::from(code)) {
                Ok(p) if !p.draw => empty.push(code),
                Ok(p) if p.gid == 0 => notdef.push(code),
                _ => {}
            }
        }
        out.insert(id.num, (notdef, empty));
    }
    out
}

/// Decompressed stream `id` (the model's filters); `None` — not a stream or not decompressed.
fn stream_data(doc: &Document, id: ifpdf_model::ObjId) -> Option<Vec<u8>> {
    let parsed = doc.get(id).ok()??;
    let ifpdf_model::Body::Stream(s) = &parsed.body else {
        return None;
    };
    let mut out = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 30);
    doc.decode(s, 1 << 30, &mut work, |c| out.extend_from_slice(c))
        .ok()?;
    Some(out)
}

/// An sfnt word at offset `at` (big-endian).
fn be16(d: &[u8], at: usize) -> Option<usize> {
    d.get(at..at + 2)
        .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
}

/// The sfnt table `tag` (the OpenType table directory).
fn sfnt_table<'a>(font: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let be32 = |at: usize| {
        font.get(at..at + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let at = (0..be16(font, 4)?)
        .map(|i| 12 + 16 * i)
        .find(|at| font.get(*at..*at + 4) == Some(&tag[..]))?;
    let (offset, len) = (be32(at + 8)?, be32(at + 12)?);
    font.get(offset..offset.checked_add(len)?)
}

/// `advanceWidth` of glyph `gid` (`hmtx`, `hhea.numberOfHMetrics`) and `unitsPerEm` (`head`).
fn advance(font: &[u8], gid: usize) -> Option<(usize, usize)> {
    let upem = be16(sfnt_table(font, b"head")?, 18)?;
    let n = be16(sfnt_table(font, b"hhea")?, 34)?;
    let w = be16(sfnt_table(font, b"hmtx")?, 4 * gid.min(n.checked_sub(1)?))?;
    Some((w, upem))
}

/// The Type0 descendant of `id` (the first `/DescendantFonts`, indirect references resolved).
fn descendant(doc: &Document, id: ifpdf_model::ObjId) -> Option<ifpdf_model::Object> {
    let resolve = |o: &ifpdf_model::Object| match o {
        ifpdf_model::Object::Ref(r) => doc.value(*r).ok().flatten()?.object().cloned(),
        o => Some(o.clone()),
    };
    let font = doc.value(id).ok().flatten()?;
    let kids = resolve(font.dict()?.get(b"DescendantFonts")?)?;
    let ifpdf_model::Object::Array(kids) = kids else {
        return None;
    };
    resolve(kids.first()?)
}

/// The CID target of output `id` (Type0): the `CIDToGIDMap` and the program (`FontFile2` of the
/// descriptor) of the descendant; the descriptor — indirect or direct.
fn cid_parts(doc: &Document, id: ifpdf_model::ObjId) -> Option<(Vec<u8>, Vec<u8>)> {
    let child = descendant(doc, id)?;
    let child = child.as_dict()?;
    let map = stream_data(doc, child.get(b"CIDToGIDMap")?.as_ref_id()?)?;
    let fd = match child.get(b"FontDescriptor")? {
        ifpdf_model::Object::Ref(r) => doc.value(*r).ok()??.dict()?.clone(),
        o => o.as_dict()?.clone(),
    };
    let file = fd.get(b"FontFile2")?.as_ref_id()?;
    Some((map, stream_data(doc, file)?))
}

/// Shows of page `number`: the font dictionary number (0 — direct), the font and the glyphs in
/// order.
type Shows = Vec<(
    u32,
    std::sync::Arc<ifpdf_content::Font>,
    Vec<ifpdf_content::Glyph>,
)>;

fn shows(doc: &Document, number: usize) -> Shows {
    use ifpdf_content::{Flow, Interpreter, Paint, PaintKind, Sink};
    struct Collect(Shows);
    impl Sink for Collect {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Text { font, glyphs } = &paint.kind {
                let num = font.value.id().map_or(0, |id| id.num);
                self.0
                    .push((num, std::sync::Arc::clone(font), glyphs.to_vec()));
            }
            Flow::Continue
        }
    }
    let mut sink = Collect(Vec::new());
    if let Ok(interpreter) = Interpreter::new(doc, ifpdf_content::Options::default())
        && let Some(Ok(page)) = doc.page(number)
    {
        let _ = interpreter.value.run(&page, &mut sink);
    }
    sink.0
}

/// (a) for CID, the conditions (ii) and (iii) of the class 'subset autohinter without bytecode'
/// (coordinator ruling 2 of 2026-12-05) — as `glyphs_same` in `tests/embed_p2.rs`, over the shows
/// of the CID targets `targets` (Type0 numbers) on all pages. The CID glyph — by the first code of
/// the page (`Fonts::cid_code`, as in the render). The numbers: `[CIDs shown, output outline ≠
/// input outline (`Fonts::outline`), render width of output ≠ input (`Font::width`), `hmtx` of the
/// output glyph (by `CIDToGIDMap`) ≠ round(w·U), the input and output shows did not match (count,
/// font, codes), `hmtx` compared (CID glyph ≠ 0)]`.
fn cid_glyphs(
    input: &Document,
    output: &Document,
    targets: &std::collections::BTreeSet<u32>,
) -> [usize; 6] {
    let mut n = [0usize; 6];
    let limits = ifpdf_font::Limits::default();
    let Ok(library) = ifpdf_freetype::Library::new(&limits.freetype) else {
        n[4] += 1;
        return n;
    };
    let mut parts = std::collections::BTreeMap::new();
    let shape =
        |o: Option<ifpdf_font::Outline>| o.map(|o| (o.segments, o.points, o.bbox, o.matrix));
    for number in 1..=input.page_count() {
        let (a, b) = (shows(input, number), shows(output, number));
        let (Ok(mut fin), Ok(mut fout)) = (
            ifpdf_font::Fonts::new(input, &library, &limits),
            ifpdf_font::Fonts::new(output, &library, &limits),
        ) else {
            n[4] += 1;
            continue;
        };
        if a.len() != b.len() {
            n[4] += 1;
            continue;
        }
        for ((num, fi, gi), (num_out, fo, go)) in a.iter().zip(&b) {
            if !targets.contains(num) {
                continue;
            }
            if num != num_out || gi.len() != go.len() {
                n[4] += 1;
                continue;
            }
            let parts = parts
                .entry(*num)
                .or_insert_with(|| cid_parts(output, ifpdf_model::ObjId::new(*num, 0)));
            for (x, y) in gi.iter().zip(go) {
                let cid = x.code;
                if (cid, x.raw, x.len) != (y.code, y.raw, y.len) {
                    n[4] += 1;
                    continue;
                }
                n[0] += 1;
                let _ = fin.cid_code(fi, cid, x.raw, x.len);
                let _ = fout.cid_code(fo, cid, y.raw, y.len);
                let oi = fin.outline(fi, cid).map(shape);
                let oo = fout.outline(fo, cid).map(shape);
                n[1] += usize::from(!matches!((&oi, &oo), (Ok(i), Ok(o)) if i == o));
                let w = fi.width(cid);
                n[2] += usize::from(fo.width(cid) != w);
                let Some((map, program)) = parts else {
                    n[3] += 1;
                    continue;
                };
                let gid = be16(map, 2 * cid as usize).unwrap_or(0);
                if gid != 0 {
                    let same = match (w, advance(program, gid)) {
                        (Some(w), Some((adv, upem))) => adv as f64 == (w * upem as f64).round(),
                        _ => false,
                    };
                    n[3] += usize::from(!same);
                    n[5] += 1;
                }
            }
        }
    }
    n
}

fn stand(args: &[String]) -> Result<(), String> {
    use ifpdf_font::embed::{self, Embed, Unavailable};
    let [set, files @ ..] = args else {
        return Err("run <set> <file>…".into());
    };
    let out_dir = std::env::var_os("S158_OUT").map(std::path::PathBuf::from);
    let order = Embed::new(Vec::new(), Unavailable::Keep);
    for (i, path) in files.iter().enumerate() {
        let label = format!("{set}-{:02}", i + 1);
        let Ok(input) = open(path) else {
            println!("{label}: did not open");
            continue;
        };
        let start = std::time::Instant::now();
        let prepared = match embed::prepare(&input, &order, &embed::Limits::default()) {
            Ok(p) => p,
            Err(e) => {
                println!("{label}: {}", e.code);
                continue;
            }
        };
        let r = prepared.report().clone();
        let mut classes = std::collections::BTreeMap::<String, usize>::new();
        for e in &r.embedded {
            *classes.entry(format!("{:?}", e.class)).or_default() += 1;
        }
        for k in &r.kept {
            *classes.entry(k.reason.code().to_string()).or_default() += 1;
        }
        let symbolic = r.embedded.iter().filter(|e| e.symbolic).count();
        let mut doc = open(path)?;
        let report =
            embed::run(&mut doc, &order, &embed::Limits::default()).map_err(|e| e.to_string())?;
        let took = start.elapsed().as_millis();
        let options = ifpdf_model::SaveOptions {
            layout: ifpdf_model::Layout::Classic,
            ..ifpdf_model::SaveOptions::default()
        };
        let saved = doc
            .save(&options)
            .map_err(|e| e.to_string())?
            .bytes
            .to_vec();
        let before = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let output = Document::open(Bytes::from(saved.clone()), &Limits::default())
            .map_err(|e| e.to_string())?;
        // Census of the output: the target descriptor in place, a copy or new; `/Widths` rewritten.
        // Non-interference: the input objects, except the edited dictionaries and descriptors in
        // place.
        let key = |doc: &Document, id: ifpdf_model::ObjId, k: &[u8]| {
            doc.value(id)
                .ok()
                .flatten()
                .and_then(|v| v.dict().and_then(|d| d.get(k)).cloned())
        };
        // The descriptor holder (T13): for a simple font — the font itself; for Type0 — the
        // descendant (indirect — its number, direct — Type0) and the descendant's descriptor.
        let holder = |doc: &Document, id: ifpdf_model::ObjId| {
            let kids = match key(doc, id, b"DescendantFonts") {
                Some(ifpdf_model::Object::Ref(r)) => doc
                    .value(r)
                    .ok()
                    .flatten()
                    .and_then(|v| v.object().cloned()),
                other => other,
            };
            match kids {
                Some(ifpdf_model::Object::Array(kids)) => match kids.first() {
                    Some(ifpdf_model::Object::Ref(c)) => (
                        Some(*c),
                        key(doc, *c, b"FontDescriptor").and_then(|o| o.as_ref_id()),
                    ),
                    Some(ifpdf_model::Object::Dict(d)) => {
                        (None, d.get(b"FontDescriptor").and_then(|o| o.as_ref_id()))
                    }
                    _ => (None, None),
                },
                _ => (
                    None,
                    key(doc, id, b"FontDescriptor").and_then(|o| o.as_ref_id()),
                ),
            }
        };
        let mut edited = std::collections::BTreeSet::new();
        let mut shared = std::collections::BTreeSet::new();
        let (mut in_place, mut copies, mut fresh, mut rewidth) = (0, 0, 0, 0);
        for e in &report.embedded {
            edited.insert(e.font.num);
            let (c_in, fd_in) = holder(&input, e.font);
            let (c_out, fd_out) = holder(&output, e.font);
            // A descendant in place — the same number (edited); a copy — another number, the input
            // is not touched.
            if let Some(c) = c_in
                && c_in == c_out
            {
                edited.insert(c.num);
            }
            match fd_in {
                Some(d) if Some(d) == fd_out => {
                    in_place += 1;
                    edited.insert(d.num);
                    shared.insert(d);
                }
                Some(_) => copies += 1,
                None => fresh += 1,
            }
            let w_in = key(&input, e.font, b"Widths");
            if w_in.is_some()
                && format!("{w_in:?}") != format!("{:?}", key(&output, e.font, b"Widths"))
            {
                rewidth += 1;
            }
        }
        // A descriptor in place (T7): all input objects that reference it are embedded targets, and
        // they have one program — the descriptor's `FontFile2` (without `FontFile`, `FontFile3`).
        let mut bad_shared = 0;
        if !shared.is_empty() {
            let parents = referrers(&input);
            for d in &shared {
                let file = key(&output, *d, b"FontFile2").and_then(|o| o.as_ref_id());
                let single = file.is_some()
                    && key(&output, *d, b"FontFile").is_none()
                    && key(&output, *d, b"FontFile3").is_none();
                let owners = parents.get(d).cloned().unwrap_or_default();
                let ok = single
                    && !owners.is_empty()
                    && owners.iter().all(|q| {
                        report.embedded.iter().any(|e| {
                            let (c_out, fd_out) = holder(&output, e.font);
                            c_out.unwrap_or(e.font) == *q && e.program == file && fd_out == Some(*d)
                        })
                    });
                bad_shared += usize::from(!ok);
            }
        }
        let after = objects(&output);
        // Service entries that disappeared in the output are a matter of writing
        // (`Layout::Classic`), not of embedding: object and reference streams, the linearization
        // dictionary and the hint stream.
        let objs = objects(&input);
        let linearized = objs.keys().any(|n| service(&input, *n) == Some(1));
        let (mut changed, mut dropped) = (0, 0);
        for (n, b) in &objs {
            if edited.contains(n) || after.get(n) == Some(b) {
                continue;
            }
            match service(&input, *n) {
                Some(0 | 1) if !after.contains_key(n) => dropped += 1,
                Some(2) if linearized && !after.contains_key(n) => dropped += 1,
                _ => changed += 1,
            }
        }
        let (mut pages, mut differ, mut far) = (0, 0, 0);
        let mut differ_pages = Vec::new();
        // `S158_NO_RENDER` — without (a) (a repeat of the census and non-interference).
        let render = std::env::var_os("S158_NO_RENDER").is_none();
        if render && !report.embedded.is_empty() {
            for number in 1..=input.page_count() {
                pages += 1;
                match differing(&input, &output, number, 150) {
                    Ok((n, f, _)) => {
                        differ += usize::from(n > 0);
                        far += usize::from(f > 0);
                        if n > 0 {
                            differ_pages.push(number);
                        }
                    }
                    Err(e) => println!("{label}: page {number}: {e}"),
                }
            }
        }
        // (a) for CID — the conditions of the class 'subset autohinter without bytecode'
        // (coordinator ruling 2 of 2026-12-05): (ii) and (iii) — `cid_glyphs`; (i) a check of the
        // cause — the same input with the lever `Limits::whole_cid` (the whole substitution file in
        // the output), the pages with differing pixels above: there must be 0 differing.
        let targets: std::collections::BTreeSet<u32> = report
            .embedded
            .iter()
            .filter(|e| e.class == embed::Class::Cjk)
            .map(|e| e.font.num)
            .collect();
        let cid_line = if targets.is_empty() {
            String::new()
        } else {
            let [shown, outline, width, hmtx, mismatch, sized] =
                cid_glyphs(&input, &output, &targets);
            let mut control = (0, 0);
            if render && !differ_pages.is_empty() {
                let whole = embed::Limits {
                    whole_cid: true,
                    ..embed::Limits::default()
                };
                let mut wdoc = open(path)?;
                embed::run(&mut wdoc, &order, &whole).map_err(|e| e.to_string())?;
                let wbytes = wdoc.save(&options).map_err(|e| e.to_string())?.bytes;
                let wout = Document::open(Bytes::from(wbytes.to_vec()), &Limits::default())
                    .map_err(|e| e.to_string())?;
                for &number in &differ_pages {
                    control.0 += 1;
                    match differing(&input, &wout, number, 150) {
                        Ok((n, _, _)) => control.1 += usize::from(n > 0),
                        Err(e) => {
                            control.1 += 1;
                            println!("{label}: control, page {number}: {e}");
                        }
                    }
                }
            }
            format!(
                " | (a) CID: shown CIDs {shown}, outline ≠ {outline}, width ≠ {width}, \
                 hmtx ≠ {hmtx} of {sized}, shows did not match {mismatch}; (i) 'whole file': \
                 pages {}, with differing {}",
                control.0, control.1
            )
        };
        println!(
            "{label}: {classes:?} symbolic {symbolic} notdef {} empty {} acroform {} unreachable {} programs {} | descriptors in place {in_place}, copies {copies}, new {fresh}, in place with an error {bad_shared}, /Widths rewritten {rewidth} | bytes {before} → {} | {took} ms | (a) 150 ppi: pages {pages}, differing {differ}, with distant {far} | foreign objects changed {changed}, service objects dropped {dropped}{cid_line}",
            r.notdef.len(),
            r.empty.len(),
            r.acroform.len(),
            r.unreachable,
            r.programs,
            saved.len(),
        );
        if let Some(dir) = &out_dir
            && !report.embedded.is_empty()
        {
            let _ = std::fs::write(
                dir.join(format!("{label}.in.pdf")),
                std::fs::read(path).unwrap_or_default(),
            );
            let _ = std::fs::write(dir.join(format!("{label}.out.pdf")), &saved);
            // A line per target: number, the codes of the visible `.notdef`, the codes without
            // drawing, the used codes with `.notdef` (exceptions (e)).
            // CID targets (P2) — in `<label>.cid`: the Type0 number, the CIDs without a
            // substitution glyph (an empty glyph, `Report.empty_cids`; `-` — none); the source (d)
            // — the substitution file next to it.
            let cid: Vec<ifpdf_model::ObjId> = report
                .embedded
                .iter()
                .filter(|e| e.class == embed::Class::Cjk)
                .map(|e| e.font)
                .collect();
            if !cid.is_empty() {
                let lines: Vec<String> = cid
                    .iter()
                    .map(|id| {
                        let empty = report
                            .empty_cids
                            .iter()
                            .find(|(f, _)| f == id)
                            .map(|(_, c)| {
                                c.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
                            })
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "-".into());
                        format!("{} {empty}", id.num)
                    })
                    .collect();
                let _ = std::fs::write(dir.join(format!("{label}.cid")), lines.join("\n") + "\n");
                if let Ok(ttf) = ifpdf_font::cjk::bytes() {
                    let _ = std::fs::write(dir.join(ifpdf_font::cjk::FILE), &*ttf);
                }
            }
            let ids = report
                .embedded
                .iter()
                .filter(|e| e.class != embed::Class::Cjk)
                .map(|e| e.font)
                .collect();
            let codes = |v: &[u8]| {
                let list: Vec<String> = v.iter().map(u8::to_string).collect();
                if list.is_empty() {
                    "-".to_string()
                } else {
                    list.join(",")
                }
            };
            let lines: Vec<String> = slots(&input, &ids)
                .into_iter()
                .map(|(num, (notdef, empty))| {
                    let used = report
                        .notdef
                        .iter()
                        .find(|(id, _)| id.num == num)
                        .map_or(&[][..], |(_, c)| c.as_slice());
                    format!("{num} {} {} {}", codes(&notdef), codes(&empty), codes(used))
                })
                .collect();
            let _ = std::fs::write(dir.join(format!("{label}.fonts")), lines.join("\n") + "\n");
        }
    }
    Ok(())
}

/// Census of CID fonts (P2, step 0): per non-embedded Type0 met by the interpreter pass — CMap,
/// `Ordering`, `/W`, `/W2`, vertical, substitution, CID, string codes, rounds (the largest number
/// of different first CID codes on pages), `ToUnicode`.
fn census_cid(args: &[String]) -> Result<(), String> {
    use ifpdf_content::{Flow, Font, Interpreter, Paint, PaintKind, Sink};
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;
    type Raws = BTreeMap<u32, BTreeSet<(u64, u8)>>;
    #[derive(Default)]
    struct Collect {
        fonts: BTreeMap<ifpdf_model::ObjId, (Arc<Font>, Raws, Raws)>,
        page: BTreeSet<(usize, u32)>,
    }
    impl Sink for Collect {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Text { font, glyphs } = &paint.kind
                && !font.single_byte()
                && !font.embedded
                && let Some(id) = font.value.id()
            {
                let key = Arc::as_ptr(font) as *const () as usize;
                let e = self
                    .fonts
                    .entry(id)
                    .or_insert_with(|| (Arc::clone(font), BTreeMap::new(), BTreeMap::new()));
                for g in glyphs.iter() {
                    if self.page.insert((key, g.code)) {
                        e.1.entry(g.code).or_default().insert((g.raw, g.len));
                    }
                    e.2.entry(g.code).or_default().insert((g.raw, g.len));
                }
            }
            Flow::Continue
        }
    }
    let [set, files @ ..] = args else {
        return Err("embed_stand cid <set> <file>…".into());
    };
    for (n, path) in files.iter().enumerate() {
        let label = format!("{set}-{}", n + 1);
        let doc = match open(path) {
            Ok(d) => d,
            Err(e) => {
                println!("{label} did not open: {e}");
                continue;
            }
        };
        let options = ifpdf_content::Options {
            annotations: true,
            ..ifpdf_content::Options::default()
        };
        let interpreter = Interpreter::new(&doc, options).map_err(|e| e.to_string())?;
        let mut seen = Collect::default();
        for number in 1..=doc.page_count() {
            if let Some(Ok(page)) = doc.page(number) {
                seen.page.clear();
                let _ = interpreter.value.run(&page, &mut seen);
            }
        }
        for (id, (font, firsts, raws)) in &seen.fonts {
            let dict = font.value.dict();
            let get = |k: &[u8]| dict.and_then(|d| d.get(k)).cloned();
            let resolve = |o: Option<ifpdf_model::Object>| match o {
                Some(ifpdf_model::Object::Ref(r)) => {
                    doc.get(r).ok().flatten().map(|p| match &p.body {
                        ifpdf_model::Body::Object(o) => o.clone(),
                        ifpdf_model::Body::Stream(st) => ifpdf_model::Object::Dict(st.dict.clone()),
                    })
                }
                o => o,
            };
            let cmap = match get(b"Encoding") {
                Some(ifpdf_model::Object::Name(n)) => {
                    String::from_utf8_lossy(n.as_bytes()).into_owned()
                }
                Some(_) => "поток".into(),
                None => "нет".into(),
            };
            let child = match resolve(get(b"DescendantFonts")) {
                Some(ifpdf_model::Object::Array(a)) => resolve(a.first().cloned()),
                _ => None,
            };
            let child = child.as_ref().and_then(ifpdf_model::Object::as_dict);
            let has = |k: &[u8]| {
                if child.is_some_and(|c| c.contains_key(k)) {
                    "да"
                } else {
                    "нет"
                }
            };
            let ordering = child
                .and_then(|c| resolve(c.get(b"CIDSystemInfo").cloned()))
                .and_then(|i| i.as_dict().and_then(|d| d.get(b"Ordering").cloned()))
                .map(|o| match o {
                    ifpdf_model::Object::Str(s) => String::from_utf8_lossy(&s).into_owned(),
                    _ => "?".into(),
                })
                .unwrap_or_else(|| "нет".into());
            let rounds = firsts.values().map(BTreeSet::len).max().unwrap_or(0);
            let codes: usize = raws.values().map(BTreeSet::len).sum();
            let lens: BTreeSet<u8> = raws.values().flatten().map(|r| r.1).collect();
            println!(
                "{label} font {} cmap={cmap} ordering={ordering} W={} W2={} DW={} vertical={} substitution={:?} CID={} codes={codes} lengths={lens:?} rounds={rounds} ToUnicode={}",
                id.num,
                has(b"W"),
                has(b"W2"),
                has(b"DW"),
                if font.vertical() { "yes" } else { "нет" },
                font.substitute,
                firsts.len(),
                if dict.is_some_and(|d| d.contains_key(b"ToUnicode")) {
                    "yes"
                } else {
                    "нет"
                },
            );
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("compare") => compare(args.get(1..).unwrap_or_default()),
        Some("run") => stand(args.get(1..).unwrap_or_default()),
        Some("gs") => gs(args.get(1..).unwrap_or_default()),
        Some("cid") => census_cid(args.get(1..).unwrap_or_default()),
        _ => Err("embed_stand compare …".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
