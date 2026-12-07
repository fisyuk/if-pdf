//! П5а: цветопроба `-difPDFProof` на `png16m`, `pngalpha`, `png16malpha` (бриф S1-47, П5а:
//! К5, сглаживание, классы Р5 и их действие). Выход сверяется с API `ifpdf_preview` в том же
//! запуске; К8 со стороной `gsref` — `tests/proof_k8.rs`.
mod common;

use std::path::Path;
use std::sync::Arc;

use common::{bin, call, dir, raw_pdf, stream, synth};
use ifpdf_host::Resources;
use ifpdf_model::{BoxKind, Bytes, Document, Limits};
use ifpdf_preview::{FileProfile, PreviewOptions, preview_max_k};
use ifpdf_render::Profiles;

const PROOF: &str = "-difPDFProof";
const PSO: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"
);
const SRGB: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/profiles/sRGB.icc"
);
const GREY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/profiles/sGrey-v4.icc"
);

/// Одна страница 72 × 36 pt: наклонная кромка CMYK и прямоугольник.
fn slant(page: &str) -> Vec<u8> {
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] {page} /Contents 4 0 R /Resources << >> >>"
        ),
        stream(
            "",
            "0.2 0.7 0 0 k 5 3 m 66 30 l 8 33 l f 0 0 0 1 k 40 4 20 9 re f",
        ),
    ])
}

/// Две плашки на странице 72 × 36 pt.
fn two_spots() -> Vec<u8> {
    let sep = |name: &str, c1: &str| {
        format!(
            "[/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{c1}] /N 1 >>]"
        )
    };
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R /Resources << /ColorSpace << /A {} /B {} >> >> >>",
            sep("Gold", "0 0.2 0.8 0.1"),
            sep("Blue", "1 0.6 0 0")
        ),
        stream(
            "",
            "/A cs 1 scn 4 4 30 20 re f /B cs 0.7 scn 30 10 30 20 re f",
        ),
    ])
}

/// Две страницы: вторая — аннотация без вида (неготовое у рендера).
fn second_not_ready() -> Vec<u8> {
    let page = |content: u32, annots: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents {content} 0 R /Resources << >> {annots} >>"
        )
    };
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
        page(5, ""),
        page(
            5,
            "/Annots [<< /Type /Annot /Subtype /Square /Rect [2 2 8 8] /F 4 /C [1 0 0] >>]",
        ),
        stream("", "1 0 0 0 k 10 10 30 10 re f"),
    ])
}

fn run(d: &Path, args: &[&str]) -> std::process::Output {
    call(&bin(), args, d)
}

fn code(o: &std::process::Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

fn stderr(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Ширина, высота и тип цвета PNG по IHDR (ISO/IEC 15948, 11.2.2).
fn ihdr(png: &[u8]) -> (u32, u32, u8) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let be = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    (be(16), be(20), png[25])
}

/// PNG API цветопробы с параметрами CLI (бриф П5а, Р3): страница 1, бокс `media`; profile in
/// the file — built-in sRGB (brief S1-71 P2b, item 5).
fn api(pdf: &[u8], dpi: u32, k: u8, transparent: bool, profiles: Profiles) -> Vec<u8> {
    let rgb = profiles.bytes().rgb.to_vec();
    api_preview(pdf, dpi, k, transparent, profiles)
        .image()
        .png(dpi, Some(FileProfile::Srgb(&rgb)))
        .unwrap()
}

fn api_preview(
    pdf: &[u8],
    dpi: u32,
    k: u8,
    transparent: bool,
    profiles: Profiles,
) -> ifpdf_preview::Preview {
    let doc = Document::open(Bytes::from(pdf.to_vec()), &Limits::default()).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let (resources, _) = Resources::for_machine(cores, ifpdf_host::physical_memory());
    let mut render = ifpdf_render::Options::new(dpi);
    render.page_box = BoxKind::Media;
    render.bpc = true;
    render.profiles = profiles;
    render.limits.memory = resources.memory;
    render.threads = resources.threads;
    let o = PreviewOptions {
        render,
        antialias: k > 1,
        transparent,
    };
    preview_max_k(&doc, &page, &o, k).unwrap()
}

/// К5: без ключа и с ключом после входа — output in the device space (S1-71 P2b); `%d`, PNG подряд,
/// stdout; «не готово» на второй странице; ключ на `tiffsep`.
#[test]
fn k5_codes_and_streams() {
    let d = dir("p5a_k5");
    synth(&d);
    for args in [
        &["-sDEVICE=png16m", "-o", "x.png", "one.pdf"][..],
        &["-sDEVICE=pngalpha", "-o", "x.png", "one.pdf", PROOF],
    ] {
        // S1-71 P2b: without the proof (the switch after the input does not turn it on) —
        // output in the device colour space.
        let o = run(&d, args);
        assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
        assert!(d.join("x.png").exists());
        std::fs::remove_file(d.join("x.png")).unwrap();
    }
    let o = run(
        &d,
        &["-q", "-sDEVICE=png16m", PROOF, "-o", "s%d.png", "three.pdf"],
    );
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let pages: Vec<Vec<u8>> = (1..=3)
        .map(|n| std::fs::read(d.join(format!("s{n}.png"))).unwrap())
        .collect();
    for p in &pages {
        assert_eq!(ihdr(p), (72, 36, 2));
    }
    let all = pages.concat();
    let o = run(
        &d,
        &["-q", "-sDEVICE=png16m", PROOF, "-o", "s.png", "three.pdf"],
    );
    assert_eq!(code(&o), 0);
    assert_eq!(std::fs::read(d.join("s.png")).unwrap(), all);
    let o = run(
        &d,
        &["-q", "-sDEVICE=png16m", PROOF, "-o", "-", "three.pdf"],
    );
    assert_eq!((code(&o), &o.stdout, o.stderr.is_empty()), (0, &all, true));
    // Без `-q` с `-o -` — строки хода как у `pamcmyk32`.
    let png = run(&d, &["-sDEVICE=png16m", PROOF, "-o", "-", "three.pdf"]);
    let pam = run(&d, &["-sDEVICE=pamcmyk32", "-o", "-", "three.pdf"]);
    let pam_q = run(&d, &["-q", "-sDEVICE=pamcmyk32", "-o", "-", "three.pdf"]);
    let head = |out: &[u8], data: &[u8]| out[..out.len() - data.len()].to_vec();
    assert!(png.stdout.ends_with(&all) && pam.stdout.ends_with(&pam_q.stdout));
    assert_eq!(head(&png.stdout, &all), head(&pam.stdout, &pam_q.stdout));
    assert_eq!(png.stderr, pam.stderr);
    // «Не готово» на стр. 2: код 1, файл стр. 1 удалён; «черновик» — код 0 и предупреждения.
    std::fs::write(d.join("nr.pdf"), second_not_ready()).unwrap();
    let o = run(
        &d,
        &["-q", "-sDEVICE=png16m", PROOF, "-o", "n%d.png", "nr.pdf"],
    );
    assert_eq!(code(&o), 1);
    assert!(
        stderr(&o).contains("Error: render.not_ready: nr.pdf: page 2: "),
        "{}",
        stderr(&o)
    );
    assert!(!d.join("n1.png").exists() && !d.join("n2.png").exists());
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=png16m",
            PROOF,
            "-difPDFDraft",
            "-o",
            "n%d.png",
            "nr.pdf",
        ],
    );
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stderr(&o).contains("Warning: render.draft: nr.pdf: page 2: "));
    assert!(d.join("n1.png").exists() && d.join("n2.png").exists());
    // Ключ на `tiffsep` — прежнее «не применяется».
    let o = run(
        &d,
        &["-q", "-sDEVICE=tiffsep", PROOF, "-o", "t.tif", "one.pdf"],
    );
    assert_eq!(code(&o), 0);
    assert!(stderr(&o).contains("Warning: switch.ignored: -difPDFProof"));
}

/// К5: `pngalpha`, `png16malpha` — RGBA, фон прозрачный (альфа 0), заливка — 255; байты —
/// API с `transparent`.
#[test]
fn alpha_devices_are_transparent() {
    let d = dir("p5a_alpha");
    synth(&d);
    let one = std::fs::read(d.join("one.pdf")).unwrap();
    for (device, k) in [("pngalpha", 4), ("png16malpha", 1)] {
        let o = run(
            &d,
            &[
                "-q",
                &format!("-sDEVICE={device}"),
                PROOF,
                "-o",
                "a.png",
                "one.pdf",
            ],
        );
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        let png = std::fs::read(d.join("a.png")).unwrap();
        assert_eq!(ihdr(&png).2, 6, "{device}");
        assert_eq!(png, api(&one, 72, k, true, Profiles::default()), "{device}");
        let p = api_preview(&one, 72, k, true, Profiles::default());
        let alpha = p.alpha.unwrap();
        // Фон (0, 0) и середина прямоугольника 10 10 30 10 (x 25, строка 36 − 15).
        assert_eq!((alpha[0], alpha[21 * 72 + 25]), (0, 255), "{device}");
    }
}

/// Предупреждение страницы (нет `/Resources`) печатается столько раз, сколько у
/// `pamcmyk32`, — один (бриф П5а, Р7; ревью диффа П5а, п. 1).
#[test]
fn page_warning_once_as_cmyk() {
    let d = dir("p5a_warn_once");
    std::fs::write(
        d.join("s.pdf"),
        raw_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R >>".to_owned(),
            stream("", "0 0 0 1 k 10 10 30 10 re f"),
        ]),
    )
    .unwrap();
    let count = |args: &[&str]| {
        let o = run(&d, args);
        assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
        stderr(&o).matches("Warning: pdf.resources: ").count()
    };
    let cmyk = count(&["-q", "-sDEVICE=pamcmyk32", "-o", "a.pam", "s.pdf"]);
    assert_eq!(cmyk, 1);
    for device in ["png16m", "pngalpha", "png16malpha"] {
        let device = format!("-sDEVICE={device}");
        let rgb = count(&["-q", &device, PROOF, "-o", "a.png", "s.pdf"]);
        assert_eq!(rgb, cmyk, "{device}");
    }
}

/// Сглаживание (бриф П5а, Р4): умолчания устройств, k = 2, одно `switch.alpha`.
#[test]
fn antialias_by_alpha_bits() {
    let d = dir("p5a_aa");
    let pdf = slant("");
    std::fs::write(d.join("s.pdf"), &pdf).unwrap();
    let png = |device: &str, extra: &[&str]| {
        let dev = format!("-sDEVICE={device}");
        let mut args = vec!["-q", &dev, PROOF];
        args.extend_from_slice(extra);
        args.extend_from_slice(&["-o", "x.png", "s.pdf"]);
        let o = run(&d, &args);
        assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
        (std::fs::read(d.join("x.png")).unwrap(), stderr(&o))
    };
    let both = |n: &str| {
        [
            format!("-dTextAlphaBits={n}"),
            format!("-dGraphicsAlphaBits={n}"),
        ]
    };
    let [t4, g4] = both("4");
    let [t1, g1] = both("1");
    let [t2, g2] = both("2");
    assert_eq!(png("pngalpha", &[]).0, png("pngalpha", &[&t4, &g4]).0);
    for device in ["png16m", "png16malpha"] {
        assert_eq!(png(device, &[]).0, png(device, &[&t1, &g1]).0, "{device}");
    }
    let (two, _) = png("png16m", &[&t2, &g2]);
    assert_eq!(two, api(&pdf, 72, 2, false, Profiles::default()));
    let (four, _) = png("png16m", &[&t4, &g4]);
    assert_ne!(two, four);
    assert_eq!(four, api(&pdf, 72, 4, false, Profiles::default()));
    let (bytes, err) = png("png16m", &[&t4]);
    assert_eq!(bytes, four);
    assert_eq!(err.matches("Warning: switch.alpha: ").count(), 1, "{err}");
    assert!(err.contains(
        "-dTextAlphaBits=4 -dGraphicsAlphaBits=1: one anti-aliasing for text and graphics; using 4"
    ));
    let (bytes, err) = png("pngalpha", &["-dGraphicsAlphaBits=1"]);
    assert_eq!(bytes, png("pngalpha", &[]).0);
    assert_eq!(err.matches("Warning: switch.alpha: ").count(), 1, "{err}");
}

/// Классы Р5 на RGB-устройствах: код и `switch.unsupported` на `png16m` с ключом, прежний
/// класс на `tiffsep`.
#[test]
fn rgb_classes_by_row() {
    let d = dir("p5a_classes");
    synth(&d);
    std::fs::write(d.join("spots.pdf"), two_spots()).unwrap();
    let (gray, cmyk, rgb) = (
        format!("-sDefaultGrayProfile={GREY}"),
        format!("-sDefaultCMYKProfile={PSO}"),
        format!("-sDefaultRGBProfile={SRGB}"),
    );
    let output = format!("-sOutputICCProfile={PSO}");
    // (ключ, вход, код на png16m, код на tiffsep)
    let rows: [(&str, &str, i32, i32); 10] = [
        ("-dNoUserUnit", "one.pdf", 0, 0),
        (&gray, "one.pdf", 0, 0),
        (&cmyk, "one.pdf", 0, 0),
        (&output, "one.pdf", 1, 0),
        (&rgb, "one.pdf", 1, 0),
        ("-dBlackPtComp=1", "one.pdf", 0, 0),
        ("-dBlackPtComp=0", "one.pdf", 1, 0),
        ("-dMaxSpots=1", "spots.pdf", 0, 1),
        // Без намерения вывода — без действия (П5б, п. 6: на цветопробе — как на CMYK).
        ("-dUsePDFX3Profile", "one.pdf", 0, 0),
        ("-dMaxSpots=10", "spots.pdf", 0, 0),
    ];
    for (switch, input, on_rgb, on_cmyk) in rows {
        let o = run(
            &d,
            &["-q", "-sDEVICE=png16m", PROOF, switch, "-o", "c.png", input],
        );
        assert_eq!(code(&o), on_rgb, "{switch}: {}", stderr(&o));
        if on_rgb == 1 {
            assert!(
                stderr(&o).contains(&format!("Error: switch.unsupported: {switch}")),
                "{switch}: {}",
                stderr(&o)
            );
        }
        let o = run(
            &d,
            &["-q", "-sDEVICE=tiffsep", switch, "-o", "c%d.tif", input],
        );
        assert_eq!(code(&o), on_cmyk, "{switch} на tiffsep: {}", stderr(&o));
    }
}

/// Действие ключей Р5 на RGB: профиль DeviceCMYK доходит до `render.profiles`,
/// `-dNoUserUnit` снимает `/UserUnit`, профиль другого пространства — `profile.space`.
#[test]
fn rgb_switches_act() {
    let d = dir("p5a_act");
    let pdf = slant("");
    std::fs::write(d.join("s.pdf"), &pdf).unwrap();
    let cmyk = format!("-sDefaultCMYKProfile={PSO}");
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=png16m",
            PROOF,
            &cmyk,
            "-o",
            "p.png",
            "s.pdf",
        ],
    );
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let with = std::fs::read(d.join("p.png")).unwrap();
    let b = Profiles::default();
    let b = b.bytes();
    let profiles = Profiles::new(
        Arc::from(b.gray),
        Arc::from(b.rgb),
        Arc::from(std::fs::read(PSO).unwrap()),
        Arc::from(b.output),
    );
    assert_eq!(with, api(&pdf, 72, 1, false, profiles));
    let o = run(
        &d,
        &["-q", "-sDEVICE=png16m", PROOF, "-o", "p.png", "s.pdf"],
    );
    assert_eq!(code(&o), 0);
    assert_ne!(with, std::fs::read(d.join("p.png")).unwrap());
    // `/UserUnit 2`: с ключом — размер как у той же страницы без `/UserUnit`.
    std::fs::write(d.join("u.pdf"), slant("/UserUnit 2")).unwrap();
    let size = |args: &[&str]| {
        let o = run(&d, args);
        assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
        let (w, h, _) = ihdr(&std::fs::read(d.join("u.png")).unwrap());
        (w, h)
    };
    let plain = size(&["-q", "-sDEVICE=png16m", PROOF, "-o", "u.png", "s.pdf"]);
    let removed = size(&[
        "-q",
        "-sDEVICE=png16m",
        PROOF,
        "-dNoUserUnit",
        "-o",
        "u.png",
        "u.pdf",
    ]);
    let kept = size(&["-q", "-sDEVICE=png16m", PROOF, "-o", "u.png", "u.pdf"]);
    assert_eq!(removed, plain);
    assert_ne!(kept, plain);
    // RGB-профиль в ключе DeviceCMYK — `profile.space` до рендера.
    let wrong = format!("-sDefaultCMYKProfile={SRGB}");
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=png16m",
            PROOF,
            &wrong,
            "-o",
            "w.png",
            "s.pdf",
        ],
    );
    assert_eq!(code(&o), 1);
    assert!(
        stderr(&o).contains("Error: profile.space: "),
        "{}",
        stderr(&o)
    );
    assert!(!d.join("w.png").exists());
}
