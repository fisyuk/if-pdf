//! The `pdfwrite` keys (brief S1-47, 'Junction with S1-52', R5, R8): the rows of the table 'gs keys
//! →
//! `Plan`' (`docs/tasks/S1-52/design.md`) as data — key, values, state, gs default (C-4), owner —
//! and the common keys `U` on `pdfwrite` (R5 'On `pdfwrite`'; measurements `measurements.md`, P2,
//! step 0). The classes, the `-h` help and the tests are built from the table.
//!
//! The owner of a row:
//! - 'S1-47' — P2 itself executes it (the base of R8, no action, a write parameter, a refusal with
//!   no
//!   queue);
//! - 'S1-52 P1a' … 'P3' — a part of S1-52 with a `Plan` field; until the field is in `main` —
//!   'not ready' (`switch.not_ready`), connected by the one who lands second;
//! - 'queue N' — a row of the section 'Queue lines' of `docs/tasks/S1-52/design.md`; 'S1-5x' —
//!   a task with a brief: until connected — the refusal `switch.unsupported` (item 6 of the
//!   'Junction
//!   with S1-47' there).

use crate::gs::parse::{Switch, Value};
use crate::gs::switches::{Class, Cond, Decision, When};

/// The state of a row (R5, 'Junction with S1-52').
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    /// The S1-47 base (R8): the pipeline executes it.
    Base,
    /// No action, code 0.
    NoAction,
    /// Not applied: `Warning: switch.ignored`; with `-difPDFStrict` — an error.
    Ignored,
    /// No action if the condition on the selected pages is not violated; otherwise a refusal.
    Cond(Cond),
    /// No action only together with the key `-d<name>=<value>`; otherwise a refusal.
    With(&'static str, &'static str),
    /// The write parameter `Layout::Classic`: an xref table, no object streams.
    Classic,
    /// `-dCompatibilityLevel`: the output version is not below N; N below the document version is a
    /// refusal.
    Version,
    /// The refusal `switch.unsupported`.
    Refused,
    /// The field of the owner part is not yet in `main`: `switch.not_ready`.
    NotReady,
}

impl State {
    /// The class of a key (R5).
    pub fn class(self) -> Class {
        match self {
            State::Base | State::Classic | State::Version => Class::Supported,
            State::NoAction | State::Cond(_) | State::With(..) => Class::NoAction,
            State::Ignored => Class::Ignored,
            State::Refused => Class::Refused,
            State::NotReady => Class::NotReady,
        }
    }
}

/// A row of the `pdfwrite` key table.
#[derive(Clone, Copy, Debug)]
pub struct Key {
    /// Names without `-d`/`-s`.
    pub names: &'static [&'static str],
    pub when: When,
    pub state: State,
    /// The gs default and its source: the value at which the class is the absence of the key (C-4).
    pub default: Option<(&'static str, &'static str)>,
    /// The owner of a row (see the start of the module).
    pub owner: &'static str,
    pub hint: &'static str,
}

const fn key(
    names: &'static [&'static str],
    when: When,
    state: State,
    owner: &'static str,
    hint: &'static str,
) -> Key {
    Key {
        names,
        when,
        state,
        default: None,
        owner,
        hint,
    }
}

/// A 'no action' row of the S1-47 owner with the gs default.
const fn same(
    names: &'static [&'static str],
    when: When,
    default: &'static str,
    source: &'static str,
    hint: &'static str,
) -> Key {
    Key {
        default: Some((default, source)),
        ..key(names, when, NoAction, S147, hint)
    }
}

use State::{Base, Classic, Ignored, NoAction, Refused, Version};

const S147: &str = "S1-47";
/// Owner of the annotation rows (brief S1-57 P3, R5).
const S157: &str = "S1-57";
const S156: &str = "S1-56";
const S158: &str = "S1-58";
/// Hint `-dEmbedAllFonts`, `-dEmbedSubstituteFonts=true` (S1-58 P3, R8).
const EMBED: &str = "embeds the substitutes the engine draws with, except the base 14; warnings for fonts left unembedded";
const ANY: When = When::Any;
const S154: &str = "S1-54";
/// Hint `-dBlackText`, `-dBlackVector` (brief S1-54, CLI part): the class, the record and the
/// differences from gs (a)–(e) and (zh) — a refusal on a stream the step cannot read (coordinator
/// decision 2026-12-06, `review-CLI.md`, 'Coordinator decision (2026-12-06)').
const BLACK: &str = "text (-dBlackText) or paths (-dBlackVector) in gray, RGB, CMYK, CalGray, \
     CalRGB, Lab or ICC colour become black 0 g, or white 1 g when L* >= -dBlackThresholdL and \
     |a*|, |b*| <= -dBlackThresholdC. Unlike gs: (a) under overprint with /OPM 1 an object in \
     DeviceCMYK or in an ICC CMYK equal to the output profile is written 0 0 0 1 k (0 0 0 0 k) \
     and does not knock out, gs writes 0 g (1 g) and knocks out; (b) under /DefaultGray it is \
     written 0 0 0 1 k, gs writes 0 g; (c) the white area is centred on a* = b* = 0, gs shifts \
     the centre by -0.5; (d) without -sDefault*Profile the thresholds use our profiles: the \
     DeviceCMYK boundary is K 0.155, in gs about 0.122; (e) transform.context, exit 1 and no output \
     file where an object colour cannot be written in place, the error names the kind; (f) a \
     non-CMYK -sOutputICCProfile is profile.space, exit 1, gs takes it; (g) a stream with a \
     filter the engine cannot decode is pdf.unsupported, exit 1 and no output file, gs drops \
     such a form from the page and exits 0";
/// Thresholds: any number, as in gs (§6); |v| ≥ 10¹² is a value refusal.
const THRESHOLD: When = When::Range(-999_999_999_999_999, 999_999_999_999_999);
const THRESHOLD_HINT: &str = "any number, as in gs; acts only with -dBlackText or -dBlackVector";
/// Profile keys: the sources of the `-dBlackText`/`-dBlackVector` thresholds, the output one is P
/// (T9);
/// on conversion to gray and RGB — the sources of Device colour and P (`plan::colors`, S1-72 P4).
pub const PROFILES: [&str; 4] = [
    "DefaultGrayProfile",
    "DefaultRGBProfile",
    "DefaultCMYKProfile",
    "OutputICCProfile",
];
/// Keys of 'colour management' without profiles: no action, with `-dBlackText` or
/// `-dBlackVector` — a refusal (`plan::black`). The table rows are by class on conversion to
/// gray and RGB (S1-72 P4): `OverrideICC`, `UseFastColor`, [`COLOUR_QUEUE`], [`COLOUR_INERT`].
pub const COLOUR_MANAGEMENT: &[&str] = &[
    "OverrideICC",
    "UseFastColor",
    "ProofProfile",
    "DeviceLinkProfile",
    "NamedProfile",
    "DeviceNProfile",
    "BlendColorProfile",
    "SourceObjectICC",
    "VectorICCProfile",
    "TextICCProfile",
    "ImageICCProfile",
    "VectorIntent",
    "TextIntent",
    "ImageIntent",
    "VectorBlackPt",
    "TextBlackPt",
    "ImageBlackPt",
    "VectorKPreserve",
    "TextKPreserve",
    "ImageKPreserve",
    "ICCOutputColors",
    "UseCIEColor",
    "NOCIE",
    "NOSUBSTDEVICECOLORS",
    "DeviceGrayToK",
];

/// The keys of queue 12 of S1-52: on conversion — a refusal (`plan::colors`), without it — no
/// action.
pub const COLOUR_QUEUE: &[&str] = &[
    "ProofProfile",
    "DeviceLinkProfile",
    "NamedProfile",
    "DeviceNProfile",
    "BlendColorProfile",
    "SourceObjectICC",
    "VectorICCProfile",
    "TextICCProfile",
    "ImageICCProfile",
    "VectorIntent",
    "TextIntent",
    "ImageIntent",
    "VectorBlackPt",
    "TextBlackPt",
    "ImageBlackPt",
    "VectorKPreserve",
    "TextKPreserve",
    "ImageKPreserve",
    "ICCOutputColors",
];

/// Keys without action also under conversion to gray and RGB (S1-72 P4, item 3).
const COLOUR_INERT: &[&str] = &[
    "UseCIEColor",
    "NOCIE",
    "NOSUBSTDEVICECOLORS",
    "DeviceGrayToK",
];

/// The reason for refusing a key of queue 12 on conversion (`plan::colors`).
/// The text follows 'with -sColorConversionStrategy=<value>: '.
pub const QUEUE_WITH_CONVERSION: &str =
    "not supported yet: proofing, device links and per-object ICC settings (engine queue)";

/// Owner of the rows of conversion to gray and RGB.
const S172: &str = "S1-72 P4";
/// Hint `-sColorConversionStrategy=Gray`, `=RGB` (brief S1-72 P4, item 1).
const GRAY_RGB: &str = "converts colour to DeviceGray or DeviceRGB \
     through ICC profiles: the target is -sOutputICCProfile, without it the built-in sGrey or \
     sRGB; output intents are dropped, PDF/X and PDF/A claims are dropped with conform.dropped \
     warnings; a claim the engine cannot identify is transform.not_ready, exit 1, while there is \
     an output intent (gs drops it)";

/// Owner of the `=CMYK` row and of the Preserve pair (S1-52 'P1d–P3', decision 7).
const S152: &str = "S1-52 P1d–P3";
/// Hint of `-sColorConversionStrategy=CMYK`.
const CMYK: &str = "converts colour to DeviceCMYK through ICC profiles: the target is \
     -sOutputICCProfile, without it the built-in output profile; DeviceCMYK and DeviceGray \
     stay as they are; output intents are dropped, PDF/X and PDF/A claims are dropped with \
     conform.dropped warnings; a claim the engine cannot identify is transform.not_ready, exit \
     1, while there is an output intent (gs drops it); with it -dKPreserve=1 and =2 preserve \
     black where ICC CMYK colour other than the output profile is converted (lcms K only and \
     K plane)";
/// Hint of `-dPreserveSeparation=false`, `-dPreserveDeviceN=false` (S1-52 `measurements.md`,
/// «Step 0.4»; ruling 5b).
const PAIR: &str = "with -sColorConversionStrategy=CMYK, Gray or RGB: spot colours of this \
     kind whose alternate is the Device space of the strategy are converted to it, other spots \
     are kept; without a strategy: refused (gs writes spots as DeviceRGB)";

/// The 'not ready' text of an S1-52 part ('Junction with S1-52', item 6).
pub const TRANSFORM_NOT_READY: &str = "pdfwrite transform not available yet";

// Refusal causes by owner (item 6 of the 'Seam' of S1-52): a task or a queue row.
const Q4: &str =
    "not supported yet: device-independent colour and CMYK images to RGB (engine queue)";
const Q11: &str =
    "not supported yet: removing overprint, transfer, UCR/BG and halftone settings (engine queue)";
const Q13: &str = "not supported yet: filtering object kinds (engine queue)";
const Q14: &str = "not supported yet (engine queue: other pdfwrite features)";
const FIT: &str = "not supported yet: fitting, N-up and auto-rotation (engine queue)";
const S159: &str = "not supported yet: transparency flattening (engine queue)";
/// Owner of the `-dPDFA` rows (brief S1-86, C1–C3, C8).
const S186: &str = "S1-86";
/// Owner of the PDF/X and version rows (brief S1-88, C1).
const S188: &str = "S1-88";
const PDFX: &str = "PDF/X: =1 PDF/X-1a mode, =3 (also no value, true, false, 2) PDF/X-3 mode, \
     both PDF 1.3, transparency flattened; =4 PDF/X-4, PDF 1.6; =1 and =3 write no claim of \
     their own (a pdfmark definition file's /DOCINFO gives GTS_PDFXVersion), =4 writes it when \
     the file conforms; -dPDFACompatibilityPolicy is the policy; the output intent comes from \
     the definition file";
const PDFX_VALUES: &str = "-dPDFX takes 0 to 4, true, false or no value";
const PDFA: &str = "PDF/A-1b, -2b or -3b: level b only, as gs; \
     -dPDFACompatibilityPolicy chooses what happens when the file cannot conform; the output \
     intent comes from a pdfmark definition file given as an input before or after the PDF \
     (/DOCINFO, /OBJ, /PUT); without one the PDF/A rules judge device colour";
const PDFA_VALUES: &str = "-dPDFA takes 1, 2, 3, true, false or no value (PDF/A-1b, -2b, \
     -3b) and 0 (no PDF/A); gs: rangecheck";
const PS: &str = "only through -c setdistillerparams, which is not supported";

const BOXES: &[&str] = &["UseCropBox", "UseTrimBox", "UseBleedBox", "UseArtBox"];
const ALPHA: &[&str] = &["TextAlphaBits", "GraphicsAlphaBits"];

/// The `pdfwrite` key table. The order matters: the first row whose name and value fit is taken;
/// a named key with no fitting row is 'value not supported' (R5).
pub const KEYS: &[Key] = &[
    // The S1-47 base (R8) and the common keys `U` (R5 'On `pdfwrite`').
    key(
        &["OutputFile"],
        ANY,
        Base,
        S147,
        "output file; %d: a file per page; - for stdout",
    ),
    key(&["DEVICE"], ANY, Base, S147, "device"),
    key(
        &["NODISPLAY"],
        When::Bool(true),
        Base,
        S147,
        "null device; stronger than -sDEVICE",
    ),
    key(
        &["FirstPage", "LastPage"],
        When::Integer,
        Base,
        S147,
        "pages of each input after the switch",
    ),
    key(
        &["PageList"],
        ANY,
        Base,
        S147,
        "pages of each input after the switch, items in increasing order",
    ),
    key(
        BOXES,
        When::Bool(true),
        Base,
        S147,
        "MediaBox is the box clipped to MediaBox, other boxes removed; without the box the CropBox stays; with several, the box is chosen per page as on raster devices",
    ),
    same(BOXES, When::Bool(false), "false", "Use.html", "MediaBox"),
    key(
        &["NoUserUnit"],
        When::Bool(true),
        Base,
        S147,
        "/UserUnit removed",
    ),
    same(
        &["NoUserUnit"],
        When::Bool(false),
        "false",
        "Use.html",
        "/UserUnit kept",
    ),
    key(
        &["stdout"],
        When::Name("%stderr"),
        Base,
        S147,
        "interpreter messages to stderr",
    ),
    // `-dFIXEDMEDIA=false` in gs acts as `-dFIXEDMEDIA` (measurement of edits P2, P2-E).
    key(
        &["g", "FIXEDMEDIA"],
        ANY,
        Refused,
        S147,
        "gs sets the page to the sheet size and clips the content to the old MediaBox \
         (-dFIXEDMEDIA=false too); not supported",
    ),
    key(
        &[
            "PAPERSIZE",
            "DEVICEWIDTHPOINTS",
            "DEVICEHEIGHTPOINTS",
            "DEVICEWIDTH",
            "DEVICEHEIGHT",
        ],
        ANY,
        NoAction,
        S147,
        "without -dFIXEDMEDIA the PDF page size wins",
    ),
    key(
        &["r"],
        ANY,
        NoAction,
        S147,
        "resolution of rasterized parts; nothing is rasterized",
    ),
    same(
        ALPHA,
        When::Int(1),
        "1",
        "measurements.md, P1 step 0",
        "no anti-aliasing",
    ),
    key(
        ALPHA,
        When::Ints(&[2, 4]),
        Refused,
        S147,
        "gs refuses it on pdfwrite (rangecheck, exit 255)",
    ),
    key(
        &["Overprint"],
        When::Names(&["simulate", "enable", "disable"]),
        NoAction,
        S147,
        "rendering switch: gs does not apply it on pdfwrite",
    ),
    key(
        &["MaxSpots", "NumRenderingThreads"],
        When::Integer,
        NoAction,
        S147,
        "rendering switch: gs does not apply it on pdfwrite",
    ),
    key(
        &[
            "Compression",
            "TIFFDateTime",
            "PrintSpotCMYK",
            "DownScaleFactor",
            "GridFitTT",
            "AlignToPixels",
            "ColorAccuracy",
            "MaxBitmap",
            "BufferSpace",
            "BandHeight",
            "BandBufferSpace",
        ],
        ANY,
        NoAction,
        S147,
        "rendering switch: gs does not apply it on pdfwrite",
    ),
    key(
        &["MinFeatureSize"],
        ANY,
        Refused,
        "S1-78 P5b",
        "rendering switch of the error diffusion devices; not measured on pdfwrite",
    ),
    key(
        &["NOINTERPOLATE", "InterpolateControl"],
        ANY,
        Refused,
        S147,
        "gs removes /Interpolate from images; not supported",
    ),
    key(
        &["DOINTERPOLATE"],
        When::Bool(true),
        Refused,
        S147,
        "gs sets /Interpolate on images; not supported",
    ),
    same(
        &["DOINTERPOLATE"],
        When::Bool(false),
        "false",
        "measurements.md, edits of P2, P2-E",
        "/Interpolate kept",
    ),
    key(
        &["PDFPassword"],
        ANY,
        Ignored,
        S147,
        "encrypted input is not read",
    ),
    key(
        &[
            "NOPAUSE",
            "BATCH",
            "NOPROMPT",
            "NOPAGEPROMPT",
            "SAFER",
            "NOSAFER",
            "DELAYSAFER",
            "QUIET",
        ],
        ANY,
        NoAction,
        S147,
        "service switch",
    ),
    key(
        &[
            "FONTPATH",
            "FONTMAP",
            "NOFONTMAP",
            "NONATIVEFONTMAP",
            "CIDFSubstPath",
            "CIDFSubstFont",
        ],
        ANY,
        State::Cond(Cond::Fonts),
        S147,
        "substitute fonts: refused if a selected page has a font that is not embedded",
    ),
    key(&["PDFINFO"], ANY, Refused, S147, "use ifpdf info"),
    key(
        &["TrapX", "TrapY"],
        ANY,
        Refused,
        S147,
        "trapping is not part of the engine",
    ),
    key(
        crate::gs::switches::DEBUG_KEYS,
        ANY,
        NoAction,
        S147,
        "gs debugging: none here",
    ),
    key(
        &["DOPDFMARKS"],
        When::Boolean,
        NoAction,
        S147,
        "gs output is the same with and without it (measured)",
    ),
    // Colour (the S1-52 table).
    key(
        &["ColorConversionStrategy"],
        When::Name("CMYK"),
        Base,
        S152,
        CMYK,
    ),
    same(
        &["ColorConversionStrategy"],
        When::Name("LeaveColorUnchanged"),
        "LeaveColorUnchanged",
        "VectorDevices.html",
        "colour unchanged",
    ),
    key(
        &["ColorConversionStrategy"],
        When::Names(&["Gray", "RGB"]),
        Base,
        S172,
        GRAY_RGB,
    ),
    key(
        &["ColorConversionStrategy"],
        When::Names(&[
            "UseDeviceIndependentColor",
            "UseDeviceIndependentColorForImages",
            "sRGB",
        ]),
        Refused,
        "queue 4",
        Q4,
    ),
    key(
        &["ConvertCMYKImagesToRGB"],
        When::Bool(true),
        Refused,
        "queue 4",
        Q4,
    ),
    same(
        &["ConvertCMYKImagesToRGB"],
        When::Bool(false),
        "false",
        "VectorDevices.html",
        "CMYK images unchanged",
    ),
    // Profiles (S1-54, CLI part): `Base` — `plan::black` reads them; after the first input they are
    // not applied (`switch.ignored`, brief S1-47 P6b, item 1 (a)); without `-dBlackText`/
    // `-dBlackVector` there is no action.
    key(
        &PROFILES,
        ANY,
        Base,
        S154,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: -sDefault*Profile are the sources of \
         Device colour (a profile of another colour space is profile.space, exit 1) and \
         -sOutputICCProfile is the target profile; sources for the -dBlackText/-dBlackVector \
         thresholds, the output profile sets the page CMYK they write in; otherwise no effect",
    ),
    key(
        &["OverrideICC"],
        ANY,
        NoAction,
        S147,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: ICCBased colour is converted from the \
         -sDefault*Profile with the same number of components instead of its embedded profile; \
         no effect without colour conversion; refused with -dBlackText or -dBlackVector",
    ),
    key(
        &["UseFastColor"],
        ANY,
        NoAction,
        S147,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: true is refused (conversion only through \
         ICC profiles), false has no effect; no effect without colour conversion; refused with \
         -dBlackText or -dBlackVector",
    ),
    key(
        COLOUR_QUEUE,
        ANY,
        NoAction,
        S147,
        "refused with -sColorConversionStrategy=CMYK, Gray or RGB (engine queue); no effect without \
         colour conversion; refused with -dBlackText or -dBlackVector",
    ),
    key(
        COLOUR_INERT,
        ANY,
        NoAction,
        S147,
        "no effect, also with -sColorConversionStrategy=CMYK, Gray or RGB; refused with -dBlackText or \
         -dBlackVector",
    ),
    key(
        &["RenderIntent"],
        When::Ints(&[0, 1, 2, 3]),
        NoAction,
        S147,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: one rendering intent for all objects (0 \
         perceptual, 1 relative colorimetric, 2 saturation, 3 absolute colorimetric), without \
         it the intent of each object; no effect without colour conversion",
    ),
    key(
        &["BlackPtComp"],
        When::Ints(&[0, 1]),
        NoAction,
        S147,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: 0 turns off black point compensation where \
         the document does not set it, without it on; no effect without colour conversion",
    ),
    // Brief S1-54-Ch3b, decision 8: the last value at `=CMYK` sets the lcms mode
    // (`plan::colors`); no effect elsewhere, as before.
    key(
        &["KPreserve"],
        When::Ints(&[0, 1, 2]),
        NoAction,
        S154,
        "black preservation: with -sColorConversionStrategy=CMYK the last value 1 (lcms K only) \
         or 2 (lcms K plane) acts where ICC CMYK colour other than the output profile is \
         converted (fills, strokes, text, images, shadings, Indexed tables, spot alternates), \
         not on RGB, grey or Lab colour, at the rendering intents other than absolute \
         colorimetric, so not with -dRenderIntent=3; 0, -sColorConversionStrategy=Gray or RGB \
         and no strategy: no effect; 1 and 2 refused with -dBlackText or -dBlackVector",
    ),
    key(
        &["UsePDFX3Profile", "UseOutputIntent"],
        ANY,
        Refused,
        "queue 'DeviceCMYK through the intent profile'",
        "not supported yet: DeviceCMYK through the output intent profile (engine queue)",
    ),
    same(
        &["ICCProfilesDir"],
        ANY,
        "gs profile folder",
        "Use.html",
        "the engine profiles are built in, profile paths are read from the current folder; \
         refused with -sColorConversionStrategy=CMYK, Gray or RGB and with -dBlackText or -dBlackVector",
    ),
    key(
        &["PostRenderProfile"],
        ANY,
        Refused,
        S147,
        "gs does not open pdfwrite with it",
    ),
    key(
        &["ProcessColorModel"],
        When::Names(&["DeviceGray", "DeviceRGB", "DeviceCMYK"]),
        NoAction,
        S147,
        "process colour model: no effect, also with -sColorConversionStrategy=CMYK, Gray or RGB, which \
         sets the target model",
    ),
    same(
        &["BlendConversionStrategy"],
        When::Name("Simple"),
        "Simple",
        "VectorDevices.html",
        "blending space conversion",
    ),
    key(
        &["BlendConversionStrategy"],
        When::Name("None"),
        NoAction,
        S147,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: transparency group colour spaces are kept; \
         no effect without colour conversion",
    ),
    key(
        &["BlendConversionStrategy"],
        When::Name("Managed"),
        Refused,
        "queue 4",
        "not supported yet: ICC-managed blending space conversion (engine queue)",
    ),
    same(
        &["PreserveSeparation", "PreserveDeviceN"],
        When::Bool(true),
        "true",
        "VectorDevices.html; S1-51 measurements.md",
        "spot colours kept",
    ),
    key(
        &["PreserveSeparation", "PreserveDeviceN"],
        When::Bool(false),
        Base,
        S152,
        PAIR,
    ),
    same(
        &["PreserveOverprintSettings"],
        When::Bool(true),
        "true",
        "S1-52 measurements.md §9a",
        "overprint kept",
    ),
    key(
        &["PreserveOverprintSettings"],
        When::Bool(false),
        Refused,
        "queue 11",
        Q11,
    ),
    same(
        &["TransferFunctionInfo"],
        When::Name("Preserve"),
        "/Preserve",
        "VectorDevices.html",
        "transfer functions kept",
    ),
    key(
        &["TransferFunctionInfo"],
        When::Names(&["Remove", "Apply"]),
        Refused,
        "queue 11",
        Q11,
    ),
    same(
        &["UCRandBGInfo"],
        When::Name("Preserve"),
        "/Preserve",
        "S1-52 measurements.md §11",
        "UCR and BG kept",
    ),
    key(
        &["UCRandBGInfo"],
        When::Name("Remove"),
        Refused,
        "queue 11",
        Q11,
    ),
    key(
        &["PreserveHalftoneInfo"],
        When::Bool(true),
        NoAction,
        S147,
        "halftones kept",
    ),
    Key {
        default: Some(("false", "VectorDevices.html; S1-52 measurements.md §11")),
        ..key(
            &["PreserveHalftoneInfo"],
            When::Bool(false),
            State::Cond(Cond::Halftone),
            "S1-47; refusal — queue 11",
            "gs removes /HT: refused if a selected page has one",
        )
    },
    same(
        &["OPM"],
        When::Integer,
        "1",
        "VectorDevices.html",
        "overprint mode kept",
    ),
    same(
        &["DefaultRenderingIntent"],
        When::Name("Default"),
        "/Default",
        "VectorDevices.html",
        "rendering intents kept",
    ),
    key(
        &["DefaultRenderingIntent"],
        When::Names(&[
            "Perceptual",
            "Saturation",
            "RelativeColorimetric",
            "AbsoluteColorimetric",
        ]),
        Refused,
        "queue 14",
        Q14,
    ),
    // Black (S1-54, CLI part): `plan::black` → `ifpdf_transform::Plan::black`. `Base` for both
    // `false` and the thresholds: the plan reads them, after the first input — `switch.ignored`.
    key(
        &["BlackText", "BlackVector"],
        When::Bool(true),
        Base,
        S154,
        BLACK,
    ),
    Key {
        default: Some(("false", "Use.html")),
        ..key(
            &["BlackText", "BlackVector"],
            When::Bool(false),
            Base,
            S154,
            "as without the switch",
        )
    },
    Key {
        default: Some(("90", "Use.html")),
        ..key(&["BlackThresholdL"], THRESHOLD, Base, S154, THRESHOLD_HINT)
    },
    Key {
        default: Some(("3", "Use.html")),
        ..key(&["BlackThresholdC"], THRESHOLD, Base, S154, THRESHOLD_HINT)
    },
    // Images (brief S1-56, 'gs keys → `ImagePlan`'; the plan is collected in `images.rs`).
    key(
        &[
            "DownsampleColorImages",
            "DownsampleGrayImages",
            "DownsampleMonoImages",
        ],
        When::Bool(false),
        NoAction,
        S147,
        "images kept",
    ),
    key(
        &[
            "DownsampleColorImages",
            "DownsampleGrayImages",
            "DownsampleMonoImages",
        ],
        When::Bool(true),
        Base,
        S156,
        "downsampling",
    ),
    key(
        &["AutoFilterColorImages", "AutoFilterGrayImages"],
        When::Boolean,
        Base,
        S156,
        "filter choice of the downsampled (true: lossless images recompressed as gs; false: -d*ImageFilter, /DCTEncode recompresses with loss)",
    ),
    key(
        &["EncodeColorImages", "EncodeGrayImages", "EncodeMonoImages"],
        When::Bool(false),
        Base,
        S156,
        "rewritten images without a filter",
    ),
    key(
        &[
            "EncodeColorImages",
            "EncodeGrayImages",
            "EncodeMonoImages",
            "DetectDuplicateImages",
        ],
        When::Boolean,
        NoAction,
        S147,
        "write structure: image samples kept",
    ),
    key(
        &["PassThroughJPEGImages"],
        When::Boolean,
        Base,
        S156,
        "JPEG recompression (true: with /SMask or a color key, as gs; false: all)",
    ),
    key(
        &["PassThroughJPXImages"],
        When::Bool(true),
        NoAction,
        S147,
        "images kept",
    ),
    key(
        &["PassThroughJPXImages"],
        When::Bool(false),
        Base,
        S156,
        "JPEG 2000 recompression",
    ),
    key(
        &["ColorImageDepth", "GrayImageDepth", "MonoImageDepth"],
        When::Int(-1),
        NoAction,
        S147,
        "image depth kept",
    ),
    key(
        &["ColorImageDepth", "GrayImageDepth"],
        When::Ints(&[1, 2, 4, 8]),
        Base,
        S156,
        "depth of the downsampled",
    ),
    key(
        &["ColorImageDepth", "GrayImageDepth"],
        When::Int(16),
        NoAction,
        S147,
        "image depth kept",
    ),
    key(
        &["MonoImageDepth"],
        When::Int(1),
        NoAction,
        S147,
        "image depth kept",
    ),
    key(
        &["ColorImageDepth", "GrayImageDepth", "MonoImageDepth"],
        When::Integer,
        Refused,
        S147,
        "this value is not supported",
    ),
    key(
        &[
            "ColorImageResolution",
            "GrayImageResolution",
            "MonoImageResolution",
        ],
        When::Integer,
        Base,
        S156,
        "target resolution of downsampling",
    ),
    key(
        &[
            "ColorImageResolution",
            "GrayImageResolution",
            "MonoImageResolution",
        ],
        ANY,
        Refused,
        S156,
        "rangecheck: an integer is required, as gs",
    ),
    key(
        &[
            "ColorImageDownsampleThreshold",
            "GrayImageDownsampleThreshold",
            "MonoImageDownsampleThreshold",
        ],
        ANY,
        Base,
        S156,
        "downsampling threshold",
    ),
    key(
        &["ColorImageDownsampleType", "GrayImageDownsampleType"],
        When::Names(&["Subsample", "Average", "Bicubic"]),
        Base,
        S156,
        "downsampling type",
    ),
    key(
        &["MonoImageDownsampleType"],
        When::Name("Subsample"),
        Base,
        S156,
        "downsampling type",
    ),
    key(
        &["MonoImageDownsampleType"],
        When::Names(&["Average", "Bicubic"]),
        Ignored,
        S156,
        "monochrome images are downsampled only by /Subsample, as gs",
    ),
    key(
        &["ColorImageFilter", "GrayImageFilter"],
        When::Names(&["DCTEncode", "FlateEncode"]),
        Base,
        S156,
        "filter of the rewritten with -dAutoFilter*Images=false",
    ),
    key(
        &["ColorImageFilter", "GrayImageFilter"],
        When::Name("LZWEncode"),
        Ignored,
        S156,
        "written as /FlateEncode",
    ),
    key(
        &["ColorImageFilter", "GrayImageFilter"],
        When::Names(&["RunLengthEncode", "JPXEncode"]),
        Refused,
        S147,
        "this filter is refused by gs",
    ),
    key(
        &["MonoImageFilter"],
        When::Names(&["CCITTFaxEncode", "FlateEncode"]),
        Base,
        S156,
        "filter of the rewritten monochrome images",
    ),
    key(
        &["MonoImageFilter"],
        When::Names(&["RunLengthEncode", "LZWEncode"]),
        Ignored,
        S156,
        "written as /FlateEncode",
    ),
    key(
        &[
            "JPEGQ",
            "QFactor",
            "MaxInlineImageSize",
            "MaxShadingBitmapSize",
        ],
        ANY,
        NoAction,
        S147,
        "no effect without downsampling or recompression",
    ),
    key(
        &["PDFSETTINGS"],
        When::Names(&["default", "screen", "ebook", "printer", "prepress"]),
        Refused,
        "queue 1 (S1-56)",
        "a set of gs defaults that change the content; not supported yet (engine queue: PDFSETTINGS sets)",
    ),
    key(
        &[
            "ColorImageDict",
            "ColorACSImageDict",
            "GrayImageDict",
            "GrayACSImageDict",
            "MonoImageDict",
            "AlwaysEmbed",
            "NeverEmbed",
            "AlwaysOutline",
            "NeverOutline",
        ],
        ANY,
        Refused,
        "S1-47 R6",
        PS,
    ),
    // Fonts and text.
    // Embedding fonts (S1-58 P3, R1, R8): `pdfwrite::plan::embed`.
    key(&["EmbedAllFonts"], When::Boolean, Base, S158, EMBED),
    key(
        &["EmbedSubstituteFonts"],
        When::Bool(true),
        Base,
        S158,
        EMBED,
    ),
    // `Base`, not `NoAction`: `plan::embed` reads `false`, so after the first input —
    // `switch.ignored`, like `true`; gs does not apply it there (diff review P3, item 1; brief
    // S1-47 P6b, item 1 (a)).
    key(
        &["EmbedSubstituteFonts"],
        When::Bool(false),
        Base,
        S158,
        "substitutes not embedded; cancels -dEmbedAllFonts",
    ),
    // Not `Ignored`: the `switch.ignored` line only at embedding (S1-58 P3, R4).
    key(
        &["SubsetFonts"],
        When::Boolean,
        NoAction,
        S158,
        "with font embedding, false is ignored: subsets written",
    ),
    key(
        &["CompressFonts", "ToUnicodeForStdEnc"],
        When::Boolean,
        NoAction,
        S147,
        "write structure: embedded fonts kept",
    ),
    key(
        &["MaxSubsetPct"],
        When::Integer,
        NoAction,
        S147,
        "write structure: embedded fonts kept",
    ),
    same(
        &["CannotEmbedFontPolicy"],
        ANY,
        "/Warning",
        "VectorDevices.html",
        "no effect",
    ),
    key(
        &["NoOutputFonts"],
        When::Bool(true),
        Base,
        "S1-55",
        "text to outlines",
    ),
    same(
        &["NoOutputFonts"],
        When::Bool(false),
        "false",
        "VectorDevices.html",
        "text kept as text",
    ),
    same(
        &["UseOCR"],
        When::Name("Never"),
        "Never",
        "VectorDevices.html",
        "no OCR",
    ),
    key(
        &["UseOCR"],
        When::Names(&["AsNeeded", "Always"]),
        Refused,
        "queue 14",
        Q14,
    ),
    // Annotations — S1-57 rows (its 'Seam with S1-52 and S1-47', item 2; brief P3, R5). Any of the
    // four keys anywhere in the line turns on the `annotations` operation (R7); without them — a
    // copy (S-3). A default value is also a request for the action (S-4): without a key gs stamps
    // or removes annotations outside D and removes `/AcroForm`.
    key(
        &["PreserveAnnots", "ShowAnnots", "Printed", "ShowAcroForm"],
        When::Bool(true),
        Base,
        S157,
        "annotations as gs: kept set stays, others flattened when printable, else removed; /AcroForm removed. By the standard: /OC of an annotation kept, a popup goes with its parent, /Popup and /Parent links kept; an annotation that needs a generated appearance is refused",
    ),
    key(
        &["ShowAcroForm"],
        When::Bool(false),
        Base,
        S157,
        "as -dShowAcroForm=true: gs output does not depend on it",
    ),
    key(
        &["ShowAnnots"],
        When::Bool(false),
        Base,
        S157,
        "all annotations and their appearances removed; /AcroForm removed",
    ),
    key(
        &["PreserveAnnots"],
        When::Bool(false),
        Base,
        S157,
        "no annotation stays: each is flattened when printable, else removed; /AcroForm removed",
    ),
    key(
        &["Printed"],
        When::Bool(false),
        Base,
        S157,
        "annotations outside the kept set are flattened when visible on screen (not Hidden, not NoView) rather than when printable; content layers untouched",
    ),
    // Version, transparency, standards.
    key(
        &["CompatibilityLevel"],
        When::Levels(&[1300, 1400, 1500, 1600, 1700]),
        Version,
        S188,
        "the output version is N: a higher input version is lowered (transparency flattened \
         below 1.4 to a CMYK output profile, optional content resolved below 1.5); features the \
         level cannot carry are refused (version.lower)",
    ),
    key(
        &["CompatibilityLevel"],
        When::Levels(&[2000]),
        Version,
        S188,
        "PDF 2.0 header, nothing else; refused when a graphics state has transfer functions \
         (gs applies them)",
    ),
    key(
        &["CompatibilityLevel"],
        When::Range(1000, 1299),
        Refused,
        S188,
        "the lowest level is 1.3",
    ),
    key(
        &["CompatibilityLevel"],
        When::Range(1701, 1999),
        Refused,
        "queue 8",
        "gs writes PDF 2.0 and applies transfer functions; not supported yet (engine queue)",
    ),
    same(
        &["HaveTransparency"],
        When::Bool(true),
        "true",
        "VectorDevices.html",
        "transparency kept",
    ),
    key(
        &["HaveTransparency"],
        When::Bool(false),
        Refused,
        "S1-59 (queue 7); CLI keys — S1-47",
        S159,
    ),
    key(
        &["HaveTrueTypes", "PatternImagemask", "MaxClipPathSize"],
        ANY,
        NoAction,
        S147,
        "acts only below PDF 1.3, which the engine does not write",
    ),
    key(&["PDFX"], When::Boolean, Base, S188, PDFX),
    key(&["PDFX"], When::IntIn(1, 4), Base, S188, PDFX),
    key(&["PDFX"], When::IntIn(0, 0), NoAction, S188, "no PDF/X"),
    key(&["PDFX"], ANY, Refused, S188, PDFX_VALUES),
    key(
        &["PDFXTrimBoxToMediaBoxOffset", "PDFXBleedBoxToTrimBoxOffset"],
        ANY,
        Refused,
        S188,
        "gs takes these offsets only from PostScript setdistillerparams, which the engine does not run",
    ),
    key(
        &["PDFXSetBleedBoxToMediaBox"],
        When::Boolean,
        NoAction,
        S188,
        "no effect without the box offsets, as gs",
    ),
    key(
        &["PDFXSetBleedBoxToMediaBox"],
        ANY,
        Refused,
        S188,
        "-dPDFXSetBleedBoxToMediaBox takes true or false",
    ),
    key(&["PDFA"], When::IntIn(1, 3), Base, S186, PDFA),
    key(
        &["PDFA"],
        When::Boolean,
        Base,
        S186,
        "true, false and no value: PDF/A-1b, as gs",
    ),
    key(
        &["PDFA"],
        When::IntIn(0, 0),
        NoAction,
        S186,
        "no PDF/A; a definition file still applies",
    ),
    key(&["PDFA"], ANY, Refused, S186, PDFA_VALUES),
    key(
        &["PDFACompatibilityPolicy"],
        When::Integer,
        Base,
        S186,
        "with -dPDFA or -dPDFX: 0 (gs default) writes the file without the claim when it cannot \
         conform, 1 removes what breaks the claim, 2 refuses (exit 1, no file; gs writes the \
         claim); other integers act as 0 with a pdfa.policy warning; no effect without -dPDFA \
         or -dPDFX",
    ),
    key(
        &["PDFSTOPONERROR"],
        ANY,
        Base,
        "S1-61; content check — S1-130",
        "any value: inputs after it are repaired only where gs repairs them with this switch, \
         and refused where gs pdfwrite stops on their written pages (exit 1, nothing is written)",
    ),
    key(
        &["PDFSTOPONWARNING"],
        ANY,
        Ignored,
        S147,
        "service switch: not applied",
    ),
    // Write structure and metadata.
    key(
        &[
            "CompressPages",
            "CompressStreams",
            "UseFlateCompression",
            "LZWEncodePages",
            "ASCII85EncodePages",
            "UseBrotli",
            "StreamEffort",
        ],
        ANY,
        NoAction,
        S147,
        "write structure",
    ),
    key(
        &["WriteXRefStm", "WriteObjStms"],
        When::Bool(true),
        NoAction,
        S147,
        "layout as in the input",
    ),
    key(
        &["WriteXRefStm", "WriteObjStms"],
        When::Bool(false),
        Classic,
        S147,
        "classic xref table, no object streams",
    ),
    key(
        &["AutoRotatePages"],
        When::Name("None"),
        NoAction,
        S147,
        "/Rotate kept",
    ),
    key(
        &["AutoRotatePages"],
        When::Names(&["PageByPage", "All"]),
        Refused,
        "queue 'Fitting, N-up, auto-rotation'",
        FIT,
    ),
    key(
        &["PDFFitPage", "FitPage", "NupControl"],
        ANY,
        Refused,
        "queue 'Fitting, N-up, auto-rotation'",
        FIT,
    ),
    same(
        &["ModifiesPageSize", "ModifiesPageOrder"],
        When::Bool(false),
        "false",
        "VectorDevices.html",
        "boxes and outlines kept",
    ),
    key(
        &["ModifiesPageSize", "ModifiesPageOrder"],
        When::Bool(true),
        Refused,
        "queue 14",
        Q14,
    ),
    same(
        &["FastWebView"],
        When::Bool(false),
        "false",
        "VectorDevices.html",
        "not linearized",
    ),
    key(
        &["FastWebView"],
        When::Bool(true),
        Refused,
        "queue 'Linearization'",
        "not supported yet: linearization (engine queue)",
    ),
    key(
        &[
            "OmitInfoDate",
            "OmitID",
            "OmitXMP",
            "DocumentUUID",
            "InstanceUUID",
            "DocumentTimeSeq",
        ],
        ANY,
        NoAction,
        S147,
        "no new dates, /ID or XMP are written; the input ones stay",
    ),
    key(
        &[
            "OwnerPassword",
            "UserPassword",
            "Permissions",
            "EncryptionR",
            "KeyLength",
        ],
        ANY,
        Refused,
        "queue 14",
        Q14,
    ),
    same(
        &["PreserveMarkedContent", "WantsOptionalContent"],
        When::Bool(true),
        "true",
        "VectorDevices.html",
        "marked content and layers kept",
    ),
    key(
        &["PreserveMarkedContent", "WantsOptionalContent"],
        When::Bool(false),
        Refused,
        "queue 14",
        Q14,
    ),
    key(
        &["NO_PDFMARK_OUTLINES", "NOTRANSPARENCY"],
        ANY,
        Refused,
        "queue 14",
        Q14,
    ),
    key(
        &["FILTERIMAGE", "FILTERTEXT", "FILTERVECTOR"],
        ANY,
        Refused,
        "queue 13",
        Q13,
    ),
    key(
        &[
            "AntiAliasColorImages",
            "AntiAliasGrayImages",
            "AntiAliasMonoImages",
            "AutoPositionEPSFiles",
            "Binding",
            "CalGrayProfile",
            "CalRGBProfile",
            "CalCMYKProfile",
            "sRGBProfile",
            "ConvertImagesToIndexed",
            "CreateJobTicket",
            "DetectBlends",
            "DoThumbnails",
            "EmitDSCWarnings",
            "StartPage",
            "EndPage",
            "ImageMemory",
            "Optimize",
            "PreserveCopyPage",
            "PreserveEPSInfo",
            "PreserveOPIComments",
            "UsePrologue",
            "LockDistillerParams",
            "CoreDistVersion",
            "OffOptimizations",
        ],
        ANY,
        NoAction,
        S147,
        "no effect (VectorDevices.html)",
    ),
    key(
        &[
            "ParseDSCComments",
            "ParseDSCCommentsForDocInfo",
            "DSCEncoding",
            "UNROLLFORMS",
            "DoNumCopies",
        ],
        ANY,
        NoAction,
        S147,
        "PostScript input only",
    ),
    key(
        &[
            "ProduceDSC",
            "CompressEntireFile",
            "RotatePages",
            "FitPages",
            "CenterPages",
            "SetPageSize",
            "PSDocOptions",
            "PSPageOptions",
            "TextFormat",
            "CompressMode",
        ],
        ANY,
        NoAction,
        S147,
        "switch of another device",
    ),
    // Brief S1-123 D1: measure s1123_font, `gs_pw:nc_pw`.
    key(
        &["NOCACHE"],
        ANY,
        NoAction,
        "S1-123",
        "gs output is the same with and without it, but for its %%Invocation comment (measured)",
    ),
];

/// The result of the key row search ([`find`]).
#[derive(Clone, Copy, Debug)]
pub enum Found {
    /// The first row whose name and value fit.
    Row(&'static Key),
    /// The key is named in the table, but the value fits no row.
    Value,
    /// The key is not in the table.
    Absent,
}

/// A key row in [`KEYS`].
pub fn find(switch: &Switch) -> Found {
    let mut named = false;
    for key in KEYS
        .iter()
        .filter(|k| k.names.contains(&switch.name.as_str()))
    {
        named = true;
        if key.when.matches(&switch.value) {
            return Found::Row(key);
        }
    }
    if named { Found::Value } else { Found::Absent }
}

/// The class of a key on `pdfwrite`; `None` — the key is not in the table (the class is decided by
/// R5: a help key —
/// 'not classified', the others — 'not applied').
pub fn classify(switch: &Switch) -> Option<Decision> {
    match find(switch) {
        Found::Value => Some(Decision {
            class: Class::Refused,
            cond: None,
            with: None,
            hint: "this value is not supported",
        }),
        Found::Absent => None,
        Found::Row(key) => Some(Decision {
            class: key.state.class(),
            cond: match key.state {
                State::Cond(cond) => Some(cond),
                _ => None,
            },
            with: match key.state {
                State::With(name, value) => Some((name, value)),
                _ => None,
            },
            hint: key.hint,
        }),
    }
}

/// The state of the key, if the row exists.
pub fn state(switch: &Switch) -> Option<State> {
    match find(switch) {
        Found::Row(key) => Some(key.state),
        Found::Value | Found::Absent => None,
    }
}

/// The version of `-dCompatibilityLevel` (the `Version` row): N in thousandths → `(major, minor)`.
pub fn level(value: &Value) -> Option<(u8, u8)> {
    let milli = When::milli(value)?;
    let major = u8::try_from(milli / 1000).ok()?;
    let minor = u8::try_from((milli % 1000) / 100).ok()?;
    Some((major, minor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gs::parse::{Item, parse};

    fn switch(raw: &str) -> Switch {
        let args = vec![raw.to_owned()];
        parse(&args, &mut |_| Err(String::new()))
            .expect("switch")
            .into_iter()
            .find_map(|item| match item {
                Item::Switch(s) => Some(s),
                _ => None,
            })
            .expect("a switch")
    }

    /// E4: `-dPDFX` forms of D1 → a base row or off; `=5`, `=-1` and the offset keys refused;
    /// `-dPDFXSetBleedBoxToMediaBox=false` no action; the levels: 1.3 → `Version` (lowering),
    /// 1.2 refused, 2.0 → `Version` (raise). Catches bare `-dPDFX` or `=false` taken as off.
    #[test]
    fn pdfx_and_level_rows() {
        for raw in [
            "-dPDFX",
            "-dPDFX=true",
            "-dPDFX=false",
            "-dPDFX=1",
            "-dPDFX=3",
            "-dPDFX=4",
        ] {
            assert_eq!(state(&switch(raw)), Some(State::Base), "{raw}");
        }
        assert_eq!(state(&switch("-dPDFX=0")), Some(State::NoAction));
        for raw in [
            "-dPDFX=5",
            "-dPDFX=-1",
            "-dPDFXTrimBoxToMediaBoxOffset=1",
            "-dPDFXBleedBoxToTrimBoxOffset=1",
            "-dCompatibilityLevel=1.2",
        ] {
            assert_eq!(state(&switch(raw)), Some(State::Refused), "{raw}");
        }
        assert_eq!(
            state(&switch("-dPDFXSetBleedBoxToMediaBox=false")),
            Some(State::NoAction)
        );
        for raw in ["-dCompatibilityLevel=1.3", "-dCompatibilityLevel=2.0"] {
            assert_eq!(state(&switch(raw)), Some(State::Version), "{raw}");
        }
    }
}
