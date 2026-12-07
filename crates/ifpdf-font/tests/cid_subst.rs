//! Подстановка невстроенного CID-шрифта и CID без глифа (бриф S1-41, Р2, Р7): выбор глифа
//! по правилу gs из замера (`docs/tasks/S1-41/measurements.md`, «Шаг 3.2») — отношения
//! двух путей к одному глифу.

mod common;

use common::{cid_descendant, open, page_fonts, pdf_fonts, shared_program, stream};
use ifpdf_content::Substitute;
use ifpdf_font::{Fonts, Library, Limits, Pick, cidtable, cjk};
use ifpdf_freetype::Face;

/// Глиф юникода `u` в шрифте подстановки (cmap Unicode, выбор FreeType); нет — 0.
fn cjk_gid(u: u32) -> u32 {
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut face = Face::new(&lib, cjk::bytes().unwrap()).unwrap();
    face.char_index(u).unwrap()
}

/// Невстроенный Type0 (`/Encoding` — `encoding` как есть: имя или ссылка), потомок
/// CIDFontType`t` с ROS Adobe-`ordering`, `/ToUnicode` (объект 9) — если `tounicode`;
/// `extra` — прочие объекты (10…).
fn doc_of(
    encoding: &str,
    ordering: &str,
    t: u8,
    tounicode: Option<&str>,
    show: &str,
    extra: &[(u32, Vec<u8>)],
) -> Vec<u8> {
    let tu = tounicode.map_or(String::new(), |_| " /ToUnicode 9 0 R".into());
    let font = format!(
        "<</Type /Font /Subtype /Type0 /BaseFont /KozMinPr6N-Regular /Encoding {encoding} \
         /DescendantFonts [8 0 R]{tu}>>"
    );
    let mut objects = vec![
        (
            8,
            format!(
                "<</Type /Font /Subtype /CIDFontType{t} /BaseFont /KozMinPr6N-Regular \
                 /CIDSystemInfo <</Registry (Adobe) /Ordering ({ordering}) /Supplement 0>> \
                 /FontDescriptor 6 0 R /DW 1000>>"
            )
            .into_bytes(),
        ),
        (
            6,
            b"<</Type /FontDescriptor /FontName /KozMinPr6N-Regular /Flags 4 \
              /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 880 /Descent -120 \
              /CapHeight 700 /StemV 80>>"
                .to_vec(),
        ),
    ];
    if let Some(body) = tounicode {
        objects.push((9, stream("", body.as_bytes())));
    }
    objects.extend(extra.iter().cloned());
    pdf_fonts(&[font], show, &objects)
}

fn tounicode(pairs: &[(&str, &str)]) -> String {
    let body: String = pairs
        .iter()
        .map(|(c, u)| format!("<{c}> <{u}>\n"))
        .collect();
    format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n1 begincodespacerange\n\
         <0000> <FFFF>\nendcodespacerange\n{} beginbfchar\n{body}endbfchar\nendcmap\n",
        pairs.len()
    )
}

/// Шрифт и выбор глифа кода `raw` (двухбайтового) у невстроенного шрифта.
fn pick(bytes: &[u8], cid: u32, raw: u64) -> (Pick, bool) {
    let doc = open(bytes);
    let font = page_fonts(&doc).remove(0);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let blank = fonts.cid_code(&font, cid, raw, 2).unwrap();
    (fonts.pick_glyph(&font, cid).unwrap(), blank)
}

/// Невстроенный CID — программа PDFE CJK Sans (Р7): файл, вид подстановки.
#[test]
fn unembedded_cid_is_cjk() {
    let bytes = doc_of("/UniJIS-UCS2-H", "Japan1", 0, None, "<0041>", &[]);
    let doc = open(&bytes);
    let font = page_fonts(&doc).remove(0);
    assert_eq!(font.substitute, Some(Substitute::Cjk));
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let program = fonts.program(&font).unwrap();
    assert_eq!(program.substitute, Some(cjk::FILE));
    assert_eq!(program.how, Some(Substitute::Cjk));
    assert_eq!(Substitute::Cjk.file(), Some(cjk::FILE));
}

/// Без `/ToUnicode`: код Uni-CMap → CID → список CID → глиф того же юникода, что cmap
/// шрифта (два пути к одному глифу), у обоих типов потомка и у `Identity-H` с той же ROS.
#[test]
fn table_gives_glyph_of_unicode() {
    let cmap = ifpdf_content::cmap::load_predefined("UniJIS-UCS2-H")
        .unwrap()
        .unwrap();
    for u in [0x41u32, 0x3042, 0x65E5, 0x30A2] {
        let cid = cmap.mapped(&(u as u16).to_be_bytes()).unwrap();
        let want = cjk_gid(u);
        assert!(want > cjk::PAD, "U+{u:04X} в наборе");
        for t in [0, 2] {
            let bytes = doc_of(
                "/UniJIS-UCS2-H",
                "Japan1",
                t,
                None,
                &format!("<{u:04X}>"),
                &[],
            );
            let (p, blank) = pick(&bytes, cid, u64::from(u));
            assert_eq!(
                (p, blank),
                (
                    Pick {
                        gid: want,
                        draw: true
                    },
                    false
                ),
                "U+{u:04X} t{t}"
            );
            let bytes = doc_of(
                "/Identity-H",
                "Japan1",
                t,
                None,
                &format!("<{cid:04X}>"),
                &[],
            );
            assert_eq!(
                pick(&bytes, cid, u64::from(cid)).0.gid,
                want,
                "Identity-H U+{u:04X}"
            );
        }
    }
}

/// `/ToUnicode` идёт первым: код → юникод назначения → глиф, мимо таблицы; назначение
/// длиннее двух байт — пусто; кода нет в `/ToUnicode` — таблица.
#[test]
fn tounicode_first() {
    let tu = tounicode(&[("0041", "0042"), ("0043", "D83CDD00"), ("0044", "4E000041")]);
    let bytes = doc_of(
        "/UniJIS-UCS2-H",
        "Japan1",
        2,
        Some(&tu),
        "<004100430044>",
        &[],
    );
    let cmap = ifpdf_content::cmap::load_predefined("UniJIS-UCS2-H")
        .unwrap()
        .unwrap();
    let cid = |u: u16| cmap.mapped(&u.to_be_bytes()).unwrap();
    assert_eq!(pick(&bytes, cid(0x41), 0x41).0.gid, cjk_gid(0x42));
    assert_eq!(
        pick(&bytes, cid(0x43), 0x43),
        (
            Pick {
                gid: 0,
                draw: false
            },
            true
        )
    );
    assert_eq!(
        pick(&bytes, cid(0x44), 0x44),
        (
            Pick {
                gid: 0,
                draw: false
            },
            true
        )
    );
    let bytes = doc_of("/UniJIS-UCS2-H", "Japan1", 2, Some(&tu), "<0045>", &[]);
    assert_eq!(pick(&bytes, cid(0x45), 0x45).0.gid, cjk_gid(0x45));
}

/// Глиф CID держится по первому коду на странице: второй код того же CID с другим
/// `/ToUnicode` получает глиф первого (замер, «Шаг 3.2»), в другом рендере страницы —
/// свой.
#[test]
fn first_code_holds_cid() {
    let tu = tounicode(&[("0001", "0042"), ("0002", "0043")]);
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
        1 begincidrange\n<0001> <0002> 34\nendcidrange\nendcmap\n";
    let bytes = doc_of(
        "10 0 R",
        "Japan1",
        2,
        Some(&tu),
        "<00010002>",
        &[(10, stream("", cmap.as_bytes()))],
    );
    let doc = open(&bytes);
    let font = page_fonts(&doc).remove(0);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    fonts.cid_code(&font, 34, 1, 2).unwrap();
    fonts.cid_code(&font, 34, 2, 2).unwrap();
    assert_eq!(fonts.pick_glyph(&font, 34).unwrap().gid, cjk_gid(0x42));
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    fonts.cid_code(&font, 34, 2, 2).unwrap();
    assert_eq!(fonts.pick_glyph(&font, 34).unwrap().gid, cjk_gid(0x43));
}

/// Список CID без единого юникода шрифта — пусто (`.notdef` gs не рисует); списка нет
/// (Adobe-Identity, исключение «-») — GID = CID: в 1…PAD пусто, за ним — глиф шрифта.
#[test]
fn no_glyph_is_blank() {
    let lib = ifpdf_freetype::Library::new(&Limits::default().freetype).unwrap();
    let mut face = Face::new(&lib, cjk::bytes().unwrap()).unwrap();
    let lists = cidtable::lists(b"Japan1").unwrap();
    let missing = (1..=cjk::PAD)
        .find(|&cid| {
            lists
                .get(cid)
                .is_some_and(|l| l.iter().all(|&u| face.char_index(u).unwrap() == 0))
        })
        .unwrap();
    let bytes = doc_of(
        "/Identity-H",
        "Japan1",
        0,
        None,
        &format!("<{missing:04X}>"),
        &[],
    );
    assert_eq!(
        pick(&bytes, missing, u64::from(missing)),
        (
            Pick {
                gid: 0,
                draw: false
            },
            true
        )
    );
    // Исключение «Japan1 8719 -»: у основы список есть, у gs — нет (GID = CID, пусто).
    assert!(lists.get(8719).is_none());
    let bytes = doc_of("/Identity-H", "Japan1", 0, None, "<220F>", &[]);
    assert_eq!(
        pick(&bytes, 8719, 8719),
        (
            Pick {
                gid: 8719,
                draw: true
            },
            true
        )
    );
    let bytes = doc_of("/Identity-H", "Identity", 2, None, "<9C40>", &[]);
    let n = face.num_glyphs();
    assert_eq!(
        pick(&bytes, 40_000, 40_000),
        (
            Pick {
                gid: 40_000,
                draw: true
            },
            false
        )
    );
    let past = 65_000;
    assert!(past >= n);
    assert_eq!(
        pick(&bytes, past, past.into()),
        (
            Pick {
                gid: 0,
                draw: false
            },
            true
        )
    );
}

/// Откат А6 «таблица CID → Unicode снята» (GID = CID) на всех CID 0…[`cjk::PAD`] четырёх
/// ROS (`Identity-H`, без `/ToUnicode` — случаи «нет» сверки 3.2): с откатом каждый CID
/// рисуется пустым глифом подстановки, без отката глиф виден только у CID со списком —
/// откат проваливает ровно их (число — `measurements.md`, «Шаг 3.5», А6).
#[test]
fn rollback_no_table() {
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let rollback = Limits {
        no_cid_table: true,
        ..Limits::default()
    };
    for ordering in ["Japan1", "GB1", "CNS1", "Korea1"] {
        let lists = cidtable::lists(ordering.as_bytes()).unwrap();
        let bytes = doc_of("/Identity-H", ordering, 0, None, "<0000>", &[]);
        let doc = open(&bytes);
        let font = page_fonts(&doc).remove(0);
        let mut table = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        let mut gid_cid = Fonts::new(&doc, &lib, &rollback).unwrap();
        let mut failed = 0;
        for cid in 0..=cjk::PAD {
            assert!(
                gid_cid.cid_code(&font, cid, cid.into(), 2).unwrap(),
                "{ordering} CID {cid}: откат рисует не пусто"
            );
            assert_eq!(gid_cid.pick_glyph(&font, cid).unwrap().gid, cid);
            if !table.cid_code(&font, cid, cid.into(), 2).unwrap() {
                assert!(
                    lists.get(cid).is_some(),
                    "{ordering} CID {cid}: глиф без списка"
                );
                failed += 1;
            }
        }
        assert!(failed > 0, "{ordering}: откат ничего не провалил");
        eprintln!(
            "А6 «таблица снята», {ordering}: провалено {failed} CID из {}",
            cjk::PAD + 1
        );
    }
}

/// CID без глифа во встроенном CIDFontType2 с notdef-записью кода (Р2, §9.7.6.3, абз. 1):
/// глиф notdef-CID и запись «по стандарту» (gs — глиф 0; без notdef-записи — `rules.rs`,
/// `gid_past_num_glyphs`).
#[test]
fn cid_without_glyph_notdef() {
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
        1 begincidrange\n<7000> <7000> 28672\nendcidrange\n\
        1 beginnotdefrange\n<7000> <70FF> 36\nendnotdefrange\nendcmap\n";
    let font = "<</Type /Font /Subtype /Type0 /BaseFont /PdfeTestSans /Encoding 9 0 R \
        /DescendantFonts [8 0 R]>>"
        .to_string();
    let mut objects = vec![(9, stream("", cmap.as_bytes())), (8, cid_descendant(None))];
    objects.extend(shared_program());
    let bytes = pdf_fonts(&[font], "<7000>", &objects);
    let doc = open(&bytes);
    let font = page_fonts(&doc).remove(0);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    assert!(!fonts.cid_code(&font, 28672, 0x7000, 2).unwrap());
    // Без `/CIDToGIDMap` — тождественно (табл. 117): notdef-CID 36 — GID 36.
    assert_eq!(
        fonts.pick_glyph(&font, 28672).unwrap(),
        Pick {
            gid: 36,
            draw: true
        }
    );
    assert_eq!(fonts.by_standard().len(), 1);
}
