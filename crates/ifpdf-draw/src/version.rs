//! Версия PDF по средствам (бриф S1-27, Р5). Каждая фиксация поднимает требуемую
//! версию до наибольшей у употреблённых средств — `Batch::require_version` внутри своей
//! транзакции: неудачная фиксация откатывает и версию.
use ifpdf_cos::Version;

/// Средство с версией PDF, с которой оно есть.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Feature {
    /// Форма без `/Name`: в PDF 1.0 `/Name` обязателен (табл. 95).
    Form,
    /// `/Title`, `/Subject`, `/Keywords`, `/ModDate` в `/Info`.
    InfoTitle,
    /// Пространство Lab.
    Lab,
    /// ExtGState и оператор `gs`.
    ExtGState,
    /// Операторы `SCN`/`scn` (цвет Lab; прочие их пространства — с PDF 1.3).
    ColorN,
    /// `/Trapped` в `/Info`.
    Trapped,
    /// Краска: Separation есть с PDF 1.2, но её функция типа 2 — с 1.3.
    Separation,
    /// DeviceN и функция типа 4.
    DeviceN,
    /// ICCBased.
    IccBased,
    /// `/OPM` в ExtGState.
    OverprintMode,
    /// `/op` в ExtGState.
    FillOverprint,
    /// BleedBox, TrimBox, ArtBox.
    PrintBoxes,
    /// `FontFile3 /CIDFontType0C`.
    CidFontType0C,
    /// CIDFontType2 с `FontFile2`.
    CidFontType2,
    /// `/Mask` потоком или массивом.
    Mask,
    /// Прогрессивный JPEG.
    ProgressiveJpeg,
    /// `/CA`, `/ca`, `/BM`, `/SMask` в ExtGState.
    Transparency,
    /// Группа прозрачности.
    Group,
    /// `/SMask` и `/Matte` изображения.
    ImageSoftMask,
    /// `/Metadata` каталога.
    Metadata,
    /// Слои: OCG и `/OC`.
    Layers,
    /// 16 бит на компоненту изображения.
    Bits16,
    /// NChannel.
    NChannel,
    /// `/Locked` конфигурации слоёв.
    Locked,
    /// Изображение без `/Name`: в PDF 1.0 `/Name` обязателен (табл. 89).
    Image,
    /// Фильтр `FlateDecode`.
    Flate,
}

const fn v(minor: u8) -> Version {
    Version { major: 1, minor }
}

/// Таблица версий: средство, версия, пункт ISO 32000-1:2008.
pub(crate) const TABLE: [(Feature, Version, &str); 26] = [
    (
        Feature::Form,
        v(1),
        "Table 95: /Name — Required in PDF 1.0; optional otherwise",
    ),
    (
        Feature::InfoTitle,
        v(1),
        "Table 317: Title, Subject, Keywords, ModDate — PDF 1.1",
    ),
    (Feature::Lab, v(1), "§8.6.5.1: Lab — PDF 1.1"),
    (Feature::ExtGState, v(2), "§8.4.5: gs operator — PDF 1.2"),
    (Feature::ColorN, v(2), "Table 74: SCN, scn — PDF 1.2"),
    (Feature::Trapped, v(3), "Table 317: Trapped — PDF 1.3"),
    (
        Feature::Separation,
        v(3),
        "§7.10.3, Table 40: type 2 functions — PDF 1.3",
    ),
    (
        Feature::DeviceN,
        v(3),
        "§8.6.6.5: DeviceN — PDF 1.3; §7.10.5: type 4 — PDF 1.3",
    ),
    (Feature::IccBased, v(3), "§8.6.5.5: ICCBased — PDF 1.3"),
    (Feature::OverprintMode, v(3), "Table 58: OPM — PDF 1.3"),
    (Feature::FillOverprint, v(3), "Table 58: op — PDF 1.3"),
    (
        Feature::PrintBoxes,
        v(3),
        "Table 30: BleedBox, TrimBox, ArtBox — PDF 1.3",
    ),
    (
        Feature::CidFontType0C,
        v(3),
        "Table 126: FontFile3 /CIDFontType0C — PDF 1.3",
    ),
    (
        Feature::CidFontType2,
        v(3),
        "Table 126: FontFile2 of CIDFontType2 — PDF 1.3",
    ),
    (Feature::Mask, v(3), "Table 89: /Mask — PDF 1.3"),
    (
        Feature::ProgressiveJpeg,
        v(3),
        "§7.4.8: progressive DCT — PDF 1.3",
    ),
    (
        Feature::Transparency,
        v(4),
        "Table 58: CA, ca, BM, SMask — PDF 1.4",
    ),
    (Feature::Group, v(4), "Tables 30, 95, 147: /Group — PDF 1.4"),
    (
        Feature::ImageSoftMask,
        v(4),
        "Tables 89, 146: /SMask, /Matte — PDF 1.4",
    ),
    (Feature::Metadata, v(4), "Table 28: /Metadata — PDF 1.4"),
    (Feature::Layers, v(5), "§8.11: optional content — PDF 1.5"),
    (
        Feature::Bits16,
        v(5),
        "Table 89: BitsPerComponent 16 — PDF 1.5",
    ),
    (
        Feature::NChannel,
        v(6),
        "Table 71: /Subtype /NChannel — PDF 1.6",
    ),
    (Feature::Locked, v(6), "Table 101: /Locked — PDF 1.6"),
    (
        Feature::Image,
        v(1),
        "Table 89: /Name — Required in PDF 1.0; optional otherwise",
    ),
    (
        Feature::Flate,
        v(2),
        "§7.4.1, Table 6: FlateDecode — PDF 1.2",
    ),
];

/// Версия средства по таблице.
pub(crate) fn of(feature: Feature) -> Version {
    TABLE
        .iter()
        .find(|(row, ..)| *row == feature)
        .map_or(v(7), |(_, version, _)| *version)
}

/// Версия PDF для профиля ICC по версии заголовка (байт 8 — старшая, старшая тетрада
/// байта 9 — младшая) и табл. 67 (Р5): до 2.1 — 1.3; 2.2 и 2.3 — 1.4; 2.4 — 1.5
/// (своё правило: ICC.1:2001-04 в табл. 67 не названа); 4.0 — 1.5; 4.1 — 1.6; выше —
/// 1.7.
pub(crate) fn of_icc(major: u8, minor: u8) -> Version {
    match (major, minor) {
        (0..=1, _) | (2, 0..=1) => v(3),
        (2, 2..=3) => v(4),
        (2, _) | (3, _) | (4, 0) => v(5),
        (4, 1) => v(6),
        _ => v(7),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_feature_once() {
        for (index, (feature, ..)) in TABLE.iter().enumerate() {
            assert!(
                TABLE[index + 1..]
                    .iter()
                    .all(|(other, ..)| other != feature)
            );
        }
    }

    #[test]
    fn icc_rows() {
        assert_eq!(of_icc(2, 1), v(3));
        assert_eq!(of_icc(2, 2), v(4));
        assert_eq!(of_icc(2, 3), v(4));
        assert_eq!(of_icc(2, 4), v(5));
        assert_eq!(of_icc(4, 0), v(5));
        assert_eq!(of_icc(4, 1), v(6));
        assert_eq!(of_icc(4, 2), v(7));
        assert_eq!(of_icc(4, 3), v(7));
    }
}
