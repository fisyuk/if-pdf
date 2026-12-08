//! A5 (brief S1-16): the `separate` API (`Separate::run`; brief S1-46, R3) over the ready pages of
//! the corpus (the `gsref` list: path, label, pages, flags, sha256). The sets — `tiff` 8 bit and
//! `png` 16 bit at every `--dpi` resolution. Checks:
//! - without `render.not_ready` and panics (any error — an 'error' line);
//! - the decompressed plates (`gsref` readers) equal the hashes of `ifpdf_render::render` with the
//!   same `Options`, names — by R5 (spot inks — `p<N>s<k>(<ink>)`);
//! - the `tiff` 8-bit composite = `tiff_composite` of the same plates and their `Plane::equivalent`
//!   (step 4);
//! - the spot ink equivalents (step 4): `Plane::equivalent` of the render in 'draft' (spot inks and
//!   equivalents do not depend on what is not ready: they are from the census) = the numbers of
//!   `%%SeparationColor` of the `tiffsep` reference at 72 dpi (the recipe with `--profiles` — the
//!   set `gsref.txt`, the `gsref` cache; on a cache miss gs builds the reference itself, one
//!   process) — the set line `equiv`; unequal with `pdf.by_standard` of the function rules S1–S5 in
//!   the page render — the result `by_standard` ('the standard is stronger than gs', S1-15), not an
//!   error; other `pdf.by_standard` do not change the equivalent, an inequality with them is
//!   `differ`;
//! - the time of an API call per run (the document is opened beforehand).
//!
//! `--equivalents-only` — only the `equiv` lines, without the operation: for pages with spot inks
//! outside the list of ready ones.
//!
//! ```sh
//! cargo run --release -p ifpdf-separate --example corpus -- \
//!     --dpi 72,300 corpus-private/s115/ready.tsv > corpus-private/s116/corpus-op.tsv
//! ```
//!
//! The output carries the label of the list line, if there is one, otherwise the path; `/Info` and
//! spot ink names — no. The exit code is 1 if at least one page did not pass.

use std::path::Path;
use std::time::Instant;

use ifpdf_host::{HostFile, MemorySink, OutputSink, Resources, SinkKind};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_plates::{Equivalent, Ink, TiffCompression, tiff_composite};
use ifpdf_render::{Bits, Options, Plates, Samples, render};
use ifpdf_separate::{Separate, names};

const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

fn plane_hash(width: u32, height: u32, bits: Bits, name: &[u8], ink: gsref::Samples) -> [u8; 32] {
    let bits = match bits {
        Bits::Eight => gsref::Bits::Eight,
        Bits::Sixteen => gsref::Bits::Sixteen,
    };
    gsref::plane_hash(
        width,
        height,
        bits,
        &gsref::Plane {
            name: name.to_vec(),
            ink,
        },
    )
}

/// Plate file names by R5 (prefix `p`).
fn plate_files(plates: &Plates, page: u32, ext: &str) -> Vec<String> {
    let mut k = 0;
    plates
        .planes
        .iter()
        .map(|plane| {
            let record = names::ink(plane.name.as_bytes());
            if PROCESS.contains(&record.as_str()) {
                names::process("p", page, &record, ext)
            } else {
                k += 1;
                names::spot("p", page, k, &record, ext)
            }
        })
        .collect()
}

/// A sink into memory with the order of file creation.
#[derive(Default)]
struct Files {
    sink: MemorySink,
    names: std::sync::Mutex<Vec<String>>,
}

impl Files {
    /// Committed files: name, bytes.
    fn take(&self) -> Vec<(String, Vec<u8>)> {
        let names = self.names.lock().expect("names");
        names
            .iter()
            .map(|name| (name.clone(), self.sink.take(name).unwrap_or_default()))
            .collect()
    }
}

impl OutputSink for Files {
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, ifpdf_host::Error> {
        self.names.lock().expect("names").push(name.to_string());
        self.sink.create(name)
    }

    fn kind(&self) -> SinkKind {
        SinkKind::Memory
    }
}

/// The result of a call: files or an API error.
type Outcome = Result<Vec<(String, Vec<u8>)>, ifpdf_separate::Error>;

/// The API plates and composite against the render: `None` — equal, otherwise the reason (without
/// ink names).
fn compare(
    run: &Outcome,
    doc: &Document,
    page: u32,
    dpi: u32,
    bits: Bits,
    ext: &str,
) -> Option<String> {
    let outputs = match run {
        Ok(outputs) => outputs,
        Err(error) => return Some(format!("{}: {}", error.code, error.text)),
    };
    let page_ref = match doc.page(page as usize) {
        Some(Ok(page_ref)) => page_ref,
        Some(Err(error)) => return Some(format!("page: {}", error.kind.code())),
        None => return Some("нет страницы".into()),
    };
    let mut options = Options::new(dpi);
    options.bits = bits;
    let plates = match render(doc, &page_ref, &options) {
        Ok(rendered) => rendered.plates,
        Err(error) => return Some(format!("рендер: {}", error.code())),
    };
    for (k, (plane, name)) in plates
        .planes
        .iter()
        .zip(plate_files(&plates, page, ext))
        .enumerate()
    {
        let Some((_, bytes)) = outputs.iter().find(|(file, _)| *file == name) else {
            return Some(format!("no plate file {k}"));
        };
        let (width, height, ink) = if ext == "tif" {
            match gsref::read::tiff(bytes, 1 << 34) {
                Ok(gray) => (gray.width, gray.height, gray.ink),
                Err(error) => return Some(format!("пластина {k}: {:?}", error.kind)),
            }
        } else {
            match gsref::read::png(bytes, 1 << 34) {
                Ok(gsref::read::PngImage::Gray(gray)) => (gray.width, gray.height, gray.ink),
                _ => return Some(format!("plate {k}: the PNG is not readable")),
            }
        };
        let own = match &plane.samples {
            Samples::U8(v) => gsref::Samples::U8(v.clone()),
            Samples::U16(v) => gsref::Samples::U16(v.clone()),
        };
        let want = plane_hash(
            plates.width,
            plates.height,
            bits,
            plane.name.as_bytes(),
            own,
        );
        if (width, height) != (plates.width, plates.height)
            || plane_hash(width, height, bits, plane.name.as_bytes(), ink) != want
        {
            return Some(format!("plate {k}: not equal to the render"));
        }
    }
    if bits == Bits::Eight {
        let mut inks = Vec::with_capacity(plates.planes.len());
        for plane in &plates.planes {
            match (&plane.samples, plane.equivalent) {
                (Samples::U8(v), Some(e)) => inks.push((Ink::U8(v), Equivalent(e))),
                _ => return Some("a plate without an equivalent".into()),
            }
        }
        let want = match tiff_composite(
            plates.width,
            plates.height,
            &inks,
            dpi,
            TiffCompression::Lzw,
            u64::MAX,
        ) {
            Ok(want) => want,
            Err(error) => return Some(format!("tiff_composite: {error:?}")),
        };
        let file = names::composite("p", page);
        match outputs.iter().find(|(name, _)| *name == file) {
            Some((_, bytes)) if *bytes == want => {}
            Some(_) => return Some("композит не равен tiff_composite пластин".into()),
            None => return Some("нет композита".into()),
        }
    }
    None
}

/// The result of comparing the page equivalents with `%%SeparationColor`.
enum Equiv {
    /// No spot inks.
    NoSpots,
    /// n spot inks, all equal.
    Equal(usize),
    /// Not equal: a reason without ink names.
    Differ(String),
    /// Not equal, the page render has `pdf.by_standard` of the function rules S1–S5 of S1-15 (only
    /// they change the equivalent; diff review of step 4, item 3): the reason.
    ByStandard(String),
    /// No reference (the `gsref` code).
    NoReference(String),
}

/// The text of `pdf.by_standard` of the function rules S1–S5 (`ifpdf_color::function::Quirks`): the
/// type 3 boundary, `/Encode` of type 0 at `/Order 3`, `/Domain` and `/Range`, Boolean `not`. The
/// other 'by the standard' rules (Indexed, OPM, OP, images) do not change the equivalent.
fn function_rule(text: &str) -> bool {
    use ifpdf_color::function::Quirks;
    [
        Quirks::ORDER3_ENCODE,
        Quirks::BOUNDARY,
        Quirks::DOMAIN4,
        Quirks::RANGE,
        Quirks::NOT_BOOL,
    ]
    .iter()
    .filter_map(|quirk| quirk.warning())
    .any(|(code, rule)| code == ifpdf_color::BY_STANDARD && rule == text)
}

fn equivalents(
    cache: &gsref::Cache,
    row: &gsref::inputs::Row,
    bytes: &[u8],
    doc: &Document,
    page: u32,
) -> Equiv {
    let Some(Ok(page_ref)) = doc.page(page as usize) else {
        return Equiv::NoReference("page".into());
    };
    let mut options = Options::new(72);
    // The comparison with gs is in the gs setup (brief S1-50, part 1, 'Infrastructure' (b)).
    options.bpc = true;
    options.draft = true;
    let (plates, by_standard) = match render(doc, &page_ref, &options) {
        Ok(rendered) => {
            let by_standard = rendered
                .warnings
                .iter()
                .any(|w| w.code == ifpdf_color::BY_STANDARD && function_rule(&w.text));
            (rendered.plates, by_standard)
        }
        Err(error) => return Equiv::NoReference(error.code().into()),
    };
    let ours: Vec<(&[u8], Option<[u16; 4]>)> = plates
        .planes
        .iter()
        .skip(4)
        .map(|p| (p.name.as_bytes(), p.equivalent))
        .collect();
    if ours.is_empty() {
        return Equiv::NoSpots;
    }
    let input = gsref::Input {
        path: row.path.clone(),
        label: row.label.clone(),
        sha256: gsref::sha256(bytes),
        tags: row.tags.clone(),
    };
    let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 72);
    let list = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-color/profiles/gsref.txt");
    recipe.profiles = Some(gsref::Profiles::load(&list).expect("profiles gsref.txt"));
    let reference = match gsref::reference_full(cache, &input, page, &recipe) {
        Ok((reference, _)) => reference,
        Err(error) => return Equiv::NoReference(format!("{error:?}")),
    };
    let Some(composite) = &reference.composite else {
        return Equiv::NoReference("нет композита".into());
    };
    let theirs: Vec<(&[u8], Option<[u16; 4]>)> = reference
        .plates
        .iter()
        .skip(4)
        .zip(&composite.colors)
        .map(|(p, c)| (p.name.as_slice(), Some(*c)))
        .collect();
    if ours == theirs {
        Equiv::Equal(ours.len())
    } else {
        let differ = ours.iter().zip(&theirs).filter(|(a, b)| a != b).count();
        let why = format!(
            "spot inks {} and {}, not equal {differ}",
            ours.len(),
            theirs.len()
        );
        if by_standard {
            Equiv::ByStandard(why)
        } else {
            Equiv::Differ(why)
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut dpis = vec![72u32, 300];
    let mut list = None;
    let mut only_equivalents = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--equivalents-only" => only_equivalents = true,
            "--dpi" => {
                let value = it.next().expect("--dpi N,N");
                dpis = value.split(',').map(|v| v.parse().expect("dpi")).collect();
            }
            other => list = Some(other.to_string()),
        }
    }
    let list = list.expect("list of pages");
    let text = std::fs::read_to_string(&list).expect("list");
    let rows =
        gsref::inputs::parse_list(&text, Path::new(&list).parent().unwrap_or(Path::new(".")))
            .expect("parsing the list");
    let root = gsref::cli::cache_root(None).expect("cache root");
    let cache = gsref::Cache::open(
        &root,
        Path::new("/opt/homebrew/bin/gs"),
        gsref::Options::default(),
    )
    .expect("gsref cache");
    let engine = Separate::default();
    let sets = [
        ("tiff", 8u32, Bits::Eight, "tif"),
        ("png", 16, Bits::Sixteen, "png"),
    ];
    println!(
        "# A5 S1-16: separate over ready pages — set, dpi, result, operation ms; the set equiv — spot ink equivalents against %%SeparationColor (72 dpi)"
    );
    println!("label or path\tpage\tset\tdpi\tresult\tms");
    let mut failed = 0;
    let mut total = 0;
    let (mut spot_pages, mut equiv_equal, mut equiv_differ, mut equiv_missing) = (0, 0, 0, 0);
    let mut equiv_standard = 0;
    let mut millis: Vec<f64> = Vec::new();
    for row in &rows {
        let bytes = std::fs::read(&row.path).expect("list file");
        let doc = Document::open(Bytes::from(bytes.clone()), &Limits::default()).expect("PDF");
        let name = row
            .label
            .clone()
            .unwrap_or_else(|| row.path.display().to_string());
        for &page in &row.pages {
            let sets = if only_equivalents { &[][..] } else { &sets[..] };
            for &(format, bits_number, bits, ext) in sets {
                for &dpi in &dpis {
                    let options = ifpdf_separate::Options {
                        pages: Some(vec![page]),
                        dpi,
                        format: match format {
                            "png" => ifpdf_separate::Format::Png,
                            _ => ifpdf_separate::Format::Tiff,
                        },
                        bits: match bits {
                            Bits::Eight => ifpdf_separate::Bits::Eight,
                            Bits::Sixteen => ifpdf_separate::Bits::Sixteen,
                        },
                        composite: bits == Bits::Eight,
                        ..Default::default()
                    };
                    let started = Instant::now();
                    let files = Files::default();
                    let run = engine
                        .run(&doc, &options, &files, Resources::default())
                        .map(|_| files.take());
                    let ms = started.elapsed().as_secs_f64() * 1000.0;
                    let verdict = compare(&run, &doc, page, dpi, bits, ext);
                    total += 1;
                    millis.push(ms);
                    let result = match &verdict {
                        None => "equal".to_string(),
                        Some(why) => {
                            failed += 1;
                            format!("error: {why}")
                        }
                    };
                    println!("{name}\t{page}\t{format}{bits_number}\t{dpi}\t{result}\t{ms:.1}");
                }
            }
            let result = match equivalents(&cache, row, &bytes, &doc, page) {
                Equiv::NoSpots => "no_spots".to_string(),
                Equiv::Equal(n) => {
                    spot_pages += 1;
                    equiv_equal += 1;
                    format!("equal {n}")
                }
                Equiv::Differ(why) => {
                    spot_pages += 1;
                    equiv_differ += 1;
                    format!("differ: {why}")
                }
                Equiv::ByStandard(why) => {
                    spot_pages += 1;
                    equiv_standard += 1;
                    format!("by_standard: {why}")
                }
                Equiv::NoReference(code) => {
                    equiv_missing += 1;
                    format!("no_reference: {code}")
                }
            };
            println!("{name}\t{page}\tequiv\t72\t{result}\t-");
        }
    }
    millis.sort_by(f64::total_cmp);
    let median = millis.get(millis.len() / 2).copied().unwrap_or(0.0);
    let max = millis.last().copied().unwrap_or(0.0);
    eprintln!(
        "A5 corpus: runs {total}, equal to the render {}, errors {failed}; ms per run: median {median:.1}, largest {max:.1}; equivalents: pages with spot inks {spot_pages}, equal {equiv_equal}, by the standard {equiv_standard}, not equal {equiv_differ}, without a reference {equiv_missing}",
        total - failed
    );
    if failed > 0 || equiv_differ > 0 {
        std::process::exit(1);
    }
}
