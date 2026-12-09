# Changelog

All notable changes to ifPDF Engine are written down in this file. The format follows
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/), with one difference: a
version that is not published yet is headed `Unreleased`, and its date is set when it is
published.

## Versioning

Versions follow [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html). The
public interface is the command line of `ifpdf` (subcommands, devices, switches,
exit codes and the diagnostic codes of [Diagnostic codes](docs/guide/codes.md)) and the
public API of the library crates. While the major version is 0, anything may change at
any time (Semantic Versioning, item 4).

## [0.3.0] - 2026-12-10

The first version on crates.io. The new devices are described in
[Output files and determinism](docs/guide/output.md), the differences from Ghostscript
in [Ghostscript compatibility](docs/guide/compatibility.md), the codes in
[Diagnostic codes](docs/guide/codes.md).

### Added

- crates.io: the program is the crate `ifpdf`, installed with
  `cargo install --locked ifpdf`; the libraries are the `ifpdf-*` crates, released
  together at one version.
- Text extraction: the `txtwrite` device writes the text of the selected pages in the
  format of `-dTextFormat`: 0 and 1 XML with the positions of strings and characters,
  2 UTF-16LE text, 3 UTF-8 text laid out in lines (the default), 4 XML with
  per-character attributes; another value is refused (exit 1). The Unicode of a glyph
  comes from the font's `/ToUnicode`, then the glyph name or the CJK collection, then
  the character code. It is written as Unicode scalar values, where Ghostscript writes
  UTF-16 units.
- RGB and gray devices with downscaling: `tiffscaled24` and `tiffscaled8`, the files of
  `tiff24nc` and `tiffgray` with `-dDownScaleFactor` 1 to 8 applied, also as a print
  proof with `-difPDFProof`.
- 1-bit devices: `tiffsep1` (one bilevel TIFF per plate, each ink through its default
  screen), `pbmraw` and `pngmono` (the gray image through the default screen),
  `pngmonod`, `tiffscaled` and `tiffscaled4` (error diffusion of the gray or CMYK
  image, with `-dDownScaleFactor` and `-dMinFeatureSize`). `-sCompression` on the 1-bit
  TIFF devices takes `none`, `lzw`, `pack`, `g3` and `g4`; `tiffscaled4` refuses `g3`
  and `g4`, and `crle` is refused on all three. Halftones of the file (`/HT`) are not
  used.
- Reading: object streams and cross-reference streams are read under `LZWDecode`, a
  chain of filters and the TIFF or PNG predictors, not only under `FlateDecode`;
  `startxref` may point at a comment before the cross-reference section (warning
  `pdf.startxref`).
- Two repairs that drop objects, done only with `--repair`, as the three where
  Ghostscript picks one of several candidates: an object body that cannot be read at a
  correct cross-reference entry (`pdf.repair_body`), and an object stream with an
  unknown filter or broken Flate data (`pdf.repair_objstm`). Without `--repair` the run
  stops with an error.
- Diagnostic codes `pdf.missing_object`, `pdf.name_nul`, `pdf.reference_range`,
  `pdf.repair_body`, `pdf.repair_number` and `pdf.repair_objstm`.

### Changed

- `tiffscaled32` renders at 600 dpi without `-r`, as Ghostscript does (was 72); the
  other `tiffscaled` devices have the same default.
- A reference to an object the file does not define is read as null, with the warning
  `pdf.missing_object`, and an entry that is null counts as absent (ISO 32000-2, 7.3.7
  and 7.3.10); many such entries were refused before. A page `/Resources`, `/MediaBox`,
  `/CropBox` or `/Rotate` is then inherited from the nearest ancestor with a value. In
  optional content the defaults of the standard apply: `/BaseState` is `ON`, an OCMD
  `/P` is `AnyOn`, the configuration's `/Intent` is `View`, and an OCMD whose `/OCGs`
  is such an entry is visible. Where Ghostscript gives another result, the page
  reports `pdf.by_standard`.
- Damaged files read with a warning: a reference with a generation above 65,535 or an
  object number out of range is null (`pdf.reference_range`); `#00` in a name is the
  byte 0 (`pdf.name_nul`); a number in exponent form in an object, such as `5e1`, is a
  real number (`pdf.repair_number`); Flate data shorter than its 2-byte header is
  truncated data (`pdf.flate_truncated`).
- `-dPDFSTOPONERROR` repairs five kinds (numbers in exponent form added), with
  `--repair` also object streams with an unknown filter or broken Flate data; any other
  repair is refused with exit 1.
- Page content that Ghostscript reports as an error and repairs (`pdf.gs_repair`).
  Rendering draws these kinds as Ghostscript draws them: a colour operator with too few
  operands or an operand of the wrong type; text shown at font size 0 or `Tz 0`; a form
  that calls itself; a name the resources do not hold at a colour space, graphics
  state, pattern, shading, XObject or optional content operator; a number in exponent
  form; a form or an image with a filter such as `/XXXDecode`; an annotation `/Rect` of
  zero width or height; `/DCTDecode` data that is PNG data, empty, without an image or
  without the end-of-image marker; image data shorter than its declared size. Rendering
  without the `draft` option fails the page on any other kind, and the refusal names
  the kind. The exact shapes are in the `pdf.gs_repair` row of
  [Diagnostic codes](docs/guide/codes.md).
- Null items and items that refer to an undefined object in the `/Annots`, `/AS`,
  `/OutputIntents`, `/Contents` and `/Kids` arrays are read as Ghostscript reads them
  where it loses nothing else (`pdf.gs_repair`; `pdf.missing_object` once per read of
  the array); a null item followed by content streams or page tree items stops the
  run. `nullpage` and `txtwrite` print the warnings of opening a file, as the raster
  devices do.
- The code `pdf.gs_accepted` is removed: a name missing from the resources of a form
  and taken from the calling streams is reported as `pdf.gs_repair`.
- A soft mask set inside a Type 3 glyph that uses `d0` starts with the text colour,
  converted into the group colour space and then into luminosity (ISO 32000-2, 9.6.4
  and 11.6.5.1); the page reports `pdf.by_standard`.
- Rust API: `ifpdf_cos::RepairKind` has three new kinds, `Number`, `Body` and `Objstm`.
- `--memory`: on Linux the default is ¾ of the cgroup memory limit when that is lower
  than physical memory; `ifpdf_host::physical_memory()` returns the lower of the two.

### Fixed

- Rendering and separation of a page in several passes stay within the memory limit
  (`--memory`, `Limits::memory` in the Rust API): the transparency work of a band and
  the buffers of the page writers count against it. Separation stops with
  `separate.limit` when the writers' reserve alone reaches the limit.
- New objects of an edit, a transfer or a compact save are numbered above every number
  the source file refers to, so a reference of the source to an undefined object does
  not come to point at a new object.

## [0.2.0] - 2026-12-08

### Changed

- The program and its command are `ifpdf`; release 0.1.0 named them `if-pdf-engine`.
  The repository is `fisyuk/if-pdf` (was `fisyuk/if-pdf-engine`, which redirects), and
  the release archives are `if-pdf-<version>-<target>`. The crates are `ifpdf-*` (were
  `pdfe-*`), the command-line crate is `ifpdf`.

## [0.1.0] - 2026-12-07

The first version. Each feature, and whether it is reached through the command line or
only through the Rust API, is described in [What the engine does](docs/guide/features.md);
the command line in [Command line](docs/guide/cli.md) and
[Ghostscript compatibility](docs/guide/compatibility.md).

### Added

- Reading: a PDF parser of its own (classic and stream cross-reference data, incremental
  updates), stream filters with a budget on decoded bytes, the document model and the
  content interpreter. Damaged input gives an error, not a crash.
- File facts without rendering: the `info` subcommand reports inks, fonts, images,
  transparency and layers as JSON, described by a JSON Schema
  ([info-schema.json](docs/guide/info-schema.json)).
- Rendering to plates: paths, strokes, colour spaces up to DeviceN, ICC colour, images
  (DCT, JPEG 2000, JBIG2, CCITT), text through FreeType with substitutes for fonts that
  are not embedded, shadings, patterns, transparency, overprint, optional content and
  annotation appearances; rendering in bands at device resolution. Colour follows
  ISO 32000-2 where Ghostscript departs from it: DeviceGray, CIE-based spaces, rendering
  intents of groups and soft masks, ink names, ICC profiles that cannot be used, the
  page group colour space, blend modes and black point compensation. On the CMYK raster
  devices, switches that leave out objects of a kind, turn off overprint or
  transparency, set rendering intents, profiles and black preservation by object kind,
  convert through a proof or device link profile, and keep black text and vectors black.
- RGB and gray devices (`png16m`, `jpeg`, `pnggray` and others): the page in the device
  colour space by the standard, or a print proof made from the plates with
  `-difPDFProof`; the files carry their colour profile.
- Separations: CMYK and spot plates as TIFF, PNG or JPEG files, 8 or 16 bits per sample,
  or as PSD; a composite image and a preview built from the plates. On the command line:
  the `tiffsep`, `tiff32nc`, `tiffscaled32`, `tiff64nc`, `pamcmyk32`, `psdcmyk`,
  `psdcmyk16`, `jpegcmyk`, `inkcov` and `ink_cov` devices, with downscaling, a
  fractional or per-axis resolution, a fixed canvas and a page fitted to it.
- Documents and writing: changes in transactions, full writing that copies untouched
  objects byte for byte, incremental writing, object and cross-reference streams; on the
  command line, the `pdfwrite` device.
- Whole-document changes on `pdfwrite`: downsampling and recompressing images, colour
  conversion to CMYK, gray or RGB (output intents and the PDF/X and PDF/A claims are
  dropped with a warning), keeping black text and vectors black, embedding fonts, text
  to outlines, keeping, removing or stamping annotations, repairing damaged input, and
  lowering the PDF version to 1.3–1.7 with `-dCompatibilityLevel` (transparency
  flattened below 1.4, optional content resolved below 1.5). Transparency flattening
  also in the Rust API.
- Editing: several edits of one document written in one pass; pages, page boxes,
  rotation, content above or below a page, resources, annotations, and edits of one
  span of a content stream.
- Moving between documents: a page as a form or as a page, with annotations, form
  fields, optional content and output intents.
- Creating (Rust API): new documents with inks, overprint, transparency, layers, forms,
  embedded font subsets and images.
- Inks and colour edits: the list of inks, replacing a spot ink with process colours,
  rule-based changes of overprint and colour, output intents.
- Print standards: a check by the parts of ISO 15930 (PDF/X), and keeping or dropping a
  claim of PDF/X conformance when a document is written, also on `pdfwrite`; a check by
  ISO 19005-1, -2 and -3 (PDF/A) at levels A, B and U, and conversion to PDF/A; on the
  command line `-dPDFA` writes PDF/A-1b, -2b or -3b. Conversion to PDF/X: `-dPDFX`
  converts to PDF/X-1a or PDF/X-3 in PDF 1.3 or to PDF/X-4 in PDF 1.6, with page boxes,
  the output intent and claims of a definition file, and the PDF/X-4 claim when the
  file conforms.
- Licenses of the third-party parts of the binary: [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).
