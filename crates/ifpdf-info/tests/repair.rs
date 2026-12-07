//! S1-61 П2: `file.repairs` — коды починки, которые получил `info` (бриф П2, проверки
//! (в) и (г), Р6, Р7).
use ifpdf_cos::testing::broken::cases;
use ifpdf_info::info;
use ifpdf_model::{Bytes, Document, Limits, Repair};

fn open(name: &str, repair: Repair) -> Option<Document> {
    let (_, data) = [cases::all(), cases::save_p2()]
        .concat()
        .into_iter()
        .find(|(case, _)| *case == name)?;
    Document::open_with(Bytes::from(data), &Limits::default(), repair).ok()
}

fn repairs(doc: &Document) -> Vec<String> {
    info(doc, &ifpdf_info::Limits::default())
        .expect("info")
        .data
        .file
        .repairs
}

#[test]
fn repairs_of_cases() {
    let doc = open("xref_zero_off", Repair::gs()).expect("xref_zero_off");
    assert_eq!(repairs(&doc), ["pdf.repair_xref_zero"]);
    // Код приходит только чтением страницы: при открытии его нет.
    assert!(
        doc.warnings()
            .iter()
            .all(|warning| warning.code != "pdf.repair_xref_zero")
    );
    let doc = open("zero_lenbad", Repair::gs()).expect("zero_lenbad");
    assert_eq!(repairs(&doc), ["pdf.repair_length", "pdf.repair_xref_zero"]);
    let doc = open("gen_mismatch", Repair::gs()).expect("gen_mismatch");
    assert_eq!(repairs(&doc), ["pdf.repair_generation"]);
    // При `off()` открываются `ok` и `xref_zero_off`; `gen_mismatch` — отказ (таблица П1).
    for name in ["ok", "xref_zero_off"] {
        let doc = open(name, Repair::off()).unwrap_or_else(|| panic!("{name} off: не открылся"));
        assert!(repairs(&doc).is_empty(), "{name} off");
    }
    assert!(
        open("gen_mismatch", Repair::off()).is_none(),
        "gen_mismatch off"
    );
}

/// Все случаи при `gs()`: без паники, коды по возрастанию без повторов; JSON двух
/// вызовов на заново открытых документах равен (Р7).
#[test]
fn repairs_sorted_and_deterministic() {
    for (name, data) in cases::all() {
        let json = || {
            let doc = Document::open_with(Bytes::from(data.clone()), &Limits::default(), {
                Repair::gs()
            })
            .ok()?;
            let report = info(&doc, &ifpdf_info::Limits::default()).ok()?;
            Some((
                report.data.file.repairs.clone(),
                serde_json::to_string(&report.data).expect("JSON"),
            ))
        };
        let (first, second) = (json(), json());
        assert_eq!(first, second, "{name}");
        if let Some((codes, _)) = first {
            assert!(codes.windows(2).all(|pair| pair[0] < pair[1]), "{name}");
            assert!(codes.iter().all(|code| code.starts_with("pdf.repair_")));
        }
    }
}
