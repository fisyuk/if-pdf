//! Косвенный объект: границы при открытии (таблица «Границы тел» брифа S1-10),
//! значение при чтении.
use super::*;
use crate::ErrorKind;

/// Граница объекта в начале `source` и рамка потока, если это поток.
fn open(source: &[u8], closing: Closing) -> Result<(Head, Option<Frame>), Error> {
    let head = scan(source, 0, source.len(), None, false)?;
    let frame = match head.kind {
        HeadKind::Plain { .. } => None,
        HeadKind::Stream {
            keyword,
            length: Length::Direct(length),
            ..
        } => Some(frame(
            source,
            &head,
            keyword,
            length,
            source.len(),
            closing,
        )?),
        HeadKind::Stream { .. } => panic!("косвенный /Length"),
    };
    Ok((head, frame))
}

/// Предупреждения границы объекта и рамки.
fn codes(source: &[u8], closing: Closing) -> Vec<&'static str> {
    let (head, frame) = open(source, closing).unwrap();
    head.warnings
        .iter()
        .chain(frame.iter().flat_map(|frame| &frame.warnings))
        .map(|warning| warning.code)
        .collect()
}

fn refused(source: &[u8], text: &str) -> Error {
    let error = open(source, Closing::Endobj).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed, "{source:?}");
    assert!(error.message.contains(text), "{source:?}: {error}");
    assert!(error.offset.is_some(), "{error}");
    error
}

fn stream(dict: &str, between: &[u8]) -> Vec<u8> {
    [format!("3 0 obj\n<< {dict} >>\nstream").as_bytes(), between].concat()
}

#[test]
fn plain_objects_accept_comments_and_obj_without_space() {
    // `3 0 obj<<` без пробела: `<` — разделитель (§7.2.2), случай 1.
    let source = b"3 0 obj<</A 1>>endobj";
    let (head, _) = open(source, Closing::Endobj).unwrap();
    assert_eq!(head.id, ObjId::new(3, 0));
    assert_eq!((head.start, head.value.clone()), (0, 7..15));
    assert!(matches!(head.kind, HeadKind::Plain { end: 21 }));
    // Комментарии между лексемами, CR в строке, нечётная hex-строка — случай 1.
    let source = b"3 0 obj % c\n<< /A (x\ry) /B <414> >> % d\nendobj";
    assert!(codes(source, Closing::Endobj).is_empty());
}

#[test]
fn broken_headers_and_offsets_are_refused() {
    // `3 0obj` — Ghostscript чинит xref: случай 3.
    refused(b"3 0obj<<>>endobj", "N G obj");
    refused(b"0 0 obj 1 endobj", "N G obj");
    refused(b"3 70000 obj 1 endobj", "N G obj");
    let source = b"3 1 obj 1 endobj";
    let error = scan(source, 0, source.len(), Some(ObjId::new(3, 0)), false).unwrap_err();
    assert!(error.message.contains("different number"), "{error}");
    // Смещение на пробельные или комментарий перед `N G obj` — случай 2.
    let source = b" % c\n 3 0 obj 1 endobj";
    let head = scan(source, 0, source.len(), None, true).unwrap();
    assert_eq!(head.start, 6);
    assert_eq!(
        head.warnings.iter().map(|w| w.code).collect::<Vec<_>>(),
        ["pdf.xref_offset"]
    );
    scan(source, 0, source.len(), None, false).unwrap_err();
    // Смещение внутрь объекта.
    scan(b"13 0 obj 1 endobj", 1, 17, Some(ObjId::new(13, 0)), true).unwrap_err();
}

#[test]
fn value_boundaries_are_checked_at_open() {
    refused(b"3 0 obj << /A [1 >> endobj", "unbalanced");
    refused(b"3 0 obj << /A 1 endobj", "no endobj");
    refused(b"3 0 obj 1 endobx\n4 0 obj 2 endobj", "no endobj");
    refused(b"3 0 obj 1", "no endobj");
    let error = refused(b"3 0 obj (abc endobj", "unclosed literal string");
    assert_eq!(error.offset, Some(8));
    refused(b"3 0 obj <41 endobj", "unclosed hexadecimal string");
    // Ошибки значений при открытии не видны.
    open(
        b"3 0 obj [1e0 /A#ZZ 99999999999999999999 { ] endobj",
        Closing::Endobj,
    )
    .unwrap();
}

#[test]
fn stream_frames_follow_the_table() {
    let (_, frame) = open(
        &stream("/Length 3", b"\nabc\nendstream\nendobj"),
        Closing::Endobj,
    )
    .unwrap();
    let frame = frame.unwrap();
    assert_eq!(frame.data.len(), 3);
    assert!(frame.warnings.is_empty());
    assert!(
        codes(
            &stream("/Length 3", b"\r\nabc\r\nendstream endobj"),
            Closing::Endobj
        )
        .is_empty()
    );
    // Нет EOL перед endstream, CR перед endstream — случай 1.
    assert!(
        codes(
            &stream("/Length 3", b"\nabcendstream\nendobj"),
            Closing::Endobj
        )
        .is_empty()
    );
    assert!(
        codes(
            &stream("/Length 3", b"\nabc\rendstream\nendobj"),
            Closing::Endobj
        )
        .is_empty()
    );
    // `stream`, пробел, LF; лишние пробельные перед endstream — случай 2.
    assert_eq!(
        codes(
            &stream("/Length 3", b" \nabc\nendstream\nendobj"),
            Closing::Endobj
        ),
        ["pdf.stream_keyword"]
    );
    assert_eq!(
        codes(
            &stream("/Length 3", b"\nabc\n\n endstream\nendobj"),
            Closing::Endobj
        ),
        ["pdf.stream_end"]
    );
    // `stream` и только CR; без EOL — случай 3.
    refused(
        &stream("/Length 3", b"\rabc\nendstream\nendobj"),
        "missing end-of-line",
    );
    refused(
        &stream("/Length 3", b" abc\nendstream\nendobj"),
        "missing end-of-line",
    );
    // `/Length` короче или длиннее — случай 3.
    refused(
        &stream("/Length 2", b"\nabc\nendstream\nendobj"),
        "/Length does not match",
    );
    refused(
        &stream("/Length 5", b"\nabc\nendstream\nendobj"),
        "/Length does not match",
    );
    refused(
        &stream("/Length 99", b"\nabc\nendstream\nendobj"),
        "/Length is beyond",
    );
    // Комментарий между endstream и endobj — пробельный (§7.2.4; S1-61, Т1); комментарий
    // съедает endobj до конца строки — нет endobj, случай 3.
    assert!(
        codes(
            &stream("/Length 3", b"\nabc\nendstream % c\nendobj"),
            Closing::Endobj
        )
        .is_empty()
    );
    refused(
        &stream("/Length 3", b"\nabc\nendstream % c endobj\n4 0 obj"),
        "no endobj",
    );
    refused(
        &stream("/Length 3", b"\nabc\nendstream\n4 0 obj"),
        "no endobj",
    );
    // У секции-потока xref нет endobj — случай 2.
    assert_eq!(
        codes(
            &stream("/Length 3", b"\nabc\nendstream\nstartxref"),
            Closing::Section
        ),
        ["pdf.endobj"]
    );
}

#[test]
fn length_is_the_first_top_level_entry() {
    let length =
        |dict: &str| match scan(&stream(dict, b"\n"), 0, 999, None, false).map(|head| head.kind) {
            Ok(HeadKind::Stream { length, .. }) => Ok(length),
            Ok(_) => panic!(),
            Err(error) => Err(error),
        };
    assert_eq!(length("/Length 3 /Length 5").unwrap(), Length::Direct(3));
    assert_eq!(
        length("/D << /Length 5 >> /Length 3").unwrap(),
        Length::Direct(3)
    );
    assert_eq!(length("/L#65ngth 4").unwrap(), Length::Direct(4));
    assert_eq!(
        length("/A [1 0 R] /Length 9 0 R").unwrap(),
        Length::Ref(ObjId::new(9, 0))
    );
    // Ошибки значений других ключей не мешают.
    assert_eq!(length("/A#ZZ 1e0 /Length 2").unwrap(), Length::Direct(2));
    for broken in [
        "",
        "/Length -1",
        "/Length 1.0",
        "/Length /X",
        "/Length 1 70000 R",
    ] {
        // Ошибка — при рамке (S1-61, Р4): с видом `length` граница — по `endstream`.
        assert_eq!(length(broken).unwrap(), Length::Missing, "{broken}");
        let head = scan(&stream(broken, b"\n"), 0, 999, None, false).unwrap();
        let error = missing_length(&head);
        assert!(error.message.contains("/Length"), "{broken}: {error}");
    }
    let error = scan(b"3 0 obj 1 << >> stream\n", 0, 23, None, false).unwrap_err();
    assert!(error.message.contains("stream dictionary"), "{error}");
}

#[test]
fn values_are_parsed_on_read() {
    let limits = Limits::default();
    let bytes = Bytes::from(b"3 0 obj << /A 1 /A 2 >> endobj".to_vec());
    let head = scan(&bytes, 0, bytes.len(), None, false).unwrap();
    let parsed = parse(&bytes, &head, None, &limits).unwrap();
    let Body::Object(Object::Dict(dict)) = &parsed.body else {
        panic!()
    };
    assert_eq!(dict.get(b"A"), Some(&Object::Int(1)));
    assert_eq!(parsed.warnings.len(), 1);
    assert_eq!(parsed.warnings[0].object, Some(ObjId::new(3, 0)));

    let bytes = Bytes::from(stream("/Length 3 /F [1]", b"\nabc\nendstream\nendobj"));
    let head = scan(&bytes, 0, bytes.len(), None, false).unwrap();
    let HeadKind::Stream { keyword, .. } = head.kind else {
        panic!()
    };
    let frame = frame(&bytes, &head, keyword, 3, bytes.len(), Closing::Endobj).unwrap();
    let parsed = parse(&bytes, &head, Some(frame.data), &limits).unwrap();
    let Body::Stream(stream) = parsed.body else {
        panic!()
    };
    assert_eq!(&*stream.data, b"abc");
    assert!(stream.dict.contains_key(b"F"));

    let bytes = Bytes::from(b"3 0 obj [1 99999999999999999999] endobj".to_vec());
    let head = scan(&bytes, 0, bytes.len(), None, false).unwrap();
    let error = parse(&bytes, &head, None, &limits).unwrap_err();
    assert_eq!(
        (error.object, error.offset),
        (Some(ObjId::new(3, 0)), Some(11))
    );
}
