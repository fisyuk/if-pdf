# Using the engine as a library

The `ifpdf` program is a thin layer over library crates. A Rust program can call
the same crates directly: open a file, read its information, make plates, convert it and
check it, without starting a process.

## Depending on the crates

The crates are published on crates.io, all at one version; each depends on the others at
exactly its own version, so name the same version for every crate you use:

```toml
[dependencies]
ifpdf-model = "<version>"
ifpdf-info = "<version>"
```

For a commit between releases, depend on them through git, at the public address, pinned
to a release `tag` or to a `rev`:

```toml
[dependencies]
ifpdf-model = { git = "https://github.com/fisyuk/if-pdf-engine", rev = "<commit>" }
ifpdf-info = { git = "https://github.com/fisyuk/if-pdf-engine", rev = "<commit>" }
```

Every crate then comes from the same `tag` or `rev`; crates of two revisions do not mix. The
crates need Rust 1.100 or later (`rust-version` of the workspace) and a C compiler, as the
program does. FreeType, LittleCMS, libjpeg-turbo and OpenJPEG are built in through FFI
behind the crates' own types; public APIs carry no types of foreign libraries except
those of `serde`, `serde_json` and `schemars`.

Cargo reads profiles only from the root manifest of the workspace it builds and ignores
those of dependencies ([Cargo book, Profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)).
The engine builds the font subsetter `subsetter` with overflow checks in release, so that
an overflow there is a panic the engine turns into an error, not wrong output. Copy the
table into the root `Cargo.toml` of your program to keep that:

```toml
[profile.release.package.subsetter]
overflow-checks = true
debug-assertions = true
```

## Entry functions

These are the functions the command line calls, by task. Each one has limits, options
and a report of its own; the rustdoc of the crate gives them.

| Task | Crate | Entry function |
|---|---|---|
| Open and save | `ifpdf-model` | `Document::open`, `Document::open_with` (with repair), `Document::open_gs_reading` (for drawing and reporting) and its `-dPDFSTOPONERROR` variant `Document::open_gs_reading_stop`, `Document::save`. A null or undefined item of `/Annots`, `/AS`, `/OutputIntents` or `/Contents` is read as Ghostscript reads it or, in `/Contents`, past it (`pdf.beyond_gs`) only in a document opened with `open_gs_reading`; `open` and `open_with` refuse it. Such an item of `/Kids` is skipped by `open` and `open_with` too (`open_gs_reading_stop` keeps its refusals), and `Document::null_kids` names the nodes that hold one; the page tree edits (`Document::insert_with`, `Document::remove_pages`, `Document::split_repeated_pages`, `Transfer::pages` into such a document) refuse such a tree until `Document::drop_null_kids` drops the items and sets `/Count` to the pages found, and the checks read the pages found and list the tree unchecked (`conform.page_tree`), so their verdict is never a pass. A document opened with `open_gs_reading` is never written: `Document::save` and a transfer from it refuse. It refuses edits too, unless `Document::edits_for_drawing` declares it a drawing copy that is edited in memory only to be drawn. Under that reading a page standing in the page tree more than once is read by the run that `Document::set_run` sets, a page with no `/MediaBox` as Ghostscript reads it takes the current page size along that run, whose start, canvas and device box `Document::set_page_sizes` sets, and `Document::skipped_by_gs` names a page Ghostscript does not draw (`docs/guide/codes.md`, "The kinds of `pdf.gs_repair`"). `Document::skipped_by_gs` names such a page in every reading but `Document::open_gs_reading_stop`, `open` and `open_with` included. |
| File information | `ifpdf-info` | `info`, `info_cancellable` (with the cancel flag `ifpdf_host::Cancel`) |
| Text of a page | `ifpdf-text` | `page_text`: fonts, effective sizes in points, glyph boxes, letter heights, Unicode; nothing is drawn |
| Painted geometry of a page | `ifpdf-geometry` | `PageGeometry::new` walks a page once, then `PageGeometry::ink`: the paths painted in one ink, as areas and lines in points; `PageGeometry::edges`: the edges of what is painted in a circle, a rectangle or the whole page, bounded by a work budget; nothing is drawn |
| Page-piece data | `ifpdf-geometry` | `piece_info`: the raw tree of a page's `/PieceInfo`, streams decoded, forms also as their paths |
| Plates | `ifpdf-separate` | `Separate::run`, with `ifpdf_host::Resources` (threads, memory, the cancel flag `ifpdf_host::Cancel`) and an output sink (`ifpdf_host::MemorySink`) |
| Plates | `ifpdf-render` | `Options::new`, `geometry` (page geometry by render options), `device_link` |
| Preview | `ifpdf-preview` | `preview_max_k`, `device_max_k`, `screen_page`, `gray_from_composite` |
| Preview plates | `ifpdf-preview` | `preview_plates_max_k` and `SrgbLink`: the plates `preview_max_k` averages onto its output grid, before the composite, and one sRGB link built once for many composites; at the same k, `compose` of all the plates at k = 1 is `Preview::cmyk`, and `SrgbLink::convert` of it is `Preview::rgb` without a transparent background |
| Print-proof image | `ifpdf-preview` | `proof_image_max_k`: the RGB, RGBA or gray image of `preview_max_k` (`Preview::rgb`, `Preview::image`, `gray_from_composite`), filled row by row without a whole composite; the command line's proof devices of other formats than PNG and `preview_file`'s JPEG use it |
| Page image by rows | `ifpdf-preview` | `proof_rows_max_k` and `device_rows_max_k`: the image of `proof_image_max_k` and `device_max_k`, the same k, warnings and skips, its rows handed to an `ImageRows` consumer as each finishes, so the image is never held whole; each attempt at a k starts with `ImageRows::begin`, and the rows of an earlier attempt are void |
| PNG by rows | `ifpdf-preview` | `PngRows`: an `ImageRows` consumer that writes a PNG file row by row, `PngRows::finish` gives the file; every 8-bit PNG of the crate (`Preview::png`, `Image::png`, `preview_file`) and of the command line's PNG devices comes from it |
| Repeated renders | `ifpdf-render` | `KeptDocument::new`, then `Options::kept` |
| Colour profiles | `ifpdf-color` | `Profiles::builtin`, `Profiles::new`, `proof_chains` |
| Conversion | `ifpdf-transform` | `run` with a `Plan`: colour, black, inks, transparency flattening, annotations |
| Conversion | `ifpdf-downsample` | `run`: image resolution and compression |
| Conversion | `ifpdf-text-paths` | `run`: text to outlines |
| Conversion | `ifpdf-version` | `lower` with `Limits::for_ppi`: the PDF version lowered to 1.3–1.6 |
| Conversion | `ifpdf-pdfx` | `convert`, then `write`: PDF/X-1a, PDF/X-3 and PDF/X-4 |
| Conversion | `ifpdf-pdfa` | `convert`, then `write` or `write_with` (the cross-reference layout): PDF/A |
| Conformance checks | `ifpdf-conform` | `check` with `ifpdf_pdfx::SET` or `ifpdf_pdfa::SET`; `Guard::begin` before edits and `Guard::save` after them check the PDF/X and PDF/A claims of a file again when it is written |

The examples below compile with the engine's own tests, so they follow the current API.

### Open, read information, save

```rust,no_run
use ifpdf_model::{Bytes, Document, Limits, SaveOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    println!("{} pages", doc.page_count());

    let report = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())?;
    println!("{}", serde_json::to_string_pretty(&report.data)?);
    for note in &report.notes {
        eprintln!("Warning: {}: {}", note.code, note.text);
    }

    let saved = doc.save(&SaveOptions::default())?;
    std::fs::write("output.pdf", &*saved.bytes)?;
    Ok(())
}
```

`Bytes::from(Vec<u8>)` takes the whole file into the heap. A host that maps the file into
memory itself passes the mapping to `Bytes::from_owner` (an
`Arc<dyn AsRef<[u8]> + Send + Sync>`): the engine reads the owner's memory without a copy. The
owner must give the same bytes for as long as any `Bytes` made from it lives; a mapped file
truncated or changed meanwhile is the host's risk.

### The text of a page

`ifpdf_text::page_text` lists the text shows of a page in drawing order without drawing
them: form XObjects, tiling pattern cells (once each) and printed annotations included.
A run is one show operator, so a word kerned by several of them is several runs. Sizes and
heights are points on the page, every matrix and `/UserUnit` applied; origins and boxes are
in the default user space, the space of `/MediaBox`, and `ifpdf_render::geometry` gives the
matrix to the pixels of a render. Unicode is what the file states, and absent where it states
nothing. A font that cannot be read spoils its own runs and gives a `text.font` warning.

```rust,no_run
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_text::{Options, page_text};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let page = doc.page(1).ok_or("no page 1")??;

    let list = page_text(&doc, &page, &Options::default())?;
    for run in &list.runs {
        let font = &list.fonts[run.font];
        println!("{}, {:.1} pt: {}", font.plain_name, run.size.height, run.text);
    }
    for warning in &list.warnings {
        eprintln!("Warning: {}: {}", warning.code, warning.text);
    }
    Ok(())
}
```

`Run::place` names a run whatever the options: ask again after a change of layers and the
same show has the same place (the text of a pattern cell may move).

### Painted geometry

`ifpdf_geometry::PageGeometry::new` walks a page once, as a print paints it, and keeps every
painted object with its inks, its optional content groups and its clip; optional content that is
off is walked too, and `Object::visible` tells it. `PageGeometry::ink` then gives the paths painted
in one ink: fill areas under their fill rules and within their clips, strokes as their paths (not
their width), curves flattened to a tolerance in points, in the default user space; text, images
and shadings in the ink are named apart. `PageGeometry::edges` gives the edges of what is painted
in a region (a circle, a rectangle or the whole page), streamed object by object to a callback:
fill boundaries, stroke outlines with their width, joins, caps and dashes (or the stroked paths,
`StrokeAs::Path`), glyph outlines, and the clipped bounds of images, shadings and forms; each edge
cut to the region, Béziers where nothing cut it. A query stops at its work budget
(`Query::budget`, `DEFAULT_BUDGET` by default) with `Answer::GaveUp`, so a pointer move gets an
answer or a give-up within a frame. `ifpdf_geometry::piece_info` gives the raw tree of a
page's `/PieceInfo` as stored, with the decoded data of its streams and the paths of its forms;
the engine reads no application's private data, so the keys are passed through as they are.

```rust,no_run
use ifpdf_geometry::{
    Answer, Flow, Hit, Options, PageGeometry, Query, Region, TreeOptions, piece_info,
};
use ifpdf_host::Cancel;
use ifpdf_model::{Bytes, Document, Limits};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let page = doc.page(1).ok_or("no page 1")??;

    let geometry = PageGeometry::new(&doc, &page, &Options::default())?;
    let found = geometry.ink(b"X", 0.05, &Cancel::new())?;
    for path in &found.paths {
        for shape in &path.area {
            println!("object {}: a ring of {} points", path.object, shape.outer.points.len());
        }
    }
    // The edges within 3 mm of a point.
    let mut query = Query::default();
    query.region = Region::Circle { center: [100.0, 200.0], radius: 8.5 };
    let answer = geometry.edges(&query, &mut |hit: Hit<'_>| {
        println!("object {} {:?}: {} edges", hit.object.index, hit.part, hit.edges.len());
        Flow::Continue
    })?;
    if let Answer::GaveUp { .. } = answer {
        println!("gave up after {} work", answer.work());
    }
    let pieces = piece_info(&doc, &page, &TreeOptions::default())?;
    println!("/PieceInfo present: {}", pieces.tree.is_some());
    Ok(())
}
```

### Mixing hints, raw trees, screening

Each ink of the `info` report carries its mixing hints (`InkData::mixing`): the
`/MixingHints` of the output intents and of the DeviceN and NChannel spaces the pages install.
`ifpdf_info::info_request` takes a `Request` with two hooks and two switches. The hooks are
`equivalent` (`ifpdf_inks::equivalent`, the CMYK equivalents of ink definitions) and `sample`
(`ifpdf_inks::sample`, the 256 samples of each `/DotGain` function; without it they are
`null`). `trees` adds `Data::trees`: the raw catalog, its decoded XMP packet, the output
intent dictionaries and each page's `/PieceInfo`, as stored, for the host to interpret.
`screening` adds `Data::screening`: the halftones in effect at the painting operators, with the
inks painted under each per page. `Screening::Pages` costs about what the plain report costs:
ask it first. `Screening::Boxes` also gives the box of each painted object, and skips no
repeated form, glyph or pattern cell, so a page's work grows up to a render's: a page over the
page limits is an entry with `error`, and the work counts toward the call ceiling, so later pages
may land in `unread`. With the default `Request` the report is the one `info_cancellable` gives.

### Plates

```rust,no_run
use ifpdf_host::{MemorySink, Resources};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_separate::{Options, Separate};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let options = Options {
        ppi: 150,
        ..Options::default()
    };
    let sink = MemorySink::new();
    let done = Separate::default().run(&doc, &options, &sink, Resources::default())?;
    for page in &done.data.pages {
        for plate in &page.plates {
            let file = sink.take(&plate.file).ok_or("plate not written")?;
            std::fs::write(&plate.file, file)?;
        }
    }
    for (code, text) in &done.warnings {
        eprintln!("Warning: {code}: {text}");
    }
    Ok(())
}
```

### Conversion to CMYK

```rust,no_run
use std::sync::Arc;

use ifpdf_color::{Profiles, transform_api};
use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
use ifpdf_transform::{ColorTarget, Plan, Sources};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let builtin = Profiles::builtin();
    let sources = Sources::new(
        Arc::from(transform_api::gray(&builtin)),
        Arc::from(transform_api::rgb(&builtin)),
        Arc::from(transform_api::cmyk(&builtin)),
    );
    let destination: Arc<[u8]> = Arc::from(std::fs::read("press.icc")?);
    let mut plan = Plan::default();
    plan.colors = Some(ColorTarget::new(destination, sources));
    let report = ifpdf_transform::run(&mut doc, &plan, &ifpdf_transform::Limits::default())?;
    for warning in &report.warnings {
        eprintln!("Warning: {}: {}", warning.code, warning.message);
    }
    let saved = doc.save(&SaveOptions::default())?;
    std::fs::write("output.pdf", &*saved.bytes)?;
    Ok(())
}
```

### Conformance check

```rust,no_run
use ifpdf_conform::{Options, check};
use ifpdf_model::{Bytes, Document, Limits};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let report = check(&doc, &ifpdf_pdfx::SET, &Options::default())?;
    println!("{:?}", report.verdict);
    for finding in &report.findings {
        println!("{} ({}): {}", finding.rule, finding.clause, finding.text);
    }
    Ok(())
}
```

## Windows of a page

A window renders one rectangle of a page instead of the whole page: a tile of a viewer,
or a strip of a large sheet. `ifpdf_render::Options::window` and
`ifpdf_separate::Options::window` take an `ifpdf_render::Window` (re-exported by
`ifpdf_separate`), with its first column `x`, its first row `y`, its `width` and its
`height`; the previews of `ifpdf-preview` take it in `PreviewOptions::render.window`.
`None`, the default, renders the whole page.

The grid rule: the window is a part of the raster the same options give for the whole
page. Window pixel (i, j) is page raster pixel (x + i, y + j), rows counted from the top
as in the output files, and every sample of every plane equals the sample of the
whole-page render at that pixel. Windows that partition the page raster give that
raster, with no seam and no overlap. The window never moves the page or changes a
rounding; it only limits what is painted and the size of the buffers.

The paper rule: a window may reach past the page raster, on any side. Its pixels there
are unpainted, as paper: plates 0, on RGB and gray outputs the value an unpainted pixel
has in a whole-page render, alpha 0. The plate list, the ink names, their CMYK
equivalents and the warnings are those of the whole page; `Spent` and the band counters
are the window's. A limit that counts painted work (such as `pixels` or `work`) may let a
window pass where the whole page is refused.

Anti-aliasing: the preview with k > 1 renders at k times the resolution and averages
k × k blocks. A window is given on the output grid, and the preview renders the
matching window of the k-times raster with the shift the whole page has, so tiles of the
same k butt as the whole preview does. The fallback from k = 4 to 2 and 1 under the
memory limit is made per call, so a tile can come back with another k than its
neighbour (`Preview::k`, `DevicePage::k`). A viewer that needs one k for all its tiles
passes the k of its first tile as `max_k` of the others.

A viewer that hides inks calls `preview_plates_max_k` per region, then `compose` of the
plates it shows at k = 1, then `SrgbLink::convert` with one link built once; on an ink
change it composes again without a new render. With every plate shown, the bytes are
those of `preview_max_k` at the same k. The plates function reserves its whole result
before the render, so its render may take more passes and, near a limit summed over
passes, fall back one k earlier: `PreviewPlates::k` gives the k taken. An ink's display
colour given in Lab D50 goes to the same sRGB by `SrgbLink::from_lab`, and `SrgbLink::to_lab`
gives the Lab of a swatch.

Refusals: `render.options` refuses a window with a side of 0 or above
`ifpdf_raster::MAX_SIDE`, or an origin beyond that size in either direction; a window
together with `page_space`, `Media::Fixed`, `Media::Fit`, `smooth_mask` or `screen`; and
`screen_page` with a window. `separate.ticket` refuses a window with `downscale` above 1
and with a 1-bit output (screened plates and the error-diffused composite), whose pixels
depend on pixels outside the window.

A translated page: `ifpdf_render::Options::translate` and
`ifpdf_separate::Options::translate` (the previews take it in
`PreviewOptions::render.translate`) move the page on the medium by `[tx, ty]` pt, on the
page after `/Rotate`, x to the right and y up, by any fraction of a pixel. The raster keeps
the size of `media`, and the medium does not move: `Geometry::media`, the target media of
`/FixedPrint`, is that of the render without it. Two clips act together. The moved page
box clips outward: every pixel a moved side ends inside is painted, nothing past the box
is. On `Media::Page` and `Media::Paper` the raster's own clip of the unmoved page stays as
well, so `[0, 0]` renders as `None`; on `Media::Fixed` only the canvas bounds the page.
A translated page is not a window and not a crop of any render: moved by a fraction of a
pixel, its pixels are drawn anew. `render.options` refuses a number that is not finite or
above `ifpdf_raster::MAX_SIDE` pixels at the resolution, and `translate` together with
`page_space`, `Media::Fit` or a window.

Planning tiles: `ifpdf_render::geometry(page, &options).value` gives the `width` and
`height` of the page raster for those options without rendering the page. Cut that
rectangle into tiles of the size the viewer draws; the last column and row of tiles may
be narrower, or keep the full tile size and reach past the page into paper. Keep every
other option the same for all tiles of a page. Each tile costs buffers of its own size,
but the content of the page is still read in full for every tile: fonts, image decoding
and the list of fills, at the resolution of the tile. The command line makes no window:
`-c "<</PageOffset [x y]>> setpagedevice" -f` gives a translated page on its canvas, as
Ghostscript does ([Ghostscript compatibility](compatibility.md#matches)).

## Errors

Every error carries a code of the [diagnostic codes](codes.md) page: `code()` on errors
of opening and saving, a `code` field on the errors of the other crates. The same code
is what the command line prints.

## Objects left out

A page drawn with broken data leaves out only what is broken: the object is not drawn, or is
drawn without the part the engine cannot use (a soft mask, a glyph, an image's own mask), and a
warning says so. `Rendered::omitted` lists each such object as a record: what the file asks to
paint, the reason id, the clause of ISO 32000-2 where the note names one, the code and text of the
warning born with it, its bounds in the page's default user space (may be larger than the
object), its object and its content stream with the operator's offset, and whether it is left out
wholly. A page with no record holds an empty set and no heap. Up to `Omissions::MAX` (1024)
records are kept in birth order, then counted by reason. The set is the same along the
resolution, the preview's k, the window, threads, bands, passes and the kept store, with the four
exceptions of [objects left out](omitted.md#the-contract); every other option may change it. The
preview carries the set of the attempt whose raster it returns, and the command line prints a
`render.omitted` line per page with records and writes the records with `-sifPDFOmitted=<file>`
([objects left out](omitted.md)).

## Limits

Each entry function takes limits; `Default` gives the limits the command line uses, with
the exceptions the [limits page](limits.md) names. That page lists every limit, its
default and what it counts.

A document opened through the API reads no external stream file (a stream with `/F`,
ISO 32000-2, 7.3.8.2) until `Document::set_external_files` names the folder of the input
with `ExternalFiles::InFolder`; then only files inside that folder are read. A server that
takes untrusted files leaves it `ExternalFiles::Off`, the default. `ExternalFiles::Permitted`
also reads at the paths it permits and `ExternalFiles::Anywhere` any local file, as the
command-line keys `--permit-file-read`, `--permit-file-all` and `-dNOSAFER`; neither is for
untrusted input.

## Determinism

The same build, the same input and the same options give the same bytes, as described
in [output files and determinism](output.md#determinism). The number of threads does not
change the output.

## Threads

Functions that take `ifpdf_host::Resources` use its `threads` and its memory limit of
page rendering. `Resources::default()` is one thread and 4 GiB;
`Resources::for_machine` takes the number of cores and the physical memory and gives
all cores and ¾ of the memory, as the command line does with `ifpdf_host::physical_memory()`:
¾ of physical memory, or of the cgroup memory limit on Linux when it is lower.
A render's `threads` also decode a baseline JPEG with restart markers in bands, with the same
bytes as one thread.

The engine keeps no thread pool: a call spawns its worker threads and joins them before it
returns. A new thread starts at the system's default class, whatever its creator's class; on
macOS that is `QOS_CLASS_DEFAULT` (Apple's SDK header `sys/qos.h`). A worker takes the class of
the thread that made the call only when that class is below the default: on macOS
`QOS_CLASS_UTILITY` or `QOS_CLASS_BACKGROUND` (`qos_class_self()` of the caller, set on the
worker with `pthread_set_qos_class_self_np`, relative priority 0). A caller at the default class
or above it (`QOS_CLASS_USER_INITIATED`, `QOS_CLASS_USER_INTERACTIVE`) leaves its workers at
`QOS_CLASS_DEFAULT`, so an engine worker never runs above the default; the command line, whose
main thread in a terminal is `QOS_CLASS_USER_INTERACTIVE`, sees no change. On other platforms
the workers start as the system makes them. The output does not depend on the class, only the
scheduling does. A viewer keeps its interface responsive by calling the engine from a thread of
a lower class (`QOS_CLASS_UTILITY`, or `QOS_CLASS_BACKGROUND` for work the user does not wait
for) and by capping `threads`. `ifpdf_host::ThreadClass` is the helper the engine uses
(`current()` on the calling thread, `apply()` in a worker); a host that spawns its own threads
may use it in the same way.

## Layers of a viewer

A layer panel reads `ifpdf_info::Data`: `layers` gives each layer its `id` (`[num, gen]` of
the group), its states, `locked` (in `/Locked` of `/D`) and `counts` (false when its intent
makes the engine ignore its state when drawing). `layer_config` gives `/D`'s name, its
`order` and its radio groups `rb_groups`, or the refusal of `/OCProperties`. `order` is the
`/Order` tree listed flat: an entry's children are the entries that follow it with level + 1,
up to the next entry whose level is at most its own; an entry is a layer index or a label.

Each layer also carries `processing_step`: the group and the type of its `/GTS_Metadata`
(ISO 19593-1 processing steps, such as cutting or varnish) as the file writes them, in
`{"group": ..., "type": ...}` (`type` is `kind` in Rust; `ifpdf_info::ProcessingStepData`),
or `null`. The names are not checked against the lists of the standard; `type` is `null` when
the file gives none or it is not a name. A layer without `/GTS_Metadata` is `null` with no
note. An entry that is broken (not a dictionary, no group, a group that is not a name) is
`null` with a note (`info.value`, or the code of a read error); a type that is not a name
keeps the group and adds the note. Only layers listed in `/OCProperties` `/OCGs` are
reported.

`ifpdf_render::Options::layers` chooses what a render draws by: `LayerChoice::Document` (the
file's reading, the default), `LayerChoice::Absent` (no optional content; it also draws a
document whose `/OCProperties` is refused), or `LayerChoice::States` (a state per layer
`id`, the others as in the file). The page census follows the choice, so the inks of the
page are those of the drawing. `ifpdf_text::Options::layers` takes the same choice for the text
list. The engine applies neither radio groups nor locks: the panel keeps those rules and passes
the states it wants drawn.

### Inks of each layer

`ifpdf_info::info_request` with `Request::layer_inks` set to `true` fills `Data::layer_inks`
(`null` otherwise, and always `null` from `info`, `info_with` and `info_cancellable` and in the
output of `ifpdf info`). It is a list of `LayerInks { layers, inks }`: `layers` holds the indexes
into `Data::layers`, ascending, of the layers a painting is under; `inks` lists the inks painted
under exactly that set, by name, each with its `pages` as ranges. The entries are ordered by
`layers` (`[]` first), the inks by the bytes of their name. The empty set `[]` holds what is
painted outside every layer. A viewer needs it: the ink of a processing step is one that
content outside the step's layers does not use (ISO 19593-1 §6.3.3). Ink names are those of the
other fields of `Data`, and the painted spaces and inks are counted as `Screening` counts them.

The layers of a painting are all those in effect at it: every enclosing `BDC /OC` mark, also one
a form leaves open for its caller, the `/OC` of the form being run, the `/OC` of an image XObject
it paints, and, for an annotation, the `/OC` of the annotation and of its appearance stream. An
`/OC` that is a membership dictionary names the layers of its `/OCGs`, whatever its `/P`
policy; `/VE` is not read. A group that is not listed in `/OCProperties` `/OCGs` is not a layer
and adds nothing to a painting's set: a painting under no other layer is in `[]`. A tiling
pattern cell, a Type 3 glyph and a soft mask group add no layers of their own: they take those in
effect at the painting operator. Paintings inside a
soft mask group are not counted, and neither are those of a Type 3 glyph in an invisible text
rendering mode.

Every painting counts whatever its print state: content that optional content hides, and a form
XObject, an image XObject or an annotation appearance whose own `/OC` hides it. A page where
optional content hides something is therefore run a second time with every optional content
shown, and only its layer facts are kept: the rest of that run, notes included, is dropped. A
page where nothing is hidden is run once. An annotation that its `/F` flags or the engine's
reading leave out of print is run by neither: its flags are not a layer state. If the second run
fails on the page (a limit, for example), the page keeps no layer inks and gets one note with the
code of the error: `layer inks of the page not recorded: the run with every optional content
shown failed: <error>`; the page itself does not fail.

With `layer_inks` on, no field of `Data` other than `layer_inks` changes, with these exceptions.
The second run and the runs of forms, glyphs and pattern cells again under another set of
layers are work, and the work counts toward the call ceiling: near it, later pages may land in
`unread` and profiles of drawing may stay unread, each with its `info.limit` note, where the
call without the switch reads them. A page whose runs again, under other sets of layers, go
past the memory or operator limits of a run fails with the run's limit error, as
`Screening::Boxes` can already make it. The second run reads objects the first never reads, so
`Document::repair_warnings()` after the call may list repair warnings of hidden objects; `Data`
does not carry that log.

The call holds at most `ifpdf_info::LAYER_ITEMS` (1 048 576) items for `layer_inks`: a set costs
1 plus its length, a pair of set and ink 1, a page range 1. What needs a further item is not
recorded, with one `info.limit` note: `layer inks: more than 1048576 items (sets, inks, page
ranges) in the call; what needs further ones is not recorded`. A painting is recorded whole or
not at all, and a page that fails gives its items back.

## Image sample values

An image with `/Interpolate true` is filtered, so its edges carry tints that no sample
holds. A viewer whose tools read plate values sets `Options::image_filter` to
`ifpdf_render::ImageFilter::Off` (for the previews, `PreviewOptions::render.image_filter`):
each painted pixel of an image or a stencil mask then takes one sample. A preview with
k > 1 still averages k × k pixels, so sample values come from `max_k` 1.

## Repeated renders

A viewer renders one page again at every zoom. `ifpdf_render::KeptDocument` keeps what a
render decodes once and can serve again at any resolution: the ICC links of the colour
conversion and the decoded image rows. A render whose `Options::kept` names the store
skips building a link or decoding an image that the store holds; the previews of
`ifpdf-preview` take it from `PreviewOptions::render`, and keep their own output link there.

The store also keeps a page record per page and options, `Options::window` aside: what the
render derived from the page's content before rasterising it (the fill list of the page).
Every window of one resolution shares it, so a tile of a zoom level already drawn replays
only the rasterisation. A window samples an image only over its own area, so on a page whose
images a window cuts, its record serves only that window again; a record that cut no image
serves every window holding the visible parts of the page's images, and a page without images
keeps one record per level. A window under half of the page's rows also cuts the text of
`Tr` 0 and 4 whose em is 32 device rows or more, as it cuts paths, and builds only the pieces of a
stroke that meet it: a record that left such text or a piece of a stroke out serves that window
again and no other. Records of several resolutions live at once (a viewer's current
level and its neighbours), the least recently used leaving first with the other entries.

Beside the records the store keeps one prepared page per page and resolution: the calls of the
first window render's walk through the content, the clip areas it built and the answers of its
draws by a shading and of its passes over images. A later window that no record serves replays it
instead of walking the content; a clip it needs is taken from there (`KeptStats::clip_areas`), a
draw by a shading of types 2 to 7 that misses the window is answered without evaluating the shading
(`KeptStats::shadings`), and an image that misses the window, or its `/SMask`, without decoding its
stream or reading its rows (`KeptStats::images`).
`KeptStats::prepared_held` is its part of the bytes held.

Such an answer is kept for an image whose sides lie along the page's, in a Device or ICCBased colour
space or an Indexed one over them, drawn onto CMYK plates (outside a group whose own colour space is
not a Device one) or into a soft mask. A DCT or JPX image is still decoded where the store does not
hold it. These keep none and are read for every window, also one they miss:

- an image turned by another angle than a quarter, or skewed;
- an image in a tiling cell or a Type 3 glyph;
- an image with a colour key in effect, or smoothed by the `/Interpolate` filter;
- a stencil mask and a `/Mask` stream (the image under the mask keeps its own answer);
- an image whose clip is empty;
- an image whose data lie in an external file, which may change;
- a JPX image whose own `colr` 17 (gray) is its space, and a 16-bit gray image of more than 4,096
  distinct values.

Pass one store to every render of a document: a new store per call serves nothing. A store
smaller than the page's decoded images serves none of them when they are read in content
order, since each one is evicted before its next use.

Such a store still keeps, beside each large Flate image (at least 2 MiB decoded, its data one
`/FlateDecode` filter, with no predictor or one whose row is the image row), the restart points
of its compressed data: a few MB per page, put after the image's own record and evicted like any
entry. While the images are drawn again, a window inflates only the rows it samples, from the
latest point before them, instead of the whole stream: panning and zooming a page whose images
outgrow the store no longer decodes them whole on every call. A gray or Indexed image drawn onto
the plates, whose window notes follow every sample, inflates whole for a window that meets it; for
one that misses it, it inflates nothing where the prepared page keeps its answer (above). The first
render of the page builds the points as it decodes, at no visible cost.

- The output equals that of a render without the store, byte for byte: the same plates,
  warnings, counters and refusals. Only the actual work that the `*_measured` functions
  report as their second value is lower.
- One store per document. `KeptDocument::new` takes an `Arc<Document>` and pins it: while
  the store lives the document cannot be edited or dropped. A render of another document
  ignores the store.
- Links are kept per colour configuration. `Profiles` compares by pointer: reuse one
  `Profiles` value across the renders of a store; a new value builds its links again.
- A page record serves only a render that takes the fill list in one pass: `threads` above 1
  or `band_rows` set, and a page taller than one band, or a window that leaves out page rows
  (or columns of a composed page). Its own planes' memory, with the record's largest need of
  the content's run, must also be within `limits.memory`.
  A whole page painted in one band (one thread, a thumbnail no taller than a band) and a
  render in several passes (`render_rows`) render fresh, with links and images still served.
- The store holds at most the limit given to `KeptDocument::new`, in bytes; the least
  recently used entries leave first, and `0` keeps nothing. Its bytes are outside the
  render's own `memory` limit. An image being decoded for the store counts against the limit
  as it grows, in chunks charged before they are allocated; one that does not fit beside the
  other images in progress is not kept and is drawn as without the store.
  `KeptDocument::stats` reports the bytes held, the entries, hits, misses and evictions, the
  page records held (`pages`) and the renders served from them (`page_hits`), and the image
  draws served from restart points (`resumed`; their lookups count as neither hits nor misses);
  `KeptDocument::clear` drops the entries. An image with its data in an external file (`/F`)
  is not kept: it is decoded on every render.
- A clone shares the store. Renders of one store may run at once on several threads.

```rust,no_run
use std::sync::Arc;

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{KeptDocument, Options, Window, render};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Arc::new(Document::open(Bytes::from(bytes), &Limits::default())?);
    // One store for the document, at most 512 MiB.
    let kept = KeptDocument::new(doc.clone(), 512 << 20);
    // A worker thread renders the page at screen resolution.
    let worker = {
        let (doc, kept) = (doc.clone(), kept.clone());
        std::thread::spawn(move || {
            let page = doc.page(1).ok_or("no page 1")?.map_err(|e| e.to_string())?;
            let mut options = Options::new(72);
            options.kept = Some(kept);
            render(&doc, &page, &options)
                .map(|rendered| rendered.plates.width)
                .map_err(|e| e.to_string())
        })
    };
    let width = worker.join().map_err(|_| "worker panicked")??;
    // A zoom: the same page at 150 ppi takes the links and images the worker left.
    let page = doc.page(1).ok_or("no page 1")??;
    let mut options = Options::new(150);
    options.kept = Some(kept.clone());
    let zoomed = render(&doc, &page, &options)?;
    // Two tiles of that level: the first puts the page record, the second replays it.
    options.threads = 4;
    for x in [0, 512] {
        options.window = Some(Window {
            x,
            y: 0,
            width: 512,
            height: 512,
        });
        render(&doc, &page, &options)?;
    }
    println!("{width} and {} pixels wide, {:?}", zoomed.plates.width, kept.stats());
    Ok(())
}
```

## Cancelling a run

`Resources::cancel` is the cancel flag of a run, an `ifpdf_host::Cancel`. The caller keeps
a clone of it, and `Cancel::cancel` from any other thread stops the run: `Separate::run`,
the previews of `ifpdf-preview` and the render of `ifpdf-render` (its `Options::cancel`)
poll the flag, and the call returns the error `render.cancelled` within a fraction of a
second. A call returns that code whenever the flag is set when it returns, even if its
work was done. A deadline is the caller's own timer setting the flag: the engine reads no
clock. The file information `ifpdf_info::info_cancellable` polls the same flag between
pages, inside each page's census and between profile reads, and returns `info.cancelled`.
`ifpdf_text::page_text` polls it while the page runs and returns `text.cancelled`.

Once the flag is seen, nothing more is committed to the sink: the files of the page in
progress are dropped, and the pages committed before stay in the sink, as after any other
error. The decode of one image by its codec (DCT, JPX, JBIG2, CCITT) is not interrupted;
the run stops after it.

```rust,no_run
use std::time::Duration;

use ifpdf_host::{Cancel, MemorySink, Resources};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_separate::{Options, Separate};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let cancel = Cancel::new();
    let resources = Resources {
        cancel: cancel.clone(),
        ..Resources::default()
    };
    // Another thread: a "Stop" button, or the caller's own deadline.
    let stop = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(10));
        stop.cancel();
    });
    let sink = MemorySink::new();
    match Separate::default().run(&doc, &Options::default(), &sink, resources) {
        Ok(done) => println!("{} pages", done.data.pages.len()),
        Err(error) if error.code == "render.cancelled" => println!("cancelled"),
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
```
