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
ifpdf-model = { git = "https://github.com/fisyuk/if-pdf", rev = "<commit>" }
ifpdf-info = { git = "https://github.com/fisyuk/if-pdf", rev = "<commit>" }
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
| Open and save | `ifpdf-model` | `Document::open`, `Document::open_with` (with repair), `Document::open_gs_reading` (for drawing and reporting) and its `-dPDFSTOPONERROR` variant `Document::open_gs_reading_stop`, `Document::save`. A null or undefined item of `/Annots`, `/AS`, `/OutputIntents` or `/Contents` is read as Ghostscript reads it or, in `/Contents`, past it (`pdf.beyond_gs`) only in a document opened with `open_gs_reading`; `open` and `open_with` refuse it. Such an item of `/Kids` is skipped by `open` and `open_with` too (`open_gs_reading_stop` keeps its refusals), and `Document::null_kids` names the nodes that hold one; the page tree edits (`Document::insert_pages`, `Document::remove_pages`, `Document::reorder_pages`, `Document::move_page`, `Document::split_repeated_pages`, `Transfer::pages` into such a document) refuse such a tree until `Document::drop_null_kids` drops the items and sets `/Count` to the pages found, and the checks read the pages found and list the tree unchecked (`conform.page_tree`), so their verdict is never a pass. A document opened with `open_gs_reading` is never written: `Document::save` and a transfer from it refuse. It refuses edits too, unless `Document::edits_for_drawing` declares it a drawing copy that is edited in memory only to be drawn. Under that reading a page standing in the page tree more than once is read by the run that `Document::set_run` sets, a page with no `/MediaBox` as Ghostscript reads it takes the current page size along that run, whose start, canvas and device box `Document::set_page_sizes` sets, and `Document::skipped_by_gs` names a page Ghostscript does not draw (`docs/guide/codes.md`, "The kinds of `pdf.gs_repair`"). `Document::skipped_by_gs` names such a page in every reading but `Document::open_gs_reading_stop`, `open` and `open_with` included. |
| File information | `ifpdf-info` | `info` |
| Plates | `ifpdf-separate` | `Separate::run`, with `ifpdf_host::Resources` and an output sink (`ifpdf_host::MemorySink`) |
| Plates | `ifpdf-render` | `Options::new`, `geometry` (page geometry by render options), `device_link` |
| Preview | `ifpdf-preview` | `preview_max_k`, `device_max_k`, `screen_page`, `gray_from_composite` |
| Colour profiles | `ifpdf-color` | `Profiles::builtin`, `Profiles::new`, `proof_chains` |
| Conversion | `ifpdf-transform` | `run` with a `Plan`: colour, black, inks, transparency flattening, annotations |
| Conversion | `ifpdf-downsample` | `run`: image resolution and compression |
| Conversion | `ifpdf-text-paths` | `run`: text to outlines |
| Conversion | `ifpdf-version` | `lower` with `Limits::for_dpi`: the PDF version lowered to 1.3–1.6 |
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

### Plates

```rust,no_run
use ifpdf_host::{MemorySink, Resources};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_separate::{Options, Separate};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let options = Options {
        dpi: 150,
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

## Errors

Every error carries a code of the [diagnostic codes](codes.md) page: `code()` on errors
of opening and saving, a `code` field on the errors of the other crates. The same code
is what the command line prints.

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
