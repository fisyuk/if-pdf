# Diagnostic codes

Every error and warning of the engine carries a short stable code, such as
`input.not_found` or `pdfx.color.mixing_dotgain`. The code is part of the interface:
scripts may match on it, and it does not change when the message text changes.

Where you see a code:

- on the command line, the code follows `Error: ` or `Warning: ` at the start of a
  message on standard error: `Error: input.not_found: …`, `Warning: pages.none: …`;
- in the `info` report and in the Rust API, the code is the `code` field of an error,
  warning or note.

The part of a code before the first dot is its namespace. This page has one section per
namespace, in byte order; within a section, codes are in byte order too. Each section
starts with where its codes come from and what to do in general. In the tables,
"Raised when" says when the engine reports the code and whether it is an error or a
warning; "What to do" says what to change in the input or in the options. An empty
"What to do" cell means the advice of the section applies.

The list of codes is collected from the source code and checked by
`cargo xtask check`: a code that is not on this page, or a row whose code no longer
exists, fails the check.

## `annots` — Annotations

Raised by the edit that keeps, stamps into the page content or removes annotations by subtype (`ifpdf-content`). Errors stop the edit and leave the document as it was; warnings say what the edit leaves behind. In general: repair the annotations in the authoring application, or remove the annotations that are not needed.

The edit reads a page's boxes only where it stamps there, so a page whose `/MediaBox` the document model refuses is left as it is when nothing is stamped on it. Null and undefined `/Annots` items stay in `/Annots` (`annots.not_annotation`), also where annotations are stamped. Stamping a page's own annotation differs from the transfer of a page as a form in three places: an appearance without `/Resources` is stamped, since it takes the resources of the page on which it is used (ISO 32000-2, 7.8.3); an annotation whose `/Rect` is absent, null or undefined (Table 166 requires it) has nothing to stamp and leaves `/Annots`; and an appearance on a `/Rect` of zero width or height is stamped as Ghostscript and the engine raster draw it, moved to the `/Rect` corner and not scaled, with the note of the raster (`pdf.gs_repair`).

| Code | Raised when | What to do |
|---|---|---|
| `annots.appearance_subtype` | Warning: appearance streams of stamped annotations had no `/Subtype`; `/Subtype /Form` and `/Type /XObject` were added to them (ISO 32000-2, 8.10.1). The message counts them. | None needed. |
| `annots.dr` | Warning: stamped annotations have appearances that take a resource name only from `/AcroForm /DR`; the appearance is not completed, so the name is not found when the page is drawn, as when the annotation itself is rendered. The message counts them; an appearance without `/Resources`, which takes the page resources (ISO 32000-2, 7.8.3), is not counted. | Have the authoring application build the appearances with their own resources. |
| `annots.internal` | Error: planning the page content around the stamped annotations gave an unexpected result; this is a fault of the engine. | Report it together with the input file. |
| `annots.isolate` | Error: the content of a page cannot be set apart from the annotations to be stamped into it; the message gives the page and the reason. | Keep or remove these annotation types instead of stamping them. |
| `annots.malformed` | Error: the `/Annots` entry of a page cannot be read (of another type than an array, directly or by reference), or the annotations read from it do not match its entries. A `/Annots` that is null or refers to a null or undefined object is no annotations (ISO 32000-2, 7.3.7, 7.3.10), and the page is left as it is. |  |
| `annots.need_appearances` | Warning: widgets were stamped into the page, or painted into the raster of a flattened page, while `/NeedAppearances` is true; their existing appearances were used as they are, not built from the field values. | Have the authoring application build the field appearances, then run again. |
| `annots.not_annotation` | Warning: some entries of `/Annots` are not annotation dictionaries (null, a reference to a missing object, not a dictionary); they are left as they were. |  |
| `annots.opacity_1x` | Warning: annotations with `/CA` or `/ca` other than 1 were stamped into a PDF 1.x file; they look opaque, as Ghostscript and the rendering of the engine draw them (ISO 32000-2, table 166 and 12.5.5 disagree here). The message counts them. | Check the look of these annotations. |
| `annots.order` | Warning: stamped annotations overlap, by `/Rect`, kept annotations that come before them in `/Annots`; the kept annotations are now drawn above them, as Ghostscript does. The message counts these stamped annotations; when a page has too many annotations to check every pair, the count is an upper estimate. | Stamp or keep both kinds together if their stacking order matters. |
| `annots.own_view` | Error: an annotation to be stamped would be drawn from its other entries rather than from its appearance stream, for example a `Link` without an appearance but with a border, or a text field without an appearance but with a value; stamping draws only appearance streams. | Have the authoring application build appearances for these annotations, or keep or remove them instead of stamping. |
| `annots.page` | Error: a page whose annotations change is a direct dictionary in `/Kids` or appears in the page tree more than once, so its `/Annots` cannot be edited; or the page does not exist. | Repair the page tree in the authoring application. |
| `annots.piece_info` | Error: a page with stamped annotations, or the catalog, has a `/PieceInfo` that is not a dictionary, or the catalog has `/PieceInfo` while the trailer `/Info` is not a reference to a dictionary; the modification dates of the changed content cannot be updated. | Repair the file in the authoring application. |
| `annots.redact` | Warning: `Redact` annotations were stamped into the page; the content under them is not removed. The message counts them. | Apply the redactions in the authoring application if the content must go. |
| `annots.signature` | Warning: `/AcroForm` was removed while its `/SigFlags` says that the document has signatures; signatures do not stay valid after a full rewrite anyway, and `/Perms` is not changed. | Keep `Widget` annotations if the signature fields must stay; when flattening, keep transparency: write PDF 1.4 or later. |
| `annots.structure` | Warning: annotations were removed or stamped while the document has a structure tree; references to them from the structure tree (`OBJR`, `/StructParent`) are not updated. | Check the tagged structure if the document must stay accessible. |
| `annots.subtype` | Error: an annotation has no `/Subtype`, or its `/Subtype` is not a name (ISO 32000-2, Table 166), where the edit keeps or stamps annotations by type. When it keeps and stamps none (`-dShowAnnots=false`), such a dictionary leaves `/Annots` as every other does. |  |
| `annots.trapnet_stale` | Warning: `TrapNet` annotations were kept on pages whose content changed; the trap network describes the content before the change (ISO 32000-2, 14.11.6). The message counts them. | Trap the pages again. |
| `annots.unsupported` | Error: annotations cannot be stamped so that the page looks as before, for example `NoRotate` on a rotated page, a blend mode (`/BM`) of the annotation, or `/CA` other than 1 in PDF 2.0; the message lists the annotations and the reasons. When several refusals are listed, the code is that of the first. | Keep or remove these annotation types instead of stamping them. |
| `annots.widget_kids` | Error: a widget annotation also has a non-empty `/Kids`, so it is a parent field too. Either it is to be removed with its form field, and its kids would leave the form with it; or it stays on a page while every kid leaves, and taking the emptied field out would leave that widget without a field. The error names the widget. | Repair the form field tree in the authoring application. |
| `annots.xfa` | Warning: `/AcroForm` with an XFA form was removed; the XFA form is gone. | Keep `Widget` annotations if the form must stay; when flattening, keep transparency: write PDF 1.4 or later. |

## `args` — Argument files

Raised by the command line (`ifpdf`) when it reads `@file` arguments. Fix the argument file.

| Code | Raised when | What to do |
|---|---|---|
| `args.file` | Error: an `@file` argument file cannot be opened, or argument files are nested too deeply. |  |
| `args.quote` | Error: an argument file has a quote that is not closed. |  |

## `cli` — Command line

Raised by the command line (`ifpdf`) for faults of the command itself rather than of the PDF file. Check the command against `ifpdf -h`.

| Code | Raised when | What to do |
|---|---|---|
| `cli.encoding` | Error: an argument is not valid UTF-8. | Pass file names and values in UTF-8. |
| `cli.json` | Error: the `info` report cannot be written as JSON; this is a fault of the engine. | Report it together with the input file. |
| `cli.usage` | Error: `info` is given no file or more than one argument. | Run `ifpdf info <file.pdf>`. |

## `conform` — Conformance checks

Raised by the shared mechanism of standard checks (`ifpdf-conform`), which runs the PDF/X and PDF/A rule sets. It also keeps a claim of conformance when a document is edited and written (Rust API). These codes concern the request, the values the rules read or the claims kept, not one rule of a standard.

| Code | Raised when | What to do |
|---|---|---|
| `conform.broken` | Error: an edit, or writing the file, adds violations of a part of a standard that the document claims (PDF/X or PDF/A), and the claim is to be kept; the error lists the part and the rules. Nothing is written. | Change the edit, or let the claim be dropped. |
| `conform.date` | Error: a date that the check reads or writes is not valid: a date in `/Info` or in the XMP metadata cannot be parsed or is out of range, a date in `/Info` is not a string, the XMP packet cannot be read, or a date to be written has no time zone. | Correct the dates in `/Info` and in the XMP metadata. |
| `conform.dropped` | Warning: a claim of conformance to a part of a standard (PDF/X or PDF/A) was removed, because the edit breaks it and the claim was to be dropped in that case; the message names the part and the rules. `pdfwrite` also removes a claim that it cannot check or keep: the dates of the file cannot be read, the check of the input fails, the dates cannot be kept, or writing the file breaks it; the message then names the part and the cause. | None needed if the output need not conform; otherwise change the edit. |
| `conform.guard` | Error: the conformance guard is called out of order: it is started on a document that was already edited or has no source, or it saves another document than the one it was started on. This is a fault of the calling code. | Start the guard before any edit of the opened document, and save that document. |
| `conform.part` | Error: the requested part of the standard is not one of the rule set. In a report: the part claimed by the file is not supported, so the result is undetermined. | Choose a supported part (see the `pdfx` and `pdfa` sections). |
| `conform.repaired` | In a report: the input was opened with repairs; the verdict does not change. | Repair the file in the authoring application. |
| `conform.rule` | In a report: a rule set reported a finding under a rule it does not have, so the result is undetermined rather than conforming; this is a fault of the engine. | Report it together with the input file. |
| `conform.writer` | Error: the output written while keeping conformance cannot be opened, a claim is missing from it or was not removed, or it does not conform where it must; nothing is returned. This is a fault of the engine. | Report it together with the input file. |

## `device` — Output devices

Raised by the command line when it selects the output device (`-sDEVICE=`). Choose a device from the list in `ifpdf -h`.

| Code | Raised when | What to do |
|---|---|---|
| `device.none` | Error: no output device is given; the message lists the supported devices. |  |
| `device.not_ready` | Error: the device is known but not available yet. |  |
| `device.unsupported` | Error: the device named by `-sDEVICE=` is not supported; the message lists the supported devices. |  |

## `draw` — Creating documents

Raised by the document builder (`ifpdf-draw`) through the Rust API: new documents and pages, paths, images, fonts, ICC profiles, inks, layers and metadata. An error has a kind: `Usage` is an argument the builder does not accept, fix the call; `Input` is a damaged font, image or profile file, use an undamaged one; `Unsupported` is something the builder does not handle; `Limit` is a limit of `DrawLimits` (the field named like the code after the dot, unless the row says otherwise) or of the document. Limits guard against hostile input: raise one only for input you trust, otherwise use a smaller input. A count beyond a 32-bit index (64-bit for pages) of fonts, forms, images, profiles, inks, graphics states or pages is a `Limit` error too, out of reach in practice. Warnings come in the `warnings` of the result, and the call succeeds.

| Code | Raised when | What to do |
|---|---|---|
| `draw.box` | Error (`Usage`): a page box or another rectangle has a number that is not finite, or is empty or inverted (left not below right, or bottom not below top). | Give finite coordinates, the lower-left corner below and to the left of the upper-right one. |
| `draw.box_outside` | Warning: a page box other than the MediaBox extends beyond the MediaBox (ISO 32000-2, 14.11.2). | Keep the box within the MediaBox. |
| `draw.color` | Error (`Usage`): a colour value is out of range: a Gray, RGB or CMYK component or an ink tint outside 0…1, a Lab value outside its range, a value of a spot ink alternate out of range, or the number of values does not match the profile channels or the members of an ink set. | Give values within range, one per channel or member. |
| `draw.composite_depth` | Error (`Limit`): a composite glyph of the font nests its components deeper than the limit. |  |
| `draw.composite_refs` | Error (`Limit`): loading a composite glyph of the font would expand more component references than the limit. |  |
| `draw.date` | Error (`Usage`): a metadata date is outside the calendar: a month, day, hour, minute or second out of range, or a time zone offset beyond ±23:59. | Give a valid date and time. |
| `draw.decode_buffer_bytes` | Error (`Limit`): decoding a PNG image needs a larger buffer than the limit (for an interlaced PNG, the whole frame). |  |
| `draw.drawing_bytes` | Error (`Limit`): the content operators of one drawing (a page, form or group) exceed the limit. | Split the content into forms, or raise the limit. |
| `draw.file_bytes` | Error (`Limit`, of the document's file size): a compressed image is larger than the file size limit of the document. | Use a smaller image, or raise the file size limit of the document. |
| `draw.font` | Error (`Input`): the font file is damaged: its tables cannot be read or overlap, or the font library rejects the file. | Use an undamaged font file. |
| `draw.font_bytes` | Error (`Limit`): the font file, or the font rebuilt for embedding, is larger than the limit. |  |
| `draw.font_fstype` | Warning: the embedding permission bits of the font (OS/2 `fsType`) hold a value other than 0, 2, 4 or 8; the font is embedded as the other bits allow. | Check the font licence. |
| `draw.font_license` | Warning: the font forbids embedding (OS/2 `fsType`: restricted licence, or bitmap embedding only); its text is drawn as outlines and cannot be extracted as text. | Use a font that allows embedding if the text must stay text. |
| `draw.font_limit` | Error (`Limit`, of the font library): the font library refused the font for one of its limits. |  |
| `draw.font_subset` | Error (`Input`): the font cannot be subset for embedding. | Use another file of the font. |
| `draw.font_unsupported` | Error (`Unsupported`): the font has no Unicode character map ((3,1), (3,10) or (0,x)), or is Type 1, bare CFF, CFF2 or has no glyf or CFF outlines. | Use a TrueType or OpenType font with a Unicode character map. |
| `draw.fonts` | Error (`Limit`): more fonts than a 32-bit index holds. |  |
| `draw.forms` | Error (`Limit`): more forms than a 32-bit index holds. |  |
| `draw.glyph_missing` | Error (`Usage`): the font has no glyphs for some characters of the text; the message lists them. | Use a font that covers the text, or change the text. |
| `draw.glyphs_per_font` | Error (`Limit`): the font has more glyphs than the limit, or its subset would exceed 65 535 glyphs. |  |
| `draw.icc` | Error: the ICC profile cannot be read (`Input`; `Limit` when it is larger than `icc_bytes` or breaks another limit of the profile reader), or its number of channels does not match its colour space. | Use an undamaged ICC profile. |
| `draw.icc_channels` | Error (`Usage`): the number of channels does not match the ICC profile: the values of an ICC alternate of a spot ink, or an image with another number of channels than the profile given for it. | Give one value per profile channel, or a profile with as many channels as the image. |
| `draw.icc_class` | Error (`Unsupported`): the profile is a device link, abstract or named colour profile; an ICCBased colour space needs a profile that describes a colour space. | Use an input, display, output or colour space profile. |
| `draw.icc_ignored` | Warning: the ICC profile embedded in the image file cannot be used (it does not read, or has another number of channels than the image); the image is written in a Device colour space. | Embed a matching profile in the image, or give a profile with the call. |
| `draw.icc_space` | Error (`Unsupported`): the colour space of the profile is not Gray, RGB or CMYK. | Use a Gray, RGB or CMYK profile. |
| `draw.image` | Error (`Input`): an image has zero width or height, or compressing its samples failed. | Give an image with a positive width and height. |
| `draw.image_bpc` | Error (`Usage`): the bits per component of raw image samples or of their soft mask are not 1, 2, 4, 8 or 16. | Use 1, 2, 4, 8 or 16 bits per component. |
| `draw.image_data` | Error (`Usage`): the number of bytes of raw image samples, of a stencil or of a mask does not match the width, height, components and bits per component; the message gives both numbers. | Give exactly the number of bytes the message names. |
| `draw.image_dimension` | Error (`Limit`): a side of the image is longer than the limit. |  |
| `draw.image_kind` | Error (`Usage`): a stencil is placed as an image, or an image that is not a stencil is placed with `Canvas::stencil`. | Place stencils with `Canvas::stencil` and a paint, other images as images. |
| `draw.image_samples` | Error (`Limit`): width × height × components of the image exceed the limit. |  |
| `draw.info` | Error (`Usage`): a custom key of the document information dictionary is empty, longer than 127 bytes, a standard key, or given twice. | Use distinct custom keys of 1 to 127 bytes; set standard keys through their own fields. |
| `draw.info_xmp` | Warning: the document information dictionary was changed and the XMP metadata of the document was not; the two now disagree. | Update the XMP metadata to match. |
| `draw.ink_conflict` | Error (`Usage`): a spot ink is registered again under the same name with another alternate colour. | Use one definition for each ink name. |
| `draw.ink_existing` | Warning: an ink written into an existing document is defined differently there (the builder writes its own colour space), or the document defines it in several ways (the first in page order is compared). | Check that the definitions of the spot ink agree. |
| `draw.ink_name` | Error (`Usage`): a spot ink name is empty, longer than 127 bytes, has a zero byte, or is reserved: All, None, Cyan, Magenta, Yellow and Black have their own ink variants. | Use another name; for a reserved name, use its ink variant. |
| `draw.ink_scan` | Warning: the inks of an existing document were not read in full: a page could not be read, the resources of a page tree held too many colour spaces, or decompressing ICC alternates ran out of budget; inks not compared count as different. | Check the inks of the document; the file may be damaged. |
| `draw.inks` | Error (`Limit`): more inks than the limit, or more ink sets than a 32-bit index holds. |  |
| `draw.inkset` | Error (`Usage`): an ink set has no members or more than 32, repeats an ink, or includes All or None (ISO 32000-2, 8.6.6.5). | Give 1 to 32 distinct inks, without All and None. |
| `draw.inkset_alternate` | Error (`Unsupported`): a spot ink in an ink set has an alternate colour that is not CMYK; the builder does not mix inks in another space. | Give the spot inks of a set CMYK alternates. |
| `draw.intent` | Error (`Usage`): an output intent entry is out of bounds: the subtype is empty, longer than 127 bytes or has bytes outside 0x21…0x7E, or a text entry is longer than 32 767 bytes after encoding. | Shorten the entry, or use printable characters in the subtype. |
| `draw.intent_profile` | Error (`Usage`): an output intent whose condition is Custom or not from a registry has no destination profile or no `Info` text (ISO 32000-2, table 365). | Give the profile and the `Info` text, or a registered condition. |
| `draw.internal` | Error: an internal fault of the builder, a state that earlier checks should have ruled out. | Report it with the input and the calls that led to it. |
| `draw.jpeg` | Error (`Input`): the JPEG data is damaged: no SOI marker at the start, a second SOI, a segment length below 2, or the decoder rejects the header. | Use an undamaged JPEG file. |
| `draw.jpeg_extraneous` | Warning: bytes other than FF stand before JPEG markers; they are skipped. | None needed; produce the file again if the image looks wrong. |
| `draw.jpeg_icc` | Warning: the ICC profile in the APP2 segments of the JPEG cannot be assembled; the image is written without it. | Embed a complete profile in the JPEG, or give a profile with the call. |
| `draw.jpeg_truncated` | Error (`Input`): the JPEG data ends early: there is no EOI marker, or a segment runs past the end. | Use a complete JPEG file. |
| `draw.jpeg_unsupported` | Error (`Unsupported`): the JPEG is not one the builder embeds: precision other than 8 bits, arithmetic coding, lossless, a number of components other than 1, 3 or 4, or an unknown colour. | Convert the image to an 8-bit JPEG with Huffman coding and 1, 3 or 4 components. |
| `draw.layer` | Error (`Usage`): an extra key of a layer repeats one of the layer's own keys. | Drop the key from the extra entries. |
| `draw.layer_name` | Warning: the document already has a layer with this name. | Use another name if the layers must be told apart. |
| `draw.layers` | Error (`Limit`): more layers than the limit. |  |
| `draw.line` | Error (`Usage`): a line setting is out of range: a negative line width, a miter limit below 1, a negative dash element, or a dash array of zeros only (ISO 32000-2, 8.4.3.6). | Give a width of 0 or more, a miter limit of 1 or more, and a dash array with a non-zero element. |
| `draw.mask_group` | Error (`Usage`): a soft mask is not valid: its form has no transparency group, an Alpha mask has a backdrop colour, the group of a Luminosity mask has no colour space, or the backdrop has another number of components than that space (ISO 32000-2, table 144). | Give the mask form a transparency group; for Luminosity a colour space and a matching backdrop, for Alpha no backdrop. |
| `draw.nesting` | Warning: saves of the graphics state are nested deeper than 28 (ISO 32000-2, Annex C). | Nest fewer groups and saved states. |
| `draw.number` | Error (`Usage`): a number in a drawing call is not finite, or the content writer does not accept an operand. | Give finite numbers. |
| `draw.ocproperties` | Error (`Unsupported`): the optional content properties (`/OCProperties`) of the existing document cannot be read. | Repair the layers of the document, or add the layer to a new document. |
| `draw.outline_segments` | Error (`Limit`): text drawn as outlines (its font forbids embedding) needs more outline segments than the limit. |  |
| `draw.page_existing` | Error (`Unsupported`): pages are added to a document read from a file, or to a page tree that is missing, not a dictionary, or carries inherited page attributes; the builder adds pages to new documents only. | Build the pages in a new document. |
| `draw.page_size` | Warning: a side of the MediaBox is outside 3…14 400 units (ISO 32000-2, Annex C). | Use a page size within 3…14 400 units. |
| `draw.pages` | Error (`Limit`): more pages added than a 64-bit count holds. |  |
| `draw.path` | Error (`Usage`): a path is empty, or does not start with `move_to` or `rect`. | Start each path with `move_to` or `rect`. |
| `draw.png` | Error (`Input`): the PNG data is damaged: the decoder rejects it, an indexed image has no PLTE or a PLTE of a wrong length, or tRNS does not fit the bit depth or channels. | Use an undamaged PNG file. |
| `draw.png_color` | Warning: the PNG has gAMA, cHRM or sRGB chunks and no iCCP profile; those chunks are not used. | Embed an ICC profile (iCCP) in the PNG, or give a profile with the call. |
| `draw.rotate` | Error (`Usage`): the page rotation is not a multiple of 90. | Give a multiple of 90. |
| `draw.state` | Error (`Usage`): a graphics state parameter is out of range: an overprint mode other than 0 or 1, or a stroke or fill alpha outside 0…1. | Give values within range. |
| `draw.states` | Error (`Limit`): more graphics states than a 32-bit index holds. |  |
| `draw.text_chars` | Error (`Limit`): one text call has more characters than the limit. | Split the text into several calls. |
| `draw.text_render` | Error (`Usage`): the text render mode needs a fill or stroke paint that is not given. | Give the paint the render mode needs. |
| `draw.tounicode_shared` | Warning: one glyph of the font stands for several characters; its `ToUnicode` entry is the smallest of them. | None needed; text extraction gives that one character for the glyph. |
| `draw.wrong_document` | Error (`Usage`): a builder that already writes into one document is used with another. | Use one builder for each document. |
| `draw.wrong_draw` | Error (`Usage`): a handle (a font, image, ink, form, layer or drawing) made by another builder is used. | Use handles made by the same builder. |
| `draw.xmp` | Error (`Usage`): a metadata value has a character not allowed in XML 1.0 (a control character, U+FFFE or U+FFFF). | Remove the character. |
| `draw.xmp_exists` | Error (`Unsupported`): the document already has XMP metadata (`/Metadata`); the builder does not edit an existing packet. | Write the metadata into a document without `/Metadata`. |
| `draw.xmp_value` | Warning: a value of the document information dictionary is not carried into XMP: it is not a string, or has a character not allowed in XML 1.0. | Set the value in the XMP metadata yourself if it is needed. |

## `edit` — Editing documents

Raised when the engine edits an existing document (`ifpdf-model`, `ifpdf-cos`, `ifpdf-content`): page boxes, page labels, pages that are removed or isolated. Errors stop the edit and leave the file as it was.

| Code | Raised when | What to do |
|---|---|---|
| `edit.annot_popup` | Warning: a Popup annotation was removed from a page on its own; the `/Popup` entry of its parent annotation is not changed. | Remove the parent annotation together with its popup. |
| `edit.argument` | Error: a call to an edit has an invalid argument, for example a page that does not exist or a bad range; the file is not at fault. | Correct the options of the edit. |
| `edit.box_outside_media` | Warning: a page box set by the edit lies outside the MediaBox or has zero area. | Check the box values in the options. |
| `edit.isolate` | Warning: the content of a page ends with an unclosed `q` or `BT`; the engine closes it before it places new content over the page. | None needed. |
| `edit.page_labels` | Warning: pages were removed or reordered and the document has page labels (`/PageLabels`); the labels follow page numbers, so they have shifted. | Check the page labels of the result. |
| `edit.page_referenced` | Warning: objects refer to a removed page (the message lists them), or objects that cannot be read were not checked for such references. | Check the links and bookmarks of the result. |
| `edit.page_widgets` | Warning: widget annotations of a removed page, or a removed widget, stay as fields of `/AcroForm`. | Remove the form fields in the authoring application if they are not needed. |
| `edit.piece_info` | Warning: application data (`/PieceInfo`) of a page or form refers to the content before the edit; its modification date was updated. | None needed. |

## `env` — Environment

Raised by the command line when it reads options from the `GS_OPTIONS` environment variable. Fix or unset the variable.

| Code | Raised when | What to do |
|---|---|---|
| `env.quote` | Error: `GS_OPTIONS` contains a double quote; quotes are not supported there. |  |

## `flatten` — Transparency flattening

Raised by transparency flattening (`ifpdf-flatten`, Rust API): it finds transparency on pages and annotations, neutralises leftover transparency keys and flattens pages, for writing a PDF without transparency, as `pdfwrite` with `-dHaveTransparency=false` or `-dCompatibilityLevel` below 1.4 needs. The command line does not call it yet. Errors stop the work and leave the document as it was; warnings say what was changed or removed. Codes marked reserved are defined for the parts of flattening that are not built yet.

| Code | Raised when | What to do |
|---|---|---|
| `flatten.annotation` | Error (reserved, not raised yet): a transparent annotation is drawn on a page while annotations are to be kept as they are. |  |
| `flatten.annotation_dropped` | Warning: an annotation that is not printed and has a transparent appearance was removed from `/Annots`. | None needed. |
| `flatten.annotation_view` | Warning: transparency was neutralised in the appearance of a kept annotation: streams shown only on screen (`/R`, `/D` and other states), the appearance of a Widget or Popup that is not printed, or the `/CA`, `/ca` and `/BM` keys of an annotation without an appearance. | None needed; the printed look does not change. |
| `flatten.dpi` | Error: the resolution for flattening is 0. | Give a positive resolution. |
| `flatten.form` | Warning: widgets painted into the raster of flattened pages left the document with their form fields; the message gives the number of nodes taken out of the field tree (fields and widget kids) and whether `/AcroForm` was removed. | Keep transparency, write PDF 1.4 or later, if the form must stay. |
| `flatten.input` | Error: the call is invalid: a page named in `force` is not in the document, or `max_channels` is outside 4 to 32. | Correct the call. |
| `flatten.layers` | Warning: transparency was neutralised in content hidden by a layer, or in the appearance of an annotation hidden by a layer; the look will change when the layer is turned on. | Turn on the layers that must print before flattening. |
| `flatten.limit` | Error: a limit of `Limits` was reached while transparency was looked for, for example the number of dictionary entries walked in the document. | Raise the limit, or simplify the file. |
| `flatten.not_ready` | Error: a page has to be flattened (it is transparent or named in `force`) and holds a structure that flattening does not support yet; with annotations rendered into the raster, for example a form field structure that the removal of a painted widget does not support, and the error names the object. The error lists the pages and reasons. | Keep transparency: write PDF 1.4 or later. |
| `flatten.render` | Error (reserved, not raised yet): rendering a page to be flattened failed. |  |
| `flatten.spots` | Error (reserved, not raised yet): a spot colour does not fit into the raster of a flattened page: rendering cannot hold it, or it is beyond `max_channels`. |  |
| `flatten.structure` | Warning (reserved, not raised yet): a flattened page loses its structure tags. |  |
| `flatten.target` | Error: the target colour profile is not a CMYK profile. | Give a CMYK output profile. |

## `info` — File information

Raised by the file report (`ifpdf-info`, `ifpdf info`), which reads the file without rendering it. Notes in the report do not stop it.

| Code | Raised when | What to do |
|---|---|---|
| `info.limit` | Warning (a note of the report): a limit of the call was reached; the message names the limit and what was left unread, for example the pages after it. The ink list passes this note on as a warning. | Raise the limits in the Rust API; the command line uses the default limits. |
| `info.messages` | Warning (a note of the report): the report keeps at most 100 notes; this note counts the notes that were not shown. | None needed. |
| `info.value` | Warning (a note of the report): a value the report reads is of the wrong type, refers to a missing object, or has a chain of references longer than 8; the value is taken as absent. | Repair the file if the value matters. |

## `inks` — Inks

Raised by the ink manager (`ifpdf-inks`): the list of inks of a document and the conversion of spot inks to process colours. Errors stop the conversion; warnings say what the conversion changed beyond the ink asked for. In general: an ink that the engine cannot convert can be converted in the authoring application.

| Code | Raised when | What to do |
|---|---|---|
| `inks.convert_context` | Error: a shared part of the content would need different conversions in different places: a stream used on several pages or in several colour contexts, an inherited colour with NChannel, an annotation appearance that is also a form painted with the caller's colour, a mask with `/Matte` shared with another image. |  |
| `inks.convert_devicen` | Warning: a DeviceN colour space with an ink to convert was converted as a whole; its other inks, named in the message, went to process colours too. |  |
| `inks.convert_nchannel` | Warning: an NChannel colour space was converted as a whole because the ink to convert has no `/Colorants` entry with a Separation over DeviceCMYK. |  |
| `inks.convert_not_cmyk` | Warning: some ink definitions were converted to a colour space other than CMYK; the message counts them. | Check the colour of the result. |
| `inks.convert_overprint_zero` | Warning: after the conversion, some overprinted fills have 0 in a process ink of the converted ink; in the input they cleared the plate of their own ink. The message counts them and names the mode used. | Choose the overprint-zero mode of the conversion (`keep`, `erase`, `erase_vector`) that matches the intent. |
| `inks.convert_paints_nothing` | Warning: images and shadings under overprint that paint no channel after the conversion were removed; the message counts them. | None needed. |
| `inks.convert_sampled` | Warning: the function of some shadings was converted by sampling (1024 samples per piece); the message counts them. | None needed. |
| `inks.convert_unsupported` | Error: the conversion meets a case it does not support, for example a tint transform that cannot be evaluated, an unsupported alternate space, Indexed over a pattern, an inline image with a special colour space, or an overprinted spot that converts to inks outside those found by probing its tint transform; the message names the case. |  |
| `inks.malformed` | Error: an object the conversion needs is malformed, for example a missing or broken tint transform. Warning: an object the ink manager walks is malformed and is left unchanged. | Repair the file in the authoring application. |
| `inks.reserved` | Error: the ink named for conversion is a process ink or a reserved name (`All`, `None`), which cannot be converted. | Name a spot ink. |

## `input` — Input files

Raised by the command line for the input files it is given. Check the path and that the file is a PDF.

| Code | Raised when | What to do |
|---|---|---|
| `input.none` | Warning: the command names no input file (devices other than `pdfwrite`); nothing is processed. | Name an input file. |
| `input.not_found` | Error: an input file cannot be opened or read; the message gives the reason from the system. |  |
| `input.not_pdf` | Error: the input is not a PDF file: there is no `%PDF-` header in its first 1024 bytes. Only PDF input is supported. |  |
| `input.read` | Error: reading the input from standard input (`-`) failed. |  |

## `intents` — Output intents

Raised when the engine sets, replaces or removes output intents (`ifpdf-output-intent`). The colour of the document is not changed.

| Code | Raised when | What to do |
|---|---|---|
| `intents.class` | Warning: the class of the intent's ICC profile does not fit its subtype: PDF/X expects an output (`prtr`) profile, PDF/A an output or display (`mntr`) profile. | Use a profile of the right class. |
| `intents.no_match` | Warning: there is no output intent with the given subtype (`/S`); the file is not changed. | Check the subtype. |
| `intents.page_level` | Warning: some pages have output intents of their own (PDF 2.0); they are not changed. | None needed if the page intents are right. |
| `intents.pdfx_claim` | Warning: the file claims PDF/X (`/GTS_PDFXVersion` in `/Info` or XMP), and after the edit it has no `GTS_PDFX` output intent; the claim is not changed. | Add a `GTS_PDFX` output intent, or remove the PDF/X claim. |
| `intents.profile_header` | Warning: the header of the ICC profile given for the intent has an issue named in the message; the intent's `/Info` is taken from the profile description. | Check the profile. |
| `intents.profile_size` | Warning: the size field of the ICC profile (bytes 0 to 3) is not equal to its length. | Use a correct copy of the profile. |
| `intents.profiles_differ` | Warning: the output intents use different `/DestOutputProfile` streams; PDF/A requires one and the same object. | Use one profile stream for all output intents. |
| `intents.subtype` | Warning: the subtype `/S` of the intent is none of `GTS_PDFX`, `GTS_PDFA1` and `ISO_PDFE1`; ISO 32000 treats other values as extensions. | Check the subtype. |
| `intents.version` | Warning: the PDF version of the file is lower than output intents (PDF 1.4) or the version of the ICC profile need; the version is not changed. | Write the file with a higher PDF version. |

## `internal` — Internal faults

Raised when the engine finds itself in a state it should never reach. This is a fault of the engine, not of the input: report it together with the command and, if you can, the input file.

| Code | Raised when | What to do |
|---|---|---|
| `internal.encode` | Error: a step of writing raster output did not get what it expects from the step before, for example the composite image of a page is missing or is not 8-bit CMYK. |  |

## `output` — Output files

Raised by the command line and the plate writer for output files: names and page templates (`%d`), standard output, pipes, and writing to disk.

| Code | Raised when | What to do |
|---|---|---|
| `output.name` | Error: a file name made from the output template is not allowed, for example empty or with a forbidden character; the message says why. | Change the output file name. |
| `output.none` | Error: the device writes files, and no output file is given. | Give `-o <file>` or `-sOutputFile=<file>`. |
| `output.pipe` | Error: the output is a pipe (`\|command` or `%pipe%`), which is not supported. | Write to standard output and pipe it: `-o - \| command`. |
| `output.stdout` | Error: the device writes a file that needs seeking and cannot write to standard output. | Give an output file. |
| `output.template` | Error: the output file name has a bad `%` template, or more than one page is to be written by a device that writes a file per page and the name has no `%d`. | Use `%d` (or `%0Nd`) in the output file name. |
| `output.write` | Error: an output file cannot be created or written; the message gives the reason from the system. | Check the folder and its permissions. |

## `pages` — Page selection

Raised by the command line for page selection (`-dFirstPage`, `-dLastPage`, `-sPageList`). Check the page numbers against the page count of the input.

| Code | Raised when | What to do |
|---|---|---|
| `pages.first` | Warning: `-dFirstPage` is less than 1; pages are taken from page 1. | Number pages from 1. |
| `pages.list` | Error: `-sPageList` cannot be parsed: a decreasing range or an item not above the end of the item before it, an item after an open range, a number above 2147483647. |  |
| `pages.none` | Error: `pdfwrite` has no pages to write: no input, or the selection is empty. Warning: the selection of an input is empty for another device. |  |
| `pages.not_found` | Warning: `-sPageList` numbers beyond the end of the document are skipped, one line per input with their count and the first of them. Error: the same under `-dPDFSTOPONERROR` before the input; nothing is drawn. |  |

## `parts` — Content parts

Raised by the ink manager (`ifpdf-inks`) for rules that select parts of the page content, for example to change their colour or overprint. Errors stop the edit. In general: narrow the rules, or make the change in the authoring application.

| Code | Raised when | What to do |
|---|---|---|
| `parts.color` | Error: the new colour of a part cannot be written as asked, for example `CmykFromGray` on a part that is not DeviceGray, a `Same` tint outside a one-name Separation or DeviceN, a named ink not defined in the input, or a number that does not read back exactly. | Correct the colour in the rule. |
| `parts.context` | Error: a selected part cannot be changed in place, for example its uses differ in colour, overprint or overprint mode, it has an unbalanced `q` or `Q`, it has no place in a stream, or its previous colour cannot be restored after it. |  |
| `parts.invalid` | Error: the rules are invalid, for example too many rules, a bad field (the message gives the rule number), or a flat target for an image. | Correct the rules. |
| `parts.no_match` | Warning: a rule selected no part; the message gives its number. | Check the conditions of the rule. |
| `parts.pattern` | Error: the colour of a part painted with a shading pattern that has its own `/ExtGState` is to be changed, or the change conflicts with that `/ExtGState`. |  |
| `parts.resources` | Error: the resources needed to write the change are missing or malformed, for example `/Resources` is not a dictionary or refers to a missing object. | Repair the file in the authoring application. |
| `parts.shared_mode` | Error: the fill and the stroke of one operation would need different overprint modes (`OPM`). | Give fill and stroke of the part the same overprint mode. |
| `parts.unsupported` | Error: a selected part is of a kind whose colour is not changed, for example an inline image, an image without `/ColorSpace`, an alternate image, or a malformed or too large Indexed table. |  |

## `pdf` — Reading PDF

Raised while a PDF file is read: syntax, cross-reference table and streams (`ifpdf-cos`), document structure (`ifpdf-model`), page content (`ifpdf-content`), images and colour; a few come from saving. `pdf.malformed`, `pdf.unsupported`, `pdf.limit` and `pdf.encrypted` are errors; the other codes are warnings, and reading goes on. Codes `pdf.repair_*` are warnings: the file is damaged and was read by the repair rules. Five warnings compare the result with Ghostscript: `pdf.gs_reading`, `pdf.gs_repair`, `pdf.gs_limit`, `pdf.by_standard` and `pdf.beyond_gs`. In general the input file is damaged or uses something the engine does not support; produce it again from the authoring application.
The warnings raised when a file is opened (the cross-reference data, object streams, the page tree) are printed on the command line by every device, `pdfwrite`, `nullpage` and `txtwrite` included, and by `info`.

| Code | Raised when | What to do |
|---|---|---|
| `pdf.annots` | Warning: an annotation breaks the rules for annotations and is read in a defined way: a direct dictionary in `/Annots`, no `/Rect`, an `/AS` state missing from the appearance, flags (`/F`) out of range, or an open Popup with an appearance. |  |
| `pdf.beyond_gs` | Warning: the input is damaged, Ghostscript stops reading at the damaged place, and the engine skips only that place and reads what follows. Two kinds. A null item, or one that refers to an object the file does not define or, under the gs reading, to a member of an object stream whose value is a single reference (an item of the root's `/Kids` also to a reference chain that loops), of `/Contents` followed by a stream, or of `/Kids` followed by an item: the item is skipped and the items after it are read, where Ghostscript reads none of them. Pages that follow a `/Kids` item which `/Count` counts and the file does not give: they are numbered by the pages found, where Ghostscript numbers them by `/Count`. They are read so in rendering, previews, `info` and the Ghostscript command-line raster, `nullpage` and `txtwrite` devices, and through the API for a document opened with `Document::open_gs_reading`; editing, conversion and checks refuse where they read the array. The code does not cover a reference whose generation differs from that of the object in use, which Ghostscript reads (`pdf.by_standard`). | Produce the file again from the authoring application: the page may lack a content stream and the document a page. Expect more content, or other page numbers, than Ghostscript gives. |
| `pdf.by_standard` | Warning: the input is valid, and Ghostscript treats it otherwise than ISO 32000 does; the engine follows the standard. The message names the clause and what Ghostscript does. | None needed; expect a difference from Ghostscript output. |
| `pdf.content` | Warning: page content or a colour space breaks the standard, and the engine reads it in a defined way, as Ghostscript does or as the standard implies; the message says which. |  |
| `pdf.contents` | Warning: the `/Contents` array of a page is empty; the page has no content streams. |  |
| `pdf.duplicate_key` | Warning: a key is repeated in a dictionary; the first value is kept. |  |
| `pdf.encrypted` | Error: the file is encrypted; encrypted PDF is not supported. | Remove the encryption in another application, then run again. |
| `pdf.endobj` | Warning: a cross-reference stream object has no `endobj`. |  |
| `pdf.eof` | Warning: there is no `%%EOF` after `startxref`, or bytes follow `%%EOF`. |  |
| `pdf.flate_broken` | Warning: the FlateDecode data of an object stream breaks, and every object of the stream reads whole from the data before the break (the checksum is not reached); the stream is read. |  |
| `pdf.flate_checksum` | Warning: a FlateDecode stream ends with its adler32 checksum missing or cut short; the data is read. |  |
| `pdf.flate_padding` | Warning: more white-space than one end-of-line follows the FlateDecode data of a stream. |  |
| `pdf.flate_tail` | Warning: extra bytes follow the FlateDecode data of a stream; they are ignored. |  |
| `pdf.flate_truncated` | Warning: the FlateDecode data of a stream ends before its last block, or is shorter than the 2-byte header; what was decoded is used. |  |
| `pdf.gap` | Warning: bytes outside object bodies and cross-reference sections are skipped; the message counts object headers among them. |  |
| `pdf.gs_limit` | Warning: the input reaches a limit or a refusal of Ghostscript itself; the engine follows the standard here, so its output may differ from Ghostscript. | None needed; expect a difference from Ghostscript output. |
| `pdf.gs_reading` | Warning: the input is outside the standard or ambiguous, and the engine reads it as Ghostscript does; the message gives the standard reading and the one taken. | None needed if the output looks right; otherwise produce the file again from the authoring application. |
| `pdf.gs_repair` | Warning, listed in `repairs`: content that Ghostscript reports as an error and repairs; the engine skips the operator; a few kinds Ghostscript reads on through, some without a message, and the engine reads on the same way. The kinds, and where each is read so, are listed under this table, in "The kinds of `pdf.gs_repair`". In rendering without the `draft` option, any other kind fails the page, and the refusal names the kind. | Produce the file again from the authoring application; to render it anyway, use the `draft` option. |
| `pdf.header` | Warning: bytes stand before `%PDF-` (offsets are counted from `%`), or the header version is not one of 1.0–1.7 or 2.0. |  |
| `pdf.id` | Warning, on saving: the first `/ID` string of the source is shorter than 16 bytes in PDF 2.0 and is kept as is, or `/ID` is not an array of two strings and its first part is written anew. |  |
| `pdf.image` | Warning, from rendering: image data has a defect that the decoder reports or works around (a warning of the JPEG or JPEG 2000 decoder, a cut-short or broken JBIG2 stream, a part that is skipped); the image is drawn as Ghostscript draws such data, and the message names the defect. |  |
| `pdf.limit` | Error: a limit of the reader or of a later stage was exceeded: file size, cross-reference entries, nesting depth, items, decoded bytes, colour spaces, functions or shadings, or the glyphs and characters of a page in `txtwrite` (2²⁴); on the command line, an input file larger than the size limit. | Through the API, raise the limit for a file you trust; otherwise simplify or split the file. |
| `pdf.linearization` | Warning, on saving: a linearization dictionary or hint stream is not dropped; the message gives the reason. |  |
| `pdf.malformed` | Error: the file cannot be read: its syntax, cross-reference data, a stream or a structure required for the task is broken beyond repair. |  |
| `pdf.missing_object` | Warning: a key or an array item refers to an object the file does not define (a free entry, a number beyond `/Size`, an object of a dropped object stream). It is read as null (§7.3.10): the key counts as absent, or the reader's null rule applies where it has one; an array item is skipped where a null item is skipped. The items of one array (`/Annots`, `/AS`, `/OutputIntents`, `/Contents`, `/Kids`) give one warning per read of the array: it names the first missing object and counts the others. For an inherited `/MediaBox`, `/CropBox` or `/Rotate` a page reports the nearest such entry on its path; when further ancestors refer to missing objects too, the message counts them. The catalog keys `/OCProperties` (with its `/OCGs` and `/D`), `/OutputIntents` and `/Version` report it under `pdf.oc`, `pdf.output_intent` and `pdf.version`. |  |
| `pdf.name_nul` | Warning: a name in an object holds `#00`; it is read as the byte 0. |  |
| `pdf.oc` | Warning: optional content breaks the rules and is read in a defined way: a direct group dictionary, a group missing from `/OCGs`, an invalid visibility policy or intent, an `/OC` dictionary without a valid `/Type`, or no `/OCProperties`, so that optional content has no effect; `/OCProperties`, its `/OCGs` or its `/D` refers to a missing object: the key is absent. |  |
| `pdf.offset_base` | Warning: cross-reference offsets count from byte 0, not from `%PDF-`, while bytes stand before the header. |  |
| `pdf.output_intent` | Warning: an output intent has no subtype (`/S`), or the catalog `/OutputIntents` refers to a missing object: the key is absent. |  |
| `pdf.page_tree` | Warning: the page tree breaks the rules and is read in a defined way: the root has no `/Type /Pages` or has a `/Parent`, a node has no `/Kids`, or `/Pages` is a direct dictionary. |  |
| `pdf.predictor_real` | Warning: a `/Predictor` of a stream is written as a real number. |  |
| `pdf.reference_range` | Warning: a reference has a generation above 65,535 or an object number out of range; it is read as null. |  |
| `pdf.repair_adler32` | Warning: FlateDecode data ends with an adler32 checksum that differs from the data; the data is read whole. Without this repair kind the stream is refused. |  |
| `pdf.repair_body` | Warning: an object body at a correct cross-reference entry cannot be read; the object is unreadable and the file opens without it. |  |
| `pdf.repair_catalog` | Warning: the trailer gives no usable catalog; the only catalog found by search is used. |  |
| `pdf.repair_catalog_choice` | Warning: the trailer gives no usable catalog and the search finds several; the one with the highest object number is used. |  |
| `pdf.repair_duplicate` | Warning: while the cross-reference table is rebuilt, one object number has several bodies; the last is used, and a body in an object stream wins over a direct one. |  |
| `pdf.repair_endobj` | Warning: a dictionary or stream object has no `endobj`. |  |
| `pdf.repair_generation` | Warning: the generation number of a cross-reference entry differs from the one in the object header. |  |
| `pdf.repair_length` | Warning: the `/Length` of a stream is wrong; the stream ends at the first `endstream`. |  |
| `pdf.repair_number` | Warning: an object holds a number in exponent form, such as `5e1`; it is read as a real number. |  |
| `pdf.repair_objstm` | Warning: an object stream has a filter outside the standard ones, or its Flate data breaks with an object lost; the objects that are not read (all of them, or those after the break) are null where referenced. |  |
| `pdf.repair_size` | Warning: the cross-reference data has an entry numbered `/Size`, one past the last. |  |
| `pdf.repair_stream_keyword` | Warning: the `stream` keyword is followed by a single carriage return instead of an end-of-line. |  |
| `pdf.repair_trailer` | Warning: several trailers give `/Root` to different objects; the last is used. |  |
| `pdf.repair_truncated` | Warning: a stream is cut off by the end of the file; it is read as empty. |  |
| `pdf.repair_xref` | Warning: the cross-reference table is broken and is rebuilt by scanning the file. |  |
| `pdf.repair_xref_entry` | Warning: a cross-reference table entry is 19 bytes long instead of 20, or the entry of object 0 is marked in use. |  |
| `pdf.repair_xref_zero` | Warning: an object in use has offset 0 in the cross-reference table; its body is found by scanning. |  |
| `pdf.resources` | Warning: neither the page nor its ancestors have `/Resources`; the resources are empty. |  |
| `pdf.rotate` | Warning: the page `/Rotate` is not a number or not finite (rotation 0 is used), or not an integer multiple of 90 (it is taken to a multiple of 90 as Ghostscript does; the message gives the rotation). |  |
| `pdf.signature` | Warning, on saving: a full save of a signed document makes its digital signatures invalid (and a certifying signature forbids any change), or the signature fields could not be read. | Sign the document again after the change if the signatures must stay valid. |
| `pdf.size` | Warning: object numbers above `/Size` are referenced; those objects count as absent. |  |
| `pdf.startxref` | Warning: `startxref` points at white-space or a comment before the cross-reference section. |  |
| `pdf.stream_end` | Warning: more white-space than one end-of-line stands before `endstream`. |  |
| `pdf.stream_keyword` | Warning: spaces stand between the `stream` keyword and the end of the line. |  |
| `pdf.unsupported` | Error: the file uses a feature the engine does not support; the message names it. |  |
| `pdf.user_unit` | Warning: the page `/UserUnit` is not a number; 1.0 is used. |  |
| `pdf.version` | Warning: the catalog `/Version` is not a name of the form digits.digits or refers to a missing object (the header version is used), or a cross-reference stream is used under a header below PDF 1.5. |  |
| `pdf.xref_free0` | Warning: the free entry of object 0 has a generation other than 65535. |  |
| `pdf.xref_free_gen` | Warning: a free cross-reference entry has a generation above 65535; it is read as 65535. |  |
| `pdf.xref_offset` | Warning: a cross-reference offset points at white-space or a comment before the object. |  |
| `pdf.xref_subsection` | Warning: a file with a single cross-reference section does not have exactly one subsection starting at 0. |  |
| `pdf.xref_type` | Warning: an entry of a cross-reference stream has a type above 2; it is read as a reference to null. |  |
| `pdf.xref_zero` | Warning: an in-use cross-reference entry has offset 0. |  |

### The kinds of `pdf.gs_repair`

These kinds are drawn as Ghostscript draws them:

- a colour operator (`cs`, `CS`, `sc`, `SC`, `scn`, `SCN`, `g`, `G`, `rg`, `RG`, `k`, `K`) with too few operands or an operand of the wrong type;
- `Tj` or `TJ` with too few operands or an operand of the wrong type, `TJ` whose array has an item that is neither a string nor a number, and `"` with too few operands, also outside a text object (not `'`, and not `"` with an operand of the wrong type);
- `{` outside an operand (skipped with the operands before it);
- a form that calls itself, directly or through other forms (not a soft mask group, an annotation appearance or a pattern);
- a name the resources do not hold at `cs`, `CS`, `gs`, `scn` or `SCN` in a Pattern space, `sh`, `Do` or `BDC /OC`, with or without the category dictionary or `/Resources` (absent, null or referring to an object the file does not define), on the page, inherited and in nested streams;
- `Tf` with a name the resources do not hold, with or without `/Font`: Helvetica with WinAnsiEncoding at the operand size ("Tf: resource /Font /<name> not found: Helvetica with WinAnsiEncoding, as gs does");
- `Tj`, `TJ`, `'` or `"` with no font set (skipped, the text position does not move);
- `Td`, `TD`, `Tm`, `T*`, `Tj`, `TJ`, `'`, `"` and `ET` outside a text object with fitting operands ("<operator> outside a text object: read as gs does"): the positioning operators act as inside one; `ET` has no effect; a show shows only its first string (for `TJ` with the numbers before it) at the text matrix, leaves the text matrix and the text line matrix as they were, and in a clipping mode clips what follows as a text object holding only that show would. Outside a text object the text matrices are those the last text object or positioning operator left; `Q` restores those its `q` saved (inside a text object it keeps them); a form XObject starts with those of the calling stream, a soft mask group with those at the `gs` that sets it, each glyph of a Type 3 show with those at the start of the show, a page and an annotation appearance with identity, a pattern cell with identity on the page (under a form not measured);
- a name missing from a form's resources taken from the calling streams (not below a pattern cell, a Type 3 glyph or a soft mask); for the operators of the item above the search stops at the stream's own dictionary, or a calling form's, whose category entry or entry for the name is null or refers to an object the file does not define;
- a number in exponent form in content, read as its value;
- a form XObject whose filter is `/XXXDecode`, `/BCPDecode`, `/TBCPDecode`, `/ReusableStreamDecode`, `/PixelDifferenceDecode` or `/NullEncode` (Ghostscript draws no such form);
- an annotation `/Rect` of zero width or height;
- an image, image mask, `/Mask`, `/SMask` or inline image with one of those six filters, or whose `/DCTDecode` data is PNG data, empty or starts `FF FF D8` (not PNG or empty data of an inline image; Ghostscript draws no such image);
- an image XObject whose `/DCTDecode` data has a start-of-image marker and no image (not drawn);
- an image XObject whose `/DCTDecode` data of one sequential scan of all components ends without the end-of-image marker (drawn whole);
- image data shorter than its declared size (rows, the bytes before `endstream`, a partial predictor row of image data, a short smoothed ImageMask, an unfiltered inline image read past `EI`);
- a `/Type1` or `/TrueType` font whose font program has one of those six filters, alone or first in a filter array ("font program with filter /<name>: read as not embedded, as gs does": the font is drawn with a substitute, as a font without a program);
- `Q` without `q`;
- `Do` of a stream that has `/BBox` and neither `/Width` nor `/Height` and whose `/Subtype` is unknown (skipped) or absent (executed as a form);
- an unknown operator outside `BX`…`EX` (skipped with its operands; not a name that is two or more operators written together, not a name that starts with a digit, a sign or a dot, and not `]`, `>>` or `}`; `)` and `>` only with no operand before them);
- an ExtGState with an unknown `/BM` name (that key and the keys after it in Ghostscript's order have no effect);
- `Do` in a content stream of the page whose XObject entry in the page's resources refers to a member of an object stream whose value is a single reference (ISO 32000-2 7.5.7 forbids it) or to a reference chain that loops: `Do` is skipped and the operators after it run ("/XObject /<name> refers to object M, a compressed object that is a single reference to N G: Do /<name> is skipped, as gs does", or "… refers to a reference chain that loops at object N: …"); in a form XObject, a pattern, a Type 3 glyph, a soft mask group or an annotation appearance it is a kind not drawn, and every other resource category keeps the refusal;
- an image XObject that is not an image mask and not `/JPXDecode` with no `/ColorSpace` (absent, null or undefined; not drawn, E5);
- `cs` or `CS` of an `/Indexed` space whose lookup is absent, null, undefined or neither a string nor a stream (skipped: the current colour space and colour stay), and an image XObject in a four-member `/Indexed` array whose lookup is null or undefined (not drawn); not a three-member array or a lookup of another type in an image, not such a space nested in another (a Pattern base, an alternate, an `/Indexed` base), and not `scn` in a Pattern space, `sh` or an inline image.

One more kind is drawn only where the operator stands in a content stream of the page, not in a form XObject, a pattern, a Type 3 glyph, a soft mask group or an annotation appearance:

- `Tj` whose only operand is a hexadecimal string with an invalid character (nothing is shown; not inside a `TJ` array, not before another operator, not with another operand beside it; in editing, conversion and checks, and only when nothing but white space follows the bad pair inside the string and no boundary of the `/Contents` parts cuts it).

With `-dPDFSTOPONERROR` before an input (`Document::open_gs_reading_stop`, every device but `pdfwrite`), the drawn kinds Ghostscript stops on refuse the page instead, the text ending "; gs stops on it under -dPDFSTOPONERROR" (`ifpdf_model::GS_STOP`); the `draft` option draws them as any refusal: a colour operator with too few operands or an operand of the wrong type; a form that calls itself; a form with one of the six filters; a hexadecimal string with an invalid character inside an array or a dictionary (also inside a text object, a Type 3 glyph procedure or a soft mask group, where Ghostscript keeps exit code 0 and draws the page cut); a dictionary whose items do not pair (also inside a text object, a Type 3 glyph procedure or a soft mask group, where Ghostscript keeps exit code 0 and draws the page cut); `]`, `>>`, `)` or `>` outside an operand and outside a text object; `Do` of the `/BBox` stream above; an unknown `/BM` name; `cs` or `CS` of an `/Indexed` space without a table; `Do` of an XObject entry that Ghostscript reads as no value, above; and a name the resources do not hold: on the page always (but at `scn` only with the page `/Resources` null or undefined, the `/Pattern` category null, or the item null (not measured)), in a form, a pattern cell or an annotation appearance always (but not for a pattern cell whose `/Resources` is null, and for an entry for the name that refers to an undefined object, or a calling form's dangling entry, only when no stream below holds the name). None of them but that string and that dictionary refuses inside a Type 3 glyph procedure or a soft mask group, or a stream these call. A name found by the standard where Ghostscript reads no resources (a page under an ancestor that holds them, a form or an annotation appearance whose `/Resources` is null or undefined, taking the page's) is not refused: the `pdf.by_standard` note says so. A name the resources do not hold at the operators above where a reference on the search path (the page's own `/Resources`, a stream's own `/Resources`, the category entry, the entry for the name, a calling form's entry) refers to a number above `/Size` that has an in-use cross-reference entry is not refused, with or without the switch, at any level: the object is missing (ISO 32000-2 Table 15) and Ghostscript reads it; the operator is skipped as without the switch, and the note is `pdf.by_standard` in place of `pdf.gs_repair` ("<operator>: resource /<Category> /<name>: object N is above /Size: missing (ISO 32000-2 Table 15); gs reads the object"). The other kinds of this section are read as without the switch.

With `-dPDFSTOPONERROR` before an input, the command-line `pdfwrite` checks the pages it writes before it writes anything: it opens the input once more as the raster devices open it under the switch (the same run of pages and page sizes), reads each written page once, in the order it writes them (`-dFirstPage`, `-dLastPage`, `-sPageList`), and runs its content without drawing. Where the check refuses, the run exits with code 1 and writes no file (Ghostscript `pdfwrite` writes its file up to the error, then exits 1); the first refusal is reported, `Error: <code>: <input>: page <n>: <text>`, with the code of a model error (`pdf.malformed`, `pdf.unsupported`, `pdf.missing_object`) and `pdf.malformed` for a kind of this section. It refuses on every kind whose text ends "; gs stops on it under -dPDFSTOPONERROR", but a hexadecimal string with an invalid character inside an array or a dictionary operand, and the `>>` at its `>`, in a text object, and a dictionary whose items do not pair in a text object, a Type 3 glyph procedure or a soft mask group, and on any other kind that refuses the page in rendering, but these, which Ghostscript `pdfwrite` writes through: an unknown operator glued from the operators `fQ`, `Qq`, `ETQ`, `TjET`, `Wn` or `fill` (any other glued token, and one that begins as a number, refuses); `}` that closes a `{`; `re` with too few operands after a `}` skipped inside `BX` … `EX` dropped them; `'` with too few operands or an operand of the wrong type; a hexadecimal operand that is not parsed and the operator it belongs to; an operator inside a text object; `Do` of an XObject whose `/OC` is not a dictionary (an undefined `/OC` refuses); an annotation with no `/AP /N`, or a state dictionary with no `/AS`, where the key is absent (null or undefined refuses); a widget with no `/FT` or `/T` whose `/Parent` chain ends at an absent key (an undefined `/Parent` refuses); image data (no image is decoded). The names found by the standard above are not refused. Annotations are checked by what `pdfwrite` does with each: one it flattens (`-dPreserveAnnots=false`, or a type it does not keep) as on the raster devices, and one with no appearance of its own refuses but where ISO 32000-2 §12.5.2, Table 166 does not require one (a `/Rect` of zero width and height, `/Popup`, `/Projection`, `/Link`); one it keeps on its own entries (`/Annots` and its items, `/Subtype`, `/Rect`, `/AP`, `/AP /N` and `/AS` null or undefined, but `/AS` null), on an `/F` that refers to an undefined object, and in its appearance only on a name missing where the category entry of the appearance's `/Resources` is null; with `-dShowAnnots=false` no annotation is read. A null or undefined `/AP /N`, `/AS` or widget `/Parent` ends with the stop text on every device; the raster devices refuse those annotations with or without the switch.

Null and undefined array items, read by the document model:

- a null item, or one that refers to an object the file does not define, of `/Annots` (skipped), of `/AS` of the default optional content configuration (skipped, the later entries apply), of `/OutputIntents` (no output intent at its place; the later intents keep their places), of `/Contents` and of `/Kids` when no other item follows it in its array (skipped; otherwise `pdf.beyond_gs`);
- an item of `/Contents` that refers to a member of an object stream whose value is a single reference, and an item of the root's `/Kids` that refers to such a member or to a reference chain that loops: skipped as a null item, the items after it read, with `pdf.beyond_gs` where one follows ("/Contents item refers to object M, a compressed object that is a single reference to N G: the item is skipped, as gs does", "/Kids item refers to a reference chain that loops at object N: the item is skipped, as gs does"); such an item deeper in the page tree, and a loop as a `/Contents` item, keep the refusal.

Unusable page keys, read by the document model:

- the page `/Contents` that refers to a member of an object stream whose value is a single reference or to a reference chain that loops: no content is drawn, the annotations are ("/Contents refers to …: no content is drawn, as gs does", in `repairs`);
- the page's own `/Resources` that refers to such a member or loop: read as `<< >>`, nothing inherited from an ancestor; a name the content then looks up is a name the resources do not hold, with its own note ("/Resources refers to …: read as no resources, as gs does", a page-level note). An ancestor's such entry keeps the refusal.

They are read so in rendering, previews, `info` and the Ghostscript command-line raster, `nullpage` and `txtwrite` devices, and through the API for a document opened with `Document::open_gs_reading`; the page-level kinds (`/Contents`, `/Annots`, `/Resources`) are listed in `repairs`, the document-level ones among the warnings; editing, conversion and checks do not read them so: they refuse where they read the array or key ("compressed object of /ObjStm is a single reference", or the loop refusal) and copy it unchanged where they do not. With `-dPDFSTOPONERROR` before an input (`Document::open_gs_reading_stop`) the members and loops of these two lists and of `Do` above refuse, the page or, for a root `/Kids` item, the input at open, the text ending "; gs stops on it under -dPDFSTOPONERROR".

Page tree and page boxes, read by the document model:

- a page object that stands in the page tree more than once, with `/MediaBox`, `/CropBox`, `/Rotate` or `/Resources` differing on its paths: each occurrence takes the value of the first occurrence in the run (the pages drawn, in drawing order) whose own path gives one, and an earlier occurrence takes its own path ("page tree: object N stands more than once and /<key> differs on its paths …", one among the open warnings per page object and key). ISO 32000-2 Table 31 gives a page one parent and no reading for such a tree; this kind is read so in every reading (below);
- a page whose `/MediaBox`, its own or inherited direct array, has an item that is a direct null or refers to an object the file does not define (a free entry, a lost member of an object stream, a number with no cross-reference entry): Ghostscript does not draw the page, and the other pages keep their numbers ("page N: /MediaBox item I is null or refers to an undefined object: the page is not drawn, as gs does");
- a page whose `/CropBox` has such an item, when no `/CropBox` stands above its entry on the path and `/CropBox` does not differ on the page's paths: the media box is used, with a page-level note;
- a page with no `/MediaBox` as Ghostscript reads it: no entry on its path gives one (absent, null or a reference to an undefined object); the entry it takes, its own or an ancestor's, refers to a member of an object stream whose value is a single reference, or is of another type than an array (a number, name, string, dictionary, boolean or stream, directly, by reference or at the end of a reference chain; not inheriting past it); or the page's own entry refers to a reference chain that loops. A page whose `/MediaBox` differs on its paths (the first kind) is judged by the chain it reads in the run: one that holds no entry or an entry of another type. Such a page's media box is `[0 0 W H]`, W × H the current page size, which starts at Letter, or at the size keys before the first input (`-sPAPERSIZE` only without a `-dDEVICEWIDTHPOINTS`, `-dDEVICEHEIGHTPOINTS`, `-dDEVICEWIDTH`, `-dDEVICEHEIGHT` or `-g`), on each input, is then the size on the device of each page drawn in the run (its box by `-dUse<Box>Box`, times `/UserUnit` unless `-dNoUserUnit`, turned by `/Rotate`), and is the canvas under `-g`, `-dFIXEDMEDIA` or `-dPDFFitPage`; the page's own `/Rotate`, `/UserUnit` and boxes then apply ("page has no /MediaBox: the current page size W x H is used, as gs does", "/MediaBox refers to object N, a compressed object that is a single reference: read as no /MediaBox; …", "/MediaBox is not an array: KIND: read as no /MediaBox; …" or "/MediaBox refers to a reference chain that loops at object N: read as no /MediaBox; …", a page-level note);
- a member of an object stream whose value is a single reference `N G R` (ISO 32000-2 7.5.7 forbids it), which a page's `/CropBox`, `/BleedBox`, `/TrimBox`, `/ArtBox`, `/Rotate`, `/UserUnit` or an item of one of the five boxes refers to directly (one at the end of a reference chain keeps the refusal): it is read as the integer N, as Ghostscript reads it, and that value is then read as any other ("object M is a compressed object that is a single reference to N G: read as the integer N, as gs does", a page-level note); under `/MediaBox` such a member is the fourth kind.

The first is read so in every reading, `Document::open` and `Document::open_with` included, by the run `Document::set_run` sets (all pages after the open). Editing refuses an occurrence of such a page object until `Document::split_repeated_pages` makes one page object per occurrence, each with the values of the run and with the content and resources shared by reference; a transfer of an occurrence refuses ("page N stands in the tree more than once and /<key> differs on its paths: split the repeated pages first (Document::split_repeated_pages)"). The command-line `pdfwrite` writes it so, one page object per occurrence with the values of the run of the pages selected on the command line (the same run for each `%d` file); the own null of such a page is passed to the value of its path by the standard (ISO 32000-2, 7.3.7), where Ghostscript reads rotation 0. The third, the fourth and the fifth are read so wherever a document is opened with `Document::open_gs_reading`: rendering, previews, `info` and the Ghostscript command-line raster, `nullpage` and `txtwrite` devices; the run is all pages after the open and the pages selected on the command line, set through the API by `Document::set_run`; the current page size of the fourth follows that run from Letter, and through the API `Document::set_page_sizes` sets its start, the canvas and the box the device takes. The page of the second is left out of the command-line selection after the run, with its note; through the API `Document::skipped_by_gs` names it and `Document::page` refuses it; `info` reads it as before. Other shapes (a box by reference, an item of another type or generation, a `/CropBox` item on a page whose `/CropBox` differs on its paths) keep the refusal that names the item, and a box that is an array of other than four items keeps its own refusal; editing, conversion and checks refuse the other four where they read them (the command-line `pdfwrite` copies a page whose `/MediaBox` is absent on its path, of another type than an array or a reference chain unread, as before). The command-line `pdfwrite` writes a member of the fifth kind as the integer N where only the `/MediaBox`, `/CropBox`, `/BleedBox`, `/TrimBox`, `/ArtBox`, `/Rotate`, `/UserUnit` or a box item of pages and nodes refer to it directly, whatever the selection, as Ghostscript reads it ("object M is a compressed object that is a single reference to N G: written as the integer N, as gs reads it", `pdf.gs_repair`); a reference to it from anywhere else keeps the refusal ("compressed object of /ObjStm is a single reference"). In every reading, editing, conversion and checks included: a `/CropBox`, `/BleedBox`, `/TrimBox` or `/ArtBox` of another type than an array (directly, by reference or at the end of a reference chain) is read as absent (the PDF/X check lists it as unchecked, see `pdfx`), not inheriting past it, as Ghostscript reads it, so `-dUse<Box>Box` takes the next box ("/KEY is not an array: KIND (ISO 32000-2 Table 31: a rectangle): read as no /KEY, as gs does", `pdf.gs_reading` at the object that holds it); and under `/MediaBox`, `/CropBox`, `/Rotate`, `/UserUnit`, the page's own `/BleedBox`, `/TrimBox`, `/ArtBox` and the items of the five boxes, a reference to an object whose value is a reference is the object at the chain's end (ISO 32000-2 7.3.10), with `pdf.by_standard` where the page's own entry is such a chain and Ghostscript reads it as absent; so it is in the page tree (the catalog `/Pages`, `/Kids` and its items, `/Type`, `/Count`, `/Parent`), under `/Contents` and its items, `/Resources`, `/Annots` and its items, and in the resource entries the content of a page reads, with `pdf.by_standard` on an item of the root's `/Kids`, the root's `/Kids` itself and a `/Contents` item that refer to a chain, which Ghostscript does not follow (one note per array, naming the first item and the count), and a chain under any other key keeps the refusal; a chain that ends at null or an undefined object is read as that end, an absent key inherited past. A chain that loops refuses ("/KEY refers to a reference chain that loops at object N"), except under `/Rotate` and `/UserUnit` (rotation 0 and 1.0, with `pdf.rotate` or `pdf.user_unit`) and the page's own `/MediaBox` under `Document::open_gs_reading` (the fourth kind). With `-dPDFSTOPONERROR` before an input (`Document::open_gs_reading_stop`), a null or undefined item of `/Contents`, `/Annots` or `/Kids` (not one of another generation, and not one that refers to a number above `/Size` that has an in-use cross-reference entry: missing by ISO 32000-2 Table 15, read by Ghostscript, skipped in every reading with one `pdf.by_standard` per array, "standard: <array>: N items refer to an object number above /Size, the first at index I: missing (ISO 32000-2 Table 15), skipped; gs reads the object", and never a `pdf.gs_repair` or `pdf.beyond_gs` item) and the `/MediaBox` item above are refused, as Ghostscript stops on them (the text ends "; gs stops on it under -dPDFSTOPONERROR" for the array items); the `/AS`, `/OutputIntents`, repeated-page, `/CropBox`, no-`/MediaBox` and single-reference-member kinds are read as without the switch. So are these keys, read as null by the standard (§7.3.10), with the same ending: the page `/Group` null or undefined; the page `/Contents` null or a number with no cross-reference entry (a free entry is read as absent); the trailer `/Info` null (a free entry is read as absent); a key that refers to a number above `/Size` with an in-use entry is read as absent with `pdf.missing_object`, as without the switch; the page `/Annots`, an annotation's `/Rect` and `/AP` null or undefined (an absent `/AP` is not refused); and an inherited `/Rotate` of a page without its own, taken past an ancestor's entry that is null or undefined (the page's own such entry is not refused); and the page's own `/Resources`, `/Annots` and an `/Annots` item that refer to a reference chain ("/Resources refers to object N, whose value is a reference; gs stops …"), which Ghostscript follows with an error (an ancestor's `/Resources` is not refused).

A hexadecimal string with an invalid character that is itself an operand is no operand, and the content is read on after its bad pair (not cut by a boundary of the `/Contents` parts, no token of its rest running past its `>`); inside an array or a dictionary operand (the dictionary of an inline image included) such a string is no item, and the tokens after its bad pair are read as items of the same array or dictionary and the `>` met later as nothing, a `>>` there at a key position as the closer of the dictionary; such a `>>` inside an array held only by arrays below the operand's own, where the items of that array do not pair, drops that array, and its holder reads on (where they pair, the operand is not parsed); such a `>>` inside an array that is itself the operand skips the operator, as Ghostscript does, outside the dictionary of an inline image (not a `>>` at a value position, not when the array or dictionary closes before that `>`, not in an operand that a boundary of the `/Contents` parts cuts); `]`, `>>`, `)`, `>` outside an operand, and `}` outside `BX`…`EX` with no `{` before it on the page, are ignored and the operands stay; inside `BX`…`EX` a `}` is skipped with the operands before it, as ISO 32000-2 7.8.2 requires: Ghostscript keeps them, so an operator after it that needs them is drawn by Ghostscript and skipped by the engine. A dictionary of content whose items do not pair (an odd number, or an item at a key position that is not a name, counted after the items dropped) is dropped, as Ghostscript drops it, and the content is read on after its `>>`: as an operand it is no operand, and `BDC` or `DP` left without their property list is skipped; inside an array or a dictionary it is no item; an inline image with such a dictionary is not drawn (not in a path or a text object; not in an operand that a boundary of the `/Contents` parts cuts).

The number in exponent form, the form with such a filter, that hexadecimal string, that dictionary and those closing delimiters are read so in rendering, `info` and the Ghostscript command-line raster, `nullpage` and `txtwrite` devices; editing, conversion (the command-line `pdfwrite` included) and checks keep refusing them, except the two shapes they draw at page level: the string of the `Tj` clause above, and `)` or `>` with no operand before it.

## `pdfa` — PDF/A conformance

Raised by the PDF/A check (`ifpdf-pdfa`, ISO 19005). The clause number is given where the source names it.

| Code | Raised when | What to do |
|---|---|---|
| `pdfa.cannot_conform` | Error: under the `Remove` or `Fail` policy the file cannot be converted to PDF/A: the message lists the first 20 rules, objects and reasons, then their number. Under `Remove` the refusal comes before any edit, or after the steps when the re-check still finds a violation. | Use the `Keep` policy, or fix the listed violations first. |
| `pdfa.field` | Error: a field of the conversion target cannot serve the target part: a profile of `output_intent` or `device_defaults` whose header, version, colour model or class does not fit; that refusal comes before any edit. Also raised before any edit when a level A target (PDF/A-1a, -2a, -3a) is given `flatten`: flattening drops the marked content that the structure tree refers to. Also raised when the `flatten` or the `fonts` step of the target refuses: the text starts with `flatten:` or `fonts:` and carries the code and the text of that step (for example `flatten.spots`). That refusal comes after the plan and after the earlier claim is dropped, so the document in memory is already edited. | Give a profile whose ICC version, class and colour model fit the target part. With a level A target leave `flatten` out, or choose level B. For a refused `flatten` or `fonts` step follow the code in the text; do not write the document the refused call edited, open the input again. |
| `pdfa.fixed` | Warning: a conversion step that changes neither the look nor the meaning of the file ran (kind and number of objects). | None needed. |
| `pdfa.info_mismatch` | Warning (a note of the PDF/A-2 and PDF/A-3 check): a key of `/Info` is not equal to the matching XMP property; clause 6.6.3 recommends that they agree. | Make `/Info` and XMP agree. |
| `pdfa.kept` | Warning: under the `Keep` policy a violation that conversion does not fix stays in the file (rule, number of places, first reason). | Fix the violation, or use the `Remove` policy where it removes it. |
| `pdfa.level_changed` | Warning: the earlier PDF/A claim of the file named another conformance level; it was dropped. | None needed. |
| `pdfa.no_claim` | Warning: under the `Keep` policy the converted file is written without a PDF/A claim, because violations or unchecked rules remain. | Fix the listed violations, then convert again. |
| `pdfa.other_claim` | Error: the file claims PDF/X; conversion to PDF/A could break that claim and is refused at any policy. | Remove the PDF/X claim first if PDF/A is wanted. |
| `pdfa.part_changed` | Warning: the earlier PDF/A claim of the file named another part; it was dropped. | None needed. |
| `pdfa.policy` | Warning: `-dPDFACompatibilityPolicy` has a value other than 0, 1 or 2; the run goes on with policy 0, as gs does ("unrecognised PDFACompatibilityLevel"). | Give 0 (write the file without the claim when it cannot conform), 1 (remove what breaks the claim) or 2 (refuse). |
| `pdfa.rdf_shape` | Warning (a note of the check): the XMP packet was checked by the shape of its RDF, not by the full grammar. | None needed. |
| `pdfa.removed` | Warning: under the `Remove` policy an object was removed or rewritten with loss (for example an XMP packet that does not parse, made anew from `/Info`). | Check the removed content if it was needed. |
| `pdfa.signed` | Error: the file is signed, or its signatures cannot be read; a full write would break the signature, so conversion is refused at any policy. | Convert the unsigned file, then sign it. |
| `pdfa.target` | Error: the conversion target is not a part of PDF/A-1, -2 or -3 (PDF/A-4 is not a target). | Choose PDF/A-1a, -1b, -2a, -2b, -2u, -3a, -3b or -3u. A level A or U target converts what level B converts and gets its claim only when the file already meets the level. |
| `pdfa.version` | Error: the file is PDF 2.0 (header or catalog `/Version`); ISO 19005-1, -2 and -3 build on earlier versions, so conversion is refused at any policy. | Convert a file of PDF 1.7 or earlier. |
| `pdfa.xmp` | Error: the PDF/A claim cannot be removed because the metadata cannot be read: no catalog, no indirect `/Metadata` stream, a stream that cannot be decoded, or XMP that cannot be parsed. | Repair the XMP metadata. |
| `pdfa.xmp_rewrite` | Error: the XMP packet could not be written anew from its model during conversion or the claim (a value the writer does not hold, a prefix bound to another namespace). | Repair the XMP metadata. |

## `pdfwrite` — PDF output

Raised by the `pdfwrite` device of the command line when it writes a PDF from a page selection. Warnings say which references to pages outside the selection were changed or dropped.

| Code | Raised when | What to do |
|---|---|---|
| `pdfwrite.embed_all_fonts` | Warning: the last `-dEmbedAllFonts` is `false`; on PDF input the substitute fonts are embedded as with `true`, as Ghostscript does. | Add `-dEmbedSubstituteFonts=false` to leave them unembedded. |
| `pdfwrite.named_dest` | Warning: links of an input name destinations that the input does not have, and they were removed; or, when inputs are joined, named destinations of a later input were left as they are and resolve by the names of the first input. | Check the links of the result. |
| `pdfwrite.outline_dropped` | Warning: when inputs are joined, the outline (bookmarks) of a later input is not carried over; the output keeps the outline of the first input. | None needed. |
| `pdfwrite.page_ref` | Warning: references to removed pages from outlines, destinations and links were set to null; the message counts them. | None needed. |

## `pdfx` — PDF/X conformance

Raised by the PDF/X check (`ifpdf-pdfx`, ISO 15930), which is run through the Rust API (`ifpdf_pdfx::check`). Each code is one rule; it is the `rule` of a finding, of an unchecked rule or of a not-checked rule in the report, and the report gives the clause of the part being checked. The tables give the clause of ISO 15930-7 (PDF/X-4 and PDF/X-4p) and the other parts the rule belongs to: part 1 (PDF/X-1, PDF/X-1a:2001), part 3 (PDF/X-3:2002), part 4 (PDF/X-1a:2003), part 6 (PDF/X-3:2003). A broken "shall" rule is an error and makes the verdict "fails"; a broken "should" rule is a warning. A rule marked "not checked yet" is listed as unchecked on every file of its parts; an unchecked "shall" rule makes the verdict undetermined, not a pass. A rule marked "not decidable" cannot be decided from the file and is listed as not checked, with the reason. For parts 1, 3, 4 and 6 no rule is checked yet: each of their rules is listed as unchecked or not checked. A rule that cannot read what it needs (the XMP packet, the output intents, the profile) is listed as unchecked, with the reason. The page boxes are read as the document model reads them past reference chains. A box that is no rectangle of four numbers (another type, another count, an item that is no number, a chain that loops), or a page with no `/MediaBox`, lists the box rules of that page as unchecked: ISO 15930-7 6.1.1 asks for the features as the PDF Reference gives them. The document model reads a `/CropBox`, `/BleedBox`, `/TrimBox` or `/ArtBox` of another type as absent and refuses the other shapes. Four codes are notes about how the claim was read; `pdfx.maintain` is an error of the API. In general: correct the file in the application that produced it, or produce it again with a PDF/X setting; check the rules that are not checked yet by other means.

| Code | Raised when | What to do |
|---|---|---|
| `pdfx.actions` | Not checked yet: listed as unchecked. Violated when the document has actions or JavaScript. ISO 15930-7 6.18; also parts 1, 3, 4, 6. | Remove actions and JavaScript (links, form actions, open actions). |
| `pdfx.annot.outside` | Not checked yet: listed as unchecked. Violated when an annotation other than TrapNet and PrinterMark lies, even in part, inside the BleedBox (inside the TrimBox or ArtBox if there is no BleedBox), or a PrinterMark lies inside the TrimBox or ArtBox; touching the edge counts as outside. ISO 15930-7 6.17; also parts 1, 3, 4, 6. | Move or remove the annotation. |
| `pdfx.base.beyond` | Not checked yet: listed as unchecked. Violated when the file uses features newer than the PDF version the part is based on: PDF 1.3 for parts 1 and 3, PDF 1.4 for parts 4 and 6. | Produce the file again for the PDF version of the part, or claim a newer part. |
| `pdfx.boxes.nesting` | Not checked yet: listed as unchecked. Violated when a page box lies outside the box that must contain it: TrimBox and ArtBox within BleedBox, all three within CropBox, all within MediaBox (each when present). ISO 15930-7 6.12; also parts 1, 3, 4, 6. | Correct the page boxes. |
| `pdfx.boxes.prefer_trim` | Not checked yet: listed as unchecked. Violated (a recommendation) when a page uses ArtBox where TrimBox is preferred. ISO 15930-7 6.12; also parts 1, 4, 6. | Use TrimBox for the finished size. |
| `pdfx.boxes.trim_xor_art` | Not checked yet: listed as unchecked. Violated when a page has neither TrimBox nor ArtBox, or has both. ISO 15930-7 6.12; also parts 1, 4, 6. | Give each page a TrimBox (or ArtBox), not both. |
| `pdfx.cannot_conform` | `-dPDFX` (or `ifpdf_pdfx::convert`) under policy 1 or 2 meets what it cannot fix, or the converted file does not conform to a claim; nothing is written | Use policy 0 (`-dPDFACompatibilityPolicy=0`) to write without the claim, or fix the named objects in the input |
| `pdfx.color.alt_space` | Not checked yet: listed as unchecked. Violated when the alternate space of a Separation or DeviceN colour space is not DeviceGray or DeviceCMYK. ISO 15930-1 6.3.3, ISO 15930-4 6.2.3. | Use DeviceCMYK or DeviceGray as the alternate space. |
| `pdfx.color.colorimetric_forbidden` | Not checked yet: listed as unchecked. Violated when a printed element uses ICCBased, CalGray, CalRGB, Lab or DeviceRGB colour (including `rg` and `RG`); only DeviceCMYK, DeviceGray, Separation, DeviceN, Indexed and Pattern are allowed. ISO 15930-1 6.3.1, ISO 15930-4 6.2.1. | Convert the colour to CMYK, grey or spot colour. |
| `pdfx.color.default_colorimetric` | Not checked yet: listed as unchecked. Violated when a device colour space outside the colour model of the output condition is used without a colorimetric `Default` colour space of the right number of components in the resources. ISO 15930-3 6.2.3, ISO 15930-6 6.2.3. | Convert the colour to the space of the output condition, or add the `Default` colour space. |
| `pdfx.color.default_forbidden` | Not checked yet: listed as unchecked. Violated when a `DefaultGray`, `DefaultRGB` or `DefaultCMYK` colour space applies to printed elements, which makes device colour colorimetric. ISO 15930-1 6.3.1, ISO 15930-4 6.2.1 NOTE. | Remove the `Default` colour spaces. |
| `pdfx.color.device_space` | Not checked yet: listed as unchecked. Violated when a printed element, an alternate space, a transparency group colour space or untagged CMYK JPX data uses a device colour space other than that of the output intent; DeviceGray is allowed with a CMYK intent. ISO 15930-7 6.4.3.2; also parts 1, 3, 4, 6. | Convert the colour to the space of the output intent, or use ICC-based colour. |
| `pdfx.color.devicen_colorants` | Not checked yet: listed as unchecked. Violated when a DeviceN colour space has a spot colorant without an entry in its `Colorants` dictionary. ISO 15930-7 6.4.3.4. | Add the colorant to `Colorants`. |
| `pdfx.color.icc_cmyk_opm` | Not checked yet: listed as unchecked. Violated when 4-component ICC-based colour is painted with overprint under a CMYK output intent and the overprint mode is not 0. ISO 15930-7 6.4.3.3. | Set the overprint mode to 0 for this colour, or use DeviceCMYK. |
| `pdfx.color.icc_same_as_oi` | Not checked yet: listed as unchecked. Violated when 4-component ICC-based colour uses the same profile as the output intent. ISO 15930-7 6.4.3.3. | Use DeviceCMYK for this colour. |
| `pdfx.color.icc_version` | Not checked yet: listed as unchecked. Violated when an ICC profile of an ICC-based colour space has a version outside ICC.1:1998-09 to ISO 15076-1:2005. ISO 15930-7 6.4.3.3. | Use a profile of version 2 or 4.0 to 4.2. |
| `pdfx.color.mixing_consistent` | Not checked yet: listed as unchecked. Violated when the `PrintingOrder` arrays of the DeviceN spaces disagree, or one ink has different `Solidities` values. ISO 15930-7 6.4.3.4. | Make the mixing hints of the inks agree. |
| `pdfx.color.mixing_dotgain` | Not checked yet: listed as unchecked. Violated when the mixing hints of an NChannel colour space have `DotGain`. ISO 15930-7 6.4.3.4. | Remove `DotGain` from the mixing hints. |
| `pdfx.color.process_space` | Not checked yet: listed as unchecked. Violated when the colour space of a `Process` dictionary is not the DeviceGray, DeviceRGB or DeviceCMYK space of the output condition. ISO 15930-7 6.4.3.4. | Use the device space of the output condition. |
| `pdfx.color.separation_consistent` | Not checked yet: listed as unchecked. Violated when Separation colour spaces of one name (also as DeviceN colorants) differ in tint transform or alternate space. ISO 15930-7 6.4.3.4; also part 3. | Use one definition of each spot colour. |
| `pdfx.color.spot_name_confusing` | Not checked yet: listed as unchecked. Violated (a recommendation) when a spot colour is named Red, Green, Blue or Gray, or by a translation of Cyan, Magenta, Yellow or Black. ISO 15930-7 6.4.3.4; also parts 1, 4. | Rename the spot colour. |
| `pdfx.content.bx` | Not checked yet: listed as unchecked. Violated (a recommendation) when a content stream has `BX` and `EX` sections. ISO 15930-7 6.19; also parts 1, 3, 4, 6. | Remove the `BX`/`EX` sections. |
| `pdfx.content.unknown_operator` | Not checked yet: listed as unchecked. Violated when a content stream has an operator outside PDF Reference 1.6, even inside `BX`/`EX`, or the `PS` operator. ISO 15930-7 6.19; also parts 1, 3, 4, 6. | Remove the operator. |
| `pdfx.encrypt` | Error: the file is encrypted (the trailer has `Encrypt`). ISO 15930-7 6.15; also parts 1, 3, 4, 6. | Remove the encryption. |
| `pdfx.external.filespec_ef` | Not checked yet: listed as unchecked. Violated when a file specification has no embedded file (`EF`). ISO 15930-7 6.7. | Embed the file or remove the reference. |
| `pdfx.external.filespec_none` | Not checked yet: listed as unchecked. Violated when the file has a file specification (OPI, reference XObject, external stream, embedded file or file attachment). ISO 15930-3 6.15, ISO 15930-4 6.4, ISO 15930-6 6.4. | Remove the file specifications. |
| `pdfx.external.opi` | Not checked yet: listed as unchecked. Violated when an image or form XObject has an `OPI` dictionary. ISO 15930-7 6.7; also parts 1, 3, 6. | Replace the OPI proxies with the high-resolution images and remove `OPI`. |
| `pdfx.external.ref` | Not checked yet: listed as unchecked. Violated when a form XObject is a reference XObject (has `Ref`). ISO 15930-7 6.7; also parts 3, 6. | Import the referenced page into the file. |
| `pdfx.external.stream_f` | Not checked yet: listed as unchecked. Violated when a stream dictionary has `F`: its data is in an external file. ISO 15930-7 6.7; also parts 1, 3, 6. | Embed the stream data. |
| `pdfx.filter.allowed` | Not checked yet: listed as unchecked. Violated when a stream uses a filter outside the standard filters of PDF Reference 1.6, or `LZWDecode` or `Crypt`. ISO 15930-7 6.8; also parts 1, 3, 4, 6. | Recompress the stream with an allowed filter, such as Flate. |
| `pdfx.filter.codec_conformance` | Not decidable (listed as not checked): DCT, JPX and JBIG2 data must follow their own standards; the engine does not check this, and data it cannot decode is an error of the operation that reads it. ISO 15930-7 6.8. | Recompress the image if a decoder rejects it. |
| `pdfx.filter.image_only` | Not checked yet: listed as unchecked. Violated when a stream that is not an image uses a filter other than Flate or RunLength, or an image uses a filter other than DCT, Flate, RunLength or (1-bit) CCITT, or any stream uses LZW. ISO 15930-1 6.8. | Recompress the stream with an allowed filter. |
| `pdfx.fixed` | Warning: a PDF/X conversion step ran (boxes, transfer functions, LZW streams, metadata, flattening, fonts), with its number of objects | Nothing; informational |
| `pdfx.font.embeddable` | Not checked yet: listed as unchecked. Violated (a recommendation) when a font does not allow embedding by its licence. ISO 15930-1 6.4, ISO 15930-3 6.3, ISO 15930-4 6.3, ISO 15930-6 6.3. | Use a font that may be embedded. |
| `pdfx.font.embedded` | Not checked yet: listed as unchecked. Violated when a font of printed text is not embedded with its glyphs, metrics and encoding; text drawn only in rendering mode 3 (invisible) is exempt. ISO 15930-7 6.5.1; also parts 1, 3, 4, 6. | Embed the font. |
| `pdfx.font.notdef` | Not checked yet: listed as unchecked. Violated when text shows the `.notdef` glyph. ISO 15930-7 6.5.2. | Correct the text or the font encoding. |
| `pdfx.font.truetype_encoding` | Not checked yet: listed as unchecked. Violated when a non-symbolic TrueType font has an encoding other than MacRomanEncoding or WinAnsiEncoding, or `Differences`; or a symbolic one has `Encoding` or not exactly one `cmap` subtable. ISO 15930-7 6.5.4. | Embed the font again with an allowed encoding. |
| `pdfx.font.widths` | Not checked yet: listed as unchecked. Violated when the glyph widths in a font dictionary disagree with the font program. ISO 15930-7 6.5.3. | Embed the font again. |
| `pdfx.gs.blend_mode` | Not checked yet: listed as unchecked. Violated when a graphics state has a blend mode (`BM`) outside PDF Reference 1.6. ISO 15930-7 6.20. | Use a standard blend mode. |
| `pdfx.gs.halftone` | Not checked yet: listed as unchecked. Violated when a halftone is not of type 1 or 5, has `HalftoneName`, or has `TransferFunction` where it is not required. ISO 15930-7 6.13; also parts 1, 3, 4, 6. | Remove the halftones from the file. |
| `pdfx.gs.transfer` | Not checked yet: listed as unchecked. Violated when a graphics state has `TR` or `HTP`, or `TR2` other than `Default`. ISO 15930-7 6.13; also parts 1, 3, 4, 6. | Remove the transfer functions. |
| `pdfx.id.conformance` | Note: `/Info` has `GTS_PDFXConformance` in a file claiming PDF/X-1a:2003, PDF/X-3:2002 or PDF/X-3:2003, where the key does not select the part. |  |
| `pdfx.id.conformance_key` | Error: `/Info` has `GTS_PDFXConformance` in a PDF/X-4 file. ISO 15930-7 6.11; also part 1. | Remove `GTS_PDFXConformance` from `/Info`. |
| `pdfx.id.copy` | Note: the same claim value is in both the XMP `pdfxid:GTS_PDFXVersion` and the `/Info` `GTS_PDFXVersion`; the claim is read from the carrier of its part. |  |
| `pdfx.id.multiple` | Note: the XMP and `/Info` carriers claim different parts; the part is taken from XMP. | Keep one claim. |
| `pdfx.id.other_pdfxid` | Error: the XMP has `pdfxid` properties other than `GTS_PDFXVersion`. ISO 15930-7 6.11. | Remove the other `pdfxid` properties. |
| `pdfx.id.unknown` | Note: `GTS_PDFXVersion` in XMP or in `/Info` has a value the engine does not know; that carrier gives no claim. | Correct the value to the name of a PDF/X part. |
| `pdfx.id.version` | Error: the XMP has no `pdfxid:GTS_PDFXVersion`, it is not simple text, or it differs from the name of the part (`PDF/X-4`, `PDF/X-4p`). ISO 15930-7 6.11 (PDF/X-4), ISO 15930-7 A.3 (PDF/X-4p); also parts 1, 3, 4, 6. | Write the part name in `pdfxid:GTS_PDFXVersion`. |
| `pdfx.image.alternates_default` | Not checked yet: listed as unchecked. Violated when an image has an alternate image with `DefaultForPrinting` true. ISO 15930-7 6.16; also parts 1, 3, 4, 6. | Remove the alternate images, or the `DefaultForPrinting` flag. |
| `pdfx.image.alternates_same_area` | Not decidable (listed as not checked): alternate images must show the same area of the same picture; this needs comparing pictures, which the information check does not do. ISO 15930-7 6.16; also parts 1, 3, 4, 6. |  |
| `pdfx.info.recommended` | Not checked yet: listed as unchecked. Violated (a recommendation) when `/Info` has no `Creator` or `Producer`. ISO 15930-1 6.13, ISO 15930-3 6.6, ISO 15930-4 6.7, ISO 15930-6 6.7. | Add `Creator` and `Producer` to `/Info`. |
| `pdfx.info.required` | Not checked yet: listed as unchecked. Violated when there is no `/Info`, or its `CreationDate`, `ModDate` or `Title` is missing or empty. ISO 15930-1 6.13, ISO 15930-3 6.6, ISO 15930-4 6.7, ISO 15930-6 6.7. | Fill in the document information. |
| `pdfx.intent` | Not checked yet: listed as unchecked. Violated when a rendering intent (`ri`, `RI` of a graphics state, `Intent` of an image) is not one of the four standard names. ISO 15930-7 6.23. | Use a standard rendering intent. |
| `pdfx.intent.forbidden` | Not checked yet: listed as unchecked. Violated (a recommendation) when the content sets a rendering intent (`ri` or `RI`). ISO 15930-1 annex A. | Remove the rendering intents. |
| `pdfx.jpx.baseline` | Not decidable (listed as not checked): JPX data must use only the baseline set of the JPX format; the engine has no means to check this. ISO 15930-7 6.27. |  |
| `pdfx.jpx.channels` | Not checked yet: listed as unchecked. Violated when a JPX image has a number of channels other than 1, 3 or 4. ISO 15930-7 6.27. | Convert the image. |
| `pdfx.jpx.ciejab` | Not checked yet: listed as unchecked. Violated when a JPX image uses the CIEJab colour space (enumerated 19). ISO 15930-7 6.27. | Convert the image to another colour space. |
| `pdfx.jpx.colr_count` | Not checked yet: listed as unchecked. Violated when a JPX image has more than one colour specification. ISO 15930-7 6.27. | Convert the image. |
| `pdfx.jpx.depth` | Not checked yet: listed as unchecked. Violated when a JPX image has a bit depth other than 1, 8 or 16, or channels of different depths. ISO 15930-7 6.27. | Convert the image. |
| `pdfx.kept` | Warning: under policy 0 a PDF/X violation the conversion does not fix stays in the file | Fix the named rule in the input if the claim is needed |
| `pdfx.limits.cid` | Not checked yet: listed as unchecked. Violated when a CID is greater than 65 535. ISO 15930-7 6.25. |  |
| `pdfx.limits.devicen` | Not checked yet: listed as unchecked. Violated when a DeviceN colour space has more than 32 components. ISO 15930-7 6.25. |  |
| `pdfx.limits.integer` | Not checked yet: listed as unchecked. Violated when an integer is outside -2^31 to 2^31 - 1. ISO 15930-7 6.25. |  |
| `pdfx.limits.name` | Not checked yet: listed as unchecked. Violated when a name is longer than 127 bytes. ISO 15930-7 6.25. |  |
| `pdfx.limits.objects` | Not checked yet: listed as unchecked. Violated when the file has more than 8 388 607 indirect objects. ISO 15930-7 6.25. |  |
| `pdfx.limits.q_depth` | Not checked yet: listed as unchecked. Violated when graphics states (`q`) nest deeper than 28. ISO 15930-7 6.25. |  |
| `pdfx.limits.real` | Not checked yet: listed as unchecked. Violated when a real number is greater than 3.403 x 10^38 in magnitude. ISO 15930-7 6.25. |  |
| `pdfx.limits.string` | Not checked yet: listed as unchecked. Violated when a string in a content stream is longer than 32 767 bytes. ISO 15930-7 6.25. |  |
| `pdfx.maintain` | Error: a caller of the Rust API asked the PDF/X rule set to keep or drop a PDF/X claim while editing a document; this is not supported yet. | Edit the file without keeping the PDF/X claim, then check it again. |
| `pdfx.meta.creator_single` | Error: `/Info` has `Author` and the XMP `dc:creator` is not an `rdf:Seq` of one item. ISO 15930-7 6.10.2. | Make `dc:creator` one item. |
| `pdfx.meta.document_uuid` | Warning: the XMP `xmpMM:DocumentID` is not a `uuid:` URI. ISO 15930-7 6.10.4. | Use a `uuid:` URI. |
| `pdfx.meta.file_ids` | Error: the XMP has no `xmpMM:DocumentID`, `xmpMM:VersionID` or `xmpMM:RenditionClass`. ISO 15930-7 6.10.4. | Add the missing properties. |
| `pdfx.meta.info_xmp` | Error: a `/Info` key that has an XMP counterpart (ISO 15930-7 table 3) has no equal value in XMP, or another `/Info` key is written in a predefined XMP schema. ISO 15930-7 6.10.2. | Make `/Info` and XMP agree. |
| `pdfx.meta.packet_header` | Error: the XMP packet header has the `bytes` or `encoding` attribute. ISO 15930-7 6.10.3. | Remove the attributes from the packet header. |
| `pdfx.meta.prefixes` | Error: an XMP property of a schema of ISO 15930-7 table 2 uses a prefix other than `dc`, `pdf`, `xmp`, `xmpMM` or `pdfxid`. ISO 15930-7 6.10.1. | Write the properties with the standard prefixes. |
| `pdfx.meta.present` | Error: the catalog has no `Metadata`, or it is not a stream. ISO 15930-7 6.10.1. | Add the XMP metadata stream. |
| `pdfx.meta.recommended` | Warning: the XMP has no `xmp:CreatorTool` or `pdf:Producer`. ISO 15930-7 6.10.4. | Add the properties. |
| `pdfx.meta.required` | Error: the XMP `xmp:CreateDate`, `xmp:ModifyDate`, `xmp:MetadataDate` or `dc:title` is missing or empty. ISO 15930-7 6.10.4. | Add the missing properties. |
| `pdfx.meta.unfiltered` | Error: a metadata stream (`/Type /Metadata`) has a `Filter`. ISO 15930-7 6.10.1. | Store the metadata streams uncompressed. |
| `pdfx.meta.version_encoding` | Error: `/Info` `GTS_PDFXVersion` is a Unicode string, not PDFDocEncoding. ISO 15930-7 6.10.2. | Write the value in PDFDocEncoding. |
| `pdfx.meta.wellformed` | Error: the XMP is not well-formed XML 1.0 or not in RDF form. ISO 15930-7 6.10.6. | Write the metadata again. |
| `pdfx.name.escaped` | Not checked yet: listed as unchecked. Violated when a font or colorant name has bytes outside 33 to 126 not written as `#xx`. ISO 15930-7 6.6. | Write such bytes as `#xx`. |
| `pdfx.name.utf8` | Not checked yet: listed as unchecked. Violated when a font or colorant name is not UTF-8 after `#xx` decoding. ISO 15930-7 6.6. | Rename the font or colorant. |
| `pdfx.no_claim` | Warning: a PDF/X claim is dropped, or the file is written without one (`-dPDFX=1` and `=3` write none of their own) | Give `GTS_PDFXVersion` in a definition file's `/DOCINFO`, or fix what keeps the file from the part |
| `pdfx.oc.as` | Not checked yet: listed as unchecked. Violated when an optional content configuration has `AS`. ISO 15930-7 6.24. | Remove `AS` from the configurations. |
| `pdfx.oc.name` | Not checked yet: listed as unchecked. Violated when an optional content configuration (default or alternate) has no `Name`, or the name is not unique. ISO 15930-7 6.24. | Give each configuration its own name. |
| `pdfx.oc.order` | Not checked yet: listed as unchecked. Violated when the `Order` of an optional content configuration is neither empty nor refers to every optional content group. ISO 15930-7 6.24. | List all groups in `Order`, or leave it empty. |
| `pdfx.oi.channels` | Error: the profile of the PDF/X output intent has a colour space other than GRAY, RGB or CMYK. For PDF/X-4p the rule is listed as unchecked. ISO 15930-7 6.4.1; also parts 1, 4. | Use an output profile of 1, 3 or 4 channels. |
| `pdfx.oi.condition` | Warning: the PDF/X output intent has no `OutputCondition`. ISO 15930-7 6.4.2.1; also parts 1, 4, 6. | Add a readable `OutputCondition`. |
| `pdfx.oi.count` | Error: the catalog has not exactly one output intent with `/S /GTS_PDFX`; when the output intents cannot be read, the rule is listed as unchecked. ISO 15930-7 6.4.2.1; also parts 1, 3, 4, 6. | Keep exactly one PDF/X output intent. |
| `pdfx.oi.custom` | Warning: the `OutputConditionIdentifier` is `Custom` (in any case). ISO 15930-7 6.4.2.1. | Use the name of a registered condition, or a descriptive name. |
| `pdfx.oi.identifier` | Error: the PDF/X output intent has no `OutputConditionIdentifier` text string. ISO 15930-7 6.4.2.1; also parts 1, 3, 4, 6. | Add `OutputConditionIdentifier`. |
| `pdfx.oi.info` | Warning: the `OutputConditionIdentifier` is not in the engine's copy of the ICC registry (its date is in the message) and the output intent has no `Info`. ISO 15930-7 6.4.2.1 NOTE 7; also part 3. | Add `Info` describing the condition, or use a registered identifier. |
| `pdfx.oi.profile_atob1` | Not checked yet: listed as unchecked. Violated when the output intent profile has no `A2B1` tag. ISO 15930-1 6.3.2. | Use a profile with `A2B1`. |
| `pdfx.oi.profile_class` | Error: the output intent profile is not of the output class (`prtr`). For PDF/X-4p the profile is external and the rule is listed as unchecked. ISO 15930-7 6.4.2.1; also parts 3, 4, 6. | Use an output (printer) profile. |
| `pdfx.oi.profile_embedded` | Error: the PDF/X output intent has no `DestOutputProfile`, it is not a stream, or a PDF/X-4 file has `DestOutputProfileRef`. ISO 15930-7 6.4.2.1 (PDF/X-4); also parts 1, 3, 4, 6. | Embed the output profile as `DestOutputProfile`. |
| `pdfx.oi.profile_version` | Error: the output intent profile has a version other than 2.x or 4.0 to 4.2. For PDF/X-4p the rule is listed as unchecked. ISO 15930-7 6.4.2.1; also parts 1, 3, 4, 6. | Use a profile of version 2 or 4.0 to 4.2. |
| `pdfx.oi.registry_entry` | Warning: `RegistryName` is the ICC registry, but the `OutputConditionIdentifier` is not in the engine's copy of the registry (its date is in the message). ISO 15930-7 6.4.2.1; also parts 1, 4, 6. | Check the identifier against the ICC registry. |
| `pdfx.oi.registry_name` | Error: `RegistryName` is not a string, or the `OutputConditionIdentifier` names a condition of the ICC registry and `RegistryName` is not `http://www.color.org`. ISO 15930-7 6.4.2.1; also parts 1, 3, 4, 6. | Set `RegistryName` to `http://www.color.org`. |
| `pdfx.oi.registry_required` | Not checked yet: listed as unchecked. Violated when the `OutputConditionIdentifier` names a condition of the ICC registry and `RegistryName` is missing. ISO 15930-1 6.3.2, ISO 15930-3 6.2.2. | Set `RegistryName` to `http://www.color.org`. |
| `pdfx.oi.registry_url` | Warning: a `RegistryName` other than the ICC registry is not a URL. ISO 15930-7 6.4.2.1; also parts 1, 4, 6. | Give the URL of the registry. |
| `pdfx.perms` | Error: `Perms` has keys other than `UR` and `UR3`. ISO 15930-7 6.15. | Remove the other permissions. |
| `pdfx.presentations` | Not checked yet: listed as unchecked. Violated when the name tree has `AlternatePresentations`, or a page has `PresSteps`. ISO 15930-7 6.22. | Remove the presentation entries. |
| `pdfx.preseparated` | Not decidable (listed as not checked): whether a file is preseparated (one page per ink) cannot be told from the file: a one-colour document looks the same. ISO 15930-7 6.1.2; also parts 1, 3, 4, 6. |  |
| `pdfx.ps.xobject` | Not checked yet: listed as unchecked. Violated when the file has a PostScript XObject, or a form XObject with `/Subtype2 /PS`. ISO 15930-7 6.14; also parts 1, 3, 4, 6. | Remove the PostScript fragments. |
| `pdfx.removed` | Warning: under policy 1 annotations not entirely outside the BleedBox are removed | Nothing; informational |
| `pdfx.single_condition` | Not decidable (listed as not checked): whether the file is prepared for one printing condition, with everything that affects its appearance inside it, cannot be told from the file. ISO 15930-7 6.3; also parts 3, 6. |  |
| `pdfx.trailer.id` | Error: the trailer has no `ID`, or it is not an array of two strings. ISO 15930-7 6.10.4; also parts 1, 3, 4, 6. | Write the file again with a file identifier. |
| `pdfx.transparency.alpha` | Not checked yet: listed as unchecked. Violated when a graphics state has a constant alpha (`CA`, `ca`) other than 1. ISO 15930-1 (by its base, PDF 1.3), ISO 15930-3 annex D, ISO 15930-4 6.16, ISO 15930-6 6.16. | Flatten the transparency. |
| `pdfx.transparency.blend` | Not checked yet: listed as unchecked. Violated when a graphics state has a blend mode other than Normal or Compatible. ISO 15930-1 (by its base, PDF 1.3), ISO 15930-3 annex D, ISO 15930-4 6.16, ISO 15930-6 6.16. | Flatten the transparency. |
| `pdfx.transparency.group` | Not checked yet: listed as unchecked. Violated when the file has a transparency group. ISO 15930-1 (by its base, PDF 1.3), ISO 15930-3 annex D, ISO 15930-4 6.16, ISO 15930-6 6.16. | Flatten the transparency. |
| `pdfx.transparency.smask` | Not checked yet: listed as unchecked. Violated when the file has a soft mask (`SMask`). ISO 15930-1 (by its base, PDF 1.3), ISO 15930-3 annex D, ISO 15930-4 6.16, ISO 15930-6 6.16. | Flatten the transparency. |
| `pdfx.trapped.trapnet` | Error: a page has a TrapNet annotation and the XMP `pdf:Trapped` is not `True`. ISO 15930-7 6.9; also parts 1, 3, 4, 6. | Set `pdf:Trapped` to `True`. |
| `pdfx.trapped.trapnet_keys` | Error: a TrapNet annotation has a non-empty `FontFauxing`, or the `PCM` of its appearance is not the colour space of the output condition; without a PDF/X output intent the rule is listed as unchecked. ISO 15930-7 6.9; also parts 1, 3, 4, 6. | Trap the file again for the output condition. |
| `pdfx.trapped.value` | Error: the XMP `pdf:Trapped` is missing, not simple text, or neither `True` nor `False`. ISO 15930-7 6.9; also parts 1, 3, 4, 6. | Set `pdf:Trapped` to `True` or `False`. |
| `pdfx.version` | The input of `-dPDFX` is PDF 2.0 | Convert from a PDF 1.x input |
| `pdfx.viewer_prefs` | Not checked yet: listed as unchecked. Violated when `ViewArea`, `ViewClip`, `PrintArea` or `PrintClip` of the viewer preferences is not `MediaBox` or `BleedBox` (`BleedBox` only if every page has one). ISO 15930-7 6.21; also parts 4, 6. | Set them to `MediaBox`, or remove them. |
| `pdfx.x4p.profile_ref` | Error: the PDF/X-4p output intent has `DestOutputProfile`, has no valid `DestOutputProfileRef` (`ProfileName`, a 16-byte `CheckSum`, `ProfileCS`, `ICCVersion`, a non-empty `URLs` array of URL file specifications with `F`), or has `ColorantTable`. ISO 15930-7 A.2 (PDF/X-4p). | Correct the profile reference. |
| `pdfx.x4p.set` | Always listed as unchecked for PDF/X-4p: the file and its external profile form a set, and the engine does not open the profile named by `URLs`, so the verdict is undetermined. ISO 15930-7 A.1 (PDF/X-4p). | Check the external profile by other means. |
| `pdfx.xfa` | Not checked yet: listed as unchecked. Violated when the interactive form has `XFA`. ISO 15930-7 6.26. | Remove the XFA form. |

## `postscript` — PostScript fragments

Raised by the command line for PostScript given with `-c`: only a few operators are understood. Remove the fragment or replace it with a command-line switch.

| Code | Raised when | What to do |
|---|---|---|
| `postscript.pdfmark` | Error: `-c` uses `pdfmark`, which is not run there; or a definition file input (a non-PDF input with `pdfmark`, as the gs PDF/A definition file) fails: a PostScript error outside `stopped` (`undefined`, `typecheck`, `rangecheck`, `stackunderflow`, `unmatchedmark`, `invalidfileaccess`, `undefinedfilename`, `syntaxerror`, `limitcheck`), a pdfmark kind other than `/DOCINFO`, `/OBJ` and `/PUT`, a `/PUT` into `{Catalog}` of a key other than `/OutputIntents`, into a predefined object such as `{Page1}` or into an object not defined by `/OBJ`, or an object defined twice. The text names the input and the line; nothing is written. Also a warning: an undefined name caught by `stopped` (for example a removed path variable). | Give pdfmarks as a definition file input, not in `-c`. In a definition file keep to the operators `pdfmark def file systemdict known get cvn currentpagedevice dup pop eq if ifelse stopped cleartomark print =`; a profile the file opens must be named by `--permit-file-read` (the file, or its folder with a trailing `/`). |
| `postscript.setdistillerparams` | Error: `-c` uses `setdistillerparams`, which is not supported yet. | Use `-d` and `-s` switches. |
| `postscript.setpagedevice` | Error: `-c` uses `setpagedevice`; page device parameters from PostScript are not supported. | Use `-d` and `-s` switches. |
| `postscript.syntax` | Error: the PostScript text of `-c` cannot be parsed. |  |
| `postscript.unsupported` | Error: `-c` has PostScript other than `quit`, `N setvmthreshold` and `save pop`, the only fragments accepted. |  |

## `preview` — Page previews

Raised by the raster page preview (`ifpdf-preview`): one page of a PDF rendered to a PNG or JPEG image. Errors stop the preview; warnings say what it left out.

| Code | Raised when | What to do |
|---|---|---|
| `preview.encode` | Error: the preview image cannot be encoded as PNG or JPEG. |  |
| `preview.encrypted` | Error: the PDF is encrypted; encrypted PDF is not supported. | Remove the encryption in another application, then run again. |
| `preview.equivalent` | Warning: in draft mode, a plate has no CMYK equivalent and is left out of the composite preview. | None needed for a draft. |
| `preview.limit` | Error: the input is larger than 64 MiB, the preview would have more pixels than 2^27, or a side of a JPEG preview would be longer than JPEG allows. | Lower the resolution, or use PNG. |
| `preview.messages` | Warning: the preview keeps a limited number of warnings; this one counts those not shown. | None needed. |
| `preview.open` | Error: the PDF cannot be opened; the message gives the code of the reading error. | Repair the input in the authoring application. |
| `preview.page` | Error: the requested page does not exist. | Check the page number. |
| `preview.scale` | Error: the resolution is outside 1 to 65 535 dpi, or the preview would be less than a pixel on a side. | Choose another resolution. |
| `preview.ticket` | Error: the preview options are invalid, for example a transparent background with JPEG or a JPEG quality outside 1 to 100. | Correct the options. |

## `profile` — ICC profiles on the command line

Raised by the command line for ICC profiles given as options. Check the path and that the file is an ICC profile of the expected colour space.

| Code | Raised when | What to do |
|---|---|---|
| `profile.class` | Error: the class of the given profile does not fit the switch: a profile for an object kind (`-sVectorICCProfile`, `-sTextICCProfile`, `-sImageICCProfile`) must be an output profile (`prtr`); a proof profile (`-sProofProfile`) must be a display, output or input profile (`mntr`, `prtr`, `scnr`) that can be converted both to and from; a device link (`-sDeviceLinkProfile`) must be of class `link`. |  |
| `profile.name` | Error: no byte of the `-sOutputICCProfile` value is allowed in a PNG profile name (Latin-1 32–126 and 161–255), so a PNG device cannot name the profile; checked before rendering. | Give the profile a file name with such bytes. |
| `profile.not_icc` | Error: the file given as an ICC profile is not an ICC profile (no `acsp` signature in its header). |  |
| `profile.read` | Error: a profile file given on the command line cannot be opened or read. |  |
| `profile.space` | Error: the colour space of the given profile does not fit the switch, for example a switch for CMYK with a profile that is not CMYK. |  |

## `render` — Rendering

Raised while pages are rendered to pixels (`ifpdf-render`, `ifpdf-color`, `ifpdf-preview`, `ifpdf-separate`): limits, and places where the result is an approximation.

| Code | Raised when | What to do |
|---|---|---|
| `render.aa` | Warning: anti-aliasing was turned off because the supersampled raster went beyond the limits of the call. | Lower the resolution to keep anti-aliasing. |
| `render.default_applied` | Warning: DeviceGray or DeviceCMYK was replaced by the file's `/DefaultGray` or `/DefaultCMYK`, whose profile differs from the output profile. | None needed. |
| `render.draft` | Warning (draft mode): something not supported yet was skipped, or an ink whose CMYK equivalent was not computed was left out of the composite; the message lists them. | None needed for a draft; for a final result, render without draft mode. |
| `render.limit` | Error: rendering a page needs more than a limit allows; the message names the limit, the need and the limit. | Lower the resolution, or raise the limit in the Rust API. |
| `render.not_ready` | Error: a page uses something rendering does not support yet; the message lists it. In draft mode it is skipped with `render.draft` instead. | Use draft mode for an approximate result. |
| `render.options` | Error: the render options do not fit together: the output profile's colour model differs from the process colours, alpha is asked for without RGB output, 16 bits per channel with RGB or gray output, a resolution axis is not a finite number of at least 1, a canvas side is not a finite number above 0 or is wider than the raster limit in pixels, or the page space is asked for together with a resolution pair or a canvas; the message names the mismatch. | Change the options in the Rust API or the command line so that they match. |
| `render.shade_approx` | Warning (draft mode): a shading of a kind whose exact rule is not available was drawn by the nearest rule; the message names the kind and counts them. | None needed for a draft. |

## `save` — Saving

Raised when a document is saved (`ifpdf-cos`).

| Code | Raised when | What to do |
|---|---|---|
| `save.repaired` | Error: the input has a defect that the repair rules of reading do not remove, and writing it is refused. The error has the code `pdf.malformed`; its message starts with `save.repaired:`. | Produce the input again from the authoring application. |

## `separate` — Separations

Raised when pages are separated into plate files (`ifpdf-separate`), as the separation devices of the command line do.

| Code | Raised when | What to do |
|---|---|---|
| `separate.error` | Error: separation failed for a reason without a code of its own; the message gives the reason. |  |
| `separate.limit` | Error: separation needs more than a limit of the operation allows: plate samples, interpreter work, or output bytes. | Split the work into parts by pages. |
| `separate.messages` | Warning: the separation keeps a limited number of warnings; this one counts those not shown. | None needed. |
| `separate.page` | Error: a requested page does not exist, the document has no pages, or the page selection is invalid. | Check the page selection. |
| `separate.size` | Error: the raster of a page is empty, or a plate would be larger than allowed. | Exclude the page, or lower the resolution. |
| `separate.ticket` | Error: the separation options are invalid. | Correct the options. |

## `switch` — Command-line switches

Raised by the command line for switches (`-d`, `-s` and others): unknown, ignored, not supported yet, or with a value it does not accept. Check the switch against `ifpdf -h`.

| Code | Raised when | What to do |
|---|---|---|
| `switch.after_stdin` | Error: an argument follows `-` (standard input). | Put `-` last. |
| `switch.alpha` | Warning: `-dTextAlphaBits` and `-dGraphicsAlphaBits` differ; the engine uses one anti-aliasing for text and graphics, from the larger value (4, 2 or 1). The message gives the value used. | Give both switches the same value. |
| `switch.ignored` | Warning: the switch is accepted and not applied; the message names it once. Error with `-difPDFStrict`: the message says why the switch is not applied. | Remove the switch, or accept that it has no effect. |
| `switch.not_ready` | Error: the switch is known but not available yet; the message says what is missing. |  |
| `switch.unknown` | Error: the switch is not known. |  |
| `switch.unsupported` | Error: the switch is refused, or the switch is supported only for inputs of some kind and this input is not one, or the page box chosen with `-dUse*Box` has no area inside MediaBox or is less than one pixel wide or high at `-r`; the message gives the reason. |  |
| `switch.value` | Error: a switch has a missing or invalid value, for example `-o` without a file name, or a `-s` value that starts with `/`. |  |

## `ticket` — Job options

Raised when the options of an ink or output intent job are not valid.

| Code | Raised when | What to do |
|---|---|---|
| `ticket.invalid` | Error: the job options are invalid: an ink name pattern cannot be parsed, or the ICC profile of an output intent has no description and no `info` is given. | Correct the job options. |

## `transfer` — Moving pages

Raised when pages are copied from one document to another (`ifpdf-model`), for example when `pdfwrite` joins inputs or a page is placed as a form: the warnings say which links, destinations, layers or structure did not come along. All are warnings; the copy goes on. In general: check the result where it depends on what was left out.

| Code | Raised when | What to do |
|---|---|---|
| `transfer.annot_ref` | Warning: references to annotations and form fields outside the copy were removed (set to null, taken out of an array, or the action removed); the message counts them. |  |
| `transfer.annotations` | Warning: annotations of a page placed as a form were not carried over; the message counts them by type and gives the reasons. |  |
| `transfer.beads` | Warning: article beads (`/B`) of copied pages were removed; articles are not carried over. |  |
| `transfer.document_ref` | Warning: references to document-level objects (`/DPart`, `/SD`, article threads) were removed. |  |
| `transfer.layer_configs` | Warning: the alternate layer configurations (`/Configs`) of the source are not carried over; the target keeps only its default configuration `/D`. |  |
| `transfer.layer_name` | Warning: layers of the same name in the target and the source have different states and stay separate layers; the message names them. |  |
| `transfer.named_dest` | Warning: named destinations were left as they are; they work in the target only if the `/Dests` or `/Names /Dests` of the source came along. The command line reports this as `pdfwrite.named_dest`. |  |
| `transfer.oc_revived` | Warning: the source has no `/OCProperties`, so its optional content had no effect there; in the target it takes effect, and its layers are added as on. The message lists what hides content now. | Check the visibility of the copied content. |
| `transfer.ocg_unlisted` | Warning: layers (OCG) of the source are missing from its `/OCGs` list, which ISO 32000 requires; their state is taken from `/D`. |  |
| `transfer.page_output_intent` | Warning: the output intents of a page (`/OutputIntents`) are not carried over into the form; the message counts the pages. |  |
| `transfer.page_ref` | Warning: references to pages, page tree nodes or the catalog of the source outside the transfer were replaced by null (for a destination array, the whole value); the message counts them. |  |
| `transfer.structure` | Warning: the source has a structure tree; structure is not carried over, and `/StructParent` and `/StructParents` of the copies were removed. |  |
| `transfer.widget_dropped` | Warning: widgets of form fields were not carried over; form fields are not copied with pages. |  |

## `transform` — Colour, images, text and fonts

Raised when colours are converted (`ifpdf-transform`), images are downsampled or recompressed (`ifpdf-downsample`), text is turned into outlines (`ifpdf-text-paths`) or fonts are embedded (`ifpdf-font`; three warnings of embedding are lines of the `pdfwrite` device). Errors stop the work. In general: convert the colours or the text, or embed the fonts, in the authoring application.

| Code | Raised when | What to do |
|---|---|---|
| `transform.black_threshold` | Error: a threshold for keeping black is not a finite number; the message gives the thresholds. | Give finite thresholds. |
| `transform.claim` | Error: the output intent is to be dropped from a file that claims PDF/X or PDF/A, and `claims_guarded` is not set: without the output intent the claim becomes false; its places list the claims. Warning when `claims_guarded` is set and the conformance guard can drop every claim: the output intent is dropped, and the warning's places list the claims that become false and that the guard must drop. | Write through the conformance guard and set `claims_guarded`, or keep the output intent. |
| `transform.color_key` | Error (reserved, not raised yet): colour conversion meets an inline image with a colour key mask. |  |
| `transform.context` | Error: an object used in several places would need different bytes in each of them after colour conversion or keeping black, for example a content stream drawn under different `/Default*` spaces, or `/DefaultCMYK` other than the destination in a partly converted area; the message lists the places. |  |
| `transform.destination` | Error: the destination profile of colour conversion is not an output CMYK profile (class `prtr`); the message gives its class and colour space. | Use an output CMYK profile. |
| `transform.embed_acroform` | Warning (`pdfwrite` device): an embedded font is also used by the default resources of the form (`/AcroForm /DR`); the message names the font. | The embedded font is a subset of the substitute font with the glyphs the pages use; text typed into the form later may need glyphs it lacks. If the form is to be filled in, embed the fonts in the authoring application. |
| `transform.embed_limit` | Error: embedding fonts goes beyond a limit, for example the bytes of new font programs, or the font library cannot load the font. | Raise the limit in the Rust API. |
| `transform.embed_not_ready` | Error: a font to embed is a CID font; embedding CID fonts is not available yet. |  |
| `transform.embed_notdef` | Warning (`pdfwrite` device): the text uses codes that are drawn as the visible `.notdef` glyph; this comes from the input. The message names the font and gives the codes as a hexadecimal string. | Check the text in the authoring application. |
| `transform.embed_pdf` | Error: the document cannot be read or written while fonts are embedded, for example a font dictionary is missing or is a stream. | Repair the file in the authoring application. |
| `transform.embed_symbolic` | Warning (`pdfwrite` device): a symbolic font was embedded with a Latin substitute chosen by its flags; the message names the font. | Check the look of the text. |
| `transform.embed_unavailable` | Warning when fonts that cannot be embedded are to be kept, error when they are to fail the work: the substitute font of an unembedded font is not available for embedding; the message names the fonts and reasons. |  |
| `transform.group_space` | Error (reserved, not raised yet): a transparency group has a colour space (`/CS`) other than the destination, and no rule for blending spaces is given. |  |
| `transform.image_encode` | Error (reserved, not raised yet): colour conversion meets an image, and no way to write converted images is given. |  |
| `transform.image_inline` | Error: an inline image rewritten by downsampling does not read back as it was written; this is a fault of the engine. | Report it together with the input file. |
| `transform.image_plan` | Error: the plan for images is not valid (a resolution not above zero, a threshold that is not a finite number, a bit depth other than 1, 2, 4 or 8, or an encoding scale outside 1 to 5000; the message names the field), or an image cannot be encoded or written as planned. | Check the values of the image options. |
| `transform.intent_mismatch` | Error: the document has an output intent whose profile differs from the destination profile of colour conversion, and no rule for the output intent is given; the message lists the places. | Say whether to keep or drop the output intent. |
| `transform.limit` | Error: turning text into outlines goes beyond a limit; the message names it. | Raise the limit in the Rust API, or split the work. |
| `transform.matte` | Error (reserved, not raised yet): colour conversion meets a soft-masked image with `/Matte` (preblended colour). |  |
| `transform.not_ready` | Error: colour conversion meets something it does not support yet, for example a soft mask that inherits the colour of its caller, an initial colour under a `/Default*` space, overprint mode 1 with a zero tone in `DeviceN`, a transparency group whose `/CS` is not the destination, `/NeedAppearances` true, `/UseBlackPtComp`, replacing the output intent, or dropping the output intent from a file whose claim the conformance guard cannot drop yet; the message lists them with their places. |  |
| `transform.opm_zero` | Warning (overprint rule `Gs`): objects painted with overprint on, under overprint mode 1, that have a zero tone after conversion were written in `DeviceCMYK`, as Ghostscript does; in `DeviceCMYK` under overprint mode 1 a zero component leaves the colour beneath unchanged. The message counts them. | If the colour beneath must not show through, use the default overprint rule: it does not convert such objects yet and stops with `transform.not_ready`, leaving the document as it was. |
| `transform.output_intent` | Warning: the output intent is kept, and its profile differs from the destination profile of colour conversion; the message lists the places. | None needed if the output intent is meant to stay. |
| `transform.redact_ic` | Warning (colour conversion with annotation_colors on, gray or CMYK target): the interior colour /IC of Redact annotations is left in DeviceRGB, as ISO 32000-2 table 195 requires; places name the entries. | None needed: the entry stays RGB by the standard. |
| `transform.sampled` | Warning (reserved, not raised yet): a colour conversion is sampled on a grid coarser than 8 points per component. |  |
| `transform.text_context` | Error: a content stream with text is used in different contexts that need different replacements. |  |
| `transform.text_font` | Error: the glyph outlines of a font cannot be had: the font program cannot be read, or the glyphs of an unembedded font cannot be mapped (for example unembedded Symbol and ZapfDingbats). |  |
| `transform.text_fonts_remain` | Warning: fonts are still used in the document after the conversion, for example by appearances kept as text; the message counts them. | None needed if these fonts are expected. |
| `transform.text_invisible` | Error: a page has invisible text (rendering mode 3), and the option for invisible text is not set. | Set the option for invisible text (drop it). |
| `transform.text_kept` | Warning: appearances of annotations that are not printed keep their text as text; the message counts them. | None needed. |
| `transform.text_not_ready` | Error: the text uses something the conversion does not support yet, for example a Type 3 font, a stroke painted with a tiling pattern, glyph points under transparency, or an operator in a place not handled yet; the message names it. |  |
| `transform.text_position` | Error: the position of a glyph cannot be determined from the content. |  |
| `transform.text_repair` | Error: reading the page content needed a repair inside a text object; the message gives the repair. | Repair the content in the authoring application. |
| `transform.text_substituted` | Warning: text in an unembedded font was turned into the outlines of its substitute font; the message names the font. | Check the look of the text. |
| `transform.text_unembedded` | Error: a page has text in an unembedded font, and the option for unembedded fonts is not set. | Set the option for unembedded fonts (use the substitute outlines), or embed the font. |

## `version`

| Code | Raised when | What to do |
|---|---|---|
| `version.layers` | Warning: optional content resolved by the default configuration when lowering below PDF 1.5 | Nothing; check the hidden content is not needed |
| `version.lower` | `-dCompatibilityLevel` or `-dPDFX` cannot lower the document: a feature the level cannot carry (JBIG2, JPX, 16-bit images, OpenType fonts, `/UserUnit`, hidden optional content it cannot remove), flattening without a CMYK output profile, or 2.0 with transfer functions | Choose a higher level, or give a CMYK output intent (definition file) or `-sColorConversionStrategy=CMYK` for flattening |
