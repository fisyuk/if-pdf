//! The halftoned 1-bit devices of the gs CLI (brief S1-78 P5b): K2 (`tiffsep1` against gs),
//! K4 (device wiring against gs), K5 (engine only). The pages are built here as
//! `docs/tasks/S1-78/method/s178_p5b/gen_fix.py` writes them for the render pre-check `p5b_pre`:
//! every image's samples are the LCG of `gen_ds.py` (seed 1, restarted per image), no ExtGState
//! in the resources (decision 4). Before the bits of a row, the engine's 8-bit raster of the
//! same family equals gs's on the same page and switches: a difference there is a render
//! difference, not a halftone one.
mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::onebit;
use common::{GS, bin, call, dir, raw, stream_bytes, without_gs};

const MAX_PIXELS: u64 = 1 << 24;

/// The LCG of `gen_ds.py`, seed 1.
fn lcg(n: usize) -> Vec<u8> {
    let mut seed = 1u64;
    (0..n)
        .map(|_| {
            seed = (seed * 1_103_515_245 + 12_345) & 0x7FFF_FFFF;
            (seed >> 23) as u8
        })
        .collect()
}

/// An n × n inline image of `comps` components over a side × side pt square at (x, 0).
fn image(side: u32, x: u32, n: usize, cs: &str, comps: usize) -> String {
    let hex: String = lcg(n * n * comps)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("q {side} 0 0 {side} {x} 0 cm BI /W {n} /H {n} /CS {cs} /BPC 8 /F /AHx ID {hex}> EI Q")
}

/// One page of `w` × `h` pt with `content` and the resource dictionary body `resources`.
fn page(w: u32, h: u32, content: &str, resources: &str) -> Vec<u8> {
    raw(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources 5 0 R /Contents 4 0 R >>"
        )
        .into_bytes(),
        stream_bytes("", content.as_bytes()),
        format!("<< {resources} >>").into_bytes(),
    ])
}

const SPOT: &str = "/ColorSpace << /CS0 [/Separation /SpotA /DeviceCMYK << /FunctionType 2 \
                    /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 0.8 0] /N 1 >>] >>";

/// K2 page `k2_<r>`: 36 × 18 pt, a DeviceCMYK and a Separation `SpotA` image of n × n samples,
/// n = 18·r/72.
fn k2_pdf(r: u32) -> Vec<u8> {
    let n = (18 * r / 72) as usize;
    let content = format!(
        "{} {}",
        image(18, 0, n, "/DeviceCMYK", 4),
        image(18, 18, n, "/CS0", 1)
    );
    page(36, 18, &content, SPOT)
}

/// The K4 page: 48 × 48 pt with one n × n image over it.
fn square_pdf(n: usize, cs: &str, comps: usize) -> Vec<u8> {
    page(48, 48, &image(48, 0, n, cs, comps), "")
}

/// k/255 rounded up to 12 decimals.
fn up12(k: u64) -> String {
    let q = (k * 1_000_000_000_000).div_ceil(255);
    format!("{}.{:012}", q / 1_000_000_000_000, q % 1_000_000_000_000)
}

/// The band page: 48 × 48 pt, four 12 pt gray bands at 32, 96, 160, 224 / 255.
fn bands_pdf() -> Vec<u8> {
    let content: Vec<String> = [32, 96, 160, 224]
        .iter()
        .enumerate()
        .map(|(i, &k)| format!("{} g {} 0 12 48 re f", up12(k), 12 * i))
        .collect();
    page(48, 48, &content.join(" "), "")
}

type Files = BTreeMap<String, Vec<u8>>;

/// A run in the empty folder `run` under `d`: `-q -sDEVICE=<device> <args> -o <output>
/// ../<input>`; the exit code, stderr and the files it wrote.
fn run(
    program: &Path,
    d: &Path,
    run: &str,
    device: &str,
    args: &[&str],
    (input, output): (&str, &str),
) -> (Option<i32>, String, Files) {
    let w = d.join(run);
    let _ = std::fs::remove_dir_all(&w);
    std::fs::create_dir_all(&w).expect("folder");
    let device_arg = format!("-sDEVICE={device}");
    let input = format!("../{input}");
    let mut line = vec!["-q", device_arg.as_str()];
    line.extend_from_slice(args);
    line.extend(["-o", output, input.as_str()]);
    let out = call(program, &line, &w);
    let files = std::fs::read_dir(&w)
        .expect("folder")
        .map(|e| {
            let e = e.expect("entry");
            let name = e.file_name().to_string_lossy().into_owned();
            (name, std::fs::read(e.path()).expect("file"))
        })
        .collect();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        files,
    )
}

/// The files of a run with code 0, output `o.<ext>`.
fn written(program: &Path, d: &Path, device: &str, args: &[&str], input: &str) -> Files {
    let ext = match device {
        "pbmraw" => "pbm",
        "pngmono" | "pngmonod" => "png",
        _ => "tif",
    };
    let output = format!("o.{ext}");
    let name = if program == Path::new(GS) {
        "gs"
    } else {
        "ours"
    };
    let (code, err, files) = run(program, d, name, device, args, (input, &output));
    assert_eq!(
        code,
        Some(0),
        "{program:?} {device} {args:?} {input}: {err}"
    );
    assert!(!files.is_empty(), "{program:?} {device} {args:?}: no file");
    files
}

/// The 8-bit raster of a TIFF file: one sample per pixel (a plate, `tiffgray`) or a CMYK
/// composite.
fn raster8(name: &str, b: &[u8]) -> (u32, u32, Vec<u8>) {
    if onebit::tiff(b).tag(277).unwrap_or(1) == 1 {
        let g = gsref::read::tiff(b, MAX_PIXELS).expect("TIFF plate");
        let ink = match g.ink {
            gsref::Samples::U8(v) => v,
            gsref::Samples::U16(_) => panic!("{name}: 16 bit"),
        };
        (g.width, g.height, ink)
    } else {
        gsref::read::tiff_composite(b, MAX_PIXELS).expect("TIFF composite")
    }
}

/// The 8-bit rasters of a run by file name: width, height, samples.
type Rasters = BTreeMap<String, (u32, u32, Vec<u8>)>;

/// The render pre-check: the engine's 8-bit `device` files equal gs's at tolerance 0; the
/// engine's rasters.
fn pre_check(d: &Path, device: &str, args: &[&str], input: &str) -> Rasters {
    let ours = written(&bin(), d, device, args, input);
    let theirs = written(Path::new(GS), d, device, args, input);
    assert!(
        ours.keys().eq(theirs.keys()),
        "render difference, not a halftone one: {device} {args:?} {input}: files {:?} against gs {:?}",
        ours.keys(),
        theirs.keys()
    );
    for (name, b) in &ours {
        let (a, g) = (raster8(name, b), raster8(name, &theirs[name]));
        let bad = a.2.iter().zip(&g.2).filter(|(x, y)| x != y).count();
        assert!(
            (a.0, a.1) == (g.0, g.1) && bad == 0,
            "render difference, not a halftone one: {device} {args:?} {input} {name}: {:?} against gs {:?}, {bad} samples differ",
            (a.0, a.1),
            (g.0, g.1)
        );
    }
    ours.iter()
        .map(|(name, b)| (name.clone(), raster8(name, b)))
        .collect()
}

/// The 1-bit TIFF files of both programs: the same names, sizes, pixels and `tags`.
/// The data of the first PNG chunk `name` (PNG 3rd ed. §5.3: length, type, data, CRC).
fn png_chunk<'a>(b: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = 8;
    while at + 8 <= b.len() {
        let len = u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        if &b[at + 4..at + 8] == name {
            return b.get(at + 8..at + 8 + len);
        }
        at += 12 + len;
    }
    None
}

fn same_tiffs(ours: &Files, theirs: &Files, tags: &[u16], what: &str) {
    for (name, bad) in tiff_diff(ours, theirs, tags, what) {
        assert!(bad.is_empty(), "{what} {name}: {} pixels differ", bad.len());
    }
}

/// The 1-bit TIFF files of both programs: the same names, sizes and `tags`; the indexes of the
/// differing pixels of every file.
fn tiff_diff(
    ours: &Files,
    theirs: &Files,
    tags: &[u16],
    what: &str,
) -> BTreeMap<String, Vec<usize>> {
    assert!(
        ours.keys().eq(theirs.keys()),
        "{what}: files {:?} against gs {:?}",
        ours.keys(),
        theirs.keys()
    );
    let mut diff = BTreeMap::new();
    for (name, b) in ours {
        let (a, g) = (onebit::tiff(b), onebit::tiff(&theirs[name]));
        let (pa, pg) = (a.pixels(), g.pixels());
        assert_eq!(
            (pa.0, pa.1, pa.2),
            (pg.0, pg.1, pg.2),
            "{what} {name}: size"
        );
        for &tag in tags {
            assert_eq!(
                a.tags.get(&tag),
                g.tags.get(&tag),
                "{what} {name}: tag {tag}"
            );
        }
        let bad =
            pa.3.iter()
                .zip(&pg.3)
                .enumerate()
                .filter(|(_, (x, y))| x != y)
                .map(|(i, _)| i)
                .collect();
        diff.insert(name.clone(), bad);
    }
    diff
}

/// K2 at 800 dpi, coordinator ruling (B): the 8-bit `tiffsep` plates equal gs's, yet the SpotA
/// plate of gs `tiffsep1` is not the 45° screen of its 8-bit plate (cause `TO MEASURE`, FACTS
/// R43). Measured (`measurements.md`, P5b step 4): 25 of 80 000 pixels of `o(SpotA).tif` differ,
/// all where the 8-bit plate has one of six levels. The bound is that measurement; the process
/// plates of the same run stay exact.
const SPOT_800_MAX: usize = 25;
/// The ink levels of the 8-bit SpotA plate where the measured 800 dpi pixels differ: the file
/// samples 135, 165, 190, 195, 225, 235 of the measurement (Photometric 1, ink = 255 − sample).
const SPOT_800_LEVELS: [u8; 6] = [20, 30, 60, 65, 90, 120];

/// K2 at 800 dpi: the process plates exact, the SpotA plate within the bound of ruling (B).
fn spot_800_bound(diff: &BTreeMap<String, Vec<usize>>, plates8: &Rasters) {
    for (name, bad) in diff {
        if name != "o(SpotA).tif" {
            assert!(
                bad.is_empty(),
                "tiffsep1 -r800 {name}: {} pixels differ",
                bad.len()
            );
            continue;
        }
        let ink = &plates8[name].2;
        let mut levels = BTreeMap::<u8, usize>::new();
        for &i in bad {
            *levels.entry(ink[i]).or_default() += 1;
        }
        assert!(
            bad.len() <= SPOT_800_MAX && levels.keys().all(|l| SPOT_800_LEVELS.contains(l)),
            "tiffsep1 -r800 {name}: {} pixels differ (bound {SPOT_800_MAX} on levels \
             {SPOT_800_LEVELS:?}), by 8-bit level {levels:?}",
            bad.len()
        );
    }
}

fn gs_ready(test: &str) -> bool {
    if without_gs(test) {
        return false;
    }
    gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
    true
}

/// K2: `tiffsep1` against gs at 72 (dither on every plate), 300 (four angles and the transfer)
/// and 800 dpi (45° on every plate, no transfer): for C, M, Y, K and SpotA the file names and
/// bits equal gs's, except the SpotA plate at 800 dpi within the bound of ruling (B)
/// (`spot_800_bound`); without `-sCompression` every plate is G4 (259 = 4) and no composite.
#[test]
fn k2_tiffsep1_equals_gs() {
    if !gs_ready("k2_tiffsep1_equals_gs") {
        return;
    }
    let d = dir("p5b-k2");
    for r in [72, 300, 800] {
        let input = format!("k2_{r}.pdf");
        std::fs::write(d.join(&input), k2_pdf(r)).expect("input");
        let res = format!("-r{r}");
        let args = [res.as_str(), "-sCompression=none"];
        let plates8 = pre_check(&d, "tiffsep", &args, &input);
        let ours = written(&bin(), &d, "tiffsep1", &args, &input);
        let theirs = written(Path::new(GS), &d, "tiffsep1", &args, &input);
        assert_eq!(ours.len(), 5, "{res}: {:?}", ours.keys());
        let what = format!("tiffsep1 {res}");
        if r == 800 {
            spot_800_bound(&tiff_diff(&ours, &theirs, &[262, 277], &what), &plates8);
        } else {
            same_tiffs(&ours, &theirs, &[262, 277], &what);
        }
    }
    let ours = written(&bin(), &d, "tiffsep1", &["-r72"], "k2_72.pdf");
    assert_eq!(ours.len(), 5, "{:?}", ours.keys());
    for (name, b) in &ours {
        assert!(name.contains('('), "{name}: a composite file");
        assert_eq!(onebit::tiff(b).tag(259), Some(4), "{name}: G4");
    }
}

/// K4, the CMYK rows: `tiffscaled4 -r144 -dDownScaleFactor=2` on a CMYK image (pre-check
/// `tiff32nc`), and `tiffsep1 -r289.4` on the band page (pre-check `tiffsep`), where the exact
/// r gives a 10 × 10 tile and ⌊r⌋ or round(r) an 8 × 8 one (decision 5).
#[test]
fn k4_cmyk_equals_gs() {
    if !gs_ready("k4_cmyk_equals_gs") {
        return;
    }
    let d = dir("p5b-k4c");
    std::fs::write(d.join("c48.pdf"), square_pdf(96, "/DeviceCMYK", 4)).expect("input");
    std::fs::write(d.join("bands.pdf"), bands_pdf()).expect("input");
    pre_check(&d, "tiff32nc", &["-r144", "-sCompression=none"], "c48.pdf");
    let args = ["-r144", "-dDownScaleFactor=2"];
    let ours = written(&bin(), &d, "tiffscaled4", &args, "c48.pdf");
    let theirs = written(Path::new(GS), &d, "tiffscaled4", &args, "c48.pdf");
    same_tiffs(&ours, &theirs, &[259, 262, 277], "tiffscaled4");
    let tiff = onebit::tiff(&ours["o.tif"]);
    assert_eq!(tiff.pixels().0, 48, "48 × 48");
    assert_eq!(
        (tiff.tag(259), tiff.tag(262), tiff.tag(277)),
        (Some(1), Some(5), Some(4))
    );
    assert!(tiff.tags.contains_key(&34675), "ICC tag");
    let args = ["-r289.4", "-sCompression=none"];
    pre_check(&d, "tiffsep", &args, "bands.pdf");
    let ours = written(&bin(), &d, "tiffsep1", &args, "bands.pdf");
    let theirs = written(Path::new(GS), &d, "tiffsep1", &args, "bands.pdf");
    same_tiffs(&ours, &theirs, &[], "tiffsep1 -r289.4");
}

/// K5, `tiffsep1`: `-dDownScaleFactor=2` at `-r144` writes full size (400 × 200 for 200 × 100
/// pt), as gs (`p5_dev`).
#[test]
fn k5_tiffsep1_full_size() {
    let d = dir("p5b-k5c");
    std::fs::write(
        d.join("p.pdf"),
        page(200, 100, "0 0 0 0.5 k 0 0 100 100 re f", ""),
    )
    .expect("input");
    let args = ["-r144", "-dDownScaleFactor=2", "-sCompression=none"];
    let ours = written(&bin(), &d, "tiffsep1", &args, "p.pdf");
    for (name, b) in &ours {
        let (w, h, _, _) = onebit::tiff(b).pixels();
        assert_eq!((w, h), (400, 200), "{name}");
    }
}

/// K4, the gray rows: `pbmraw -r300` (the dot screen, additive), `pngmono -r72` (inverted
/// polarity, `iCCP`), `pngmonod -r144 -dDownScaleFactor=2` and `tiffscaled -r144
/// -dDownScaleFactor=2 -dMinFeatureSize=2` (the diffusion with N as a sum; pre-check
/// `tiffgray -r144`).
#[test]
fn k4_gray_equals_gs() {
    if !gs_ready("k4_gray_equals_gs") {
        return;
    }
    let d = dir("p5b-k4g");
    for (name, n) in [("g48_72", 48), ("g48", 96), ("g48_300", 200)] {
        std::fs::write(
            d.join(format!("{name}.pdf")),
            square_pdf(n, "/DeviceGray", 1),
        )
        .expect("input");
    }
    let both = |device: &str, args: &[&str], input: &str| {
        (
            written(&bin(), &d, device, args, input),
            written(Path::new(GS), &d, device, args, input),
        )
    };
    let (ours, theirs) = both("pbmraw", &["-r300"], "g48_300.pdf");
    let (a, g) = (onebit::pbm(&ours["o.pbm"]), onebit::pbm(&theirs["o.pbm"]));
    assert_eq!(a.len(), 1, "one image");
    assert_eq!((a[0].0, a[0].1), (g[0].0, g[0].1), "pbmraw size");
    let bad = a[0].2.iter().zip(&g[0].2).filter(|(x, y)| x != y).count();
    assert_eq!(bad, 0, "pbmraw -r300: {bad} pixels differ");
    let (ours, theirs) = both("pngmono", &["-r72"], "g48_72.pdf");
    let (a, g) = (onebit::png(&ours["o.png"]), onebit::png(&theirs["o.png"]));
    assert_eq!((a.0, a.1, a.2, a.3), (g.0, g.1, g.2, g.3), "pngmono IHDR");
    assert!(a.4.iter().any(|c| c == "iCCP"), "pngmono iCCP: {:?}", a.4);
    let bad = a.5.iter().zip(&g.5).filter(|(x, y)| x != y).count();
    assert_eq!(bad, 0, "pngmono -r72: {bad} pixels differ");
    pre_check(&d, "tiffgray", &["-r144", "-sCompression=none"], "g48.pdf");
    let (ours, theirs) = both("pngmonod", &["-r144", "-dDownScaleFactor=2"], "g48.pdf");
    let (a, g) = (onebit::png(&ours["o.png"]), onebit::png(&theirs["o.png"]));
    assert_eq!((a.0, a.1), (48, 48), "pngmonod size");
    assert_eq!((a.0, a.1, a.2, a.3), (g.0, g.1, g.2, g.3), "pngmonod IHDR");
    let phys = |f: &Files| png_chunk(&f["o.png"], b"pHYs").map(<[u8]>::to_vec);
    assert!(phys(&theirs).is_some(), "gs pngmonod pHYs");
    assert_eq!(phys(&ours), phys(&theirs), "pngmonod pHYs (r/N)");
    let bad = a.5.iter().zip(&g.5).filter(|(x, y)| x != y).count();
    assert_eq!(bad, 0, "pngmonod: {bad} pixels differ");
    let args = ["-r144", "-dDownScaleFactor=2", "-dMinFeatureSize=2"];
    let (ours, theirs) = both("tiffscaled", &args, "g48.pdf");
    same_tiffs(&ours, &theirs, &[259, 262, 282], "tiffscaled");
    let tiff = onebit::tiff(&ours["o.tif"]);
    let x = &tiff.tags[&282];
    assert_eq!((tiff.tag(259), tiff.tag(262)), (Some(1), Some(1)));
    assert_eq!(x[0], 72 * x[1], "XResolution 144 / 2");
    assert!(tiff.tags.contains_key(&34675), "ICC tag");
}

/// Two pages of 72 × 36 pt, one content stream.
fn two_pages() -> Vec<u8> {
    raw(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 5 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 5 0 R >>".to_vec(),
        stream_bytes("", b"0.3 g 0 0 50 36 re f"),
    ])
}

/// K5, the gray path: `pbmraw` pages without `%d` follow one another in one file; the print
/// proof goes through the halftone; `-dDownScaleFactor=2` writes full size; on the K4 page at
/// `-r72` `tiffscaled -dMinFeatureSize=3` gives the file of `=2`, which differs from no switch.
#[test]
fn k5_gray_path() {
    let d = dir("p5b-k5g");
    std::fs::write(d.join("two.pdf"), two_pages()).expect("input");
    std::fs::write(
        d.join("p.pdf"),
        page(200, 100, "0.5 g 0 0 100 100 re f", ""),
    )
    .expect("input");
    std::fs::write(d.join("g48_72.pdf"), square_pdf(48, "/DeviceGray", 1)).expect("input");
    let images = onebit::pbm(&written(&bin(), &d, "pbmraw", &[], "two.pdf")["o.pbm"]);
    let sizes: Vec<_> = images.iter().map(|i| (i.0, i.1)).collect();
    assert_eq!(sizes, [(72, 36), (72, 36)], "two P4 images in one file");
    let proof = onebit::pbm(&written(&bin(), &d, "pbmraw", &["-difPDFProof"], "p.pdf")["o.pbm"]);
    assert_eq!(
        (proof.len(), proof[0].0, proof[0].1),
        (1, 200, 100),
        "proof P4"
    );
    let full = written(
        &bin(),
        &d,
        "pbmraw",
        &["-r144", "-dDownScaleFactor=2"],
        "p.pdf",
    );
    let full = onebit::pbm(&full["o.pbm"]);
    assert_eq!((full[0].0, full[0].1), (400, 200), "pbmraw full size");
    let file =
        |args: &[&str]| written(&bin(), &d, "tiffscaled", args, "g48_72.pdf")["o.tif"].clone();
    let two = file(&["-r72", "-dMinFeatureSize=2"]);
    assert_eq!(file(&["-r72", "-dMinFeatureSize=3"]), two, "M = 3 as M = 2");
    assert_ne!(file(&["-r72"]), two, "M = 2 changes this page");
}

/// U2 of brief S1-136 P1 (D1, D2), engine only: one 16 × 16 dither tile (a 16 × 16 pt page at
/// `-r72` on `pngmono`, 1 = white). The white pixels are the level k = ⌊n·257 / 32761⌋ of
/// `research/35` §1.5, n = ⌊w/2⌋ − ⌊w/8192⌋: a solid `0.5 g` fill goes by its 16-bit colour
/// (u = 32767, n = 16380, k = 128); a composed page, an image and a shading go by their 8-bit
/// sample 127 (w = 257·127, n = 16316, k = 127).
#[test]
fn k6_screen_takes_16_bits() {
    let d = dir("s1136-k6");
    let pages = [
        // (a) a solid fill: the 16-bit level.
        ("a", "0.5 g 0 0 16 16 re f", "", 128),
        // (b) the same on a page the render composes for gs: its 8-bit composite.
        (
            "b",
            "/A gs 0.5 g 0 0 16 16 re f",
            "/ExtGState << /A << /Type /ExtGState /BM /Multiply >> >>",
            127,
        ),
        // (c) an 8-bit image, sample 255 by `/Decode [0 0.5]`: its 8-bit sample.
        (
            "c",
            "q 16 0 0 16 0 0 cm BI /W 1 /H 1 /CS /DeviceGray /BPC 8 /Decode [0 0.5] /F /AHx ID ff> EI Q",
            "",
            127,
        ),
        // (d) the solid pieces of an axial shading of 0.5: the 8-bit sample.
        (
            "d",
            "/S0 sh",
            "/Shading << /S0 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 16 0] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [0.5] /C1 [0.5] /N 1 >> \
             /Extend [true true] >> >>",
            127,
        ),
    ];
    for (name, content, resources, white) in pages {
        let input = format!("{name}.pdf");
        std::fs::write(d.join(&input), page(16, 16, content, resources)).expect("input");
        let png = onebit::png(&written(&bin(), &d, "pngmono", &["-r72"], &input)["o.png"]);
        assert_eq!((png.0, png.1), (16, 16), "({name}) one tile");
        let count = png.5.iter().filter(|&&bit| bit == 1).count();
        assert_eq!(count, white, "({name}) white pixels");
    }
}
