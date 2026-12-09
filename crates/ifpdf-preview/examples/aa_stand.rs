//! Stand of the antialiased preview on the corpus (brief S1-21, A5, Z5).
//!
//! `cargo run --release -p ifpdf-preview --example aa_stand -- --list <L> --out <O.tsv> [--dpi 72]`
//! — a list line: path, label (empty), page (as the census `examples/census`). Profiles —
//! `crates/ifpdf-color/profiles/gsref.txt`; gs — one process, the `gsref` cache of the main copy
//! (or `PDFE_GSREF_CACHE`).
//!
//! Per page:
//! 1. our own preview with antialiasing (k = 4) and our own plates at k × dpi;
//! 2. the class of our plates at k × dpi against `tiffsep` at k × dpi (`gsref::compare`);
//! 3. the exact check R6 item 1: our composite against the same path from the `tiffsep` plates at k
//!    × dpi (averaging, the composite by `%%SeparationColor`) — by composite classes; the class is
//!    not worse than the class of plates;
//! 4. the class 'antialiasing edge' against `tiffsep` and `png16m -dOverprint=/simulate` with
//!    `-dGraphicsAlphaBits=4 -dTextAlphaBits=4`; a real pixel of ours in `png16m` is accepted if in
//!    the same place a real one is also in gs against itself (sRGB of its composite `tiffsep` AA4
//!    against its `png16m` AA4; M2); a sign test — by count (M1).
//!
//! Report lines — without spot ink names and `/Info` lines: path, page, numbers and totals.

#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use common::{Set, cache, to_gsref};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_plates::{Equivalent, composite_row8};
use ifpdf_preview::{PreviewOptions, block_average, preview};
use ifpdf_render::{Bits, render};

const FULL: u16 = 32760;

/// The reference recipe of the preview: the set's profiles and the engine's map of non-embedded
/// fonts for all devices — `png16m` has none by default (Hayro base, S1-13), and the preview draws
/// non-embedded fonts by it (`crates/ifpdf-content/data/fontmap.txt`).
fn recipe(device: gsref::Device, dpi: u32) -> gsref::Recipe {
    let mut r = gsref::Recipe::new(device, dpi);
    r.profiles = Some(Set::Gsref.recipe());
    r.fonts = true;
    r
}

fn u8_ink(plane: &gsref::Plane) -> Option<&[u8]> {
    match &plane.ink {
        gsref::Samples::U8(v) => Some(v),
        gsref::Samples::U16(_) => None,
    }
}

/// The same path from the `tiffsep` plates at k × dpi: averaging and the composite.
fn from_plates(k_raster: &gsref::Rendered, k: u8, w: u32, h: u32) -> Option<Vec<u8>> {
    let colors = &k_raster.composite.as_ref()?.colors;
    let process = [b"Cyan".as_slice(), b"Magenta", b"Yellow", b"Black"];
    let mut spots = colors.iter();
    let mut averaged = Vec::new();
    for plate in &k_raster.plates {
        let e = match process.iter().position(|p| *p == plate.name.as_slice()) {
            Some(c) => {
                let mut e = [0; 4];
                e[c] = FULL;
                e
            }
            None => *spots.next()?,
        };
        let ink = u8_ink(plate)?;
        averaged.push((
            block_average(ink, k_raster.width, k_raster.height, k, w, h),
            Equivalent(e),
        ));
    }
    let row = w as usize;
    let mut cmyk = vec![0u8; 4 * row * h as usize];
    if row == 0 {
        return Some(cmyk);
    }
    for (y, out) in cmyk.chunks_exact_mut(4 * row).enumerate() {
        let rows: Vec<(&[u8], Equivalent)> = averaged
            .iter()
            .map(|(p, e)| (&p[y * row..(y + 1) * row], *e))
            .collect();
        composite_row8(&rows, out);
    }
    Some(cmyk)
}

/// The RGB of the reference by pixels (the `gsref` plane is 255 − v, `gsref::read::png`).
fn interleave(r: &gsref::Rendered) -> Option<Vec<u8>> {
    let planes = r.rgb.as_ref()?;
    let (a, b, c) = (
        u8_ink(planes.first()?)?,
        u8_ink(planes.get(1)?)?,
        u8_ink(planes.get(2)?)?,
    );
    Some(
        a.iter()
            .zip(b)
            .zip(c)
            .flat_map(|((r, g), b)| [255 - r, 255 - g, 255 - b])
            .collect(),
    )
}

fn composite_only(w: u32, h: u32, cmyk: Vec<u8>) -> gsref::Rendered {
    gsref::Rendered {
        width: w,
        height: h,
        bits: gsref::Bits::Eight,
        plates: Vec::new(),
        rgb: None,
        composite: Some(gsref::Composite {
            width: w,
            height: h,
            cmyk,
            colors: Vec::new(),
        }),
    }
}

fn aa_cell(r: &gsref::AaResult) -> String {
    let first: Vec<String> = r
        .first_real(4)
        .iter()
        .map(|(x, y, d)| format!("{x},{y}:{d}"))
        .collect();
    let s = &r.sign;
    let group = s
        .first_failed
        .first()
        .map(|g| {
            format!(
                " ({},{})-({},{}) +{}/-{}",
                g.x0, g.y0, g.x1, g.y1, g.plus, g.minus
            )
        })
        .unwrap_or_default();
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t+{}/-{}{} групп {} провал {}{group}",
        r.verdict().code(),
        r.diff,
        r.edge,
        r.inside,
        r.real,
        r.real_maxd,
        first.join(" "),
        r.excused,
        s.plus,
        s.minus,
        if s.whole_fails { " перекос" } else { "" },
        s.groups,
        s.failed
    )
}

fn page_row(path: &str, number: usize, dpi: u32) -> Result<String, String> {
    let data = std::fs::read(path).map_err(|e| format!("io: {e}"))?;
    let doc = Document::open(Bytes::from(data.clone()), &Limits::default())
        .map_err(|e| format!("open: {}", e.code()))?;
    let page = doc
        .page(number)
        .ok_or("страницы нет")?
        .map_err(|e| format!("page: {}", e.code()))?;
    let mut options = common::gs_options(dpi);
    options.profiles = Set::Gsref.render();
    let o = PreviewOptions {
        render: options.clone(),
        antialias: true,
        transparent: false,
    };
    let started = Instant::now();
    let p = preview(&doc, &page, &o).map_err(|e| format!("preview: {}", e.code()))?;
    let preview_ms = started.elapsed().as_millis();
    let (w, h, k) = (p.width, p.height, p.k);
    let mut kopt = options.clone();
    kopt.dpi = dpi * u32::from(k);
    kopt.bits = Bits::Eight;
    let own_k = render(&doc, &page, &kopt).map_err(|e| format!("render k: {}", e.code()))?;
    let own_k = to_gsref(&own_k.plates);
    drop(doc);

    let cache = cache();
    let input = gsref::Input {
        path: PathBuf::from(path),
        label: None,
        sha256: gsref::sha256(&data),
        tags: Vec::new(),
    };
    let reference = |r: &gsref::Recipe| {
        gsref::reference_full(&cache, &input, number as u32, r)
            .map(|(rendered, _)| rendered)
            .map_err(|e| format!("gs: {e:?}"))
    };
    let t = gsref::Thresholds::default();
    let k_raster = reference(&recipe(gsref::Device::Tiffsep, kopt.dpi))?;
    let plates = gsref::compare(&own_k, &k_raster, &t).verdict();
    let path_cmyk = from_plates(&k_raster, k, w, h).ok_or("the path from the tiffsep plates")?;
    let composite = gsref::compare(
        &composite_only(w, h, p.cmyk.clone()),
        &composite_only(w, h, path_cmyk),
        &t,
    )
    .verdict();
    let mut aa = recipe(gsref::Device::Tiffsep, dpi);
    aa.aa = 4;
    let tiffsep_aa = reference(&aa)?;
    let theirs = tiffsep_aa
        .composite
        .as_ref()
        .ok_or("tiffsep AA composite")?;
    let thresholds = gsref::AaThresholds::default();
    let on_cmyk = gsref::compare_aa(
        (&p.cmyk, w, h),
        (&theirs.cmyk, theirs.width, theirs.height),
        4,
        &thresholds,
    );
    let mut sim = recipe(gsref::Device::Png16m, dpi);
    sim.aa = 4;
    sim.simulate = true;
    let png = reference(&sim)?;
    let on_rgb = gsref::compare_aa(
        (&p.rgb, w, h),
        (
            &interleave(&png).ok_or("RGB png16m")?,
            png.width,
            png.height,
        ),
        3,
        &thresholds,
    );
    // gs against itself: sRGB of the `tiffsep` composite AA 4 against `png16m /simulate` AA 4
    // (Z4b).
    let srgb = ifpdf_preview::srgb_from_composite(&theirs.cmyk, &options.profiles)
        .map_err(|e| format!("sRGB: {}", e.code()))?;
    let png_rgb = interleave(&png).ok_or("RGB png16m")?;
    let gs_self = gsref::compare_aa(
        (&srgb, theirs.width, theirs.height),
        (&png_rgb, png.width, png.height),
        3,
        &thresholds,
    );
    // Our real pixel is accepted only if in the same place a real one is also in gs against itself
    // (decision of the coordinator M2).
    let on_rgb = on_rgb.excuse(&gs_self);
    // Info: for how many of the remaining real ones gs against itself differs in the same place too
    // (any class) and by how much.
    let (mut there, mut there_max) = (0u64, 0u32);
    for &(x, y, _) in &on_rgb.real_at {
        let i = 3 * (y as usize * theirs.width as usize + x as usize);
        let d = (0..3)
            .map(|c| {
                let a = srgb.get(i + c).copied().unwrap_or(0);
                let b = png_rgb.get(i + c).copied().unwrap_or(0);
                u32::from(a.abs_diff(b))
            })
            .max()
            .unwrap_or(0);
        if d > 0 {
            there += 1;
            there_max = there_max.max(d);
        }
    }
    let mut row = String::new();
    let _ = write!(
        row,
        "{path}\t{number}\t{k}\t{w}x{h}\t{preview_ms}\t{}\t{}\t{}\t{}\t{}\t{}\t{there} до \
         {there_max}",
        plates.code(),
        composite.code(),
        if composite >= plates { "ok" } else { "worse" },
        aa_cell(&on_cmyk),
        aa_cell(&on_rgb),
        gs_self.verdict().code()
    );
    Ok(row)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |key: &str| {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let (Some(list), Some(out)) = (value("--list"), value("--out")) else {
        eprintln!("--list and --out are required");
        return ExitCode::from(2);
    };
    let dpi: u32 = value("--dpi").and_then(|d| d.parse().ok()).unwrap_or(72);
    let text = match std::fs::read_to_string(&list) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("{list}: {e}");
            return ExitCode::from(2);
        }
    };
    let mut report = String::from(
        "# путь\tстраница\tk\tразмер\tпревью, мс\tпластины k×dpi\tкомпозит против пути\t\
         не хуже\tAA tiffsep: итог\tотличий\tкрай\tвнутри\tнастоящих\tнаибольшая\tпервые\t\
         принято\tзнак\tAA png16m: итог\tотличий\tкрай\tвнутри\tнастоящих\tнаибольшая\t\
         первые\tпринято (gs против себя)\tзнак\t\
         gs против себя (png16m)\tоставшиеся настоящие png16m, где gs против себя тоже \
         отличается\tпризнаки\n",
    );
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let (Some(path), Some(number)) = (
            cols.first(),
            cols.get(2).and_then(|n| n.parse::<usize>().ok()),
        ) else {
            eprintln!("list line: {line}");
            return ExitCode::from(2);
        };
        let tags = cols.get(3).copied().unwrap_or_default();
        let row = match page_row(path, number, dpi) {
            Ok(row) => format!("{row}\t{tags}"),
            Err(e) => format!("{path}\t{number}\tошибка\t{e}\t{tags}"),
        };
        eprintln!("{row}");
        report.push_str(&row);
        report.push('\n');
    }
    if let Err(e) = std::fs::write(&out, report) {
        eprintln!("{out}: {e}");
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}
