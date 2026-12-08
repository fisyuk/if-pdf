//! Bombs of the edit (brief S1-45, G2 with the report, G4; S1-46, R3 — API). `#[ignore]`, release,
//! one at a time under `/usr/bin/time -l`: `cargo test --release -p ifpdf-output-intent --test
//! bombs -- --ignored --exact <name> --nocapture`. Time and peak RSS — in `measurements.md`.
mod common;

use std::time::Instant;

use common::{data, error, pdf, replace, run, srgb, stream, titled};
use ifpdf_output_intent::{Info, Intent, edit};

/// G2: 99,990 indirect dictionaries (the xref limit is 100,000 entries) with one profile — the
/// edit, the write and the report (`ifpdf_info::output_intents`) are linear.
#[test]
#[ignore]
fn hundred_thousand_intents_with_report() {
    // The default xref entry limit is 100,000 (`ifpdf_cos::Limits::entries`): 99,990 intents and 5
    // own entries — the largest input the model opens.
    const COUNT: usize = 99_990;
    let profile = 4 + COUNT;
    let mut objects: Vec<Vec<u8>> = (0..COUNT)
        .map(|_| {
            format!(
                "<< /Type /OutputIntent /S /GTS_PDFA1 /OutputConditionIdentifier (Custom) \
                 /Info (x) /DestOutputProfile {profile} 0 R >>"
            )
            .into_bytes()
        })
        .collect();
    objects.push(stream("/N 3", &srgb()));
    let refs: Vec<String> = (0..COUNT)
        .map(|index| format!("{} 0 R", 4 + index))
        .collect();
    let input = pdf(&format!("/OutputIntents [{}] ", refs.join(" ")), &objects);
    let profile = srgb();
    let start = Instant::now();
    let edited = edit(input.clone(), &replace(titled(&profile, "sRGB"))).unwrap();
    let elapsed = start.elapsed();
    assert_eq!(edited.data.output_intents.len(), COUNT + 1);
    let report = serde_json::to_vec(&edited.data).unwrap();
    println!(
        "G2: {COUNT} intents — edit, write and report {elapsed:?}; input {} bytes, output {} \
         bytes, report {} bytes",
        input.len(),
        edited.bytes.len(),
        report.len()
    );
}

/// G3 with the report: 16 Flate bombs (decompressed — 64 MiB of zeros) and a 17th profile — the
/// edit, the write and the report (`ifpdf_info::output_intents` parses the intents' profiles
/// itself).
#[test]
#[ignore]
fn sixteen_flate_bombs_with_report() {
    use std::io::Write;
    let count = 17usize;
    let mut objects: Vec<Vec<u8>> = (0..count)
        .map(|index| {
            format!(
                "<< /Type /OutputIntent /S /GTS_PDFA1 /OutputConditionIdentifier (Custom) \
                 /Info (x) /DestOutputProfile {} 0 R >>",
                4 + count + index
            )
            .into_bytes()
        })
        .collect();
    for index in 0..count {
        if index < 16 {
            let mut data = vec![index as u8];
            data.extend_from_slice(&vec![0u8; 64 << 20]);
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&data).unwrap();
            objects.push(stream(
                "/N 3 /Filter /FlateDecode",
                &encoder.finish().unwrap(),
            ));
        } else {
            objects.push(stream("/N 3", &srgb()));
        }
    }
    let refs: Vec<String> = (0..count)
        .map(|index| format!("{} 0 R", 4 + index))
        .collect();
    let input = pdf(&format!("/OutputIntents [{}] ", refs.join(" ")), &objects);
    let profile = srgb();
    let start = Instant::now();
    let edited = edit(input.clone(), &replace(titled(&profile, "sRGB"))).unwrap();
    let elapsed = start.elapsed();
    assert_eq!(edited.data.output_intents.len(), count + 1);
    let mut codes: Vec<&str> = edited
        .warnings
        .iter()
        .map(|(code, _)| code.as_ref())
        .collect();
    codes.sort_unstable();
    codes.dedup();
    println!(
        "G3 with a report: input {} bytes; edit, write and report {elapsed:?}; warnings {}: \
         {codes:?}",
        input.len(),
        edited.warnings.len()
    );
}

/// G4: the intent strings at the boundary of 32,767 bytes after encoding — ASCII and UTF-16; one
/// byte more — `draw.intent`.
#[test]
#[ignore]
fn ticket_strings_at_the_limit() {
    let input = pdf("", &[]);
    let profile = srgb();
    let start = Instant::now();
    let ok = run(
        replace(Intent {
            condition: Some("a".repeat(32_767)),
            registry_name: Some("r".repeat(32_767)),
            ..titled(&profile, &"я".repeat(16_382))
        }),
        &input,
    );
    let intent = &data(&ok)["output_intents"][0];
    assert_eq!(intent["condition"].as_str().unwrap().len(), 32_767);
    assert_eq!(intent["info"].as_str().unwrap().chars().count(), 16_382);
    for intent in [
        Intent {
            condition: Some("a".repeat(32_768)),
            ..common::described(&profile)
        },
        Intent {
            info: Info::Text(Some("я".repeat(16_383))),
            ..common::described(&profile)
        },
    ] {
        assert_eq!(error(&run(replace(intent), &input)), "draw.intent");
    }
    println!("G4: {:?}", start.elapsed());
}
