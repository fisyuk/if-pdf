//! Check A4: truncation to every length and replacement of every byte by `0x00`, `0x20`, `(`, `9` —
//! `open`, `get` of every live entry and `decode` of every stream finish without a panic (principle
//! 7).
use super::*;

/// Everything that can be done with a file, without checking the outcome; `true` — the file opened.
fn exercise(bytes: Vec<u8>) -> bool {
    let Ok(file) = File::open(Bytes::from(bytes), &Limits::default()) else {
        return false;
    };
    let ids = file
        .index()
        .entries
        .iter()
        .filter_map(|(&number, entry)| match entry {
            Entry::Direct { r#gen, .. } => Some(ObjId::new(number, *r#gen)),
            Entry::Packed { .. } => Some(ObjId::new(number, 0)),
            _ => None,
        })
        .collect::<Vec<_>>();
    for id in ids.iter().chain(&file.index().orphans) {
        let _ = file.raw(*id);
        let Ok(Some(parsed)) = file.get(*id) else {
            continue;
        };
        if let Body::Stream(stream) = &parsed.body {
            let _ = file.decode(stream, 1 << 20, &mut Work::new(1 << 24), |_| {});
        }
    }
    true
}

fn inputs() -> Vec<(&'static str, Vec<u8>)> {
    let classic = document(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        PAGES.to_vec(),
        page("4 0 R", "/Resources << /ExtGState << /G 5 0 R >> >>"),
        stream_object(&zlib(b"1 0 0 rg 0 0 40 40 re f"), "/Filter /FlateDecode"),
        b"<< /Type /ExtGState /ca 0.5 /K (a\\)b) /H <4142> /N [1.5 -2 /A#20B] >>".to_vec(),
    ]);
    let (packed, _) = super::chain::make_pdf(0, false, "");
    let mut file = Builder(super::chain::hybrid_update("1.5", "/Root 1 0 R"));
    let text = String::from_utf8_lossy(&file.0).into_owned();
    let tail = text.rsplit("startxref\n").next().unwrap();
    let previous = tail.lines().next().unwrap().parse::<usize>().unwrap();
    let green = file.obj(4, 0, &paint(GREEN));
    let update = file.table(
        &[(4, Row::At(green, 0))],
        &format!("/Size 6 /Root 1 0 R /Prev {previous}"),
    );
    file.startxref(update);
    vec![("classic", classic), ("objstm", packed), ("hybrid", file.0)]
}

#[test]
fn truncated_and_mutated_inputs_do_not_panic() {
    for (name, input) in inputs() {
        // The input opens whole: otherwise the mutations would check only a refusal.
        let file = open(&input).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(!file.index().entries.is_empty());
        let mut opened = 0;
        for length in 0..=input.len() {
            opened += usize::from(exercise(input.get(..length).unwrap().to_vec()));
        }
        // Truncations in the tail after the number of `startxref` open (`pdf.eof`), and for a chain
        // also the earlier revisions with their `startxref`.
        assert!(opened > b"\n%%EOF\n".len(), "{name}: {opened}");
        let mut opened = 0;
        for index in 0..input.len() {
            for byte in [0x00, 0x20, b'(', b'9'] {
                let mut mutated = input.clone();
                mutated[index] = byte;
                opened += usize::from(exercise(mutated));
            }
        }
        // A replacement inside data and strings does not break the file: part of the mutations
        // open.
        assert!(
            opened > input.len() / 4,
            "{name}: {opened} of {}",
            4 * input.len()
        );
    }
}
