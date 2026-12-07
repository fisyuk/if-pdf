//! Геометрия устройства gs CLI (бриф S1-78 П2а): `-r` с X ≠ Y и дробное, холст (`-g`,
//! `-dFIXEDMEDIA`, `-sPAPERSIZE`, размеры) и вписывание (`-dPDFFitPage`). Сверка с gs —
//! внешней программой, как в `cmyk.rs`; случаи — группы замера `method/s178_p2.py`. К3
//! (stroke adjust по умолчанию) — в `ifpdf-render/tests/resolution.rs`: правило действует
//! только в режиме gs рендера, CLI обводит по стандарту.
mod common;

use std::path::Path;

use common::{
    GS, bin, boxed, call, dir, pam_both, psd_1005, raw, stream_bytes, tiff_resolution, without_gs,
};

/// Страница `w × h` pt: ключи словаря `extra`, ресурсы `resources`, содержимое `content`;
/// объекты сверх — с номера 5.
fn page(
    w: f64,
    h: f64,
    extra: &str,
    resources: &str,
    content: &str,
    more: Vec<Vec<u8>>,
) -> Vec<u8> {
    let mut objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] {extra} /Resources {resources} \
             /Contents 4 0 R >>"
        )
        .into_bytes(),
        stream_bytes("", content.as_bytes()),
    ];
    objs.extend(more);
    raw(&objs)
}

/// Страница замера: K = 1 на всю страницу, метка C 6 × 6 pt в левом верхнем углу.
fn marked(w: f64, h: f64) -> Vec<u8> {
    let content = format!(
        "0 0 0 1 k 0 0 {w} {h} re f 1 0 0 0 k 0 {} 6 6 re f",
        h - 6.0
    );
    page(w, h, "", "<< >>", &content, Vec::new())
}

/// Размер и отсчёты PAM.
fn pam(b: &[u8]) -> (usize, usize, &[u8]) {
    let end = b.windows(7).position(|w| w == b"ENDHDR\n").expect("ENDHDR") + 7;
    let head = String::from_utf8_lossy(&b[..end]);
    let field = |k: &str| -> usize {
        head.lines()
            .find_map(|l| l.strip_prefix(k))
            .expect("поле")
            .trim()
            .parse()
            .expect("число")
    };
    (field("WIDTH "), field("HEIGHT "), &b[end..])
}

/// К1, группа `res`: растр `pamcmyk32` = gs побайтно.
#[test]
fn k1_resolution_equals_gs() {
    if without_gs("k1_resolution_equals_gs") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("манифест gs");
    let d = dir("s178_k1_res");
    std::fs::write(d.join("p.pdf"), marked(72.0, 36.0)).unwrap();
    std::fs::write(d.join("a4.pdf"), marked(595.02, 842.0)).unwrap();
    for (input, r) in [
        ("p.pdf", "-r150x300"),
        ("p.pdf", "-r300x150"),
        ("p.pdf", "-r100.5"),
        ("p.pdf", "-r72.4"),
        ("p.pdf", "-r72.6x36.3"),
        ("p.pdf", "-r100.5x50"),
        ("a4.pdf", "-r100x50"),
    ] {
        let (ours, gs) = pam_both(&d, input, &[r]);
        assert!(
            ours == gs,
            "{input} {r}: {:?} против {:?}",
            pam(&ours).0,
            pam(&gs).0
        );
    }
}

/// Страница текста: TrueType (`pdfetest-sans.ttf`) и Type 1 (`t1-dagger.pfb`) из фикстур
/// `ifpdf-font`, кегли 6–72 pt.
fn text_pdf() -> Vec<u8> {
    let fixture = |name: &str| {
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../ifpdf-font/tests/fixtures")
                .join(name),
        )
        .expect("фикстура")
    };
    let mut content = String::new();
    let mut y = 470.0;
    for size in [6, 8, 10, 12, 16, 24, 36, 48, 72] {
        content += &format!(
            "BT /T {size} Tf 10 {y} Td (Hamburgefonstiv 0123) Tj ET \
             BT /A {size} Tf 300 {y} Td (A\\262A) Tj ET "
        );
        y -= f64::from(size) * 1.1 + 4.0;
    }
    let resources = "<< /Font << /T 5 0 R /A 7 0 R >> >>";
    let more =
        vec![
        b"<< /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /Encoding /WinAnsiEncoding \
           /FontDescriptor 6 0 R >>"
            .to_vec(),
        b"<< /Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 /FontBBox [0 -300 1000 1000] \
           /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 9 0 R >>"
            .to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /T1Dagger /FontDescriptor 8 0 R >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /T1Dagger /Flags 4 /FontBBox [0 -300 1000 1000] \
           /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile 10 0 R >>"
            .to_vec(),
        stream_bytes("", &fixture("pdfetest-sans.ttf")),
        stream_bytes("/Length1 0 /Length2 0 /Length3 0", &fixture("t1-dagger.pfb")),
    ];
    page(560.0, 500.0, "", resources, &content, more)
}

/// Доля разных с gs пикселей (пиксель — 4 байта CMYK).
fn differs(ours: &[u8], gs: &[u8]) -> f64 {
    let (w, h, a) = pam(ours);
    let (gw, gh, b) = pam(gs);
    assert_eq!((w, h), (gw, gh), "размер растра");
    let n = a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| p != q).count();
    n as f64 / (w * h) as f64
}

/// К2: глифы при паре осей и дробном `-r`. Доля разных с gs пикселей не больше большей из
/// долей на той же странице при `-r trunc(rx)` и `-r trunc(ry)`.
#[test]
fn k2_glyphs_by_axes() {
    if without_gs("k2_glyphs_by_axes") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("манифест gs");
    let d = dir("s178_k2");
    std::fs::write(d.join("t.pdf"), text_pdf()).unwrap();
    let share = |r: &str| {
        let (ours, gs) = pam_both(&d, "t.pdf", &[r]);
        let (w, h, _) = pam(&gs);
        let share = differs(&ours, &gs);
        eprintln!("К2 {r}: {w} × {h}, доля {share:.6}");
        share
    };
    for (r, whole) in [
        ("-r150x300", ["-r150", "-r300"]),
        ("-r300x150", ["-r300", "-r150"]),
        ("-r100.5", ["-r100", "-r100"]),
        ("-r72x600", ["-r72", "-r600"]),
    ] {
        let limit = share(whole[0]).max(share(whole[1]));
        let got = share(r);
        assert!(got <= limit, "{r}: доля {got} больше {limit}");
    }
}

/// К4: ресурс PSD 1005 = gs побайтно; TIFF — дробь round(r·1000)/1000 без общего делителя
/// (сознательное отличие от gs: он пишет trunc(r)/1).
#[test]
fn k4_resolution_tags() {
    if without_gs("k4_resolution_tags") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("манифест gs");
    let d = dir("s178_k4");
    std::fs::write(d.join("p.pdf"), marked(72.0, 36.0)).unwrap();
    for (r, want) in [
        ("-r100.5x50", [(201, 2), (50, 1)]),
        ("-r100.7x50.2", [(1007, 10), (251, 5)]),
        ("-r72x144", [(72, 1), (144, 1)]),
    ] {
        for dev in ["psdcmyk", "psdcmyk16"] {
            let device = format!("-sDEVICE={dev}");
            let ours = call(&bin(), &["-q", &device, "-o", "o.psd", r, "p.pdf"], &d);
            let gs = call(
                Path::new(GS),
                &["-q", &device, "-o", "g.psd", r, "p.pdf"],
                &d,
            );
            assert!(ours.status.success() && gs.status.success(), "{dev} {r}");
            let read = |name: &str| psd_1005(&std::fs::read(d.join(name)).expect(name));
            assert_eq!(read("o.psd"), read("g.psd"), "{dev} {r}");
        }
        for dev in ["tiff32nc", "tiff64nc"] {
            let device = format!("-sDEVICE={dev}");
            let ours = call(&bin(), &["-q", &device, "-o", "o.tif", r, "p.pdf"], &d);
            assert!(
                ours.status.success(),
                "{dev} {r}: {}",
                String::from_utf8_lossy(&ours.stderr)
            );
            let tiff = std::fs::read(d.join("o.tif")).expect("o.tif");
            assert_eq!(tiff_resolution(&tiff), want, "{dev} {r}");
        }
        let out = call(
            &bin(),
            &["-q", "-sDEVICE=tiffsep", "-o", "t.tif", r, "p.pdf"],
            &d,
        );
        assert!(out.status.success(), "tiffsep {r}");
        for name in ["t.tif", "t(Cyan).tif", "t(Black).tif"] {
            let tiff = std::fs::read(d.join(name)).expect(name);
            assert_eq!(tiff_resolution(&tiff), want, "tiffsep {name} {r}");
        }
    }
}

/// Входы групп замера `method/s178_p2.py` (`canvas`, `fit`, `rot`, `more`, `more2`, `s0`,
/// `s0b`) и замера краёв холста (`measurements.md`, «П2а, шаги 4–6»).
fn canvas_inputs(d: &Path) {
    let over = "0 1 0 0 k -20 -20 200 100 re f 0 0 0 1 k 0 0 72 36 re f 1 0 0 0 k 0 30 6 6 re f";
    let mut files = vec![
        ("p.pdf", boxed(0.0, 0.0, 72.0, 36.0, "", None)),
        ("o.pdf", boxed(10.0, 20.0, 72.0, 36.0, "", None)),
        ("port.pdf", boxed(0.0, 0.0, 36.0, 72.0, "", None)),
        ("sq.pdf", boxed(0.0, 0.0, 50.0, 50.0, "", None)),
        (
            "crop.pdf",
            boxed(0.0, 0.0, 72.0, 36.0, "/CropBox [0 0 36 36]", None),
        ),
        ("over.pdf", boxed(0.0, 0.0, 72.0, 36.0, "", Some(over))),
        (
            "overc.pdf",
            boxed(0.0, 0.0, 72.0, 36.0, "/CropBox [0 0 36 36]", Some(over)),
        ),
    ];
    for r in [0, 90, 180, 270] {
        let extra = format!("/Rotate {r}");
        files.push((
            ["rot0.pdf", "rot90.pdf", "rot180.pdf", "rot270.pdf"][r / 90],
            boxed(0.0, 0.0, 72.0, 36.0, &extra, None),
        ));
        files.push((
            ["sq0.pdf", "sq90.pdf", "sq180.pdf", "sq270.pdf"][r / 90],
            boxed(0.0, 0.0, 50.0, 50.0, &extra, None),
        ));
    }
    // Края бокса на дробных пикселях при вписывании.
    for (name, w, h) in [
        ("e70.pdf", 70.0, 36.0),
        ("e35.pdf", 72.0, 35.0),
        ("e71.pdf", 71.3, 36.0),
        ("e73.pdf", 73.0, 37.0),
        ("e72.pdf", 72.0, 36.0),
        ("e72f.pdf", 72.3, 36.3),
    ] {
        let content = format!("0 1 0 0 k -50 -50 300 200 re f 0 0 0 1 k 0 0 {w} {h} re f");
        files.push((name, boxed(0.0, 0.0, w, h, "", Some(&content))));
    }
    for (name, bytes) in files {
        std::fs::write(d.join(name), bytes).unwrap();
    }
}

/// К1, группы холста и вписывания: растр `pamcmyk32` = gs побайтно. Порядок `-g` и
/// `-dDEVICEWIDTH`/`-dDEVICEHEIGHT` — оба (постановление координатора по `stop.md`,
/// `review.md`). gs при неизвестном имени `-sPAPERSIZE` дописывает в stdout строку
/// «Unknown paper size» после растра: она не в счёт.
#[test]
fn k1_canvas_equals_gs() {
    if without_gs("k1_canvas_equals_gs") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("манифест gs");
    let d = dir("s178_k1_canvas");
    canvas_inputs(&d);
    let fit = "-dPDFFitPage";
    let fixed = "-dFIXEDMEDIA";
    let mut cases: Vec<(&str, Vec<&str>)> = Vec::new();
    // canvas
    for args in [
        &["-r72", "-g200x100"][..],
        &["-r72", "-g200x100", fixed],
        &["-r72", "-g50x20", fixed],
        &["-r72", fixed],
        &["-r10", "-sPAPERSIZE=a4", fixed],
        &[
            "-r72",
            "-dDEVICEWIDTHPOINTS=100",
            "-dDEVICEHEIGHTPOINTS=50",
            fixed,
        ],
        &["-r150", "-g200x100", fixed],
        &["-r72x144", "-g200x100", fixed],
        &["-r72", "-g200x100", "-dFIXEDMEDIA=false"],
    ] {
        cases.push(("p.pdf", args.to_vec()));
    }
    cases.push(("o.pdf", vec!["-r72", "-g200x100", fixed]));
    cases.push(("rot90.pdf", vec!["-r72", "-g200x100", fixed]));
    // fit
    for args in [
        &["-r72", "-g200x100", fit][..],
        &["-r72", "-g200x100", fit, fixed],
        &["-r72", "-g100x200", fit],
        &["-r72", "-g300x100", fit],
        &["-r72", fit],
        &["-r10", "-sPAPERSIZE=a4", fit],
        &[
            "-r72",
            "-dDEVICEWIDTHPOINTS=100",
            "-dDEVICEHEIGHTPOINTS=50",
            fit,
        ],
        &["-r72", "-g200x100", "-dFitPage"],
        &["-r72", "-g100x200", "-dFitPage"],
        &["-r72x144", "-g200x200", fit],
        &["-r72", "-g200x100", "-dPDFFitPage=false"],
    ] {
        cases.push(("p.pdf", args.to_vec()));
    }
    cases.push(("rot90.pdf", vec!["-r72", "-g100x200", fit]));
    cases.push(("o.pdf", vec!["-r72", "-g200x100", fit]));
    // rot, s0b: поворот вписывания при /Rotate 0, 90, 180, 270
    for name in ["rot0.pdf", "rot90.pdf", "rot180.pdf", "rot270.pdf"] {
        for g in ["-g200x100", "-g100x200", "-g200x200"] {
            cases.push((name, vec!["-r72", g, fit]));
        }
    }
    for name in ["sq0.pdf", "sq90.pdf", "sq180.pdf", "sq270.pdf"] {
        for g in ["-g200x100", "-g100x200", "-g200x200"] {
            cases.push((name, vec!["-r72", g, fit]));
        }
    }
    cases.push(("sq.pdf", vec!["-r72", "-g100x200", fit]));
    cases.push(("port.pdf", vec!["-r72", "-g200x200", fit]));
    for args in [
        &["-r72", "-g301x100", fit][..],
        &["-r72", "-g300x101", fit],
        &["-r72", "-g200x100", "-dFitPage=false"],
        &["-r72", "-dDEVICEWIDTH=200", "-dDEVICEHEIGHT=100"],
        &["-r10", "-sPAPERSIZE=a4"],
        &["-r10", "-sPAPERSIZE=a4", "-dFIXEDMEDIA=false"],
        &["-r72", "-dDEVICEWIDTH=200", "-dDEVICEHEIGHT=100", fixed],
        &["-r72", "-dDEVICEWIDTHPOINTS=100", fixed],
        // more2, paper
        &["-r72", "-sPAPERSIZE=foo", fixed],
        &["-r10", "-sPAPERSIZE=A4", fixed],
        &["-r10", "-sPAPERSIZE=a4small", fixed],
        &["-r72", "-g200x100", "-sPAPERSIZE=a4", fixed],
        &["-r72", "-sPAPERSIZE=a4", "-g200x100", fixed],
        &[
            "-r72",
            "-g200x100",
            "-dDEVICEWIDTHPOINTS=50",
            "-dDEVICEHEIGHTPOINTS=50",
            fixed,
        ],
        &[
            "-r72",
            "-sPAPERSIZE=a4",
            "-dDEVICEWIDTHPOINTS=100",
            "-dDEVICEHEIGHTPOINTS=50",
            fixed,
        ],
        &["-r72", "-dDEVICEWIDTH=50", fixed],
        // s0, s0b: старшинство размеров
        &["-r72", "-dDEVICEWIDTHPOINTS=100", "-dDEVICEWIDTH=50", fixed],
        &["-r72", "-dDEVICEWIDTH=50", "-dDEVICEWIDTHPOINTS=100", fixed],
        &[
            "-r72",
            "-sPAPERSIZE=a4",
            "-dDEVICEWIDTH=50",
            "-dDEVICEHEIGHT=60",
            fixed,
        ],
        &[
            "-r72",
            "-dDEVICEWIDTH=50",
            "-dDEVICEHEIGHT=60",
            "-sPAPERSIZE=a4",
            fixed,
        ],
        &["-r72", "-g200x100", "-dDEVICEWIDTH=50", fixed],
        &["-r72", "-dDEVICEWIDTH=50", "-g200x100", fixed],
        &["-r72", "-g200x100", "-dDEVICEHEIGHT=60", fixed],
        &["-r72", "-dDEVICEHEIGHT=60", "-g200x100", fixed],
        &[
            "-r72",
            "-dDEVICEWIDTH=50",
            "-dDEVICEHEIGHT=60",
            "-g200x100",
            fixed,
        ],
        &[
            "-r72",
            "-g200x100",
            "-dDEVICEWIDTH=50",
            "-dDEVICEHEIGHT=60",
            fixed,
        ],
        &["-r72", "-g200x100", "-dDEVICEWIDTH=50"],
        &["-r72", "-dDEVICEWIDTH=50", "-g200x100"],
        &["-r72", "-g200x100", "-dDEVICEWIDTH=50", "-dDEVICEHEIGHT=60"],
        &["-r72", "-g200x100", "-g150x80"],
        &[
            "-r72",
            "-dDEVICEWIDTHPOINTS=50",
            "-dDEVICEHEIGHTPOINTS=50",
            "-g200x100",
            fixed,
        ],
        &["-r72", "-dDEVICEWIDTH=200", "-dDEVICEHEIGHT=100", fit],
        &["-r72", "-dDEVICEWIDTHPOINTS=100", "-dDEVICEHEIGHTPOINTS=50"],
        &["-r72", "-sPAPERSIZE=a4", "-g200x100", fit],
    ] {
        cases.push(("p.pdf", args.to_vec()));
    }
    cases.push(("sq90.pdf", vec!["-r72", "-g100x200", fit]));
    for (name, g) in [
        ("crop.pdf", vec!["-r72", "-g200x100", fit]),
        ("crop.pdf", vec!["-r72", "-g200x100", fit, "-dUseCropBox"]),
        ("crop.pdf", vec!["-r72", "-g200x100", fixed, "-dUseCropBox"]),
        ("over.pdf", vec!["-r72", "-g200x100", fixed]),
        ("over.pdf", vec!["-r72", "-g300x100", fit]),
        ("overc.pdf", vec!["-r72", "-g200x100", fixed]),
        ("overc.pdf", vec!["-r72", "-g300x100", fit]),
        // края на дробных пикселях: обтравка вписывания — наружу
        ("e70.pdf", vec!["-r72", "-g300x100", fit]),
        ("e35.pdf", vec!["-r72", "-g200x100", fit]),
        ("e71.pdf", vec!["-r72", "-g300x100", fit]),
        ("e73.pdf", vec!["-r72", "-g100x200", fit]),
        ("p.pdf", vec!["-r72", "-g200x101", fit]),
        // края на дробных пикселях: обтравка закреплённого холста — тоже наружу
        ("e72f.pdf", vec!["-r72", "-g200x100", fixed]),
        ("e72f.pdf", vec!["-r72", "-g200x100"]),
        ("e72.pdf", vec!["-r100.5", "-g201x100", fixed]),
        ("e72.pdf", vec!["-r72x50.5", "-g200x100", fixed]),
        // несколько -sPAPERSIZE: действует последний, неизвестное имя — Letter
        (
            "p.pdf",
            vec!["-r10", "-sPAPERSIZE=a4", "-sPAPERSIZE=foo", fixed],
        ),
    ] {
        cases.push((name, g));
    }
    for (input, args) in &cases {
        let (ours, gs) = pam_both(&d, input, args);
        let gs = match gs.get(ours.len()..) {
            Some(tail) if tail.starts_with(b"Unknown paper size") => gs[..ours.len()].to_vec(),
            _ => gs,
        };
        assert!(
            ours == gs,
            "{input} {args:?}: {:?} против {:?}",
            pam(&ours).0,
            pam(&gs).0
        );
    }
}

/// Ширина и высота (теги 256, 257) первого IFD TIFF.
fn tiff_size(tiff: &[u8]) -> (u32, u32) {
    let little = &tiff[..2] == b"II";
    let n = |b: &[u8]| -> u32 {
        let mut v = [0u8; 4];
        if little {
            v[..b.len()].copy_from_slice(b);
            u32::from_le_bytes(v)
        } else {
            v[4 - b.len()..].copy_from_slice(b);
            u32::from_be_bytes(v)
        }
    };
    let ifd = n(&tiff[4..8]) as usize;
    let tag = |t: u32| {
        let e = (0..n(&tiff[ifd..ifd + 2]) as usize)
            .map(|k| ifd + 2 + 12 * k)
            .find(|&e| n(&tiff[e..e + 2]) == t)
            .expect("тег");
        match n(&tiff[e + 2..e + 4]) {
            3 => n(&tiff[e + 8..e + 10]),
            _ => n(&tiff[e + 8..e + 12]),
        }
    };
    (tag(256), tag(257))
}

/// К6: `tiffsep` и `inkcov` с `-g200x100` (и с вписыванием) = gs: размеры композита и
/// пластин, строка `inkcov`.
#[test]
fn k6_tiffsep_inkcov_canvas() {
    if without_gs("k6_tiffsep_inkcov_canvas") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("манифест gs");
    let d = dir("s178_k6_sep");
    std::fs::write(d.join("p.pdf"), marked(72.0, 36.0)).unwrap();
    let run = |program: &Path, out: &str| {
        let r = call(
            program,
            &[
                "-q",
                "-sDEVICE=tiffsep",
                "-r72",
                "-g200x100",
                "-o",
                out,
                "p.pdf",
            ],
            &d,
        );
        assert!(r.status.success(), "{program:?}");
    };
    run(&bin(), "o.tif");
    run(Path::new(GS), "g.tif");
    for plate in ["", "(Cyan)", "(Magenta)", "(Yellow)", "(Black)"] {
        let size = |stem: &str| {
            let name = format!("{stem}{plate}.tif");
            tiff_size(&std::fs::read(d.join(&name)).expect("пластина"))
        };
        assert_eq!(size("o"), size("g"), "{plate}");
    }
    for extra in [&["-g200x100"][..], &["-g200x100", "-dPDFFitPage"]] {
        let mut line = vec!["-q", "-sDEVICE=inkcov", "-o", "-", "-r72"];
        line.extend_from_slice(extra);
        line.push("p.pdf");
        let ours = call(&bin(), &line, &d);
        let gs = call(Path::new(GS), &line, &d);
        assert!(ours.status.success() && gs.status.success(), "{extra:?}");
        assert_eq!(
            String::from_utf8_lossy(&ours.stdout),
            String::from_utf8_lossy(&gs.stdout),
            "{extra:?}"
        );
    }
}

/// К6: `=false` у `-dFIXEDMEDIA`, `-dPDFFitPage`, `-dFitPage` — как без него; `-g200` —
/// код 1; неизвестное имя `-sPAPERSIZE` — `switch.ignored`, Letter, код 0, с
/// `-difPDFStrict` — ошибка; страница в допуске §24.3 от размера POINTS или
/// DEVICEWIDTH/HEIGHT без закрепления — запись §24, без них — нет.
#[test]
fn k6_canvas_switches() {
    let d = dir("s178_k6");
    std::fs::write(d.join("p.pdf"), marked(72.0, 36.0)).unwrap();
    std::fs::write(d.join("near.pdf"), marked(100.03, 50.0)).unwrap();
    let pam_of = |args: &[&str], input: &str| {
        let mut line = vec!["-q", "-sDEVICE=pamcmyk32", "-o", "-"];
        line.extend_from_slice(args);
        line.push(input);
        call(&bin(), &line, &d)
    };
    for (with, without) in [
        (
            &["-r72", "-g200x100", "-dFIXEDMEDIA=false"][..],
            &["-r72", "-g200x100", "-dFIXEDMEDIA"][..],
        ),
        (
            &["-r72", "-g200x100", "-dPDFFitPage=false"],
            &["-r72", "-g200x100", "-dPDFFitPage"],
        ),
        (
            &["-r72", "-g100x200", "-dFitPage=false"],
            &["-r72", "-g100x200", "-dFitPage"],
        ),
    ] {
        let (a, b) = (pam_of(with, "p.pdf"), pam_of(without, "p.pdf"));
        assert!(a.status.success() && b.status.success(), "{with:?}");
        assert!(a.stdout == b.stdout, "{with:?}");
    }
    let g = pam_of(&["-g200"], "p.pdf");
    assert_eq!(g.status.code(), Some(1));
    let unknown = pam_of(&["-r72", "-sPAPERSIZE=foo", "-dFIXEDMEDIA"], "p.pdf");
    assert!(unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("switch.ignored"));
    let letter = pam_of(&["-r72", "-dFIXEDMEDIA"], "p.pdf");
    assert!(unknown.stdout == letter.stdout);
    let strict = pam_of(
        &["-r72", "-sPAPERSIZE=foo", "-dFIXEDMEDIA", "-difPDFStrict"],
        "p.pdf",
    );
    assert_eq!(strict.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&strict.stderr).contains("switch.ignored"));
    // Прежние коды: `pdfwrite -r100.5` — 0 (у gs тоже, шаг 0); `tiffsep -r70000` —
    // `separate.ticket`.
    let pdfwrite = call(
        &bin(),
        &["-q", "-sDEVICE=pdfwrite", "-r100.5", "-o", "w.pdf", "p.pdf"],
        &d,
    );
    assert!(pdfwrite.status.success());
    let ticket = call(
        &bin(),
        &["-q", "-sDEVICE=tiffsep", "-r70000", "-o", "t.tif", "p.pdf"],
        &d,
    );
    assert_eq!(ticket.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&ticket.stderr).contains("separate.ticket"));
    let fitted = |out: &std::process::Output| {
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stderr).contains("pdf.by_standard")
    };
    assert!(!fitted(&pam_of(&["-r72"], "near.pdf")));
    for args in [
        &["-r72", "-dDEVICEWIDTHPOINTS=100", "-dDEVICEHEIGHTPOINTS=50"][..],
        &["-r72", "-dDEVICEWIDTH=100", "-dDEVICEHEIGHT=50"],
    ] {
        let out = pam_of(args, "near.pdf");
        assert!(fitted(&out), "{args:?}");
        // Размер растра — от бокса страницы, как без ключей.
        assert!(pam(&out.stdout).0 == pam(&pam_of(&["-r72"], "near.pdf").stdout).0);
    }
}
