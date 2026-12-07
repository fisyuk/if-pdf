//! Own reader of sfnt programs (T101): the table directory, `OS/2` `fsType`, the `cmap`
//! subtable headers and the `maxp` glyph count (OpenType spec, "Organization of an
//! OpenType font", `OS/2`, `cmap`, `maxp`:
//! https://learn.microsoft.com/en-us/typography/opentype/spec/otff). `ifpdf-font` does
//! not export these facts. Loops are capped by the bytes present; the reader never fails:
//! what it cannot read stays absent.

/// Facts of one sfnt program.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Facts {
    /// `fsType` of the `OS/2` table; no table — `None`.
    pub fs_type: Option<u16>,
    /// `(platformID, encodingID)` of the `cmap` subtables; `None` — no `cmap` table.
    pub cmaps: Option<Vec<(u16, u16)>>,
    /// `numGlyphs` of `maxp`.
    pub glyphs: Option<u16>,
    /// Entries of the table directory read (one step each).
    pub tables: u64,
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    let bytes: [u8; 2] = data.get(at..at.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_be_bytes(bytes))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(bytes))
}

/// Facts of the sfnt program `data`; not an sfnt — `None`. A collection (`ttcf`) gives
/// its first font.
pub(crate) fn read(data: &[u8]) -> Option<Facts> {
    let mut base = 0usize;
    let mut tag = data.get(0..4)?;
    if tag == b"ttcf" {
        base = usize::try_from(u32_at(data, 12)?).ok()?;
        tag = data.get(base..base.checked_add(4)?)?;
    }
    if ![b"\x00\x01\x00\x00".as_slice(), b"true", b"OTTO", b"typ1"].contains(&tag) {
        return None;
    }
    let declared = usize::from(u16_at(data, base + 4)?);
    // A directory entry is 16 bytes: no more entries than the bytes hold.
    let count = declared.min(data.len().saturating_sub(base + 12) / 16);
    let mut facts = Facts {
        tables: u64::try_from(count).unwrap_or(u64::MAX),
        ..Facts::default()
    };
    for index in 0..count {
        let entry = base + 12 + index * 16;
        let Some(name) = data.get(entry..entry + 4) else {
            break;
        };
        let (Some(offset), Some(length)) = (u32_at(data, entry + 8), u32_at(data, entry + 12))
        else {
            break;
        };
        let (Ok(offset), Ok(length)) = (usize::try_from(offset), usize::try_from(length)) else {
            continue;
        };
        // A table past the program: its bytes are what is present.
        let end = offset.saturating_add(length).min(data.len());
        let Some(table) = data.get(offset..end) else {
            continue;
        };
        match name {
            b"OS/2" if facts.fs_type.is_none() => facts.fs_type = u16_at(table, 8),
            b"maxp" if facts.glyphs.is_none() => facts.glyphs = u16_at(table, 4),
            b"cmap" if facts.cmaps.is_none() => facts.cmaps = Some(subtables(table)),
            _ => {}
        }
    }
    Some(facts)
}

/// `(platformID, encodingID)` of a `cmap` table; an encoding record is 8 bytes.
fn subtables(table: &[u8]) -> Vec<(u16, u16)> {
    let declared = u16_at(table, 2).map_or(0, usize::from);
    let count = declared.min(table.len().saturating_sub(4) / 8);
    (0..count)
        .filter_map(|index| {
            let at = 4 + index * 8;
            Some((u16_at(table, at)?, u16_at(table, at + 2)?))
        })
        .collect()
}

/// ISO 19005-2, 6.2.11.4.1 (part 1 — 6.3.4), T100: a program whose `fsType` has only
/// the Restricted License bit among bits 1–3 (`fsType & 0x000E == 0x0002`, OpenType
/// spec, `OS/2`, `fsType`) is not legally embeddable; no `OS/2` — no restriction known.
pub(crate) fn restricted(facts: &Facts) -> bool {
    facts
        .fs_type
        .is_some_and(|fs_type| fs_type & 0x000E == 0x0002)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An sfnt of `tables` (tag, bytes), offsets in order after the directory.
    fn sfnt(tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = b"\x00\x01\x00\x00".to_vec();
        let count = u16::try_from(tables.len()).expect("count");
        out.extend(count.to_be_bytes());
        out.extend([0; 6]);
        let mut offset = 12 + 16 * tables.len();
        for (tag, bytes) in tables {
            out.extend(*tag);
            out.extend([0; 4]);
            out.extend(u32::try_from(offset).expect("offset").to_be_bytes());
            out.extend(u32::try_from(bytes.len()).expect("length").to_be_bytes());
            offset += bytes.len();
        }
        for (_, bytes) in tables {
            out.extend(bytes);
        }
        out
    }

    #[test]
    fn reads_what_the_tables_hold() {
        let mut os2 = vec![0u8; 10];
        os2[8..10].copy_from_slice(&0x0002u16.to_be_bytes());
        let maxp = [0, 0, 0x50, 0, 0, 7].to_vec();
        let cmap = [0, 0, 0, 2, 0, 3, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0].to_vec();
        let facts = read(&sfnt(&[(b"OS/2", os2), (b"maxp", maxp), (b"cmap", cmap)])).expect("sfnt");
        assert_eq!(facts.fs_type, Some(2));
        assert_eq!(facts.glyphs, Some(7));
        assert_eq!(facts.cmaps, Some(vec![(3, 1), (1, 0)]));
        assert_eq!(facts.tables, 3);
        assert!(restricted(&facts));
    }

    #[test]
    fn fs_type_mask_follows_the_opentype_bits() {
        // Bit 1 alone restricts; with Preview & Print (bit 2) or Editable (bit 3) it does
        // not (OpenType spec, `OS/2`, `fsType`).
        for (fs_type, want) in [(0x0002, true), (0x0006, false), (0x000A, false), (0, false)] {
            let facts = Facts {
                fs_type: Some(fs_type),
                ..Facts::default()
            };
            assert_eq!(restricted(&facts), want, "{fs_type:#06x}");
        }
        assert!(!restricted(&Facts::default()));
    }

    #[test]
    fn bombs_and_breaks_stay_within_the_bytes() {
        // 10⁵ declared tables (u16 caps at 65 535) and 10⁵ `cmap` subtables over a few bytes;
        // a table offset past the program.
        let mut many = b"\x00\x01\x00\x00\xFF\xFF".to_vec();
        many.extend([0; 6]);
        let facts = read(&many).expect("sfnt");
        assert_eq!(facts.tables, 0);
        let cmap = [0, 0, 0xFF, 0xFF, 0, 3, 0, 1].to_vec();
        let facts = read(&sfnt(&[(b"cmap", cmap)])).expect("sfnt");
        assert_eq!(facts.cmaps, Some(Vec::new()));
        let mut past = sfnt(&[(b"OS/2", vec![0; 10])]);
        past[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(read(&past).expect("sfnt").fs_type, None);
        assert_eq!(read(b"%!PS-AdobeFont"), None);
        assert_eq!(read(b""), None);
    }
}
