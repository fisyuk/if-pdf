//! Creation limits (brief S1-27, R21). All inclusive: the value is `Ok`, one more is `Limit`. The
//! defaults are starting ones, A12 measurements.

/// Limits of the registry [`crate::Draw`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DrawLimits {
    /// Width × height × components of an image before decompression.
    pub image_samples: u64,
    /// Side of an image (a PDF integer, Annex C).
    pub image_dimension: u64,
    /// The whole decompression buffer (a frame of an interlaced PNG).
    pub decode_buffer_bytes: usize,
    /// ICC profile.
    pub icc_bytes: usize,
    /// Font file.
    pub font_bytes: usize,
    /// Glyphs of a font (CID, Annex C).
    pub glyphs_per_font: usize,
    /// Depth of composite glyphs.
    pub composite_depth: usize,
    /// References of composite glyph components to the subset.
    pub composite_refs: usize,
    /// Text characters per call.
    pub text_chars: usize,
    /// Outline segments per call.
    pub outline_segments: usize,
    /// Operator bytes of one `Drawing`.
    pub drawing_bytes: usize,
    /// Registry layers.
    pub layers: usize,
    /// Registry colourants.
    pub inks: usize,
}

impl Default for DrawLimits {
    fn default() -> Self {
        Self {
            image_samples: 1 << 33,
            image_dimension: (1 << 31) - 1,
            decode_buffer_bytes: 256 * 1024 * 1024,
            icc_bytes: 16 * 1024 * 1024,
            font_bytes: 64 * 1024 * 1024,
            glyphs_per_font: 65_535,
            composite_depth: 16,
            composite_refs: 1 << 16,
            text_chars: 1 << 20,
            outline_segments: 1 << 20,
            drawing_bytes: 1 << 30,
            layers: 10_000,
            inks: 10_000,
        }
    }
}
