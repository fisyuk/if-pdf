# Using the engine as a library

The `if-pdf-engine` program is a thin layer over library crates. A Rust program can call
the same crates directly: open a file, read its information, make plates, convert it and
check it, without starting a process.

## Depending on the crates

The crates are not published on crates.io. Depend on them through git, at the public
address, pinned to a release `tag` or to a `rev`:

```toml
[dependencies]
pdfe-model = { git = "https://github.com/fisyuk/if-pdf-engine", rev = "<commit>" }
pdfe-info = { git = "https://github.com/fisyuk/if-pdf-engine", rev = "<commit>" }
```

Every crate comes from the same `tag` or `rev`; crates of two revisions do not mix. The
crates need Rust 1.100 or later (`rust-version` of the workspace) and a C compiler, as the
program does.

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
| Open and save | `pdfe-model` | `Document::open`, `Document::open_with` (with repair), `Document::save` |
| File information | `pdfe-info` | `info` |
| Plates | `pdfe-separate` | `Separate::run`, with `pdfe_host::Resources` and an output sink (`pdfe_host::MemorySink`) |
| Plates | `pdfe-render` | `Options::new`, `geometry` (page geometry by render options), `device_link` |
| Preview | `pdfe-preview` | `preview_max_k`, `device_max_k`, `gray_from_composite` |
| Colour profiles | `pdfe-color` | `Profiles::builtin`, `Profiles::new`, `proof_chains` |
| Conversion | `pdfe-transform` | `run` with a `Plan`: colour, black, inks, transparency flattening, annotations |
| Conversion | `pdfe-downsample` | `run`: image resolution and compression |
| Conversion | `pdfe-text-paths` | `run`: text to outlines |
| Conversion | `pdfe-version` | `lower` with `Limits::for_dpi`: the PDF version lowered to 1.3–1.6 |
| Conversion | `pdfe-pdfx` | `convert`, then `write`: PDF/X-1a, PDF/X-3 and PDF/X-4 |
| Conversion | `pdfe-pdfa` | `convert`, then `write` or `write_with` (the cross-reference layout): PDF/A |
| Conformance checks | `pdfe-conform` | `check` with `pdfe_pdfx::SET` or `pdfe_pdfa::SET`; `Guard::begin` before edits and `Guard::save` after them check the PDF/X and PDF/A claims of a file again when it is written |

The examples below compile with the engine's own tests, so they follow the current API.

### Open, read information, save

```rust,no_run
use pdfe_model::{Bytes, Document, Limits, SaveOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    println!("{} pages", doc.page_count());

    let report = pdfe_info::info(&doc, &pdfe_info::Limits::default())?;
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
use pdfe_host::{MemorySink, Resources};
use pdfe_model::{Bytes, Document, Limits};
use pdfe_separate::{Options, Separate};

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

use pdfe_color::{Profiles, transform_api};
use pdfe_model::{Bytes, Document, Limits, SaveOptions};
use pdfe_transform::{ColorTarget, Plan, Sources};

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
    let report = pdfe_transform::run(&mut doc, &plan, &pdfe_transform::Limits::default())?;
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
use pdfe_conform::{Options, check};
use pdfe_model::{Bytes, Document, Limits};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let report = check(&doc, &pdfe_pdfx::SET, &Options::default())?;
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

## Determinism

The same build, the same input and the same options give the same bytes, as described
in [output files and determinism](output.md#determinism). The number of threads does not
change the output.

## Threads

Functions that take `pdfe_host::Resources` use its `threads` and its memory limit of
page rendering. `Resources::default()` is one thread and 4 GiB;
`Resources::for_machine` takes the number of cores and the physical memory and gives
all cores and ¾ of the memory, as the command line does.
