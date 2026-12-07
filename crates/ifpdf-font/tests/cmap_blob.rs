//! Блоб предопределённых CMap `ifpdf-content` (бриф S1-41, Р1, Р11, Р13, проверка Г): суммы
//! файлов, порог размера, лицензия. Здесь, а не в `ifpdf-content`: SHA-256 (`sha2`) у этого
//! крейта уже есть, у `ifpdf-content` новых зависимостей нет.
use ifpdf_content::cmap::{blob, compressed, index};
use sha2::{Digest, Sha256};

/// Порог Р11: 694 571 × 1,1 (выпуск 20171205, `measurements.md`, «Шаг 2.1»).
const LIMIT: usize = 764_028;

#[test]
fn files_match_index() {
    let blob = blob().unwrap();
    let mut end = 0;
    let mut count = 0;
    for (name, at, len, sum) in index() {
        assert_eq!(at, end, "{name}: файлы подряд");
        let digest = Sha256::digest(&blob[at..at + len]);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, sum, "{name}");
        end = at + len;
        count += 1;
    }
    assert_eq!((count, end, blob.len()), (141, 5_958_510, 5_958_510));
}

#[test]
fn size_and_license() {
    assert!(compressed().len() <= LIMIT, "{}", compressed().len());
    let license = include_str!("../../ifpdf-content/cmaps/LICENSE.txt");
    assert!(license.contains("Redistributions in binary form must reproduce"));
    let upstream = include_str!("../../ifpdf-content/cmaps/UPSTREAM");
    assert!(upstream.contains("727f4119d16016d34dca031cb9bff81c98396ea7"));
    assert!(upstream.contains("8a0b5309f9291005184475f59ef9f3c287f3ba78fa2da34b392b7aa74f7f92a8"));
    // Копирайт Adobe — в заголовке каждого файла блоба (LICENSE.txt выпуска его не держит).
    let blob = blob().unwrap();
    for (name, at, len, _) in index() {
        let head = &blob[at..at + len.min(2048)];
        assert!(
            head.windows(9).any(|w| w == b"Copyright"),
            "{name}: нет строки копирайта"
        );
    }
}
