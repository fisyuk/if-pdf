//! Композит CMYK JPEG `jpegcmyk` (бриф S1-78, П1, п. 4 и проверки «К3-П1», «Формат», «Сверка
//! с gs»): файл [`PageWriter`] — выход `ifpdf_jpeg` от 255 − композита PAM; после декодера —
//! 255 − краска; против gs — ±2 после декодера.

use std::io::Cursor;
use std::path::Path;
use std::process::Command;

use ifpdf_jpeg::{EncodeOptions, Image, Limits, OutColor, Pixels, Subsampling, decode};

use super::*;
use crate::size::jpeg_cmyk_worst;

/// Плашка `Gold` с запасным `C1 [0 0.2 0.8 0.1]` в единицах эквивалента.
const GOLD: Equivalent = Equivalent([0, 6552, 26208, 3276]);

fn specs() -> Vec<PlateSpec> {
    Equivalent::PROCESS
        .into_iter()
        .chain([GOLD])
        .map(|e| PlateSpec {
            bits: Bits::Eight,
            equivalent: Some(e),
        })
        .collect()
}

/// Шум: линейный конгруэнтный ряд (Кнут, MMIX), старший байт.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (s >> 56) as u8
        })
        .collect()
}

/// Файлы композита страницы `w × h` из пластин `plates` (одна полоса, один поток).
fn composites(
    w: u32,
    h: u32,
    plates: &[Vec<u8>],
    files: Vec<FileSpec<Cursor<Vec<u8>>>>,
) -> Vec<Vec<u8>> {
    let mut writer = PageWriter::new(w, h, 72, specs(), files, 1, u64::MAX).unwrap();
    let inks: Vec<Ink<'_>> = plates.iter().map(|p| Ink::U8(p)).collect();
    writer.rows(0, h, &inks).unwrap();
    writer
        .finish()
        .unwrap()
        .into_iter()
        .map(|(cursor, len)| {
            let bytes = cursor.into_inner();
            assert_eq!(bytes.len() as u64, len, "длина файла");
            bytes
        })
        .collect()
}

/// Данные PAM после `ENDHDR`.
fn pam_data(pam: &[u8]) -> &[u8] {
    const END: &[u8] = b"ENDHDR\n";
    let at = pam
        .windows(END.len())
        .position(|w| w == END)
        .expect("ENDHDR");
    &pam[at + END.len()..]
}

/// `ifpdf_jpeg` от 255 − композита: `Pixels::Cmyk` без YCC, без плотности.
fn encode_inverted(w: u32, h: u32, composite: &[u8], quality: u8, icc: Option<&[u8]>) -> Vec<u8> {
    let inverted: Vec<u8> = composite.iter().map(|v| 255 - v).collect();
    let image = Image {
        width: w,
        height: h,
        pixels: Pixels::Cmyk,
        data: &inverted,
    };
    let options = EncodeOptions {
        quality,
        subsampling: Subsampling::S420,
        ycc: Some(false),
        dpi: None,
    };
    ifpdf_jpeg::encode_with_icc(&image, &options, icc).unwrap()
}

fn decoded_cmyk(jpeg: &[u8], w: u32, h: u32) -> Vec<u8> {
    let d = decode(jpeg, &Limits::default(), None).unwrap();
    assert_eq!((d.width, d.height, d.color), (w, h, OutColor::Cmyk));
    d.data
}

/// К3-П1: композит JPEG побайтно равен `ifpdf_jpeg` от 255 − композита PAM тех же пластин с
/// тем же качеством и профилем (два куска APP2); на шуме q100 файл не больше оценки
/// [`jpeg_cmyk_worst`].
#[test]
fn jpeg_composite_is_pdfe_jpeg_of_inverted_pam() {
    let (w, h) = (61, 43);
    let plates: Vec<Vec<u8>> = (0..5).map(|i| noise(w as usize * h as usize, i)).collect();
    let icc: Arc<[u8]> = noise(70_000, 99).into();
    let files = vec![
        FileSpec::new(
            FileContent::Composite,
            FileFormat::Pam,
            Cursor::new(Vec::new()),
        ),
        FileSpec::new(
            FileContent::Composite,
            FileFormat::Jpeg { quality: 100 },
            Cursor::new(Vec::new()),
        )
        .with_icc(icc.clone()),
    ];
    let out = composites(w, h, &plates, files);
    let composite = pam_data(&out[0]);
    assert_eq!(composite.len(), w as usize * h as usize * 4);
    assert_eq!(out[1], encode_inverted(w, h, composite, 100, Some(&icc)));
    assert!(out[1].len() as u64 <= jpeg_cmyk_worst(w, h, Some(icc.len())));
}

/// «Формат»: сплошная заливка после декодера — 255 − краска композита ±1.
#[test]
fn jpeg_composite_solid_decodes_to_inverted_ink() {
    let (w, h) = (24, 16);
    let values = [77u8, 0, 200, 13, 128];
    let plates: Vec<Vec<u8>> = values.iter().map(|&v| vec![v; (w * h) as usize]).collect();
    let rows: Vec<(&[u8], Equivalent)> = plates
        .iter()
        .zip(specs())
        .map(|(p, s)| (&p[..w as usize], s.equivalent.unwrap()))
        .collect();
    let mut ink = vec![0u8; w as usize * 4];
    composite_row8(&rows, &mut ink);
    let files = vec![FileSpec::new(
        FileContent::Composite,
        FileFormat::Jpeg { quality: 75 },
        Cursor::new(Vec::new()),
    )];
    let out = composites(w, h, &plates, files);
    let data = decoded_cmyk(&out[0], w, h);
    for (i, &v) in data.iter().enumerate() {
        let want = 255 - ink[i % 4];
        assert!(v.abs_diff(want) <= 1, "байт {i}: {v} против {want}");
    }
}

const GS: &str = "/opt/homebrew/bin/gs";

/// Идёт ли сверка с gs: как `gs_ready` в `tests/gs_composite.rs` — вне macOS и при
/// `PDFE_GSREF_SKIP=1` пропуск.
fn gs_ready(test: &str) -> bool {
    if !cfg!(target_os = "macos") {
        eprintln!("{test}: пропуск — сверка с gs только на macOS");
        return false;
    }
    if std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("{test}: пропуск — PDFE_GSREF_SKIP=1");
        return false;
    }
    true
}

/// Страница 40 × 24 pt из сплошных процессных заливок.
fn solid_pdf() -> Vec<u8> {
    let content = "0.3 0 0 0 k 0 0 16 24 re f 0 0.6 0.2 0.1 k 16 0 13 24 re f \
                   0.1 0.9 0.8 0.05 k 29 0 11 12 re f 0 0 0 1 k 29 12 11 12 re f";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 24] /Contents 4 0 R >>".to_string(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        ),
    ];
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for at in offsets {
        pdf.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

fn gs(device: &str, input: &Path, output: &Path) -> Vec<u8> {
    let status = Command::new(GS)
        .args([
            "-q",
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-r72",
            "-dJPEGQ=75",
        ])
        .arg(format!("-sDEVICE={device}"))
        .arg(format!("-sOutputFile={}", output.display()))
        .arg(input)
        .status()
        .unwrap();
    assert!(status.success(), "gs {device}: {status}");
    std::fs::read(output).unwrap()
}

/// Сверка с gs: `jpegcmyk` gs и `ifpdf_jpeg` от 255 − композита `pamcmyk32` gs той же
/// страницы (качество 75) после декодера — ±2. Наш композит равен `pamcmyk32` gs (П3),
/// файл `PageWriter` — `ifpdf_jpeg` от него (тест выше): сверяется запись JPEG.
#[test]
fn jpeg_composite_matches_gs_after_decoding() {
    if !gs_ready("jpeg_composite_matches_gs_after_decoding") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("pdfe-plates-jpegcmyk-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("solid").with_extension("pdf");
    std::fs::write(&input, solid_pdf()).unwrap();
    let pam = gs(
        "pamcmyk32",
        &input,
        &dir.join("composite").with_extension("pam"),
    );
    let jpeg = gs(
        "jpegcmyk",
        &input,
        &dir.join("composite").with_extension("jpg"),
    );
    std::fs::remove_dir_all(&dir).unwrap();
    let (w, h) = (40, 24);
    let composite = pam_data(&pam);
    assert_eq!(composite.len(), w as usize * h as usize * 4);
    let theirs = decoded_cmyk(&jpeg, w, h);
    let ours = decoded_cmyk(&encode_inverted(w, h, composite, 75, None), w, h);
    let worst = theirs
        .iter()
        .zip(&ours)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    assert!(worst <= 2, "наибольшая разница {worst}");
}
