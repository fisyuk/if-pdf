//! The S1-27 scenes outside git (brief S1-27, step 5; A4–A10) and the check by independent readers
//! (A8). Ghostscript, poppler and CoreGraphics (`sips`) are only external programs, one process
//! each.
//!
//! `cargo run -p ifpdf-draw --example scenes -- write <folder>` — the PDFs of the scenes and the
//! list `list.tsv` for the stand `render_stand` (comparing the plates with `tiffsep`):
//!
//! ```text
//! cargo run --release -p ifpdf-render --example render_stand -- run --list <folder>/list.tsv \
//!   --device tiffsep --dpi 72 --side pdfe --jobs 1 \
//!   --profiles crates/ifpdf-color/profiles/gsref.txt \
//!   --cache <folder>/gsref --inputs <folder>/gsref-inputs --out <folder>/report
//! ```
//!
//! `cargo run --release -p ifpdf-draw --example scenes -- bombs 1` — the limits and time of the
//! part (A12), under `/usr/bin/time -l` — the peak memory.
//!
//! `cargo run -p ifpdf-draw --example scenes -- check <folder>` — A8 on every scene: the gs class
//! `nullpage` (`gs_classes` S1-25), `pdfinfo`, `pdffonts`, `pdfimages -list` with an empty stderr,
//! `sips` — code 0, a PNG and an empty stderr; `pdfinfo -box` — into the report.

#[path = "../tests/common/scenes.rs"]
mod scenes;

#[path = "../tests/common/sfnt.rs"]
mod sfnt;

#[path = "../../ifpdf-cos/examples/common/gs_classes.rs"]
mod gs_classes;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const GS: &str = "/opt/homebrew/bin/gs";
const POPPLER: &str = "/opt/homebrew/bin";

fn all() -> Vec<scenes::Scene> {
    vec![
        scenes::part1(),
        scenes::part2(),
        scenes::part3(),
        scenes::part3_restricted(),
        scenes::part4(),
    ]
}

/// The `/Info` of a scene for comparison with `pdfinfo` (A3).
fn info_of(name: &str) -> Option<ifpdf_draw::Info> {
    (name == "s127_part2").then(scenes::part2_info)
}

/// `pdfinfo`: the given text values of `/Info` are visible as they are.
fn info_match(info: &ifpdf_draw::Info, text: &str) -> bool {
    let mut ok = true;
    for (label, value) in [
        ("Title", &info.title),
        ("Subject", &info.subject),
        ("Keywords", &info.keywords),
        ("Author", &info.author),
        ("Creator", &info.creator),
        ("Producer", &info.producer),
    ] {
        let Some(value) = value else { continue };
        let got = text
            .lines()
            .find(|line| line.starts_with(&format!("{label}:")))
            .map(|line| line[label.len() + 1..].trim().to_string());
        if got.as_deref() != Some(value.as_str()) {
            println!("  pdfinfo {label}: {got:?}, given {value:?}");
            ok = false;
        }
    }
    ok
}

/// The XMP packet of the scene (the `/Metadata` stream of the catalog), if any.
fn xmp_of(doc: &ifpdf_model::Document) -> Option<Vec<u8>> {
    let id = doc.catalog().get(b"Metadata")?.as_ref_id()?;
    let parsed = doc.get(id).ok()??;
    let ifpdf_model::Body::Stream(stream) = &parsed.body else {
        return None;
    };
    let mut out = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(usize::MAX);
    doc.decode(stream, usize::MAX, &mut work, |chunk| {
        out.extend_from_slice(chunk)
    })
    .ok()?;
    Some(out)
}

fn write(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut list = String::from("# сцены S1-27: путь, метка, страницы\n");
    for scene in all() {
        let path = dir.join(format!("{}.pdf", scene.name));
        std::fs::write(&path, scene.bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        let pages = scene.pages.len();
        list.push_str(&format!("{}.pdf\t{}\t1-{pages}\n", scene.name, scene.name));
        println!("{}: {} pages", path.display(), pages);
    }
    let path = dir.join("list.tsv");
    std::fs::write(&path, list).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(())
}

/// The exit code and stderr of the program.
fn run(program: &str, args: &[&str]) -> Result<(i32, String, String), String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    Ok((
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

fn check(dir: &Path) -> Result<bool, String> {
    let mut clean = true;
    for scene in all() {
        let path: PathBuf = dir.join(format!("{}.pdf", scene.name));
        let file = path.to_string_lossy().into_owned();
        let (class, reasons) = gs_classes::ghostscript(GS, &file);
        let gs_ok = class == "чисто";
        println!("{}: gs nullpage — {class} {reasons:?}", scene.name);
        clean &= gs_ok;
        for (tool, args) in [
            ("pdfinfo", vec![file.as_str()]),
            ("pdffonts", vec![file.as_str()]),
            ("pdfimages", vec!["-list", file.as_str()]),
        ] {
            let program = format!("{POPPLER}/{tool}");
            let (code, _, stderr) = run(&program, &args)?;
            let ok = code == 0 && stderr.trim().is_empty();
            println!(
                "{}: {tool} — code {code}, stderr {:?}",
                scene.name,
                stderr.trim()
            );
            clean &= ok;
        }
        let (_, boxes, _) = run(
            &format!("{POPPLER}/pdfinfo"),
            &["-box", "-f", "1", "-l", "100000", file.as_str()],
        )?;
        let ok = boxes_match(&scene.doc, &boxes);
        println!("{}: pdfinfo -box = model — {ok}", scene.name);
        clean &= ok;
        if let Some(info) = info_of(scene.name) {
            let (_, text, _) = run(&format!("{POPPLER}/pdfinfo"), &[file.as_str()])?;
            let ok = info_match(&info, &text);
            println!("{}: pdfinfo /Info = as given — {ok}", scene.name);
            clean &= ok;
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let doc = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .map_err(|e| e.to_string())?;
        if let Some(packet) = xmp_of(&doc) {
            let xml = dir.join(format!("{}.xmp", scene.name));
            std::fs::write(&xml, packet).map_err(|e| format!("{}: {e}", xml.display()))?;
            let xml_name = xml.to_string_lossy().into_owned();
            let (code, _, stderr) = run("/usr/bin/xmllint", &["--noout", xml_name.as_str()])?;
            let ok = code == 0 && stderr.trim().is_empty();
            println!(
                "{}: xmllint --noout — code {code}, stderr {:?}",
                scene.name,
                stderr.trim()
            );
            clean &= ok;
            let _ = std::fs::remove_file(&xml);
        }
        let png = dir.join(format!("{}.sips.png", scene.name));
        let png_name = png.to_string_lossy().into_owned();
        let (code, _, stderr) = run(
            "/usr/bin/sips",
            &[
                "-s",
                "format",
                "png",
                file.as_str(),
                "--out",
                png_name.as_str(),
            ],
        )?;
        let made = std::fs::metadata(&png).is_ok_and(|m| m.len() > 0);
        let ok = code == 0 && made && stderr.trim().is_empty();
        println!(
            "{}: sips — code {code}, PNG {made}, stderr {:?}",
            scene.name,
            stderr.trim()
        );
        clean &= ok;
        let _ = std::fs::remove_file(&png);
        clean &= text_checks(dir, scene.name, &file)?;
    }
    Ok(clean)
}

/// A7, A10: `pdftotext` — the caption; `pdffonts` — the embedded subsets (or empty for a font with
/// a ban); `sips` draws the caption (the font reader is not FreeType).
fn text_checks(dir: &Path, name: &str, file: &str) -> Result<bool, String> {
    let mut ok = true;
    let (_, fonts, _) = run(&format!("{POPPLER}/pdffonts"), &[file])?;
    let rows: Vec<&str> = fonts
        .lines()
        .skip_while(|line| !line.starts_with("---"))
        .skip(1)
        .collect();
    match name {
        "s127_part3" | "s127_part4" => {
            let (code, text, stderr) = run(
                &format!("{POPPLER}/pdftotext"),
                &["-enc", "UTF-8", "-f", "1", "-l", "1", file, "-"],
            )?;
            let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let want = scenes::CAPTION
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let good = code == 0 && stderr.trim().is_empty() && joined == want;
            println!("{name}: pdftotext page 1 — {joined:?}, matched {good}");
            ok &= good;
            let (_, all_text, _) = run(
                &format!("{POPPLER}/pdftotext"),
                &["-enc", "UTF-8", "-f", "3", "-l", "3", file, "-"],
            )?;
            let all_text = all_text.split_whitespace().collect::<Vec<_>>().join(" ");
            println!("{name}: pdftotext page 3 — {all_text:?}");
            for row in &rows {
                let fields: Vec<&str> = row.split_whitespace().collect();
                let tagged = fields.first().is_some_and(|font| {
                    font.len() > 7
                        && font.as_bytes()[..6].iter().all(u8::is_ascii_uppercase)
                        && font.as_bytes()[6] == b'+'
                });
                let kind = row.contains("CID TrueType") || row.contains("CID Type 0C");
                let flags = row.contains("yes yes yes");
                println!("{name}: pdffonts — {row}");
                ok &= tagged && kind && flags;
            }
            ok &= rows.len() == if name == "s127_part3" { 3 } else { 1 };
            let bmp = dir.join(format!("{name}.sips.bmp"));
            let bmp_name = bmp.to_string_lossy().into_owned();
            let (code, _, stderr) = run(
                "/usr/bin/sips",
                &["-s", "format", "bmp", file, "--out", bmp_name.as_str()],
            )?;
            let inked = std::fs::read(&bmp)
                .ok()
                .and_then(|data| caption_ink(&data))
                .unwrap_or(0);
            let good = code == 0 && stderr.trim().is_empty() && inked > 100;
            println!("{name}: sips — painted in the caption row {inked}");
            ok &= good;
            let _ = std::fs::remove_file(&bmp);
        }
        "s127_part3_outlines" => {
            println!("{name}: pdffonts — font rows {}", rows.len());
            ok &= rows.is_empty();
        }
        _ => {}
    }
    if name == "s127_part4" {
        ok &= image_list(name, file)?;
    }
    Ok(ok)
}

/// A6, A10: `pdfimages -list` of scene 4 — type, colour, components, bit depth and compression by
/// pages: the sheet — JPEG CMYK, PNG grey and its `smask`; p. 3 — a stencil mask and raw CMYK.
fn image_list(name: &str, file: &str) -> Result<bool, String> {
    let (code, list, stderr) = run(&format!("{POPPLER}/pdfimages"), &["-list", file])?;
    let rows: Vec<Vec<String>> = list
        .lines()
        .skip_while(|line| !line.starts_with("---"))
        .skip(1)
        .map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            // page num type width height color comp bpc enc …
            [0usize, 2, 5, 6, 7, 8]
                .iter()
                .map(|at| fields.get(*at).map_or(String::new(), |f| f.to_string()))
                .collect()
        })
        .collect();
    fn sheet(page: &'static str) -> Vec<Vec<&'static str>> {
        vec![
            vec![page, "image", "cmyk", "4", "8", "jpeg"],
            vec![page, "image", "gray", "1", "8", "image"],
            vec![page, "smask", "gray", "1", "8", "image"],
        ]
    }
    let mut want: Vec<Vec<&str>> = sheet("1");
    want.extend(sheet("2"));
    want.push(vec!["3", "stencil", "-", "1", "1", "image"]);
    want.push(vec!["3", "image", "cmyk", "4", "8", "image"]);
    for row in &rows {
        println!("{name}: pdfimages — {}", row.join(" "));
    }
    let good = code == 0 && stderr.trim().is_empty() && rows == want;
    println!("{name}: pdfimages -list = expected — {good}");
    Ok(good)
}

/// The `sips` BMP (32 bits, BITFIELDS BGRA, top to bottom with a negative height): the painted
/// (opaque and dark) pixels in the caption strip of scene 3 — y 290…324 units from the bottom of
/// the sheet.
fn caption_ink(data: &[u8]) -> Option<usize> {
    let word = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let offset = word(10)? as usize;
    let width = word(18)? as i32;
    let height = word(22)? as i32;
    if u16::from_le_bytes(data.get(28..30)?.try_into().ok()?) != 32 || height >= 0 {
        return None;
    }
    let (width, height) = (width as usize, (-height) as usize);
    let [_, sheet] = scenes::SHEET;
    let scale = height as f64 / f64::from(sheet);
    let top = ((f64::from(sheet) - 324.0) * scale) as usize;
    let bottom = ((f64::from(sheet) - 290.0) * scale) as usize;
    let mut count = 0;
    for y in top..bottom.min(height) {
        for x in 0..width {
            let at = offset + (y * width + x) * 4;
            let pixel = data.get(at..at + 4)?;
            if pixel[3] > 128 && pixel[0] < 128 && pixel[1] < 128 && pixel[2] < 128 {
                count += 1;
            }
        }
    }
    Some(count)
}

/// `pdfinfo -box`: the boxes and rotation of each page equal the effective ones by its own model.
fn boxes_match(doc: &ifpdf_model::Document, text: &str) -> bool {
    use ifpdf_model::BoxKind;
    let mut ok = true;
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            return false;
        };
        for (kind, label) in [
            (BoxKind::Media, "MediaBox"),
            (BoxKind::Crop, "CropBox"),
            (BoxKind::Bleed, "BleedBox"),
            (BoxKind::Trim, "TrimBox"),
            (BoxKind::Art, "ArtBox"),
        ] {
            let Ok(read) = page.effective(kind) else {
                return false;
            };
            let r = read.value;
            let want = format!("{:.2} {:.2} {:.2} {:.2}", r.left, r.bottom, r.right, r.top);
            let prefix = format!("Page {number:>4} {label}:");
            let got = text
                .lines()
                .find(|line| line.starts_with(&prefix))
                .map(|line| {
                    line[prefix.len()..]
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                });
            if got.as_deref() != Some(want.as_str()) {
                println!("  page {number} {label}: pdfinfo {got:?}, model {want}");
                ok = false;
            }
        }
        let prefix = format!("Page {number:>4} rot:");
        let rot = text
            .lines()
            .find(|line| line.starts_with(&prefix))
            .map(|line| line[prefix.len()..].trim().to_string());
        if rot.as_deref() != Some(page.rotate().to_string().as_str()) {
            println!(
                "  page {number} rot: pdfinfo {rot:?}, model {}",
                page.rotate()
            );
            ok = false;
        }
    }
    ok
}

/// A12 part 1: the time of placing a form XObject, pages and the first commit into an existing
/// document (reading colourants, R8).
fn bombs_part1() -> Result<bool, String> {
    use ifpdf_draw::{
        Affine, Alternate, Draw, DrawLimits, FillRule, FormSpec, Ink, NewPage, Paint,
        Path as DrawPath, Rect,
    };
    use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
    use std::time::Instant;
    let fail = |e: ifpdf_draw::Error| e.to_string();
    let v14 = ifpdf_model::Version { major: 1, minor: 4 };
    let page = || NewPage::new(Rect::new(0.0, 0.0, 200.0, 100.0));
    let mut ok = true;
    // A form XObject × 10⁵ placements on one page: commit and write.
    let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
    let mut draw = Draw::new(DrawLimits::default());
    let mut canvas = draw.canvas();
    canvas
        .fill(
            &DrawPath::from_rect(0.0, 0.0, 1.0, 1.0),
            FillRule::NonZero,
            &Paint::Gray(0.0),
        )
        .map_err(fail)?;
    let drawing = canvas.finish();
    let form = draw
        .form(
            &mut doc,
            drawing,
            &FormSpec::new(Rect::new(0.0, 0.0, 1.0, 1.0)),
        )
        .map_err(fail)?
        .value;
    let started = Instant::now();
    let mut canvas = draw.canvas();
    for i in 0..100_000u32 {
        canvas
            .place(
                form,
                Affine::translate(f64::from(i % 200), f64::from(i / 1000)),
            )
            .map_err(fail)?;
    }
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).map_err(fail)?;
    let placed = started.elapsed();
    let saved = doc
        .save(&SaveOptions::default())
        .map_err(|e| e.to_string())?;
    let total = started.elapsed();
    println!(
        "form × 10⁵: canvas and commit {placed:?}, with the write {total:?}, file {} bytes",
        saved.bytes.len()
    );
    ok &= total.as_secs_f64() < 2.0;
    // 10,000 pages with one pages() and one by one with page().
    let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
    let mut draw = Draw::new(DrawLimits::default());
    let list: Vec<_> = (0..10_000)
        .map(|_| (page(), draw.canvas().finish()))
        .collect();
    let started = Instant::now();
    draw.pages(&mut doc, list).map_err(fail)?;
    let batch = started.elapsed();
    println!("pages() 10 000: {batch:?}");
    ok &= batch.as_secs_f64() < 2.0;
    let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
    let mut draw = Draw::new(DrawLimits::default());
    let started = Instant::now();
    for _ in 0..10_000 {
        let drawing = draw.canvas().finish();
        draw.page(&mut doc, &page(), drawing).map_err(fail)?;
    }
    println!("page() × 10 000 one at a time: {:?}", started.elapsed());
    // The first commit into an existing document of 10,000 pages with a spot colourant on each.
    let mut source = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
    let mut writer = Draw::new(DrawLimits::default());
    let cut = Ink::Spot {
        name: "CutContour".into(),
        alternate: Alternate::Cmyk([0.0, 1.0, 0.0, 0.0]),
    };
    let ink = writer.ink(cut.clone()).map_err(fail)?;
    let list: Vec<_> = (0..10_000)
        .map(|i| {
            let mut canvas = writer.canvas();
            let _ = canvas.fill(
                &DrawPath::from_rect(0.0, 0.0, 10.0, 10.0),
                FillRule::NonZero,
                &Paint::Ink(ink, f64::from(i % 10) / 10.0),
            );
            (page(), canvas.finish())
        })
        .collect();
    writer.pages(&mut source, list).map_err(fail)?;
    let bytes = source
        .save(&SaveOptions::default())
        .map_err(|e| e.to_string())?
        .bytes;
    let mut doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default())
        .map_err(|e| e.to_string())?;
    let mut draw = Draw::new(DrawLimits::default());
    let ink = draw.ink(cut).map_err(fail)?;
    let mut canvas = draw.canvas();
    canvas
        .fill(
            &DrawPath::from_rect(0.0, 0.0, 1.0, 1.0),
            FillRule::NonZero,
            &Paint::Ink(ink, 1.0),
        )
        .map_err(fail)?;
    let drawing = canvas.finish();
    let started = Instant::now();
    let realized = draw.realize(&mut doc, drawing).map_err(fail)?;
    let spent = started.elapsed();
    let reused = realized
        .value
        .resources
        .get(b"ColorSpace")
        .and_then(ifpdf_model::Object::as_dict)
        .and_then(|spaces| spaces.get(b"Cs1"))
        .and_then(ifpdf_model::Object::as_ref_id);
    let theirs = doc.page(10_000).and_then(Result::ok).and_then(|page| {
        page.resources()
            .lookup(ifpdf_model::Category::ColorSpace, b"Cs1")
            .ok()
            .and_then(|read| read.value)
            .and_then(|value| value.id())
    });
    println!(
        "first commit into a document of 10 000 pages (reading colourants): {spent:?}, warnings {}, own colourant = their object: {}",
        realized.warnings.len(),
        reused.is_some() && reused == theirs
    );
    ok &= reused.is_some() && reused == theirs;
    Ok(ok)
}

/// A12 part 2: 10,000 layers one by one (each a commit with a catalog edit) and the `layers` limit;
/// 10,000 different ExtGState in one drawing; the `/Info` and XMP of a document of 10,000 pages.
fn bombs_part2() -> Result<bool, String> {
    use ifpdf_draw::{Draw, DrawLimits, FillRule, GState, Info, Layer, NewPage, Paint, Path, Rect};
    use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
    use std::time::Instant;
    let fail = |e: ifpdf_draw::Error| e.to_string();
    let v14 = ifpdf_model::Version { major: 1, minor: 4 };
    let page = || NewPage::new(Rect::new(0.0, 0.0, 200.0, 100.0));
    let mut ok = true;
    let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
    let mut draw = Draw::new(DrawLimits::default());
    let drawing = draw.canvas().finish();
    draw.page(&mut doc, &page(), drawing).map_err(fail)?;
    let started = Instant::now();
    for i in 0..10_000 {
        draw.layer(&mut doc, &Layer::new(format!("L{i}")))
            .map_err(fail)?;
    }
    let spent = started.elapsed();
    let refused = draw
        .layer(&mut doc, &Layer::new("L10000"))
        .err()
        .map(|e| e.code);
    println!("layers 10 000 one by one: {spent:?}; the 10 001st — {refused:?}");
    ok &= refused == Some("draw.layers");
    let saved = doc
        .save(&SaveOptions::default())
        .map_err(|e| e.to_string())?;
    println!("  file {} bytes", saved.bytes.len());
    let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
    let mut draw = Draw::new(DrawLimits::default());
    let started = Instant::now();
    let mut canvas = draw.canvas();
    for i in 0..10_000u32 {
        let gs = GState {
            fill_alpha: Some(f64::from(i) / 10_000.0),
            ..GState::default()
        };
        canvas
            .with_state(&gs, |c| {
                c.fill(
                    &Path::from_rect(0.0, 0.0, 1.0, 1.0),
                    FillRule::NonZero,
                    &Paint::Gray(0.0),
                )
            })
            .map_err(fail)?;
    }
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).map_err(fail)?;
    println!(
        "ExtGState 10 000 different in one drawing: {:?}",
        started.elapsed()
    );
    let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
    let mut draw = Draw::new(DrawLimits::default());
    let list: Vec<_> = (0..10_000)
        .map(|_| (page(), draw.canvas().finish()))
        .collect();
    draw.pages(&mut doc, list).map_err(fail)?;
    let bytes = doc
        .save(&SaveOptions::default())
        .map_err(|e| e.to_string())?
        .bytes;
    let mut doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default())
        .map_err(|e| e.to_string())?;
    let mut draw = Draw::new(DrawLimits::default());
    let info = Info {
        title: Some("T".into()),
        ..Info::default()
    };
    let started = Instant::now();
    draw.set_info(&mut doc, &info).map_err(fail)?;
    draw.set_xmp(&mut doc, &info).map_err(fail)?;
    println!(
        "/Info and XMP of a document of 10 000 pages: {:?}",
        started.elapsed()
    );
    Ok(ok)
}

/// A12 part 3: a 70 MB font, `dots.ttf` to curves, 200 truncations of the fixture fonts, composites
/// beyond `composite_depth` and 10⁵ component references, text of 2²⁰ and 2²⁰ + 1 characters; A13
/// (fonts): a Liberation Sans subset of 100 glyphs, 1,000 commits with a growing glyph set.
fn bombs_part3() -> Result<bool, String> {
    use ifpdf_draw::{Affine, Draw, DrawLimits, NewPage, Paint, Rect, Render, Text};
    use ifpdf_model::{Document, Limits};
    use std::sync::Arc;
    use std::time::Instant;
    let fail = |e: ifpdf_draw::Error| e.to_string();
    let v14 = ifpdf_model::Version { major: 1, minor: 4 };
    let page = || NewPage::new(Rect::new(0.0, 0.0, 200.0, 100.0));
    fn line(font: ifpdf_draw::FontId, chars: &str) -> Text<'_> {
        Text {
            font,
            size: 12.0,
            origin: (10.0, 10.0),
            matrix: Affine::IDENTITY,
            chars,
            char_spacing: 0.0,
            render: Render::Fill,
            fill: Some(Paint::Gray(0.0)),
            stroke: None,
        }
    }
    let mut ok = true;
    // A 70 MB font: `Limit` before parsing.
    let mut big = scenes::font_file("pdfetest-sans.ttf").to_vec();
    big.resize(70 * 1000 * 1000, 0);
    let started = Instant::now();
    let refused = Draw::new(DrawLimits::default())
        .font(Arc::from(big), 0)
        .err()
        .map(|e| e.code);
    println!("font 70 MB: {refused:?}, {:?}", started.elapsed());
    ok &= refused == Some("draw.font_bytes");
    // `dots.ttf` to curves: 300 glyphs 'A' of 4,000 contours each — beyond 2²⁰ segments.
    let mut draw = Draw::new(DrawLimits::default());
    let dots = draw
        .font(scenes::font_file("dots.ttf"), 0)
        .map_err(fail)?
        .id;
    let chars = "A".repeat(300);
    let started = Instant::now();
    let refused = draw
        .canvas()
        .text_outlined(&line(dots, &chars))
        .err()
        .map(|e| e.code);
    println!(
        "dots.ttf to curves × 300: {refused:?}, {:?}",
        started.elapsed()
    );
    ok &= refused == Some("draw.outline_segments");
    // 200 truncations of each fixture font: an error or success, not a panic.
    let started = Instant::now();
    let mut outcomes = [0usize; 3];
    for name in [
        "pdfetest-sans.ttf",
        "otf-cff.otf",
        "otf-cid.otf",
        "liberation/LiberationSans-Regular.ttf",
    ] {
        let font = scenes::font_file(name);
        for step in 0..200usize {
            let cut = font.len() * step / 200;
            let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
            let mut draw = Draw::new(DrawLimits::default());
            let Ok(info) = draw.font(Arc::from(&font[..cut]), 0) else {
                outcomes[0] += 1;
                continue;
            };
            let mut canvas = draw.canvas();
            if canvas.text(&line(info.id, "Hello")).is_err() {
                outcomes[1] += 1;
                continue;
            }
            let drawing = canvas.finish();
            if draw.page(&mut doc, &page(), drawing).is_err() {
                outcomes[1] += 1;
            } else {
                outcomes[2] += 1;
            }
        }
    }
    println!(
        "800 file truncations: font refusal {}, text/page refusal {}, success {} — {:?}, no panics",
        outcomes[0],
        outcomes[1],
        outcomes[2],
        started.elapsed()
    );
    // Beyond the brief: the truncation of one table with an intact directory — broken tables reach
    // FreeType and `subsetter` (20 truncations of each table of each font).
    let started = Instant::now();
    let mut outcomes = [0usize; 3];
    let mut codes: std::collections::BTreeMap<&'static str, usize> = Default::default();
    for name in [
        "pdfetest-sans.ttf",
        "otf-cff.otf",
        "otf-cid.otf",
        "liberation/LiberationSans-Regular.ttf",
    ] {
        let font = scenes::font_file(name);
        for (tag, data) in sfnt::tables(&font) {
            for step in 0..20usize {
                let cut = sfnt::replace(&font, &tag, Some(data[..data.len() * step / 20].to_vec()));
                let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
                let mut draw = Draw::new(DrawLimits::default());
                let info = match draw.font(Arc::from(cut), 0) {
                    Ok(info) => info,
                    Err(error) => {
                        outcomes[0] += 1;
                        *codes.entry(error.code).or_default() += 1;
                        continue;
                    }
                };
                let mut canvas = draw.canvas();
                if let Err(error) = canvas.text(&line(info.id, "Hello")) {
                    outcomes[1] += 1;
                    *codes.entry(error.code).or_default() += 1;
                    continue;
                }
                let drawing = canvas.finish();
                match draw.page(&mut doc, &page(), drawing) {
                    Ok(_) => outcomes[2] += 1,
                    Err(error) => {
                        outcomes[1] += 1;
                        *codes.entry(error.code).or_default() += 1;
                    }
                }
            }
        }
    }
    println!(
        "table truncations: font refusal {}, text/page refusal {}, success {} — {:?}, no panics; codes {codes:?}",
        outcomes[0],
        outcomes[1],
        outcomes[2],
        started.elapsed()
    );
    // Composites: a chain of depth 17, 10⁵ references in one glyph and a 'fan' of 30⁴ (120 unique
    // references, 837,930 expanded) — `Limit` before the FreeType load (canvas).
    let base = scenes::font_file("pdfetest-sans.ttf");
    let glyphs = usize::from(sfnt::num_glyphs(&base));
    let mut chain = vec![Vec::new(); glyphs];
    for (gid, glyph) in chain.iter_mut().enumerate().skip(34).take(17) {
        *glyph = sfnt::composite(&[(gid + 1) as u16]);
    }
    let mut wide = vec![Vec::new(); glyphs];
    wide[34] = sfnt::composite(&vec![35u16; 100_000]);
    let mut fan = vec![Vec::new(); glyphs];
    for (level, glyph) in fan.iter_mut().enumerate().skip(34).take(4) {
        *glyph = sfnt::composite(&[(level + 1) as u16; 30]);
    }
    for (label, list, code) in [
        ("chain 17", chain, "draw.composite_depth"),
        ("10⁵ references", wide, "draw.composite_refs"),
        ("fan-out 30⁴", fan, "draw.composite_refs"),
    ] {
        let font: Arc<[u8]> = Arc::from(sfnt::with_glyphs(&base, &list));
        let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
        let mut draw = Draw::new(DrawLimits::default());
        let id = draw.font(font, 0).map_err(fail)?.id;
        let started = Instant::now();
        let mut canvas = draw.canvas();
        let shown = canvas.text(&line(id, "A"));
        let drawing = canvas.finish();
        let refused = match shown {
            Err(error) => Some(format!("canvas: {}", error.code)),
            Ok(()) => draw
                .page(&mut doc, &page(), drawing)
                .err()
                .map(|error| format!("commit: {}", error.code)),
        };
        println!("composite, {label}: {refused:?}, {:?}", started.elapsed());
        ok &= refused.is_some_and(|text| text.ends_with(code));
    }
    // A flat composite glyph at the limit: 65,536 references to an empty glyph (E = the limit
    // `composite_refs`) — the first FreeType load is in `measure`; text as curves of 10,000 such
    // letters loads the outline once (re-review of the edits of part 2, item 3).
    let mut flat = vec![Vec::new(); glyphs];
    flat[34] = sfnt::composite(&vec![35u16; 1 << 16]);
    let font: Arc<[u8]> = Arc::from(sfnt::with_glyphs(&base, &flat));
    let mut draw = Draw::new(DrawLimits::default());
    let id = draw.font(font, 0).map_err(fail)?.id;
    let started = Instant::now();
    let measured = draw.measure(id, 12.0, "A", 0.0).map_err(fail)?;
    let first = started.elapsed();
    let chars = "A".repeat(10_000);
    let started = Instant::now();
    let mut canvas = draw.canvas();
    canvas
        .text_outlined(&Text {
            render: Render::Fill,
            ..line(id, &chars)
        })
        .map_err(fail)?;
    drop(canvas.finish());
    println!(
        "composite glyph with 65 536 references: measure (first load) {first:?}, width {measured}; text as curves 10 000 letters {:?}",
        started.elapsed()
    );
    // Text of 2²⁰ characters — `Ok`; 2²⁰ + 1 — `Limit`.
    let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
    let mut draw = Draw::new(DrawLimits::default());
    let sans = draw
        .font(scenes::font_file("pdfetest-sans.ttf"), 0)
        .map_err(fail)?
        .id;
    let chars = "ab".repeat(1 << 19);
    let started = Instant::now();
    let mut canvas = draw.canvas();
    canvas.text(&line(sans, &chars)).map_err(fail)?;
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).map_err(fail)?;
    let saved = doc
        .save(&ifpdf_model::SaveOptions::default())
        .map_err(|e| e.to_string())?;
    println!(
        "text 2²⁰ characters: Ok, canvas, commit and write {:?}, file {} bytes",
        started.elapsed(),
        saved.bytes.len()
    );
    let over = format!("{chars}a");
    let refused = draw.canvas().text(&line(sans, &over)).err().map(|e| e.code);
    println!("text 2²⁰ + 1: {refused:?}");
    ok &= refused == Some("draw.text_chars");
    // A13: a Liberation Sans subset of 100 glyphs.
    let liberation = scenes::font_file("liberation/LiberationSans-Regular.ttf");
    let hundred: String = ('A'..='Z')
        .chain('a'..='z')
        .chain('А'..='Я')
        .chain('0'..='9')
        .take(100)
        .collect();
    let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
    let mut draw = Draw::new(DrawLimits::default());
    let id = draw.font(liberation.clone(), 0).map_err(fail)?.id;
    let started = Instant::now();
    let mut canvas = draw.canvas();
    canvas.text(&line(id, &hundred)).map_err(fail)?;
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).map_err(fail)?;
    println!(
        "A13: Liberation Sans subset, 100 glyphs: {:?}",
        started.elapsed()
    );
    // A13: 1,000 commits with a growing set (one new glyph per commit, while there are any).
    let pool: Vec<char> = ('A'..='Z')
        .chain('a'..='z')
        .chain('А'..='я')
        .chain('0'..='9')
        .collect();
    let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
    let mut draw = Draw::new(DrawLimits::default());
    let id = draw.font(liberation, 0).map_err(fail)?.id;
    let started = Instant::now();
    for i in 0..1000usize {
        let ch = pool[i % pool.len()].to_string();
        let mut canvas = draw.canvas();
        canvas.text(&line(id, &ch)).map_err(fail)?;
        let drawing = canvas.finish();
        draw.page(&mut doc, &page(), drawing).map_err(fail)?;
    }
    let saved = doc
        .save(&ifpdf_model::SaveOptions::default())
        .map_err(|e| e.to_string())?;
    println!(
        "A13: 1 000 commits, the set grows to {} glyphs: {:?}, file {} bytes",
        pool.len(),
        started.elapsed(),
        saved.bytes.len()
    );
    Ok(ok)
}

/// The CRC-32 of PNG (ISO 3309, polynomial 0xEDB88320).
fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for part in parts {
        for byte in *part {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
    }
    !crc
}

/// A PNG by own code: IHDR, one IDAT — the `deflate` of rows from `row` (a filter byte 0 and
/// samples) and `extra` zeros beyond the frame, IEND. The rows are compressed as it goes, the frame
/// does not lie in memory whole.
fn png_stream(
    width: u32,
    height: u32,
    color: u8,
    interlaced: bool,
    row: &[u8],
    extra: u64,
) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let mut line = vec![0u8];
    line.extend_from_slice(row);
    if !interlaced {
        for _ in 0..height {
            encoder.write_all(&line).unwrap();
        }
    }
    let zeros = vec![0u8; 1 << 20];
    let mut left = extra;
    while left > 0 {
        let take = left.min(zeros.len() as u64) as usize;
        encoder.write_all(&zeros[..take]).unwrap();
        left -= take as u64;
    }
    let idat = encoder.finish().unwrap();
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc32(&[kind, data]).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, color, 0, 0, u8::from(interlaced)]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &idat);
    chunk(b"IEND", &[]);
    out
}

/// A12 part 4: PNG and JPEG headers 10⁵ × 10⁵; an interlaced RGBA PNG 20,000 × 20,000; a 4 × 4 PNG
/// with 1 GB of zeros in IDAT beyond the frame; a uniform RGBA PNG 20,000 × 20,000 — passes also
/// with `file_bytes` smaller than the compressed — `Limit` at the commit. A13: the A10 scenario —
/// creation and writing; JPEG ~50 MB — time (data in one copy). `only` — the name of one bomb (the
/// process peak — one at a time). The body of an ICC stream: `/N 1`, data as is or Flate.
fn icc_stream(data: &[u8], flate: bool) -> Vec<u8> {
    use std::io::Write;
    let data = if flate {
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = encoder.write_all(data);
        encoder.finish().unwrap_or_default()
    } else {
        data.to_vec()
    };
    let filter = if flate { " /Filter /FlateDecode" } else { "" };
    let mut out = format!("<< /N 1{filter} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(&data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A file: a page with `count` colourants `/S0000…` on an ICCBased alternate colour space; the
/// stream of colourant i — `stream(i)` (number and body; a repeated number is one object). A
/// document with shared objects by reference — the same as in the test
/// `existing_shared_objects_read_once`: `pages` indirect pages with a shared `/ColorSpace 7 0 R`,
/// in it `CutContour` (22 0) and `spaces` spaces of five kinds each (DeviceN by reference,
/// attributes, `/Colorants` and a member of `/Colorants` by reference, a Lab dictionary by
/// reference), for DeviceN — `members` members each.
fn shared_objects_document(pages: u32, spaces: usize, members: usize) -> Vec<u8> {
    const FUNCTION: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";
    let mut colorants = String::from("<<");
    for j in 0..members {
        colorants.push_str(&format!(" /M{j} [/Separation /M{j} /DeviceCMYK 5 0 R]"));
    }
    colorants.push_str(" >>");
    let devicen = |attributes: &str| format!("[/DeviceN [/X] /DeviceCMYK 5 0 R {attributes}]");
    let mut category = String::from("<< /CS 22 0 R");
    for i in 0..spaces {
        category.push_str(&format!(" /A{i} 9 0 R"));
        category.push_str(&format!(" /B{i} {}", devicen("12 0 R")));
        category.push_str(&format!(" /C{i} {}", devicen("<< /Colorants 13 0 R >>")));
        category.push_str(&format!(
            " /D{i} {}",
            devicen("<< /Colorants << /M 14 0 R >> >>")
        ));
        category.push_str(&format!(" /E{i} [/Separation /E [/Lab 15 0 R] 16 0 R]"));
    }
    category.push_str(" >>");
    let zeros = "0 ".repeat(999_000);
    let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 100 + i)).collect();
    let root = format!(
        "<< /Type /Pages /Count {pages} /MediaBox [0 0 200 100] /Kids [{}] >>",
        kids.join(" ")
    );
    let bodies: Vec<(u32, String)> = vec![
        (2, root),
        (5, FUNCTION.into()),
        (7, category),
        (9, devicen(&format!("<< /Colorants {colorants} >>"))),
        (12, format!("<< /Colorants {colorants} >>")),
        (13, colorants.clone()),
        (14, format!("[/Separation /M /DeviceCMYK 5 0 R {zeros}]")),
        (
            15,
            format!("<< /WhitePoint [0.9505 1 1.089] /Junk [{zeros}] >>"),
        ),
        (
            16,
            "<< /FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 60 70] /N 1 >>".into(),
        ),
        (21, FUNCTION.into()),
        (22, "[/Separation /CutContour /DeviceCMYK 21 0 R]".into()),
    ];
    let page = b"<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace 7 0 R >> >>";
    let mut objects: Vec<(u32, u16, &[u8])> = vec![(1, 0, b"<< /Type /Catalog /Pages 2 0 R >>")];
    objects.extend(bodies.iter().map(|(n, body)| (*n, 0, body.as_bytes())));
    objects.extend((0..pages).map(|i| (100 + i, 0, &page[..])));
    ifpdf_cos::testing::flat("1.7", &objects)
}

fn icc_ink_document(count: usize, stream: impl Fn(usize) -> (u32, Vec<u8>)) -> Vec<u8> {
    let mut bodies: Vec<(u32, Vec<u8>)> = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 100] >>".to_vec(),
        ),
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace 4 0 R >> >>".to_vec(),
        ),
        (
            5,
            b"<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.3] /N 1 >>".to_vec(),
        ),
    ];
    let mut spaces = String::from("<<");
    let mut streams = std::collections::BTreeMap::new();
    for i in 0..count {
        let number = 10 + i as u32;
        let (stream_number, body) = stream(i);
        streams.entry(stream_number).or_insert(body);
        spaces.push_str(&format!(" /C{i} {number} 0 R"));
        bodies.push((
            number,
            format!("[/Separation /S{i:04} [/ICCBased {stream_number} 0 R] 5 0 R]").into_bytes(),
        ));
    }
    spaces.push_str(" >>");
    bodies.push((4, spaces.into_bytes()));
    bodies.extend(streams);
    bodies.sort_by_key(|(number, _)| *number);
    let objects: Vec<(u32, u16, &[u8])> = bodies
        .iter()
        .map(|(number, body)| (*number, 0, body.as_slice()))
        .collect();
    ifpdf_cos::testing::flat("1.7", &objects)
}

fn bombs_part4(only: Option<&str>) -> Result<bool, String> {
    use ifpdf_draw::{Affine, Draw, DrawLimits, ImageOptions, ImageSource, NewPage, Rect};
    use ifpdf_model::{Document, Limits, SaveOptions};
    use std::sync::Arc;
    use std::time::Instant;
    let fail = |e: ifpdf_draw::Error| e.to_string();
    let v14 = ifpdf_model::Version { major: 1, minor: 4 };
    let want = |name: &str| only.is_none_or(|one| one == name);
    let options = ImageOptions::default();
    let mut ok = true;
    // The ICCBased check of the colourants of an existing document (security review of part 2):
    // 10,000 colourants on one profile stream and 10,000 different streams of 1 MiB of zeros
    // (Flate) — one stream is decompressed once, all count against the `file_bytes` of the
    // document.
    if want("icc_scan") {
        let grey = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ifpdf-color/profiles/sGrey-v4.icc"
        ))
        .map_err(|e| e.to_string())?;
        let zeros = vec![0u8; 1 << 20];
        for (label, shared) in [
            ("one stream", true),
            ("different streams of 1 MiB each", false),
        ] {
            let count = 10_000usize;
            let file = icc_ink_document(count, |i| {
                if shared {
                    (6, icc_stream(&grey, false))
                } else {
                    (20_000 + i as u32, icc_stream(&zeros, true))
                }
            });
            let size = file.len();
            let mut doc = Document::open(ifpdf_model::Bytes::from(file), &Limits::default())
                .map_err(|e| e.to_string())?;
            let mut draw = Draw::new(DrawLimits::default());
            let icc = draw.icc(Arc::from(grey.clone())).map_err(fail)?;
            let ink = draw
                .ink(ifpdf_draw::Ink::Spot {
                    name: format!("S{:04}", count - 1),
                    alternate: ifpdf_draw::Alternate::Icc(icc, vec![0.3]),
                })
                .map_err(fail)?;
            let started = Instant::now();
            let mut canvas = draw.canvas();
            canvas
                .fill(
                    &ifpdf_draw::Path::from_rect(0.0, 0.0, 1.0, 1.0),
                    ifpdf_draw::FillRule::NonZero,
                    &ifpdf_draw::Paint::Ink(ink, 1.0),
                )
                .map_err(fail)?;
            let drawing = canvas.finish();
            let committed = draw.realize(&mut doc, drawing).map_err(fail)?;
            let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
            println!(
                "ICC check, {label}: file {size} bytes, {:?}, warnings {codes:?}",
                started.elapsed()
            );
            ok &= if shared {
                codes.is_empty()
            } else {
                codes.contains(&"draw.ink_scan")
            };
        }
    }
    // The colourant check: 10,000 pages inherit the direct `/Resources` of the root with 1,000 spot
    // colourants — one dictionary, read once (the key is the dictionary, not the holder).
    if want("inherited") {
        let pages = 10_000u32;
        let spots = 1_000u32;
        let mut spaces = String::from("<< /ColorSpace <<");
        for i in 0..spots {
            spaces.push_str(&format!(" /C{i} {} 0 R", 20_000 + i));
        }
        spaces.push_str(" >> >>");
        let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 10 + i)).collect();
        let root = format!(
            "<< /Type /Pages /Count {pages} /MediaBox [0 0 200 100] /Resources {spaces} /Kids [{}] >>",
            kids.join(" ")
        );
        let mut bodies: Vec<(u32, Vec<u8>)> = vec![
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, root.into_bytes()),
            (
                5,
                b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>".to_vec(),
            ),
        ];
        for i in 0..pages {
            bodies.push((10 + i, b"<< /Type /Page /Parent 2 0 R >>".to_vec()));
        }
        for i in 0..spots {
            bodies.push((
                20_000 + i,
                format!("[/Separation /S{i:04} /DeviceCMYK 5 0 R]").into_bytes(),
            ));
        }
        let objects: Vec<(u32, u16, &[u8])> = bodies
            .iter()
            .map(|(number, body)| (*number, 0, body.as_slice()))
            .collect();
        let file = ifpdf_cos::testing::flat("1.7", &objects);
        let size = file.len();
        let mut doc = Document::open(ifpdf_model::Bytes::from(file), &Limits::default())
            .map_err(|e| e.to_string())?;
        let mut draw = Draw::new(DrawLimits::default());
        let ink = draw
            .ink(ifpdf_draw::Ink::Spot {
                name: format!("S{:04}", spots - 1),
                alternate: ifpdf_draw::Alternate::Cmyk([0.0, 1.0, 0.0, 0.0]),
            })
            .map_err(fail)?;
        let started = Instant::now();
        let mut canvas = draw.canvas();
        canvas
            .fill(
                &ifpdf_draw::Path::from_rect(0.0, 0.0, 1.0, 1.0),
                ifpdf_draw::FillRule::NonZero,
                &ifpdf_draw::Paint::Ink(ink, 1.0),
            )
            .map_err(fail)?;
        let drawing = canvas.finish();
        let committed = draw.realize(&mut doc, drawing).map_err(fail)?;
        let reused = committed
            .value
            .resources
            .get(b"ColorSpace")
            .and_then(ifpdf_cos::Object::as_dict)
            .and_then(|spaces| spaces.get(b"Cs1"))
            == Some(&ifpdf_cos::Object::Ref(ifpdf_cos::ObjId::new(
                20_000 + spots - 1,
                0,
            )));
        println!(
            "colourant check, {pages} pages with a shared direct /Resources of {spots} spot colourants: file {size} bytes, {:?}, document space {reused}",
            started.elapsed()
        );
        ok &= reused && committed.warnings.is_empty();
    }
    // Cyclic eviction (the probe of the re-review, item 1): a `/Pages` node of 300,000 `/Junk`
    // elements with inherited direct `/Resources`, four alternates — arrays of 999,000 elements; 30
    // and 300 pages. The key is the holder and the place: the node is read by the check once, with
    // any cache.
    if want("thrash") {
        let zeros = |n: usize| format!("[{}]", "0 ".repeat(n));
        let bigs: Vec<String> = (0..4).map(|_| zeros(999_000)).collect();
        for pages in [30u32, 300] {
            let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 100 + i)).collect();
            let root = format!(
                "<< /Type /Pages /Count {pages} /Kids [{}] /MediaBox [0 0 200 100] /Junk {} \
                 /Resources << /ColorSpace << /CS0 [/Separation /A 10 0 R 21 0 R] \
                 /CS1 [/Separation /B 11 0 R 21 0 R] /CS2 [/Separation /C 12 0 R 21 0 R] \
                 /CS3 [/Separation /D 13 0 R 21 0 R] /CS4 22 0 R >> >> >>",
                kids.join(" "),
                zeros(300_000)
            );
            let page_body = b"<< /Type /Page /Parent 2 0 R >>".to_vec();
            let mut objects: Vec<(u32, u16, &[u8])> = vec![
                (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
                (2, 0, root.as_bytes()),
            ];
            for (i, big) in bigs.iter().enumerate() {
                objects.push((10 + i as u32, 0, big.as_bytes()));
            }
            objects.push((
                21,
                0,
                b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>",
            ));
            objects.push((22, 0, b"[/Separation /CutContour /DeviceCMYK 21 0 R]"));
            for i in 0..pages {
                objects.push((100 + i, 0, &page_body));
            }
            let file = ifpdf_cos::testing::flat("1.7", &objects);
            let size = file.len();
            let mut doc = Document::open(ifpdf_model::Bytes::from(file), &Limits::default())
                .map_err(|e| e.to_string())?;
            let mut draw = Draw::new(DrawLimits::default());
            let ink = draw
                .ink(ifpdf_draw::Ink::Spot {
                    name: "CutContour".into(),
                    alternate: ifpdf_draw::Alternate::Cmyk([0.0, 1.0, 0.0, 0.0]),
                })
                .map_err(fail)?;
            let started = Instant::now();
            let mut canvas = draw.canvas();
            canvas
                .fill(
                    &ifpdf_draw::Path::from_rect(0.0, 0.0, 1.0, 1.0),
                    ifpdf_draw::FillRule::NonZero,
                    &ifpdf_draw::Paint::Ink(ink, 1.0),
                )
                .map_err(fail)?;
            let drawing = canvas.finish();
            let committed = draw.realize(&mut doc, drawing).map_err(fail)?;
            let reused = committed
                .value
                .resources
                .get(b"ColorSpace")
                .and_then(ifpdf_cos::Object::as_dict)
                .and_then(|spaces| spaces.get(b"Cs1"))
                == Some(&ifpdf_cos::Object::Ref(ifpdf_cos::ObjId::new(22, 0)));
            let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
            println!(
                "round-robin eviction, {pages} pages: file {size} bytes, {:?}, document space {reused}, warnings {codes:?}",
                started.elapsed()
            );
            ok &= reused && codes.is_empty();
        }
    }
    // ICC streams beyond `icc_bytes` (the probe of the re-review, item 2): N different streams of
    // 16 MiB + 1 of zeros (Flate), `file_bytes` 32 MiB — a failed decompression uses up the stream
    // budget, then `draw.ink_scan`.
    if want("icc_oversize") {
        let grey = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ifpdf-color/profiles/sGrey-v4.icc"
        ))
        .map_err(|e| e.to_string())?;
        let body = icc_stream(&vec![0u8; (16 << 20) + 1], true);
        for count in [80usize, 320] {
            let file = icc_ink_document(count, |i| (20_000 + i as u32, body.clone()));
            let size = file.len();
            let limits = Limits {
                file_bytes: 32 << 20,
                ..Limits::default()
            };
            let mut doc = Document::open(ifpdf_model::Bytes::from(file), &limits)
                .map_err(|e| e.to_string())?;
            let mut draw = Draw::new(DrawLimits::default());
            let icc = draw.icc(Arc::from(grey.clone())).map_err(fail)?;
            let ink = draw
                .ink(ifpdf_draw::Ink::Spot {
                    name: format!("S{:04}", count - 1),
                    alternate: ifpdf_draw::Alternate::Icc(icc, vec![0.3]),
                })
                .map_err(fail)?;
            let started = Instant::now();
            let mut canvas = draw.canvas();
            canvas
                .fill(
                    &ifpdf_draw::Path::from_rect(0.0, 0.0, 1.0, 1.0),
                    ifpdf_draw::FillRule::NonZero,
                    &ifpdf_draw::Paint::Ink(ink, 1.0),
                )
                .map_err(fail)?;
            let drawing = canvas.finish();
            let committed = draw.realize(&mut doc, drawing).map_err(fail)?;
            let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
            println!(
                "ICC streams of 16 MiB + 1, {count} pcs: file {size} bytes, {:?}, warnings {codes:?}",
                started.elapsed()
            );
            ok &= codes.contains(&"draw.ink_scan");
        }
    }
    // Shared objects by reference (the question to item 5 of the re-review): 10⁴ and 99,000
    // indirect pages with a shared `/ColorSpace 7 0 R` of 25,001 and 100,001 spaces — each object
    // by reference is parsed once per check (without remembering — pages × spaces, up to 10¹⁰
    // parses).
    if want("shared") {
        for (pages, spaces) in [(10_000u32, 5_000usize), (99_000, 20_000)] {
            let file = shared_objects_document(pages, spaces, 5_000);
            let size = file.len();
            let mut doc = Document::open(ifpdf_model::Bytes::from(file), &Limits::default())
                .map_err(|e| e.to_string())?;
            let mut draw = Draw::new(DrawLimits::default());
            let ink = draw
                .ink(ifpdf_draw::Ink::Spot {
                    name: "CutContour".into(),
                    alternate: ifpdf_draw::Alternate::Cmyk([0.0, 1.0, 0.0, 0.0]),
                })
                .map_err(fail)?;
            let started = Instant::now();
            let mut canvas = draw.canvas();
            canvas
                .fill(
                    &ifpdf_draw::Path::from_rect(0.0, 0.0, 1.0, 1.0),
                    ifpdf_draw::FillRule::NonZero,
                    &ifpdf_draw::Paint::Ink(ink, 1.0),
                )
                .map_err(fail)?;
            let drawing = canvas.finish();
            let committed = draw.realize(&mut doc, drawing).map_err(fail)?;
            let reused = committed
                .value
                .resources
                .get(b"ColorSpace")
                .and_then(ifpdf_cos::Object::as_dict)
                .and_then(|spaces| spaces.get(b"Cs1"))
                == Some(&ifpdf_cos::Object::Ref(ifpdf_cos::ObjId::new(22, 0)));
            let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
            println!(
                "shared objects by reference, {pages} pages × {} spaces: file {size} bytes, {:?}, document space {reused}, warnings {codes:?}",
                5 * spaces + 1,
                started.elapsed()
            );
            ok &= reused && codes.is_empty();
        }
    }
    if want("headers") {
        let mut png = png_stream(1, 1, 2, false, &[1, 2, 3], 0);
        png[16..20].copy_from_slice(&100_000u32.to_be_bytes());
        png[20..24].copy_from_slice(&100_000u32.to_be_bytes());
        let crc = crc32(&[&png[12..29]]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        let refused = Draw::new(DrawLimits::default())
            .image(ImageSource::Png(Arc::from(png)), &options)
            .err()
            .map(|e| e.code);
        println!("PNG 10⁵ × 10⁵: {refused:?}");
        ok &= refused == Some("draw.image_samples");
        let jpeg = scenes::inverted_cmyk_jpeg([0, 0, 0, 0]).to_vec();
        let at = jpeg.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        let mut huge = jpeg.clone();
        huge[at + 5..at + 7].copy_from_slice(&50_000u16.to_be_bytes());
        huge[at + 7..at + 9].copy_from_slice(&50_000u16.to_be_bytes());
        let refused = Draw::new(DrawLimits::default())
            .image(ImageSource::Jpeg(Arc::from(huge)), &options)
            .err()
            .map(|e| e.code);
        println!("JPEG 50 000 × 50 000 × 4: {refused:?}");
        ok &= refused == Some("draw.image_samples");
    }
    if want("interlaced") {
        let png = png_stream(20_000, 20_000, 6, true, &[], 0);
        let started = Instant::now();
        let refused = Draw::new(DrawLimits::default())
            .image(ImageSource::Png(Arc::from(png)), &options)
            .err()
            .map(|e| e.code);
        println!(
            "interlaced PNG RGBA 20 000 × 20 000: {refused:?}, {:?}",
            started.elapsed()
        );
        ok &= refused == Some("draw.decode_buffer_bytes");
    }
    let page = |doc: &mut Document, draw: &mut Draw, image| {
        let mut canvas = draw.canvas();
        canvas
            .image(image, Affine::scale(100.0, 100.0))
            .map_err(fail)?;
        let drawing = canvas.finish();
        draw.page(
            doc,
            &NewPage::new(Rect::new(0.0, 0.0, 100.0, 100.0)),
            drawing,
        )
        .map_err(fail)
    };
    if want("idat") {
        let png = png_stream(4, 4, 6, false, &[7u8; 16], 1 << 30);
        println!(
            "PNG 4 × 4 + 1 GiB of zeros in IDAT: file {} bytes",
            png.len()
        );
        let started = Instant::now();
        let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
        let mut draw = Draw::new(DrawLimits::default());
        let image = draw
            .image(ImageSource::Png(Arc::from(png)), &options)
            .map_err(fail)?
            .id;
        page(&mut doc, &mut draw, image)?;
        println!("  draw.image and commit — Ok, {:?}", started.elapsed());
    }
    if want("flat") || want("flat_cap") {
        let row: Vec<u8> = (0..20_000).flat_map(|_| [10u8, 200, 30, 128]).collect();
        let png: Arc<[u8]> = Arc::from(png_stream(20_000, 20_000, 6, false, &row, 0));
        println!(
            "uniform PNG RGBA 20 000 × 20 000: input {} bytes",
            png.len()
        );
        if want("flat") {
            let started = Instant::now();
            let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
            let mut draw = Draw::new(DrawLimits::default());
            let image = draw
                .image(ImageSource::Png(Arc::clone(&png)), &options)
                .map_err(fail)?
                .id;
            page(&mut doc, &mut draw, image)?;
            let committed = started.elapsed();
            let saved = doc
                .save(&SaveOptions::default())
                .map_err(|e| e.to_string())?;
            println!(
                "  commit {committed:?}, with the write {:?}, file {} bytes",
                started.elapsed(),
                saved.bytes.len()
            );
        }
        if want("flat_cap") {
            let limits = Limits {
                file_bytes: 500_000,
                ..Limits::default()
            };
            let mut doc = Document::new(v14, &limits).map_err(|e| e.to_string())?;
            let mut draw = Draw::new(DrawLimits::default());
            let image = draw
                .image(ImageSource::Png(png), &options)
                .map_err(fail)?
                .id;
            let started = Instant::now();
            let refused = page(&mut doc, &mut draw, image).err();
            println!(
                "  file_bytes 500 000: {refused:?}, {:?}; pages {}",
                started.elapsed(),
                doc.page_count()
            );
            ok &= refused.is_some_and(|e| e.starts_with("draw.file_bytes"));
            ok &= doc.page_count() == 0;
        }
    }
    if want("a10") {
        let started = Instant::now();
        let scene = scenes::part4();
        let built = started.elapsed();
        let bytes = scene.bytes();
        println!(
            "A13: scenario A10 (scene 4) — creation {built:?}, with the write {:?}, file {} bytes",
            started.elapsed(),
            bytes.len()
        );
    }
    // JPEG ~50 MB: `jpeg50_make` writes it into `S127_BIG_JPEG`; `jpeg50_load` only reads the file
    // into an `Arc` (the peak is the base); `jpeg50` — reading, registration, commit and write: the
    // difference of the peaks is the share of our own code (data in one copy).
    let big = std::env::var("S127_BIG_JPEG").unwrap_or_default();
    if only == Some("jpeg50_make") {
        // Noise 3,500 × 3,500 RGB, quality 100.
        let side = 3_500u32;
        let mut state = 0x1234_5678u32;
        let data: Vec<u8> = (0..side * side * 3)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        let jpeg = ifpdf_jpeg::encode(
            &ifpdf_jpeg::Image {
                width: side,
                height: side,
                pixels: ifpdf_jpeg::Pixels::Rgb,
                data: &data,
            },
            &ifpdf_jpeg::EncodeOptions {
                quality: 100,
                subsampling: ifpdf_jpeg::Subsampling::S444,
                ycc: None,
                dpi: None,
            },
        )
        .map_err(|e| e.to_string())?;
        std::fs::write(&big, &jpeg).map_err(|e| format!("{big}: {e}"))?;
        println!("JPEG {} bytes written", jpeg.len());
    }
    if only == Some("jpeg50_load") || only == Some("jpeg50") {
        let jpeg: Arc<[u8]> = Arc::from(std::fs::read(&big).map_err(|e| format!("{big}: {e}"))?);
        let size = jpeg.len();
        if only == Some("jpeg50") {
            let started = Instant::now();
            let mut doc = Document::new(v14, &Limits::default()).map_err(|e| e.to_string())?;
            let mut draw = Draw::new(DrawLimits::default());
            let image = draw
                .image(ImageSource::Jpeg(Arc::clone(&jpeg)), &options)
                .map_err(fail)?
                .id;
            page(&mut doc, &mut draw, image)?;
            let committed = started.elapsed();
            let saved = doc
                .save(&SaveOptions::default())
                .map_err(|e| e.to_string())?;
            println!(
                "A13: JPEG {size} bytes — registration and commit {committed:?}, with the write {:?}, file {} bytes",
                started.elapsed(),
                saved.bytes.len()
            );
        } else {
            println!("JPEG {size} bytes read");
        }
    }
    Ok(ok)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [command, dir] if command == "write" => write(Path::new(dir)).map(|()| true),
        [command, dir] if command == "check" => check(Path::new(dir)),
        [command, part] if command == "bombs" && part == "1" => bombs_part1(),
        [command, part] if command == "bombs" && part == "2" => bombs_part2(),
        [command, part] if command == "bombs" && part == "3" => bombs_part3(),
        [command, part] if command == "bombs" && part == "4" => bombs_part4(None),
        [command, part, one] if command == "bombs" && part == "4" => bombs_part4(Some(one)),
        _ => Err("usage: scenes write|check <folder> | bombs <part>".into()),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            println!("there are remarks");
            ExitCode::from(1)
        }
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(2)
        }
    }
}
