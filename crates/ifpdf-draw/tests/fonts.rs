//! Fonts and text (brief S1-27, R16–R20; A7): subset embedding, own sfnt reassembly, `fsType`
//! rights, composite glyphs, set growth, `Whole`, `ToUnicode`, commit rollbacks, refusals and
//! limits.
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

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

/// A page with one line of text.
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

/// The objects of one font by references from Type 0.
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

/// The `ToUnicode` mapping by parsing its own CMap: CID → string.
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

/// `/W` → CID → width.
fn widths(cid: &Dict) -> BTreeMap<u16, f64> {
    let Object::Array(items) = cid.get(b"W").unwrap() else {
        panic!("/W is not an array");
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

/// The `Tj` codes of the content of page `number` in order.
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

/// Embedding a string: write → open without warnings, the interpreter without remarks, `BaseFont`,
/// `ToUnicode` and `/W` against `measure`. The result is a document.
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
    // `ToUnicode` back — the same string by the content codes.
    let map = to_unicode(&data(&back, set.to_unicode));
    let shown: String = codes(&back, 1).iter().map(|c| map[c].as_str()).collect();
    assert_eq!(shown, chars);
    // `/W` × size/1000 by the codes = `measure`.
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
    // ROS of the top dictionary of the embedded CFF — the `ifpdf-font` parse (its own CFF parser).
    let doc = embed(fixture("otf-cff.otf"), "Hello", true);
    let set = &font_sets(&doc)[0];
    let cff = data(&doc, set.file);
    let file = common::dict(&doc, set.file);
    assert_eq!(name_of(&file, b"Subtype"), "CIDFontType0C");
    let ros = ros(&cff);
    assert_eq!(ros, Some((b"Adobe".to_vec(), b"Identity".to_vec(), 0)));
}

/// The CFF ROS by parsing the INDEX and the top DICT (CFF spec, Adobe TN #5176 §8, §9, operator 12
/// 30).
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

/// The font program of the only embedded font of a page with a string.
fn program_of(font: &[u8], chars: &str) -> Vec<u8> {
    let mut doc = new_doc();
    let mut draw = draw();
    let info = draw.font(Arc::from(font), 0).unwrap();
    put(&mut draw, &mut doc, info.id, chars).unwrap();
    data(&doc, font_sets(&doc)[0].file)
}

#[test]
fn directory_order_does_not_change_subset() {
    // R16: a directory backwards and with the first and last entries swapped — the same subset as
    // for the original (`subsetter` 0.2.6 looks for tables by binary search over the directory as
    // in the file — the measurement `method/sort_probe.rs`).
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
    // A repeated tag: the second entry gets the tag of the first.
    let mut twice = font.to_vec();
    let first: [u8; 4] = twice[12..16].try_into().unwrap();
    twice[28..32].copy_from_slice(&first);
    let error = draw.font(Arc::from(twice), 0).unwrap_err();
    assert_eq!(
        (error.kind, error.code),
        (ErrorKind::Input, "draw.font"),
        "{error}"
    );
    // An entry past the end of the data: the length of the last entry beyond the file.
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

/// A `ttcf` collection of two fonts: the table offsets of the members are from the start of the
/// file.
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
        assert_eq!(member, program_of(alone, "Привет"), "member {index}");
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
    // A character not in the font — the list of characters, without `.notdef`.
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
    // Type 1, bare CFF, CFF2, no cmap.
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
    // Only a symbolic `cmap` (1,0) and `post` 3.0 without glyph names: FreeType 2.15 has nothing to
    // synthesize a Unicode cmap from (with `post` names it synthesizes one, and the font is
    // accepted — `result.md`).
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
    // 'Privet mir' (in Cyrillic): 8 distinct characters + `.notdef` = 9 numbers; the components of
    // composite Cyrillic glyphs outside the set are appended after them by `glyf::closure` — 12
    // glyphs of the subset (re-review measurement, `review.md`, item 1).
    for name in ["pdfetest-sans.ttf", "liberation/LiberationSans-Regular.ttf"] {
        let program = program_of(&fixture(name), "Привет мир");
        assert_eq!(sfnt::program_glyphs(&program), 12, "{name}");
    }
    // CFF: no components — the glyphs of the program (`FontFile3`, by FreeType) are as many as the
    // numbers: the distinct characters of 'Hello' and `.notdef` (diff review of part 2, item 13).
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
    assert_eq!(font_sets(&second).len(), 1, "one font");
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
        "same object numbers"
    );
    let tag_after = name_of(&after.type0.1, b"BaseFont");
    assert_ne!(tag_before[..6], tag_after[..6], "the tag changed");
    assert_eq!(tag_before[6..], tag_after[6..]);
    assert_eq!(widths(&after.cid.1).len(), 3);
    // Both pages show their strings through the same `ToUnicode`.
    let map = to_unicode(&data(&second, after.to_unicode));
    for (number, chars) in [(1, "ab"), (2, "abc")] {
        let shown: String = codes(&second, number)
            .iter()
            .map(|c| map[c].as_str())
            .collect();
        assert_eq!(shown, chars);
    }
    // The same set — the font objects are not rewritten (the file bytes grow only by the page).
    put(&mut draw, &mut doc, info.id, "cab").unwrap();
    let (_, third) = reopen(&doc);
    assert_eq!(
        name_of(&font_sets(&third)[0].type0.1, b"BaseFont"),
        tag_after
    );
    // Two subsets of different fonts — different tags.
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

/// The embedding rights by editing `OS/2.fsType` of a copy of `pdfetest-sans.ttf` (`OS/2` version
/// 3).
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
    // The ban (0x0002): `canvas.text` writes the same operators as `text_outlined`.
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
    // 0x0100: the whole font, CID = the original number, no tag; the program once, `/W` and
    // `ToUnicode` are rewritten by the used glyphs.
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
    assert!(!base.contains('+'), "no tag: {base}");
    put(&mut draw, &mut doc, info.id, "Яc").unwrap();
    let (_, second) = reopen(&doc);
    let after = &font_sets(&second)[0];
    assert_eq!(after.file, before.file);
    assert_eq!(data(&second, after.file), program, "same program");
    assert_eq!(name_of(&after.type0.1, b"BaseFont"), base);
    let map = to_unicode(&data(&second, after.to_unicode));
    let shown: String = map.values().map(String::as_str).collect();
    let mut want: Vec<char> = "abЯc".chars().collect();
    want.sort_by_key(|ch| {
        // CID = the original glyph number: the `ToUnicode` order is by number.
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

/// `pdfetest-sans.ttf` with a format 12 `cmap` (3,10): the same characters 0x20–0x7E and Cyrillic,
/// NBSP is the space glyph, U+1F600 is the glyph `A`.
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
    // NBSP in the first commit, space (the same glyph) in the second: the same set, `ToUnicode` is
    // rewritten with the space code, the warning `draw.tounicode_shared`.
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
    assert_eq!(data(&doc, set.file), program, "same set — same program");
    let map = to_unicode(&data(&doc, set.to_unicode));
    assert_eq!(map.values().cloned().collect::<String>(), "a b");
    // The call order does not matter: first space, then NBSP — the same `ToUnicode`.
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

/// A run of commits: strings by pages; `fail` is the commit line with a fake failure (inserted
/// before the page with this number), `discard` is a discarded drawing.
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
            assert_eq!(saved(&doc), before, "the document is as before");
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
    assert_eq!(run_pages(&pages, None, true), clean, "discarded drawing");
}

#[test]
fn numbers_follow_commit_order() {
    // `pages()` with three drawings and a form XObject assembled before them: the glyph numbers
    // follow the commit order, not the assembly order.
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
    // 16,383 codes per `Tj` (a content string ≤ 32,767 bytes, Annex C).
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
    // `dots.ttf` is an outline bomb (S1-18): the glyph 'A' is 4,000 one-point contours
    // (`ifpdf-font/tests/fixtures/README.md`); 300 such glyphs are more than 2²⁰ segments.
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
    // 200 truncations of each fixture font: an error or success, but not a panic.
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

/// A font with a chain of composite glyphs from the glyph `A` of depth `depth` (the others empty).
fn chain(depth: usize) -> Arc<[u8]> {
    let font = fixture("pdfetest-sans.ttf");
    let glyphs = usize::from(sfnt::num_glyphs(&font));
    let start = 34; // `A` in `pdfetest-sans.ttf`
    let mut list = vec![Vec::new(); glyphs];
    for (gid, glyph) in list.iter_mut().enumerate().skip(start).take(depth) {
        *glyph = sfnt::composite(&[(gid + 1) as u16]);
    }
    Arc::from(sfnt::with_glyphs(&font, &list))
}

#[test]
fn composite_depth_refused_at_measure() {
    // Re-review of the edits of part 2, item 4: the depth of a composite glyph is checked before
    // FreeType loads and in `measure`, without a commit: 16 — a width, 17 — `Limit`.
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
            (_, other) => panic!("depth {depth}: {other:?}"),
        }
    }
}

#[test]
fn outlined_glyph_loaded_once_per_call() {
    // Re-review of the edits of part 2, item 3: text as curves loads a glyph outline once per call
    // — 'AAAB' gives two FreeType loads (A and B), 'AAAA' in a new call — one more.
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
    // A chain of depth `composite_depth` — passes, one deeper — `Limit`; the document is as before.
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
            (_, other) => panic!("depth {depth}: {other:?}"),
        }
    }
    // 10⁵ component references in one glyph — `Limit` `composite_refs` (2¹⁶).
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

/// The document bytes or empty if there is nothing to write (no pages).
fn saved_or_empty(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .map(|saved| saved.bytes.to_vec())
        .unwrap_or_default()
}

#[test]
fn same_tag_gets_next_from_hash() {
    // §9.6.4: different subsets — different tags. A fake tag for all fonts: the second subset takes
    // the next tag from the hash with a counter.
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

/// `pdfetest-sans.ttf` with a 'fan' of composites from the glyph `root` ('A' — 34, 'H' — 41): level
/// i refers `fans[i]` times to a glyph of level i + 1, the last level is empty; the other glyphs
/// are empty.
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

/// The expanded number of references of a 'fan': E = Σ (1 + E(c)), bottom up.
fn expanded(fans: &[usize]) -> usize {
    fans.iter()
        .rev()
        .fold(0, |below, count| count * (1 + below))
}

#[test]
fn expanded_refs_by_formula() {
    // Diff review of part 2, item 1: FreeType expands a composite glyph without remembering; the
    // limit is by the expanded number of references, not by unique ones.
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
                (_, other) => panic!("{label}, limit {most}: {other:?}"),
            }
        }
    }
}

#[test]
fn fan_bomb_refused_fast() {
    // 30⁴: 120 unique references, 837,930 expanded — a refusal before FreeType loads.
    let fans = [30, 30, 30, 30];
    assert!(expanded(&fans) > DrawLimits::default().composite_refs);
    // The time is the least of `cpu_time::ROUNDS` thread-CPU samples (brief S1-152): one
    // wall-clock sample also measures the load of the machine. Each sample has its own `Draw`; the refusals run on the calling
    // thread.
    let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let mut draw = draw();
        let info = draw.font(fan(&fans), 0).unwrap();
        let (spent, ()) = cpu_time::spent(|| {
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
        });
        spent
    });
    assert!(elapsed < std::time::Duration::from_secs(1));
}

#[test]
fn whole_font_and_cap_height_glyphs_checked() {
    // The output check loads each glyph of the subset (`Whole` — the whole font), `CapHeight` — the
    // glyph 'H': the expanded composites are checked there too (item 1). A fan 8⁴ at a limit below
    // 4,680; the text is 'I' (an empty glyph, not a composite).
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
    // Diff review of part 2, item 2: the version 0 `OS/2` of old Apple fonts is 68 bytes (up to
    // `usLastCharIndex`); the embedding rights are in it.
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
    // A short table — the metrics from `hhea`, the font is embedded.
    let info = draw.font(short(0x0000), 0).unwrap();
    let mut doc = new_doc();
    put(&mut draw, &mut doc, info.id, "Hello").unwrap();
}

#[test]
fn font_license_once_per_commit() {
    // Diff review of part 2, item 7 (R19): `draw.font_license` is one per font in a commit, however
    // many drawings and groups use it.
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
    // The next commit warns again — one.
    let next = drawing(&mut draw);
    let committed = draw.page(&mut doc, &page(), next).unwrap();
    let codes: Vec<&str> = committed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["draw.font_license"]);
}

#[test]
fn descriptor_flags_by_latin_set() {
    // Diff review of part 2, item 14 (Table 123): Nonsymbolic (bit 6, 32) — the font has all Latin
    // A…Z, otherwise Symbolic (bit 3, 4); the bits exclude each other.
    let base = fixture("pdfetest-sans.ttf");
    let only_h = sfnt::replace(
        &base,
        b"cmap",
        Some(sfnt::cmap12(&BTreeMap::from([(u32::from('H'), 41u16)]))),
    );
    for (label, font, latin) in [("A…Z", base, true), ("only H", Arc::from(only_h), false)] {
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

/// The abscissas of the start points `m` of the drawing content in order.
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
    // Diff review of part 2, item 5 (R16, R19, A7): `Tc` = `char_spacing`; `measure` = Σ `/W` ×
    // size/1000 + n × `char_spacing`; for curves the i-th glyph is shifted by i × `char_spacing`
    // against a run without spacing.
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
    // Curves: the same outlines, the shift of the i-th glyph is i × spacing.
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
            "m #{j}: {a} → {b}, shift {shift}"
        );
    }
}
