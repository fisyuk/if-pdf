//! Transfer unit tests: a walk panic rolls back the target, the map as before (A2 'rollback'; the
//! `cfg(test)` hook is not visible from `tests/`).
use ifpdf_cos::testing::{ascii85, flat, zlib};

use super::form::PROFILE_READS;
use super::walk::PANIC_AT;
use super::*;
use crate::{Bytes, Limits, Version};

fn source() -> Document {
    let bytes = flat(
        "1.7",
        &[
            (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
            (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (
                3,
                0,
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] >>",
            ),
            (4, 0, b"<< /A 5 0 R /B 6 0 R >>"),
            (5, 0, b"<< /C 6 0 R >>"),
            (6, 0, b"[1 2 3]"),
        ],
    );
    Document::open(Bytes::from(bytes), &Limits::default()).unwrap()
}

fn target() -> Document {
    Document::new(Version { major: 1, minor: 7 }, &Limits::default()).unwrap()
}

/// A panic in the walk at the second object: the target as before, the next call gives the numbers
/// of a fresh registry.
#[test]
fn panic_in_walk_rolls_back_and_keeps_map() {
    let source = source();
    let mut fresh_target = target();
    let mut fresh = Transfer::new(&source);
    let expected = fresh
        .objects(&mut fresh_target, &[ObjId::new(4, 0)])
        .unwrap();

    let mut target = target();
    let before: Vec<ObjId> = target.store().changed().collect();
    let mut transfer = Transfer::new(&source);
    PANIC_AT.with(|cell| cell.set(Some(1)));
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        transfer.objects(&mut target, &[ObjId::new(4, 0)])
    }));
    PANIC_AT.with(|cell| cell.set(None));
    assert!(caught.is_err(), "the panic hook fired");
    assert_eq!(target.store().changed().collect::<Vec<_>>(), before);
    assert!(transfer.map.is_empty(), "the map is as before");
    let again = transfer.objects(&mut target, &[ObjId::new(4, 0)]).unwrap();
    assert_eq!(again.value, expected.value);
    assert_eq!(again.report, expected.report);
}

/// The call budget also charges a stream without filters (its `Work` does not charge): two
/// decompressions of 600 bytes out of 1,000 — the second is `Limit`.
#[test]
fn budget_charges_unfiltered_bytes() {
    let plain = ifpdf_cos::Stream {
        dict: ifpdf_cos::Dict::default(),
        data: Bytes::from(vec![b'x'; 600]).slice(0..600),
    };
    let doc = target();
    let mut budget = Budget::new(1000);
    let mut total = 0;
    budget
        .decode(&doc, &plain, |chunk| total += chunk.len())
        .unwrap();
    let error = budget
        .decode(&doc, &plain, |chunk| total += chunk.len())
        .unwrap_err();
    assert_eq!((error.kind, total), (ErrorKind::Limit, 600));
}

/// Zh-1 of the re-review of the edits of part 1: the group profile header is read once per
/// registry, not per call, and a chain `[/ASCII85Decode /FlateDecode]` with a body over 80 KB is
/// read quickly. Five pages on one profile — 2 MB after decompression with the source `file_bytes`
/// 1 MB, 100 KB of noise makes the compressed body larger than 64 KiB; one call per page: each form
/// XObject is isolated, the profile stream is read once.
#[test]
fn group_profile_header_once_per_registry() {
    const PAGES: u32 = 5;
    let mut data = vec![0u8; 2_000_000];
    data[16..20].copy_from_slice(b"RGB ");
    let mut state = 0x2545_f491u32;
    for byte in data.iter_mut().skip(128).take(100_000) {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *byte = state as u8;
    }
    let body = ascii85(&zlib(&data));
    assert!(body.len() > 80_000, "body {}", body.len());
    let mut profile = format!(
        "<< /N 3 /Filter [/ASCII85Decode /FlateDecode] /Length {} >>\nstream\n",
        body.len()
    )
    .into_bytes();
    profile.extend_from_slice(&body);
    profile.extend_from_slice(b"\nendstream");
    let kids: String = (0..PAGES).map(|k| format!("{} 0 R ", 10 + k)).collect();
    let tree = format!("<< /Type /Pages /Kids [{kids}] /Count {PAGES} >>");
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Group << /S /Transparency \
                /CS [/ICCBased 100 0 R] >> >>";
    let mut objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
        (2, 0, tree.as_bytes()),
        (100, 0, &profile),
    ];
    objects.extend((0..PAGES).map(|k| (10 + k, 0, page.as_bytes())));
    let limits = Limits {
        file_bytes: 1_000_000,
        ..Limits::default()
    };
    let source = Document::open(Bytes::from(flat("1.7", &objects)), &limits).unwrap();
    let mut target = target();
    let mut transfer = Transfer::new(&source);
    let options = FormOptions::new(FormGroup::Isolate);
    PROFILE_READS.with(|reads| reads.set(0));
    for page in 1..=PAGES as usize {
        let moved = transfer.forms(&mut target, &[page], &options).unwrap();
        assert_eq!(moved.value[0].isolated, Some(true), "page {page}");
    }
    assert_eq!(PROFILE_READS.with(std::cell::Cell::get), 1);
}
