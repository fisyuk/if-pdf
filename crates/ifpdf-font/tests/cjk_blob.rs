//! Шрифт подстановки CJK (бриф S1-41, Р9, Р11, Р13, проверка Г): суммы, порог размера,
//! лицензия, имя, даты `head`, пустые глифы 1…30 571, битый блоб.
use ifpdf_font::cjk::{bytes, compressed, unpack};
use sha2::{Digest, Sha256};

/// Стоп-порог Р11 (2 190 000 = 1 991 031 × 1,1, `measurements.md` §9.4): блоб не растёт молча.
const LIMIT: usize = 2_190_000;

/// Наибольший CID четырёх ROS (Adobe-GB1-6): глифы 1…N пустые (Р7, `cidpad.py`).
const PAD: usize = 30_571;

fn hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn sum_of(file: &str) -> &'static str {
    include_str!("../fonts/cjk/SHA256SUMS")
        .lines()
        .find_map(|l| l.strip_suffix(file)?.strip_suffix("  "))
        .unwrap_or_else(|| panic!("нет строки {file}"))
}

fn be16(d: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes([d[at], d[at + 1]]))
}

fn be32(d: &[u8], at: usize) -> u64 {
    u64::from(u32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]))
}

/// Таблица sfnt по тегу: (смещение, длина).
fn table(ttf: &[u8], tag: &[u8; 4]) -> (usize, usize) {
    (0..be16(ttf, 4))
        .map(|i| 12 + 16 * i)
        .find(|&r| &ttf[r..r + 4] == tag)
        .map(|r| (be32(ttf, r + 8) as usize, be32(ttf, r + 12) as usize))
        .unwrap_or_else(|| panic!("нет таблицы {}", String::from_utf8_lossy(tag)))
}

/// Записи `name` (3, 1): (nameID, язык, текст).
fn names(ttf: &[u8]) -> Vec<(usize, usize, String)> {
    let (at, _) = table(ttf, b"name");
    let strings = at + be16(ttf, at + 4);
    (0..be16(ttf, at + 2))
        .map(|i| at + 6 + 12 * i)
        .filter(|&r| be16(ttf, r) == 3 && be16(ttf, r + 2) == 1)
        .map(|r| {
            let (len, off) = (be16(ttf, r + 8), be16(ttf, r + 10));
            let raw = &ttf[strings + off..strings + off + len];
            let units: Vec<u16> = raw
                .chunks(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            (
                be16(ttf, r + 6),
                be16(ttf, r + 4),
                String::from_utf16(&units).unwrap(),
            )
        })
        .collect()
}

/// Суммы и порог; распаковка раз на процесс. Время первого обращения (распаковка блоба,
/// Б3) печатается: release — `cargo test --release -p ifpdf-font --test cjk_blob
/// sums_and_size -- --nocapture` (`measurements.md`, «Шаг 3.5»).
#[test]
fn sums_and_size() {
    assert_eq!(hex(compressed()), sum_of("PDFECJKSans-Regular.ttf.br"));
    let ttf = bytes().unwrap();
    assert_eq!(hex(&ttf), sum_of("PDFECJKSans-Regular.ttf"));
    assert!(compressed().len() <= LIMIT, "{}", compressed().len());
    // Раз на процесс: тот же `Arc`.
    assert!(std::sync::Arc::ptr_eq(&ttf, &bytes().unwrap()));
    // Распаковка заново — те же байты.
    let start = std::time::Instant::now();
    let fresh = unpack(compressed(), ttf.len()).unwrap();
    eprintln!("распаковка шрифта CJK: {:?}", start.elapsed());
    assert_eq!(&fresh[..], &ttf[..]);
}

#[test]
fn license_and_upstream() {
    let license = include_bytes!("../fonts/cjk/LICENSE");
    let upstream = include_str!("../fonts/cjk/UPSTREAM");
    // LICENSE — из репозитория Noto побайтно: сумма записана в UPSTREAM.
    assert!(upstream.contains(&format!("SHA-256 LICENSE: {}", hex(license))));
    let text = String::from_utf8_lossy(license);
    assert!(text.contains("SIL OPEN FONT LICENSE Version 1.1"));
    assert!(upstream.contains("f8d157532fbfaeda587e826d4cd5b21a49186f7c"));
    assert!(upstream.contains("68a3fc98800b2a27b371f2fb79991daf3633bd89309d4ffaa6946fd587f375b5"));
}

#[test]
fn name_and_head() {
    let ttf = bytes().unwrap();
    let names = names(&ttf);
    let text = |id: usize| -> Vec<&str> {
        names
            .iter()
            .filter(|(n, ..)| *n == id)
            .map(|(.., t)| t.as_str())
            .collect()
    };
    // Уведомления исходника (OFL FAQ 1.10, 1.20, 3.7) — как в Noto Sans CJK JP 2.004.
    assert_eq!(text(0), ["© 2014-2021 Adobe (http://www.adobe.com/)."]);
    assert_eq!(text(7), ["Noto is a trademark of Google Inc."]);
    assert!(text(13)[0].starts_with(
        "This Font Software is licensed under the SIL Open Font License, Version 1.1."
    ));
    assert_eq!(text(14), ["http://scripts.sil.org/OFL"]);
    // Новое имя производной (OFL FAQ 5.2) — во всех записях, в том числе японских.
    assert_eq!(text(1), ["PDFE CJK Sans", "PDFE CJK Sans"]);
    assert_eq!(text(3), ["2.004;PDFE;PDFECJKSans-Regular"]);
    assert_eq!(text(4), ["PDFE CJK Sans", "PDFE CJK Sans"]);
    assert_eq!(
        text(5),
        ["Version 2.004; derived from Noto Sans CJK JP (subset)"]
    );
    assert_eq!(text(6), ["PDFECJKSans-Regular"]);
    assert!(text(16).is_empty() && text(17).is_empty());
    assert!(
        !names
            .iter()
            .any(|(id, _, t)| [1, 3, 4, 6].contains(id) && t.contains("Noto"))
    );
    // head.created и head.modified — как у исходного OTF (3 702 558 171 с от 1904 г.;
    // fontTools, `measurements.md`, «Шаг 3.1»): сборка без даты.
    let (head, _) = table(&ttf, b"head");
    assert_eq!(
        be32(&ttf, head + 20) << 32 | be32(&ttf, head + 24),
        3_702_558_171
    );
    assert_eq!(
        be32(&ttf, head + 28) << 32 | be32(&ttf, head + 32),
        3_702_558_171
    );
}

#[test]
fn padded_glyphs_are_empty() {
    let ttf = bytes().unwrap();
    let (maxp, _) = table(&ttf, b"maxp");
    let glyphs = be16(&ttf, maxp + 4);
    assert_eq!(glyphs, 45_225);
    let (head, _) = table(&ttf, b"head");
    assert_eq!(be16(&ttf, head + 50), 1, "loca длинная");
    let (loca, _) = table(&ttf, b"loca");
    let offset = |g: usize| be32(&ttf, loca + 4 * g);
    // `.notdef` и 1…30 571 — без контура; первый настоящий глиф — 30 572.
    for g in 0..=PAD {
        assert_eq!(offset(g), offset(g + 1), "глиф {g} не пустой");
    }
    assert!(offset(PAD + 2) > offset(PAD + 1) || offset(PAD + 3) > offset(PAD + 2));
}

#[test]
fn broken_blob_is_an_error() {
    let mut copy = compressed().to_vec();
    let middle = copy.len() / 2;
    copy[middle] ^= 0x55;
    copy.truncate(copy.len() - 7);
    assert!(unpack(&copy, 4_162_824).is_err());
    assert!(unpack(compressed(), 4_162_823).is_err());
    assert!(unpack(compressed(), 4_162_825).is_err());
    assert!(unpack(b"not brotli", 10).is_err());
}
