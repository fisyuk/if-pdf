//! Info data (brief S1-9, R13, 'Contract'): one type hierarchy with `Serialize` and `JsonSchema`,
//! `deny_unknown_fields` on every struct; doc comments are the descriptions of the schema fields.
use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Serialize;

/// The data schema number: it grows with any change to the schema (R13).
pub const SCHEMA: u32 = 8;

/// A page group: pairs `[first, last]` in ascending order, numbers from 1.
pub type Pages = Vec<[u32; 2]>;

/// File information without rendering.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Data {
    /// The data schema number.
    pub schema: u32,
    pub file: FileData,
    /// The number of pages of the document (above `u32::MAX` it is `u32::MAX`); equal to the sum of
    /// the lengths of the groups `pages[].numbers`.
    pub page_count: u32,
    /// The pages whose information is not in the lists `inks`, `color_spaces`, `fonts`, `images`:
    /// the numbers of the `pages` entries with `error` (the core does not read the page, or the
    /// call limit was hit, `info.limit`). Empty means the lists are complete. Judge the
    /// completeness of the lists by `unread`, not by the report status.
    pub unread: Pages,
    /// The trailer `/Info`: the key is a name, the value is a text string or a name (`/Trapped`).
    /// Values of other types are skipped with `info.value`.
    pub document_info: BTreeMap<String, String>,
    /// The kind of the value of each read key of the trailer `/Info` (the key is as in
    /// `document_info`); `null` and unread mean there is no key; no `/Info` means empty. With no
    /// `Trapped` key, it is `Unknown` by ISO 32000-1 Table 317; there is no substitution of its
    /// own: the fact is what is in the file. PDF/X requires the name `True` or `False` (NPES PDF/X
    /// Application Notes §2.17).
    pub document_info_kinds: BTreeMap<String, ValueKind>,
    /// The catalog has `/Metadata`, a stream (XMP).
    pub xmp: bool,
    /// The properties of the XMP packet of the catalog. The values are what the file declares, not
    /// a check of conformance to a standard.
    pub metadata: MetadataData,
    /// The elements of the catalog `/OutputIntents`, in order. An `/OutputIntents` the core refuses
    /// is read as absent: empty, with a note carrying the refusal code.
    pub output_intents: Vec<IntentData>,
    /// The layers (`/OCProperties /OCGs`) in order; no `/OCProperties` means empty. A
    /// `/OCProperties` the core refuses is read as absent: empty, and the lists count all optional
    /// content visible; a note carries the refusal code.
    pub layers: Vec<LayerData>,
    /// Pages: equal information is one entry with a group of numbers, taken from the first page.
    pub pages: Vec<PageData>,
    /// Inks: by kind (`spot`, `process`, `all`), then by the bytes of the name.
    pub inks: Vec<InkData>,
    /// The colour spaces of visible drawing, except Separation and DeviceN (their names are in
    /// `inks`): by family and component count.
    pub color_spaces: Vec<ColorSpaceData>,
    /// The embedded ICC profiles of the `ICCBased` spaces of `color_spaces`: of a fill, stroke,
    /// shading, image or inline image, Indexed and Pattern expanded to the base, a `/DefaultGray`,
    /// `/DefaultRGB` or `/DefaultCMYK` that replaces a device colour included; not the alternates
    /// of Separation, DeviceN and `ICCBased`, nor the `/CS` of a transparency group. One entry per
    /// profile bytes (`profile.sha256`) and component count, whatever the objects; by
    /// `profile.description` (`null` first), then `profile.sha256`, then `components`. A profile
    /// that is not read (a decode error, an image filter) has no entry and a note. The list is
    /// complete when `unread` is empty and no `info.limit` note names the profiles of drawing.
    pub profiles: Vec<ProfileUseData>,
    /// The shown fonts: by name, object number and the other fields.
    pub fonts: Vec<FontData>,
    /// The drawn image XObjects and their masks: by object number.
    pub images: Vec<ImageData>,
}

/// The kind of a dictionary value.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ValueKind {
    /// A string.
    String,
    /// A name.
    Name,
    /// A boolean.
    Boolean,
    /// Other: a number, array, dictionary, stream.
    Other,
}

/// The XMP packet `/Metadata` of the catalog (XMP Part 1): the properties of the top
/// `rdf:Description` elements by namespace URI and local name, as an attribute or a simple element;
/// the first in document order, the text as in the file (white-space is not stripped), not longer
/// than 1 024 characters.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MetadataData {
    /// The packet is decompressed, passed the limits and parsed as XML; otherwise `false`, the
    /// values are `null`, the reason is in the note (no `/Metadata` means no note).
    pub read: bool,
    /// `GTS_PDFXVersion` of the namespace `http://www.npes.org/pdfx/ns/id/` (`pdfxid`): a claim of
    /// the PDF/X part, not conformance.
    pub gts_pdfx_version: Option<String>,
    /// `Trapped` of the namespace `http://ns.adobe.com/pdf/1.3/` (`pdf:Trapped`).
    pub trapped: Option<String>,
}

/// The file.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileData {
    /// The length of the source bytes.
    pub bytes: u64,
    /// SHA-256 of the source bytes, lower-case hex.
    pub sha256: String,
    /// The header version, `"1.7"`.
    pub header: String,
    /// The effective version: the greater of the header and the catalog `/Version`.
    pub version: String,
    /// The catalog `/Version` if it is a name 'digits.digits'.
    pub catalog_version: Option<String>,
    /// The trailer `/ID`: two strings, lower-case hex; `null` if it is not an array of two strings.
    pub id: Option<[String; 2]>,
    /// The distinct repair codes `pdf.repair_*` that `info` received (opening, document, page and
    /// `/Contents` reads), in ascending order; `[]` means the input was not repaired.
    /// There is no count and no set of kinds.
    pub repairs: Vec<String>,
}

/// Output intent.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IntentData {
    /// `/S`.
    pub subtype: Option<String>,
    /// `/OutputConditionIdentifier`.
    pub condition_identifier: Option<String>,
    /// `/OutputCondition`.
    pub condition: Option<String>,
    /// `/N` of the `/DestOutputProfile` stream.
    pub profile_components: Option<u32>,
    /// `/RegistryName`, a text string (the URI of the printing condition registry).
    pub registry_name: Option<String>,
    /// `/Info`, a text string.
    pub info: Option<String>,
    /// The key `/DestOutputProfileRef` is present (a reference to an external profile, PDF/X-4p);
    /// its content is not read.
    pub profile_ref: bool,
    /// The embedded profile `/DestOutputProfile`: no key, a decompression error or the profile
    /// count limit gives `null`.
    pub profile: Option<ProfileData>,
}

/// The ICC profile of the output intent: the decompressed bytes, the header (ICC.1:2022 §7.2) and
/// the description.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileData {
    /// The length of the decompressed bytes.
    pub bytes: u64,
    /// SHA-256 of the decompressed bytes, lower-case hex.
    pub sha256: String,
    /// The version `"M.m.b"`: byte 8 is M, byte 9 is m and b by nibble. A profile shorter than the
    /// header (128 bytes) gives `null` for all header fields.
    pub version: Option<String>,
    /// The class (bytes 12–15): a signature of printable ASCII as text without trailing spaces,
    /// otherwise `"0x"` and 8 hex digits.
    pub class: Option<String>,
    /// The data space (bytes 16–19), as `class`.
    pub space: Option<String>,
    /// The profile connection space, PCS (bytes 20–23), as `class`.
    pub pcs: Option<String>,
    /// Bytes 84–99 as is, lower-case hex; all zeros give `null`. The Profile ID (MD5) exists only
    /// in ICC v4 (ICC.1:2022 §7.2.18); in v2 these bytes are reserved (ICC.1:2001-04, Table 9), and
    /// some programs fill them.
    pub id: Option<String>,
    /// The description is the first `desc` tag: ASCII (`desc`, ICC v2) or the first `mluc` record
    /// (ICC v4); not longer than 1 024 characters.
    pub description: Option<String>,
}

/// The layer state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum State {
    On,
    Off,
}

/// A layer (OCG).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerData {
    /// `/Name` as text.
    pub name: Option<String>,
    /// The default state: `/D` and the standard (§8.11.4.5), without `/AS`.
    pub default: State,
    /// The state when printing by the Ghostscript rule, with `/AS`.
    pub print: State,
}

/// The box name.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, JsonSchema)]
pub enum BoxName {
    MediaBox,
    CropBox,
    BleedBox,
    TrimBox,
    ArtBox,
}

/// The effective boxes `[left, bottom, right, top]` in user space, without `/UserUnit` and
/// rotation; everything except MediaBox is clamped to MediaBox.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Boxes {
    pub media: [f64; 4],
    pub crop: [f64; 4],
    pub bleed: [f64; 4],
    pub trim: [f64; 4],
    pub art: [f64; 4],
}

/// The given page boxes as in the file `[left, bottom, right, top]`; a box that is not given is
/// `null`.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeclaredBoxes {
    /// CropBox: its own or inherited.
    pub crop: Option<[f64; 4]>,
    pub bleed: Option<[f64; 4]>,
    pub trim: Option<[f64; 4]>,
    pub art: Option<[f64; 4]>,
}

/// The annotations of one subtype on the page.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnnotationCount {
    pub count: u32,
    /// Printed by the Ghostscript rule (`Annotation::printed`).
    pub printed: u32,
}

/// A page read error: the page is not part of the document lists.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageError {
    pub code: String,
    pub text: String,
}

/// A page or a group of pages with equal information; what was not read is `null`.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageData {
    /// The page numbers.
    pub numbers: Pages,
    /// The effective CropBox × `/UserUnit`, with the sides swapped at 90 and 270; `null` if not
    /// finite.
    pub size: Option<[f64; 2]>,
    /// `/Rotate`: 0, 90, 180 or 270.
    pub rotate: Option<u16>,
    pub user_unit: Option<f64>,
    pub boxes: Option<Boxes>,
    /// The given boxes: MediaBox always, CropBox its own or inherited.
    pub declared: Option<Vec<BoxName>>,
    /// The given boxes as in the file: corners in ascending order, not clamped to MediaBox, without
    /// `/UserUnit` and rotation. MediaBox is `boxes.media`.
    pub declared_boxes: Option<DeclaredBoxes>,
    /// Annotations by subtype.
    pub annotations: Option<BTreeMap<String, AnnotationCount>>,
    /// There is transparent drawing: a form group, a soft mask, an image mask, alpha, a blend mode,
    /// an annotation opacity. The page group itself does not count.
    pub transparency: Option<bool>,
    /// An ExtGState with overprint (`/OP`, `/op`) was executed.
    pub overprint: Option<bool>,
    /// The interpreter census features, in order.
    pub features: Option<Vec<String>>,
    pub error: Option<PageError>,
}

/// The ink kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum InkKind {
    /// A spot ink.
    Spot,
    /// `Cyan`, `Magenta`, `Yellow`, `Black` drawn through Separation or DeviceN.
    Process,
    /// Separation `All` or a DeviceN of a single `All`.
    All,
}

/// An ink.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InkData {
    pub name: String,
    pub kind: InkKind,
    /// The pages where the ink has a `separate` plate with `annotations: print` (`tiffsep`): the
    /// space is set, not necessarily drawn: `cs` without drawing and in a hidden `BDC` also give a
    /// plate. For `process` it is `null`: process plates always exist.
    pub plates: Option<Pages>,
    /// The pages with visible drawing in a space with this name: not under a switched-off layer,
    /// not in a soft mask group, not in a Type 3 glyph shown in `Tr 3`/`Tr 7`.
    pub painted: Option<Pages>,
    /// The pages where a spot ink is dropped: a colourant of a DeviceN that names `All`, beyond
    /// the Ghostscript plate capacity. Any other spot ink beyond that capacity gets a plate.
    pub dropped: Option<Pages>,
    /// The plate order of the document: `Cyan` 1, `Magenta` 2, `Yellow` 3,
    /// `Black` 4; spot inks from 5 by first registration, page by page (within a page, in
    /// registration order); spot inks without a registration (only `dropped` or `painted`) after
    /// them, by the bytes of the name; `All` last. The `inks` array is sorted by kind and name:
    /// only this field gives the order.
    pub order: u32,
    /// The distinct ink definitions in order of first registration: the space of
    /// the first registration on each page. Equal ones are by value (references resolved, streams
    /// by decompressed data). Empty for `process` and `all`.
    pub definitions: Vec<InkDefData>,
}

/// Where the ink definition comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DefSource {
    /// A Separation with this name (including the base of an Indexed and a Pattern).
    Separation,
    /// A DeviceN component without a `/Colorants` entry: the DeviceN function with a unit vector.
    Devicen,
    /// A `/Colorants` entry of a DeviceN or NChannel (the Separation of this ink).
    Colorants,
}

/// An ink definition: the alternate colour space and the tint function.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InkDefData {
    pub source: DefSource,
    /// The family of the alternate colour space, as `color_spaces[].family`.
    pub alternate: String,
    /// The component count of the alternate colour space.
    pub components: u32,
    /// The type of the tint function (`/FunctionType` 0, 2, 3, 4); `null` if it is not a function
    /// or was not parsed.
    pub function: Option<u32>,
    /// CMYK at tint 1 (for `devicen` the unit vector of the component), four numbers 0…1 to 4
    /// decimal places: only for the alternates `DeviceCMYK` (the function values clamped to [0, 1])
    /// and `DeviceGray` (C = M = Y = 0, K = 1 − g, ISO 32000-1 §10.3.3). For other alternates (the
    /// answer depends on the profile), on a function error and without a function evaluator in the
    /// operation it is `null`.
    pub equivalent: Option<[f64; 4]>,
    /// The pages where the ink was first registered on the page by this definition.
    pub pages: Pages,
}

/// Where the drawing happens.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Context {
    /// The page content.
    Page,
    /// The kind of a printed annotation.
    Annotation,
    /// A soft mask group.
    Smask,
}

/// A colour space of visible drawing.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ColorSpaceData {
    /// The family: Indexed and Pattern are expanded to the base or the shading space.
    pub family: String,
    /// The component count; `/N` for ICCBased.
    pub components: u32,
    pub contexts: Vec<Context>,
    pub pages: Pages,
}

/// An embedded ICC profile of an `ICCBased` colour space of visible drawing.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileUseData {
    /// The profile, as `output_intents[].profile` reads it.
    pub profile: ProfileData,
    /// The component count the drawing reads the space with: `components` of its `ICCBased` entry
    /// of `color_spaces`.
    pub components: u32,
    /// Where the drawing with the profile happens.
    pub contexts: Vec<Context>,
    /// The pages that draw with the profile.
    pub pages: Pages,
}

/// A shown font.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FontData {
    /// The object `"N G"`; a direct dictionary gives `null`.
    pub object: Option<String>,
    /// `/BaseFont`, for Type 3 `/Name`.
    pub name: Option<String>,
    /// `/Subtype`.
    pub subtype: Option<String>,
    /// The `/Subtype` of the Type0 descendant.
    pub descendant: Option<String>,
    /// The Type0 CMap: the name of a predefined one (as in `/Encoding`,
    /// including an unknown one), `Identity-H`, `Identity-V` or `stream` for a CMap stream. `null`
    /// for simple fonts.
    pub cmap: Option<String>,
    /// The program in the descriptor (for Type0, of the descendant): `Type1` (`FontFile`),
    /// `TrueType` (`FontFile2`) or the `/Subtype` of `FontFile3`.
    pub program: Option<String>,
    /// The program is embedded; always for Type 3.
    pub embedded: bool,
    /// The name has a subset tag: six capital Latin letters and `+` (§9.6.4).
    pub subset: bool,
    /// The engine substitution file for a font that is not embedded, the same choice as the render
    /// makes: for a simple one by the name of the map or by the descriptor flags, for exactly
    /// `Symbol` and `ZapfDingbats` `PDFESymbol-Regular.pfa` and `PDFEDingbats-Regular.pfa`, for
    /// Type0 with a descendant that is not embedded `PDFECJKSans-Regular.ttf`. `null` for an
    /// embedded font, Type 3 and Type0 with an unknown CMap.
    pub substitute: Option<String>,
    pub contexts: Vec<Context>,
    pub pages: Pages,
}

/// The role of an image object.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// A drawn image.
    Image,
    /// The `/SMask` of a drawn image.
    Smask,
    /// The `/Mask` stream of a drawn image.
    Mask,
}

/// The image colour space.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpaceData {
    /// The top-level family; for a mask, the name or the first element of the `/ColorSpace` array.
    pub family: String,
    /// The component count; for a mask, only the `/N` of ICCBased.
    pub components: Option<u32>,
    /// The Separation and DeviceN names, including through an Indexed base.
    pub colorants: Vec<String>,
}

/// An image XObject.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageData {
    /// The object `"N G"`.
    pub object: String,
    pub roles: Vec<Role>,
    /// `/Width`, an integer from the dictionary.
    pub width: Option<u32>,
    /// `/Height`, an integer from the dictionary.
    pub height: Option<u32>,
    /// `/BitsPerComponent`.
    pub bits: Option<u32>,
    /// The colour space; a stencil mask and JPX without `/ColorSpace` give `null`.
    pub space: Option<SpaceData>,
    /// `/ImageMask true`.
    pub image_mask: bool,
    pub contexts: Vec<Context>,
    pub pages: Pages,
}
