//! П5б: цветопроба `-difPDFProof` на `jpeg`, `tiff24nc`, `pnggray`, `jpeggray`, `tiffgray`
//! (бриф S1-47, П5б: К8-П5б, DQT, К5, классы п. 6 и `-dJPEGQ`, действие ключей). Выход
//! сверяется с цепочкой API `ifpdf_preview` в том же запуске.
mod common;

use std::path::Path;

use common::{bin, call, dir, raw_pdf, stream, synth};
use ifpdf_host::Resources;
use ifpdf_model::{BoxKind, Bytes, Document, Limits};
use ifpdf_preview::{FileProfile, Image, PreviewOptions, Samples, TiffCompression, preview_max_k};
use ifpdf_render::Profiles;

const PROOF: &str = "-difPDFProof";
const NEW: [&str; 5] = ["jpeg", "tiff24nc", "pnggray", "jpeggray", "tiffgray"];
const ICC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-icc/tests/fixtures/icc/"
);
const GREY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/profiles/sGrey-v4.icc"
);
const WIDE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/src/group/WideGamutCompat-v4.icc"
);

fn icc(name: &str) -> String {
    format!("{ICC}{name}")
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

fn gray(device: &str) -> bool {
    device.ends_with("gray")
}

fn ext(device: &str) -> &'static str {
    match device {
        "jpeg" | "jpeggray" => "jpg",
        "tiff24nc" | "tiffgray" => "tif",
        _ => "png",
    }
}

/// Страница 72 × 36 pt: заливки CMYK, плашка, DeviceRGB, DeviceGray и наклонная кромка.
/// `catalog` — прочее каталога, `more` — объекты с номера 5.
fn mixed(catalog: &str, more: &[String]) -> Vec<u8> {
    let mut objs = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R /Resources << /ColorSpace << /S [/Separation /Gold /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.2 0.8 0.1] /N 1 >>] >> >> >>".to_owned(),
        stream(
            "",
            "0.2 0.4 0.6 0.1 k 0 0 18 36 re f /S cs 0.8 scn 18 0 18 36 re f 0.2 0.5 0.8 rg 36 0 18 36 re f 0.4 g 54 0 18 36 re f 0 0 0 1 k 5 3 m 66 30 l 8 33 l f",
        ),
    ];
    objs.extend_from_slice(more);
    raw_pdf(&objs)
}

/// Тот же рисунок с output intent `/GTS_PDFX`: профиль `profile` (N компонент).
fn with_intent(profile: &str, n: u32) -> Vec<u8> {
    let bytes = std::fs::read(profile).unwrap();
    let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
    mixed(
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) /DestOutputProfile 5 0 R >>]",
        &[stream(
            &format!("/N {n} /Filter /ASCIIHexDecode"),
            &format!("{hex}>"),
        )],
    )
}

/// Набор с заменой слотов: `None` — встроенный.
fn set(rgb: Option<&str>, cmyk_and_output: Option<&str>) -> Profiles {
    let b = Profiles::default();
    let b = b.bytes();
    let read = |p: Option<&str>, builtin: &[u8]| -> std::sync::Arc<[u8]> {
        match p {
            Some(p) => std::sync::Arc::from(std::fs::read(p).unwrap()),
            None => std::sync::Arc::from(builtin),
        }
    };
    Profiles::new(
        std::sync::Arc::from(b.gray),
        read(rgb, b.rgb),
        read(cmyk_and_output, b.cmyk),
        read(cmyk_and_output, b.output),
    )
}

/// Цепочка API (бриф П5б, К8): `preview_max_k` с опциями П5а → серая цветопроба (серые) →
/// файл плоского изображения с тем же dpi, качеством, сжатием и профилем.
fn chain(
    pdf: &[u8],
    device: &str,
    dpi: u32,
    k: u8,
    quality: u8,
    compression: TiffCompression,
    profiles: Profiles,
) -> Vec<u8> {
    let doc = Document::open(Bytes::from(pdf.to_vec()), &Limits::default()).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let (resources, _) = Resources::for_machine(cores, ifpdf_host::physical_memory());
    let mut render = ifpdf_render::Options::new(dpi);
    render.page_box = BoxKind::Media;
    render.bpc = true;
    render.profiles = profiles.clone();
    render.limits.memory = resources.memory;
    render.threads = resources.threads;
    let o = PreviewOptions {
        render,
        antialias: k > 1,
        transparent: false,
    };
    let proof = preview_max_k(&doc, &page, &o, k).unwrap();
    let image = if gray(device) {
        Image {
            width: proof.width,
            height: proof.height,
            samples: Samples::Gray,
            data: ifpdf_preview::gray_from_composite(&proof.cmyk, &profiles).unwrap(),
        }
    } else {
        proof.image()
    };
    let b = profiles.bytes();
    let icc = if gray(device) { b.gray } else { b.rgb };
    // Profile in PNG and JPEG (brief S1-71 P2b, item 5): built-in grey — `iCCP` named
    // `sGrey-v4.icc`, built-in RGB — `sRGB`.
    let profile = if gray(device) {
        FileProfile::Icc {
            name: b"sGrey-v4.icc",
            bytes: icc,
        }
    } else {
        FileProfile::Srgb(icc)
    };
    match ext(device) {
        "jpg" => image.jpeg(dpi, quality, Some(profile)).unwrap(),
        "tif" => image
            .tiff(
                dpi,
                compression,
                Some(icc),
                ifpdf_separate::Limits::default().output_bytes,
            )
            .unwrap(),
        _ => image.png(dpi, Some(profile)).unwrap(),
    }
}

/// Файл CLI с ключами `extra` на `device`, вход `input`.
fn file(d: &Path, device: &str, extra: &[&str], input: &str) -> Vec<u8> {
    let out = format!("c.{}", ext(device));
    let dev = format!("-sDEVICE={device}");
    let mut args = vec!["-q", &dev, PROOF];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["-o", &out, input]);
    let o = run(d, &args);
    assert_eq!(code(&o), 0, "{device} {extra:?}: {}", stderr(&o));
    std::fs::read(d.join(&out)).unwrap()
}

/// К8-П5б: на пяти устройствах файл CLI побайтно равен цепочке API — 72 dpi без ключей и
/// 150 dpi со сглаживанием 4, `-dJPEGQ=50` у JPEG, `-sCompression=lzw` у TIFF.
#[test]
fn k8_cli_equals_api_chain() {
    let d = dir("p5b_k8");
    let pdf = mixed("", &[]);
    std::fs::write(d.join("m.pdf"), &pdf).unwrap();
    for device in NEW {
        let cli = file(&d, device, &[], "m.pdf");
        let api = chain(
            &pdf,
            device,
            72,
            1,
            75,
            TiffCompression::None,
            Profiles::default(),
        );
        assert!(cli == api, "{device}, 72 dpi");
        let extra = match ext(device) {
            "jpg" => "-dJPEGQ=50",
            "tif" => "-sCompression=lzw",
            _ => "-dNOPAUSE",
        };
        let cli = file(
            &d,
            device,
            &["-r150", "-dTextAlphaBits=4", "-dGraphicsAlphaBits=4", extra],
            "m.pdf",
        );
        let api = chain(
            &pdf,
            device,
            150,
            4,
            50,
            TiffCompression::Lzw,
            Profiles::default(),
        );
        assert!(cli == api, "{device}, 150 dpi");
    }
}

/// Первые четыре числа таблицы квантования 0 (ITU-T T.81, B.2.4.1: порядок зигзага).
fn dqt0(jpeg: &[u8]) -> [u8; 4] {
    let mut at = 2;
    loop {
        assert_eq!(jpeg[at], 0xFF, "маркер на {at}");
        let marker = jpeg[at + 1];
        let len = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        if marker == 0xDB {
            assert_eq!(jpeg[at + 4], 0, "8 бит, таблица 0");
            return jpeg[at + 5..at + 9].try_into().unwrap();
        }
        assert_ne!(marker, 0xDA, "DQT до SOS");
        at += 2 + len;
    }
}

/// DQT по `-dJPEGQ` на `jpeg` и `jpeggray` (замер А): без ключа, `=75`, `=0` — 8, 6, 6, 7;
/// `=50` — 16, 11, 12, 14; `=100` — 1, 1, 1, 1.
#[test]
fn jpegq_reaches_the_quantization_table() {
    let d = dir("p5b_dqt");
    synth(&d);
    for device in ["jpeg", "jpeggray"] {
        for (extra, want) in [
            (None, [8, 6, 6, 7]),
            (Some("-dJPEGQ=75"), [8, 6, 6, 7]),
            (Some("-dJPEGQ=0"), [8, 6, 6, 7]),
            (Some("-dJPEGQ=50"), [16, 11, 12, 14]),
            (Some("-dJPEGQ=100"), [1, 1, 1, 1]),
        ] {
            let jpeg = file(&d, device, extra.as_slice(), "one.pdf");
            assert_eq!(dqt0(&jpeg), want, "{device} {extra:?}");
        }
    }
}

/// Значение 16-битного тега первого IFD классического TIFF `II`.
fn tag(tiff: &[u8], wanted: u16) -> Option<u16> {
    let u16_at = |at: usize| u16::from_le_bytes([tiff[at], tiff[at + 1]]);
    let ifd = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
    (0..usize::from(u16_at(ifd)))
        .map(|i| ifd + 2 + 12 * i)
        .find(|&e| u16_at(e) == wanted)
        .map(|e| u16_at(e + 8))
}

/// Три страницы: `-o s%d` и `-o s` (подряд), stdout (`-q -o -`) — то же подряд и только оно.
fn streams(d: &Path, device: &str) {
    let dev = format!("-sDEVICE={device}");
    let e = ext(device);
    let o = run(
        d,
        &["-q", &dev, PROOF, "-o", &format!("p%d.{e}"), "three.pdf"],
    );
    assert_eq!(code(&o), 0, "{device}: {}", stderr(&o));
    let mut joined = Vec::new();
    for n in 1..=3 {
        joined.extend(std::fs::read(d.join(format!("p{n}.{e}"))).unwrap());
    }
    let o = run(
        d,
        &["-q", &dev, PROOF, "-o", &format!("s.{e}"), "three.pdf"],
    );
    assert_eq!(code(&o), 0, "{device}: {}", stderr(&o));
    assert!(
        std::fs::read(d.join(format!("s.{e}"))).unwrap() == joined,
        "{device}: подряд"
    );
    let o = run(d, &["-q", &dev, PROOF, "-o", "-", "three.pdf"]);
    assert_eq!(code(&o), 0, "{device}: {}", stderr(&o));
    assert!(o.stdout == joined, "{device}: stdout");
}

/// К5: без ключа и с ключом после входа — output in the device space (S1-71 P2b); потоки подряд у PNG и JPEG;
/// TIFF без `%d` — одна страница или `output.template`, stdout — `output.stdout`, сжатие по
/// `-sCompression`; «не готово» на второй странице — файл стр. 1 удалён.
#[test]
fn k5_codes_and_streams() {
    let d = dir("p5b_k5");
    synth(&d);
    for device in NEW {
        let dev = format!("-sDEVICE={device}");
        let out = format!("x.{}", ext(device));
        for args in [
            vec!["-q", &dev, "-o", &out, "one.pdf"],
            vec!["-q", &dev, "-o", &out, "one.pdf", PROOF],
        ] {
            // S1-71 P2b: without the proof — output in the device colour space.
            let o = run(&d, &args);
            assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
            assert!(d.join(&out).exists());
            std::fs::remove_file(d.join(&out)).unwrap();
        }
    }
    for device in ["jpeg", "pnggray", "jpeggray"] {
        streams(&d, device);
    }
    for device in ["tiff24nc", "tiffgray"] {
        let dev = format!("-sDEVICE={device}");
        let o = run(&d, &["-q", &dev, PROOF, "-o", "t.tif", "three.pdf"]);
        assert_eq!(code(&o), 1, "{device}");
        assert!(
            stderr(&o).contains("Error: output.template: "),
            "{}",
            stderr(&o)
        );
        assert!(!d.join("t.tif").exists());
        // Граница отказа — две страницы (ревью диффа П5б, Д-2).
        let o = run(
            &d,
            &["-q", &dev, PROOF, "-o", "two.tif", "one.pdf", "one.pdf"],
        );
        assert_eq!(code(&o), 1, "{device}: две страницы");
        assert!(
            stderr(&o).contains("Error: output.template: "),
            "{}",
            stderr(&o)
        );
        assert!(!d.join("two.tif").exists());
        let o = run(&d, &["-q", &dev, PROOF, "-o", "t%d.tif", "three.pdf"]);
        assert_eq!(code(&o), 0, "{device}: {}", stderr(&o));
        assert!((1..=3).all(|n| d.join(format!("t{n}.tif")).exists()));
        let o = run(&d, &["-q", &dev, PROOF, "-o", "-", "one.pdf"]);
        assert_eq!(code(&o), 1, "{device}");
        assert!(
            stderr(&o).contains("Error: output.stdout: "),
            "{}",
            stderr(&o)
        );
        for (extra, want) in [
            (None, 1),
            (Some("-sCompression=lzw"), 5),
            (Some("-sCompression=none"), 1),
        ] {
            let tiff = file(&d, device, extra.as_slice(), "one.pdf");
            assert_eq!(tag(&tiff, 259), Some(want), "{device} {extra:?}");
            let (photometric, samples) = if gray(device) { (1, 1) } else { (2, 3) };
            assert_eq!(tag(&tiff, 262), Some(photometric));
            assert_eq!(tag(&tiff, 277), Some(samples));
        }
    }
    // Вторая страница «не готова» у рендера (аннотация без вида): код 1, файл стр. 1 удалён.
    std::fs::write(
        d.join("nr.pdf"),
        raw_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 5 0 R /Resources << >> >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 5 0 R /Resources << >> /Annots [<< /Type /Annot /Subtype /Square /Rect [2 2 8 8] /F 4 /C [1 0 0] >>] >>".to_owned(),
            stream("", "1 0 0 0 k 10 10 30 10 re f"),
        ]),
    )
    .unwrap();
    for device in NEW {
        let dev = format!("-sDEVICE={device}");
        let out = format!("n%d.{}", ext(device));
        let o = run(&d, &["-q", &dev, PROOF, "-o", &out, "nr.pdf"]);
        assert_eq!(code(&o), 1, "{device}: {}", stderr(&o));
        assert!(stderr(&o).contains("Error: render.not_ready: nr.pdf: page 2: "));
        assert!(!d.join(format!("n1.{}", ext(device))).exists(), "{device}");
    }
}

/// Классы п. 6 на `pnggray` и `tiff24nc` (код и `switch.unsupported`), прежний класс на
/// `png16m` и `tiffsep`; `-dJPEGQ` по устройству; `-dMaxSpots` на сером; пространство профиля.
#[test]
fn classes_by_device() {
    let d = dir("p5b_classes");
    synth(&d);
    let two_spots = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R /Resources << /ColorSpace << /A [/Separation /Gold /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.2 0.8 0.1] /N 1 >>] /B [/Separation /Blue /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.6 0 0] /N 1 >>] >> >> >>".to_owned(),
        stream("", "/A cs 1 scn 4 4 30 20 re f /B cs 0.7 scn 30 10 30 20 re f"),
    ]);
    std::fs::write(d.join("spots.pdf"), two_spots).unwrap();
    let pso = icc("PSO_Uncoated_ISO12647_bas.ICC");
    let srgb = icc("sRGB.icc");
    let (gray_p, rgb_p, cmyk_p, out_p) = (
        format!("-sDefaultGrayProfile={GREY}"),
        format!("-sDefaultRGBProfile={srgb}"),
        format!("-sDefaultCMYKProfile={pso}"),
        format!("-sOutputICCProfile={pso}"),
    );
    // (ключ, вход, коды на pnggray, tiff24nc, png16m, tiffsep)
    let rows: [(&str, &str, [i32; 4]); 7] = [
        (&gray_p, "one.pdf", [1, 0, 0, 0]),
        (&rgb_p, "one.pdf", [0, 1, 1, 0]),
        (&cmyk_p, "one.pdf", [0, 0, 0, 0]),
        (&out_p, "one.pdf", [1, 1, 1, 0]),
        ("-dBlackPtComp=0", "one.pdf", [1, 1, 1, 0]),
        ("-dUsePDFX3Profile", "one.pdf", [0, 0, 0, 0]),
        ("-dMaxSpots=1", "spots.pdf", [0, 0, 0, 1]),
    ];
    for (switch, input, codes) in rows {
        for (device, want) in ["pnggray", "tiff24nc", "png16m", "tiffsep"]
            .iter()
            .zip(codes)
        {
            let dev = format!("-sDEVICE={device}");
            let mut args = vec!["-q", &dev, switch, "-o", "c%d.x", input];
            if *device != "tiffsep" {
                args.insert(2, PROOF);
            }
            let o = run(&d, &args);
            assert_eq!(code(&o), want, "{switch} на {device}: {}", stderr(&o));
            if want == 1 && *device != "tiffsep" {
                assert!(
                    stderr(&o).contains(&format!("Error: switch.unsupported: {switch}")),
                    "{switch} на {device}: {}",
                    stderr(&o)
                );
            }
        }
    }
    // `-dMaxSpots=1` на сером — без действия: байты как без ключа.
    assert!(
        file(&d, "pnggray", &["-dMaxSpots=1"], "spots.pdf")
            == file(&d, "pnggray", &[], "spots.pdf")
    );
    // `-dJPEGQ`: диапазон только на JPEG-устройствах.
    for device in ["jpeg", "jpeggray"] {
        let dev = format!("-sDEVICE={device}");
        for (q, want) in [
            ("0", 0),
            ("1", 0),
            ("100", 0),
            ("101", 1),
            ("-1", 1),
            ("7.5", 1),
            ("50.0", 1),
        ] {
            let s = format!("-dJPEGQ={q}");
            let o = run(&d, &["-q", &dev, PROOF, &s, "-o", "q.jpg", "one.pdf"]);
            assert_eq!(code(&o), want, "{device} {s}: {}", stderr(&o));
            if want == 1 {
                assert!(stderr(&o).contains(&format!("Error: switch.unsupported: {s}")));
            }
        }
    }
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=png16m",
            PROOF,
            "-dJPEGQ=101",
            "-o",
            "q.png",
            "one.pdf",
        ],
    );
    assert_eq!(code(&o), 0, "png16m -dJPEGQ=101: {}", stderr(&o));
    // Пространство профиля проверяется и на сером.
    let s = format!("-sDefaultCMYKProfile={srgb}");
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=pnggray",
            PROOF,
            &s,
            "-o",
            "p.png",
            "one.pdf",
        ],
    );
    assert_eq!(code(&o), 1);
    assert!(
        stderr(&o).contains("Error: profile.space: "),
        "{}",
        stderr(&o)
    );
}

/// Действие ключей: (а) `-dUsePDFX3Profile` с CMYK-намерением — цветопроба с профилем печати
/// намерения, RGB-намерение — отказ, без намерения — как без ключа; (б) `-sDefaultRGBProfile`
/// на сером доходит до источника DeviceRGB; (в) `-sDefaultGrayProfile` на сером — отказ.
#[test]
fn switches_act() {
    let d = dir("p5b_act");
    let plain = mixed("", &[]);
    let pso = icc("PSO_Uncoated_ISO12647_bas.ICC");
    std::fs::write(d.join("p.pdf"), &plain).unwrap();
    std::fs::write(d.join("oi_cmyk.pdf"), with_intent(&pso, 4)).unwrap();
    std::fs::write(d.join("oi_rgb.pdf"), with_intent(&icc("sRGB.icc"), 3)).unwrap();
    let x3 = ["-dUsePDFX3Profile"];
    for device in ["png16m", "pnggray"] {
        let with = file(&d, device, &x3, "oi_cmyk.pdf");
        let api = chain(
            &with_intent(&pso, 4),
            device,
            72,
            1,
            75,
            TiffCompression::None,
            set(None, Some(&pso)),
        );
        assert!(with == api, "{device}: цепочка с намерением");
        assert!(
            with != file(&d, device, &[], "oi_cmyk.pdf"),
            "{device}: ключ меняет выход"
        );
        assert!(file(&d, device, &x3, "p.pdf") == file(&d, device, &[], "p.pdf"));
        let dev = format!("-sDEVICE={device}");
        let o = run(&d, &["-q", &dev, PROOF, x3[0], "-o", "r.png", "oi_rgb.pdf"]);
        assert_eq!(code(&o), 1, "{device}: RGB-намерение");
        assert!(stderr(&o).contains("Error: switch.unsupported: -dUsePDFX3Profile"));
    }
    let rgb = format!("-sDefaultRGBProfile={WIDE}");
    let with = file(&d, "pnggray", &[&rgb], "p.pdf");
    let api = chain(
        &plain,
        "pnggray",
        72,
        1,
        75,
        TiffCompression::None,
        set(Some(WIDE), None),
    );
    assert!(with == api, "pnggray: цепочка с профилем DeviceRGB");
    assert!(with != file(&d, "pnggray", &[], "p.pdf"));
    let s = format!("-sDefaultGrayProfile={GREY}");
    let o = run(
        &d,
        &["-q", "-sDEVICE=pnggray", PROOF, &s, "-o", "g.png", "p.pdf"],
    );
    assert_eq!(code(&o), 1);
}

/// JPEG цветопробы при dpi больше 65 535 (бриф П7, п. 2): JFIF без плотности — в APP0
/// единицы 0, плотность 1 × 1 (байты 13–17); вне их файл равен файлу `-r65535` (страница
/// 1 × 1 pt — тот же растр: 65 535 и 65 536 dpi дают по 910 пикселей). `jpeggray` — как
/// `jpeg`, у `jpeg` — прежнее (П5б).
#[test]
fn jpeg_density_beyond_16_bits() {
    let d = dir("p7-jfif");
    let dot = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Contents 4 0 R /Resources << >> >>"
            .to_owned(),
        stream("", "0 0 0 1 k 0 0 1 1 re f"),
    ]);
    std::fs::write(d.join("dot.pdf"), dot).unwrap();
    for device in ["jpeg", "jpeggray"] {
        let max = file(&d, device, &["-r65535"], "dot.pdf");
        let over = file(&d, device, &["-r65536"], "dot.pdf");
        assert_eq!(over[..4], [0xFF, 0xD8, 0xFF, 0xE0], "{device}: SOI, APP0");
        assert_eq!(&over[6..11], b"JFIF\0", "{device}");
        assert_eq!(
            over[13..18],
            [0, 0, 1, 0, 1],
            "{device}: единицы, плотность"
        );
        assert_eq!(over.len(), max.len(), "{device}");
        assert!(
            over[..13] == max[..13] && over[18..] == max[18..],
            "{device}: вне байт 13–17"
        );
        // SOF0: высота и ширина — 1 pt при 65 536 dpi, округление к ближайшему.
        let sof = over
            .windows(2)
            .position(|w| w == [0xFF, 0xC0])
            .expect("SOF0");
        let be = |at: usize| u16::from_be_bytes([over[at], over[at + 1]]);
        let side = (65_536f64 / 72.0).round() as u16;
        assert_eq!((be(sof + 7), be(sof + 5)), (side, side), "{device}");
    }
}
