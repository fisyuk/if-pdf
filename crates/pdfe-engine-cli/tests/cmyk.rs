//! П3: `tiffsep`, `tiff32nc`, `pamcmyk32`, `inkcov`, `ink_cov` (бриф S1-47, К2–К5).
mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{bin, call, dir};
use pdfe_engine_cli::gs::raster::{coverage, ink_record, plate_name};
use pdfe_host::MemorySink;
use pdfe_separate::{CompositeFormat, Compression, Options, Separate};

const GS: &str = gsref::manifest::DEFAULT_GS;

/// Сверка с gs — только на macOS (кег `gsref`), как у прочих стендов.
fn without_gs(test: &str) -> bool {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("{test}: сверка с gs пропущена — gs только на macOS");
    }
    skip
}

/// Две страницы 72 × 36 pt (синтетика `sp.pdf` замера П3): стр. 1 — K на всю страницу и C
/// 30 × 10 pt; стр. 2 — C на всю страницу, затем Gold 1 (`C1 [0 0.2 0.8 0.1]`) 24 × 24 pt
/// с `/OP true` (под ним C по стандарту и у gs выбит: запасное CMYK, все компоненты).
fn spot_pdf() -> Vec<u8> {
    let contents = [
        "0 0 0 1 k 0 0 72 36 re f 1 0 0 0 k 10 10 30 10 re f",
        "1 0 0 0 k 0 0 72 36 re f /GS0 gs /CS0 cs 1 scn 0 0 24 24 re f",
    ];
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
    ];
    for i in 0..2 {
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Resources << /ColorSpace \
             << /CS0 7 0 R >> /ExtGState << /GS0 << /OP true /op true >> >> >> /Contents {} 0 R >>",
            5 + i
        ));
    }
    for c in contents {
        objs.push(format!("<< /Length {} >>\nstream\n{c}\nendstream", c.len()));
    }
    objs.push(
        "[/Separation /Gold /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [0 0.2 0.8 0.1] /N 1 >>]"
            .to_owned(),
    );
    common::raw_pdf(&objs)
}

fn files(d: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(d)
        .expect("папка")
        .map(|e| e.expect("запись"))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (name, std::fs::read(e.path()).expect("файл"))
        })
        .filter(|(n, _)| n != "sp.pdf")
        .collect()
}

fn run(d: &Path, args: &[&str]) -> std::process::Output {
    call(&bin(), args, d)
}

/// Отсчёты PAM: (ширина, высота, данные) каждого изображения подряд.
fn pams(mut b: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let end = b.windows(7).position(|w| w == b"ENDHDR\n").expect("ENDHDR") + 7;
        let head = String::from_utf8(b[..end].to_vec()).expect("заголовок");
        let field = |k: &str| -> usize {
            head.lines()
                .find_map(|l| l.strip_prefix(k))
                .expect("поле")
                .trim()
                .parse()
                .expect("число")
        };
        let size = field("WIDTH ") * field("HEIGHT ") * 4;
        let head: String = head
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| format!("{l}\n"))
            .collect();
        out.push((head, b[end..end + size].to_vec()));
        b = &b[end + size..];
    }
    out
}

/// Запись краски и имя пластины по правилу gs (Р4; замер П1, шаг 0: таблица имён).
#[test]
fn names_by_gs_rule() {
    assert_eq!(ink_record(b"Cyan"), "Cyan");
    assert_eq!(ink_record(b"%"), "%25");
    assert_eq!(ink_record(b":"), "%3A");
    assert_eq!(ink_record(b"\\"), "%5C");
    assert_eq!(ink_record(b"("), "(");
    assert_eq!(ink_record(b")"), ")");
    assert_eq!(ink_record(b"PANTONE 185 C"), "PANTONE 185 C");
    assert_eq!(ink_record(b"a/b"), "a%2Fb");
    assert_eq!(ink_record("Ж".as_bytes()), "%D0%96");
    assert_eq!(plate_name("out1.TIF", "Cyan"), "out1(Cyan).tif");
    assert_eq!(plate_name("o1.Tiff", "Cyan"), "o1(Cyan).tiff");
    assert_eq!(plate_name("out1", "Cyan"), "out1(Cyan).tif");
    assert_eq!(plate_name("o001.tif", "Gold"), "o001(Gold).tif");
}

/// К2: имена и число файлов `tiffsep` — §1, §2 E (`out%d`, `.TIF`, `%03d`); два входа —
/// номер сквозной; ключ входа после входа.
#[test]
fn k2_tiffsep_names() {
    let d = dir("k2_names");
    std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("вход");
    let cases: [(&[&str], &[&str]); 3] = [
        (
            &["-q", "-sDEVICE=tiffsep", "-r72", "-o", "out%d", "sp.pdf"],
            &[
                "out1",
                "out1(Black).tif",
                "out1(Cyan).tif",
                "out1(Magenta).tif",
                "out1(Yellow).tif",
                "out2",
                "out2(Black).tif",
                "out2(Cyan).tif",
                "out2(Gold).tif",
                "out2(Magenta).tif",
                "out2(Yellow).tif",
            ],
        ),
        (
            &[
                "-q",
                "-sDEVICE=tiffsep",
                "-o",
                "o%03d.TIF",
                "-dLastPage=1",
                "sp.pdf",
            ],
            &[
                "o001(Black).tif",
                "o001(Cyan).tif",
                "o001(Magenta).tif",
                "o001(Yellow).tif",
                "o001.TIF",
            ],
        ),
        (
            &[
                "-q",
                "-sDEVICE=tiffsep",
                "-o",
                "s%d.tif",
                "-dFirstPage=2",
                "sp.pdf",
                "-dFirstPage=1",
                "-dLastPage=1",
                "sp.pdf",
            ],
            &[
                "s1(Black).tif",
                "s1(Cyan).tif",
                "s1(Gold).tif",
                "s1(Magenta).tif",
                "s1(Yellow).tif",
                "s1.tif",
                "s2(Black).tif",
                "s2(Cyan).tif",
                "s2(Magenta).tif",
                "s2(Yellow).tif",
                "s2.tif",
            ],
        ),
    ];
    for (args, want) in cases {
        let d = dir("k2_names_case");
        std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("вход");
        let out = run(&d, args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let got: Vec<String> = files(&d).into_keys().collect();
        assert_eq!(got, want, "{args:?}");
    }
}

/// К3: пластины и композит `tiffsep` из CLI побайтно равны файлам `separate` той же
/// страницы и dpi; композит `tiff32nc` — композиту `separate` с теми же `unavailable`
/// (все плашки страницы), без сжатия и с тегом ICC; данные `pamcmyk32` — полоса того же
/// композита (TIFF без сжатия: одна полоса сразу за заголовком в 8 байт).
#[test]
fn k3_equals_separate() {
    let d = dir("k3");
    let pdf = spot_pdf();
    std::fs::write(d.join("sp.pdf"), &pdf).expect("вход");
    let out = run(
        &d,
        &["-q", "-sDEVICE=tiffsep", "-r72", "-o", "t%d.tif", "sp.pdf"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ours = files(&d);
    let doc = common::open(&pdf);
    for page in 1..=2u32 {
        let sink = MemorySink::new();
        let options = Options {
            pages: Some(vec![page]),
            dpi: 72,
            ..Options::default()
        };
        let done = Separate::default()
            .run(&doc, &options, &sink, pdfe_host::Resources::default())
            .expect("separate");
        let data = &done.data.pages[0];
        for plate in &data.plates {
            let name = plate_name(&format!("t{page}.tif"), &ink_record(plate.ink.as_bytes()));
            assert_eq!(sink.take(&plate.file).as_ref(), ours.get(&name), "{name}");
        }
        let composite = data.composite.as_ref().expect("композит");
        assert_eq!(
            sink.take(composite).as_ref(),
            ours.get(&format!("t{page}.tif"))
        );
    }

    let d = dir("k3_composite");
    std::fs::write(d.join("sp.pdf"), &pdf).expect("вход");
    let out = run(
        &d,
        &["-q", "-sDEVICE=tiff32nc", "-r72", "-o", "c%d.tif", "sp.pdf"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pam = run(
        &d,
        &["-q", "-sDEVICE=pamcmyk32", "-r72", "-o", "-", "sp.pdf"],
    );
    assert!(pam.status.success());
    let pam = pams(&pam.stdout);
    assert_eq!(pam.len(), 2, "без %d — изображения подряд");
    let ours = files(&d);
    let spots: [&[&[u8]]; 2] = [&[], &[b"Gold"]];
    for page in 1..=2u32 {
        let sink = MemorySink::new();
        let options = Options {
            pages: Some(vec![page]),
            dpi: 72,
            plates: false,
            compression: Compression::None,
            composite_format: CompositeFormat::Tiff,
            icc: true,
            unavailable: spots[page as usize - 1]
                .iter()
                .map(|s| s.to_vec())
                .collect(),
            ..Options::default()
        };
        let done = Separate::default()
            .run(&doc, &options, &sink, pdfe_host::Resources::default())
            .expect("separate");
        assert!(done.data.pages[0].plates.is_empty());
        let want = sink.take(done.data.pages[0].composite.as_ref().expect("композит"));
        let got = ours.get(&format!("c{page}.tif")).expect("tiff32nc");
        assert_eq!(Some(got), want.as_ref(), "стр. {page}");
        let strip = &got[8..8 + 72 * 36 * 4];
        assert_eq!(pam[page as usize - 1].1, strip, "PAM стр. {page}");
        assert_eq!(
            pam[page as usize - 1].0,
            "P7\nWIDTH 72\nHEIGHT 36\nDEPTH 4\nMAXVAL 255\nTUPLTYPE CMYK\nENDHDR\n"
        );
    }
    // Плашка через запасное (Р3; §2 F: gs — (0, 51, 204, 25)); под `/OP` C выбит, как у gs
    // (замер П3). С пустым `unavailable` C остался бы на пластине Cyan.
    let px = |x: usize, y: usize| pam[1].1[(y * 72 + x) * 4..(y * 72 + x) * 4 + 4].to_vec();
    assert_eq!(px(5, 30), [0, 51, 204, 25]);
    assert_eq!(px(40, 10), [255, 0, 0, 0]);
}

/// К4, ворота 1: число `inkcov`/`ink_cov` — формула по нашему композиту; формат строки —
/// замер П3 (`%8.5f` через пробел, ` CMYK OK`). Ворота 2 — gs на той же синтетике (края
/// на сетке пикселя при 72 dpi, на 75 dpi — правило половины вверх).
#[test]
fn k4_coverage() {
    let d = dir("k4");
    std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("вход");
    for (dev, r) in [
        ("inkcov", None),
        ("ink_cov", None),
        ("inkcov", Some("-r72")),
        ("ink_cov", Some("-r72")),
    ] {
        let mut args = vec!["-q", "-sDEVICE=pamcmyk32", "-o", "-", "sp.pdf"];
        let mut cov = vec!["-q", "-sDEVICE", "-o", "-", "sp.pdf"];
        let device = format!("-sDEVICE={dev}");
        cov[1] = &device;
        let r75 = r.unwrap_or("-r75");
        args.insert(1, r75);
        if let Some(r) = r {
            cov.insert(1, r);
        }
        let pam = run(&d, &args);
        let line = run(&d, &cov);
        assert!(
            line.status.success(),
            "{}",
            String::from_utf8_lossy(&line.stderr)
        );
        let want: String = pams(&pam.stdout)
            .iter()
            .map(|(h, data)| {
                let mut b = h.clone().into_bytes();
                b.extend_from_slice(data);
                coverage(&b, dev == "ink_cov").expect("покрытие")
            })
            .collect();
        assert_eq!(String::from_utf8_lossy(&line.stdout), want, "{dev} {r:?}");
        // Ворота 2 на CI — по записанным строкам gs 10.08.0 (замер П3, часть 2: правки по
        // ревью диффа П3; в таблице части 1 у стр. 2 ошибочно C = 0).
        let recorded = match (dev, r) {
            ("inkcov", None) => Some(
                " 0.12351  0.00000  0.00000  0.85018 CMYK OK\n \
                 0.75439  0.21930  0.21930  0.21930 CMYK OK\n",
            ),
            ("ink_cov", Some("-r72")) => Some(
                "11.57407  0.00000  0.00000 88.42593 CMYK OK\n\
                77.77778  4.44444 17.77778  2.17865 CMYK OK\n",
            ),
            _ => None,
        };
        if let Some(g) = recorded {
            assert_eq!(
                String::from_utf8_lossy(&line.stdout),
                g,
                "записано с gs: {dev} {r:?}"
            );
        }
        if !without_gs("k4_coverage") {
            gsref::manifest::verify(Path::new(GS)).expect("манифест gs");
            let g = call(Path::new(GS), &cov, &d);
            assert_eq!(String::from_utf8_lossy(&g.stdout), want, "gs: {dev} {r:?}");
        }
    }
    // Без `%d` строки подряд в один файл, с `%d` — файл на страницу (Р7).
    let out = run(&d, &["-q", "-sDEVICE=inkcov", "-o", "cov.txt", "sp.pdf"]);
    assert!(out.status.success());
    let one = std::fs::read_to_string(d.join("cov.txt")).expect("cov.txt");
    assert_eq!(one.lines().count(), 2);
    let out = run(&d, &["-q", "-sDEVICE=inkcov", "-o", "cov%d.txt", "sp.pdf"]);
    assert!(out.status.success());
    let two = std::fs::read_to_string(d.join("cov1.txt")).expect("cov1")
        + &std::fs::read_to_string(d.join("cov2.txt")).expect("cov2");
    assert_eq!(one, two);
}

/// К5, Р7, Р10: несколько страниц без `%d` у TIFF-устройств и stdout у них — ошибка до
/// рендера, ничего не записано; без `-q` строки хода в stdout; два запуска — те же байты.
#[test]
fn k5_codes_and_determinism() {
    let d = dir("k5");
    std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("вход");
    for dev in ["tiffsep", "tiff32nc"] {
        let device = format!("-sDEVICE={dev}");
        let out = run(&d, &["-q", &device, "-o", "x.tif", "sp.pdf"]);
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains("output.template"));
        let out = run(&d, &["-q", &device, "-o", "-", "sp.pdf"]);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(files(&d).is_empty(), "{dev}: ничего не записано");
    }
    let out = run(&d, &["-sDEVICE=inkcov", "-o", "c.txt", "sp.pdf"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Processing pages 1 through 2.") && text.contains("Page 2"));
    for dev in ["tiffsep", "tiff32nc", "pamcmyk32"] {
        let device = format!("-sDEVICE={dev}");
        let mut seen = Vec::new();
        for threads in ["-dNumRenderingThreads=1", "-dNumRenderingThreads=4"] {
            let d = dir("k5_det");
            std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("вход");
            let out = run(&d, &["-q", &device, threads, "-o", "d%d.out", "sp.pdf"]);
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            seen.push(files(&d));
        }
        assert_eq!(seen[0], seen[1], "{dev}");
    }
}

/// BPC в режиме gs (Р5): страница DeviceRGB с `-sOutputICCProfile` (CMYK) — без ключа как
/// `-dBlackPtComp=1` (правило gs при RelativeColorimetric), `=0` — другой пиксель тени;
/// пиксель — как записан с gs 10.08.0 (замер П3, профили движка обеим программам) ±1.
#[test]
fn bpc_explicit() {
    let d = dir("bpc");
    let content = "0.08 0.06 0.05 rg 0 0 72 36 re f";
    let objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R >>".to_owned(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ),
    ];
    std::fs::write(d.join("rgb.pdf"), common::raw_pdf(&objs)).expect("вход");
    let profiles = Path::new(env!("CARGO_MANIFEST_DIR")).join("../pdfe-color/profiles");
    let out = format!(
        "-sOutputICCProfile={}",
        profiles.join("ISOcoated_v2_bas.ICC").display()
    );
    let rgb = format!(
        "-sDefaultRGBProfile={}",
        profiles.join("sRGB.icc").display()
    );
    let pixel = |key: &str| -> Vec<u8> {
        let mut args = vec![
            "-q",
            "-sDEVICE=pamcmyk32",
            "-r72",
            &out,
            &rgb,
            "-o",
            "-",
            "rgb.pdf",
        ];
        if !key.is_empty() {
            args.insert(1, key);
        }
        let o = run(&d, &args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        pams(&o.stdout)[0].1[..4].to_vec()
    };
    let (none, on, off) = (
        pixel(""),
        pixel("-dBlackPtComp=1"),
        pixel("-dBlackPtComp=0"),
    );
    assert_eq!(none, on);
    assert_ne!(on, off);
    let near = |a: &[u8], b: [u8; 4]| a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= 1);
    assert!(near(&on, [195, 186, 168, 219]), "{on:?}");
    assert!(near(&off, [207, 205, 183, 238]), "{off:?}");
}

/// Страница 72 × 36 pt с плашками `names` по порядку (полосы равной ширины).
fn spots_pdf(names: &[&str]) -> Vec<u8> {
    let w = 72 / names.len();
    let mut content = String::new();
    let mut spaces = String::new();
    for (i, n) in names.iter().enumerate() {
        content.push_str(&format!("/C{i} cs 1 scn {} 0 {w} 36 re f ", i * w));
        let name: String = n
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() {
                    char::from(b).to_string()
                } else {
                    format!("#{b:02X}")
                }
            })
            .collect();
        spaces.push_str(&format!(
            "/C{i} [/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0.1 0.2 0.3 0] /N 1 >>] "
        ));
    }
    common::page_pdf(&content, &format!("/ColorSpace << {spaces}>>"), "", "", &[])
}

/// Имена пластин против gs (замер П3, P3-C): совпадение с процессной без учёта регистра —
/// номер плашки на странице с 0; `* ? " < > |` — как есть. Совпадение двух плашек без
/// учёта регистра — наименьший новый номер (сознательное отличие: у gs одно имя, и на томе
/// без учёта регистра пластина затирается). Имя длиннее 255 байт — код 1 до рендера,
/// ничего не записано.
#[test]
fn p3_plate_names() {
    let cases: [(&[&str], &[&str]); 4] = [
        (&["cyan", "Black0", "BLACK"], &["BLACK2", "Black0", "cyan0"]),
        // Номер не совпадает с записью другой краски страницы (ревью диффа П3, п. 1): у
        // gs `(GOLD0).tif` — краска `GOLD0`, у нас тоже.
        (&["Gold", "GOLD", "GOLD0"], &["GOLD0", "GOLD1", "Gold"]),
        (&["YELLOW", "Yellow0"], &["YELLOW00", "Yellow0"]),
        (
            &["YELLOW", "yellow", "Gold", "GOLD"],
            &["GOLD0", "Gold", "YELLOW0", "yellow1"],
        ),
    ];
    for (inks, want) in cases {
        let d = dir("p3_names");
        std::fs::write(d.join("sp.pdf"), spots_pdf(inks)).expect("вход");
        let o = run(
            &d,
            &["-q", "-sDEVICE=tiffsep", "-r72", "-o", "n.tif", "sp.pdf"],
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let mut expect: Vec<String> = ["Black", "Cyan", "Magenta", "Yellow"]
            .iter()
            .chain(want)
            .map(|p| format!("n({p}).tif"))
            .collect();
        expect.push("n.tif".to_owned());
        expect.sort();
        let got: Vec<String> = files(&d).into_keys().collect();
        assert_eq!(got, expect, "{inks:?}");
    }
    // `* ? " < > |` в имени плашки пишутся, как у gs (P3-C; бриф П6б, п. 1 (в)); на Windows
    // отказ ОС — ошибка вывода.
    if cfg!(unix) {
        for ink in ["A*B", "Q?R", "S\"T", "L<M", "G>H", "P|Q"] {
            let d = dir("p6b_name_chars");
            std::fs::write(d.join("sp.pdf"), spots_pdf(&[ink])).expect("вход");
            let o = run(
                &d,
                &["-q", "-sDEVICE=tiffsep", "-r9", "-o", "n.tif", "sp.pdf"],
            );
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            assert!(d.join(format!("n({ink}).tif")).exists(), "{ink}");
        }
        // Знаки в имени выхода — так же у `tiffsep` и `tiff32nc`.
        for device in ["tiffsep", "tiff32nc"] {
            for c in ['*', '?', '"', '<', '>', '|'] {
                let d = dir("p6b_out_chars");
                let k = common::page_pdf("0 0 0 1 k 0 0 9 9 re f", "", "", "", &[]);
                std::fs::write(d.join("k.pdf"), k).expect("вход");
                let dev = format!("-sDEVICE={device}");
                // `*` вплотную к номеру — отказ `output.name` (замер Д2), поэтому `a*b%d`.
                let stem = if c == '*' {
                    "a*b".to_owned()
                } else {
                    format!("a{c}")
                };
                let out = format!("{stem}%d.tif");
                let o = run(&d, &["-q", &dev, "-r9", "-o", &out, "k.pdf"]);
                assert!(
                    o.status.success(),
                    "{device} {c}: {}",
                    String::from_utf8_lossy(&o.stderr)
                );
                assert!(d.join(format!("{stem}1.tif")).exists(), "{device} {c}");
            }
        }
    }
    // Имя длиннее 255 байт — `output.name`, код 1; плашка на стр. 2: стр. 1 без плашек не
    // рисуется и не записана (проверка до рендера).
    let long = "L".repeat(250);
    {
        let ink = long.as_str();
        let d = dir("p3_bad_name");
        std::fs::write(d.join("sp.pdf"), spots_pdf(&[ink])).expect("вход");
        let k = common::page_pdf("0 0 0 1 k 0 0 9 9 re f", "", "", "", &[]);
        std::fs::write(d.join("k.pdf"), k).expect("вход");
        let args = [
            "-sDEVICE=tiffsep",
            "-r72",
            "-o",
            "n%d.tif",
            "k.pdf",
            "sp.pdf",
        ];
        let o = run(&d, &args);
        assert_eq!(o.status.code(), Some(1), "{ink}");
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(err.contains("output.name"), "{err}");
        // До рендера: ни одной строки хода `Page N` (без `-q`).
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(
            !out.contains("Page ") && !err.contains("Page "),
            "{out}{err}"
        );
        let left: Vec<String> = files(&d).into_keys().filter(|f| f != "k.pdf").collect();
        assert!(left.is_empty(), "{ink}: {left:?}");
    }
    // `tiff32nc`: имя композита — так же до рендера (ревью диффа П3, п. 4).
    let d = dir("p3_bad_name_nc");
    let k = common::page_pdf("0 0 0 1 k 0 0 9 9 re f", "", "", "", &[]);
    std::fs::write(d.join("k.pdf"), k).expect("вход");
    let out = format!("a?{}%d.tif", "L".repeat(250));
    let o = run(
        &d,
        &["-sDEVICE=tiff32nc", "-r72", "-o", &out, "k.pdf", "k.pdf"],
    );
    assert_eq!(o.status.code(), Some(1));
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr),
    );
    assert!(err.contains("output.name"), "{err}");
    assert!(
        !out.contains("Page ") && !err.contains("Page "),
        "{out}{err}"
    );
}

/// `-dNoUserUnit` на растре: страница с `/UserUnit 2` рисуется как та же страница без
/// него (Р5; ревью диффа П1, п. 4); без ключа — вдвое больше.
#[test]
fn p3_no_user_unit() {
    let d = dir("p3_uu");
    let content = "0 0 0 1 k 0 0 36 36 re f";
    std::fs::write(
        d.join("uu.pdf"),
        common::page_pdf(content, "", "/UserUnit 2", "", &[]),
    )
    .expect("вход");
    std::fs::write(
        d.join("plain.pdf"),
        common::page_pdf(content, "", "", "", &[]),
    )
    .expect("вход");
    let pam = |args: &[&str]| -> Vec<u8> {
        let mut all = vec!["-q", "-sDEVICE=pamcmyk32", "-r72", "-o", "-"];
        all.extend_from_slice(args);
        let o = run(&d, &all);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        o.stdout
    };
    let with = pam(&["uu.pdf"]);
    assert!(String::from_utf8_lossy(&with[..60]).contains("WIDTH 144"));
    assert_eq!(pam(&["-dNoUserUnit", "uu.pdf"]), pam(&["plain.pdf"]));
    assert_eq!(pam(&["-dNoUserUnit=false", "uu.pdf"]), with);
}

/// Страница: слева DeviceRGB, справа DeviceCMYK; output intents — (профиль, N, имя).
fn intents_pdf(intents: &[(&str, u32, &str)]) -> Vec<u8> {
    let profiles = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut extra = Vec::new();
    let mut refs = String::new();
    for (i, (path, n, id)) in intents.iter().enumerate() {
        let bytes = std::fs::read(profiles.join(path)).expect("профиль");
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        extra.push(common::stream(
            &format!("/N {n} /Filter /ASCIIHexDecode"),
            &format!("{hex}>"),
        ));
        extra.push(format!(
            "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier ({id}) \
             /DestOutputProfile {} 0 R >>",
            5 + 2 * i
        ));
        refs.push_str(&format!("{} 0 R ", 6 + 2 * i));
    }
    common::page_pdf(
        "0.08 0.06 0.05 rg 0 0 36 36 re f 0.2 0.3 0.4 0.1 k 36 0 36 36 re f",
        "",
        "",
        &format!("/OutputIntents [{refs}]"),
        &extra,
    )
}

const PSO: &str = "pdfe-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";
const ISO: &str = "pdfe-color/profiles/ISOcoated_v2_bas.ICC";
const SRGB: &str = "pdfe-color/profiles/sRGB.icc";

/// `-dUsePDFX3Profile` (`cond::intent`, Р5): профиль выбранного намерения — профиль вывода и
/// источник DeviceCMYK, как у gs (замер П3, P3-A): без числа и `=0` — первое, `=1` —
/// второе, номер за концом — умолчание; `-sDefaultCMYKProfile` слабее; `-sUseOutputIntent`
/// не действует. Намерение не CMYK и с `-sOutputICCProfile` — код 1.
#[test]
fn p3_output_intent() {
    let d = dir("p3_oi");
    std::fs::write(
        d.join("oi2.pdf"),
        intents_pdf(&[(PSO, 4, "PSOU"), (ISO, 4, "ISOC")]),
    )
    .expect("вход");
    std::fs::write(d.join("rgb.pdf"), intents_pdf(&[(SRGB, 3, "sRGB")])).expect("вход");
    std::fs::write(d.join("none.pdf"), intents_pdf(&[])).expect("вход");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let pso = root.join(PSO).display().to_string();
    let iso = root.join(ISO).display().to_string();
    let call_pam = |keys: &[String], input: &str| {
        let mut all: Vec<&str> = vec!["-q", "-sDEVICE=pamcmyk32", "-r72"];
        all.extend(keys.iter().map(String::as_str));
        all.extend(["-o", "-", input]);
        run(&d, &all)
    };
    let pam = |keys: &[&str], input: &str| -> Vec<u8> {
        let keys: Vec<String> = keys
            .iter()
            .map(|k| k.replace("{pso}", &pso).replace("{iso}", &iso))
            .collect();
        let o = call_pam(&keys, input);
        assert!(
            o.status.success(),
            "{keys:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        o.stdout
    };
    let code = |keys: &[&str], input: &str| {
        let keys: Vec<String> = keys.iter().map(|k| k.replace("{iso}", &iso)).collect();
        call_pam(&keys, input).status.code()
    };
    let none = pam(&[], "oi2.pdf");
    let first = pam(
        &["-sOutputICCProfile={pso}", "-sDefaultCMYKProfile={pso}"],
        "oi2.pdf",
    );
    let second = pam(
        &["-sOutputICCProfile={iso}", "-sDefaultCMYKProfile={iso}"],
        "oi2.pdf",
    );
    assert_ne!(first, none);
    assert_ne!(first, second);
    assert_eq!(pam(&["-dUsePDFX3Profile"], "oi2.pdf"), first);
    assert_eq!(pam(&["-dUsePDFX3Profile=0"], "oi2.pdf"), first);
    assert_eq!(pam(&["-dUsePDFX3Profile=1"], "oi2.pdf"), second);
    assert_eq!(pam(&["-dUsePDFX3Profile=2"], "oi2.pdf"), none);
    assert_eq!(pam(&["-dUsePDFX3Profile=false"], "oi2.pdf"), none);
    assert_eq!(
        pam(
            &["-sDefaultCMYKProfile={iso}", "-dUsePDFX3Profile"],
            "oi2.pdf"
        ),
        first
    );
    assert_eq!(pam(&["-sUseOutputIntent=ISOC"], "oi2.pdf"), none);
    assert_eq!(
        pam(&["-dUsePDFX3Profile"], "none.pdf"),
        pam(&[], "none.pdf")
    );
    assert_eq!(code(&["-dUsePDFX3Profile"], "rgb.pdf"), Some(1));
    assert_eq!(code(&["-dUsePDFX3Profile=1"], "rgb.pdf"), Some(0));
    assert_eq!(
        code(
            &["-sOutputICCProfile={iso}", "-dUsePDFX3Profile"],
            "oi2.pdf"
        ),
        Some(1)
    );
}

/// `-dMaxSpots` (`cond::spots`, Р5; по странице — §3 C): N меньше числа плашек выбранной
/// страницы — код 1, ничего не записано; страница без плашек или N не меньше — код 0.
#[test]
fn p3_max_spots() {
    let d = dir("p3_maxspots");
    std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("вход");
    let code = |keys: &[&str]| {
        let mut all = vec!["-q", "-sDEVICE=tiffsep", "-r72"];
        all.extend_from_slice(keys);
        all.extend(["-o", "m%d.tif", "sp.pdf"]);
        let o = run(&d, &all);
        let written = files(&d).len();
        for f in files(&d).keys() {
            std::fs::remove_file(d.join(f)).expect("удалить");
        }
        (o.status.code(), written)
    };
    assert_eq!(code(&["-dMaxSpots=0"]), (Some(1), 0));
    assert_eq!(code(&["-dMaxSpots=0", "-dLastPage=1"]), (Some(0), 5));
    assert_eq!(code(&["-dMaxSpots=1"]), (Some(0), 11));
}

/// Профиль ключа другого пространства на CMYK-устройстве — `profile.space`, код 1 до
/// рендера, ничего не записано (ревью диффа П3, п. 3; gs — код 0); профиль своего
/// пространства — код 0.
#[test]
fn p3_profile_space() {
    let d = dir("p3_space");
    std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("вход");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let srgb = root.join(SRGB).display().to_string();
    let iso = root.join(ISO).display().to_string();
    let grey = root
        .join("pdfe-color/profiles/sGrey-v4.icc")
        .display()
        .to_string();
    for (key, path, ok) in [
        ("DefaultCMYKProfile", &srgb, false),
        ("OutputICCProfile", &srgb, false),
        ("DefaultRGBProfile", &iso, false),
        ("DefaultGrayProfile", &srgb, false),
        ("DefaultCMYKProfile", &iso, true),
        ("DefaultRGBProfile", &srgb, true),
        ("DefaultGrayProfile", &grey, true),
    ] {
        let switch = format!("-s{key}={path}");
        let o = run(
            &d,
            &[
                "-q",
                "-sDEVICE=tiff32nc",
                "-r72",
                &switch,
                "-o",
                "t%d.tif",
                "sp.pdf",
            ],
        );
        let err = String::from_utf8_lossy(&o.stderr);
        let written = files(&d);
        for f in written.keys() {
            std::fs::remove_file(d.join(f)).expect("удалить");
        }
        if ok {
            assert!(o.status.success(), "{switch}: {err}");
        } else {
            assert_eq!(o.status.code(), Some(1), "{switch}");
            assert!(err.contains("profile.space"), "{switch}: {err}");
            assert!(written.is_empty(), "{switch}");
        }
    }
}
