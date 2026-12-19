//! The P1 stand of S1-55 (brief, step 7; check (g)): translating the corpus files in memory, a
//! refusal by code, otherwise the `ifpdf-render` plates of the source and of the output at 72 ppi
//! for all pages (for `prod` pages with glyphs smaller than 10 pt also at 300 ppi), the structure
//! (the number of fonts in the output is as many as the `Report` named), time and size; `gs
//! -dNoOutputFonts`: the time and size in the report, its output is the floor of the ratio (g) on
//! pages above the threshold (decision 2 of the coordinator on the second stop of P1, `review.md`).
//!
//! Run: `cargo run -p ifpdf-text-paths --example text_paths_stand -- <list> <output> <gs folder>`;
//! the list is lines 'group<TAB>path' (`pub`, `web`, `prod`); the output is `<output>.files.tsv` (a
//! line per file) and `<output>.pages.tsv` (a line per page of a translated file); the gs folder is
//! temporary (`mktemp -d`), the gs file in it is deleted after each input. Finished files are
//! skipped on a restart. The `prod` label is the file name without path and extension (`bN-NN`,
//! `prod-N`); there are no font names, colourants or `/Info` in the output.
//! `S155_E300_PAGES=<file>`: also 300 ppi on the pages from the file (lines
//! 'group<TAB>file<TAB>page…', like the `<output>.fail.tsv` of the summary): a re-check of the
//! pages that did not pass the ratio at 72 ppi. `S155_REPORT_ONLY=1`: only the translation, the
//! write and the structure (without gs and plates).
//!
//! Both gs calls (`-dNoOutputFonts` and the raster) are with the engine map (brief P3, item 1):
//! `-dNONATIVEFONTMAP -sFONTMAP=<map> --permit-file-read=<map folder>/`, the map is
//! `gsref::fonts::prepare(<gs folder>)`. `S155_NO_MAP=1`: without the map, as before P3 (the raster
//! without the three keys, `-dNoOutputFonts` only with `-dNONATIVEFONTMAP`): the measurement 'the
//! map applied'.
//!
//! P5 (brief, item 4): for pages with text, three gs rasters at 72 ppi (the source, our output, the
//! gs output; one call per file, `-sPageList`) and the columns of `<output>.pages.tsv` after the
//! mark: A = E(source, ours), B = E(source, gs output), C = E(ours, gs output) ('?': no raster or
//! the sizes differ), the features `t3r7`, `std`, `unemb`, `hidden` ([`Marks`]); for a file
//! `kept_appearances`. E(ours, gs output) at 72 ppi is column C (the mark `og72` is absent).
//! `S155_KEEP=<folder>`: our output and the gs output of each file stay in the folder (snapshots,
//! item 6).
#[path = "../tests/support/mod.rs"]
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_content::{
    Flow, Font, FontKind, Interpreter, Options as ContentOptions, Paint, PaintKind, Sink,
};
use ifpdf_font::{Fonts, Library, Limits as FontLimits};
use ifpdf_model::{Body, Bytes, Document, Limits, Object, SaveOptions};
use ifpdf_text_paths::{Invisible, Limits as TextLimits, TextPaths, Unembedded, codes, run};
use support::{Plate, shift, try_plates};

/// The gs limit per file.
const GS_TIMEOUT: Duration = Duration::from_secs(300);

/// The engine map keys for gs (`-sFONTMAP`, `--permit-file-read`); empty: without a map.
static MAP: OnceLock<Vec<String>> = OnceLock::new();

fn map_args() -> &'static [String] {
    MAP.get().map_or(&[], Vec::as_slice)
}

/// The features of a source page (P1, P5 item 4): there is a show; a tricky font at the show; a
/// glyph smaller than 10 pt (the size by Trm); Type 3 in mode 7 (`t3r7`); the other 'by the
/// standard' cases (`std`): modes 2, 6, 7, mode 3 with a show after it, a stroke at `Tz` ≠ 100 or
/// with a dash, `Tm` with a rotation or skew; a show of a non-embedded font (`unemb`); a show with
/// `visible` = false (`hidden`).
#[derive(Clone, Copy, Default)]
struct Marks {
    text: bool,
    tricky: bool,
    small: bool,
    t3r7: bool,
    std: bool,
    unemb: bool,
    hidden: bool,
}

struct Flags<'d, 'l> {
    fonts: Fonts<'d, 'l>,
    marks: Marks,
    /// There was a show in mode 3.
    mode3: bool,
}

impl Sink for Flags<'_, '_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let PaintKind::Text { font, glyphs } = &paint.kind else {
            return Flow::Continue;
        };
        let m = &mut self.marks;
        m.text = true;
        if self.fonts.is_tricky(font).unwrap_or(false) {
            m.tricky = true;
        }
        if glyphs
            .iter()
            .filter_map(|g| g.matrix)
            .any(|t| t.exact[2].hypot(t.exact[3]) < 10.0)
        {
            m.small = true;
        }
        let text = &paint.state.text;
        let mode = text.render;
        let tm = &text.matrix.exact;
        let stroke = matches!(mode, 1 | 2 | 5 | 6);
        if matches!(font.kind, FontKind::Type3) && mode == 7 {
            m.t3r7 = true;
        }
        if matches!(mode, 2 | 6 | 7)
            || self.mode3 && mode != 3
            || stroke && (text.scale != 100.0 || !paint.state.line.dash.array.is_empty())
            || tm[1] != 0.0
            || tm[2] != 0.0
        {
            m.std = true;
        }
        if mode == 3 {
            self.mode3 = true;
        }
        if !font.embedded {
            m.unemb = true;
        }
        if !paint.visible {
            m.hidden = true;
        }
        Flow::Continue
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, _hidden: bool) -> Option<f64> {
        self.fonts.metrics(font, code).ok().map(|m| m.advance)
    }

    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let p = self.fonts.program(font).ok()?;
        match p.format {
            ifpdf_font::Format::Type1 | ifpdf_font::Format::Cff if !p.cid => {
                Some([p.matrix[0] as f32, p.matrix[1] as f32])
            }
            _ => None,
        }
    }

    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.fonts.cid_matrix(font, code).ok().flatten()
    }
}

/// The features of the source pages; a page the run did not pass is with text (it is measured).
fn flags(doc: &Document, library: &Library) -> Vec<Marks> {
    let mut out = Vec::new();
    let interp = Interpreter::new(
        doc,
        ContentOptions {
            annotations: true,
            ..ContentOptions::default()
        },
    )
    .ok()
    .map(|i| i.value);
    for n in 1..=doc.page_count() {
        let mut f = Marks {
            text: true,
            ..Marks::default()
        };
        if let (Some(interp), Some(Ok(page)), Ok(fonts)) = (
            interp.as_ref(),
            doc.page(n),
            Fonts::new(doc, library, &FontLimits::default()),
        ) {
            let mut s = Flags {
                fonts,
                marks: Marks::default(),
                mode3: false,
            };
            if interp.run(&page, &mut s).is_ok() {
                f = s.marks;
            }
        }
        out.push(f);
    }
    out
}

/// The greatest `q` depth in the page content.
fn q_depth(doc: &Document) -> usize {
    let mut far = 0;
    for n in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(n) else {
            continue;
        };
        let Ok(ops) = operators(doc, OpTarget::Page(&page)) else {
            continue;
        };
        let mut d = 0usize;
        for o in &ops {
            match o.name.as_slice() {
                b"q" => {
                    d += 1;
                    far = far.max(d);
                }
                b"Q" => d = d.saturating_sub(1),
                _ => {}
            }
        }
    }
    far
}

/// The top-level font dictionaries (`/Type /Font`, except the Type0 descendants) among the live
/// objects.
fn fonts_in(doc: &Document) -> usize {
    support::live(doc)
        .into_iter()
        .filter(
            |id| match doc.get(*id).ok().flatten().map(|p| p.body.clone()) {
                Some(Body::Object(Object::Dict(d))) => {
                    d.get(b"Type").and_then(Object::as_name) == Some(b"Font")
                        && !matches!(
                            d.get(b"Subtype").and_then(Object::as_name),
                            Some(b"CIDFontType0" | b"CIDFontType2")
                        )
                }
                _ => false,
            },
        )
        .count()
}

/// E of two pages over all plates; a render refusal or different plate sets: as text.
fn edge(a: &Document, pa: usize, b: &Document, pb: usize, ppi: u32) -> Result<u32, String> {
    let x: Vec<Plate> = try_plates(a, pa, ppi).map_err(|e| format!("рендер a: {e}"))?;
    let y: Vec<Plate> = try_plates(b, pb, ppi).map_err(|e| format!("рендер b: {e}"))?;
    let names = |p: &[Plate]| p.iter().map(|(n, ..)| n.clone()).collect::<Vec<_>>();
    if names(&x) != names(&y) {
        return Err("plate sets".into());
    }
    let mut far = 0;
    for ((_, sa, w, h), (_, sb, ..)) in x.iter().zip(&y) {
        far = far.max(shift(sa, sb, *w, *h).1);
    }
    Ok(far)
}

/// A gs wait with the limit [`GS_TIMEOUT`]: the code ('timeout': by the limit).
fn wait(child: std::io::Result<std::process::Child>, start: Instant) -> String {
    let Ok(mut child) = child else {
        return "spawn".into();
    };
    loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.code().map_or("signal".into(), |c| c.to_string()),
            Ok(None) if start.elapsed() > GS_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                break "timeout".into();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break "wait".into(),
        }
    }
}

/// `gs -dNoOutputFonts`: the time (ms), the size, the code ('timeout': by the limit).
fn gs(input: &str, out: &Path) -> (u128, u64, String) {
    let _ = std::fs::remove_file(out);
    let start = Instant::now();
    let child = Command::new("gs")
        .args([
            "-q",
            "-dNOPAUSE",
            "-dBATCH",
            "-dSAFER",
            "-dNONATIVEFONTMAP",
            "-sDEVICE=pdfwrite",
            "-dNoOutputFonts",
        ])
        .args(map_args())
        .arg(format!("-sOutputFile={}", out.display()))
        .arg(input)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let status = wait(child, start);
    let ms = start.elapsed().as_millis();
    let size = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    (ms, size, status)
}

/// The gs raster keys (`pgmraw`, gray) with the engine map.
fn raster_cmd(ppi: u32) -> Command {
    let mut c = Command::new("gs");
    c.args(["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=pgmraw"])
        .args(if map_args().is_empty() {
            &[][..]
        } else {
            &["-dNONATIVEFONTMAP"][..]
        })
        .args(map_args())
        .arg(format!("-r{ppi}"))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}

/// The gs raster of the page `page` of the file `input`: the samples (ink is 255 − gray), the
/// width, the height.
fn gs_raster(input: &Path, page: usize, ppi: u32, out: &Path) -> Result<Plate, String> {
    let status = raster_cmd(ppi)
        .arg(format!("-dFirstPage={page}"))
        .arg(format!("-dLastPage={page}"))
        .arg(format!("-sOutputFile={}", out.display()))
        .arg(input)
        .status()
        .map_err(|_| "gs: запуск".to_string())?;
    if !status.success() {
        return Err("gs: растр".into());
    }
    let plate = read_pgm(out);
    let _ = std::fs::remove_file(out);
    plate
}

/// The gs rasters of the pages `list` (`-sPageList`) of the file `input` at 72 ppi in one call (P5
/// item 4): `<dir>/<tag><k>.pgm`, k is the serial number in the list from 1 (`measurements.md`,
/// 'Part 5'); the limit is [`GS_TIMEOUT`], as for `-dNoOutputFonts`. A gs code ≠ 0 is text.
fn gs_rasters(input: &Path, list: &str, dir: &Path, tag: &str) -> Result<(), String> {
    let start = Instant::now();
    let child = raster_cmd(72)
        .arg(format!("-sPageList={list}"))
        .arg(format!("-sOutputFile={}/{tag}%d.pgm", dir.display()))
        .arg(input)
        .spawn();
    match wait(child, start).as_str() {
        "0" => Ok(()),
        code => Err(format!("gs {tag}: {code}")),
    }
}

/// `pgmraw`: the samples (ink is 255 − gray), the width, the height.
fn read_pgm(path: &Path) -> Result<Plate, String> {
    let b = std::fs::read(path).map_err(|_| "gs: нет растра".to_string())?;
    // P5, the width, the height, the maximum; the lines '# …' are comments (gs writes its own).
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 && i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if b.get(i) == Some(&b'#') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let j = i;
        while i < b.len() && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        fields.push(String::from_utf8_lossy(&b[j..i]).into_owned());
    }
    let (w, h): (usize, usize) = match (fields.get(1), fields.get(2)) {
        (Some(w), Some(h)) => (w.parse().unwrap_or(0), h.parse().unwrap_or(0)),
        _ => (0, 0),
    };
    if w == 0 || h == 0 {
        return Err("gs: заголовок".into());
    }
    let data = b.get(i + 1..i + 1 + w * h).ok_or("gs: короткий растр")?;
    Ok(("gray".into(), data.iter().map(|v| 255 - v).collect(), w, h))
}

/// E of two gs rasters; different sizes: as text.
fn pgm_edge(a: &Path, b: &Path) -> Result<u32, String> {
    let (a, b) = (read_pgm(a)?, read_pgm(b)?);
    if (a.2, a.3) != (b.2, b.3) {
        return Err("gs: размеры растров".into());
    }
    Ok(shift(&a.1, &b.1, a.2, a.3).1)
}

/// The page list for `-sPageList`: the ranges 'a-b' separated by commas.
fn page_list(pages: &[usize]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < pages.len() {
        let mut j = i;
        while j + 1 < pages.len() && pages[j + 1] == pages[j] + 1 {
            j += 1;
        }
        out.push(if i == j {
            pages[i].to_string()
        } else {
            format!("{}-{}", pages[i], pages[j])
        });
        i = j + 1;
    }
    out.join(",")
}

/// E of the gs rasters of two files on the page `page`.
fn gs_edge(one: &Path, two: &Path, page: usize, ppi: u32, tmp: &Path) -> Result<u32, String> {
    let a = gs_raster(one, page, ppi, &tmp.join("a.pgm"))?;
    let b = gs_raster(two, page, ppi, &tmp.join("b.pgm"))?;
    if (a.2, a.3) != (b.2, b.3) {
        return Err("gs: размеры растров".into());
    }
    Ok(shift(&a.1, &b.1, a.2, a.3).1)
}

/// The refusal text without names (colourants, fonts): up to the first bracket or quote.
fn plain(note: &str) -> String {
    note.split(['(', '[', '{', '"'])
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

fn open(bytes: Vec<u8>) -> Option<Document> {
    Document::open(Bytes::from(bytes), &Limits::default()).ok()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (list, out, gs_dir) = (&args[1], &args[2], Path::new(&args[3]));
    let report_only = std::env::var_os("S155_REPORT_ONLY").is_some();
    if !report_only && std::env::var_os("S155_NO_MAP").is_none() {
        let (map, _) = gsref::fonts::prepare(gs_dir).expect("gsref map");
        let dir = map.parent().expect("map folder");
        MAP.set(vec![
            format!("-sFONTMAP={}", map.display()),
            format!("--permit-file-read={}/", dir.display()),
        ])
        .expect("the map once");
    }
    let recheck: BTreeSet<(String, usize)> = std::env::var("S155_E300_PAGES")
        .ok()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut it = l.split('\t').skip(1);
            Some((it.next()?.to_string(), it.next()?.parse().ok()?))
        })
        .collect();
    let files_path = format!("{out}.files.tsv");
    let pages_path = format!("{out}.pages.tsv");
    let done: BTreeSet<String> = std::fs::read_to_string(&files_path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split('\t').nth(1).map(str::to_string))
        .collect();
    let append = |p: &str| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .unwrap()
    };
    let (mut files, mut pages) = (append(&files_path), append(&pages_path));
    let library = Library::new(&FontLimits::default().freetype).unwrap();
    let plan = TextPaths {
        invisible: Some(Invisible::Drop),
        unembedded: Some(Unembedded::Substitute),
        modified: None,
    };
    let gs_out = gs_dir.join("gs.pdf");
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let Some((group, path)) = line.split_once('\t') else {
            continue;
        };
        let label = if group == "prod" {
            Path::new(path)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            path.to_string()
        };
        if done.contains(&label) {
            continue;
        }
        let mut f: Vec<String> = Vec::new();
        let input = std::fs::read(path).unwrap_or_default();
        f.push(format!("in_bytes={}", input.len()));
        let (Some(src), Some(mut doc)) = (open(input.clone()), open(input)) else {
            writeln!(files, "{group}\t{label}\topen_error").unwrap();
            continue;
        };
        let start = Instant::now();
        let result = catch_unwind(AssertUnwindSafe(|| {
            run(&mut doc, &plan, &TextLimits::default())
        }));
        f.push(format!("run_ms={}", start.elapsed().as_millis()));
        let report = match result {
            Err(_) => {
                writeln!(files, "{group}\t{label}\tpanic\t{}", f.join("\t")).unwrap();
                continue;
            }
            Ok(Err(e)) => {
                // The code and the first place (a page), without the text: the text may contain
                // names.
                let page = e.places.first().map_or(0, |p| p.page);
                f.push(format!("page={page}"));
                // The refusal reason for the codes whose text has no font names, up to the first
                // '/'.
                if matches!(e.code, codes::NOT_READY | codes::LIMIT | codes::CONTEXT) {
                    let why = plain(&e.text);
                    f.push(format!(
                        "why={}",
                        why.split('/').next().unwrap_or("").trim()
                    ));
                }
                writeln!(files, "{group}\t{label}\t{}\t{}", e.code, f.join("\t")).unwrap();
                continue;
            }
            Ok(Ok(r)) => r,
        };
        // A translation without changes does not touch the document (the 'after' walk was not run).
        if report.reachable == 0 {
            writeln!(files, "{group}\t{label}\tno_text\t{}", f.join("\t")).unwrap();
            continue;
        }
        let save = Instant::now();
        let saved = match catch_unwind(AssertUnwindSafe(|| doc.save(&SaveOptions::default()))) {
            Ok(Ok(s)) => s.bytes.to_vec(),
            _ => {
                writeln!(files, "{group}\t{label}\tsave_error\t{}", f.join("\t")).unwrap();
                continue;
            }
        };
        f.push(format!("save_ms={}", save.elapsed().as_millis()));
        f.push(format!("out_bytes={}", saved.len()));
        let ours = gs_dir.join("ours.pdf");
        let _ = std::fs::write(&ours, &saved);
        let Some(outdoc) = open(saved) else {
            writeln!(files, "{group}\t{label}\treopen_error\t{}", f.join("\t")).unwrap();
            continue;
        };
        f.push(format!("shows={}", report.shows));
        f.push(format!("forms={}", report.forms));
        f.push(format!("in_place={}", report.in_place));
        f.push(format!("freed={}", report.freed));
        f.push(format!("fonts_remain={}", report.fonts_remain.len()));
        f.push(format!("fonts_out={}", fonts_in(&outdoc)));
        f.push(format!("kept_appearances={}", report.kept_appearances));
        f.push(format!("q_in={}", q_depth(&src)));
        f.push(format!("q_out={}", q_depth(&outdoc)));
        // The reasons for the remaining fonts (`Report::fonts_remain`, R7): constant strings,
        // without names.
        let mut why: BTreeMap<&str, usize> = BTreeMap::new();
        for (_, w) in &report.fonts_remain {
            *why.entry(*w).or_default() += 1;
        }
        let why: Vec<String> = why.iter().map(|(w, n)| format!("{w}:{n}")).collect();
        f.push(format!("remain_why={}", why.join("|")));
        if report_only {
            writeln!(files, "{group}\t{label}\tok\t{}", f.join("\t")).unwrap();
            continue;
        }
        let (gs_ms, gs_bytes, gs_status) = gs(path, &gs_out);
        f.push(format!("gs_ms={gs_ms}"));
        f.push(format!("gs_bytes={gs_bytes}"));
        f.push(format!("gs_status={gs_status}"));
        let gsdoc = if gs_status == "0" {
            std::fs::read(&gs_out).ok().and_then(open)
        } else {
            None
        };
        let marks = flags(&src, &library);
        let n = src.page_count();
        let same_pages = gsdoc.as_ref().is_some_and(|g| g.page_count() == n);
        let mark = |p: usize| {
            marks.get(p - 1).copied().unwrap_or(Marks {
                text: true,
                ..Marks::default()
            })
        };
        // Three gs rasters of pages with text (P5 item 4): the source, our output, the gs output;
        // one call per file, the raster number is the serial number.
        let text_pages: Vec<usize> = (1..=n).filter(|&p| mark(p).text).collect();
        let rdir = gs_dir.join("r");
        let _ = std::fs::remove_dir_all(&rdir);
        let _ = std::fs::create_dir_all(&rdir);
        let list = page_list(&text_pages);
        let r_src = gs_rasters(Path::new(path), &list, &rdir, "s");
        let r_ours = gs_rasters(&ours, &list, &rdir, "o");
        let r_gs = if same_pages {
            gs_rasters(&gs_out, &list, &rdir, "g")
        } else {
            Err("gs: нет выхода или другое число страниц".into())
        };
        let ordinal: BTreeMap<usize, usize> = text_pages
            .iter()
            .enumerate()
            .map(|(k, &p)| (p, k + 1))
            .collect();
        for p in 1..=n {
            let m = mark(p);
            let (text, tricky, small) = (m.text, m.tricky, m.small);
            let small = small && group == "prod" || recheck.contains(&(label.clone(), p));
            let mut row = vec![
                group.to_string(),
                label.clone(),
                p.to_string(),
                String::new(),
                "-".into(),
                "-".into(),
                "-".into(),
                u8::from(tricky).to_string(),
                u8::from(small).to_string(),
                String::new(),
                "-".into(),
                "-".into(),
                "-".into(),
                u8::from(m.t3r7).to_string(),
                u8::from(m.std).to_string(),
                u8::from(m.unemb).to_string(),
                u8::from(m.hidden).to_string(),
            ];
            let mut note = Vec::new();
            let measure = |ppi: u32| {
                catch_unwind(AssertUnwindSafe(|| edge(&src, p, &outdoc, p, ppi)))
                    .unwrap_or_else(|_| Err("паника рендера".into()))
            };
            // The floor (g): E(source, gs output) by the `ifpdf-render` render; a gs output that it
            // does not draw (for example, the alternate ICCBased Lab of a Separation) by the gs
            // rasters of both sides (`pgmraw`, the mark 'g').
            let floor = |ppi: u32, note: &mut Vec<String>| -> String {
                let Some(g) = gsdoc.as_ref().filter(|_| same_pages) else {
                    note.push("gs: нет выхода или другое число страниц".into());
                    return "?".into();
                };
                match catch_unwind(AssertUnwindSafe(|| edge(&src, p, g, p, ppi))) {
                    Ok(Ok(v)) => v.to_string(),
                    _ => match gs_edge(Path::new(path), &gs_out, p, ppi, gs_dir) {
                        Ok(v) => format!("g{v}"),
                        Err(e) => {
                            note.push(e);
                            "?".into()
                        }
                    },
                }
            };
            if !text {
                row[3] = "-".into();
                writeln!(pages, "{}", row.join("\t")).unwrap();
                continue;
            }
            // A = E(source, ours), B = E(source, gs output), C = E(ours, gs output) by gs rasters,
            // 72 ppi; no raster or different sizes: '?' and a mark.
            let k = ordinal[&p];
            let ras = |r: &Result<(), String>, tag: &str| {
                r.clone().map(|()| rdir.join(format!("{tag}{k}.pgm")))
            };
            let (s_, o_, g_) = (ras(&r_src, "s"), ras(&r_ours, "o"), ras(&r_gs, "g"));
            for (col, x, y) in [(10, &s_, &o_), (11, &s_, &g_), (12, &o_, &g_)] {
                match (x, y) {
                    (Ok(x), Ok(y)) => match pgm_edge(x, y) {
                        Ok(v) => row[col] = v.to_string(),
                        Err(e) => {
                            row[col] = "?".into();
                            note.push(e);
                        }
                    },
                    (Err(e), _) | (_, Err(e)) => {
                        row[col] = "?".into();
                        note.push(e.clone());
                    }
                }
            }
            note.dedup();
            match measure(72) {
                Ok(e) => {
                    row[3] = e.to_string();
                    if e > 2 {
                        row[5] = floor(72, &mut note);
                    }
                }
                Err(e) => {
                    row[3] = "err".into();
                    note.push(e);
                }
            }
            if small {
                match measure(300) {
                    Ok(e) => {
                        row[4] = e.to_string();
                        if e > 4 {
                            row[6] = floor(300, &mut note);
                            if let Ok(v) = gs_edge(&ours, &gs_out, p, 300, gs_dir) {
                                note.push(format!("og300={v}"));
                            }
                        }
                    }
                    Err(e) => {
                        row[4] = "err".into();
                        note.push(e);
                    }
                }
            }
            row[9] = note.iter().map(|n| plain(n)).collect::<Vec<_>>().join(";");
            writeln!(pages, "{}", row.join("\t")).unwrap();
        }
        let _ = std::fs::remove_dir_all(&rdir);
        // The P5 snapshots (item 6): `S155_KEEP=<folder>`: our output and the gs output stay in it.
        if let Some(keep) = std::env::var_os("S155_KEEP") {
            let name = label.replace(['/', ' '], "_");
            let keep = Path::new(&keep);
            let _ = std::fs::copy(&ours, keep.join(format!("{name}.ours.pdf")));
            let _ = std::fs::copy(&gs_out, keep.join(format!("{name}.gs.pdf")));
        }
        let _ = std::fs::remove_file(&gs_out);
        let _ = std::fs::remove_file(&ours);
        writeln!(files, "{group}\t{label}\tok\t{}", f.join("\t")).unwrap();
    }
}
