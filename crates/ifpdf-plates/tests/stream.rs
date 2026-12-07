//! A8 (бриф S1-36, Р5): файлы пластин побайтно как до задачи. Суммы `EXPECTED` сняты с
//! писателей до S1-36 (буфер целиком, один поток) на синтетике нескольких полос TIFF, 8 и
//! 16 бит, композите, PNG и JPEG. Новые писатели строками дают те же байты при любой
//! нарезке строк и любом числе потоков.
//!
//! Печать сумм — `PDFE_PLATES_PRINT=1 cargo test -p ifpdf-plates --test stream -- --nocapture`.

use std::io::{Cursor, Seek, SeekFrom, Write};
use std::time::Duration;

use ifpdf_plates::{
    Bits, Equivalent, Error, FileContent, FileFormat, FileSpec, Ink, PageWriter, PlateSpec,
    TiffCompression, jpeg_gray, png_gray, tiff_composite, tiff_gray,
};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

/// Пластина 8 бит: строки серий (краска, ширина серии от строки), шума и пустые.
fn plate8(w: usize, h: usize, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    let mut out = vec![0u8; w * h];
    for (y, row) in out.chunks_mut(w).enumerate() {
        match y % 5 {
            0 => {}
            1 | 2 => {
                let run = 1 + (rng.next() % 97) as usize;
                let mut v = rng.next() as u8;
                for (x, px) in row.iter_mut().enumerate() {
                    if x % run == 0 {
                        v = rng.next() as u8;
                    }
                    *px = v;
                }
            }
            3 => row.iter_mut().for_each(|px| *px = rng.next() as u8),
            _ => row.fill((y % 256) as u8),
        }
    }
    out
}

fn plate16(w: usize, h: usize, seed: u64) -> Vec<u16> {
    let bytes = plate8(w, h, seed);
    let mut rng = Rng(seed ^ 0x9e37);
    bytes
        .iter()
        .map(|&v| (u16::from(v) << 8) | (rng.next() as u16 & 0x0f))
        .collect()
}

/// Файлы случаев: имя и байты писателей.
fn cases() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let lzw = TiffCompression::Lzw;
    let raw = TiffCompression::None;
    // 517 байт строки — 126 строк в полосе TIFF, 3 полосы; 4000 — 16 строк, 44 полосы.
    for (w, h) in [(517u32, 300u32), (4000, 700), (1, 1), (70_000, 3)] {
        let ink = plate8(w as usize, h as usize, u64::from(w) * 31 + u64::from(h));
        for (name, c) in [("lzw", lzw), ("raw", raw)] {
            out.push((
                format!("tiff8 {name} {w}x{h}"),
                tiff_gray(w, h, Ink::U8(&ink), 300, c, u64::MAX).unwrap(),
            ));
        }
        out.push((
            format!("tiff8 empty {w}x{h}"),
            tiff_gray(w, h, Ink::Empty(Bits::Eight), 300, lzw, u64::MAX).unwrap(),
        ));
        out.push((
            format!("png8 {w}x{h}"),
            png_gray(w, h, Ink::U8(&ink), 300, u64::MAX).unwrap(),
        ));
        if w <= 65_500 {
            for q in [75u8, 100] {
                out.push((
                    format!("jpeg q{q} {w}x{h}"),
                    jpeg_gray(w, h, Ink::U8(&ink), 300, q).unwrap(),
                ));
            }
        }
    }
    for (w, h) in [(300u32, 250u32), (2000, 90)] {
        let ink = plate16(w as usize, h as usize, u64::from(w) + 7);
        out.push((
            format!("tiff16 lzw {w}x{h}"),
            tiff_gray(w, h, Ink::U16(&ink), 600, lzw, u64::MAX).unwrap(),
        ));
        out.push((
            format!("tiff16 empty {w}x{h}"),
            tiff_gray(w, h, Ink::Empty(Bits::Sixteen), 600, lzw, u64::MAX).unwrap(),
        ));
        out.push((
            format!("png16 {w}x{h}"),
            png_gray(w, h, Ink::U16(&ink), 600, u64::MAX).unwrap(),
        ));
        out.push((
            format!("png16 empty {w}x{h}"),
            png_gray(w, h, Ink::Empty(Bits::Sixteen), 600, u64::MAX).unwrap(),
        ));
    }
    // Композит: четыре процессные, плашка с эквивалентом и пустая пластина.
    let (w, h) = (611u32, 333u32);
    let plates: Vec<Vec<u8>> = (0..5)
        .map(|i| plate8(w as usize, h as usize, 100 + i))
        .collect();
    let mut inks: Vec<(Ink<'_>, Equivalent)> = plates
        .iter()
        .take(4)
        .zip(Equivalent::PROCESS)
        .map(|(p, e)| (Ink::U8(p), e))
        .collect();
    inks.push((Ink::U8(&plates[4]), Equivalent([1000, 20000, 32760, 500])));
    inks.push((Ink::Empty(Bits::Eight), Equivalent([32760, 32760, 0, 0])));
    for (name, c) in [("lzw", lzw), ("raw", raw)] {
        out.push((
            format!("composite {name} {w}x{h}"),
            tiff_composite(w, h, &inks, 1200, c, u64::MAX).unwrap(),
        ));
    }
    out
}

const EXPECTED: &[(&str, &str)] = &[
    (
        "tiff8 lzw 517x300",
        "62a04a97807b74bb51826e6bfc4c9a3da5de29de5904031fbcda5efa1928b3e8",
    ),
    (
        "tiff8 raw 517x300",
        "d4c8f120f5896da7f3db8e4f8bca19d836079eeb9b5eb23f032554ae0a13e935",
    ),
    (
        "tiff8 empty 517x300",
        "c3d5d7a821915e9f206964602ba4f00e9e0ffe1e421f9cc0d5b086e9b6602284",
    ),
    (
        "png8 517x300",
        "5ed7932c4ddb19ed0c954da4934f819b3b28e4b37b9afc25c4b1435309d535c4",
    ),
    (
        "jpeg q75 517x300",
        "627003d52e0c878a7f32318a19b6db4b650237895743b67d38bbd0f62009e87d",
    ),
    (
        "jpeg q100 517x300",
        "cd361760dfd5ac711044af60b71648b6e24e5c6017b942ea805c171e78d348e3",
    ),
    (
        "tiff8 lzw 4000x700",
        "9dd803ea4ea12ad0808242692937490bbec206577534ffe33a47a7fe803bf06f",
    ),
    (
        "tiff8 raw 4000x700",
        "187ff8d17ed62da8eb4efeebd613d78b6554713371e672df67b0c1851f629760",
    ),
    (
        "tiff8 empty 4000x700",
        "861853067dacdef8427afb1864ff86ed51f8f7b73a4ebef6de1e6f2078544bb1",
    ),
    (
        "png8 4000x700",
        "abde5d81d3db762d06b3f211fb1a1ff5d7e86c1493cea169ff60b26199570212",
    ),
    (
        "jpeg q75 4000x700",
        "43948fd049f66fea5d028a101ac5c001d6fcab8db51cb26f53c78e907dd52dbe",
    ),
    (
        "jpeg q100 4000x700",
        "a7e0eda61a24d4904945e125923d55e716acbd6744cd64a37b17cb3b46fa2f26",
    ),
    (
        "tiff8 lzw 1x1",
        "f7f09754e14046574f74b90ad80aed3c0f25b95517a05b0b3758670f25b5a286",
    ),
    (
        "tiff8 raw 1x1",
        "0330cf8c560f26843f36a1a81befea6e764ce0849b7f4f14c9299223a17c97f0",
    ),
    (
        "tiff8 empty 1x1",
        "f7f09754e14046574f74b90ad80aed3c0f25b95517a05b0b3758670f25b5a286",
    ),
    (
        "png8 1x1",
        "97b9fadc55cb19d070046e090705c9ff7fe65b3ddcafe27fb761d0e14f531b30",
    ),
    (
        "jpeg q75 1x1",
        "7701a311d63fe22b884c6172447f72a9341a05d52c51eb45b686ad56e4289ea9",
    ),
    (
        "jpeg q100 1x1",
        "25a0564902573ac765802f04761d69f8acc4e28da1dadb7247902c30c087bb09",
    ),
    (
        "tiff8 lzw 70000x3",
        "17bed07de45ba83a9d1a893f30ee134e5f03b8a17aa322e1737fa9df4d6a413a",
    ),
    (
        "tiff8 raw 70000x3",
        "62129c40d4a6ba5710eb696b384ab47c662000bb7370318124e069d028f473f0",
    ),
    (
        "tiff8 empty 70000x3",
        "68d942b1133162f21425b8a67c20dca4948f96288c817b0cda55811931d07c54",
    ),
    (
        "png8 70000x3",
        "39424a4ad717d7a99cfc318de1735d143ba855f143ecca07a801394b9840e84a",
    ),
    (
        "tiff16 lzw 300x250",
        "e5d46b4163c0d48566cd93cc03ab8d339d52115a528fda16fa1748e1f7dd2e70",
    ),
    (
        "tiff16 empty 300x250",
        "176485f388c8b08aa57e05582d523566493ace0a7856f9408d3433e528106543",
    ),
    (
        "png16 300x250",
        "ae37447327a8e2428b5fe1c52e50f7541205baa7bb88a5c73fdf525a2c05bbc0",
    ),
    (
        "png16 empty 300x250",
        "6212f78459421f0bf8abc9d6c1576bacbed428cc3821823146916cfb6d98bd45",
    ),
    (
        "tiff16 lzw 2000x90",
        "ef635f5f4f0d5ef707dc06e97cb445a0f2198a88e63d6a63047c12f2e597e6b7",
    ),
    (
        "tiff16 empty 2000x90",
        "80c3303f84f703587bc7007e328073abf76d00af013b4f796645e0f8762d6075",
    ),
    (
        "png16 2000x90",
        "343fb7336c9034312b1680e20cfbd2773da100e89d24934075c38c8885acd5b0",
    ),
    (
        "png16 empty 2000x90",
        "d0c63e183ae38a28ca743e7612cc3c150f408a58cefa360d742222af3acac5c6",
    ),
    (
        "composite lzw 611x333",
        "ed508727e0cc6e728c979549c839978a3882e72a2dc4419d87ad8f030deeef46",
    ),
    (
        "composite raw 611x333",
        "6109233c4f8f299ff713d94a4ad4f982dd6b4bff481a20586d83b824deb5c0c8",
    ),
];

#[test]
fn files_are_the_bytes_before_s1_36() {
    let got: Vec<(String, String)> = cases()
        .into_iter()
        .map(|(name, bytes)| (name, gsref::hex(&gsref::sha256(&bytes))))
        .collect();
    if std::env::var_os("PDFE_PLATES_PRINT").is_some() {
        for (name, sum) in &got {
            println!("    (\"{name}\", \"{sum}\"),");
        }
    }
    let expected: Vec<(String, String)> = EXPECTED
        .iter()
        .map(|(n, s)| (n.to_string(), s.to_string()))
        .collect();
    assert_eq!(got, expected);
}

/// Нарезки строк: целиком, по 1, 2, 7, 64 и случайная (зерно — в тексте ошибки).
fn cuts(h: u32, seed: u64) -> Vec<(String, Vec<u32>)> {
    let mut out = vec![("целиком".to_string(), vec![h])];
    for step in [1u32, 2, 7, 64] {
        let mut parts = Vec::new();
        let mut left = h;
        while left > 0 {
            let n = step.min(left);
            parts.push(n);
            left -= n;
        }
        out.push((format!("по {step}"), parts));
    }
    let mut rng = Rng(seed);
    let mut parts = Vec::new();
    let mut left = h;
    while left > 0 {
        let n = (1 + rng.next() % 150) as u32;
        let n = n.min(left);
        parts.push(n);
        left -= n;
    }
    out.push((format!("случайно, зерно {seed}"), parts));
    out
}

/// Страница через [`PageWriter`]: файлы `files` (содержимое, формат), нарезка `parts`,
/// `threads` потоков; байты файлов по порядку.
#[allow(clippy::too_many_arguments)]
fn page(
    w: u32,
    h: u32,
    dpi: u32,
    specs: &[PlateSpec],
    plates: &[Ink<'_>],
    files: &[(FileContent, FileFormat)],
    parts: &[u32],
    threads: usize,
) -> Result<Vec<Vec<u8>>, Error> {
    let outs = files
        .iter()
        .map(|&(content, format)| FileSpec::new(content, format, Cursor::new(Vec::new())))
        .collect();
    let mut writer = PageWriter::new(w, h, dpi, specs.to_vec(), outs, threads, u64::MAX)?;
    let mut y0 = 0u32;
    for &n in parts {
        let band: Vec<Ink<'_>> = plates
            .iter()
            .map(|ink| {
                let (a, b) = ((y0 * w) as usize, ((y0 + n) * w) as usize);
                match ink {
                    Ink::U8(data) => Ink::U8(&data[a..b]),
                    Ink::U16(data) => Ink::U16(&data[a..b]),
                    Ink::Empty(bits) => Ink::Empty(*bits),
                }
            })
            .collect();
        writer.rows(y0, n, &band)?;
        y0 += n;
    }
    let files = writer.finish()?;
    Ok(files
        .into_iter()
        .map(|(cursor, len)| {
            let bytes = cursor.into_inner();
            assert_eq!(bytes.len() as u64, len, "длина файла");
            bytes
        })
        .collect())
}

/// Р5, A8: страница из шести пластин 8 бит в TIFF LZW, TIFF без сжатия, PNG, JPEG и
/// композит — при любой нарезке строк и 1 или 4 потоках каждый файл побайтно равен функции
/// одного файла (опора — суммы `EXPECTED` выше).
#[test]
fn page_writer_is_the_single_file_writers_8() {
    let (w, h) = (523u32, 389u32);
    let data: Vec<Vec<u8>> = (0..5)
        .map(|i| plate8(w as usize, h as usize, 500 + i))
        .collect();
    let mut plates: Vec<Ink<'_>> = data.iter().map(|d| Ink::U8(d)).collect();
    plates.insert(2, Ink::Empty(Bits::Eight));
    let equivalents = [
        Some(Equivalent::PROCESS[0]),
        Some(Equivalent::PROCESS[1]),
        Some(Equivalent::PROCESS[2]),
        Some(Equivalent::PROCESS[3]),
        Some(Equivalent([1000, 20000, 32760, 500])),
        None,
    ];
    let specs: Vec<PlateSpec> = equivalents
        .iter()
        .map(|&equivalent| PlateSpec {
            bits: Bits::Eight,
            equivalent,
        })
        .collect();
    let lzw = FileFormat::Tiff(TiffCompression::Lzw);
    let files = vec![
        (FileContent::Plate(0), lzw),
        (FileContent::Plate(1), FileFormat::Png),
        (FileContent::Plate(2), lzw),
        (FileContent::Plate(3), FileFormat::Jpeg { quality: 80 }),
        (
            FileContent::Plate(4),
            FileFormat::Tiff(TiffCompression::None),
        ),
        (FileContent::Plate(5), lzw),
        (FileContent::Composite, lzw),
    ];
    let one = |i: usize, format: FileFormat| -> Vec<u8> {
        match format {
            FileFormat::Tiff(c) => tiff_gray(w, h, plates[i], 300, c, u64::MAX).unwrap(),
            FileFormat::Png => png_gray(w, h, plates[i], 300, u64::MAX).unwrap(),
            FileFormat::Jpeg { quality } => jpeg_gray(w, h, plates[i], 300, quality).unwrap(),
            FileFormat::Pam => unreachable!("PAM — только композит"),
            FileFormat::Psd => unreachable!("PSD — только файл каналов"),
        }
    };
    let composite: Vec<(Ink<'_>, Equivalent)> = plates
        .iter()
        .zip(&equivalents)
        .filter_map(|(ink, e)| e.map(|e| (*ink, e)))
        .collect();
    let expected: Vec<Vec<u8>> = files
        .iter()
        .map(|&(content, format)| match content {
            FileContent::Plate(i) => one(i, format),
            FileContent::Composite => {
                tiff_composite(w, h, &composite, 300, TiffCompression::Lzw, u64::MAX).unwrap()
            }
        })
        .collect();
    for (name, parts) in cuts(h, 0x5136) {
        for threads in [1, 4] {
            let got = page(w, h, 300, &specs, &plates, &files, &parts, threads).unwrap();
            for (k, (g, e)) in got.iter().zip(&expected).enumerate() {
                assert!(
                    g == e,
                    "файл {k} ({:?}), {name}, потоков {threads}",
                    files[k]
                );
            }
        }
    }
}

/// То же на 16 битах: TIFF LZW и PNG (big-endian), пустая пластина.
#[test]
fn page_writer_is_the_single_file_writers_16() {
    let (w, h) = (301u32, 257u32);
    let a = plate16(w as usize, h as usize, 9);
    let b = plate16(w as usize, h as usize, 10);
    let plates = [Ink::U16(&a), Ink::Empty(Bits::Sixteen), Ink::U16(&b)];
    let specs = [PlateSpec {
        bits: Bits::Sixteen,
        equivalent: None,
    }; 3];
    let lzw = FileFormat::Tiff(TiffCompression::Lzw);
    let files = vec![
        (FileContent::Plate(0), lzw),
        (FileContent::Plate(1), lzw),
        (FileContent::Plate(2), FileFormat::Png),
        (FileContent::Plate(0), FileFormat::Png),
    ];
    let expected = vec![
        tiff_gray(w, h, plates[0], 600, TiffCompression::Lzw, u64::MAX).unwrap(),
        tiff_gray(w, h, plates[1], 600, TiffCompression::Lzw, u64::MAX).unwrap(),
        png_gray(w, h, plates[2], 600, u64::MAX).unwrap(),
        png_gray(w, h, plates[0], 600, u64::MAX).unwrap(),
    ];
    for (name, parts) in cuts(h, 0x16) {
        for threads in [1, 4] {
            let got = page(w, h, 600, &specs, &plates, &files, &parts, threads).unwrap();
            assert!(got == expected, "{name}, потоков {threads}");
        }
    }
}

/// BigTIFF (Р5): серая пластина 8 и 16 бит и композит читаются читателем `gsref` с теми же
/// отсчётами; `tiffinfo -D` (libtiff), если есть, читает и разжимает без ошибки.
#[test]
fn bigtiff_reads_back() {
    let (w, h) = (700u32, 300u32);
    let a = plate8(w as usize, h as usize, 77);
    let b = plate16(w as usize, h as usize, 78);
    let specs = [
        PlateSpec {
            bits: Bits::Eight,
            equivalent: Some(Equivalent::PROCESS[1]),
        },
        PlateSpec {
            bits: Bits::Sixteen,
            equivalent: None,
        },
    ];
    let lzw = FileFormat::Tiff(TiffCompression::Lzw);
    let mut outs = Vec::new();
    for content in [
        FileContent::Plate(0),
        FileContent::Plate(1),
        FileContent::Composite,
    ] {
        let mut spec = FileSpec::new(content, lzw, Cursor::new(Vec::new()));
        spec.force_big = true;
        outs.push(spec);
    }
    let mut writer = PageWriter::new(w, h, 300, specs.to_vec(), outs, 3, u64::MAX).unwrap();
    writer
        .rows(0, 100, &[Ink::U8(&a[..70_000]), Ink::U16(&b[..70_000])])
        .unwrap();
    writer
        .rows(100, 200, &[Ink::U8(&a[70_000..]), Ink::U16(&b[70_000..])])
        .unwrap();
    let files: Vec<Vec<u8>> = writer
        .finish()
        .unwrap()
        .into_iter()
        .map(|(c, _)| c.into_inner())
        .collect();
    for (k, file) in files.iter().enumerate() {
        assert_eq!(
            &file[..8],
            b"II\x2b\x00\x08\x00\x00\x00",
            "заголовок BigTIFF"
        );
        let mut at = |from: u64, n: usize| file[from as usize..from as usize + n].to_vec();
        assert_bigtiff_aligned(&mut at, &format!("файл {k}"));
    }
    let gray = gsref::read::tiff(&files[0], u64::MAX).unwrap();
    assert_eq!((gray.width, gray.height), (w, h));
    assert_eq!(gray.ink, gsref::Samples::U8(a.clone()));
    let gray = gsref::read::tiff(&files[1], u64::MAX).unwrap();
    assert_eq!(gray.ink, gsref::Samples::U16(b.clone()));
    let (cw, ch, cmyk) = gsref::read::tiff_composite(&files[2], u64::MAX).unwrap();
    assert_eq!((cw, ch), (w, h));
    let magenta: Vec<u8> = cmyk.chunks(4).map(|px| px[1]).collect();
    assert_eq!(magenta, a);
    let tiffinfo = std::path::Path::new("/opt/homebrew/bin/tiffinfo");
    if tiffinfo.exists() {
        let dir = std::env::temp_dir().join(format!("s136-bigtiff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (k, file) in files.iter().enumerate() {
            let path = dir.join(format!("{k}.tif"));
            std::fs::write(&path, file).unwrap();
            let out = std::process::Command::new(tiffinfo)
                .arg("-D")
                .arg(&path)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).to_string()
                + &String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "tiffinfo {k}: {text}");
            assert!(text.contains("Image Width: 700"), "tiffinfo {k}: {text}");
            assert!(
                !text.to_lowercase().contains("error"),
                "tiffinfo {k}: {text}"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Неверные вызовы и общий потолок страницы.
#[test]
fn page_writer_usage_and_shared_cap() {
    let (w, h) = (64u32, 40u32);
    let a = plate8(w as usize, h as usize, 5);
    let specs = vec![
        PlateSpec {
            bits: Bits::Eight,
            equivalent: None,
        };
        2
    ];
    let new = |cap: u64| {
        let outs = (0..2)
            .map(|i| {
                FileSpec::new(
                    FileContent::Plate(i),
                    FileFormat::Tiff(TiffCompression::None),
                    Cursor::new(Vec::new()),
                )
            })
            .collect();
        PageWriter::new(w, h, 72, specs.clone(), outs, 2, cap)
    };
    let mut writer = new(u64::MAX).unwrap();
    let usage = |r: Result<(), Error>| assert!(matches!(r, Err(Error::Usage(_))), "{r:?}");
    usage(writer.rows(1, 1, &[Ink::U8(&a[..64]), Ink::U8(&a[..64])]));
    usage(writer.rows(0, 1, &[Ink::U8(&a[..64])]));
    usage(writer.rows(0, 2, &[Ink::U8(&a[..64]), Ink::U8(&a[..128])]));
    usage(writer.rows(0, 41, &[Ink::Empty(Bits::Eight), Ink::Empty(Bits::Eight)]));
    usage(writer.rows(0, 1, &[Ink::U8(&a[..64]), Ink::Empty(Bits::Sixteen)]));
    writer
        .rows(0, 1, &[Ink::U8(&a[..64]), Ink::U8(&a[..64])])
        .unwrap();
    assert!(matches!(writer.finish(), Err(Error::Usage(_))));
    // Один файл — 2 560 байт отсчётов и заголовок: оба в потолок 4 КиБ не входят.
    let mut writer = new(4096).unwrap();
    let full = [Ink::U8(&a), Ink::U8(&a)];
    let result = writer
        .rows(0, h, &full)
        .and_then(|()| writer.finish().map(drop));
    assert_eq!(result, Err(Error::Cap { cap: 4096 }));
    let mut writer = new(16 << 10).unwrap();
    writer.rows(0, h, &full).unwrap();
    let files = writer.finish().unwrap();
    assert_eq!(files.len(), 2);
}

/// Слово `u16`/`u64` little-endian с начала `bytes`.
fn le(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .rev()
        .fold(0u64, |acc, &b| (acc << 8) | u64::from(b))
}

/// BigTIFF (ревью диффа посадки 2, М1; BigTIFF Design: «All values must begin at an
/// 8-byte-aligned address»): IFD и значения вне записи — с 8-байтной границы. `at(from, n)`
/// — байты файла. Итог — смещение IFD.
fn assert_bigtiff_aligned(at: &mut dyn FnMut(u64, usize) -> Vec<u8>, name: &str) -> u64 {
    let ifd = le(&at(8, 8));
    assert_eq!(ifd % 8, 0, "{name}: IFD с {ifd}");
    let count = le(&at(ifd, 8));
    for k in 0..count {
        let entry = at(ifd + 8 + 20 * k, 20);
        let (tag, kind, n) = (le(&entry[..2]), le(&entry[2..4]), le(&entry[4..12]));
        let size = match kind {
            3 => 2,
            4 => 4,
            5 | 16 => 8,
            other => panic!("{name}: тег {tag}, тип {other}"),
        } * n;
        if size > 8 {
            let value = le(&entry[12..20]);
            assert_eq!(value % 8, 0, "{name}: значение тега {tag} с {value}");
        }
    }
    ifd
}

/// `f` в своём потоке с пределом времени: зависание пула — красный тест, а не вечный
/// прогон (ревью диффа посадки 2, С1 и Ж1).
fn within<T: Send + 'static>(seconds: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(Duration::from_secs(seconds)) {
        Ok(value) => value,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            panic!("завис: нет итога за {seconds} с")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!("паника вместо итога"),
    }
}

/// С1 (ревью диффа посадки 2): `threads` библиотеки сверху не ограничен — окно ожидания
/// считается с насыщением; байты — как при одном потоке, без зависания и переполнения.
#[test]
fn threads_without_upper_bound_write_the_same_bytes() {
    let run = |threads: usize| {
        within(120, move || {
            let (w, h) = (700u32, 300u32);
            let a = plate8(w as usize, h as usize, 41);
            let b = plate8(w as usize, h as usize, 42);
            let plates = [Ink::U8(&a), Ink::U8(&b)];
            let specs = [
                PlateSpec {
                    bits: Bits::Eight,
                    equivalent: Some(Equivalent::PROCESS[0]),
                },
                PlateSpec {
                    bits: Bits::Eight,
                    equivalent: Some(Equivalent::PROCESS[3]),
                },
            ];
            let lzw = FileFormat::Tiff(TiffCompression::Lzw);
            let files = [
                (FileContent::Plate(0), lzw),
                (FileContent::Plate(1), FileFormat::Png),
                (FileContent::Composite, lzw),
            ];
            page(w, h, 300, &specs, &plates, &files, &[100, 200], threads)
        })
    };
    let one = run(1).unwrap();
    for threads in [usize::MAX, (1usize << 61) - 1, usize::MAX / 8 + 1] {
        assert!(run(threads).unwrap() == one, "потоков {threads}");
    }
}

/// Приёмник в памяти: паника (`panic`) или отказ записи с текстом `text`, когда файл
/// перерастает `after` байт.
struct Brittle {
    inner: Cursor<Vec<u8>>,
    after: u64,
    panic: bool,
    text: &'static str,
}

impl Brittle {
    fn new(after: u64, panic: bool, text: &'static str) -> Brittle {
        Brittle {
            inner: Cursor::new(Vec::new()),
            after,
            panic,
            text,
        }
    }
}

impl Write for Brittle {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.inner.position() + data.len() as u64 > self.after {
            if self.panic {
                panic!("проба теста: приёмник {} паникует", self.text);
            }
            return Err(std::io::Error::other(self.text));
        }
        self.inner.write(data)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Brittle {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Страница `w × h` одной пластиной `ink` в файлы `files` с приёмниками `Brittle`.
fn brittle_page(
    w: u32,
    h: u32,
    ink: &[u8],
    files: Vec<(FileFormat, Brittle)>,
    threads: usize,
) -> Result<(), Error> {
    let specs = vec![PlateSpec {
        bits: Bits::Eight,
        equivalent: None,
    }];
    let outs = files
        .into_iter()
        .map(|(format, out)| FileSpec::new(FileContent::Plate(0), format, out))
        .collect();
    let mut writer = PageWriter::new(w, h, 300, specs, outs, threads, u64::MAX)?;
    writer.rows(0, h, &[Ink::U8(ink)])?;
    writer.finish().map(drop)
}

/// Ж1 (ревью диффа посадки 2): паника приёмника при записи полосы — `Error::Codec` при 1 и
/// 4 потоках, без вечного ожидания пула. 63 полосы по 64 000 байт, окно при 4 потоках — 40
/// полос: рабочие упираются в окно, пока главный поток паникует на четвёртой.
#[test]
fn sink_panic_is_an_error_at_any_threads() {
    let run = |threads: usize| {
        within(120, move || {
            let (w, h) = (4000u32, 1000u32);
            let ink = vec![0u8; (w * h) as usize];
            let out = Brittle::new(200_000, true, "TIFF");
            let tiff = FileFormat::Tiff(TiffCompression::None);
            brittle_page(w, h, &ink, vec![(tiff, out)], threads)
        })
    };
    let one = run(1);
    assert!(matches!(one, Err(Error::Codec(_))), "{one:?}");
    assert_eq!(run(4), one);
}

/// М3 (ревью диффа посадки 2): две ошибки на странице — запись полосы TIFF и запись PNG —
/// дают один отказ при любом числе потоков: сначала полосы, затем последовательные файлы.
#[test]
fn error_order_does_not_depend_on_threads() {
    // Предел времени (М3 повторного ревью посадки 2): зависание пула на пути отказа —
    // красный тест, а не вечный прогон.
    let run = |threads: usize| {
        within(120, move || {
            let (w, h) = (1000u32, 1000u32);
            let ink = plate8(w as usize, h as usize, 77);
            let files = vec![
                (
                    FileFormat::Tiff(TiffCompression::None),
                    Brittle::new(100, false, "TIFF"),
                ),
                (FileFormat::Png, Brittle::new(100, false, "PNG")),
            ];
            brittle_page(w, h, &ink, files, threads)
        })
    };
    let one = run(1);
    assert_eq!(one, Err(Error::Io("TIFF".into())));
    assert_eq!(run(4), one);
}

/// Ж2 (ревью диффа посадки 2): настоящий файл больше 4 ГиБ — BigTIFF выбран сам (без
/// `force_big`), смещение IFD больше 2³² − 1, значения выровнены, `tiffinfo -D` (libtiff),
/// если есть, читает и разжимает без ошибки. Белая пластина 66 000 × 66 000 без сжатия,
/// 4,36 ГБ во временной папке (`TMPDIR`), файл стирается. В release — секунды.
#[test]
#[ignore = "файл 4,36 ГБ на диске: cargo test --release -p ifpdf-plates --test stream -- --ignored"]
fn bigtiff_over_4_gib_on_disk() {
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let path = std::env::temp_dir().join(format!("s136-bigtiff-{}.tif", std::process::id()));
    let _remove = Remove(path.clone());
    let side = 66_000u32;
    let file = std::fs::File::create(&path).unwrap();
    let spec = FileSpec::new(
        FileContent::Plate(0),
        FileFormat::Tiff(TiffCompression::None),
        std::io::BufWriter::with_capacity(1 << 20, file),
    );
    let plate = PlateSpec {
        bits: Bits::Eight,
        equivalent: None,
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut writer =
        PageWriter::new(side, side, 300, vec![plate], vec![spec], threads, u64::MAX).unwrap();
    let mut y = 0;
    while y < side {
        let n = 1024.min(side - y);
        writer.rows(y, n, &[Ink::Empty(Bits::Eight)]).unwrap();
        y += n;
    }
    let (out, len) = writer.finish().unwrap().pop().unwrap();
    drop(out.into_inner().unwrap());
    assert!(len > u64::from(u32::MAX), "длина {len}");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), len);
    let mut file = std::fs::File::open(&path).unwrap();
    let mut at = |from: u64, n: usize| {
        let mut buf = vec![0u8; n];
        file.seek(SeekFrom::Start(from)).unwrap();
        std::io::Read::read_exact(&mut file, &mut buf).unwrap();
        buf
    };
    assert_eq!(&at(0, 4), b"II\x2b\x00", "заголовок BigTIFF");
    let ifd = assert_bigtiff_aligned(&mut at, "4 ГиБ");
    assert!(ifd > u64::from(u32::MAX), "IFD с {ifd}");
    let tiffinfo = std::path::Path::new("/opt/homebrew/bin/tiffinfo");
    if tiffinfo.exists() {
        let out = std::process::Command::new(tiffinfo)
            .arg("-D")
            .arg(&path)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "tiffinfo: {text}");
        assert!(text.contains("Image Width: 66000"), "tiffinfo: {text}");
        assert!(!text.to_lowercase().contains("error"), "tiffinfo: {text}");
    }
}
