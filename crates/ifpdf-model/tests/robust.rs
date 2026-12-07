//! A4: замена каждого байта входа на `0x00`, `0x20`, `(`, `9` — `open` и все вызовы
//! модели завершаются без паники (принцип 7).
mod common;

use common::cases::cases;
use common::{MARK, build, objects, run, stream};

/// Аннотации с `/AP` и состояниями: флажок `/AP /N << /On /Off >>` с `/AS`.
fn appearance_states() -> Vec<u8> {
    let on = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
        "0 1 0 0 k 0 0 20 20 re f",
    );
    let off = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
        "0 0 1 0 k 0 0 20 20 re f",
    );
    let mut list = objects(&[
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R] >> >>",
        ),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> /Contents 4 0 R /Annots [5 0 R 8 0 R] >>",
        ),
        (
            5,
            "<< /Type /Annot /Subtype /Widget /FT /Btn /T (c) /F 4 /Rect [10 10 30 30] /AS /On /AP << /N << /On 6 0 R /Off 7 0 R >> >> >>",
        ),
        (
            8,
            "<< /Type /Annot /Subtype /Square /F 4 /Rect [50 10 70 30] /AP << /N 6 0 R >> >>",
        ),
    ]);
    list.push((4, stream("", MARK)));
    list.push((6, on));
    list.push((7, off));
    build("1.7", &list, "", &[])
}

/// Прямые словари в `/Kids` и повтор страницы с равными атрибутами.
fn direct_and_repeated() -> Vec<u8> {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 3 /Kids [<< /Type /Page /Parent 2 0 R /Contents 4 0 R >> 3 0 R 3 0 R] /MediaBox [0 0 200 100] /Resources << >> >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Rotate 90 /Contents 4 0 R >>",
        ),
    ]);
    list.push((4, stream("", MARK)));
    build("1.7", &list, "", &[])
}

#[test]
fn every_byte_replaced_does_not_panic() {
    let all = cases();
    let named = |name: &str| {
        all.iter()
            .find(|case| case.name == name)
            .map(|case| case.bytes.clone())
            .unwrap()
    };
    let inputs = [
        ("inherit", named("inherit")),
        ("oc_as_print", named("oc_as_print")),
        ("appearance_states", appearance_states()),
        ("direct_and_repeated", direct_and_repeated()),
    ];
    // Входы открываются целыми: иначе замены проверяли бы только `File::open`.
    for (name, bytes) in &inputs {
        let (outcome, document) = run(bytes);
        assert!(document.is_some(), "{name}: {}", outcome.summary());
    }
    let mut runs = 0;
    for (name, bytes) in &inputs {
        for at in 0..bytes.len() {
            for byte in [0x00, 0x20, b'(', b'9'] {
                let mut mutated = bytes.clone();
                mutated[at] = byte;
                let result = std::panic::catch_unwind(|| run(&mutated));
                assert!(result.is_ok(), "{name}: байт {at} → {byte:#04x}");
                runs += 1;
            }
        }
    }
    eprintln!("A4: {runs} прогонов без паники");
    assert!(runs > 10_000, "{runs}");
}
