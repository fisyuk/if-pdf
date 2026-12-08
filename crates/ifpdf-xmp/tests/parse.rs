//! The model of a packet by ISO 16684-1:2012: the wrapper (§7.3.2), namespaces, property forms and
//! values (§7.4–7.9), refusals by error kinds.
use ifpdf_xmp::{
    Encoding, ErrorKind, Form, Packet, Property, RDF, Value, XMP_ATTRS, XMP_DEPTH, XPacket, parse,
};

const NS: &str = "http://ns.example/a/";

/// The packet text with the body `body` of the top `rdf:Description`.
fn source(body: &str) -> String {
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{RDF}\">\
         <rdf:Description rdf:about=\"\" xml:lang=\"en\" xmlns:a=\"{NS}\">{body}</rdf:Description>\
         </rdf:RDF></x:xmpmeta>"
    )
}

fn packet(body: &str) -> Packet {
    parse(source(body).as_bytes()).unwrap()
}

fn value(body: &str, name: &str) -> Value {
    packet(body).get(NS, name).unwrap().value.clone()
}

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

#[test]
fn simple_values() {
    assert_eq!(value("<a:p>v</a:p>", "p"), text("v"));
    assert_eq!(value("<a:p xml:lang=\"de\">v</a:p>", "p"), text("v"));
    assert_eq!(
        value("<a:p>&lt;<![CDATA[&]]><!--c--><?pi x?>x</a:p>", "p"),
        text("<&x")
    );
    assert_eq!(value("<a:p> </a:p>", "p"), text(" "));
    assert_eq!(value("<a:p></a:p>", "p"), text(""));
    assert_eq!(value("<a:p/>", "p"), text(""));
    // Annex C, C.2.12: rule 1 is `rdf:value`, rule 2 is a URI (§7.5), rule 4 is attribute fields
    // (§7.9.2.4).
    assert_eq!(value("<a:p rdf:value=\"v\" a:q=\"1\"/>", "p"), text("v"));
    assert_eq!(
        value("<a:p rdf:resource=\"http://x/\"/>", "p"),
        Value::Uri("http://x/".into())
    );
    let Value::Struct(fields) = value("<a:p a:f=\"1\" xml:lang=\"en\"/>", "p") else {
        panic!("attribute fields are a structure");
    };
    assert_eq!(fields.len(), 1);
    assert_eq!(
        (fields[0].name.as_str(), fields[0].form),
        ("f", Form::Attribute)
    );
    assert_eq!(fields[0].value, text("1"));
}

#[test]
fn empty_element_rules_in_order() {
    // Annex C, C.2.12: the rules apply in order, `rdf:value` (1) before `rdf:resource` (2); the
    // order of attributes in the tag does not matter. span is the value of `rdf:value`.
    for body in [
        "<a:p rdf:value=\"v\" rdf:resource=\"http://x/\" a:q=\"1\"/>",
        "<a:p rdf:resource=\"http://x/\" a:q=\"1\" rdf:value=\"v\"/>",
    ] {
        let text = source(body);
        let packet = parse(text.as_bytes()).unwrap();
        let property = packet.get(NS, "p").unwrap();
        assert_eq!(property.value, Value::Text("v".into()), "{body}");
        let at = text.find("rdf:value=\"").unwrap() + "rdf:value=\"".len();
        assert_eq!(property.span, at..at + 1, "{body}");
    }
}

#[test]
fn arrays_and_structures() {
    assert_eq!(
        value(
            "<a:p><rdf:Seq><rdf:li>1</rdf:li><rdf:li rdf:resource=\"u\"/></rdf:Seq></a:p>",
            "p"
        ),
        Value::Seq(vec![text("1"), Value::Uri("u".into())])
    );
    assert_eq!(
        value("<a:p><rdf:Bag><rdf:li>1</rdf:li></rdf:Bag></a:p>", "p"),
        Value::Bag(vec![text("1")])
    );
    assert_eq!(
        value(
            "<a:p><rdf:Alt><rdf:li xml:lang=\"x-default\">d</rdf:li><rdf:li>n</rdf:li></rdf:Alt></a:p>",
            "p"
        ),
        Value::Alt(vec![
            (Some("x-default".into()), text("d")),
            (None, text("n"))
        ])
    );
    let fields = |value: Value| match value {
        Value::Struct(fields) => fields
            .into_iter()
            .map(|f| (f.uri, f.name, f.value))
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    let resource = value(
        "<a:p rdf:parseType=\"Resource\"><a:f>1</a:f><a:g><rdf:Seq><rdf:li>2</rdf:li></rdf:Seq></a:g></a:p>",
        "p",
    );
    assert_eq!(
        fields(resource),
        vec![
            (NS.into(), "f".into(), text("1")),
            (NS.into(), "g".into(), Value::Seq(vec![text("2")])),
        ]
    );
    let nested = value(
        "<a:p><rdf:Description a:h=\"3\"><a:f>1</a:f></rdf:Description></a:p>",
        "p",
    );
    assert_eq!(
        fields(nested),
        vec![
            (NS.into(), "h".into(), text("3")),
            (NS.into(), "f".into(), text("1"))
        ]
    );
    // §7.8: a qualified value is a structure with the field `rdf:value`.
    let qualified = value(
        "<a:p rdf:parseType=\"Resource\"><rdf:value>v</rdf:value><a:q>1</a:q></a:p>",
        "p",
    );
    assert_eq!(
        fields(qualified),
        vec![
            (RDF.into(), "value".into(), text("v")),
            (NS.into(), "q".into(), text("1"))
        ]
    );
    assert_eq!(
        value("<a:p rdf:parseType=\"Resource\"/>", "p"),
        Value::Struct(vec![])
    );
}

#[test]
fn properties_of_every_top_description() {
    let text = format!(
        "<rdf:RDF xmlns:rdf=\"{RDF}\" xmlns=\"{NS}\">\
         <rdf:Description rdf:about=\"\" rdf:ID=\"i\" xmlns:a=\"{NS}\" a:x=\"1\"><a:y>2</a:y></rdf:Description>\
         <rdf:Description rdf:about=\"\"><x>3</x></rdf:Description></rdf:RDF>"
    );
    let packet = parse(text.as_bytes()).unwrap();
    let got: Vec<_> = packet
        .properties()
        .iter()
        .map(|p| (p.prefix.as_str(), p.name.as_str(), p.form, p.value.clone()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("a", "x", Form::Attribute, Value::Text("1".into())),
            ("a", "y", Form::Element, Value::Text("2".into())),
            ("", "x", Form::Element, Value::Text("3".into())),
        ]
    );
    assert_eq!(packet.get(NS, "x").unwrap().form, Form::Attribute);
    assert_eq!(
        packet.namespaces(),
        [
            ("rdf".to_string(), RDF.to_string()),
            (String::new(), NS.to_string()),
            ("a".to_string(), NS.to_string()),
        ]
    );
    assert_eq!(packet.header(), None);
    assert_eq!(packet.encoding(), Encoding::Utf8);
}

/// A packet with the attributes `attributes` of the top `rdf:Description` and the body `body`.
fn described(attributes: &str, body: &str) -> Packet {
    let text = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{RDF}\">\
         <rdf:Description {attributes} xmlns:a=\"{NS}\">{body}</rdf:Description>\
         </rdf:RDF></x:xmpmeta>"
    );
    parse(text.as_bytes()).unwrap()
}

/// RDF/XML (W3C REC-rdf-syntax-grammar-20040210, 6.1.4): unqualified `ID`, `about`, `resource`,
/// `parseType`, `type` are `rdf:` attributes. A packet with an unqualified attribute and a packet
/// with its `rdf:` twin give one model; four spaces instead of `rdf:` keep the places in bytes.
fn twins(bare: &Packet, qualified: &Packet) {
    assert_eq!(bare, qualified);
    assert!(bare.properties().iter().all(|p| !p.uri.is_empty()));
}

#[test]
fn bare_about_is_rdf_about() {
    let body = "<a:p>v</a:p>";
    twins(
        &described("    about=\"\"", body),
        &described("rdf:about=\"\"", body),
    );
}

#[test]
fn bare_id_is_rdf_id() {
    let body = "<a:p>v</a:p>";
    twins(
        &described("    ID=\"i\"", body),
        &described("rdf:ID=\"i\"", body),
    );
}

#[test]
fn bare_resource_is_rdf_resource() {
    twins(
        &described("", "<a:p     resource=\"http://x/\"/>"),
        &described("", "<a:p rdf:resource=\"http://x/\"/>"),
    );
}

#[test]
fn bare_parse_type_is_rdf_parse_type() {
    twins(
        &described("", "<a:p     parseType=\"Resource\"/>"),
        &described("", "<a:p rdf:parseType=\"Resource\"/>"),
    );
}

/// `rdf:type` is an XMP property (ISO 16684-1, 7.9.2.5): an unqualified `type` is the same one,
/// with the prefix as in the file.
#[test]
fn bare_type_is_rdf_type() {
    let bare = described("    type=\"http://x/T\"", "");
    let qualified = described("rdf:type=\"http://x/T\"", "");
    let unprefixed = |packet: &Packet| -> Vec<Property> {
        let mut properties = packet.properties().to_vec();
        properties.iter_mut().for_each(|p| p.prefix.clear());
        properties
    };
    assert_eq!(unprefixed(&bare), unprefixed(&qualified));
    assert_eq!(bare.get(RDF, "type").map(|p| p.prefix.as_str()), Some(""));
    assert!(bare.properties().iter().all(|p| !p.uri.is_empty()));
}

#[test]
fn xpacket_wrapper() {
    let text = format!(
        "<?xpacket begin='\u{FEFF}' id=\"W5M0MpCehiHzreSzNTczkc9d\" bytes=\"10\" encoding=\"UTF-8\"?>\
         <rdf:RDF xmlns:rdf=\"{RDF}\"/>  <?xpacket end='r'?>"
    );
    let packet = parse(text.as_bytes()).unwrap();
    assert_eq!(
        packet.header(),
        Some(&XPacket {
            begin: "\u{FEFF}".into(),
            id: Some("W5M0MpCehiHzreSzNTczkc9d".into()),
            bytes: Some("10".into()),
            encoding: Some("UTF-8".into()),
            end: Some("r".into()),
        })
    );
    let bare =
        parse(format!("<?xpacket begin=\"\"?><rdf:RDF xmlns:rdf=\"{RDF}\"/>").as_bytes()).unwrap();
    assert_eq!(bare.header().unwrap().end, None);
    assert_eq!(bare.header().unwrap().id, None);
}

#[test]
fn deep_nesting_is_cut_not_refused() {
    let depth = XMP_DEPTH + 50;
    let body = format!("{}x{}", "<a:p>".repeat(depth), "</a:p>".repeat(depth));
    let packet = packet(&body);
    let mut value = &packet.get(NS, "p").unwrap().value;
    let mut levels = 0;
    while let Value::Struct(fields) = value {
        let Some(first) = fields.first() else { break };
        value = &first.value;
        levels += 1;
    }
    assert_eq!(levels, XMP_DEPTH);
    assert_eq!(*value, Value::Struct(vec![]));
    assert!(packet.truncated());
}

#[test]
fn truncation_is_visible() {
    // A legal empty structure is the same value as a cut, but the packet is not marked.
    let empty = packet("<a:p rdf:parseType=\"Resource\"/>");
    assert_eq!(empty.get(NS, "p").unwrap().value, Value::Struct(vec![]));
    assert!(!empty.truncated());
    // `n` nested `a:p`: the deepest is at level `n - 1`; the cut is from level `XMP_DEPTH`.
    for (depth, truncated) in [(XMP_DEPTH, false), (XMP_DEPTH + 1, true)] {
        let body = format!("{}x{}", "<a:p>".repeat(depth), "</a:p>".repeat(depth));
        assert_eq!(packet(&body).truncated(), truncated, "{depth}");
    }
    // Arrays and `rdf:Description` count the levels the same way.
    let seq = format!(
        "<a:p>{}x{}</a:p>",
        "<rdf:Seq><rdf:li>".repeat(XMP_DEPTH),
        "</rdf:li></rdf:Seq>".repeat(XMP_DEPTH)
    );
    assert!(packet(&seq).truncated());
    assert!(!packet("<a:p><rdf:Seq><rdf:li>x</rdf:li></rdf:Seq></a:p>").truncated());
}

#[test]
fn refusals_by_kind() {
    let wide: String = (0..=XMP_ATTRS).map(|i| format!(" a{i}=\"\"")).collect();
    let cases: [(Vec<u8>, ErrorKind); 5] = [
        (format!("<r{wide}/>").into_bytes(), ErrorKind::Limit),
        ("<r>".repeat(1 << 21).into_bytes(), ErrorKind::Limit),
        (b"<r>\xFF</r>".to_vec(), ErrorKind::Malformed),
        (
            b"<!DOCTYPE r [<!ENTITY e \"x\">]><r>&e;</r>".to_vec(),
            ErrorKind::Malformed,
        ),
        (vec![0xFF, 0xFE, 0, 0], ErrorKind::Malformed),
    ];
    for (bytes, kind) in cases {
        assert_eq!(parse(&bytes).unwrap_err().kind, kind);
    }
}
