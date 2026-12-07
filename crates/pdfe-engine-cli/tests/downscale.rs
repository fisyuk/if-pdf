//! `-dDownScaleFactor`, `tiffscaled32` and `-sNupControl` of the gs CLI (brief S1-78 П2б).
//! К1: equal to gs, an external program, as in `geometry.rs`; К3 (CLI): resolution tags;
//! К4: the CLI rules. The averaging itself against the engine's own N = 1 plates is К2 of
//! `pdfe-separate/tests/downscale.rs`.
mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{GS, bin, boxed, call, dir, psd_1005, raw, stream_bytes, tiff_resolution, without_gs};

/// Process fills of 0.2 steps (their N = 1 rasters equal gs, `measurements.md`, "П2б,
/// executor") on a 73 × 37 pt page; edges off the 2, 3 and 8 pixel grid at `-r72`.
fn fills_pdf() -> Vec<u8> {
    boxed(
        0.0,
        0.0,
        73.0,
        37.0,
        "",
        Some(
            "0 0 0 1 k 0 0 73 37 re f 0.2 0.6 0 0 k 5 3 41 19 re f \
             0 0.4 0.8 0 k 50 11 13 13 re f 1 0 0 0 k 0 31 7 6 re f",
        ),
    )
}

/// 73 × 37 pt: process fills and a Separation `/Orange` fill over both of them.
fn spot_pdf() -> Vec<u8> {
    raw(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 73 37] /Resources << /ColorSpace \
          << /CS0 [/Separation /Orange /DeviceCMYK 5 0 R] >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream_bytes(
            "",
            b"0.2 0.4 0 0 k 3 5 40 20 re f 0 0 0.6 0 k 30 1 25 11 re f \
              /CS0 cs 0.6 scn 21 9 37 21 re f",
        ),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 0.8 0] /N 1 >>".to_vec(),
    ])
}

/// The inputs, written into `d`.
fn inputs(d: &Path) {
    std::fs::write(d.join("fills.pdf"), fills_pdf()).expect("input");
    std::fs::write(d.join("spot.pdf"), spot_pdf()).expect("input");
}

/// Output name of a device.
fn out_name(device: &str) -> &'static str {
    match device {
        "psdcmyk" | "psdcmyk16" => "o.psd",
        "jpegcmyk" => "o.jpg",
        "pamcmyk32" => "o.pam",
        "inkcov" | "ink_cov" => "o.txt",
        _ => "o.tif",
    }
}

/// A run in the empty folder `run` under `d`: `-q -sDEVICE=<device> <args> -o <name>
/// ../<input>`; the exit code, stderr and the files it wrote.
fn run(
    program: &Path,
    d: &Path,
    run: &str,
    device: &str,
    args: &[&str],
    input: &str,
) -> (Option<i32>, String, BTreeMap<String, Vec<u8>>) {
    run_to(program, d, run, device, args, input, out_name(device))
}

/// [`run`] with the output name `output`.
fn run_to(
    program: &Path,
    d: &Path,
    run: &str,
    device: &str,
    args: &[&str],
    input: &str,
    output: &str,
) -> (Option<i32>, String, BTreeMap<String, Vec<u8>>) {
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

/// The files of a run with code 0.
fn written(
    program: &Path,
    d: &Path,
    name: &str,
    device: &str,
    args: &[&str],
    input: &str,
) -> BTreeMap<String, Vec<u8>> {
    let (code, err, files) = run(program, d, name, device, args, input);
    assert_eq!(
        code,
        Some(0),
        "{program:?} {device} {args:?} {input}: {err}"
    );
    assert!(
        !files.is_empty(),
        "{program:?} {device} {args:?} {input}: no file"
    );
    files
}

/// Code 1 with `code` in stderr, nothing written.
fn refused(d: &Path, device: &str, args: &[&str], code: &str) {
    let (status, err, files) = run(&bin(), d, "refused", device, args, "fills.pdf");
    assert_eq!(status, Some(1), "{device} {args:?}: {err}");
    assert!(err.contains(code), "{device} {args:?}: {err}");
    assert!(files.is_empty(), "{device} {args:?}: {:?}", files.keys());
}

const MAX_PIXELS: u64 = 1 << 24;

/// Decoded file: width, height, channel names (PSD), samples of all channels.
type Decoded = (u32, u32, Vec<Vec<u8>>, Vec<u16>);

fn wide(s: &gsref::Samples) -> Vec<u16> {
    match s {
        gsref::Samples::U8(v) => v.iter().map(|&x| u16::from(x)).collect(),
        gsref::Samples::U16(v) => v.clone(),
    }
}

/// Size and samples of a TIFF composite, a TIFF plate (name with `(`) or a PSD file.
fn decoded(name: &str, b: &[u8]) -> Decoded {
    if name.ends_with(".psd") {
        let p = gsref::read::psd(b, MAX_PIXELS).expect("PSD");
        let names = p.channels.iter().map(|(n, _)| n.clone()).collect();
        let samples = p.channels.iter().flat_map(|(_, s)| wide(s)).collect();
        (p.width, p.height, names, samples)
    } else if name.contains('(') {
        let g = gsref::read::tiff(b, MAX_PIXELS).expect("TIFF plate");
        (g.width, g.height, Vec::new(), wide(&g.ink))
    } else {
        let (w, h, data) = gsref::read::tiff_composite(b, MAX_PIXELS).expect("TIFF composite");
        (w, h, Vec::new(), data.into_iter().map(u16::from).collect())
    }
}

/// Our files against gs files: the same names, sizes and decoded samples; `None` if equal,
/// else what differs.
fn differs(ours: &BTreeMap<String, Vec<u8>>, theirs: &BTreeMap<String, Vec<u8>>) -> Option<String> {
    if ours.keys().ne(theirs.keys()) {
        return Some(format!(
            "files {:?} against gs {:?}",
            ours.keys(),
            theirs.keys()
        ));
    }
    for (name, b) in ours {
        let (a, g) = (decoded(name, b), decoded(name, &theirs[name]));
        if (a.0, a.1, &a.2) != (g.0, g.1, &g.2) {
            return Some(format!(
                "{name}: {:?} against gs {:?}",
                (a.0, a.1),
                (g.0, g.1)
            ));
        }
        let bad = a.3.iter().zip(&g.3).filter(|(x, y)| x != y).count();
        if bad > 0 {
            return Some(format!("{name}: {bad} of {} samples", a.3.len()));
        }
    }
    None
}

/// К1: size and decoded samples of every file equal gs on `tiffscaled32`, `tiffsep`
/// (composite and every plate), `psdcmyk`, `psdcmyk16`. Each case is first checked at
/// N = 1: the relation is only claimed where the undownscaled output equals gs.
#[test]
fn k1_equals_gs() {
    if without_gs("k1_equals_gs") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
    let d = dir("p2b-k1");
    inputs(&d);
    let cases: [(&[&str], &[u32]); 4] = [
        (&["-r72"], &[2, 3, 8]),
        (&["-r100.5x50"], &[2]),
        (&["-r144", "-g101x51", "-dFIXEDMEDIA"], &[2]),
        (&["-r72", "-g100x100", "-dPDFFitPage"], &[2]),
    ];
    let mut checked = 0;
    for input in ["fills.pdf", "spot.pdf"] {
        for device in ["tiffscaled32", "tiffsep", "psdcmyk", "psdcmyk16"] {
            for (geometry, factors) in cases {
                for &n in std::iter::once(&1).chain(factors) {
                    let factor = format!("-dDownScaleFactor={n}");
                    let mut args = geometry.to_vec();
                    args.push(&factor);
                    let ours = written(&bin(), &d, "ours", device, &args, input);
                    let theirs = written(Path::new(GS), &d, "gs", device, &args, input);
                    if let Some(what) = differs(&ours, &theirs) {
                        panic!("{input} {device} {args:?}: {what}");
                    }
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 2 * 4 * 10);
}

/// К3 (CLI): TIFF `-r72` N = 2 is 36/1, as gs; `-r100.5x50` N = 2 is the П2а fraction of
/// r/N: 50.25 = 201/4 and 25/1. PSD 1005 equals gs: `-r100.5` N = 2, 73 × 37 at `-r72`
/// N = 2, Letter at `-r2` N = 2, `-r10.00019455` N = 1.
#[test]
fn k3_tags() {
    let d = dir("p2b-k3");
    inputs(&d);
    std::fs::write(
        d.join("letter.pdf"),
        boxed(0.0, 0.0, 612.0, 792.0, "", None),
    )
    .expect("input");
    let tiff = |program: &Path, args: &[&str]| {
        let files = written(program, &d, "tags", "tiffscaled32", args, "fills.pdf");
        tiff_resolution(&files["o.tif"])
    };
    let r72 = ["-r72", "-dDownScaleFactor=2"];
    assert_eq!(tiff(&bin(), &r72), [(36, 1), (36, 1)]);
    assert_eq!(
        tiff(&bin(), &["-r100.5x50", "-dDownScaleFactor=2"]),
        [(201, 4), (25, 1)]
    );
    if without_gs("k3_tags") {
        return;
    }
    assert_eq!(tiff(&bin(), &r72), tiff(Path::new(GS), &r72));
    let psd: [(&str, &[&str]); 4] = [
        ("fills.pdf", &["-r100.5", "-dDownScaleFactor=2"]),
        ("fills.pdf", &["-r72", "-dDownScaleFactor=2"]),
        ("letter.pdf", &["-r2", "-dDownScaleFactor=2"]),
        ("fills.pdf", &["-r10.00019455", "-dDownScaleFactor=1"]),
    ];
    for (input, args) in psd {
        let ours = written(&bin(), &d, "ours", "psdcmyk", args, input);
        let theirs = written(Path::new(GS), &d, "gs", "psdcmyk", args, input);
        assert_eq!(
            psd_1005(&ours["o.psd"]),
            psd_1005(&theirs["o.psd"]),
            "{input} {args:?}"
        );
    }
}

/// К4: N = 1 is the output without the switch on the applying devices; values outside
/// the rule are `switch.value` there and no effect elsewhere; `jpegcmyk` above 1 is refused
/// (coordinator's ruling on К1j, outcome (b)); RGB and gray devices refuse as before.
#[test]
fn k4_cli() {
    let d = dir("p2b-k4");
    inputs(&d);
    let ours =
        |device: &str, args: &[&str], input: &str| written(&bin(), &d, "k4", device, args, input);
    for device in [
        "tiffsep",
        "tiffscaled32",
        "psdcmyk",
        "psdcmyk16",
        "jpegcmyk",
    ] {
        for input in ["fills.pdf", "spot.pdf"] {
            assert_eq!(
                ours(device, &["-r72", "-dDownScaleFactor=1"], input),
                ours(device, &["-r72"], input),
                "{device} {input}"
            );
        }
    }
    let bad = ["0", "-1", "1.5", "2.0", "true", "9"];
    for device in ["tiffsep", "psdcmyk"] {
        for v in bad {
            refused(
                &d,
                device,
                &[&format!("-dDownScaleFactor={v}")],
                "switch.value",
            );
        }
    }
    refused(
        &d,
        "tiffscaled32",
        &["-r3", "-dDownScaleFactor=4"],
        "switch.value",
    );
    refused(
        &d,
        "jpegcmyk",
        &["-dDownScaleFactor=2"],
        "switch.unsupported",
    );
    refused(
        &d,
        "jpegcmyk",
        &["-dDownScaleFactor=8"],
        "switch.unsupported",
    );
    refused(&d, "jpegcmyk", &["-dDownScaleFactor=9"], "switch.value");
    for device in ["tiff32nc", "pamcmyk32", "inkcov"] {
        let base = ours(device, &[], "spot.pdf");
        for v in bad.iter().chain(&["2"]) {
            assert_eq!(
                ours(device, &[&format!("-dDownScaleFactor={v}")], "spot.pdf"),
                base,
                "{device} {v}"
            );
        }
    }
    for device in ["png16m", "pnggray"] {
        let proof = format!("-d{}Proof", pdfe_engine_cli::PREFIX);
        refused(
            &d,
            device,
            &[&proof, "-dDownScaleFactor=2"],
            "switch.unsupported",
        );
    }
    for device in ["tiffsep", "psdcmyk", "tiff32nc"] {
        let base = ours(device, &[], "spot.pdf");
        for nup in ["-sNupControl=", "-sNupControl=1x1"] {
            assert_eq!(ours(device, &[nup], "spot.pdf"), base, "{device} {nup}");
        }
    }
    refused(&d, "tiffsep", &["-sNupControl=2x1"], "switch.unsupported");
}

/// К4: `tiffscaled32` without the switch writes the bytes of `tiff32nc`: one page and five
/// pages with `%d` (five files), also with `-sCompression=lzw`; five pages without `%d`
/// are the same refusal on both (code 1, `output.template`, no file: the engine writes no
/// multi-page TIFF); a page side shorter than N is `separate.size` with no file left.
#[test]
fn k4_tiffscaled32_is_tiff32nc() {
    let d = dir("p2b-k4-ts");
    inputs(&d);
    let five: Vec<String> = (0..5)
        .map(|i| format!("0 0 0 0.{} k 0 0 20 20 re f", 2 * i))
        .collect();
    let refs: Vec<&str> = five.iter().map(String::as_str).collect();
    std::fs::write(d.join("five.pdf"), common::pdf(&refs)).expect("input");
    for args in [&[][..], &["-sCompression=lzw"][..]] {
        for (input, output, files) in [
            ("spot.pdf", "o.tif", 1),
            ("five.pdf", "o%d.tif", 5),
            ("five.pdf", "o.tif", 0),
        ] {
            let a = run_to(&bin(), &d, "ts", "tiffscaled32", args, input, output);
            let b = run_to(&bin(), &d, "nc", "tiff32nc", args, input, output);
            let case = format!("{args:?} {input} -o {output}");
            assert_eq!(a.0, Some(if files == 0 { 1 } else { 0 }), "{case}: {}", a.1);
            assert_eq!(a.2.len(), files, "{case}: {:?}", a.2.keys());
            if files == 0 {
                assert!(a.1.contains("output.template"), "{case}: {}", a.1);
            }
            assert_eq!((a.0, &a.2), (b.0, &b.2), "{case}: {}", a.1);
            assert_eq!(a.1.replace("tiffscaled32", "tiff32nc"), b.1, "{case}");
        }
    }
    std::fs::write(
        d.join("thin.pdf"),
        boxed(0.0, 0.0, 1.0, 40.0, "", Some("0 0 0 1 k 0 0 1 40 re f")),
    )
    .expect("input");
    let (code, err, files) = run(
        &bin(),
        &d,
        "thin",
        "tiffscaled32",
        &["-r72", "-dDownScaleFactor=2"],
        "thin.pdf",
    );
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("separate.size"), "{err}");
    assert!(files.is_empty(), "{:?}", files.keys());
}
