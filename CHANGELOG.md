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

## [Unreleased]

Capabilities that no path of the command line or of the gs-compatible output uses leave the
engine for a separate product; what every kept path writes and prints stays byte for byte.
The engine keeps the hooks such code needs. A breaking change of the library API.

### Removed

- The crates `ifpdf-draw` (creating PDF) and `ifpdf-output-intent` (setting, replacing or
  removing output intents); the codes `draw.*`.
- The parts edit of `ifpdf-inks` (`ifpdf_inks::parts`, the codes `parts.*`) and the name
  patterns of the ink ticket (`pub mod pattern`, `Ticket::case_sensitive`, `Ticket::modified`,
  `Convert::except`).
- A page as a Form XObject: `Transfer::forms`, `FormOptions`, `FormGroup`, `Stamp`, `Form`,
  `FormBoxes`; the codes `transfer.annotations` and `transfer.page_output_intent`.
- The page tree edits `Document::insert_pages`, `reorder_pages`, `move_page`, `set_rotations`,
  `set_rotate`, `rotate` and `PageSpec`.
- Conversion options of `ifpdf-transform` that the command line does not set:
  `Blend::KeepContent` (with `Groups::keep_content` and `keep_content_paints`),
  `OutputIntentRule::Keep` and `Replace` (with the code `transform.output_intent`),
  `ImageEncode::Dct`, and `ColorTarget::annotation_colors` (with the written counts of
  `AnnotationEntries` and the code `transform.redact_ic`). The annotation colour entries stay
  untouched, as before by default.

### Added

- The crate `ifpdf-geometry`: the painted geometry of a page without drawing it, in default user
  space. `PageGeometry::ink` gives the paths painted in one ink (fills, strokes as outlines, text,
  images and shadings named apart); `PageGeometry::edges` gives the edges of what is painted near
  a point or in a region, within a work budget (an answer or "gave up"); `piece_info` gives the
  raw `/PieceInfo` tree of a page and the paths of its forms (ISO 32000-2, 14.5). Bounded and
  cancelable.
- The records of what a drawn page leaves out (`Rendered::omitted`, `Omissions`, `Omitted`,
  `Painted`, `REASONS` in `ifpdf-render`, `ifpdf-model` and `ifpdf-preview`): one record per
  object left out wholly or in part, with its reason, clause, warning, bounds, object and
  operator offset; the same set along the resolution, k, window, threads, bands, passes and the
  kept store, but for the four exceptions of the contract (`matrix`, `draft` records in cells
  and glyphs, bounds inside a `/FixedPrint` appearance, a colour refused inside a cell no tile
  ran; [objects left out](docs/guide/omitted.md)). On the command line a `render.omitted`
  warning per page with records and the own switch `-sifPDFOmitted=<file>` (JSON Lines, one
  line per page, [schema](docs/guide/omitted-schema.json)), created empty at the start of every
  run.
- `ifpdf_content::Sink::omitted`, a required method: a sink outside the render says
  `fn omitted(&mut self, _: Omitted) {}`; `Sink::takes_records` (default `false`): a sink that
  answers `true` gets the records-only entry of a tiling cell it ran for no tile.
- A breaking change of the library API: the field `omitted` in `Rendered`, `Preview`,
  `PreviewPlates`, `PageRows`, `DevicePage`, `ScreenPage`, `file::Encoded` and
  `ifpdf_separate::PageData`, and the fields `outer` and `records_only` of `Scope::Pattern`
  (`outer` of `Scope::Glyph`), break a struct literal or a pattern that lists every field.
- The crate `ifpdf-text`: `page_text` lists the text of a page without drawing it: fonts and
  substitutes, effective sizes in points, the box and Unicode of each glyph, letter heights.
- `Options::image_filter` (`ImageFilter`) in `ifpdf-render` and `ifpdf-separate`: with
  `ImageFilter::Off` images and stencil masks are drawn without the `/Interpolate` filter, each
  pixel taking one sample.
- `KeptStats::units_skipped` in `ifpdf-render`: the drawing units of a served render whose
  operators were given unbound and whose path sites the record served (a solid path paint on a
  page without the compositor whose box misses the window).
- `KeptStats::units_jumped` in `ifpdf-render`: of the skipped units, the ones a served render did
  not visit: on a page whose record reaches the colour conversion only by its path paints, the
  units under the page clip whose box misses the window; their work, limit checks and colour come
  from the record. Path art inside a form XObject is not jumped.
- `KeptStats::redone`: served renders made again without jumps because a run of jumped units held a
  limit check the record cannot decide, or the call refused; 0 where no limit is tight.
- `KeptStats::clip_areas`: the clip areas that window renders took from the prepared page instead of
  building them. The prepared page keeps the areas the first render built over the whole page,
  within the smaller of 512 MiB and an eighth of the store's limit; they count in
  `KeptStats::held` and `prepared_held`.
- `KeptStats::shadings`: the draws by a shading (a fill with a shading pattern or `sh`, of types 2
  to 7) that miss the window and that window renders answered from the prepared page instead of
  evaluating them. Their records, 0.5 to 1.2 KiB each, share the limit of the clip areas
  (S1-238).
- `KeptStats::images`: the passes over an image's samples, or over its `/SMask`'s, that window
  renders answered from the prepared page: the window misses the image, and its stream is not
  decoded. Their records share the limit of the clip areas (S1-238).
- `Converter::shading_sum`, `shading_quirks` and `monotonic_marked` and
  `Function::monotonic_marked` in `ifpdf-color`: the calls such a record needs; `Reach` and `Held`
  in `ifpdf-raster`, with `RowCut::reach`: the pieces of a stroke that a window meets (S1-238).
- `Fonts::loads_remembered` in `ifpdf-font` and `Library::remembered` in `ifpdf-freetype`: whether a
  later glyph may depend on an earlier one, and the count of font programs that left such a trace
  (S1-233).
- `Options::stream_bands`: band-by-band delivery of a pass's rows in `render_rows` and
  `render_rows_measured`, off in `Options::new` (S1-234).
- `ifpdf_raster::Need` (`#[non_exhaustive]`): the least room of work and memory at which a
  walk's or a stroke's limit comparisons pass; `StrokeWork::need`, `ifpdf_raster::reach_cols`
  beside `reach_rows`, and `KeptStats::shortcuts` in `ifpdf-render` and `ifpdf-preview` (S1-232).
- `ifpdf_pdfx::output_intents`: the output intent writer of `-dPDFX` and `-dPDFA`
  (`edit`, `IntentEdit`, `OutputIntentSpec`, `IntentLimits`); its errors are `intents.spec`,
  `intents.profile` and `intents.internal`.
- `ifpdf_model::page_tree`: a read-only view of the page tree (`Document::page_tree`,
  `PageTree`, `TreeEntry`, `Inheritable`), `Document::insert_with`, which inserts pages a
  caller writes at a place, and `rect_object`, `number_object`.
- Transfer hooks: `Session::set_refuse_bare_forms`, `Done::used`; `Rewriter::copy_dict`,
  `Budget::charge` and `Budget::left` are public.
- `ifpdf_inks::function` is public with `number`.
- The model helpers the moved page tree edits and page-as-form transfer call, with their
  refusal texts: `ifpdf_model::geometry` (`resolve`, `present`, `framed`, `IDENTITY`);
  `largest_pdfe`, `free_pdfe` and `loop_refusal`; in `page_tree`, `dict_of`, `kids_of`,
  `page_of`, `check_range`, `distinct`, `null_kids_refusal` and `page_labels_warning`;
  `Rect::is_finite` and `Rect::is_zero_area`; `transfer_steps::refuse_external`,
  `Session::alive` and `Done::check_used`; `Display` for `ObjId` (`12 0`); and
  `ifpdf_pdfx::output_intents::check_profile`.
- `ifpdf_host::ThreadClass`: the priority class of a thread (macOS: its QoS class), taken on
  the calling thread (`current`) and given to a worker (`apply`) when it is below the default
  class (macOS: `QOS_CLASS_UTILITY`, `QOS_CLASS_BACKGROUND`); nothing off macOS.
- `Value::path`, `Resources::path` and `Step` of `ifpdf-model`: the way to a value written directly in
  an object, inside that object (S1-250).

### Changed

- ifpdf-separate: the `pages[].skipped[].task` value is a user phrase (not supported yet, with
  what is not drawn where the label named it, such as "not supported yet: tiling pattern"; not
  repaired; font not drawn) instead of an internal task label; entries with the same phrase join,
  so `skipped[]` may hold fewer entries.
- Warning, error and command-line texts name no other program, embedded library or internal
  label: a repair says what was repaired, and a difference from Ghostscript is listed in
  docs/guide/compatibility.md. The diagnostic codes do not change. A refusal that names a
  missing repair kind, and a command-line error on a malformed input, say how the command line
  repairs the file. `render.not_ready` names draft mode.
- The gs switches `-dNOINTERPOLATE`, `-dDOINTERPOLATE=false` and `-dInterpolateControl=0` or `1`
  act on the raster devices and no longer warn `switch.ignored`. A command line with
  `-dNOINTERPOLATE` or `-dInterpolateControl=0` now draws other pixels where an image has
  `/Interpolate true` or is reduced in a tiling pattern cell, as Ghostscript does.
- An image or a stencil mask under a soft mask of the graphics state, in a transparency group
  painted under one or inside a soft mask group paints the pixels whose centres lie inside it (ISO
  32000-2, 10.7.4) and is no longer grown to whole pixels as in Ghostscript: up to one pixel less
  at each edge and other samples inside. The page says so in `pdf.by_standard` where an image
  differs (S1-247).
- A window under half of the page's rows builds only the pieces of a stroke that meet its rows and
  columns: the same plates and notes, smaller `Spent::work`, `edges`, `records` and `memory`. The
  page record of a window that left a piece out serves that window alone. The strokers of
  `ifpdf-raster` take the window's columns beside its rows (S1-238).
- The prepared page keeps no graphics state for an operator that nothing reads the state of: on a
  measured production page `KeptStats::held` falls by 337 MiB a resolution (S1-238).
- `ifpdf_raster::clip::clip` and `clip_with` report `Work::need`, the least room of work and memory
  at which the clip is built.
- A window render of `ifpdf-render` builds a clip's area over the window where the clip's box
  lies in it; its work fields (`Spent::work`, `edges`, `records`, `memory`) may be lower than
  before; plates, notes and the other fields are unchanged.
- A window under half of the page's rows cuts the text of `Tr` 0 and 4 with an em of 32 device rows
  or more as it cuts paths: the same plates, smaller `Spent::work`, `edges`, `records` and
  `memory`. On a page without the compositor text no longer keeps a served window from jumping the
  units that miss it, where the font engine's answers do not depend on the window; such text
  paints count in `KeptStats::shortcuts`, `units_skipped` and `units_jumped`. A composed page of
  such text alone is replayed for a new window instead of served as a page hit; so is a page of it
  on which a TrueType program left something a later glyph may read or a CFF glyph used `random`
  (S1-233).
- A render served through the store equals the fresh render of the same window in plates,
  notes and every `Spent` field, the work fields included, so its refusals equal the fresh
  render's for every limit.
- `KeptStats::held` and the store limit count the system allocator's blocks (the macOS class
  table; an estimate elsewhere): `held` grows about 9 to 10 %, and a store of the same limit
  keeps fewer entries (S1-234).
- `ifpdf_raster::Work` has a new public field `need`; code that builds `Work` field by field
  no longer compiles (S1-232).
- A path fill or clip area of many rows is built faster: its row records are put in order by
  row, and only the records of one row are compared. The output and the work fields are the
  same (S1-237).
- The worker threads the engine spawns for a call (render fill list and band copy, JPEG band
  decode, plate strips, the batch commit of `ifpdf_host::commit_all`) take the calling
  thread's priority class when it is below the default (macOS: `QOS_CLASS_UTILITY`,
  `QOS_CLASS_BACKGROUND`); before, they always started at `QOS_CLASS_DEFAULT`. A caller at the
  default class or above it, the command line included, sees no change; a host lowers its
  engine calls by calling from a lower-class thread. The output is the same. `ifpdf-jpeg` and
  `ifpdf-plates` now depend on `ifpdf-host`.
- A name of the ink ticket's `Convert::inks` is an ink name, or `*` alone for every ink; a
  `*` elsewhere is `ticket.invalid` (a literal `*` in a name is written `#2a`).
- Pixel density is written ppi (pixels per inch), not dpi, in the API, messages, help and
  guide: `ifpdf_render` (`Options::ppi`, `Options::new(ppi)`, `Limits::for_ppi`,
  `ColorLimits::for_ppi`), `ifpdf_flatten` (`Flatten::ppi`, `PageReport::ppi`,
  `Limits::for_ppi`, also reached as `ifpdf_version::Limits`, `error::PPI`), `ifpdf_separate`
  (`Options::ppi`), `ifpdf_preview` (`FileOptions::ppi`, the report `Data::ppi`), `ifpdf_jpeg`
  (`EncodeOptions::ppi`), `ifpdf_content` (`MARK_PPI`), and `ifpdf::gs` (`Device::ppi`,
  `Plan::ppi`, `FileParams::ppi`); the preview report key `dpi` is `ppi`; the code
  `flatten.dpi` is `flatten.ppi`; `ifpdf -h` shows `-r<ppi>`; no aliases.
- The repository is now `github.com/fisyuk/if-pdf-engine`; the former address
  `github.com/fisyuk/if-pdf` redirects. The command, the crates and the release archives
  keep their names.
- A page under one pixel on `png16m` and the other proof devices fails with `separate.size`, as on
  the CMYK devices, instead of `internal.encode`.
- An image that is not an image mask in a Type 3 glyph with `d1` or in a cell of an uncoloured
  tiling pattern, and in the streams they invoke, is not drawn, with a `pdf.content` note (ISO
  32000-2 8.6.8: "all image painting operators shall be ignored"; 9.6.4); Ghostscript draws it in
  the cell and not in the glyph.
  The note of a spot colourant of a colour space written in an inline image beyond the page
  capacity is `pdf.content` (was `pdf.gs_reading`).

### Fixed

- A transparency value given by a reference is read as the value itself: `/ca 5 0 R` in an ExtGState,
  also `/CA`, `/BM` and the names in its array, `/SMask`, the `/Group` and `/Subtype` of a form,
  `/SMaskInData` of an image, the same keys of an annotation. A page with no other transparency was
  painted opaque, with no message. Where a page has its transparency only past three references or
  more, which Ghostscript does not follow, the engine composes it by ISO 32000-2 and says so in a
  warning `pdf.by_standard` (S1-245).
- Writing PDF 1.3 (`-dCompatibilityLevel=1.3`, `-dPDFX`) reads a transparency value given by a
  reference as the value itself too: `/ca`, `/CA`, `/BM` and the names in its array in the
  `/ExtGState` of a shading pattern, and `/SMask`, `/SMaskInData` of an image or that `/ExtGState`
  behind any number of references. The page was taken for opaque, with no message: the file kept
  the keys of PDF 1.4, or lost the soft mask of an image. A value that is no transparency (a
  reference to 1, `/Normal`, `/None` or 0, a null) and `/SMaskInData` of an image that is no JPX
  stay as they are written, and the latter makes no raster of the page (S1-246).
- The PDF/A check reads `/ca`, `/CA`, `/BM` and the names in its array, `/SMask` of an ExtGState and of an
  XObject at the end of their references: a value behind two or more was a violation whatever it was.
  So are read the `/Group` of a form and a page and the `/Subtype` of an XObject: a file that kept a
  transparency group, or an image with a soft mask, got the claim of PDF/A-1b (S1-246).
- The PDF/A check and the repairs of `-dPDFA` read every object and value at the end of its
  references, also names that were read only where written directly (the family of a colour space,
  the type of an action, `/Differences`). An annotation or a colour space behind references was
  passed over: a file with such a reference may now be refused or repaired where it was claimed
  before, and one refused for a value it did not break is claimed (S1-249). The kids of a structure
  element in an array of its own are checked too.
- The PDF/A check judges each of several values of one name written directly in one object. It judged
  the first only: the `/ExtGState` of two shading patterns, the `/CS` of a page group and a colour space
  named `CS`, the states and the `/Default*` spaces of two Type 3 fonts, or of such a font and the page.
  A file with a fault in the second got the claim of `-dPDFA` (S1-250).
- The PDF/A check judges a content stream with each resource dictionary it is read with: a form
  without `/Resources` drawn by two pages, a Type 3 glyph shared by fonts of two pages, the glyphs
  of a Type 3 font that a page only selects. It judged them with the first only, and a fault that
  only a later page's resources make (DeviceRGB without the page's `/DefaultRGB`, a state of the
  same name) got the claim of PDF/A. The font that `/Font` of an ExtGState sets is judged as one
  selected by `Tf`: a font not embedded set that way was claimed (S1-251).
- `-dPDFA` adds the layers an `/Order` array lacks to a copy of the array when `/OFF`, `/ON` or an
  OCMD names it too: they were added for both, and a layer could vanish from the page (S1-249).
- Converting colours (`-sColorConversionStrategy`) reads at the end of the references:
  `/SMaskInData` of a JPX, which was converted without its alpha and is refused as with the value
  itself; the `/SMask` of an image with `/Matte`, which was left in the old colour space, a file
  the engine then did not draw; the `/Group` of a form that nothing calls. An image of another
  filter with `/SMaskInData` is converted; it was refused as a JPX (S1-246).
- `/SMaskInData` of an image that is no JPX has no effect, as ISO 32000-2 (Table 87) has it and as
  Ghostscript draws it; the page was refused (`render.not_ready`) (S1-245).
- A key of an ExtGState that is null or refers to an object the file does not define is an absent
  key (ISO 32000-2 7.3.7, 7.3.10). The page was refused (`render.not_ready`), in the state of a
  shading pattern too. Ghostscript drops the keys after it, or paints nothing with the pattern: a
  warning `pdf.by_standard` says where (S1-245).
- In a tiling pattern cell a form with a transparency group, an image with `/SMask` and what is
  painted under a soft mask set in the cell are painted in every tile. So is a path filled and
  stroked by one operator (`B`, `B*`, `b`, `b*`) at `/ca` or `/CA` below 1, or in a blend mode
  other than Normal, in a file with neither a group nor a mask. They were painted in the first
  tile only, and lost in the others with no message (S1-242).
- Text filled with a tiling pattern and stroked (`Tr` 2 and 6) at `/ca 1` and `/CA` other than 1
  is painted; the page was refused with the error "text group: the stack is not at its level"
  (S1-243).
- An image or a stencil mask in a tiling pattern cell whose resources name transparency, used or
  not, is placed as on the page, as in Ghostscript, and by the rule of the cell in every other
  cell. A soft mask around the pattern counts in two cases, as in Ghostscript: for an image that is
  not reduced in a cell that names a blend mode, and for an image with a `/Mask` stream in a cell
  without transparency. Under a soft mask set in the cell an image no longer takes one row and one
  column too many on the CMYK devices (S1-243).
- A glyph of a CFF or Type 1 font that uses the charstring operator `random` is drawn the same in
  every run and on every platform, whatever is drawn before it. In a CFF font its numbers start
  from the font's `initialRandomSeed`, or from a fixed value where the font gives none; in a
  Type 1 font always from the fixed value.
- A stencil mask reduced in a tiling pattern cell is painted on a page with transparency; without
  `/Interpolate` it was lost there, with no message (S1-241).
- A stencil mask in a tiling pattern cell, painted with a tiling pattern, or in a Type 3 glyph with
  `d1` of a size the glyph cache of Ghostscript takes is not filtered by default, as in Ghostscript:
  it was filtered without transparency, and with `/Interpolate true` refused (`render.not_ready`)
  under transparency, between 2 and 4 pixels per sample, and wherever a tiling pattern painted it
  (S1-241).
- A spot ink whose alternate is an ICCBased space with a Lab profile, and an Indexed space over
  such a base, are drawn: such a page refused with `render.not_ready` ("ICCBased Lab alternate
  (not measured)"), taking its plates, coverage and checks with it. An ink with its own plate is
  painted on it even where its alternate is of a kind the engine does not draw (ISO 32000-2
  §8.6.6.4); its CMYK equivalent is then missing from the composite, with a `pdf.content` note.
  An ICCBased Lab `/Range` that does not match the profile is read with the profile's Lab range
  in an alternate and an Indexed base (ISO 32000-2 Table 65), with a `pdf.content` note wherever
  such a space is used, an NChannel `/Process /ColorSpace` included.
- Separation `/All` and `/None`, and a DeviceN of `/None` names only, are painted without their
  alternate on every target (ISO 32000-2 §8.6.6.4): such a page no longer refuses when the
  alternate is one the engine does not draw. `/All` puts its tint on every plate, so the
  `tiffsep` composite is the plates combined; C = M = Y = K = t on `tiff32nc`, 1 − t on `png16m`,
  as before for a drawable alternate.
- Colour spaces that break ISO 32000-2 take only their object, not the page, with a note naming
  the clause. A broken CalRGB dictionary, a tint function of the wrong counts, an image in a
  Pattern colour space and an Indexed shading where 8.7.4.4 forbids it are not drawn, with a
  `pdf.content` note; an Indexed mesh over an ICCBased Lab base is drawn; a CalGray without
  `/WhitePoint` is drawn with D50; DeviceN `/All` is drawn as Separation `/All` with a note. A
  Separation or DeviceN whose alternate is a Separation `/All` or `/None` no longer refuses its
  page: drawn as Ghostscript reads it, with a note naming 8.6.6.4 or 8.6.6.5; over a CalRGB or
  CalGray that breaks Tables 62 and 63 `cs` is skipped, as Ghostscript skips it. One whose
  alternate is a DeviceN with one colourant in `/Colorants` now paints that colourant's
  Separation (was: `cs` skipped). A DeviceN `/Process /ColorSpace` that Table 71 excludes is noted
  and ignored; one that is, or is an `/All` over, a broken CalRGB or CalGray skips `cs`. At `sh`
  the spaces whose `cs` is skipped for a broken CalRGB or CalGray paint nothing and a shading
  pattern in them skips its `scn`, with a `pdf.content` note naming the clause; an image in them
  is not drawn, as Ghostscript does not draw it. A
  `/DefaultGray`, `/DefaultRGB` or `/DefaultCMYK` that is not a default space no longer refuses
  its page: drawn as without it, with a `pdf.content` note naming 8.6.5.6. The skipped `cs` of a
  forbidden alternate, of an Indexed base or `hival`, and an ICCBased `/N` read by its profile
  name their clause; a Pattern space under a Pattern space is noted (8.7.3.3); an ICCBased stream
  without an ICC header and with `/Alternate /Pattern` is read as that Pattern space, as
  Ghostscript reads it. None of 231 local label and production files (608 pages) reaches the
  converter paths of the Separation `/All` and `/None`, CalRGB, CalGray, tint function and Indexed
  shading changes: every page and plate on `png16m`, `tiff32nc` and `tiffsep`, every exit code and
  message is the same before and after.
- Images the standard allows no longer refuse their page: `/Interpolate` with a stream `/Mask` or
  over an Indexed space with a non-default `/Decode` (drawn without interpolation), `/Matte` over
  a Lab, CalGray, CalRGB, CalCMYK, Separation, DeviceN or Indexed parent (de-matted before colour
  conversion, ISO 32000-2 11.6.5.2), and an image in a Type 3 glyph shown under a soft mask. An
  image that breaks the standard takes only itself, not its page: an image in a Pattern space, a
  soft-mask image that is not DeviceGray, is an image mask or has its own `/Mask` or `/SMask`, a
  `/Matte` of the wrong count or over a mask of another size, a `/Mask` stream of more than one
  bit, a CCITTFax, JBIG2 or DCT image whose BitsPerComponent contradicts its filter, a JPEG 2000
  image with both `/SMask` and `SMaskInData`, an inline JPEG 2000 image, an image mask whose
  BitsPerComponent is not 1: not drawn, with a `pdf.content` note naming the clause; a RunLength
  image of other than 8 bits, an image mask with `/Mask` or with `/ColorSpace`, an inline JBIG2
  image, a `/Matte` with a non-number or that is not an array (read as absent), and a CIE-based
  space written in an inline image are drawn as Ghostscript draws them, with the note. `sh` on a
  Pattern space, or on a Separation or DeviceN whose alternate is Indexed, Pattern or DeviceN,
  paints nothing, with a `pdf.content` note (Table 77, 8.6.6.4, 8.6.6.5).
- Pages with an annotation whose `/AP` has no `/N`, or whose `/AP /N` state dictionary has no
  `/AS`, and pages with a shading pattern on a Pattern space are drawn: the broken annotation
  takes only itself; for the shading pattern `scn` is skipped with a `pdf.content` note naming
  Table 77 and the colour before it stays, as Ghostscript does.
- An image mask painted with a shading pattern is drawn (ISO 32000-2 8.9.6.2); it was refused with
  "pattern outside the drawing area".
- An ICCBased image or inline image with a Lab profile and no `/Decode` reads its samples with the
  profile's Lab range when `/Range` differs (Table 65), as fills already do.
- CalGray, CalRGB and CalCMYK group spaces are drawn. An excluded group `/CS` (ISO 32000-2
  11.6.6: Lab, ICCBased Lab, Pattern, Indexed, Separation, DeviceN) refused the page; it is now
  ignored, or its form is not drawn, with a `pdf.content` note.
- `ifpdf-transform`, `Blend::Keep` with a keep-black mode: a page group with a CalGray or CalRGB
  colour space now composes the page, as in the render, so the keep-black correction is taken
  away there as for any other composed page. Before, such a page group did not compose.

## [0.4.0] - 2026-12-13

More of what Ghostscript 10.08 opens, draws and writes is opened, drawn and written as it
does; where Ghostscript departs from ISO 32000-2, the engine follows the standard and the
page reports `pdf.by_standard`. Each difference is in
[Ghostscript compatibility](docs/guide/compatibility.md), the codes in
[Diagnostic codes](docs/guide/codes.md), the new library calls in
[Using the engine as a library](docs/guide/embedding.md).

### Added

- Cancelling a run: `Cancel::cancel` on the `ifpdf_host::Cancel` flag of
  `Resources::cancel`, or of the render's `Options::cancel`, from any thread stops
  `Separate::run`, the previews and the render within a fraction of a second with the
  error `render.cancelled`; the pages committed before stay in the sink
  ([Cancelling a run](docs/guide/embedding.md#cancelling-a-run)).
- On Unix a raster run interrupted by SIGINT or SIGTERM stops within a fraction of a
  second, removes every file it has written and ends by the same signal, with no message.
  Ghostscript ends by the signal too, but leaves the file of the page in progress
  truncated and, with one file per page, the files of the earlier pages.
- Windows of a page: `Options::window` of `ifpdf-render` and `ifpdf-separate`, and of the
  previews, renders one rectangle of the page raster, every pixel equal to the whole-page
  render, so tiles butt with no seam; `ifpdf_render::geometry` gives the raster size
  without rendering. `Options::translate` moves the page on its medium by any fraction of
  a pixel ([Windows of a page](docs/guide/embedding.md#windows-of-a-page)).
- `-c "<</PageOffset [x y]>> setpagedevice" -f` before the first input moves the page on
  its canvas as Ghostscript does, on the contone raster devices and with `-difPDFProof`.
  `PageOffset` is the only `setpagedevice` key taken; `postscript.setpagedevice` refuses
  it on the 1-bit devices, `inkcov`, `ink_cov`, `nullpage`, `pdfwrite` and `txtwrite`,
  with `-dDownScaleFactor` above 1 and with `-dPDFFitPage`. With anti-aliasing a pixel a
  moved page side ends inside is smoothed, where Ghostscript inks it fully.
- Repeated renders: an `ifpdf_render::KeptDocument` named in `Options::kept` keeps the
  colour links, the decoded images and the page's fill list between the renders of one
  document, so the next zoom or tile of a viewer does less work; the output is the same
  byte for byte ([Repeated renders](docs/guide/embedding.md#repeated-renders)).
- `ifpdf_preview::proof_image_max_k` fills the RGB, RGBA or gray print-proof image row by
  row without a whole composite; the print proof of the command line uses it.
- External stream files: a stream with `/F` reads its data from the file it names,
  decoded by `/FFilter` and `/FDecodeParms` (ISO 32000-2, 7.3.8.2), with
  `pdf.by_standard`, only from inside the folder of the input. An absolute path, a `..`
  or a symbolic link leading out of it, a URL or a missing file give no data and the
  warning `pdf.external_file`. Ghostscript reads no such file without a file-access key,
  and never resolves a relative path against the folder of the input. Saving and
  `pdfwrite` copy the stream as it is. Through the Rust API no external file is read
  until `Document::set_external_files` allows it (`ExternalFiles::Off` is the default).
- `--permit-file-read`, `--permit-file-all` and `-dNOSAFER` widen the reading of external
  stream files as in Ghostscript: the first two to the paths they name (a folder with a
  trailing `/` for the files directly inside it), for the inputs after them; `-dNOSAFER`
  to any local path, before the first input. On Windows an absolute path stays refused.
  `-dDELAYSAFER`, a `<folder>/*` permit and a permit value that lists several paths are
  not mapped.
- `-dNOCACHE` on the raster devices draws glyphs as Ghostscript draws them without its
  glyph cache: text rendering mode 0 and the fill of mode 4 fill the pixel centres of the
  outline at the whole-pixel origin, and a Type 3 glyph with `d1` is cut and stroked as
  when the cache refuses it; any value, `false` too, as in Ghostscript. It has no effect
  with anti-aliasing, is refused with `switch.unsupported` on a page with a CIDFontType0
  font, and does nothing on `pdfwrite`.
- `-sCompression=crle` (Modified Huffman, TIFF Compression 2) on `tiffsep1` and
  `tiffscaled`. `tiffscaled4` refuses it, as it refuses `g3` and `g4`; Ghostscript exits
  0 there and leaves no readable page.
- A fixed canvas on the RGB and gray devices, also with `-difPDFProof`: `-g`,
  `-dFIXEDMEDIA` with `-sPAPERSIZE`, `-dDEVICEWIDTHPOINTS` or `-dDEVICEWIDTH`, and
  `-dDEVICEWIDTH` and `-dDEVICEHEIGHT` (refused there before). Fractional or per-axis
  resolution and `-dPDFFitPage` stay on the CMYK devices only.
- Print annotations without an appearance stream (ISO 32000-2, Table 166, requires one)
  are drawn as Ghostscript draws its own appearance of each, with a `pdf.gs_reading` or
  `pdf.gs_repair` note: the `Square`, `Circle`, `Polygon`, `PolyLine`, `Line`, `Ink`,
  `Highlight`, `Underline`, `StrikeOut` and `Squiggly` shapes, the Note icon of a `Text`,
  the `/MK` border and the one-line value of a text `Widget`, a `FreeText` with its text
  and callout, an open `Popup`, the caption of a `Stamp` of one of the 14 standard names,
  and the solid or dashed border of a `Link`. A few text sizes and key combinations are
  not drawn yet. `pdfwrite -dPreserveAnnots=false` writes each such appearance into the
  page as the render draws it, and a page placed as a form carries the `Link` border.
- A printed `Watermark` with a valid `/FixedPrint` (ISO 32000-2, 12.5.6.22) is placed
  relative to the target media, with `pdf.by_standard`; Ghostscript ignores `/FixedPrint`
  and draws it at its `/Rect`. Without a target media (a canvas of `-dFIXEDMEDIA` or
  `-dPDFFitPage`, flattening, a page placed as a form) it stays refused.
- Diagnostic codes `conform.page_tree`, `pdf.beyond_gs`, `pdf.external_file`,
  `pdf.flate_broken`, `pdf.repair_adler32`, `pdf.repair_header` and `render.cancelled`.
- [Contributing](CONTRIBUTING.md): how a pull request to the public repository is taken
  in, its licence terms and the sign-off every commit carries.

### Changed

- Rust API, breaking for code that builds these structs field by field or matches these
  enums exhaustively: new public fields in `ifpdf_host::Resources` (`cancel`; it is no
  longer `Copy`), `ifpdf_separate::Options` (`window`, `translate`,
  `viewer_appearances`), `ifpdf_render::Keys` and `Geometry`, `ifpdf_content::Outcome`,
  `ifpdf_cos::Decoded`, `ifpdf_color::Notes`, `ifpdf_raster::StrokeWork` and
  `ifpdf_font::Program` (which also gains a private field); new fields of the
  `ColorSpace::IccBased` and `ColorSpace::Separation` variants of `ifpdf-content`; new
  variants of `ifpdf_cos::RepairKind` (`Adler32`, `Header`), `ifpdf_image::JpxColor`
  (`Gray`), `ifpdf_plates::OneBitCompression` (`Mh`) and `ifpdf_color::Equivalent`
  (`Drawn`); `ifpdf_model::Place::ZeroRect` now carries data. `ifpdf_render::Options` and
  `ifpdf_preview::PreviewOptions` are no longer `UnwindSafe` and `RefUnwindSafe`. In the
  `ifpdf::gs` modules of the command-line crate, `Plan`, `Report`, `Opened` and
  `Row` have new fields, `Cond` a new variant, and the `Token` variants `Number`,
  `Literal` and `Delim` carry data.
- The code `annots.zero_rect` is removed: an annotation appearance on a `/Rect` of zero
  width or height is stamped as Ghostscript and the engine raster draw it, moved to the
  `/Rect` corner and not scaled, with `pdf.gs_repair`.
- A null or undefined item of `/Contents` or `/Kids` followed by other items is skipped
  and the items after it are read, with the warning `pdf.beyond_gs` (was: the run
  stopped). Ghostscript draws none of the later streams and finds no page at or after the
  item, so pages after it can have other numbers than in Ghostscript. `pdfwrite` drops
  such `/Kids` items and sets `/Count` to the pages found (`pdf.page_tree`); a PDF/X or
  PDF/A claim of such an input is dropped (`conform.dropped`).
- `-dPDFSTOPONERROR` before an input, on every device but `pdfwrite`: the content kinds
  Ghostscript stops on (listed under the kinds of `pdf.gs_repair` in
  [Diagnostic codes](docs/guide/codes.md)), a null or undefined `/Kids` item or
  `/MediaBox` item, and a null or undefined page `/Group`, `/Contents`, `/Annots`,
  annotation `/Rect` or `/AP`, trailer `/Info` or inherited `/Rotate` give exit 1 and no
  page; Ghostscript writes the pages before them, then exits 1. Inside a soft mask group
  both drop the soft mask and go on; inside a text object or a Type 3 glyph both draw the
  page cut there, and stop only where an annotation appearance runs after the cut.
- `-dPDFSTOPONERROR` before a `pdfwrite` input: the written pages are checked as the
  raster devices read them under the switch, and where Ghostscript `pdfwrite` stops the
  run gives exit 1 and writes nothing; Ghostscript writes the file up to the error, then
  exits 1. The switch now repairs six kinds: Flate data with a wrong adler32 is read
  whole.
- Damaged files read with a warning: Flate data whose adler32 differs from the data is
  read whole (`pdf.repair_adler32`), as Ghostscript takes it; an object stream whose Flate
  data breaks opens with `pdf.flate_broken` and stops only where a lost object is read
  (was: at open), where Ghostscript reads that object as undefined; a `%PDF-` header
  without a version number is read as 1.0 (`pdf.repair_header`; refused under
  `-dPDFSTOPONERROR`); an object above `/Size` of a trailer or cross-reference stream
  is missing (`pdf.size`), also with `-dPDFSTOPONERROR`, where Ghostscript reads and draws
  it; a `/Prev` that points to no cross-reference section keeps the sections read before
  it, where Ghostscript rebuilds the table.
- An entry that refers to an object whose value is itself a reference is read at the
  end of the chain (ISO 32000-2, 7.3.10): in page boxes, `/Rotate` and `/UserUnit`, the
  page tree, `/Contents`, `/Resources`, `/Annots`, graphics state values, forms, images,
  shadings, patterns, soft masks and optional content. Ghostscript reads many of them as
  absent or does not draw the object; the page then reports `pdf.by_standard`.
- A transfer function in an ExtGState (`/TR`, `/TR2`) is ignored on every device, as
  deprecated in PDF 2.0, with one `pdf.by_standard` per page (was: `render.not_ready`);
  Ghostscript applies it. A shading pattern's ExtGState still refuses one.
- Text at font size 0 or with `Tz 0` draws no glyph and moves the text position by the
  character and word spacing (ISO 32000-2, 9.4.4), with `pdf.by_standard` where a glyph
  follows such a move; Ghostscript does not move, so later glyphs stand elsewhere. It was
  drawn as Ghostscript draws it.
- Strokes: the page reports one `pdf.by_standard` with the number of strokes that
  Ghostscript draws otherwise: by its stroke adjustment below 150 dpi, its one pixel per
  row for thin lines, its solid stroke for dashes under half a pixel or its text-space
  pen for text strokes; the message names the clause and what Ghostscript does.
- Fonts that are not embedded: a non-symbolic font without `/Encoding` (in rendering a
  `/Type1` font) is read by StandardEncoding in rendering as in `txtwrite` (ISO 32000-2,
  9.6.5.1), with `pdf.by_standard` where a glyph differs; Ghostscript with a TrueType
  substitute such as Liberation Sans in its font map reads it by WinAnsiEncoding. A
  substitute fitted to `/Widths` takes `/MissingWidth` as it is for a code outside
  `/FirstChar`…`/LastChar`, and a negative fitting factor does not reverse the advance,
  each with `pdf.by_standard`; Ghostscript scales the one and reverses the other, so
  later glyphs stand elsewhere.
- `txtwrite`, a simple font with a bare CFF program whose FontMatrix is not
  [0.001 0 0 0.001]: the text size is the size and each glyph advances by its `/Widths`
  width (ISO 32000-2, 9.2.4); Ghostscript writes 1000/2048 of both.
- 1-bit output: on `pbmraw` and `pngmono` without `-difPDFProof` and on `tiffsep1`, on a
  page without transparency, every paint but some 8-bit images goes to the screen at the
  16-bit level of its colour, as in Ghostscript, also through `-sDeviceLinkProfile` on
  `tiffsep1`; an 8-bit image with an unusual `/Decode` goes at the 8-bit sample of its
  decoded value, as in Ghostscript. A coloured tiling pattern is screened in the phase of
  the page, where Ghostscript anchors the screen at the cell; a page with a `/BM` array or
  another group colour space is composed by the standard and screened from its 8-bit
  composite, where Ghostscript keeps 16 bits.
- Page selection: `-sPageList` pages past the end of a document are skipped with one
  warning per input (`pages.not_found`; was an error), where Ghostscript prints an error
  block for each, and give exit 1 and no page under `-dPDFSTOPONERROR`, where Ghostscript
  writes the pages before them, then exits 1; a number above 2147483647 is refused
  (`pages.list`), where Ghostscript reads it modulo 2^32. `pdfwrite` leaves out a selected
  page with a null or undefined `/MediaBox` item, as Ghostscript does, and gives
  `pages.none` when none is left, where Ghostscript writes an empty Letter page. A page
  `pdfwrite` writes whose `/MediaBox` or `/CropBox` is not of four items refuses the run,
  where Ghostscript writes the pages before it, then exits 1.
- A page with no `/MediaBox` as Ghostscript reads it (none on its path, or one Ghostscript
  reads as absent) takes the current page size, as in Ghostscript, with `pdf.gs_repair`:
  Letter or the size of `-sPAPERSIZE`, `-dDEVICEWIDTHPOINTS` or `-g` at the start of an
  input, then the size of the page drawn before it.
- `pdfwrite`: a page object that stands in the page tree more than once is written once
  per occurrence with the values Ghostscript reads, as Ghostscript `pdfwrite` does; the
  engine keeps that reading at any distance between the occurrences, Ghostscript only
  while fewer than about 200 objects were read between them. Without an annotation switch
  every annotation is copied as it is, where Ghostscript writes those outside its kept set
  into the page content. Under `-dPDFX` a BleedBox is written only where the TrimBox is,
  where Ghostscript writes one equal to the MediaBox, and an ArtBox is kept, where
  Ghostscript moves it to the TrimBox under `-dPDFX=3`; a TrimBox, ArtBox or BleedBox that
  is not an array is removed under every `-dPDFACompatibilityPolicy`.
- A spot colourant beyond the number Ghostscript counts from the page resources is
  painted like any other (ISO 32000-2, 8.6.6.5): its own plate on `tiffsep`, its
  alternate on a composite device, with one `pdf.gs_limit` note; Ghostscript leaves it off
  its separation. A DeviceN colourant named `All` is still dropped.
- More damaged page content is drawn as Ghostscript draws it, with `pdf.gs_repair`:
  operand faults of `Tj`, `TJ`, `'`, `"`, `re`, `m`, `l`, `c`, `v`, `y` and `d`; unknown
  operators and stray tokens; text operators outside a text object and path operators
  inside one; `Tf` of a font the resources do not hold (Helvetica); names with `#00`;
  numbers beyond the 32-bit float or 64-bit integer range; forms and images with unknown
  filters or broken Flate data; font programs with such filters or of broken shapes;
  colour spaces that do not parse, short `/Indexed` tables, tint transforms with too few
  results and `/CA` outside [0, 1]; widgets without a field. The full list is under the
  kinds of `pdf.gs_repair` in [Diagnostic codes](docs/guide/codes.md).
- Colour read as Ghostscript reads it: an `/Indexed` `hival` written as a real, as that
  integer (`pdf.gs_reading`); an ICCBased space whose `/Alternate` does not parse, as
  without it, though an image in it still refuses the page, where Ghostscript leaves the
  image out; an ICCBased space whose `/N` disagrees with its profile, by the profile in
  rendering, with unset components 0, where Ghostscript keeps K at 1; colorant names cut
  at a `#00` byte to `All` or `None`, as plain names, though `pdfwrite` copies the colour
  space unchanged, where Ghostscript writes the cut name.
- Inside `BX`…`EX` a name that is several operators written together is skipped with its
  operands (ISO 32000-2, 7.8.2), with `pdf.by_standard`; Ghostscript runs `fQ` and `EXQ`
  there as their operators.
- Read by the standard with `pdf.by_standard`, where Ghostscript draws nothing or draws
  otherwise: a stream whose first filter is `/Crypt` `/Identity` in a file without
  `/Encrypt`; a JPEG 2000 image whose `colr` boxes are all of EnumCS 19 or method 4, by
  its channel count; a name found in an ancestor's or the page's resources under a null or
  undefined `/Resources`, also with `-dPDFSTOPONERROR`, where Ghostscript stops.
- Annotations by the standard, where Ghostscript draws otherwise: the `/RD` of a `Square`,
  `Circle` or `FreeText` as left, top, right, bottom; a text `Widget` with `/Q 2` right
  justified; the `/DA` font looked up first in `/AcroForm /DR`; a `FreeText` callout only
  under `/IT /FreeTextCallout`; a null `/BS`, `/BS /S`, `/Border` or `/C` of a `Link` read
  as absent; a print `Link` with `/AP` drawn by its appearance alone, where Ghostscript
  strokes a border first.
- A content number of 256 characters or more keeps its value, and a path point beyond
  ±2²³ device pixels is drawn by its exact geometry, each with `pdf.gs_limit`;
  Ghostscript reads such a number from what follows its first 256 characters and draws
  such a path otherwise.

### Fixed

- A profile switch given twice before the first input: only the last value is opened and
  checked, as in Ghostscript; an earlier missing file or a profile of another colour
  space no longer stops the run.
- On the CMYK composite devices (`tiff32nc`, `pamcmyk32`, `tiffscaled32`, `jpegcmyk`) a
  glyph on a page with transparency is drawn as the same bitmap as on an opaque page, as
  Ghostscript draws it there; the separation devices keep the outline fill.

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
