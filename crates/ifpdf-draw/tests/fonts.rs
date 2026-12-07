//! Шрифты и текст (бриф S1-27, Р16–Р20; A7): встраивание подмножества, своя пересборка
//! sfnt, права `fsType`, составные глифы, рост набора, `Whole`, `ToUnicode`, откаты
//! фиксации, отказы и пределы.
mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::sfnt::{self, fixture};
use common::{data, draw, live, new_doc, page, reopen};
use ifpdf_content::{Interpreter, Options as ContentOptions};
use ifpdf_cos::{Dict, ObjId, Object};
use ifpdf_draw::{
    Affine, Draw, DrawLimits, Embedding, ErrorKind, FontId, FormSpec, Paint, Rect, Render,
    SubsetFault, Text,
};
use ifpdf_model::{Document, SaveOptions};

fn text<'a>(font: FontId, chars: &'a str) -> Text<'a> {
    Text {
        font,
        size: 12.0,
        origin: (10.0, 40.0),
        matrix: Affine::IDENTITY,
        chars,
        char_spacing: 0.0,
        render: Render::Fill,
        fill: Some(Paint::Gray(0.0)),
        stroke: None,
    }
}

/// Страница с одной строкой текста.
fn put(
    draw: &mut Draw,
    doc: &mut Document,
    font: FontId,
    chars: &str,
) -> Result<ifpdf_draw::Committed<ObjId>, ifpdf_draw::Error> {
    let mut canvas = draw.canvas();
    canvas.text(&text(font, chars))?;
    let drawing = canvas.finish();
    draw.page(doc, &page(), drawing)
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default()).unwrap().bytes.to_vec()
}

fn name_of(dict: &Dict, key: &[u8]) -> String {
    String::from_utf8(dict.get(key).unwrap().as_name().unwrap().to_vec()).unwrap()
}

/// Объекты одного шрифта по ссылкам от Type 0.
#[derive(Debug)]
struct FontSet {
    type0: (ObjId, Dict),
    cid: (ObjId, Dict),
    descriptor: (ObjId, Dict),
    file: ObjId,
    to_unicode: ObjId,
}

fn font_sets(doc: &Document) -> Vec<FontSet> {
    live(doc)
        .into_iter()
        .filter(|(_, o)| common::has_name(o, b"Subtype", b"Type0"))
        .map(|(id, o)| {
            let type0 = o.as_dict().unwrap().clone();
            let cid_id = match type0.get(b"DescendantFonts").unwrap() {
                Object::Array(items) => items[0].as_ref_id().unwrap(),
                other => panic!("{other:?}"),
            };
            let cid = common::dict(doc, cid_id);
            let descriptor_id = common::reference(&cid, b"FontDescriptor");
            let descriptor = common::dict(doc, descriptor_id);
            let file = descriptor
                .get(b"FontFile2")
                .or_else(|| descriptor.get(b"FontFile3"))
                .and_then(Object::as_ref_id)
                .unwrap();
            let to_unicode = common::reference(&type0, b"ToUnicode");
            FontSet {
                type0: (id, type0),
                cid: (cid_id, cid),
                descriptor: (descriptor_id, descriptor),
                file,
                to_unicode,
            }
        })
        .collect()
}

fn font_objects(doc: &Document) -> usize {
    common::count(doc, |o| {
        common::has_name(o, b"Type", b"Font") || common::has_name(o, b"Type", b"FontDescriptor")
    })
}

/// Отображение `ToUnicode` разбором своего CMap: CID → строка.
fn to_unicode(bytes: &[u8]) -> BTreeMap<u16, String> {
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    let mut out = BTreeMap::new();
    let mut inside = false;
    for line in text.lines() {
        if line.ends_with("beginbfchar") || line == "endbfchar" {
            inside = line != "endbfchar";
            continue;
        }
        if !inside {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if let [cid, uni] = parts.as_slice() {
            let cid = u16::from_str_radix(&cid[1..5], 16).unwrap();
            let units: Vec<u16> = uni.as_bytes()[1..uni.len() - 1]
                .chunks(4)
                .map(|c| u16::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
                .collect();
            out.insert(cid, String::from_utf16(&units).unwrap());
        }
    }
    out
}

/// `/W` → CID → ширина.
fn widths(cid: &Dict) -> BTreeMap<u16, f64> {
    let Object::Array(items) = cid.get(b"W").unwrap() else {
        panic!("/W не массив");
    };
    let mut out = BTreeMap::new();
    for pair in items.chunks(2) {
        let start = pair[0].as_int().unwrap() as u16;
        for (i, w) in common::numbers(&pair[1]).into_iter().enumerate() {
            out.insert(start + i as u16, w);
        }
    }
    out
}

/// Коды `Tj` содержимого страницы `number` по порядку.
fn codes(doc: &Document, number: usize) -> Vec<u16> {
    let page = doc.page(number).unwrap().unwrap();
    let id = common::reference(page.dict(), b"Contents");
    let content = String::from_utf8(data(doc, id)).unwrap();
    let mut out = Vec::new();
    let mut rest = content.as_str();
    while let Some(start) = rest.find('<') {
        let end = rest[start..].find('>').unwrap() + start;
        let hex: String = rest[start + 1..end]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        for chunk in hex.as_bytes().chunks(4) {
            out.push(u16::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap());
        }
        rest = &rest[end + 1..];
    }
    out
}

/// Встраивание строки: запись → открытие без предупреждений, интерпретатор без
/// замечаний, `BaseFont`, `ToUnicode` и `/W` против `measure`. Итог — документ.
fn embed(font: Arc<[u8]>, chars: &str, cff: bool) -> Document {
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(font, 0).unwrap();
    assert_eq!(info.embedding, Embedding::Subset);
    let committed = put(&mut draw, &mut doc, info.id, chars).unwrap();
    assert!(committed.warnings.is_empty(), "{:?}", committed.warnings);
    let (_, back) = reopen(&doc);
    let interpreter = Interpreter::new(&back, ContentOptions::default()).unwrap();
    assert!(
        interpreter.warnings.is_empty(),
        "{:?}",
        interpreter.warnings
    );
    let sets = font_sets(&back);
    assert_eq!(sets.len(), 1);
    let set = &sets[0];
    let base = name_of(&set.type0.1, b"BaseFont");
    assert!(
        base.len() > 7 && base[..6].bytes().all(|b| b.is_ascii_uppercase()) && &base[6..7] == "+",
        "{base}"
    );
    assert_eq!(base.ends_with("-Identity-H"), cff, "{base}");
    let cid_base = name_of(&set.cid.1, b"BaseFont");
    assert_eq!(
        cid_base,
        name_of(&set.descriptor.1, b"FontName"),
        "FontName = BaseFont CIDFont"
    );
    assert_eq!(
        name_of(&set.cid.1, b"Subtype"),
        if cff { "CIDFontType0" } else { "CIDFontType2" }
    );
    // `ToUnicode` обратно — та же строка по кодам содержимого.
    let map = to_unicode(&data(&back, set.to_unicode));
    let shown: String = codes(&back, 1).iter().map(|c| map[c].as_str()).collect();
    assert_eq!(shown, chars);
    // `/W` × size/1000 по кодам = `measure`.
    let w = widths(&set.cid.1);
    let total: f64 = codes(&back, 1).iter().map(|c| w[c] * 12.0 / 1000.0).sum();
    let measured = draw.measure(info.id, 12.0, chars, 0.0).unwrap();
    assert!((total - measured).abs() < 1e-9, "{total} {measured}");
    back
}

#[test]
fn truetype_subset_reads_back() {
    embed(fixture("pdfetest-sans.ttf"), "Hello Привет € 123", false);
    embed(
        fixture("liberation/LiberationSans-Regular.ttf"),
        "Лист печати и реза № 1 — €",
        false,
    );
}

#[test]
fn cff_subset_reads_back() {
    embed(fixture("otf-cff.otf"), "Hello € 123", true);
    embed(fixture("otf-cid.otf"), "Hello 123", true);
}

#[test]
fn cff_subset_ros_is_adobe_identity() {
    // ROS верхнего словаря встроенной CFF — разбор `ifpdf-font` (свой разборщик CFF).
    let doc = embed(fixture("otf-cff.otf"), "Hello", true);
    let set = &font_sets(&doc)[0];
    let cff = data(&doc, set.file);
    let file = common::dict(&doc, set.file);
    assert_eq!(name_of(&file, b"Subtype"), "CIDFontType0C");
    let ros = ros(&cff);
    assert_eq!(ros, Some((b"Adobe".to_vec(), b"Identity".to_vec(), 0)));
}

/// ROS CFF разбором INDEX и верхнего DICT (CFF spec, Adobe TN #5176 §8, §9, оператор
/// 12 30).
fn ros(cff: &[u8]) -> Option<(Vec<u8>, Vec<u8>, i64)> {
    fn index(data: &[u8], at: usize) -> Option<(Vec<Vec<u8>>, usize)> {
        let count = usize::from(u16::from_be_bytes([data[at], data[at + 1]]));
        if count == 0 {
            return Some((Vec::new(), at + 2));
        }
        let size = usize::from(data[at + 2]);
        let read = |i: usize| {
            (0..size).fold(0usize, |acc, k| {
                (acc << 8) | usize::from(data[at + 3 + i * size + k])
            })
        };
        let base = at + 3 + (count + 1) * size - 1;
        let items = (0..count)
            .map(|i| data[base + read(i)..base + read(i + 1)].to_vec())
            .collect();
        Some((items, base + read(count)))
    }
    let (_, after_names) = index(cff, usize::from(cff[2]))?;
    let (tops, after_tops) = index(cff, after_names)?;
    let (strings, _) = index(cff, after_tops)?;
    let top = &tops[0];
    let mut operands = Vec::new();
    let mut at = 0;
    while at < top.len() {
        let b0 = top[at];
        match b0 {
            12 if top[at + 1] == 30 => {
                let sid = |v: i64| strings[(v - 391) as usize].clone();
                return Some((sid(operands[0]), sid(operands[1]), operands[2]));
            }
            12 => {
                operands.clear();
                at += 2;
            }
            0..=21 => {
                operands.clear();
                at += 1;
            }
            28 => {
                operands.push(i64::from(i16::from_be_bytes([top[at + 1], top[at + 2]])));
                at += 3;
            }
            29 => {
                operands.push(i64::from(i32::from_be_bytes(
                    top[at + 1..at + 5].try_into().unwrap(),
                )));
                at += 5;
            }
            30 => {
                at += 1;
                while top[at] & 0x0f != 0x0f && top[at] >> 4 != 0x0f {
                    at += 1;
                }
                at += 1;
                operands.push(0);
            }
            32..=246 => {
                operands.push(i64::from(b0) - 139);
                at += 1;
            }
            247..=250 => {
                operands.push((i64::from(b0) - 247) * 256 + i64::from(top[at + 1]) + 108);
                at += 2;
            }
            _ => {
                operands.push(-(i64::from(b0) - 251) * 256 - i64::from(top[at + 1]) - 108);
                at += 2;
            }
        }
    }
    None
}

/// Программа шрифта единственного встроенного шрифта страницы со строкой.
fn program_of(font: &[u8], chars: &str) -> Vec<u8> {
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(Arc::from(font), 0).unwrap();
    put(&mut draw, &mut doc, info.id, chars).unwrap();
    data(&doc, font_sets(&doc)[0].file)
}

#[test]
fn directory_order_does_not_change_subset() {
    // Р16: каталог задом наперёд и с переставленными первой и последней записями —
    // подмножество то же, что у исходника (`subsetter` 0.2.6 ищет таблицы двоичным
    // поиском по каталогу как в файле — замер `method/sort_probe.rs`).
    for (name, chars) in [
        ("pdfetest-sans.ttf", "Hello Привет"),
        ("otf-cff.otf", "Hello"),
        ("otf-cid.otf", "Hello"),
        ("liberation/LiberationSans-Regular.ttf", "Привет мир"),
    ] {
        let font = fixture(name);
        let original = program_of(&font, chars);
        let n = sfnt::directory_len(&font);
        let reversed: Vec<usize> = (0..n).rev().collect();
        let mut swapped: Vec<usize> = (0..n).collect();
        swapped.swap(0, n - 1);
        for order in [reversed, swapped] {
            let permuted = sfnt::permute_directory(&font, &order);
            assert_ne!(&permuted[..], &font[..]);
            assert_eq!(program_of(&permuted, chars), original, "{name} {order:?}");
        }
    }
}

#[test]
fn directory_refusals() {
    let font = fixture("pdfetest-sans.ttf");
    let mut draw = draw();
    // Повтор тега: вторая запись получает тег первой.
    let mut twice = font.to_vec();
    let first: [u8; 4] = twice[12..16].try_into().unwrap();
    twice[28..32].copy_from_slice(&first);
    let error = draw.font(Arc::from(twice), 0).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Input, "draw.font"),
        "{error}"
    );
    // Запись за концом данных: длина последней записи сверх файла.
    let mut beyond = font.to_vec();
    let at = 12 + 16 * (sfnt::directory_len(&font) - 1) + 12;
    beyond[at..at + 4].copy_from_slice(&(font.len() as u32).to_be_bytes());
    let error = draw.font(Arc::from(beyond), 0).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Input, "draw.font"),
        "{error}"
    );
}

/// Коллекция `ttcf` из двух шрифтов: смещения таблиц членов — от начала файла.
fn collection(fonts: &[&[u8]]) -> Vec<u8> {
    let header = 12 + 4 * fonts.len();
    let mut out = b"ttcf".to_vec();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&(fonts.len() as u32).to_be_bytes());
    let mut base = header;
    let mut bodies = Vec::new();
    for font in fonts {
        out.extend_from_slice(&(base as u32).to_be_bytes());
        let mut body = font.to_vec();
        for i in 0..sfnt::directory_len(font) {
            let at = 12 + 16 * i + 8;
            let offset = u32::from_be_bytes(body[at..at + 4].try_into().unwrap());
            body[at..at + 4].copy_from_slice(&(offset + base as u32).to_be_bytes());
        }
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
        base += body.len();
        bodies.push(body);
    }
    for body in bodies {
        out.extend(body);
    }
    out
}

#[test]
fn collection_member_by_index() {
    let sans = fixture("pdfetest-sans.ttf");
    let liberation = fixture("liberation/LiberationSans-Regular.ttf");
    let ttc: Arc<[u8]> = Arc::from(collection(&[&sans, &liberation]));
    for (index, alone) in [(0u32, &sans), (1, &liberation)] {
        let mut doc = new_doc();
        let mut draw = draw();
        let info = draw.font(ttc.clone(), index).unwrap();
        put(&mut draw, &mut doc, info.id, "Привет").unwrap();
        let member = data(&doc, font_sets(&doc)[0].file);
        assert_eq!(member, program_of(alone, "Привет"), "член {index}");
    }
    let error = draw().font(ttc, 2).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Input, "draw.font"),
        "{error}"
    );
}

#[test]
fn refusals() {
    let mut draw = draw();
    // Символа нет в шрифте — список символов, без `.notdef`.
    let info = draw.font(fixture("pdfetest-sans.ttf"), 0).unwrap();
    let mut canvas = draw.canvas();
    let error = canvas.text(&text(info.id, "A中bア")).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Usage, "draw.glyph_missing")
    );
    assert!(
        error.message.contains('中') && error.message.contains('ア'),
        "{error}"
    );
    drop(canvas);
    // Type 1, голый CFF, CFF2, без cmap.
    for (name, bytes) in [
        ("t1.pfb", fixture("t1.pfb").to_vec()),
        ("type1c-2048.cff", fixture("type1c-2048.cff").to_vec()),
        ("nocmap.ttf", fixture("nocmap.ttf").to_vec()),
        ("CFF2", {
            let font = fixture("otf-cff.otf");
            let cff = sfnt::table(&font, b"CFF ");
            let font = sfnt::replace(&font, b"CFF ", None);
            sfnt::replace(&font, b"CFF2", Some(cff))
        }),
    ] {
        let error = draw.font(Arc::from(bytes), 0).unwrap_err();
        assert_eq!(
            (error.kind, error.code),
            (ErrorKind::Unsupported, "draw.font_unsupported"),
            "{name}: {error}"
        );
    }
    // Только символьный `cmap` (1,0) и `post` 3.0 без имён глифов: FreeType 2.15 не из
    // чего синтезировать Unicode-cmap (с именами `post` он его синтезирует, и шрифт
    // принимается — `result.md`).
    let font = fixture("pdfetest-sans.ttf");
    let mut post = sfnt::table(&font, b"post");
    post.truncate(32);
    post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
    let font = sfnt::replace(&font, b"post", Some(post));
    let mut mac = Vec::new();
    for value in [0u16, 1, 1, 0] {
        mac.extend_from_slice(&value.to_be_bytes());
    }
    mac.extend_from_slice(&12u32.to_be_bytes());
    for value in [0u16, 262, 0] {
        mac.extend_from_slice(&value.to_be_bytes());
    }
    mac.extend((0..=255u8).map(|code| if code == b'A' { 34 } else { 0 }));
    let error = draw
        .font(Arc::from(sfnt::replace(&font, b"cmap", Some(mac))), 0)
        .unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Unsupported, "draw.font_unsupported"),
        "{error}"
    );
}

#[test]
fn composite_glyphs_counted_outside_set() {
    // «Привет мир»: 8 разных символов + `.notdef` = 9 номеров; компоненты составных
    // кириллических глифов вне набора `glyf::closure` дописывает после них — 12
    // глифов подмножества (замер повторного ревью, `review.md`, п. 1).
    for name in ["pdfetest-sans.ttf", "liberation/LiberationSans-Regular.ttf"] {
        let program = program_of(&fixture(name), "Привет мир");
        assert_eq!(sfnt::program_glyphs(&program), 12, "{name}");
    }
    // CFF: компонент нет — глифов программы (`FontFile3`, по FreeType) столько же, сколько
    // номеров: разные символы «Hello» и `.notdef` (ревью диффа посадки 2, п. 13).
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(fixture("otf-cff.otf"), 0).unwrap();
    put(&mut draw, &mut doc, info.id, "Hello").unwrap();
    let set = &font_sets(&doc)[0];
    let program: Arc<[u8]> = Arc::from(data(&doc, set.file));
    let library = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
    let face = ifpdf_freetype::Face::new(&library, program).unwrap();
    let distinct = "Hello"
        .chars()
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    assert_eq!(face.num_glyphs() as usize, distinct + 1);
}

#[test]
fn growing_set_rewrites_same_objects() {
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(fixture("pdfetest-sans.ttf"), 0).unwrap();
    put(&mut draw, &mut doc, info.id, "ab").unwrap();
    let (_, first) = reopen(&doc);
    let before = &font_sets(&first)[0];
    let tag_before = name_of(&before.type0.1, b"BaseFont");
    put(&mut draw, &mut doc, info.id, "abc").unwrap();
    let (_, second) = reopen(&doc);
    let after = &font_sets(&second)[0];
    assert_eq!(font_sets(&second).len(), 1, "один шрифт");
    assert_eq!(
        (
            before.type0.0,
            before.cid.0,
            before.descriptor.0,
            before.file,
            before.to_unicode
        ),
        (
            after.type0.0,
            after.cid.0,
            after.descriptor.0,
            after.file,
            after.to_unicode
        ),
        "те же номера объектов"
    );
    let tag_after = name_of(&after.type0.1, b"BaseFont");
    assert_ne!(tag_before[..6], tag_after[..6], "тег сменился");
    assert_eq!(tag_before[6..], tag_after[6..]);
    assert_eq!(widths(&after.cid.1).len(), 3);
    // Обе страницы показывают свои строки через тот же `ToUnicode`.
    let map = to_unicode(&data(&second, after.to_unicode));
    for (number, chars) in [(1, "ab"), (2, "abc")] {
        let shown: String = codes(&second, number)
            .iter()
            .map(|c| map[c].as_str())
            .collect();
        assert_eq!(shown, chars);
    }
    // Тот же набор — объекты шрифта не переписываются (байты файла растут только на
    // страницу).
    put(&mut draw, &mut doc, info.id, "cab").unwrap();
    let (_, third) = reopen(&doc);
    assert_eq!(
        name_of(&font_sets(&third)[0].type0.1, b"BaseFont"),
        tag_after
    );
    // Два подмножества разных шрифтов — разные теги.
    let other = draw.font(fixture("otf-cff.otf"), 0).unwrap();
    put(&mut draw, &mut doc, other.id, "ab").unwrap();
    let (_, fourth) = reopen(&doc);
    let tags: Vec<String> = font_sets(&fourth)
        .iter()
        .map(|set| name_of(&set.type0.1, b"BaseFont")[..6].to_string())
        .collect();
    assert_eq!(tags.len(), 2);
    assert_ne!(tags[0], tags[1]);
}

/// Права встраивания правкой `OS/2.fsType` копии `pdfetest-sans.ttf` (версия `OS/2` 3).
fn rights(fs_type: u16, version: Option<u16>) -> Arc<[u8]> {
    Arc::from(sfnt::with_fs_type(
        &fixture("pdfetest-sans.ttf"),
        fs_type,
        version,
    ))
}

#[test]
fn fs_type_rules() {
    let no_os2: Arc<[u8]> = Arc::from(sfnt::replace(&fixture("pdfetest-sans.ttf"), b"OS/2", None));
    for (label, font, embedding, note) in [
        ("0x0000", rights(0x0000, None), Embedding::Subset, false),
        ("0x0004", rights(0x0004, None), Embedding::Subset, false),
        ("0x0008", rights(0x0008, None), Embedding::Subset, false),
        ("0x0002", rights(0x0002, None), Embedding::Outlines, false),
        ("0x0003", rights(0x0003, None), Embedding::Outlines, false),
        (
            "0x0200 v3",
            rights(0x0200, None),
            Embedding::Outlines,
            false,
        ),
        (
            "0x0200 v1",
            rights(0x0200, Some(1)),
            Embedding::Subset,
            false,
        ),
        ("0x0102", rights(0x0102, None), Embedding::Outlines, false),
        ("0x0100", rights(0x0100, None), Embedding::Whole, false),
        (
            "0x0100 v1",
            rights(0x0100, Some(1)),
            Embedding::Subset,
            false,
        ),
        ("0x0006", rights(0x0006, None), Embedding::Subset, true),
        ("0x0001", rights(0x0001, None), Embedding::Subset, true),
        ("без OS/2", no_os2, Embedding::Subset, false),
    ] {
        let mut doc = new_doc();
        let mut draw = draw();
        let info = draw.font(font, 0).unwrap();
        assert_eq!(info.embedding, embedding, "{label}");
        let committed = put(&mut draw, &mut doc, info.id, "Тест").unwrap();
        let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
        let want: Vec<&str> = match (embedding, note) {
            (Embedding::Outlines, _) => vec!["draw.font_license"],
            (_, true) => vec!["draw.font_fstype"],
            _ => vec![],
        };
        assert_eq!(codes, want, "{label}");
        let (_, back) = reopen(&doc);
        let embedded = font_objects(&back);
        assert_eq!(embedded == 0, embedding == Embedding::Outlines, "{label}");
    }
}

#[test]
fn restricted_font_text_is_outlined_text() {
    // Запрет (0x0002): `canvas.text` пишет те же операторы, что `text_outlined`.
    let mut draw = draw();
    let info = draw.font(rights(0x0002, None), 0).unwrap();
    let mut doc = new_doc();
    let mut canvas = draw.canvas();
    canvas.text(&text(info.id, "Привет")).unwrap();
    let drawing = canvas.finish();
    draw.page(&mut doc, &page(), drawing).unwrap();
    let mut canvas = draw.canvas();
    canvas.text_outlined(&text(info.id, "Привет")).unwrap();
    let drawing = canvas.finish();
    let committed = draw.page(&mut doc, &page(), drawing).unwrap();
    assert!(committed.warnings.is_empty(), "{:?}", committed.warnings);
    let content = |n: usize| {
        let page = doc.page(n).unwrap().unwrap();
        data(&doc, common::reference(page.dict(), b"Contents"))
    };
    assert_eq!(content(1), content(2));
    assert!(!content(1).windows(2).any(|w| w == b"BT"));
    assert_eq!(font_objects(&doc), 0);
}

#[test]
fn whole_font_program_written_once() {
    // 0x0100: весь шрифт, CID = исходный номер, тега нет; программа — один раз, `/W` и
    // `ToUnicode` переписываются по употреблённым глифам.
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(rights(0x0100, None), 0).unwrap();
    assert_eq!(info.embedding, Embedding::Whole);
    put(&mut draw, &mut doc, info.id, "ab").unwrap();
    let (_, first) = reopen(&doc);
    let before = &font_sets(&first)[0];
    let program = data(&first, before.file);
    assert_eq!(
        sfnt::program_glyphs(&program),
        sfnt::num_glyphs(&fixture("pdfetest-sans.ttf"))
    );
    let base = name_of(&before.type0.1, b"BaseFont");
    assert!(!base.contains('+'), "без тега: {base}");
    put(&mut draw, &mut doc, info.id, "Яc").unwrap();
    let (_, second) = reopen(&doc);
    let after = &font_sets(&second)[0];
    assert_eq!(after.file, before.file);
    assert_eq!(data(&second, after.file), program, "программа та же");
    assert_eq!(name_of(&after.type0.1, b"BaseFont"), base);
    let map = to_unicode(&data(&second, after.to_unicode));
    let shown: String = map.values().map(String::as_str).collect();
    let mut want: Vec<char> = "abЯc".chars().collect();
    want.sort_by_key(|ch| {
        // CID = исходный номер глифа: порядок `ToUnicode` — по номерам.
        codes(&second, 1)
            .into_iter()
            .chain(codes(&second, 2))
            .zip("abЯc".chars())
            .find(|(_, c)| c == ch)
            .map(|(cid, _)| cid)
    });
    assert_eq!(shown, want.into_iter().collect::<String>());
    let w = widths(&after.cid.1);
    assert_eq!(w.len(), 4);
    for cid in codes(&second, 1).into_iter().chain(codes(&second, 2)) {
        assert!(w.contains_key(&cid), "{cid}");
    }
}

/// `pdfetest-sans.ttf` с `cmap` (3,10) формата 12: те же символы 0x20–0x7E и
/// кириллица, NBSP — глиф пробела, U+1F600 — глиф `A`.
fn shared_space_font() -> Arc<[u8]> {
    let font = fixture("pdfetest-sans.ttf");
    let library = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
    let mut face = ifpdf_freetype::Face::new(&library, font.clone()).unwrap();
    let mut map = BTreeMap::new();
    for code in (0x20..0x7f).chain(0x400..0x460) {
        let gid = face.char_index(code).unwrap();
        if gid != 0 {
            map.insert(code, gid as u16);
        }
    }
    map.insert(0xA0, map[&0x20]);
    map.insert(0x1F600, map[&u32::from('A')]);
    drop(face);
    Arc::from(sfnt::replace(&font, b"cmap", Some(sfnt::cmap12(&map))))
}

#[test]
fn shared_glyph_takes_smallest_code() {
    // NBSP в первой фиксации, пробел (тот же глиф) — во второй: набор тот же,
    // `ToUnicode` переписан кодом пробела, предупреждение `draw.tounicode_shared`.
    let font = shared_space_font();
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(font.clone(), 0).unwrap();
    let first = put(&mut draw, &mut doc, info.id, "a\u{a0}b").unwrap();
    assert!(first.warnings.is_empty(), "{:?}", first.warnings);
    let set = &font_sets(&doc)[0];
    let program = data(&doc, set.file);
    let map = to_unicode(&data(&doc, set.to_unicode));
    assert_eq!(map.values().cloned().collect::<String>(), "a\u{a0}b");
    let second = put(&mut draw, &mut doc, info.id, "b a").unwrap();
    let codes_of: Vec<&str> = second.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes_of, ["draw.tounicode_shared"]);
    let set = &font_sets(&doc)[0];
    assert_eq!(
        data(&doc, set.file),
        program,
        "набор тот же — программа та же"
    );
    let map = to_unicode(&data(&doc, set.to_unicode));
    assert_eq!(map.values().cloned().collect::<String>(), "a b");
    // Порядок вызовов не важен: сначала пробел, затем NBSP — тот же `ToUnicode`.
    let mut other = new_doc();
    let mut draw = Draw::new(DrawLimits::default());
    let info = draw.font(font, 0).unwrap();
    put(&mut draw, &mut other, info.id, "a b").unwrap();
    let late = put(&mut draw, &mut other, info.id, "\u{a0}").unwrap();
    assert_eq!(late.warnings.len(), 1);
    let set = &font_sets(&other)[0];
    let map = to_unicode(&data(&other, set.to_unicode));
    assert_eq!(map.values().cloned().collect::<String>(), "a b");
}

#[test]
fn outside_bmp_is_surrogate_pair() {
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(shared_space_font(), 0).unwrap();
    put(&mut draw, &mut doc, info.id, "\u{1F600}").unwrap();
    let set = &font_sets(&doc)[0];
    let cmap = String::from_utf8(data(&doc, set.to_unicode)).unwrap();
    assert!(cmap.contains("<D83DDE00>"), "{cmap}");
    let map = to_unicode(cmap.as_bytes());
    assert_eq!(map.values().cloned().collect::<String>(), "\u{1F600}");
}

/// Прогон фиксаций: строки по страницам; `fail` — строка фиксации с подставным сбоем
/// (вставляется перед страницей с этим номером), `discard` — выброшенный чертёж.
fn run_pages(pages: &[&str], fail: Option<(usize, SubsetFault, &str)>, discard: bool) -> Vec<u8> {
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(fixture("pdfetest-sans.ttf"), 0).unwrap();
    for (i, chars) in pages.iter().enumerate() {
        if let Some((at, fault, bad)) = fail
            && at == i
        {
            let before = saved(&doc);
            let gid = {
                let library =
                    ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
                let mut face =
                    ifpdf_freetype::Face::new(&library, fixture("pdfetest-sans.ttf")).unwrap();
                face.char_index(u32::from(bad.chars().next().unwrap()))
                    .unwrap() as u16
            };
            draw.fault_subset(Some((fault, gid)));
            let error = put(&mut draw, &mut doc, info.id, bad).unwrap_err();
            assert_eq!(error.code, "draw.font_subset", "{fault:?}: {error}");
            draw.fault_subset(None);
            assert_eq!(saved(&doc), before, "документ прежний");
        }
        if discard && i == 1 {
            let mut canvas = draw.canvas();
            canvas.text(&text(info.id, "ЖЗЙ")).unwrap();
            drop(canvas.finish());
        }
        put(&mut draw, &mut doc, info.id, chars).unwrap();
    }
    saved(&doc)
}

#[test]
fn failed_commit_and_discarded_drawing_leave_no_trace() {
    let pages = ["ab", "bcd", "Ёж"];
    let clean = run_pages(&pages, None, false);
    for fault in [SubsetFault::Fail, SubsetFault::Truncate, SubsetFault::Panic] {
        assert_eq!(
            run_pages(&pages, Some((1, fault, "xyz")), false),
            clean,
            "{fault:?}"
        );
    }
    assert_eq!(run_pages(&pages, None, true), clean, "выброшенный чертёж");
}

#[test]
fn numbers_follow_commit_order() {
    // `pages()` с тремя чертежами и формой, собранной раньше них: номера глифов — по
    // порядку фиксаций, а не сборки.
    let build = |form_first: bool| {
        let mut doc = new_doc();
        let mut draw = draw();
        let info = draw.font(fixture("pdfetest-sans.ttf"), 0).unwrap();
        let line = |draw: &mut Draw, chars: &str| {
            let mut canvas = draw.canvas();
            canvas.text(&text(info.id, chars)).unwrap();
            canvas.finish()
        };
        let (form, pages) = if form_first {
            let form = line(&mut draw, "ВГД");
            let pages: Vec<_> = ["abc", "bcd", "xyz"]
                .iter()
                .map(|chars| (page(), line(&mut draw, chars)))
                .collect();
            (form, pages)
        } else {
            let pages: Vec<_> = ["abc", "bcd", "xyz"]
                .iter()
                .map(|chars| (page(), line(&mut draw, chars)))
                .collect();
            (line(&mut draw, "ВГД"), pages)
        };
        draw.pages(&mut doc, pages).unwrap();
        draw.form(
            &mut doc,
            form,
            &FormSpec::new(Rect::new(0.0, 0.0, 50.0, 20.0)),
        )
        .unwrap();
        (codes(&doc, 1), codes(&doc, 2), codes(&doc, 3), saved(&doc))
    };
    let (one, two, three, bytes) = build(true);
    assert_eq!(one, [1, 2, 3]);
    assert_eq!(two, [2, 3, 4]);
    assert_eq!(three, [5, 6, 7]);
    assert_eq!(build(false).3, bytes);
}

#[test]
fn text_chars_limit() {
    let limits = DrawLimits {
        text_chars: 100,
        ..DrawLimits::default()
    };
    let mut draw = Draw::new(limits);
    let info = draw.font(fixture("pdfetest-sans.ttf"), 0).unwrap();
    let ok = "a".repeat(100);
    let over = "a".repeat(101);
    let mut canvas = draw.canvas();
    canvas.text(&text(info.id, &ok)).unwrap();
    canvas.text_outlined(&text(info.id, &ok)).unwrap();
    let error = canvas.text(&text(info.id, &over)).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.text_chars")
    );
    let error = canvas.text_outlined(&text(info.id, &over)).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.text_chars")
    );
}

#[test]
fn long_text_split_into_shows() {
    // 16 383 кода на `Tj` (строка содержимого ≤ 32 767 байт, прил. C).
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(fixture("pdfetest-sans.ttf"), 0).unwrap();
    let chars = "ab".repeat(10_000);
    put(&mut draw, &mut doc, info.id, &chars).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let content = data(&doc, common::reference(page.dict(), b"Contents"));
    let shows = content.windows(4).filter(|w| w == b" Tj\n").count();
    assert_eq!(shows, 2);
    assert_eq!(codes(&doc, 1).len(), 20_000);
    reopen(&doc);
}

#[test]
fn font_size_limits() {
    let font = fixture("pdfetest-sans.ttf");
    let limits = DrawLimits {
        font_bytes: font.len() - 1,
        ..DrawLimits::default()
    };
    let error = Draw::new(limits).font(font.clone(), 0).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.font_bytes")
    );
    let limits = DrawLimits {
        font_bytes: font.len(),
        ..DrawLimits::default()
    };
    Draw::new(limits).font(font, 0).unwrap();
}

#[test]
fn outline_segments_limit() {
    // `dots.ttf` — бомба контуров (S1-18): глиф «A» — 4 000 одноточечных контуров
    // (`ifpdf-font/tests/fixtures/README.md`); 300 таких глифов — больше 2²⁰ сегментов.
    let mut draw = draw();
    let info = draw.font(fixture("dots.ttf"), 0).unwrap();
    let chars = "A".repeat(300);
    let mut canvas = draw.canvas();
    let error = canvas.text_outlined(&text(info.id, &chars)).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.outline_segments"),
        "{error}"
    );
    canvas.text_outlined(&text(info.id, "A")).unwrap();
}

#[test]
fn truncated_fonts_fail_without_panic() {
    // 200 обрезок каждого шрифта фикстур: ошибка или успех, но не паника.
    for name in [
        "pdfetest-sans.ttf",
        "otf-cff.otf",
        "otf-cid.otf",
        "liberation/LiberationSans-Regular.ttf",
    ] {
        let font = fixture(name);
        for step in 0..200usize {
            let cut = font.len() * step / 200;
            let mut doc = new_doc();
            let mut draw = draw();
            let Ok(info) = draw.font(Arc::from(&font[..cut]), 0) else {
                continue;
            };
            let mut canvas = draw.canvas();
            if canvas.text(&text(info.id, "Hello")).is_err() {
                continue;
            }
            let drawing = canvas.finish();
            let _ = draw.page(&mut doc, &page(), drawing);
        }
    }
}

/// Шрифт с цепочкой составных глифов от глифа `A` глубиной `depth` (прочие пусты).
fn chain(depth: usize) -> Arc<[u8]> {
    let font = fixture("pdfetest-sans.ttf");
    let glyphs = usize::from(sfnt::num_glyphs(&font));
    let start = 34; // `A` в `pdfetest-sans.ttf`
    let mut list = vec![Vec::new(); glyphs];
    for (gid, glyph) in list.iter_mut().enumerate().skip(start).take(depth) {
        *glyph = sfnt::composite(&[(gid + 1) as u16]);
    }
    Arc::from(sfnt::with_glyphs(&font, &list))
}

#[test]
fn composite_depth_refused_at_measure() {
    // Повторное ревью правок посадки 2, п. 4: глубина составного глифа проверяется до
    // загрузки FreeType и у `measure`, без фиксации: 16 — ширина, 17 — `Limit`.
    for (depth, ok) in [(16, true), (17, false)] {
        let mut draw = draw();
        let info = draw.font(chain(depth), 0).unwrap();
        match (ok, draw.measure(info.id, 12.0, "A", 0.0)) {
            (true, Ok(_)) => {}
            (false, Err(error)) => assert_eq!(
                (error.kind, error.code),
                (ErrorKind::Limit, "draw.composite_depth"),
                "{error}"
            ),
            (_, other) => panic!("глубина {depth}: {other:?}"),
        }
    }
}

#[test]
fn outlined_glyph_loaded_once_per_call() {
    // Повторное ревью правок посадки 2, п. 3: текст кривыми грузит контур глифа один раз
    // за вызов — «AAAB» даёт две загрузки FreeType (A и B), «AAAA» в новом вызове — ещё
    // одну.
    let mut draw = draw();
    let info = draw.font(fixture("pdfetest-sans.ttf"), 0).unwrap();
    let mut canvas = draw.canvas();
    canvas.text_outlined(&text(info.id, "AAAB")).unwrap();
    canvas.text_outlined(&text(info.id, "AAAA")).unwrap();
    drop(canvas.finish());
    assert_eq!(draw.outline_loads(), 3);
}

#[test]
fn composite_limits_before_subsetter() {
    // Цепочка глубиной `composite_depth` — проходит, на одну глубже — `Limit`; документ
    // прежний.
    for (depth, ok) in [(16, true), (17, false)] {
        let mut doc = new_doc();
        let mut draw = draw();
        let info = draw.font(chain(depth), 0).unwrap();
        let before = saved_or_empty(&doc);
        let result = put(&mut draw, &mut doc, info.id, "A");
        match (ok, result) {
            (true, Ok(_)) => {}
            (false, Err(error)) => {
                assert_eq!(
                    (error.kind, error.code),
                    (ErrorKind::Limit, "draw.composite_depth"),
                    "{error}"
                );
                assert_eq!(saved_or_empty(&doc), before);
            }
            (_, other) => panic!("глубина {depth}: {other:?}"),
        }
    }
    // 10⁵ ссылок компонент в одном глифе — `Limit` `composite_refs` (2¹⁶).
    let font = fixture("pdfetest-sans.ttf");
    let mut list = vec![Vec::new(); usize::from(sfnt::num_glyphs(&font))];
    list[34] = sfnt::composite(&vec![35u16; 100_000]);
    let font: Arc<[u8]> = Arc::from(sfnt::with_glyphs(&font, &list));
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(font, 0).unwrap();
    let error = put(&mut draw, &mut doc, info.id, "A").unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.composite_refs"),
        "{error}"
    );
}

/// Байты документа или пусто, если записывать нечего (нет страниц).
fn saved_or_empty(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .map(|saved| saved.bytes.to_vec())
        .unwrap_or_default()
}

#[test]
fn same_tag_gets_next_from_hash() {
    // §9.6.4: разные подмножества — разные теги. Подставной тег у всех шрифтов: второе
    // подмножество берёт следующий тег из хеша со счётчиком.
    let mut doc = new_doc();
    let mut draw = draw();
    draw.fault_tag(Some("AAAAAA".into()));
    let first = draw.font(fixture("pdfetest-sans.ttf"), 0).unwrap();
    let second = draw.font(fixture("otf-cff.otf"), 0).unwrap();
    put(&mut draw, &mut doc, first.id, "ab").unwrap();
    put(&mut draw, &mut doc, second.id, "ab").unwrap();
    let tags: Vec<String> = font_sets(&doc)
        .iter()
        .map(|set| name_of(&set.type0.1, b"BaseFont")[..6].to_string())
        .collect();
    assert_eq!(tags.len(), 2);
    assert!(tags.contains(&"AAAAAA".to_string()), "{tags:?}");
    assert_ne!(tags[0], tags[1]);
    assert!(
        tags.iter()
            .all(|tag| tag.bytes().all(|b| b.is_ascii_uppercase()))
    );
}

/// `pdfetest-sans.ttf` с «веером» составных от глифа `root` («A» — 34, «H» — 41):
/// уровень i ссылается `fans[i]` раз на глиф уровня i + 1, последний уровень пуст;
/// прочие глифы пусты.
fn fan_at(root: usize, fans: &[usize]) -> Arc<[u8]> {
    let font = fixture("pdfetest-sans.ttf");
    let mut list = vec![Vec::new(); usize::from(sfnt::num_glyphs(&font))];
    for (level, count) in fans.iter().enumerate() {
        let next = (root + 1 + level) as u16;
        list[root + level] = sfnt::composite(&vec![next; *count]);
    }
    Arc::from(sfnt::with_glyphs(&font, &list))
}

fn fan(fans: &[usize]) -> Arc<[u8]> {
    fan_at(34, fans)
}

/// Развёрнутое число ссылок «веера»: E = Σ (1 + E(c)), снизу вверх.
fn expanded(fans: &[usize]) -> usize {
    fans.iter()
        .rev()
        .fold(0, |below, count| count * (1 + below))
}

#[test]
fn expanded_refs_by_formula() {
    // Ревью диффа посадки 2, п. 1: FreeType разворачивает составной глиф без
    // запоминания; предел — по развёрнутому числу ссылок, а не по уникальным.
    let fans = [8, 8, 8, 8];
    let total = expanded(&fans);
    assert_eq!(total, 4680);
    for (most, ok) in [(total, true), (total - 1, false)] {
        let mut draw = Draw::new(DrawLimits {
            composite_refs: most,
            ..DrawLimits::default()
        });
        let info = draw.font(fan(&fans), 0).unwrap();
        let measured = draw.measure(info.id, 12.0, "A", 0.0);
        let mut canvas = draw.canvas();
        let shown = canvas.text(&text(info.id, "A"));
        let outlined = canvas.text_outlined(&text(info.id, "A"));
        for (label, result) in [
            ("measure", measured.map(|_| ())),
            ("text", shown),
            ("text_outlined", outlined),
        ] {
            match (ok, result) {
                (true, Ok(())) => {}
                (false, Err(error)) => assert_eq!(
                    (error.kind, error.code),
                    (ErrorKind::Limit, "draw.composite_refs"),
                    "{label}: {error}"
                ),
                (_, other) => panic!("{label}, предел {most}: {other:?}"),
            }
        }
    }
}

#[test]
fn fan_bomb_refused_fast() {
    // 30⁴: уникальных ссылок 120, развёрнутых 837 930 — отказ до загрузки FreeType.
    let fans = [30, 30, 30, 30];
    assert!(expanded(&fans) > DrawLimits::default().composite_refs);
    let mut draw = draw();
    let info = draw.font(fan(&fans), 0).unwrap();
    let started = std::time::Instant::now();
    let error = draw.measure(info.id, 12.0, "A", 0.0).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.composite_refs")
    );
    let mut canvas = draw.canvas();
    let error = canvas.text(&text(info.id, "A")).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Limit, "draw.composite_refs")
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}

#[test]
fn whole_font_and_cap_height_glyphs_checked() {
    // Проверка выхода грузит каждый глиф подмножества (`Whole` — весь шрифт), `CapHeight`
    // — глиф «H»: развёрнутые составные проверяются и там (п. 1). Веер 8⁴ при пределе
    // меньше 4 680; текст — «I» (пустой глиф, не составной).
    let fans = [8, 8, 8, 8];
    let whole = Arc::from(sfnt::with_fs_type(&fan(&fans), 0x0100, None));
    for (label, font, embedding) in [
        ("Whole, веер от «A»", whole, Embedding::Whole),
        (
            "подмножество, веер от «H»",
            fan_at(41, &fans),
            Embedding::Subset,
        ),
    ] {
        let mut draw = Draw::new(DrawLimits {
            composite_refs: expanded(&fans) - 1,
            ..DrawLimits::default()
        });
        let info = draw.font(font, 0).unwrap();
        assert_eq!(info.embedding, embedding, "{label}");
        let mut doc = new_doc();
        let error = put(&mut draw, &mut doc, info.id, "I").unwrap_err();
        assert_eq!(
            (error.kind, error.code),
            (ErrorKind::Limit, "draw.composite_refs"),
            "{label}: {error}"
        );
    }
}

#[test]
fn short_os2_version_0_keeps_rights() {
    // Ревью диффа посадки 2, п. 2: `OS/2` версии 0 у старых шрифтов Apple — 68 байт (до
    // `usLastCharIndex`); права встраивания в ней есть.
    let base = fixture("pdfetest-sans.ttf");
    let short = |fs_type: u16| -> Arc<[u8]> {
        let mut os2 = sfnt::table(&base, b"OS/2");
        os2[0..2].copy_from_slice(&0u16.to_be_bytes());
        os2[8..10].copy_from_slice(&fs_type.to_be_bytes());
        os2.truncate(68);
        Arc::from(sfnt::replace(&base, b"OS/2", Some(os2)))
    };
    let mut draw = draw();
    assert_eq!(
        draw.font(short(0x0002), 0).unwrap().embedding,
        Embedding::Outlines
    );
    assert_eq!(
        draw.font(short(0x0000), 0).unwrap().embedding,
        Embedding::Subset
    );
    // Короткая таблица — метрики из `hhea`, шрифт встраивается.
    let info = draw.font(short(0x0000), 0).unwrap();
    let mut doc = new_doc();
    put(&mut draw, &mut doc, info.id, "Hello").unwrap();
}

#[test]
fn font_license_once_per_commit() {
    // Ревью диффа посадки 2, п. 7 (Р19): `draw.font_license` — одно на шрифт в фиксации,
    // сколько бы чертежей и групп его ни употребили.
    let mut draw = draw();
    let info = draw.font(rights(0x0002, None), 0).unwrap();
    let drawing = |draw: &mut Draw| {
        let mut canvas = draw.canvas();
        canvas.text(&text(info.id, "Привет")).unwrap();
        canvas.text(&text(info.id, "мир")).unwrap();
        canvas.finish()
    };
    let pages: Vec<_> = (0..3).map(|_| (page(), drawing(&mut draw))).collect();
    let mut doc = new_doc();
    let committed = draw.pages(&mut doc, pages).unwrap();
    let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.font_license"]);
    // Следующая фиксация предупреждает снова — одно.
    let next = drawing(&mut draw);
    let committed = draw.page(&mut doc, &page(), next).unwrap();
    let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.font_license"]);
}

#[test]
fn descriptor_flags_by_latin_set() {
    // Ревью диффа посадки 2, п. 14 (табл. 123): Nonsymbolic (бит 6, 32) — в шрифте все
    // латинские A…Z, иначе Symbolic (бит 3, 4); биты исключают друг друга.
    let base = fixture("pdfetest-sans.ttf");
    let only_h = sfnt::replace(
        &base,
        b"cmap",
        Some(sfnt::cmap12(&BTreeMap::from([(u32::from('H'), 41u16)]))),
    );
    for (label, font, latin) in [("A…Z", base, true), ("только H", Arc::from(only_h), false)]
    {
        let mut doc = new_doc();
        let mut draw = draw();
        let info = draw.font(font, 0).unwrap();
        put(&mut draw, &mut doc, info.id, "H").unwrap();
        let set = &font_sets(&doc)[0];
        let flags = set.descriptor.1.get(b"Flags").unwrap().as_int().unwrap();
        assert_eq!(
            (flags & 32 != 0, flags & 4 != 0),
            (latin, !latin),
            "{label}: Flags {flags}"
        );
    }
}

/// Абсциссы начальных точек `m` содержимого чертежа по порядку.
fn move_xs(content: &[u8]) -> Vec<f64> {
    let text = std::str::from_utf8(content).unwrap();
    let tokens: Vec<&str> = text.split_whitespace().collect();
    tokens
        .windows(3)
        .filter(|w| w[2] == "m")
        .map(|w| w[0].parse::<f64>().unwrap())
        .collect()
}

#[test]
fn char_spacing_in_text_measure_and_outlines() {
    // Ревью диффа посадки 2, п. 5 (Р16, Р19, A7): `Tc` = `char_spacing`; `measure` =
    // Σ `/W` × size/1000 + n × `char_spacing`; у кривых i-й глиф сдвинут на i ×
    // `char_spacing` против прогона без интервала.
    let spacing = 1.5;
    let chars = "III";
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(fixture("pdfetest-sans.ttf"), 0).unwrap();
    let spaced = Text {
        char_spacing: spacing,
        ..text(info.id, chars)
    };
    let mut canvas = draw.canvas();
    canvas.text(&spaced).unwrap();
    let drawing = canvas.finish();
    let content = String::from_utf8(drawing.content().to_vec()).unwrap();
    assert!(content.contains("1.5 Tc"), "{content}");
    draw.page(&mut doc, &page(), drawing).unwrap();
    let (_, back) = reopen(&doc);
    let set = &font_sets(&back)[0];
    let w = widths(&set.cid.1);
    let total: f64 = codes(&back, 1)
        .iter()
        .map(|c| w[c] * 12.0 / 1000.0 + spacing)
        .sum();
    let measured = draw.measure(info.id, 12.0, chars, spacing).unwrap();
    assert!((total - measured).abs() < 1e-9, "{total} {measured}");
    // Кривые: те же контуры, сдвиг i-го глифа — i × интервал.
    let outlined = |draw: &mut Draw, text: &Text<'_>| {
        let mut canvas = draw.canvas();
        canvas.text_outlined(text).unwrap();
        move_xs(canvas.finish().content())
    };
    let plain = outlined(&mut draw, &text(info.id, chars));
    let moved = outlined(&mut draw, &spaced);
    assert_eq!(plain.len(), moved.len());
    let per_glyph = plain.len() / chars.chars().count();
    assert!(per_glyph > 0);
    for (j, (a, b)) in plain.iter().zip(&moved).enumerate() {
        let shift = (j / per_glyph) as f64 * spacing;
        assert!(
            (b - a - shift).abs() < 1e-9,
            "m №{j}: {a} → {b}, сдвиг {shift}"
        );
    }
}
