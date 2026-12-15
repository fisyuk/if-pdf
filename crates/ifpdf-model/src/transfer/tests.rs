//! Transfer unit tests: a walk panic rolls back the target, the map as before (A2 'rollback'; the
//! `cfg(test)` hook is not visible from `tests/`).
use ifpdf_cos::testing::flat;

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
