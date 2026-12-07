//! `pdfwrite`: ключи изображений (бриф S1-56, П3): строки таблицы «Ключи gs →
//! `ImagePlan`» — код и поле плана; тип C по умолчанию, размеры и фильтр выхода против gs
//! (живой gs — через `gsref`, если манифест сходится), предупреждения, копия без ключей.

mod common;

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use common::{dir, page_pdf, raws, stream};
use pdfe_downsample::{
    ClassEncode, Downsample, ImagePlan, Kind, MonoDownsample, MonoEncode, Recompress, Reencode,
};
use pdfe_engine_cli::gs::parse::{self, Item};
use pdfe_engine_cli::pdfwrite::plan::images;
use pdfe_engine_cli::{GsEnv, run};

const GS: &str = gsref::manifest::DEFAULT_GS;

/// Итог запуска в процессе.
struct Ran {
    code: i32,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite <ключи> -o <d>/o.pdf <d>/in.pdf` в процессе.
fn pdfwrite(d: &Path, keys: &[&str]) -> Ran {
    let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into()];
    all.extend(keys.iter().map(OsString::from));
    all.extend(["-o".into(), d.join("o.pdf").into(), d.join("in.pdf").into()]);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    Ran {
        code,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

/// Живой gs 10.08.0 с теми же ключами; `None` — gs нет или манифест не сходится.
fn gs(d: &Path, keys: &[&str]) -> Option<Vec<u8>> {
    gsref::manifest::verify(Path::new(GS)).ok()?;
    let out = d.join("gs.pdf");
    let status = Command::new(GS)
        .args(["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=pdfwrite"])
        .args(keys)
        .arg(format!("-sOutputFile={}", out.display()))
        .arg(d.join("in.pdf"))
        .status()
        .ok()?;
    assert!(status.success(), "gs {keys:?}");
    std::fs::read(out).ok()
}

/// Шум 8 бит (детерминированный LCG); у gs и у нас — `FlateDecode` при `Auto`.
fn noise(n: usize) -> Vec<u8> {
    let mut x: u32 = 0x5156_0056;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

/// Страница с изображением `w × h` (`/ASCIIHexDecode`, без потерь) в `size` pt.
fn image_pdf(space: &str, bits: u32, w: usize, h: usize, size: u32) -> Vec<u8> {
    let n = if space == "/DeviceRGB" { 3 } else { 1 };
    let bytes = (w * n * bits as usize).div_ceil(8) * h;
    data_pdf(space, bits, w, h, size, &noise(bytes))
}

/// То же с отсчётами `data`.
fn data_pdf(space: &str, bits: u32, w: usize, h: usize, size: u32, data: &[u8]) -> Vec<u8> {
    let hex: String = data.iter().map(|b| format!("{b:02X}")).collect();
    page_pdf(
        &format!("q {size} 0 0 {size} 0 0 cm /Im0 Do Q"),
        "/XObject << /Im0 5 0 R >>",
        "",
        "",
        &[stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace {space} \
                 /BitsPerComponent {bits} /Filter /ASCIIHexDecode"
            ),
            &format!("{hex}>"),
        )],
    )
}

/// «Фото» RGB 8 бит — вход `photo300` фикстуры `auto.txt` П1
/// (`pdfe-image/examples/gs_fixtures.rs`): gs без ключей выбирает `DCTDecode`.
fn photo(w: u32, h: u32) -> Vec<u8> {
    let mut x: u32 = 7;
    let mut out = Vec::new();
    for y in 0..h {
        for i in 0..w {
            for base in [i * 255 / w, y * 255 / h, (i + y) * 127 / (w + h)] {
                x = (x.wrapping_mul(1_103_515_245).wrapping_add(12_345)) & 0x7FFF_FFFF;
                let noise = i64::from((x >> 16) % 41) - 20;
                out.push((i64::from(base) + noise).clamp(0, 255) as u8);
            }
        }
    }
    out
}

/// Число после имени `key` в байтах объекта.
fn number(raw: &[u8], key: &[u8]) -> Option<u32> {
    let at = raw.windows(key.len()).position(|w| w == key)? + key.len();
    let text: String = raw[at..]
        .iter()
        .skip_while(|b| b.is_ascii_whitespace())
        .take_while(|b| b.is_ascii_digit())
        .map(|b| char::from(*b))
        .collect();
    text.parse().ok()
}

/// Изображения выхода: размеры и фильтр (`DCTDecode`, `FlateDecode`, …).
fn images_of(pdf: &[u8]) -> Vec<(u32, u32, String)> {
    let mut out = Vec::new();
    for raw in raws(pdf).values() {
        let dict_end = raw
            .windows(6)
            .position(|w| w == b"stream")
            .unwrap_or(raw.len());
        let dict = String::from_utf8_lossy(&raw[..dict_end]).replace(' ', "");
        if !dict.contains("/Subtype/Image") {
            continue;
        }
        let filter = [
            "DCTDecode",
            "FlateDecode",
            "ASCIIHexDecode",
            "CCITTFaxDecode",
        ]
        .into_iter()
        .find(|f| dict.contains(&format!("/{f}")))
        .unwrap_or("none");
        out.push((
            number(&raw[..dict_end], b"/Width").unwrap_or(0),
            number(&raw[..dict_end], b"/Height").unwrap_or(0),
            filter.to_owned(),
        ));
    }
    out
}

/// План по командной строке.
fn plan_of(line: &str) -> Option<ImagePlan> {
    let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    let items = parse::parse(&words, &mut |p| Err(format!("{p}: нет @-файлов"))).expect("разбор");
    let switches: Vec<_> = items
        .into_iter()
        .filter_map(|i| match i {
            Item::Switch(s) => Some(s),
            _ => None,
        })
        .collect();
    images::plan(&switches)
}

fn down(target: f64, threshold: f64, kind: Kind) -> Option<Downsample> {
    Some(Downsample {
        target,
        threshold,
        kind,
    })
}

/// Строки таблицы — поле `ImagePlan` (умолчания — набор `/default`, `research/24`
/// §10.13.4; порог вне [1, 10] — 1,5 у C и 2,0 у G и M, цель меньше 1 — 1, §10.2).
#[test]
fn rows_fill_plan() {
    assert!(plan_of("").is_none());
    assert!(plan_of("-dDownsampleColorImages=false -dColorImageResolution=72").is_none());
    assert!(plan_of("-dAutoFilterColorImages=false -dColorImageFilter=/FlateEncode").is_none());
    assert!(plan_of("-dPassThroughJPXImages=true -dColorImageDepth=4").is_none());
    let p = plan_of("-dDownsampleColorImages=true").expect("план");
    assert_eq!(p.color.downsample, down(150.0, 1.5, Kind::Bicubic));
    assert_eq!(p.gray.downsample, None);
    assert_eq!(p.color.encode, ClassEncode::Auto(DCT));
    assert_eq!(p.color.recompress, Recompress::Off);
    assert_eq!(p.reencode_dct, Reencode::Off);
    let p = plan_of("-dDownsampleGrayImages=true -dDownsampleMonoImages=true").expect("план");
    assert_eq!(p.gray.downsample, down(150.0, 1.5, Kind::Subsample));
    assert_eq!(
        p.mono.downsample,
        Some(MonoDownsample {
            target: 300.0,
            threshold: 1.5
        })
    );
    assert_eq!(p.mono.encode, MonoEncode::Ccitt);
    let p = plan_of(
        "-dDownsampleColorImages=true -dDownsampleGrayImages=true -dColorImageResolution=105 \
         -dGrayImageResolution=0 -dColorImageDownsampleThreshold=0.5 \
         -dGrayImageDownsampleThreshold=11 -dColorImageDownsampleType=/Average \
         -dGrayImageDownsampleType=/Bicubic -dColorImageDepth=4 -dGrayImageDepth=16",
    )
    .expect("план");
    assert_eq!(p.color.downsample, down(105.0, 1.5, Kind::Average));
    assert_eq!(p.gray.downsample, down(1.0, 2.0, Kind::Bicubic));
    assert_eq!((p.color.depth, p.gray.depth), (Some(4), None));
    let p =
        plan_of("-dDownsampleGrayImages=true -dGrayImageDownsampleThreshold=1.7").expect("план");
    assert_eq!(p.gray.downsample, down(150.0, 1.7, Kind::Subsample));
    let p = plan_of("-dAutoFilterColorImages=true").expect("план");
    assert_eq!(
        (p.color.encode, p.color.recompress),
        (ClassEncode::Auto(DCT), Recompress::Auto)
    );
    let p = plan_of("-dAutoFilterGrayImages=false").expect("план");
    assert_eq!(
        (p.gray.encode, p.gray.recompress),
        (ClassEncode::Dct(DCT), Recompress::Lossy)
    );
    let p = plan_of(
        "-dDownsampleColorImages=true -dAutoFilterColorImages=false -dColorImageFilter=/LZWEncode",
    )
    .expect("план");
    assert_eq!(
        (p.color.encode, p.color.recompress),
        (ClassEncode::Flate, Recompress::Off)
    );
    let p = plan_of("-dDownsampleColorImages=true -dEncodeColorImages=false").expect("план");
    assert_eq!(p.color.encode, ClassEncode::Plain);
    let p = plan_of("-dDownsampleMonoImages=true -dMonoImageFilter=/LZWEncode").expect("план");
    assert_eq!(p.mono.encode, MonoEncode::Flate);
    let p = plan_of("-dDownsampleMonoImages=true -dEncodeMonoImages=false").expect("план");
    assert_eq!(p.mono.encode, MonoEncode::Plain);
    let p = plan_of("-dPassThroughJPEGImages=true").expect("план");
    assert_eq!(p.reencode_dct, Reencode::Masked);
    let p = plan_of("-dPassThroughJPEGImages=false -dPassThroughJPXImages=false").expect("план");
    assert_eq!((p.reencode_dct, p.reencode_jpx), (Reencode::All, true));
    // Последнее значение сильнее.
    let p = plan_of(
        "-dColorImageResolution=300 -dDownsampleColorImages=true -dColorImageResolution=72",
    )
    .expect("план");
    assert_eq!(p.color.downsample, down(72.0, 1.5, Kind::Bicubic));
}

const DCT: pdfe_downsample::Dct = pdfe_downsample::Dct {
    scale: 90,
    sampling: pdfe_downsample::Subsampling::S420,
    transform: None,
};

/// Коды строк: отказы — код 1, файла нет; «не применяется» — код 0 и одна строка
/// `Warning: switch.ignored`.
#[test]
fn row_codes() {
    let d = dir("pdfwrite_images_codes");
    std::fs::write(d.join("in.pdf"), image_pdf("/DeviceGray", 1, 64, 64, 50)).expect("запись");
    for keys in [
        &["-dPDFSETTINGS=/screen"][..],
        &[
            "-dDownsampleColorImages=true",
            "-dColorImageResolution=72.0",
        ],
        &["-dColorImageResolution=43.2"],
        &["-dColorImageFilter=/JPXEncode"],
        &["-dGrayImageFilter=/RunLengthEncode"],
        &["-dMonoImageDepth=4"],
        &["-dColorImageDownsampleType=/Foo"],
    ] {
        let _ = std::fs::remove_file(d.join("o.pdf"));
        let r = pdfwrite(&d, keys);
        assert_eq!(r.code, 1, "{keys:?}: {}", r.err);
        assert!(
            r.err.starts_with("Error: switch.unsupported: "),
            "{keys:?}: {}",
            r.err
        );
        assert!(!d.join("o.pdf").exists(), "{keys:?}");
    }
    for (keys, warned) in [
        (
            &[
                "-dDownsampleMonoImages=true",
                "-dMonoImageDownsampleType=/Average",
            ][..],
            "-dMonoImageDownsampleType=/Average",
        ),
        (
            &[
                "-dDownsampleMonoImages=true",
                "-dMonoImageFilter=/RunLengthEncode",
            ],
            "-dMonoImageFilter=/RunLengthEncode",
        ),
    ] {
        let r = pdfwrite(&d, keys);
        assert_eq!(r.code, 0, "{keys:?}: {}", r.err);
        let lines: Vec<&str> = r
            .err
            .lines()
            .filter(|l| l.starts_with("Warning:"))
            .collect();
        assert_eq!(
            lines,
            [format!("Warning: switch.ignored: {warned}")],
            "{keys:?}"
        );
    }
}

/// Тип C без ключа — Bicubic (`research/24` §10.13.4; М§4): 300×300 в 100 pt (216 ppi),
/// цель 105 — f = 2,057: Bicubic — 145×145, Subsample было бы 150×150 (§1); цель 72 —
/// 100×100; размеры и фильтр — как у gs.
#[test]
fn color_default_kind_is_bicubic() {
    let d = dir("pdfwrite_images_bicubic");
    std::fs::write(d.join("in.pdf"), image_pdf("/DeviceRGB", 8, 300, 300, 100)).expect("запись");
    let flate = [
        "-dAutoFilterColorImages=false",
        "-dColorImageFilter=/FlateEncode",
    ];
    for (res, side) in [("105", 145), ("72", 100)] {
        let mut keys = vec!["-dDownsampleColorImages=true".to_owned()];
        keys.push(format!("-dColorImageResolution={res}"));
        keys.extend(flate.map(str::to_owned));
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        let r = pdfwrite(&d, &keys);
        assert_eq!(r.code, 0, "{}", r.err);
        let ours = images_of(&std::fs::read(d.join("o.pdf")).expect("выход"));
        assert_eq!(ours, [(side, side, "FlateDecode".to_owned())], "{res}");
        if let Some(theirs) = gs(&d, &keys) {
            assert_eq!(images_of(&theirs), ours, "gs, {res}");
        }
    }
}

/// Цель без `-d*ImageResolution` — как у gs без `-dPDFSETTINGS` (замер: 150 у цветных и
/// серых, справка пишет 72; постановление 3 S1-56, п. 3): 600 ppi → размер gs.
#[test]
fn default_target_is_gs() {
    let d = dir("pdfwrite_images_default_target");
    let keys = [
        "-dDownsampleColorImages=true",
        "-dDownsampleGrayImages=true",
        "-dAutoFilterColorImages=false",
        "-dColorImageFilter=/FlateEncode",
        "-dAutoFilterGrayImages=false",
        "-dGrayImageFilter=/FlateEncode",
    ];
    for space in ["/DeviceRGB", "/DeviceGray"] {
        std::fs::write(d.join("in.pdf"), image_pdf(space, 8, 600, 600, 72)).expect("запись");
        let r = pdfwrite(&d, &keys);
        assert_eq!(r.code, 0, "{}", r.err);
        let ours = images_of(&std::fs::read(d.join("o.pdf")).expect("выход"));
        assert_ne!(ours[0].0, 600, "{space}: не понижено");
        if let Some(theirs) = gs(&d, &keys) {
            assert_eq!(images_of(&theirs), ours, "gs, {space}");
        }
    }
}

/// `-dColorImageFilter=/LZWEncode -dAutoFilterColorImages=false` — `FlateDecode` и одна
/// строка `Warning: switch.ignored` (строение записи; gs пишет LZW, М§7).
#[test]
fn lzw_written_as_flate() {
    let d = dir("pdfwrite_images_lzw");
    std::fs::write(d.join("in.pdf"), image_pdf("/DeviceRGB", 8, 300, 300, 100)).expect("запись");
    let r = pdfwrite(
        &d,
        &[
            "-dDownsampleColorImages=true",
            "-dColorImageResolution=72",
            "-dColorImageFilter=/LZWEncode",
            "-dAutoFilterColorImages=false",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let ours = images_of(&std::fs::read(d.join("o.pdf")).expect("выход"));
    assert_eq!(ours, [(100, 100, "FlateDecode".to_owned())]);
    let lines: Vec<&str> = r
        .err
        .lines()
        .filter(|l| l.starts_with("Warning:"))
        .collect();
    assert_eq!(
        lines,
        ["Warning: switch.ignored: -dColorImageFilter=/LZWEncode"]
    );
}

/// Явный `-dAutoFilterColorImages=true` — «фото» без потерь в DCT, как gs (М§7, фикстура
/// `auto.txt` П1); без ключа — изображение байт в байт (С-3).
#[test]
fn explicit_autofilter_recompresses_photo() {
    let d = dir("pdfwrite_images_auto");
    let data = photo(300, 300);
    let fixture = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pdfe-image/tests/fixtures/downsample/auto.txt"
    ))
    .expect("фикстура auto.txt");
    let line = format!("photo300 {} DCTDecode", gsref::hex(&gsref::sha256(&data)));
    assert!(fixture.lines().any(|l| l == line), "{line}");
    let input = data_pdf("/DeviceRGB", 8, 300, 300, 300, &data);
    std::fs::write(d.join("in.pdf"), &input).expect("запись");
    let r = pdfwrite(&d, &["-dAutoFilterColorImages=true"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let ours = images_of(&std::fs::read(d.join("o.pdf")).expect("выход"));
    assert_eq!(ours, [(300, 300, "DCTDecode".to_owned())]);
    if let Some(theirs) = gs(&d, &["-dAutoFilterColorImages=true"]) {
        assert_eq!(images_of(&theirs), ours, "gs");
    }
    let r = pdfwrite(&d, &[]);
    assert_eq!(r.code, 0, "{}", r.err);
    let image = |pdf: &[u8]| {
        raws(pdf)
            .into_values()
            .find(|raw| raw.windows(6).any(|w| w == b"/Image"))
            .expect("изображение")
    };
    assert_eq!(
        image(&std::fs::read(d.join("o.pdf")).expect("выход")),
        image(&input)
    );
}
