//! Одни байты на всех машинах и сборках (бриф S1-25, A11, Р16): SHA-256 выходов
//! фиксированной синтетики равны записанным здесь. Проверяется при
//! `cargo test -p ifpdf-cos` и при `cargo test --workspace` (у `flate2` в графе
//! workspace — другой набор фич) на macOS, Linux и Windows. Расхождение — остановка
//! (Р16); обновление `flate2`, `zlib-rs`, `libz-rs-sys`, `miniz_oxide`, `png`, `hayro-*`
//! пересчитывает эти хеши тем же коммитом.
use ifpdf_cos::testing::{Builder, RED, Row, object_stream};
use ifpdf_cos::{
    Bytes, Dict, File, Layout, Limits, Name, ObjId, Object, Put, SaveOptions, Store, StreamData,
};
use sha2::{Digest, Sha256};

/// Вход: таблица с каталогом, страницей и словарём; `/ObjStm` с двумя членами.
fn input() -> Vec<u8> {
    let mut builder = Builder::new("1.6");
    let mut rows = builder.base(RED);
    let five = builder.obj(5, 0, b"<< /Golden (S1-25) /Values [1 2.5 -3 /N] >>");
    rows.push((5, Row::At(five, 0)));
    let six = builder.obj(
        6,
        0,
        &object_stream(&[(7, b"<< /Seven 7 >>"), (8, b"[8 (eight)]")]),
    );
    rows.push((6, Row::At(six, 0)));
    rows.push((7, Row::Packed(6, 0)));
    rows.push((8, Row::Packed(6, 1)));
    let xref = builder.stream(9, &rows, "/Size 10 /Root 1 0 R", true);
    builder.startxref(xref);
    builder.0
}

/// Правка: новый поток `Plain` содержимого страницы, ключ в каталоге, свободный 8.
/// Поток — от 64 КиБ: сжатие проходит окно Flate в 32 КиБ (RFC 1951 §2), а не
/// укладывается в него.
fn edited() -> Store {
    let file = File::open(Bytes::from(input()), &Limits::default()).unwrap();
    let mut store = Store::from_file(file);
    let content = (0..4000)
        .map(|index| {
            format!(
                "{} {} m {} {} l S\n",
                index,
                index * 2,
                index * 3,
                index % 7
            )
        })
        .collect::<String>();
    assert!(content.len() >= 64 * 1024, "{}", content.len());
    let stream = store
        .add(Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(content.into_bytes())),
        })
        .unwrap();
    store
        .edit(ObjId::new(3, 0), |put| {
            let Put::Object(Object::Dict(dict)) = put else {
                panic!()
            };
            dict.insert(Name::new("Contents"), Object::Ref(stream));
            Ok(())
        })
        .unwrap();
    store
        .edit(ObjId::new(1, 0), |put| {
            let Put::Object(Object::Dict(dict)) = put else {
                panic!()
            };
            dict.insert(Name::new("Golden"), Object::Bool(true));
            Ok(())
        })
        .unwrap();
    store.free(ObjId::new(8, 0)).unwrap();
    store
}

fn hash(options: &SaveOptions) -> String {
    let saved = edited().save(options).unwrap();
    Sha256::digest(&*saved.bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn classic_output_bytes_are_fixed() {
    let options = SaveOptions {
        layout: Layout::Classic,
        ..SaveOptions::default()
    };
    assert_eq!(
        hash(&options),
        "b98ed5f80803690b0484aed77787275791a42399dc5b7543dd953d790fc414d1"
    );
}

#[test]
fn compact_output_bytes_are_fixed() {
    let options = SaveOptions {
        layout: Layout::Compact,
        ..SaveOptions::default()
    };
    assert_eq!(
        hash(&options),
        "d34d0355c47c681cf0fa95137cb5d7642fca55fdf55f44e0b4fe44d5f3c3fd06"
    );
}
