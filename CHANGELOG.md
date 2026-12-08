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
