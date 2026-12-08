//! The PDF version by features (brief S1-27, R5). Each commit raises the required version to the
//! highest of the features used — `Batch::require_version` inside its own transaction: a failed
//! commit rolls back the version too.
use ifpdf_cos::Version;

/// A feature with the PDF version it is available from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Feature {
    /// A form XObject without `/Name`: in PDF 1.0 `/Name` is required (Table 95).
    Form,
    /// `/Title`, `/Subject`, `/Keywords`, `/ModDate` in `/Info`.
    InfoTitle,
    /// The Lab space.
    Lab,
    /// ExtGState and the operator `gs`.
    ExtGState,
    /// The operators `SCN`/`scn` (Lab colour; their other spaces — since PDF 1.3).
    ColorN,
    /// `/Trapped` in `/Info`.
    Trapped,
    /// A colourant: Separation exists since PDF 1.2, but its type 2 function — since 1.3.
    Separation,
    /// DeviceN and a type 4 function.
    DeviceN,
    /// ICCBased.
    IccBased,
    /// `/OPM` in ExtGState.
    OverprintMode,
    /// `/op` in ExtGState.
    FillOverprint,
    /// BleedBox, TrimBox, ArtBox.
    PrintBoxes,
    /// `FontFile3 /CIDFontType0C`.
    CidFontType0C,
    /// CIDFontType2 with `FontFile2`.
    CidFontType2,
    /// `/Mask` as a stream or an array.
    Mask,
    /// Progressive JPEG.
    ProgressiveJpeg,
    /// `/CA`, `/ca`, `/BM`, `/SMask` in ExtGState.
    Transparency,
    /// A transparency group.
    Group,
    /// `/SMask` and `/Matte` of an image.
    ImageSoftMask,
    /// The catalog's `/Metadata`.
    Metadata,
    /// Layers: OCG and `/OC`.
    Layers,
    /// 16 bits per component of an image.
    Bits16,
    /// NChannel.
    NChannel,
    /// `/Locked` of the layer configuration.
    Locked,
    /// An image without `/Name`: in PDF 1.0 `/Name` is required (Table 89).
    Image,
    /// The `FlateDecode` filter.
    Flate,
}

const fn v(minor: u8) -> Version {
    Version { major: 1, minor }
}

/// The version table: feature, version, the ISO 32000-1:2008 clause.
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

/// The version of a feature by the table.
pub(crate) fn of(feature: Feature) -> Version {
    TABLE
        .iter()
        .find(|(row, ..)| *row == feature)
        .map_or(v(7), |(_, version, _)| *version)
}

/// The PDF version for an ICC profile by the header version (byte 8 is the major one, the high
/// nibble of byte 9 the minor one) and Table 67 (R5): up to 2.1 — 1.3; 2.2 and 2.3 — 1.4; 2.4 — 1.5
/// (own rule: ICC.1:2001-04 is not named in Table 67); 4.0 — 1.5; 4.1 — 1.6; above — 1.7.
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
