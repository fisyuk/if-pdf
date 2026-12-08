//! Font programs (R5; A3 'Programs'): bounds, an identity FontMatrix in CFF and Type 1, a bare CFF
//! from OpenType, the Reserved Font Name of the fixtures (R15).

use super::{face, fixture, library};
use crate::cff::{self, build_index, parse_dict, read_index};
use crate::program::{DEFAULT_MATRIX, Fault, Format, Key, prepare};
use crate::{sfnt, type1};

const CFF_FIXTURES: [&str; 3] = ["cff-nomatrix.cff", "type1c-2048.cff", "cid-fdarray.cff"];

/// Top DICT entries: operator → operand values.
fn top(data: &[u8]) -> Vec<(u16, Vec<f64>)> {
    let p = cff::parse(data).unwrap();
    p.entries
        .iter()
        .map(|e| (e.op, e.operands.iter().map(|o| o.value).collect()))
        .collect()
}

fn value(entries: &[(u16, Vec<f64>)], op: u16) -> Option<Vec<f64>> {
    entries
        .iter()
        .find(|(o, _)| *o == op)
        .map(|(_, v)| v.clone())
}

/// The bytes of a structure at an offset: a whole INDEX or `len` bytes.
fn at(data: &[u8], off: usize, len: Option<usize>) -> Vec<u8> {
    match len {
        Some(len) => data[off..off + len].to_vec(),
        None => data[off..read_index(data, off).unwrap().end].to_vec(),
    }
}

/// Every shifted offset of the new Top DICT and FDArray points to the same bytes as the old one;
/// other entries and the FontMatrix of the sub-fonts are the same; the Top DICT's FontMatrix is
/// identity; FreeType sees upem 1 and the same glyphs.
fn check_normalized(orig: &[u8]) {
    let n = cff::normalize(orig).unwrap();
    let (old, new) = (top(orig), top(&n.bytes));
    assert_eq!(value(&new, 1207), Some(vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
    for (op, values) in &old {
        if *op == 1207 {
            continue;
        }
        let now = value(&new, *op).unwrap_or_else(|| panic!("no operator {op}"));
        let off = |v: &[f64]| *v.last().unwrap() as usize;
        match op {
            15 if values[0] <= 2.0 => assert_eq!(&now, values, "charset 0–2 does not shift"),
            16 if values[0] <= 1.0 => assert_eq!(&now, values, "Encoding 0–1 does not shift"),
            15 | 16 | 1237 => assert_eq!(
                at(orig, off(values), Some(16)),
                at(&n.bytes, off(&now), Some(16))
            ),
            17 => assert_eq!(at(orig, off(values), None), at(&n.bytes, off(&now), None)),
            18 => {
                assert_eq!(values[0], now[0]);
                let size = values[0] as usize;
                assert_eq!(
                    at(orig, off(values), Some(size)),
                    at(&n.bytes, off(&now), Some(size))
                );
            }
            1236 => {
                let (o, w) = (
                    read_index(orig, off(values)).unwrap(),
                    read_index(&n.bytes, off(&now)).unwrap(),
                );
                assert_eq!(o.items.len(), w.items.len());
                for (&(s0, t0), &(s1, t1)) in o.items.iter().zip(&w.items) {
                    let d0 = parse_dict(orig, s0, t0).unwrap();
                    let d1 = parse_dict(&n.bytes, s1, t1).unwrap();
                    for (e0, e1) in d0.iter().zip(&d1) {
                        assert_eq!(e0.op, e1.op);
                        let v0: Vec<f64> = e0.operands.iter().map(|o| o.value).collect();
                        let v1: Vec<f64> = e1.operands.iter().map(|o| o.value).collect();
                        if e0.op == 18 {
                            let size = v0[0] as usize;
                            assert_eq!(
                                at(orig, v0[1] as usize, Some(size)),
                                at(&n.bytes, v1[1] as usize, Some(size)),
                                "the subfont's Private is shifted"
                            );
                        } else {
                            assert_eq!(
                                v0, v1,
                                "the subfont's FontMatrix and the rest do not change"
                            );
                        }
                    }
                }
            }
            _ => assert_eq!(&now, values, "operator {op}"),
        }
    }
    let lib = library();
    let (a, b) = (face(&lib, orig), face(&lib, &n.bytes));
    assert_eq!(b.units_per_em(), 1);
    assert_eq!(a.num_glyphs(), b.num_glyphs());
}

#[test]
fn cff_fontmatrix_rules() {
    for name in CFF_FIXTURES {
        check_normalized(&fixture(name));
    }
    let n = cff::normalize(&fixture("type1c-2048.cff")).unwrap();
    assert_eq!(n.matrix, [1.0 / 2048.0, 0.0, 0.0, 1.0 / 2048.0, 0.0, 0.0]);
    let n = cff::normalize(&fixture("cff-nomatrix.cff")).unwrap();
    assert_eq!(n.matrix, DEFAULT_MATRIX);
    assert!(cff::normalize(&fixture("cid-fdarray.cff")).unwrap().cid);
}

/// A minimal CFF: built-in `charset` and `Encoding`, two glyphs.
fn tiny_cff(charset: u8, encoding: u8, names: usize, charstrings_at: Option<i32>) -> Vec<u8> {
    let name_index = build_index(&vec![b"T".to_vec(); names]);
    let top_len = 2 + 2 + 6 + 7;
    let top_index_len = 3 + 2 + top_len;
    let header = 4;
    let strings_at = header + name_index.len() + top_index_len;
    let cs_at = strings_at + 4;
    let charstrings = build_index(&[vec![14], vec![14]]);
    let private_at = cs_at + charstrings.len();
    let private = vec![139, 21];
    let int5 = |v: i32| {
        let b = v.to_be_bytes();
        [29, b[0], b[1], b[2], b[3]]
    };
    let mut dict = vec![139 + charset, 15, 139 + encoding, 16];
    dict.extend_from_slice(&int5(charstrings_at.unwrap_or(cs_at as i32)));
    dict.push(17);
    dict.push(139 + private.len() as u8);
    dict.extend_from_slice(&int5(private_at as i32));
    dict.push(18);
    assert_eq!(dict.len(), top_len);
    let mut out = vec![1, 0, 4, 1];
    out.extend_from_slice(&name_index);
    out.extend_from_slice(&build_index(&[dict]));
    assert_eq!(out.len(), strings_at);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&charstrings);
    out.extend_from_slice(&private);
    out
}

#[test]
fn cff_builtin_tables_and_refusals() {
    for (charset, encoding) in [(0, 0), (1, 1), (2, 0)] {
        let data = tiny_cff(charset, encoding, 1, None);
        check_normalized(&data);
        let new = top(&cff::normalize(&data).unwrap().bytes);
        assert_eq!(value(&new, 15), Some(vec![f64::from(charset)]));
        assert_eq!(value(&new, 16), Some(vec![f64::from(encoding)]));
    }
    let mut cff2 = tiny_cff(0, 0, 1, None);
    cff2[0] = 2;
    assert_eq!(cff::normalize(&cff2).err(), Some(Fault::Later("CFF2")));
    assert!(
        matches!(
            cff::normalize(&tiny_cff(0, 0, 2, None)),
            Err(Fault::Later(_))
        ),
        "several fonts"
    );
    assert!(
        matches!(
            cff::normalize(&tiny_cff(0, 0, 1, Some(1))),
            Err(Fault::Broken(_))
        ),
        "offset into the header"
    );
    let data = tiny_cff(0, 0, 1, None);
    assert!(
        matches!(
            cff::normalize(&data[..data.len() - 3]),
            Err(Fault::Broken(_))
        ),
        "truncated"
    );
    let mut bad = data.clone();
    bad[3] = 5;
    assert!(
        matches!(cff::normalize(&bad), Err(Fault::Broken(_))),
        "offSize of the header"
    );
}

/// A bare CFF from OpenType: FreeType sees upem 1 (R5, Z7); CID-keyed too.
#[test]
fn opentype_cff_is_extracted() {
    let lib = library();
    for name in ["otf-cff.otf", "otf-cid.otf"] {
        let p = prepare(&fixture(name), Key::FontFile3OpenType).unwrap();
        assert_eq!(p.format, Format::Cff);
        assert!(!p.mismatch);
        assert_eq!(face(&lib, &p.bytes).units_per_em(), 1, "{name}");
        assert!(
            face(&lib, &fixture(name)).units_per_em() > 1,
            "the wrapper would give the head upem"
        );
    }
    assert!(
        prepare(&fixture("otf-cid.otf"), Key::FontFile3OpenType)
            .unwrap()
            .cid
    );
}

fn encrypt(plain: &[u8]) -> Vec<u8> {
    let mut r: u16 = 55665;
    plain
        .iter()
        .map(|&p| {
            let c = p ^ (r >> 8) as u8;
            r = (u16::from(c).wrapping_add(r))
                .wrapping_mul(52845)
                .wrapping_add(22719);
            c
        })
        .collect()
}

fn pfb(clear: &[u8], cipher: &[u8]) -> Vec<u8> {
    let mut out = vec![0x80, 1];
    out.extend_from_slice(&(clear.len() as u32).to_le_bytes());
    out.extend_from_slice(clear);
    out.extend_from_slice(&[0x80, 2]);
    out.extend_from_slice(&(cipher.len() as u32).to_le_bytes());
    out.extend_from_slice(cipher);
    out.extend_from_slice(&[0x80, 3]);
    out
}

/// The clear-text and encrypted parts of the fixture PFB.
fn parts(data: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let len = |at: usize| u32::from_le_bytes(data[at + 2..at + 6].try_into().unwrap()) as usize;
    let l1 = len(0);
    let clear = data[6..6 + l1].to_vec();
    let l2 = len(6 + l1);
    (clear, data[12 + l1..12 + l1 + l2].to_vec())
}

#[test]
fn type1_fontmatrix_rules() {
    let lib = library();
    let t1 = fixture("t1.pfb");
    let n = type1::normalize(&t1).unwrap();
    assert_eq!(n.matrix, DEFAULT_MATRIX);
    assert_eq!(face(&lib, &t1).units_per_em(), 1000);
    let f = face(&lib, &n.bytes);
    assert_eq!(f.units_per_em(), 1, "identity FontMatrix");
    assert_eq!(f.num_glyphs(), face(&lib, &t1).num_glyphs());
    let n = type1::normalize(&fixture("t1-matrix.pfb")).unwrap();
    assert_eq!(n.matrix, [0.0005, 0.0, 0.0001, 0.0005, 0.0, 0.0]);
    assert_eq!(face(&lib, &n.bytes).units_per_em(), 1);

    // Without the key — an insertion; the same result for FreeType.
    let (clear, cipher) = parts(&t1);
    let text = String::from_utf8(clear.clone()).unwrap();
    let start = text.find("/FontMatrix").unwrap();
    let end = start + text[start..].find("def").unwrap() + 3;
    let without = format!("{}{}", &text[..start], &text[end..]);
    let n = type1::normalize(&pfb(without.as_bytes(), &cipher)).unwrap();
    assert_eq!(n.matrix, DEFAULT_MATRIX);
    assert_eq!(face(&lib, &n.bytes).units_per_em(), 1);

    // A FontMatrix in the encrypted part — Later; broken ones — Broken.
    let mut plain =
        b"\0\0\0\0dup /Private 8 dict dup begin /FontMatrix [0.001 0 0 0.001 0 0] def".to_vec();
    plain.extend_from_slice(b" end");
    assert_eq!(
        type1::normalize(&pfb(without.as_bytes(), &encrypt(&plain))).err(),
        Some(Fault::Later("FontMatrix in the encrypted part of Type 1"))
    );
    assert!(
        matches!(
            type1::normalize(&pfb(b"%!PS-AdobeFont-1.0: T\n/FontName /T def\n", &cipher)),
            Err(Fault::Broken(_))
        ),
        "no eexec"
    );
    assert!(
        matches!(
            type1::normalize(&pfb(&clear, &cipher[..3])),
            Err(Fault::Broken(_))
        ),
        "shorter than 4 bytes"
    );
    assert!(
        matches!(type1::normalize(&t1[..t1.len() / 2]), Err(Fault::Broken(_))),
        "a segment past the end"
    );
    let mut paint = text.replace("/FontName", "/PaintType 2 def\n/FontName");
    paint.push('\n');
    assert_eq!(
        type1::normalize(&pfb(paint.as_bytes(), &cipher)).err(),
        Some(Fault::Later("PaintType ≠ 0"))
    );
}

/// Broken TrueTypes (181–183) — `Broken`; truncated `hmtx` — not; a TrueType under `FontFile` — a
/// TrueType with a mismatch (184).
#[test]
fn truetype_bounds() {
    let ls = fixture("pdfetest-sans.ttf");
    assert!(prepare(&ls, Key::FontFile2).is_ok());
    assert!(
        matches!(
            prepare(&ls[..ls.len() / 3], Key::FontFile2),
            Err(Fault::Broken(_))
        ),
        "truncated to a third"
    );
    assert!(
        matches!(
            prepare(&vec![b'x'; 4096], Key::FontFile2),
            Err(Fault::Broken(_))
        ),
        "garbage"
    );
    assert!(
        matches!(prepare(&[], Key::FontFile2), Err(Fault::Broken(_))),
        "empty"
    );
    // An hmtx record longer than the file — FreeType tolerates it, and so do we.
    let mut long = ls.clone();
    let (off, _) = sfnt::table(&ls, b"hmtx").unwrap().unwrap();
    let num = u16::from_be_bytes([ls[4], ls[5]]) as usize;
    let rec = (0..num)
        .map(|i| 12 + 16 * i)
        .find(|&r| &ls[r..r + 4] == b"hmtx")
        .unwrap();
    long[rec + 12..rec + 16].copy_from_slice(&((ls.len() - off + 4096) as u32).to_be_bytes());
    assert!(prepare(&long, Key::FontFile2).is_ok());
    let p = prepare(&ls, Key::FontFile).unwrap();
    assert_eq!((p.format, p.mismatch), (Format::TrueType, true));
}

/// Reserved Font Name: the derivatives have no 'Liberation', 'Arimo', 'Tinos', 'Cousine' (the
/// `name` table except ID 0, 7, 13, 14; Type 1 and CFF names).
#[test]
fn fixtures_have_no_reserved_names() {
    let sums = String::from_utf8(fixture("SHA256SUMS")).unwrap();
    let reserved = ["liberation", "arimo", "tinos", "cousine"];
    let check = |what: &str, bytes: &[u8]| {
        let text: String = bytes
            .iter()
            .filter(|&&b| b != 0)
            .map(|&b| char::from(b))
            .collect();
        let lower = text.to_lowercase();
        for r in reserved {
            assert!(!lower.contains(r), "{what}: {text}");
        }
    };
    let mut files = 0;
    for line in sums.lines() {
        let name = line.split_whitespace().last().unwrap();
        let data = fixture(name);
        files += 1;
        if name.ends_with(".ttf") || name.ends_with(".otf") {
            for (id, s) in sfnt::names(&data).unwrap() {
                check(&format!("{name} name {id}"), &s);
            }
        }
        if name.ends_with(".otf") {
            for s in cff::names(&sfnt::extract_cff(&data).unwrap()).unwrap() {
                check(name, &s);
            }
        }
        if name.ends_with(".cff") {
            for s in cff::names(&data).unwrap() {
                check(name, &s);
            }
        }
        if name.ends_with(".pfb") {
            let names = type1::names(&data);
            assert!(!names.is_empty());
            for s in names {
                check(name, &s);
            }
        }
    }
    assert_eq!(files, 25);
}
