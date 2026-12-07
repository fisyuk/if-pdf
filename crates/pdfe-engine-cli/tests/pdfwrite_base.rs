//! `pdfwrite`, основа (бриф S1-47, П2, Р8, «Стык с S1-52»): копия без ключей,
//! недостижимое — путь (А), ключи основы, значения-умолчания, «не готово», отказы,
//! условия по файлу, без страниц, битый вход, stdout, `%d`, версия и раскладка записи.
//! Без gs: сверка с gs — `pdfwrite_gs.rs`.

mod common;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;

use common::{
    bin, boxes_pdf, call, dir, nav_objs, nav_pdf, open, page_pdf, pdf, plates, raw_pdf, raws,
    sizes_pdf, stream, untouched,
};
use pdfe_engine_cli::pdfwrite::keys::{KEYS, State, TRANSFORM_NOT_READY};
use pdfe_engine_cli::{GsEnv, run};
use pdfe_model::{BoxKind, Layout, SaveOptions};

/// Итог запуска в процессе.
struct Ran {
    code: i32,
    out: Vec<u8>,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite …` в процессе; `{d}` в аргументах — папка теста.
fn pdfwrite(d: &Path, args: &[&str]) -> Ran {
    let dir = d.to_str().expect("путь UTF-8");
    let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into()];
    all.extend(args.iter().map(|a| OsString::from(a.replace("{d}", dir))));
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
        out,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn write(d: &Path, name: &str, bytes: &[u8]) {
    std::fs::write(d.join(name), bytes).expect("синтетика");
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    std::fs::read(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn has(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// Без ключей — копия выбранных страниц (С-3): все объекты байт в байт, версия входа,
/// невстроенный шрифт невстроенным, изображение прежним; два запуска — одни байты.
#[test]
fn copy_without_switches() {
    let d = dir("pw-copy");
    let input = {
        let mut b = page_pdf(
            "BT /F1 12 Tf 2 2 Td (Hi) Tj ET q 10 0 0 10 40 10 cm /Im1 Do Q",
            "/Font << /F1 5 0 R >> /XObject << /Im1 6 0 R >>",
            "",
            "",
            &[
                "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding >>"
                    .to_owned(),
                stream(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8",
                    "\u{0}\u{0}\u{0}\u{7f}\u{7f}\u{0}\u{0}\u{0}",
                ),
            ],
        );
        // Версия входа 1.4: без ключей выход остаётся 1.4 (gs пишет 1.7).
        b[5..8].copy_from_slice(b"1.4");
        b
    };
    write(&d, "in.pdf", &input);
    let r = pdfwrite(&d, &["-o", "{d}/a.pdf", "{d}/in.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let a = read(&d, "a.pdf");
    assert_eq!(
        untouched(&input, &a, &[]),
        raws(&input).len(),
        "все объекты прежние"
    );
    let doc = open(&a);
    assert_eq!(doc.version(), pdfe_model::Version { major: 1, minor: 4 });
    let facts = pdfe_info::info(&doc, &pdfe_info::Limits::default())
        .expect("сведения")
        .data;
    assert!(facts.fonts.iter().all(|f| !f.embedded), "шрифт невстроен");
    assert_eq!(facts.images.len(), 1);
    // Принцип 5: одинаковый вход и ключи — одинаковые байты.
    let r = pdfwrite(&d, &["-o", "{d}/b.pdf", "{d}/in.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(a, read(&d, "b.pdf"));
    // Строки хода без `-q` — как gs (Р8).
    let o = call(&bin(), &["-sDEVICE=pdfwrite", "-o", "c.pdf", "in.pdf"], &d);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        format!(
            "{}\nProcessing pages 1 through 1.\nPage 1\n",
            pdfe_engine_cli::banner()
        )
    );
}

/// Путь (А) Р8: выбор страниц и склейка — объектов удалённых страниц в выходе нет
/// (метки `%page-N` в несжатом содержимом; положительный контроль — метка оставшейся
/// страницы), ссылки на удалённые страницы — `null` по правилу переноса, ссылки на
/// оставшиеся — на месте. Откаты: `strip_unreachable: false` и без замены ссылок —
/// метки 1 и 3 в выходе, тест красный.
#[test]
fn unreachable_not_written() {
    let d = dir("pw-path-a");
    let nav = nav_pdf("");
    write(&d, "nav.pdf", &nav);
    write(&d, "a.pdf", &nav_pdf("a-"));
    write(&d, "b.pdf", &nav_pdf("b-"));
    let r = pdfwrite(
        &d,
        &[
            "-dFirstPage=2",
            "-dLastPage=2",
            "-o",
            "{d}/o.pdf",
            "{d}/nav.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let o = read(&d, "o.pdf");
    assert!(has(&o, "%page-2"), "положительный контроль");
    assert!(
        !has(&o, "%page-1") && !has(&o, "%page-3"),
        "удалённые страницы в выходе"
    );
    assert!(
        r.err.contains("Warning: pdfwrite.page_ref: ") && r.err.contains(": 8\n"),
        "{}",
        r.err
    );
    let objects = raws(&o);
    for gone in [3, 5, 6, 8] {
        assert!(!objects.contains_key(&gone), "объект {gone} записан");
    }
    let text = |n: u32| String::from_utf8_lossy(&objects[&n]).into_owned();
    // o1, o3: назначение на удалённую страницу снято целиком; o2 — на месте.
    assert!(!text(10).contains("/Dest"), "{}", text(10));
    assert!(text(11).contains("/D [4 0 R /Fit]"), "{}", text(11));
    assert!(!text(12).contains("/Dest"), "{}", text(12));
    // Дерево имён и `/Dests`: элемент массива — `null`, `/D` — снят.
    assert!(text(13).contains("[null /Fit]"), "{}", text(13));
    assert!(text(13).contains("[4 0 R /Fit]"), "{}", text(13));
    assert!(
        text(14).contains("/d1 [null /Fit]") && !text(14).contains("/D "),
        "{}",
        text(14)
    );
    // Ссылки страницы 2: на удалённые — без назначения, на оставшуюся — на месте.
    assert!(!text(15).contains("/Dest"), "{}", text(15));
    assert!(!text(16).contains("/D "), "{}", text(16));
    assert!(text(19).contains("/Dest [4 0 R /Fit]"), "{}", text(19));
    // Прочие объекты — байт в байт с прежними номерами.
    let same = untouched(&nav, &o, &[10, 12, 13, 14, 15, 16]);
    assert!(same >= 6, "{same}");
    // Склейка двух входов с выбором страниц — то же.
    let r = pdfwrite(
        &d,
        &[
            "-sPageList=1",
            "-o",
            "{d}/m.pdf",
            "{d}/a.pdf",
            "-sPageList=3",
            "{d}/b.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let m = read(&d, "m.pdf");
    assert!(
        has(&m, "%a-page-1") && has(&m, "%b-page-3"),
        "положительный контроль"
    );
    for gone in ["%a-page-2", "%a-page-3", "%b-page-1", "%b-page-2"] {
        assert!(!has(&m, gone), "{gone} в выходе склейки");
    }
    assert_eq!(open(&m).page_count(), 2);
    // Склейка всех страниц двух входов: страницы всех входов на месте.
    let r = pdfwrite(&d, &["-o", "{d}/all.pdf", "{d}/a.pdf", "{d}/b.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let all = read(&d, "all.pdf");
    for p in 1..=3 {
        assert!(has(&all, &format!("%a-page-{p}")) && has(&all, &format!("%b-page-{p}")));
    }
    assert_eq!(open(&all).page_count(), 6);
}

/// Ссылки страницы `n` выхода: левый край `/Rect` → словарь аннотации.
fn links(
    doc: &pdfe_model::Document,
    n: usize,
) -> std::collections::BTreeMap<i64, pdfe_model::Dict> {
    use pdfe_model::Object;
    let page = doc.page(n).expect("страница").expect("читается");
    let Some(Object::Array(annots)) = page.dict().get(b"Annots") else {
        panic!("стр. {n}: нет /Annots");
    };
    annots
        .iter()
        .map(|a| {
            let Object::Ref(id) = a else {
                panic!("прямая аннотация")
            };
            let value = doc.value(*id).expect("читается").expect("есть");
            let dict = value.dict().expect("словарь").clone();
            let Some(Object::Array(rect)) = dict.get(b"Rect") else {
                panic!("нет /Rect")
            };
            (rect[0].as_int().expect("целое"), dict)
        })
        .collect()
}

/// Страница, на которую ведёт явное назначение `/Dest` (или `/D` действия `/A`) ссылки.
fn goes_to(doc: &pdfe_model::Document, link: &pdfe_model::Dict) -> Option<pdfe_model::ObjId> {
    use pdfe_model::Object;
    let action;
    let dest = match link.get(b"A") {
        Some(Object::Dict(a)) => a.get(b"D"),
        Some(Object::Ref(id)) => {
            action = doc.value(*id).ok()??.dict()?.clone();
            action.get(b"D")
        }
        _ => link.get(b"Dest"),
    };
    match dest? {
        Object::Array(items) => items.first()?.as_ref_id(),
        _ => None,
    }
}

/// Страница, на которую ведёт `/D` действия `key` словаря `/AA` у `dict` (ссылки по пути
/// разыменовываются).
fn aa_goes_to(
    doc: &pdfe_model::Document,
    dict: &pdfe_model::Dict,
    key: &[u8],
) -> Option<pdfe_model::ObjId> {
    use pdfe_model::Object;
    let deref = |o: &Object| -> Option<pdfe_model::Dict> {
        match o {
            Object::Dict(d) => Some(d.clone()),
            Object::Ref(id) => doc.value(*id).ok()??.dict().cloned(),
            _ => None,
        }
    };
    let action = deref(deref(dict.get(b"AA")?)?.get(key)?)?;
    match action.get(b"D")? {
        Object::Array(items) => items.first()?.as_ref_id(),
        _ => None,
    }
}

/// Склейка (ревью диффа П2, решения 2 и 3; повторное ревью П2, решение 1): именованные
/// назначения ссылок второго входа — `/Dest`, `/A`, `/AA` ссылки и `/AA` страницы — явными
/// на его же страницы (у `nav.pdf` имена совпадают, как у документов LaTeX); ссылки
/// первого входа — именами по его дереву; оглавление второго входа не переносится —
/// `Warning: pdfwrite.outline_dropped`; `transfer.named_dest` не печатается. Имени нет во
/// входе — назначение снято, `Warning: pdfwrite.named_dest` со счётом; имя вне `/Dest`,
/// `/A`, `/AA` (частный ключ ссылки) остаётся — `Warning: pdfwrite.named_dest` с числом
/// оставленных. Откаты: без развёртывания — ссылка второго входа ведёт через имя первого,
/// тест красный; без `/AA` в развёртывании — `/AA` страницы и ссылки ведут через имена
/// первого входа, красный; без предупреждения об оставленных — красный; без
/// предупреждения об оглавлении — красный.
#[test]
fn merge_named_destinations() {
    let d = dir("pw-named");
    write(&d, "a.pdf", &nav_pdf("a-"));
    // Второй вход: у стр. 2 прямой `/AA` (`/O` → `(n3)`) и ссылка x = 50 с косвенным `/AA`
    // (`/E` → косвенное действие `(n1)`).
    let mut b = nav_objs("b-");
    b[3] = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 7 0 R \
            /Resources << >> /Annots [15 0 R 16 0 R 17 0 R 18 0 R 19 0 R 20 0 R] \
            /AA << /O << /S /GoTo /D (n3) >> >> >>"
        .to_owned();
    b.push(
        "<< /Type /Annot /Subtype /Link /Rect [50 0 60 10] /Border [0 0 0] /AA 21 0 R >>"
            .to_owned(),
    );
    b.push("<< /E 22 0 R >>".to_owned());
    b.push("<< /S /GoTo /D (n1) >>".to_owned());
    write(&d, "b.pdf", &raw_pdf(&b));
    let r = pdfwrite(&d, &["-o", "{d}/m.pdf", "{d}/a.pdf", "{d}/b.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err.contains("Warning: pdfwrite.outline_dropped: ") && r.err.contains("b.pdf"),
        "{}",
        r.err
    );
    assert_eq!(
        r.err.matches("pdfwrite.outline_dropped").count(),
        1,
        "{}",
        r.err
    );
    assert!(
        !r.err.contains("transfer.named_dest") && !r.err.contains("pdfwrite.named_dest"),
        "{}",
        r.err
    );
    let m = open(&read(&d, "m.pdf"));
    assert_eq!(m.page_count(), 6);
    let page = |n: usize| m.page(n).expect("стр.").expect("читается").id();
    // Второй вход: стр. 5 выхода — его стр. 2; `(n3)` → его стр. 3 (6 выхода), `/d1` →
    // его стр. 1 (4 выхода), явные — как были.
    let b = links(&m, 5);
    assert_eq!(goes_to(&m, &b[&20]), page(6), "{:?}", b[&20]);
    assert_eq!(goes_to(&m, &b[&30]), page(4), "{:?}", b[&30]);
    assert_eq!(goes_to(&m, &b[&0]), page(4));
    assert_eq!(goes_to(&m, &b[&10]), page(6));
    assert_eq!(goes_to(&m, &b[&40]), page(5));
    let five = m.page(5).expect("стр.").expect("читается");
    assert_eq!(
        aa_goes_to(&m, five.dict(), b"O"),
        page(6),
        "{:?}",
        five.dict()
    );
    assert_eq!(aa_goes_to(&m, &b[&50], b"E"), page(4), "{:?}", b[&50]);
    // Первый вход: имена на месте, дерево имён — его.
    let a = links(&m, 2);
    assert!(
        matches!(a[&20].get(b"Dest"), Some(pdfe_model::Object::Str(s)) if s == b"n3"),
        "{:?}",
        a[&20]
    );
    // Имени нет; строка по дереву; имя по `/Dests` со значением-словарём через
    // косвенное действие; имя под частным ключом ссылки — остаётся.
    let named = page_pdf(
        "",
        "",
        "/Annots [5 0 R 6 0 R 7 0 R 9 0 R]",
        "/Names << /Dests << /Names [(x) [3 0 R /Fit]] >> >> \
         /Dests << /y << /D [3 0 R /XYZ 0 36 0] >> >>",
        &[
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /Dest (zz) >>".to_owned(),
            "<< /Type /Annot /Subtype /Link /Rect [10 0 20 10] /A << /S /GoTo /D (x) >> >>"
                .to_owned(),
            "<< /Type /Annot /Subtype /Link /Rect [20 0 30 10] /A 8 0 R >>".to_owned(),
            "<< /S /GoTo /D /y >>".to_owned(),
            "<< /Type /Annot /Subtype /Link /Rect [30 0 40 10] /Xa << /S /GoTo /D (x) >> >>"
                .to_owned(),
        ],
    );
    write(&d, "one.pdf", &pdf(&["0 0 0 1 k 0 0 9 9 re f"]));
    write(&d, "named.pdf", &named);
    let r = pdfwrite(&d, &["-o", "{d}/n.pdf", "{d}/one.pdf", "{d}/named.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err.contains("Warning: pdfwrite.named_dest: ")
            && r.err.contains("named.pdf")
            && r.err.contains("removed from links: 1\n"),
        "{}",
        r.err
    );
    assert!(
        r.err.contains(
            "named destinations left as is; they resolve by the first input's names: 1\n"
        ),
        "{}",
        r.err
    );
    assert!(!r.err.contains("outline_dropped"), "{}", r.err);
    let n = open(&read(&d, "n.pdf"));
    let second = n.page(2).expect("стр.").expect("читается").id();
    let l = links(&n, 2);
    assert!(l[&0].get(b"Dest").is_none(), "{:?}", l[&0]);
    assert_eq!(goes_to(&n, &l[&10]), second, "{:?}", l[&10]);
    assert_eq!(goes_to(&n, &l[&20]), second, "{:?}", l[&20]);
}

/// Выбор страниц, перестановка повтором входа, `%d`, stdout: число и порядок страниц
/// (по размеру), рендер страниц выхода равен рендеру тех же страниц входа.
#[test]
fn pages_order_and_render() {
    let d = dir("pw-pages");
    let sizes = [(72, 36), (80, 40), (90, 45)];
    let input = sizes_pdf(&sizes);
    write(&d, "s.pdf", &input);
    let dims = |bytes: &[u8]| -> Vec<(f64, f64)> {
        let doc = open(bytes);
        (1..=doc.page_count())
            .map(|n| {
                let m = doc.page(n).expect("стр.").expect("читается").media_box();
                (m.right - m.left, m.top - m.bottom)
            })
            .collect()
    };
    let size = |p: usize| (f64::from(sizes[p - 1].0), f64::from(sizes[p - 1].1));
    let options = pdfe_render::Options::default();
    let cases: [(&[&str], &[usize]); 5] = [
        (&["{d}/s.pdf"], &[1, 2, 3]),
        (&["-dFirstPage=2", "-dLastPage=3", "{d}/s.pdf"], &[2, 3]),
        (&["-sPageList=1,3", "{d}/s.pdf"], &[1, 3]),
        (&["{d}/s.pdf", "{d}/s.pdf"], &[1, 2, 3, 1, 2, 3]),
        (
            &["-sPageList=3", "{d}/s.pdf", "-sPageList=1,2", "{d}/s.pdf"],
            &[3, 1, 2],
        ),
    ];
    for (args, pages) in cases {
        let mut a = vec!["-o", "{d}/o.pdf"];
        a.extend_from_slice(args);
        let r = pdfwrite(&d, &a);
        assert_eq!(r.code, 0, "{a:?}: {}", r.err);
        let o = read(&d, "o.pdf");
        let want: Vec<_> = pages.iter().map(|&p| size(p)).collect();
        assert_eq!(dims(&o), want, "{a:?}");
        for (k, &p) in pages.iter().enumerate() {
            assert!(
                plates(&o, k + 1, &options) == plates(&input, p, &options),
                "{a:?}: рендер стр. {} выхода ≠ стр. {p} входа",
                k + 1
            );
        }
    }
    // `%d`: файл на страницу, номера сквозные по входам (замер П2, шаг 0).
    let r = pdfwrite(
        &d,
        &[
            "-o",
            "{d}/p%02d.pdf",
            "{d}/s.pdf",
            "-sPageList=2",
            "{d}/s.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    for (k, p) in [(1, 1), (2, 2), (3, 3), (4, 2)] {
        let one = read(&d, &format!("p{k:02}.pdf"));
        assert_eq!(dims(&one), vec![size(p)], "p{k:02}");
        for q in 1..=3 {
            assert_eq!(
                has(&one, &format!("%size-{q}")),
                q == p,
                "p{k:02}: метка {q}"
            );
        }
    }
    assert!(!d.join("p05.pdf").exists());
    // `-` — stdout: те же байты, что файл.
    let r = pdfwrite(&d, &["-o", "-", "{d}/s.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let r2 = pdfwrite(&d, &["-o", "{d}/f.pdf", "{d}/s.pdf"]);
    assert_eq!(r2.code, 0, "{}", r2.err);
    assert_eq!(r.out, read(&d, "f.pdf"));
}

/// `-dUse<Box>Box` (Р8; замер П2, шаг 0, P2-D): MediaBox — бокс, прижатый к MediaBox,
/// прочие боксы сняты; без бокса — MediaBox и CropBox на месте, Bleed, Trim, Art сняты.
/// Рендер выхода равен рендеру входа с тем же боксом.
#[test]
fn use_box() {
    let d = dir("pw-box");
    let all = "/CropBox [5 5 195 195] /BleedBox [10 10 190 190] /TrimBox [20 20 180 180] \
               /ArtBox [30 30 170 170]";
    let files = [
        ("boxes.pdf", boxes_pdf("0 0 200 200", all)),
        (
            "off.pdf",
            boxes_pdf("100 50 300 250", "/TrimBox [120 70 280 230]"),
        ),
        (
            "trimout.pdf",
            boxes_pdf("0 0 200 200", "/TrimBox [-10 20 150 250]"),
        ),
        (
            "croponly.pdf",
            boxes_pdf(
                "0 0 200 200",
                "/CropBox [5 5 195 195] /BleedBox [10 10 190 190]",
            ),
        ),
        (
            "rot.pdf",
            boxes_pdf("0 0 200 200", "/TrimBox [20 20 180 100] /Rotate 90"),
        ),
        // TrimBox нулевой площади — как бокса нет (замер `method/s147_p2_boxes.py`).
        (
            "zerotrim.pdf",
            boxes_pdf(
                "0 0 200 200",
                "/CropBox [5 5 195 195] /TrimBox [20 20 20 180]",
            ),
        ),
    ];
    for (name, bytes) in &files {
        write(&d, name, bytes);
    }
    // Вход, ключ, бокс рендера, MediaBox выхода, боксы, оставшиеся в выходе.
    type Case<'a> = (&'a str, &'a str, BoxKind, [f64; 4], &'a [BoxKind]);
    let cases: [Case; 7] = [
        (
            "boxes.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [20.0, 20.0, 180.0, 180.0],
            &[],
        ),
        (
            "boxes.pdf",
            "-dUseArtBox",
            BoxKind::Art,
            [30.0, 30.0, 170.0, 170.0],
            &[],
        ),
        (
            "off.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [120.0, 70.0, 280.0, 230.0],
            &[],
        ),
        (
            "trimout.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [0.0, 20.0, 150.0, 200.0],
            &[],
        ),
        (
            "croponly.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [0.0, 0.0, 200.0, 200.0],
            &[BoxKind::Crop],
        ),
        (
            "rot.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [20.0, 20.0, 180.0, 100.0],
            &[],
        ),
        (
            "zerotrim.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [0.0, 0.0, 200.0, 200.0],
            &[BoxKind::Crop],
        ),
    ];
    for (name, switch, kind, media, kept) in cases {
        let r = pdfwrite(&d, &[switch, "-o", "{d}/o.pdf", &format!("{{d}}/{name}")]);
        assert_eq!(r.code, 0, "{name} {switch}: {}", r.err);
        let o = read(&d, "o.pdf");
        let doc = open(&o);
        let page = doc.page(1).expect("стр.").expect("читается");
        let m = page.media_box();
        assert_eq!([m.left, m.bottom, m.right, m.top], media, "{name} {switch}");
        for k in [BoxKind::Crop, BoxKind::Bleed, BoxKind::Trim, BoxKind::Art] {
            let declared = page.declared(k).expect("бокс").value;
            // CropBox, равный MediaBox, — то же, что его нет (§14.11.2).
            let present = declared.is_some_and(|c| c.normalized() != m);
            assert_eq!(present, kept.contains(&k), "{name} {switch}: {k:?}");
        }
        let mut options = pdfe_render::Options::default();
        options.page_box = kind;
        let input = files
            .iter()
            .find(|(n, _)| *n == name)
            .expect("вход")
            .1
            .clone();
        assert!(
            plates(&o, 1, &options) == plates(&input, 1, &options),
            "{name} {switch}: рендер"
        );
        // Прочие объекты — прежние.
        untouched(&input, &o, &[]);
    }
}

/// `-dNoUserUnit` (Р8): `/UserUnit` снят, боксы прежние; рендер выхода при 144 dpi равен
/// рендеру входа с `/UserUnit 2` при 72 dpi.
#[test]
fn no_user_unit() {
    let d = dir("pw-uu");
    let input = boxes_pdf("0 0 200 200", "/UserUnit 2");
    write(&d, "uu.pdf", &input);
    let r = pdfwrite(&d, &["-dNoUserUnit", "-o", "{d}/o.pdf", "{d}/uu.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let o = read(&d, "o.pdf");
    let doc = open(&o);
    let page = doc.page(1).expect("стр.").expect("читается");
    assert_eq!(page.user_unit(), 1.0);
    assert!(!has(&o, "/UserUnit"));
    let at = |dpi| {
        let mut options = pdfe_render::Options::default();
        options.dpi = dpi;
        options
    };
    assert!(plates(&o, 1, &at(144)) == plates(&input, 1, &at(72)));
    // Без ключа `/UserUnit` на месте.
    let r = pdfwrite(&d, &["-o", "{d}/k.pdf", "{d}/uu.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        open(&read(&d, "k.pdf"))
            .page(1)
            .expect("стр.")
            .expect("чит.")
            .user_unit(),
        2.0
    );
}

/// Аргумент ключа со значением `v` по строке таблицы.
fn arg(name: &str, v: &str) -> Option<String> {
    let numeric = v.parse::<f64>().is_ok();
    if matches!(v, "true" | "false") || numeric || v.starts_with('/') {
        Some(format!("-d{name}={v}"))
    } else if v.chars().all(|c| c.is_ascii_alphanumeric()) {
        Some(format!("-s{name}={v}"))
    } else {
        None
    }
}

/// Значение-умолчание gs по строке таблицы (С-4) — код 0, выход как без ключа.
#[test]
fn defaults_are_no_switch() {
    let d = dir("pw-defaults");
    write(
        &d,
        "two.pdf",
        &pdf(&["0 0 0 1 k 0 0 9 9 re f", "1 0 0 0 k 0 0 9 9 re f"]),
    );
    let r = pdfwrite(&d, &["-o", "{d}/base.pdf", "{d}/two.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let base = read(&d, "base.pdf");
    let mut tried = 0;
    for key in KEYS {
        let Some((value, _)) = key.default else {
            continue;
        };
        for name in key.names {
            let Some(switch) = arg(name, value) else {
                continue;
            };
            let r = pdfwrite(&d, &[&switch, "-o", "{d}/k.pdf", "{d}/two.pdf"]);
            assert_eq!(r.code, 0, "{switch}: {}", r.err);
            assert!(r.err.is_empty(), "{switch}: {}", r.err);
            assert!(
                read(&d, "k.pdf") == base,
                "{switch}: выход ≠ выходу без ключа"
            );
            tried += 1;
        }
    }
    assert!(tried >= 25, "{tried}");
    // Без действия по замеру правок П2 (P2-E): выход gs с ключом и без него один.
    for switches in [
        &["-dDOPDFMARKS"][..],
        &["-dDOPDFMARKS=false"],
        &["-dDownScaleFactor=2"],
        &["-dDEVICEWIDTH=3000", "-dDEVICEHEIGHT=3000"],
    ] {
        let mut args = switches.to_vec();
        args.extend(["-o", "{d}/k.pdf", "{d}/two.pdf"]);
        let r = pdfwrite(&d, &args);
        assert_eq!(r.code, 0, "{switches:?}: {}", r.err);
        assert!(r.err.is_empty(), "{switches:?}: {}", r.err);
        assert!(
            read(&d, "k.pdf") == base,
            "{switches:?}: выход ≠ выходу без ключа"
        );
    }
}

/// Каждый ключ «не готово» — код 1, файла нет, текст по владельцу («Стык с S1-52»,
/// п. 6). Откат: `plan::check`, молча пропускающий ключ, — код 0, тест красный.
#[test]
fn not_ready() {
    let d = dir("pw-not-ready");
    write(&d, "one.pdf", &pdf(&["0 0 0 1 k 0 0 9 9 re f"]));
    let mut tried = 0;
    for key in KEYS.iter().filter(|k| k.state == State::NotReady) {
        for name in key.names {
            let switch = match key.when {
                pdfe_engine_cli::gs::switches::When::Name(v) => format!("-s{name}={v}"),
                pdfe_engine_cli::gs::switches::When::Bool(b) => format!("-d{name}={b}"),
                other => panic!("{name}: {other:?}"),
            };
            let r = pdfwrite(&d, &[&switch, "-o", "{d}/o.pdf", "{d}/one.pdf"]);
            assert_eq!(r.code, 1, "{switch}");
            assert_eq!(
                r.err,
                format!("Error: switch.not_ready: {switch}: {}\n", key.hint),
                "{switch}"
            );
            if key.owner.starts_with("S1-52") {
                assert_eq!(key.hint, TRANSFORM_NOT_READY, "{switch}");
            }
            assert!(!d.join("o.pdf").exists(), "{switch}: файл записан");
            tried += 1;
        }
    }
    // S1-52 «П1д–П3» made `-sColorConversionStrategy=CMYK`, `-dPreserveSeparation=false`
    // and `-dPreserveDeviceN=false` ready (`tests/pdfwrite_transform.rs`): the set is empty.
    assert_eq!(tried, 0);
}

/// Отказы по таблице и по замеру шага 0 — код 1, файла нет.
#[test]
fn refused() {
    let d = dir("pw-refused");
    write(&d, "one.pdf", &pdf(&["0 0 0 1 k 0 0 9 9 re f"]));
    // Постановление 3 S1-56, п. 1: `-dDownsampleColorImages=true` и
    // `-dAutoFilterColorImages=false` без `/FlateEncode` исполняет S1-56
    // (`tests/pdfwrite_images.rs`), их отказы отсюда убраны.
    let cases: [(&str, &str); 17] = [
        ("-dFIXEDMEDIA", "clips the content"),
        ("-dFIXEDMEDIA=false", "clips the content"),
        ("-g300x300", "clips the content"),
        ("-dNOINTERPOLATE", "/Interpolate"),
        ("-dDOINTERPOLATE", "sets /Interpolate"),
        ("-dTextAlphaBits=4", "rangecheck"),
        ("-dCompatibilityLevel=1.2", "the lowest level is 1.3"),
        ("-dCompatibilityLevel=1.8", "PDF 2.0"),
        ("-dPDFX=5", "-dPDFX takes 0 to 4"),
        ("-dPDFXTrimBoxToMediaBoxOffset=1", "setdistillerparams"),
        ("-dPDFXBleedBoxToTrimBoxOffset=1", "setdistillerparams"),
        ("-dCompatibilityLevel=1.45", "this value is not supported"),
        ("-dPDFA=4", "-dPDFA takes 1, 2, 3, true, false or no value"),
        ("-dHaveTransparency=false", "engine queue"),
        (
            "-sColorConversionStrategy=/CMYK",
            "this value is not supported",
        ),
        (
            "-sColorConversionStrategy=sRGB",
            "device-independent colour",
        ),
        ("-dDOPDFMARKS=1", "this value is not supported"),
    ];
    for (switch, text) in cases {
        let r = pdfwrite(&d, &[switch, "-o", "{d}/o.pdf", "{d}/one.pdf"]);
        assert_eq!(r.code, 1, "{switch}");
        assert!(
            r.err
                .starts_with(&format!("Error: switch.unsupported: {switch}: "))
                && r.err.contains(text),
            "{switch}: {}",
            r.err
        );
        assert!(!d.join("o.pdf").exists(), "{switch}");
    }
    // Вместе с `/FlateEncode` — без действия (таблица S1-52).
    let r = pdfwrite(
        &d,
        &[
            "-dAutoFilterColorImages=false",
            "-dColorImageFilter=/FlateEncode",
            "-o",
            "{d}/o.pdf",
            "{d}/one.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    // «Последнее значение `/DCTEncode` — отказ» убрано (постановление 3 S1-56,
    // п. 1): `/DCTEncode` исполняет S1-56.
    std::fs::remove_file(d.join("o.pdf")).expect("убрать");
    // A level below the document lowers it (brief S1-88, D2): PDF 1.4 written.
    let r = pdfwrite(
        &d,
        &["-dCompatibilityLevel=1.4", "-o", "{d}/o.pdf", "{d}/one.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let out = std::fs::read(d.join("o.pdf")).expect("output");
    assert!(out.starts_with(b"%PDF-1.4"));
    std::fs::remove_file(d.join("o.pdf")).expect("remove");
    // The same under -dPDFA (diff review П1, 2): PDF 1.5 written.
    let r = pdfwrite(
        &d,
        &[
            "-dPDFA=2",
            "-dCompatibilityLevel=1.5",
            "-o",
            "{d}/o.pdf",
            "{d}/one.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let out = std::fs::read(d.join("o.pdf")).expect("output");
    assert!(out.starts_with(b"%PDF-1.5"), "{:?}", &out[..8]);
    std::fs::remove_file(d.join("o.pdf")).expect("remove");
    // -dPDFA with -dPDFX: refused before output (T312).
    let r = pdfwrite(
        &d,
        &["-dPDFA=2", "-dPDFX=4", "-o", "{d}/o.pdf", "{d}/one.pdf"],
    );
    assert_eq!(r.code, 1);
    assert!(r.err.contains("one of -dPDFA, -dPDFX"), "{}", r.err);
    assert!(!d.join("o.pdf").exists());
}

/// Условия по выбранным страницам (таблица S1-52): `/HT` — отказ; без него — код 0.
/// Ключи аннотаций (S1-57 П3, Р5) — код 0: печатный виджет с видом впечатан (`/Widget`
/// в выходе нет, S1-57 `measurements.md` §1 п. 1), `/AcroForm` снят (§3 п. 6). Невстроенный шрифт с ключами встраивания — код 0: шрифт
/// встраивается (S1-58 П3; проверки — `pdfwrite_embed.rs`).
#[test]
fn file_conditions() {
    let d = dir("pw-cond");
    let plain = pdf(&["0 0 0 1 k 0 0 9 9 re f"]);
    let ht = page_pdf(
        "/G1 gs 0 0 0 1 k 0 0 9 9 re f",
        "/ExtGState << /G1 << /HT /Default >> >>",
        "",
        "",
        &[],
    );
    let font = |base: &str| {
        page_pdf(
            "BT /F1 12 Tf (A) Tj ET",
            "/Font << /F1 5 0 R >>",
            "",
            "",
            &[format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{base} >>"
            )],
        )
    };
    let square = common::annot_pdf(Some(4), "Square", true);
    // Печатный виджет — с `/FT` и `/T` (поле), иначе вход битый для чтения аннотаций; с
    // видом `/AP /N` — его впечатывают.
    let widget = page_pdf(
        "",
        "",
        "/Annots [5 0 R]",
        "",
        &[
            "<< /Type /Annot /Subtype /Widget /FT /Btn /T (a) /Rect [10 10 30 30] /F 4 \
             /AP << /N 6 0 R >> >>"
                .to_owned(),
            common::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
                "0 0 1 rg 0 0 20 20 re f",
            ),
        ],
    );
    let form = page_pdf("", "", "", "/AcroForm << /Fields [] >>", &[]);
    for (name, bytes) in [
        ("plain.pdf", plain),
        ("ht.pdf", ht),
        ("arial.pdf", font("Arial")),
        ("helv.pdf", font("Helvetica")),
        ("square.pdf", square),
        ("widget.pdf", widget),
        ("form.pdf", form),
    ] {
        write(&d, name, &bytes);
    }
    let cases: [(&str, &str, Option<&str>); 9] = [
        ("-dPreserveHalftoneInfo=false", "plain.pdf", None),
        ("-dPreserveHalftoneInfo=false", "ht.pdf", Some("/HT")),
        ("-dEmbedAllFonts=true", "helv.pdf", None),
        ("-dEmbedAllFonts=false", "arial.pdf", None),
        ("-dEmbedSubstituteFonts=true", "arial.pdf", None),
        ("-dShowAnnots=true", "square.pdf", None),
        ("-dShowAnnots=true", "widget.pdf", None),
        ("-dPreserveAnnots=true", "form.pdf", None),
        ("-dShowAcroForm=false", "widget.pdf", None),
    ];
    for (switch, file, refused) in cases {
        let _ = std::fs::remove_file(d.join("o.pdf"));
        let input = format!("{{d}}/{file}");
        let r = pdfwrite(&d, &[switch, "-o", "{d}/o.pdf", &input]);
        match refused {
            None => {
                assert_eq!(r.code, 0, "{switch} {file}: {}", r.err);
                let out = read(&d, "o.pdf");
                if file == "widget.pdf" {
                    assert!(!has(&out, "/Widget"), "{switch}: виджет не впечатан");
                    assert!(has(&out, "0 0 1 rg"), "{switch}: вида нет в выходе");
                }
                if file == "form.pdf" {
                    assert!(!has(&out, "/AcroForm"), "{switch}: /AcroForm не снят");
                }
            }
            Some(text) => {
                assert_eq!(r.code, 1, "{switch} {file}");
                assert!(
                    r.err.starts_with("Error: switch.unsupported: ") && r.err.contains(text),
                    "{switch} {file}: {}",
                    r.err
                );
                assert!(!d.join("o.pdf").exists(), "{switch} {file}");
            }
        }
    }
    // Без ключа — копия (С-3): условие не проверяется.
    let r = pdfwrite(&d, &["-o", "{d}/o.pdf", "{d}/widget.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
}

/// Условие `/HT` на цепочке вложенных форм (ревью диффа П2, п. 1): `/HT` — в последней
/// форме. 3 формы — отказ с `/HT`; 10 000 — `pdf.limit` (предел вложенности
/// интерпретатора), код 1, а не аварийное завершение; без ключа — копия, код 0. Бинарник
/// — отдельным процессом: переполнение стека дало бы код 134, а не падение набора тестов.
/// Откат: рекурсивный обход (до правки) — код 134, тест красный.
#[test]
fn halftone_deep_forms() {
    let d = dir("pw-ht-deep");
    let chain =
        |n: usize| {
            let extra: Vec<String> = (0..n)
            .map(|i| {
                let resources = if i + 1 < n {
                    format!("/XObject << /F {} 0 R >>", 6 + i)
                } else {
                    "/ExtGState << /G1 << /HT /Default >> >>".to_owned()
                };
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << {resources} >>"
                    ),
                    if i + 1 < n { "/F Do" } else { "/G1 gs 0 0 9 9 re f" },
                )
            })
            .collect();
            page_pdf("/F Do", "/XObject << /F 5 0 R >>", "", "", &extra)
        };
    write(&d, "short.pdf", &chain(3));
    write(&d, "deep.pdf", &chain(10_000));
    let run = |args: &[&str]| {
        let _ = std::fs::remove_file(d.join("o.pdf"));
        let mut all = vec!["-q", "-sDEVICE=pdfwrite", "-o", "o.pdf"];
        all.extend_from_slice(args);
        let o = call(&bin(), &all, &d);
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let (code, err) = run(&["-dPreserveHalftoneInfo=false", "short.pdf"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.starts_with("Error: switch.unsupported: ") && err.contains("/HT"),
        "{err}"
    );
    let (code, err) = run(&["-dPreserveHalftoneInfo=false", "deep.pdf"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.starts_with("Error: pdf.limit: "), "{err}");
    assert!(!d.join("o.pdf").exists());
    let (code, err) = run(&["deep.pdf"]);
    assert_eq!(code, Some(0), "{err}");
}

/// Без страниц (`FirstPage > LastPage`, `FirstPage` за концом, без входов; с `%d` и без)
/// — код 1 `pages.none`, файла нет; номер `PageList` за концом — `pages.not_found`;
/// битый или отсутствующий вход среди нескольких — код 1, файла нет.
#[test]
fn nothing_written() {
    let d = dir("pw-none");
    write(
        &d,
        "two.pdf",
        &pdf(&["0 0 0 1 k 0 0 9 9 re f", "1 0 0 0 k 0 0 9 9 re f"]),
    );
    write(&d, "bad.pdf", b"%PDF-1.4\nmusor\n");
    let cases: [(&[&str], &str); 10] = [
        (
            &[
                "-dFirstPage=2",
                "-dLastPage=1",
                "-o",
                "{d}/o.pdf",
                "{d}/two.pdf",
            ],
            "pages.none",
        ),
        (
            &[
                "-dFirstPage=2",
                "-dLastPage=1",
                "-o",
                "{d}/o%d.pdf",
                "{d}/two.pdf",
            ],
            "pages.none",
        ),
        (
            &["-dFirstPage=5", "-o", "{d}/o.pdf", "{d}/two.pdf"],
            "pages.none",
        ),
        (
            &["-dFirstPage=5", "-o", "{d}/o%d.pdf", "{d}/two.pdf"],
            "pages.none",
        ),
        (&["-o", "{d}/o.pdf"], "pages.none"),
        (&["-o", "{d}/o%d.pdf"], "pages.none"),
        (
            &["-sPageList=1,3", "-o", "{d}/o.pdf", "{d}/two.pdf"],
            "pages.not_found",
        ),
        (
            &["-o", "{d}/o.pdf", "{d}/two.pdf", "{d}/bad.pdf"],
            "pdf.malformed",
        ),
        (
            &["-o", "{d}/o.pdf", "{d}/two.pdf", "{d}/nosuch.pdf"],
            "input.not_found",
        ),
        (
            &["-o", "{d}/o%d.pdf", "{d}/nosuch.pdf", "{d}/two.pdf"],
            "input.not_found",
        ),
    ];
    for (args, code) in cases {
        let r = pdfwrite(&d, args);
        assert_eq!(r.code, 1, "{args:?}");
        assert!(
            r.err.starts_with(&format!("Error: {code}: ")),
            "{args:?}: {}",
            r.err
        );
        let left: Vec<_> = std::fs::read_dir(&d)
            .expect("папка")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('o'))
            .collect();
        assert!(left.is_empty(), "{args:?}: {left:?}");
    }
    // Один из входов без страниц — предупреждение, прочие записаны.
    let r = pdfwrite(
        &d,
        &[
            "-o",
            "{d}/w.pdf",
            "{d}/two.pdf",
            "-dFirstPage=9",
            "{d}/two.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err.contains("Warning: pages.none: no pages selected"),
        "{}",
        r.err
    );
    assert_eq!(open(&read(&d, "w.pdf")).page_count(), 2);
}

/// `-dCompatibilityLevel` поднимает версию (`require_version`); `-dWriteObjStms=false`,
/// `-dWriteXRefStm=false` — таблица xref без объектных потоков; без них — как у входа.
#[test]
fn version_and_layout() {
    let d = dir("pw-write");
    let mut v14 = pdf(&["0 0 0 1 k 0 0 9 9 re f"]);
    v14[5..8].copy_from_slice(b"1.4");
    write(&d, "v14.pdf", &v14);
    let r = pdfwrite(
        &d,
        &["-dCompatibilityLevel=1.7", "-o", "{d}/o.pdf", "{d}/v14.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        open(&read(&d, "o.pdf")).version(),
        pdfe_model::Version { major: 1, minor: 7 }
    );
    let r = pdfwrite(
        &d,
        &["-dCompatibilityLevel=1.4", "-o", "{d}/o.pdf", "{d}/v14.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(read(&d, "o.pdf")[..8], *b"%PDF-1.4");
    // Вход с потоком xref и объектными потоками: запись движка `Layout::Compact`.
    let compact = {
        let doc = open(&raw_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R /Resources << /ExtGState << /G 5 0 R >> >> >>".to_owned(),
            stream("", "/G gs 0 0 9 9 re f"),
            "<< /CA 1 >>".to_owned(),
        ]));
        let options = SaveOptions {
            layout: Layout::Compact,
            ..SaveOptions::default()
        };
        doc.save(&options).expect("запись").bytes.to_vec()
    };
    assert!(has(&compact, "/ObjStm"));
    write(&d, "c.pdf", &compact);
    let r = pdfwrite(&d, &["-o", "{d}/auto.pdf", "{d}/c.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(has(&read(&d, "auto.pdf"), "/ObjStm"));
    for switch in ["-dWriteObjStms=false", "-dWriteXRefStm=false"] {
        let r = pdfwrite(&d, &[switch, "-o", "{d}/cl.pdf", "{d}/c.pdf"]);
        assert_eq!(r.code, 0, "{switch}: {}", r.err);
        let cl = read(&d, "cl.pdf");
        assert!(!has(&cl, "/ObjStm") && has(&cl, "\nxref\n"), "{switch}");
    }
    // Последнее значение ключа действует.
    let r = pdfwrite(
        &d,
        &[
            "-dWriteObjStms=false",
            "-dWriteObjStms=true",
            "-o",
            "{d}/l.pdf",
            "{d}/c.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(has(&read(&d, "l.pdf"), "/ObjStm"));
}

/// Сбой записи после начала вывода: файлы этого запуска удаляются (Р10). Второй файл
/// `%d` — в папку, которой нет.
#[test]
fn written_files_removed_on_failure() {
    let d = dir("pw-fail");
    write(
        &d,
        "two.pdf",
        &pdf(&["0 0 0 1 k 0 0 9 9 re f", "1 0 0 0 k 0 0 9 9 re f"]),
    );
    // Шаблон с номером в имени папки: `o1/x.pdf` можно создать, если папка есть.
    std::fs::create_dir_all(d.join("o1")).expect("папка");
    let r = pdfwrite(&d, &["-o", "{d}/o%d/x.pdf", "{d}/two.pdf"]);
    assert_eq!(r.code, 1);
    assert!(r.err.starts_with("Error: output.write: "), "{}", r.err);
    assert!(
        !d.join("o1").join("x.pdf").exists(),
        "файл первой страницы остался"
    );
}

/// Каждый ключ таблицы `pdfwrite` — в справке `-h` (Р12); каждое имя общей таблицы
/// и ключей `pdfwrite` растра — в таблице `pdfwrite`.
#[test]
fn table_complete() {
    use pdfe_engine_cli::gs::switches::{PDFWRITE_KEYS, ROWS};
    let help = pdfe_engine_cli::gs::help();
    for key in KEYS {
        for name in key.names {
            assert!(
                help.contains(&format!("d{name}"))
                    || help.contains(&format!("s{name}"))
                    || help.contains(&format!("-{name}")),
                "{name} нет в справке"
            );
        }
    }
    let named: BTreeSet<&str> = KEYS.iter().flat_map(|k| k.names.iter().copied()).collect();
    for row in ROWS {
        for name in row.names {
            assert!(named.contains(name), "{name}: нет строки pdfwrite");
        }
    }
    for name in PDFWRITE_KEYS {
        assert!(named.contains(name), "{name}: нет строки pdfwrite");
    }
    // Значения строк — словами, без отладочной печати Rust; `-sstdout` (ревью диффа П2,
    // п. 11).
    for debug in [
        "Bool(", "Name(", "Names(", "Int(", "Ints(", "Levels(", "Range(", "Whole]",
    ] {
        assert!(!help.contains(debug), "{debug} в справке");
    }
    assert!(
        help.contains("-sstdout (value: %stderr): base;") && !help.contains("-dstdout"),
        "{help}"
    );
    assert!(
        help.contains("-dAutoRotatePages (value: /None): no action;"),
        "{help}"
    );
}
