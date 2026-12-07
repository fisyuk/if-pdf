//! Встраивание шрифтов, посадка 2 — CID-шрифты (бриф S1-58, П2, «Проверки»): Type0 с
//! невстроенным потомком → CIDFontType2 + подмножество PDFE CJK Sans (Т13).

mod embed;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use embed::*;
use ifpdf_content::{Flow, Font, Glyph, Interpreter, Options, Paint, PaintKind, Sink};
use ifpdf_font::cidtable::Lists;
use ifpdf_font::embed::{Class, Limits, Reason, Report, Unavailable, run};
use ifpdf_font::{Fonts, Outline};

/// Файл: 1 — каталог, 2 — страницы, 3 — Type0 `/F1`, 4 — CIDFont, 5 — дескриптор, дальше
/// `extra` с номера 6, затем по странице — словарь и поток содержимого.
fn cid_pdf(type0: &str, child: &str, desc: &str, extra: &[String], pages: &[String]) -> Vec<u8> {
    cid_pdf_with(type0, child, desc, extra, pages, "/F1 3 0 R")
}

/// То же, ресурсы шрифтов страницы — `fonts`.
fn cid_pdf_with(
    type0: &str,
    child: &str,
    desc: &str,
    extra: &[String],
    pages: &[String],
    fonts: &str,
) -> Vec<u8> {
    let first = 6 + extra.len();
    let kids: String = (0..pages.len())
        .map(|i| format!("{} 0 R ", first + 2 * i))
        .collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()),
        type0.to_string(),
        child.to_string(),
        desc.to_string(),
    ];
    objects.extend(extra.iter().cloned());
    for (i, content) in pages.iter().enumerate() {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 720 280] /Contents {} 0 R \
             /Resources << /Font << {fonts} >> >> >>",
            first + 2 * i + 1
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        ));
    }
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

const DESC: &str = "<< /Type /FontDescriptor /FontName /TestMincho /Flags 4 \
                    /FontBBox [0 -120 1000 880] /ItalicAngle 0 /Ascent 880 /Descent -120 \
                    /CapHeight 700 /StemV 80 >>";

fn type0(encoding: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /Type0 /BaseFont /TestMincho /Encoding {encoding} \
         /DescendantFonts [4 0 R] >>"
    )
}

fn child(subtype: &str, w: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /{subtype} /BaseFont /TestMincho /CIDSystemInfo << \
         /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >> /FontDescriptor 5 0 R {w} >>"
    )
}

/// Показ кодов по два байта кеглями 6, 9, 24, 100.
fn show(codes: &[u32]) -> String {
    let hex: String = codes.iter().map(|c| format!("{c:04X}")).collect();
    lines(&format!("<{hex}> Tj"))
}

fn japan1() -> Arc<Lists> {
    ifpdf_font::cidtable::lists(b"Japan1").expect("Japan1")
}

/// Наименьший CID Japan1, в списке которого есть `u`.
fn cid_of(u: u32) -> u32 {
    let l = japan1();
    (0..0x1_0000u32)
        .find(|&c| l.get(c).is_some_and(|x| x.contains(&u)))
        .expect("CID")
}

/// Два CID Japan1 с одним юникодом: сперва — с одинаковыми списками, иначе — второй содержит
/// первый юникод первого (поиск через `contains`, как `cid_of`). Что глиф подстановки у них
/// один, тест проверяет рычагом «весь файл» (`whole_gids`).
fn twins() -> (u32, u32) {
    let l = japan1();
    let mut same: BTreeMap<Vec<u32>, u32> = BTreeMap::new();
    for c in 1..0x1_0000u32 {
        if let Some(x) = l.get(c).filter(|x| !x.is_empty()) {
            if let Some(&a) = same.get(x) {
                return (a, c);
            }
            same.insert(x.to_vec(), c);
        }
    }
    let mut first: BTreeMap<u32, u32> = BTreeMap::new();
    for c in 1..0x1_0000u32 {
        if let Some(&u) = l.get(c).and_then(|x| x.first()) {
            first.entry(u).or_insert(c);
        }
    }
    for c in 1..0x1_0000u32 {
        let Some(x) = l.get(c) else { continue };
        if let Some(&a) = x
            .iter()
            .skip(1)
            .find_map(|u| first.get(u))
            .filter(|&&a| a != c)
        {
            return (a.min(c), a.max(c));
        }
    }
    panic!("нет двойников")
}

/// Распакованный поток `key` словаря `num` выхода; `desc` — сперва перейти в `/FontDescriptor`.
fn stream_of(bytes: &[u8], num: u32, desc: bool, key: &[u8]) -> Vec<u8> {
    use std::io::Read as _;
    let doc = open(bytes);
    let value = |id: ifpdf_model::ObjId| doc.value(id).expect("объект").expect("есть");
    let mut d = value(ifpdf_model::ObjId::new(num, 0));
    if desc {
        let at = d
            .dict()
            .and_then(|d| d.get(b"FontDescriptor"))
            .and_then(|o| o.as_ref_id())
            .expect("FontDescriptor");
        d = value(at);
    }
    let at = d
        .dict()
        .and_then(|d| d.get(key))
        .and_then(|o| o.as_ref_id())
        .expect("ссылка на поток");
    let ifpdf_model::Body::Stream(s) = &doc.get(at).expect("поток").expect("есть").body
    else {
        panic!("не поток");
    };
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(&*s.data)
        .read_to_end(&mut out)
        .expect("FlateDecode");
    out
}

/// Глиф CID `cid` по `CIDToGIDMap` потомка `num` выхода.
fn gid_in(map: &[u8], cid: u32) -> u16 {
    let at = 2 * cid as usize;
    u16::from_be_bytes([map[at], map[at + 1]])
}

/// Глифы исходника CID `cids` — по `CIDToGIDMap` выхода с рычагом «весь файл».
fn whole_gids(input: &[u8], cids: &[u32]) -> Vec<u16> {
    let limits = ifpdf_font::embed::Limits {
        whole_cid: true,
        ..ifpdf_font::embed::Limits::default()
    };
    let output = embed_with(input, &all(Unavailable::Fail), &limits).0;
    let map = stream_of(&output, 4, false, b"CIDToGIDMap");
    cids.iter().map(|&c| gid_in(&map, c)).collect()
}

/// Показы страницы `page` (с 1): номер словаря шрифта, шрифт и глифы — по порядку показа.
fn shows(doc: &ifpdf_model::Document, page: usize) -> Vec<(u32, Arc<Font>, Vec<Glyph>)> {
    struct Shows(Vec<(u32, Arc<Font>, Vec<Glyph>)>);
    impl Sink for Shows {
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Text { font, glyphs } = &paint.kind {
                let num = font.value.id().map_or(0, |id| id.num);
                self.0.push((num, Arc::clone(font), glyphs.to_vec()));
            }
            Flow::Continue
        }
    }
    let interpreter = Interpreter::new(doc, Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(page).expect("страница").expect("есть");
    let mut sink = Shows(Vec::new());
    interpreter.run(&page, &mut sink).expect("проход");
    sink.0
}

/// (а), условия (ii) и (iii) класса «автохинтер подмножества без байт-кода» (постановление 2
/// координатора 2026-12-05), на каждом показанном CID: (ii) контур глифа выхода (встроенное
/// подмножество) точно равен контуру глифа входа (подстановка) — `Fonts::outline`, путь
/// `ifpdf-text-paths`, без хинтинга, глиф CID — по первому коду страницы (`Fonts::cid_code`, как
/// у рендера); (iii) ширина, с которой рендер выхода ставит следующий знак, равна `/W` (`/DW`)
/// входа, а `hmtx` глифа выхода — та же ширина в единицах программы, округлённая.
fn glyphs_same(name: &str, input: &[u8], output: &[u8], pages: usize) {
    let (din, dout) = (open(input), open(output));
    let limits = ifpdf_font::Limits::default();
    let lib = ifpdf_font::Library::new(&limits.freetype).expect("FreeType");
    let shape = |o: Option<Outline>| o.map(|o| (o.segments, o.points, o.bbox, o.matrix));
    let mut checked = 0usize;
    for page in 1..=pages {
        let (a, b) = (shows(&din, page), shows(&dout, page));
        assert_eq!(a.len(), b.len(), "{name}: показов на стр. {page}");
        let mut fin = Fonts::new(&din, &lib, &limits).expect("Fonts входа");
        let mut fout = Fonts::new(&dout, &lib, &limits).expect("Fonts выхода");
        for ((num, fi, gi), (num_out, fo, go)) in a.iter().zip(&b) {
            assert_eq!(num, num_out, "{name}: шрифт показа, стр. {page}");
            let type0 = fi.value.dict().and_then(|d| d.get(b"Subtype")).is_some_and(
                |s| matches!(s, ifpdf_model::Object::Name(n) if n.as_bytes() == b"Type0"),
            );
            if !type0 {
                continue;
            }
            let child = child_of(output, *num);
            let prog = program(output, child);
            let upem = upem_of(&prog) as f64;
            let map = stream_of(output, child, false, b"CIDToGIDMap");
            assert_eq!(gi.len(), go.len(), "{name}: глифов показа, стр. {page}");
            for (x, y) in gi.iter().zip(go) {
                let cid = x.code;
                assert_eq!(
                    (cid, x.raw, x.len),
                    (y.code, y.raw, y.len),
                    "{name}: коды показа"
                );
                fin.cid_code(fi, cid, x.raw, x.len).expect("cid_code входа");
                fout.cid_code(fo, cid, y.raw, y.len)
                    .expect("cid_code выхода");
                let oi = shape(fin.outline(fi, cid).expect("контур входа"));
                let oo = shape(fout.outline(fo, cid).expect("контур выхода"));
                assert!(oi == oo, "{name}: (а)(ii) контур CID {cid}, стр. {page}");
                let w = fi.width(cid);
                assert_eq!(
                    fo.width(cid),
                    w,
                    "{name}: (а)(iii) ширина рендера CID {cid}"
                );
                let gid = gid_in(&map, cid);
                if gid != 0 {
                    let w = w.expect("ширина CID по /W или /DW");
                    assert_eq!(
                        advance_of(&prog, usize::from(gid)) as f64,
                        (w * upem).round(),
                        "{name}: (а)(iii) hmtx CID {cid} (GID {gid}), U = {upem}, /W {}",
                        w * 1000.0
                    );
                }
                checked += 1;
            }
        }
    }
    assert!(checked > 0, "{name}: (а)(ii) нет показанных CID");
}

/// (а) по страницам (последней — чтобы откаты (д) и (е) видели свою проверку). `children` —
/// номера словарей входа, чей потомок в выходе несёт программу (CIDFont или Type0).
fn engine_a(name: &str, input: &[u8], output: &[u8], pages: usize, children: &[u32]) {
    // (а) по страницам: 0 разных, кроме временного класса «автохинтер подмножества без
    // байт-кода» (бриф, «Принцип», постановления координатора 2026-12-05, 1-е и 2-е):
    // программа выхода — TrueType без байт-кода, которую `ifpdf-font` грузит путём CID TrueType
    // (CIDFontType2 + `FontFile2`) без `NO_AUTOHINT`. Порога в пикселях нет; условия класса:
    // (i) контроль причины — тот же вход со всем файлом подстановки в выходе
    // (`Limits::whole_cid`) даёт 0 разных (без контроля класса нет); (ii) контуры и (iii)
    // ширины — `glyphs_same`, на каждом входе. Разные и дальние — числами в stderr. Временный:
    // снимается, когда `ifpdf-font` станет грузить CID TrueType так же, как простой TrueType.
    glyphs_same(name, input, output, pages);
    let free = children
        .iter()
        .all(|&c| bytecode_free(&program(output, child_of(output, c))));
    let mut whole: Option<Vec<u8>> = None;
    for page in 1..=pages {
        let mut control = false;
        for (dpi, n, far, ink) in engine_diff_page(input, output, page) {
            if n == 0 {
                continue;
            }
            eprintln!(
                "{name}: (а) класс «автохинтер подмножества без байт-кода», стр. {page}, \
                 {dpi} dpi: разных {n}, дальних {far}, краски {ink}"
            );
            assert!(
                free,
                "{name}: (а) стр. {page}, {dpi} dpi: {n} разных; программа с байт-кодом — \
                 класс не действует"
            );
            control = true;
        }
        if control {
            let limits = ifpdf_font::embed::Limits {
                whole_cid: true,
                ..ifpdf_font::embed::Limits::default()
            };
            let whole =
                whole.get_or_insert_with(|| embed_with(input, &all(Unavailable::Fail), &limits).0);
            for (dpi, n, _, _) in engine_diff_page(input, whole, page) {
                assert_eq!(
                    n, 0,
                    "{name}: (а)(i) контроль «весь файл», страница {page}, {dpi} dpi"
                );
            }
        }
    }
}

/// Номер CIDFont выхода: сам `num`, если это потомок, иначе первый `/DescendantFonts` Type0.
fn child_of(bytes: &[u8], num: u32) -> u32 {
    let doc = open(bytes);
    let v = doc
        .value(ifpdf_model::ObjId::new(num, 0))
        .expect("объект")
        .expect("есть");
    let d = v.dict().expect("словарь");
    match d.get(b"DescendantFonts") {
        Some(ifpdf_model::Object::Array(kids)) => {
            kids[0].as_ref_id().expect("ссылка на потомка").num
        }
        _ => num,
    }
}

/// Проверки (а)–(е) CID-случая (Т13): выход и отчёт.
fn check(name: &str, input: &[u8], pages: usize, used: &[u32], empty: &[u32]) -> (Vec<u8>, Report) {
    let (output, report) = embed(input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1, "{name}: {report:?}");
    assert_eq!(report.embedded[0].class, Class::Cjk, "{name}");
    let mut got: Vec<u32> = report
        .empty_cids
        .iter()
        .flat_map(|(_, c)| c.clone())
        .collect();
    got.sort_unstable();
    assert_eq!(got, empty, "{name}: Report.empty_cids");
    // (г) через info движка.
    let info = ifpdf_info::info(&open(&output), &ifpdf_info::Limits::default()).expect("info");
    let font = info
        .data
        .fonts
        .iter()
        .find(|f| f.object.as_deref() == Some("3 0"))
        .expect("Type0 в info");
    assert!(font.embedded && font.subset, "{name}: (г) info {font:?}");
    if !external_ready(name) {
        engine_a(name, input, &output, pages, &[4]);
        return (output, report);
    }
    // (б) у CID — отчётом (постановление координатора 2026-12-05, п. 4): gs 10.08.0 рисует вход
    // своей подстановкой CIDFont, `-sCIDFSUBSTPATH`/`-sCIDFSUBSTFONT` на PDF-входе не действуют
    // (`measurements.md`, «Посадка 2, (б) на CID»); выход gs открывает и рисует.
    for page in 1..=pages {
        for (dpi, n, far, ink) in gs_diff_cid(name, input, &output, page) {
            eprintln!(
                "{name}: (б) отчётом, стр. {page}, {dpi} dpi: разных {n}, дальних {far}, краски {ink}"
            );
        }
    }
    // (в)
    assert_eq!(
        pdftotext(name, "out", &output),
        pdftotext(name, "in", input),
        "{name}: (в)"
    );
    // (г) через pdffonts.
    let base = base_font(&output, 3);
    let rows = pdffonts(name, &output);
    let row = rows.iter().find(|r| r.0 == base).expect("(г) pdffonts");
    assert_eq!(
        (row.1.as_str(), row.2.as_str(), row.3.as_str()),
        ("CID TrueType", "yes", "yes"),
        "{name}: (г) {row:?}"
    );
    // (д)
    let dir = temp_dir(&format!("{name}-src"));
    let ttf = dir.join(ifpdf_font::cjk::FILE);
    std::fs::write(&ttf, &*ifpdf_font::cjk::bytes().expect("CJK")).expect("ttf");
    let list = |v: &[u32]| v.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let mut args = vec![format!("--cid=3:{}", ttf.display())];
    if !used.is_empty() {
        args.push(format!("--cids=3:{}", list(used)));
    }
    args.push(format!("--cidempty=3:{}", list(empty)));
    let (ok, text) = check_py(name, &output, &args);
    assert!(ok, "{name}: (д)\n{text}");
    // (е)
    if let Some(xml) = verapdf(name, &output) {
        let failed = vera_font_failures(&xml, &base);
        assert!(failed.is_empty(), "{name}: (е) {failed:?}");
    }
    engine_a(name, input, &output, pages, &[4]);
    (output, report)
}

#[test]
fn identity_h_two_pages() {
    let one = [cid_of(0x4E00), cid_of(0x4E8C), cid_of(0x65E5)];
    let two = [cid_of(0x672C), cid_of(0x8A9E), cid_of(0x5C71)];
    let input = cid_pdf(
        &type0("/Identity-H"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[],
        &[show(&one), show(&two)],
    );
    let mut used: Vec<u32> = one.iter().chain(&two).copied().collect();
    used.sort_unstable();
    let (output, _) = check("cid_identity_h", &input, 2, &used, &[]);
    // Невмешательство: правлены только Type0, потомок и дескриптор (на месте, Т7, Т13).
    untouched(&input, &output, &[3, 4, 5]);
    // Повторный `run` на выходе ничего не меняет.
    let (again, report) = embed(&output, &all(Unavailable::Fail));
    assert!(report.embedded.is_empty(), "{report:?}");
    assert_eq!(again, save(&open(&output)));
}

#[test]
fn predefined_cmap_unijis() {
    let input = cid_pdf(
        &type0("/UniJIS-UCS2-H"),
        // `Supplement` потомка ≤ `Supplement` CMap (4) — иначе вход нарушает 19005-2 §6.2.11.3.1.
        &child("CIDFontType0", "/DW 1000").replace("/Supplement 6", "/Supplement 4"),
        DESC,
        &[],
        &[show(&[0x4E00, 0x4E8C, 0x65E5, 0x672C])],
    );
    check("cid_unijis", &input, 1, &[], &[]);
}

#[test]
fn widths_conflict_dw_and_empty() {
    let (a, b) = twins();
    let plain = cid_of(0x5C71);
    // CID без списка (GID = CID — пустой глиф 1…PAD подстановки).
    let none = (23_100..30_000u32)
        .find(|c| japan1().get(*c).is_none())
        .expect("CID без списка");
    let w = format!("/DW 800 /W [{a} [1000] {b} [500]]");
    let input = cid_pdf(
        &type0("/Identity-H"),
        &child("CIDFontType2", &w),
        DESC,
        &[],
        &[show(&[a, b, plain, none])],
    );
    // Условие случая: у двойников один глиф подстановки — ширины `/W` 1000 и 500 в конфликте.
    let gids = whole_gids(&input, &[a, b]);
    assert!(
        gids[0] == gids[1] && gids[0] != 0,
        "двойники {a}, {b}: {gids:?}"
    );
    let mut used = vec![a, b, plain, none];
    used.sort_unstable();
    check("cid_widths", &input, 1, &used, &[none]);
}

#[test]
fn vertical_identity_v() {
    let cids = [cid_of(0x4E00), cid_of(0x65E5)];
    let input = cid_pdf(
        &type0("/Identity-V"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[],
        &[show(&cids)],
    );
    check("cid_vertical", &input, 1, &cids, &[]);
}

#[test]
fn cidset_rewritten() {
    let cids = [cid_of(0x4E00), cid_of(0x4E8C)];
    let desc = DESC.replace(">>", "/CIDSet 6 0 R >>");
    let input = cid_pdf(
        &type0("/Identity-H"),
        &child("CIDFontType2", "/DW 1000"),
        &desc,
        &["<< /Length 2 >>\nstream\n\u{0}\nendstream".to_string()],
        &[show(&cids)],
    );
    let mut used = cids.to_vec();
    used.sort_unstable();
    let (output, _) = check("cid_cidset", &input, 1, &used, &[]);
    // `CIDSet` — все CID, которые покрывает `CIDToGIDMap` (ISO 19005-2 §6.2.11.4.2;
    // постановление координатора 2026-12-05, п. 2): биты 0…N, остаток последнего байта — 0.
    let n = stream_of(&output, 4, false, b"CIDToGIDMap").len() / 2;
    let set = stream_of(&output, 4, true, b"CIDSet");
    assert_eq!(set.len(), n.div_ceil(8), "длина CIDSet");
    for cid in 0..8 * set.len() {
        let bit = set[cid / 8] & (0x80 >> (cid % 8)) != 0;
        assert_eq!(bit, cid < n, "бит CID {cid} из {n}");
    }
}

/// Встроенная CMap: код 0x0001 → CID `big`, 0x0002 → CID `cid`.
fn big_cid(big: u32, cid: u32) -> Vec<u8> {
    let body = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Big def \
         1 begincodespacerange <0000> <FFFF> endcodespacerange \
         2 begincidchar <0001> {big} <0002> {cid} endcidchar \
         endcmap CMapName currentdict /CMap defineresource pop end end"
    );
    let cmap = format!(
        "<< /Type /CMap /CMapName /Big /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) \
         /Supplement 6 >> /Length {} >>\nstream\n{body}\nendstream",
        body.len() + 1
    );
    cid_pdf(
        &type0("6 0 R"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[cmap],
        &[lines("<00010002> Tj")],
    )
}

/// Предел CID (постановление координатора 2026-12-05, п. 3): CID выше 65 535 — шрифт не
/// встраивается, причина в отчёте, без паники и без выделения `CIDToGIDMap` по CID; размер
/// `CIDToGIDMap` и `CIDSet` — в счёт `Limits::bytes`.
#[test]
fn cid_limit() {
    let cid = cid_of(0x4E00);
    for big in [u32::MAX, 0x1_0000] {
        let input = big_cid(big, cid);
        let (output, report) = embed(&input, &all(Unavailable::Keep));
        assert!(report.embedded.is_empty(), "CID {big}: {report:?}");
        assert!(
            matches!(&report.kept[..], [k] if matches!(&k.reason, Reason::Subset(w) if w.contains(&big.to_string()))),
            "CID {big}: {report:?}"
        );
        assert_eq!(output, save(&open(&input)), "CID {big}: документ прежний");
        let mut doc = open(&input);
        assert!(run(&mut doc, &all(Unavailable::Fail), &Limits::default()).is_err());
        assert_eq!(
            save(&doc),
            save(&open(&input)),
            "CID {big}: документ прежний"
        );
    }
    // На пределе — встраивается; предел байт: программа + `CIDToGIDMap` (2 байта на CID 0…N)
    // + `CIDSet` (бит на CID 0…N).
    let input = big_cid(0xFFFF, cid);
    let (_, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1, "{report:?}");
    let need = report.embedded[0].bytes as u64 + 2 * 0x1_0000 + 0x1_0000 / 8;
    for (bytes, ok) in [(need - 1, false), (need, true)] {
        let limits = Limits {
            bytes,
            ..Limits::default()
        };
        let mut doc = open(&input);
        let got = run(&mut doc, &all(Unavailable::Fail), &limits);
        assert_eq!(got.is_ok(), ok, "предел {bytes}: {got:?}");
        if !ok {
            assert_eq!(got.unwrap_err().code, ifpdf_font::embed::LIMIT);
        }
    }
}

/// Встроенная CMap: коды 0x0041 и 0x0042 — один CID 100; `ToUnicode` — разные знаки.
fn hinted(pages: &[String]) -> Vec<u8> {
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
                /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 0 >> def\n\
                /CMapName /Test-H def /CMapType 1 def\n\
                1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
                2 begincidchar <0041> 100 <0042> 100 endcidchar\n\
                endcmap CMapName currentdict /CMap defineresource pop end end";
    let tu = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
              /CMapName /T def /CMapType 2 def\n\
              1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
              2 beginbfchar <0041> <4E00> <0042> <4E8C> endbfchar\n\
              endcmap CMapName currentdict /CMap defineresource pop end end";
    let type0 = "<< /Type /Font /Subtype /Type0 /BaseFont /TestMincho /Encoding 6 0 R \
                 /ToUnicode 7 0 R /DescendantFonts [4 0 R] >>";
    let stream = |s: &str| format!("<< /Length {} >>\nstream\n{s}\nendstream", s.len() + 1);
    cid_pdf(
        type0,
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[stream(cmap), stream(tu)],
        pages,
    )
}

#[test]
fn glyph_by_first_code_per_page() {
    // Одна страница: рендер держит глиф CID 100 по первому коду — встраивается.
    let input = hinted(&[show(&[0x41, 0x42])]);
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1, "{report:?}");
    for (dpi, n, _, _) in engine_diff_page(&input, &output, 1) {
        assert_eq!(n, 0, "(а) {dpi} dpi");
    }
    // Две страницы с разными первыми кодами: глиф CID 100 — не функция CID → `cmap`.
    let input = hinted(&[show(&[0x41]), show(&[0x42])]);
    let (_, report) = embed(&input, &all(Unavailable::Keep));
    assert!(report.embedded.is_empty(), "{report:?}");
    assert_eq!(report.kept.len(), 1, "{report:?}");
    assert_eq!(report.kept[0].reason, Reason::Cmap);
}

/// Общий потомок двух Type0 с разными наборами глифов — у каждого копия (Т7, Т13): потомок и
/// дескриптор входа нетронуты, программ две.
#[test]
fn shared_child_copies() {
    let (a, b) = (cid_of(0x4E00), cid_of(0x65E5));
    let second = "<< /Type /Font /Subtype /Type0 /BaseFont /TestMincho /Encoding /Identity-H \
                  /DescendantFonts [4 0 R] >>"
        .to_string();
    let content =
        format!("BT /F1 24 Tf 20 200 Td <{a:04X}> Tj ET BT /F2 24 Tf 20 100 Td <{b:04X}> Tj ET");
    let input = cid_pdf_with(
        &type0("/Identity-H"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[second],
        &[content],
        "/F1 3 0 R /F2 6 0 R",
    );
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 2, "{report:?}");
    assert_eq!(report.programs, 2, "{report:?}");
    untouched(&input, &output, &[3, 6]);
    let (c3, c6) = (child_of(&output, 3), child_of(&output, 6));
    assert!(c3 != 4 && c6 != 4 && c3 != c6, "копии потомка: {c3}, {c6}");
    engine_a("cid_shared", &input, &output, 1, &[3, 6]);
}

#[test]
fn determinism_two_processes_cid() {
    let input = || {
        let (a, b) = twins();
        cid_pdf(
            &type0("/Identity-H"),
            &child(
                "CIDFontType2",
                &format!("/DW 800 /W [{a} [1000] {b} [500]]"),
            ),
            DESC,
            &[],
            &[show(&[a, b, cid_of(0x4E00)]), show(&[cid_of(0x672C)])],
        )
    };
    if let Some(path) = std::env::var_os("S158_DETERMINISM_CID_OUT") {
        let (output, _) = embed(&input(), &all(Unavailable::Fail));
        std::fs::write(path, output).expect("запись");
        return;
    }
    let dir = temp_dir("determinism-cid");
    let mut outs = Vec::new();
    for k in 0..2 {
        let path = dir.join(format!("out{k}.pdf"));
        let status = std::process::Command::new(std::env::current_exe().expect("тест"))
            .args(["--exact", "determinism_two_processes_cid", "--nocapture"])
            .env("S158_DETERMINISM_CID_OUT", &path)
            .status()
            .expect("процесс");
        assert!(status.success());
        outs.push(std::fs::read(&path).expect("выход"));
    }
    assert_eq!(outs[0], outs[1]);
    let (_, report) = embed(&input(), &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1, "{report:?}");
}

/// Битый CID-вход: ошибка или «оставить», не паника; при ошибке документ прежний.
#[test]
fn bombs_cid() {
    let cid = cid_of(0x4E00);
    let ok_child = child("CIDFontType2", "/DW 1000");
    let cases: Vec<(String, String, String)> = vec![
        // Type0 без потомков и с потомком не того типа.
        (
            "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H >>".into(),
            ok_child.clone(),
            show(&[cid]),
        ),
        (
            "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H \
             /DescendantFonts [5 0 R] >>"
                .into(),
            ok_child.clone(),
            show(&[cid]),
        ),
        (
            "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H \
             /DescendantFonts 4 0 R >>"
                .into(),
            ok_child.clone(),
            show(&[cid]),
        ),
        // `/W` с диапазоном до 2^32 − 1 и вложенным мусором.
        (
            type0("/Identity-H"),
            child("CIDFontType2", "/W [0 4294967295 500 1 [/A (b) -7]]"),
            show(&[cid]),
        ),
        // Неизвестная CMap, неизвестный `Ordering`, нечётная длина строки.
        (type0("/NoSuch-H"), ok_child.clone(), show(&[cid])),
        (
            type0("/Identity-H"),
            ok_child.replace("(Japan1)", "(Nope)"),
            show(&[cid]),
        ),
        (type0("/Identity-H"), ok_child.clone(), lines("<4E0000> Tj")),
        // `CIDToGIDMap` входа — имя не `Identity` и битый поток вместо дескриптора.
        (
            type0("/Identity-H"),
            child("CIDFontType2", "/CIDToGIDMap /Foo"),
            show(&[cid]),
        ),
    ];
    for (i, (t0, ch, content)) in cases.iter().enumerate() {
        let input = cid_pdf(t0, ch, DESC, &[], std::slice::from_ref(content));
        for order in [all(Unavailable::Keep), all(Unavailable::Fail)] {
            let mut doc = open(&input);
            if run(&mut doc, &order, &Limits::default()).is_err() {
                assert_eq!(
                    save(&doc),
                    save(&open(&input)),
                    "случай {i}: документ прежний"
                );
            }
        }
    }
}

/// Номера объектов файла, недостижимых от трейлера.
fn unreachable(bytes: &[u8]) -> Vec<u32> {
    use ifpdf_model::Object;
    fn refs(o: &Object, out: &mut Vec<ifpdf_model::ObjId>) {
        match o {
            Object::Ref(id) => out.push(*id),
            Object::Array(a) => a.iter().for_each(|o| refs(o, out)),
            Object::Dict(d) => d.iter().for_each(|(_, v)| refs(v, out)),
            _ => {}
        }
    }
    let doc = open(bytes);
    let mut stack = Vec::new();
    refs(&Object::Dict(doc.store().trailer().clone()), &mut stack);
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id.num) {
            continue;
        }
        let Some(p) = doc.get(id).expect("объект") else {
            continue;
        };
        match &p.body {
            ifpdf_model::Body::Object(o) => refs(o, &mut stack),
            ifpdf_model::Body::Stream(s) => refs(&Object::Dict(s.dict.clone()), &mut stack),
        }
    }
    objects(bytes)
        .into_iter()
        .map(|(n, _)| n)
        .filter(|n| !seen.contains(n))
        .collect()
}

/// Ревью диффа П2, Д1: одни знаки через `UniGB-UCS2-H` и `GBK-EUC-H` (1 и 2 байта) — у первого
/// `ToUnicode` с двухбайтовыми пространствами, у второго `ToUnicode` нет (§9.10.3).
#[test]
fn tounicode_only_full_two_byte_cmap() {
    let gb1 = |encoding: &str, content: String| {
        cid_pdf(
            &type0(encoding),
            &child("CIDFontType0", "/DW 1000")
                .replace("(Japan1) /Supplement 6", "(GB1) /Supplement 2"),
            DESC,
            &[],
            &[content],
        )
    };
    let ucs2_in = gb1("/UniGB-UCS2-H", show(&[0x4E00, 0x4E8C]));
    let gbk_in = gb1("/GBK-EUC-H", lines("<D2BBB6FE> Tj"));
    let (ucs2, r1) = embed(&ucs2_in, &all(Unavailable::Fail));
    let (gbk, r2) = embed(&gbk_in, &all(Unavailable::Fail));
    assert_eq!(
        (r1.embedded.len(), r2.embedded.len()),
        (1, 1),
        "{r1:?} {r2:?}"
    );
    let cmap = String::from_utf8(stream_of(&ucs2, 3, false, b"ToUnicode")).expect("текст");
    let spaces = cmap
        .split("begincodespacerange\n")
        .nth(1)
        .and_then(|r| r.split("endcodespacerange").next())
        .expect("пространства кодов");
    assert!(
        !spaces.is_empty() && spaces.lines().all(|l| l.len() == "<0000> <FFFF>".len()),
        "{cmap}"
    );
    let doc = open(&gbk);
    let font = doc
        .value(ifpdf_model::ObjId::new(3, 0))
        .expect("объект")
        .expect("есть");
    assert!(
        !font.dict().expect("словарь").contains_key(b"ToUnicode"),
        "GBK-EUC-H: ToUnicode с одним <0000> <FFFF> не согласован с кодировкой"
    );
    engine_a("cid_gbk", &gbk_in, &gbk, 1, &[3]);
}

/// Ревью диффа П2, Д2: общий потомок двух Type0 с одинаковыми глифами — правится на месте один
/// раз; новых объектов без ссылок нет.
#[test]
fn shared_child_same_glyphs() {
    let a = cid_of(0x4E00);
    let content =
        format!("BT /F1 24 Tf 20 200 Td <{a:04X}> Tj ET BT /F2 24 Tf 20 100 Td <{a:04X}> Tj ET");
    let input = cid_pdf_with(
        &type0("/Identity-H"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &[type0("/Identity-H")],
        &[content],
        "/F1 3 0 R /F2 6 0 R",
    );
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 2, "{report:?}");
    assert_eq!(report.programs, 1, "{report:?}");
    assert_eq!((child_of(&output, 3), child_of(&output, 6)), (4, 4));
    untouched(&input, &output, &[3, 4, 5, 6]);
    assert_eq!(unreachable(&output), Vec::<u32>::new());
    assert_eq!(report.unreachable, 0, "{report:?}");
    engine_a("cid_shared_same", &input, &output, 1, &[3, 6]);
}

/// Ревью диффа П2, Д4: `DescendantFonts` косвенным массивом — недостижимых в отчёте столько
/// же, сколько даёт обход от трейлера.
#[test]
fn indirect_descendants_unreachable() {
    let input = cid_pdf(
        &type0("/Identity-H").replace("[4 0 R]", "6 0 R"),
        &child("CIDFontType2", "/DW 1000"),
        DESC,
        &["[4 0 R]".to_string()],
        &[show(&[cid_of(0x4E00)])],
    );
    assert_eq!(unreachable(&input), Vec::<u32>::new());
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1, "{report:?}");
    let lost = unreachable(&output);
    assert!(!lost.is_empty());
    assert_eq!(report.unreachable, lost.len(), "{lost:?}");
}
