//! A stand comparing the own render with Ghostscript (brief S1-14, R13): `gsref` with the side
//! `pdfe`.
//!
//! `cargo run --release -p ifpdf-render --example render_stand -- run --list <L> --device
//! tiffsep|psdcmyk16 --dpi 72,300 --side pdfe [--jobs N]` — the other arguments as in `gsref run`.
//!
//! Recipe → render parameters: `dpi`, `box`, `annots`, profiles (brief S1-15, R13: the bytes of the
//! four `--profiles` files); the device sets the bit depth (`tiffsep` — 8 bits, `psdcmyk16` — 16).
//! `png16m`, `aa` ≠ 1, `profiles=gs` (the engine has no gs profiles) — a refusal of the side
//! `side.kind`, `side.aa`, `side.profiles`. Plates: `tiffsep` — the named ones; `psdcmyk16` — the
//! named ones and, if the shared buffer of the free slots holds a colourant, its unnamed copies,
//! one per free slot (brief S1-15, R3). The not-ready — 'cannot' with a list by tasks; other errors
//! — a refusal of the side with the error code. The mask of 'smooth colour' (`render_smooth`, brief
//! S1-19, R12) — from [`Rendered::smooth`] of the render: the pixels of the `/Interpolate` filter
//! (brief S1-17, R14; diff review of part 3, item 7). The count 'by the standard'
//! (`render_standard`, S1-24; brief S1-39, R6) — the gate of the gs mode:
//! `Spent::stroke_gs_differs` (strokes drawn by ISO 32000-1 where gs differs),
//! `Spent::compose_gs_differs` (compositor points by ISO 32000-1 where gs differs, by the kinds of
//! gs errors O1…; brief S1-30, R4) and the records `pdf.by_standard` of the kinds with a gs-mode
//! rule (`ifpdf_render::GS_MODE_RECORDS`, the record text compared byte for byte); the records of
//! other kinds do not open the gate. The kinds that opened the gate (`stroke`, the codes O1… and
//! the codes of the list) go to the report at the 'by the standard' result (`gate`). A page not
//! equal to the reference, with such a count, is rendered once more in the gs mode
//! (`render_gs_mode`, `Options::gs_mode`): equal to the reference byte for byte — the result 'by
//! the standard', otherwise — the result of the comparison of the gs mode (diff review of steps 4–5
//! S1-24, item 2). A page that gs fits to the format of its table (`research/25` §24; the engine
//! does not fit by ISO 32000-1) is also compared with the twin reference without the fit
//! (`gs_media`, `gsref::Recipe::media`).
//!
//! With `tiffsep` the side gives also the CMYK 8-bit composite (brief S1-16, R14): row by row from
//! the plates and their `Plane::equivalent` by the rule Z3 (`ifpdf_plates::composite_row8`).
//!
//! All the runs of S1-15 and S1-16: `--profiles crates/ifpdf-color/profiles/gsref.txt`.
//!
//! Rollback of the rules on the stand (brief S1-39, R6; checks B3, B4):
//! `PDFE_STAND_ROLLBACK=<name>[,<name>…]` — the names of the flags of `ifpdf_render::Rollback` of
//! the tasks S1-39, S1-40, S1-49 (`softlight16_iso`; `Rollback::from_stand`); an unknown name — a
//! start error (code 2). The rollback acts on both renders of the side (the standard mode and the
//! gs mode), on the reference and the cache — no. At start the stand prints the current rollback or
//! 'none' to stderr. A report with a rollback is written to its own folder (`--out`) and does not
//! go into 'before/after'.
//!
//! Black point compensation (brief S1-50, part 1, 'Side hashes'): `PDFE_STAND_BPC=0|1` (default 1 —
//! the gs setting) — `Options::bpc` of all the renders of the side; the value is in `settings()`
//! and `report.json` (continuing `--resume` with another value — an error).
//!
//! 'Keep black' (brief S1-54 Ch1a, Ch1b): `PDFE_STAND_KEEP_BLACK=<field>:<mode>` — one of
//! `cmyk:Pure`, `cmyk:KOnly`, `cmyk:LcmsKOnly`, `cmyk:LcmsKPlane`, `gray:Pure`, `gray:KOnly`,
//! `rgb:Pure` — `Options::keep_black` of all the renders of the side; without the key —
//! `KeepBlack::OFF`. The value is in `settings()` (continuing `--resume` with another value — an
//! error) and in stderr at start.
//!
//! Repeated render in the gs mode (brief S1-50, 'Principle', 'Repeated render of the stand'): the
//! render by the standard remembers by key (sha256 of the input, page, `Recipe::key`) whether the
//! former gate is open (strokes, O1–O12, `/Default*`, the records `GS_MODE_RECORDS`) and the S1-50
//! kinds with a gs code and a count > 0; `render_gs_mode` takes the record (none — for example,
//! after `--resume` — the render by the standard first) and renders with `gs_mode` = 'the former
//! gate is open' and the set of kinds = these kinds. The other S1-50 rules in it — by the standard.
//!
//! Side hashes (brief S1-50, 'Principle', 'Side hashes'): `PDFE_STAND_HASHES=<file>` — for each
//! render of the side a TSV line at the end of the file: sha256 of the input, page, the recipe key
//! (`Recipe::key`), the mode (`std` — by the standard, `gs` — a repeated render in the gs mode),
//! the plates hash (as `plates_hash` of the sets: sha256 of `gsref::plane_hash` of the plates in
//! order, with names), the S1-50 kinds with a count > 0 (`name:number` separated by commas; empty —
//! none). A refusal gives no line. The order of the lines does not matter (the renders run in
//! threads); the scripts of `method/` compare by key. The output of the side does not change the
//! key, and is not part of `settings()`.
//!
//! Substitution of a non-embedded simple font outside the map (brief S1-41, R6) — the count of the
//! font notes by flags or by the gs alias ([`ifpdf_render::SUBSTITUTE_FLAGS`],
//! [`ifpdf_render::SUBSTITUTE_ALIAS`]) in `ByStandard::substituted`: the report line 'text by
//! substitution' with a page counter; the result does not change (gs substitutes the same files of
//! the map).
//!
//! Substitution of a non-embedded CID font (brief S1-41, R7, R8): the font note 'CID font /X is not
//! embedded — [`ifpdf_render::SUBSTITUTE_CJK`]' — in `ByStandard::cid_font` the bytes of the
//! decompressed TTF of the engine (`ifpdf_font::cjk::bytes`, the same `Arc` per process), in
//! `ByStandard::cid_fonts` — the names X: for a page not equal to the reference, the stand builds a
//! twin reference — gs with the same TTF; equal — the result 'by decision'.
//!
//! Substitution of non-embedded `Symbol` and `ZapfDingbats` by the Type 1 programs of the engine
//! (brief S1-74, P2, R2): the font note 'font /N is not embedded — F substituted … (class 2)', F —
//! a file of `ifpdf_content::substitute::SYMBOLIC` — in `ByStandard::symbol_fonts` the map name
//! from the same table and the bytes of the program (`ifpdf_font::fontmap::SYMBOLIC_FILES`),
//! without repeats, in the order of the table: for a page not equal to the reference, the stand
//! builds a twin reference — gs with these programs in the map (`gsref::Recipe::symbol_fonts`);
//! equal — the result 'by decision'. The line 'text by substitution' is not opened by the symbolic
//! substitution (a note without [`ifpdf_render::SUBSTITUTE_FLAGS`] and
//! [`ifpdf_render::SUBSTITUTE_ALIAS`]).
//!
//! Colourants that are not on the device (brief S1-43, R10): `--unavailable <hex>[,<hex>…]`
//! (repeatable) — the own side draws them by §8.6.6.4–§8.6.6.5 (`Options::unavailable`), the gs
//! reference does not change (its counterpart is `-dMaxSpots=N`, `method/gs_maxspots.py`).

use std::collections::HashMap;
use std::io::Write;
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use gsref::read::rows::PlaneHasher;
use gsref::side::{
    ByStandard, Mode, Refusal, RefusalKind, Side, SideConfig, Sink, Stop, Stopped, StreamEnd,
};
use gsref::{Annots, Device, Head, Input, PageBox, Recipe, Rendered, Rows};
use ifpdf_model::{BoxKind, Bytes, Document, Limits};
use ifpdf_plates::{Equivalent, composite_row8};
use ifpdf_render::{
    Bits, ColorGs, ColorKind, Error, Options, Plates, Profiles, Rollback, SUBSTITUTE_ALIAS,
    SUBSTITUTE_CJK, SUBSTITUTE_FLAGS, Samples, Smooth, SmoothMask,
};

/// The key of the kinds memory: sha256 of the input, the page, the recipe key.
type GateKey = ([u8; 32], u32, String);

/// What a repeated render in the gs mode takes from the render by the standard: whether the former
/// gate is open and the S1-50 kinds with a gs code and a count > 0.
#[derive(Clone, Copy, Debug, Default)]
struct GsRules {
    old: bool,
    kinds: ColorGs,
}

/// The side `pdfe`: the recipe profiles — one set for four sums (the default links are built once
/// per run); the rollback of the rules `PDFE_STAND_ROLLBACK` (brief S1-39, R6). The memory limit of
/// the render — from the stand key `--side-memory` (brief S1-36, R8 (v), review Zh12); 0 — the
/// library default; threads — cores / `--jobs` (the same), 0 — the library default.
#[derive(Default)]
struct Pdfe {
    profiles: Mutex<Vec<([[u8; 32]; 4], Profiles)>>,
    rollback: Rollback,
    memory: AtomicU64,
    threads: AtomicUsize,
    /// The colourants `--unavailable` (brief S1-43, R10).
    unavailable: Vec<Vec<u8>>,
    /// `PDFE_STAND_BPC=0`: renders without black point compensation (brief S1-50, part 1); the
    /// default is with it, as gs.
    bpc_off: bool,
    /// `PDFE_STAND_KEEP_BLACK` (brief S1-54 Ch1a); the default is off.
    keep_black: ifpdf_render::KeepBlack,
    /// `PDFE_STAND_HASHES`: the file of the side hash lines (brief S1-50, 'Side hashes').
    hashes: Option<Mutex<std::fs::File>>,
    /// The kinds memory of the render by the standard for `render_gs_mode` (brief S1-50, 'Repeated
    /// render of the stand').
    gates: Mutex<HashMap<GateKey, GsRules>>,
}

impl Pdfe {
    /// A side hash line per render (`PDFE_STAND_HASHES`): a write error — to stderr, it does not
    /// cancel the render.
    fn write_hash(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        gs_mode: bool,
        rendered: &Rendered,
        spent: &ifpdf_render::Spent,
    ) {
        if self.hashes.is_none() {
            return;
        }
        let mut all = Vec::with_capacity(rendered.plates.len() * 32);
        for plane in &rendered.plates {
            all.extend_from_slice(&gsref::plane_hash(
                rendered.width,
                rendered.height,
                rendered.bits,
                plane,
            ));
        }
        self.write_hash_line(input, page, recipe, gs_mode, &all, spent);
    }

    /// The line of [`Pdfe::write_hash`] from the plate hashes `all` (`gsref::plane_hash` of
    /// the plates in order, joined): the whole path hashes the page, the stream its rows
    /// (S1-75 P4c, E3).
    fn write_hash_line(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        gs_mode: bool,
        all: &[u8],
        spent: &ifpdf_render::Spent,
    ) {
        let Some(file) = &self.hashes else {
            return;
        };
        let line = format!(
            "{}\t{page}\t{}\t{}\t{}\t{}\n",
            gsref::hex(&input.sha256),
            recipe.key(),
            if gs_mode { "gs" } else { "std" },
            gsref::hex(&gsref::sha256(all)),
            color_counts(spent),
        );
        match file.lock() {
            Ok(mut file) => {
                if let Err(e) = file.write_all(line.as_bytes()) {
                    eprintln!("PDFE_STAND_HASHES: {e}");
                }
            }
            Err(_) => eprintln!("PDFE_STAND_HASHES: file unavailable"),
        }
    }
}

impl Pdfe {
    /// The kinds memory of the render by the standard: the former gate — any kind of gate except
    /// the S1-50 kinds; the S1-50 kinds in the gate — only with a gs code
    /// ([`ifpdf_render::gs_mode_gate`]).
    fn remember(&self, input: &Input, page: u32, recipe: &Recipe, by_standard: &ByStandard) {
        let mut rules = GsRules::default();
        for name in &by_standard.kinds {
            match ColorKind::from_name(name) {
                Some(kind) => rules.kinds = rules.kinds.with(kind),
                None => rules.old = true,
            }
        }
        if let Ok(mut gates) = self.gates.lock() {
            gates.insert((input.sha256, page, recipe.key()), rules);
        }
    }
}

/// The S1-50 kinds with a count > 0 — `name:number` separated by commas (all kinds, those without a
/// gs code too).
fn color_counts(spent: &ifpdf_render::Spent) -> String {
    ColorKind::ALL
        .into_iter()
        .zip(&spent.color_gs_differs)
        .filter(|(_, n)| **n > 0)
        .map(|(kind, n)| format!("{}:{n}", kind.name()))
        .collect::<Vec<_>>()
        .join(",")
}

impl Pdfe {
    fn profiles(&self, recipe: &gsref::Profiles) -> Result<Profiles, Refusal> {
        let files = [&recipe.gray, &recipe.rgb, &recipe.cmyk, &recipe.output];
        let key = files.map(|file| file.sha256);
        let mut cache = self
            .profiles
            .lock()
            .map_err(|_| failed("side.profiles", "кеш профилей недоступен"))?;
        if let Some((_, profiles)) = cache.iter().find(|(k, _)| *k == key) {
            return Ok(profiles.clone());
        }
        let mut bytes: Vec<Arc<[u8]>> = Vec::with_capacity(4);
        for file in files {
            let data = std::fs::read(&file.path)
                .map_err(|e| failed("side.profiles", format!("{}: {e}", file.path.display())))?;
            if gsref::sha256(&data) != file.sha256 {
                return Err(failed(
                    "side.profiles",
                    format!("{}: сумма не та, что в рецепте", file.path.display()),
                ));
            }
            bytes.push(Arc::from(data));
        }
        let [gray, rgb, cmyk, output]: [Arc<[u8]>; 4] = bytes
            .try_into()
            .map_err(|_| failed("side.profiles", "нужны четыре профиля"))?;
        let profiles = Profiles::new(gray, rgb, cmyk, output);
        cache.push((key, profiles.clone()));
        Ok(profiles)
    }
}

/// The `tiffsep` composite (brief S1-16, R10, R14): the rows C, M, Y, K from the 8-bit plates and
/// their equivalents. Without an equivalent for a colourant (only 'draft') or at 16 bits — none.
fn composite(plates: &Plates) -> Option<gsref::Composite> {
    let width = plates.width as usize;
    let mut planes = Vec::with_capacity(plates.planes.len());
    for plane in &plates.planes {
        let (Samples::U8(samples), Some(equivalent)) = (&plane.samples, plane.equivalent) else {
            return None;
        };
        planes.push((samples.as_slice(), Equivalent(equivalent)));
    }
    let mut cmyk = vec![0u8; 4 * width * plates.height as usize];
    if width > 0 {
        let mut rows = Vec::with_capacity(planes.len());
        for (y, out) in cmyk.chunks_exact_mut(4 * width).enumerate() {
            rows.clear();
            for (samples, equivalent) in &planes {
                rows.push((samples.get(y * width..(y + 1) * width)?, *equivalent));
            }
            composite_row8(&rows, out);
        }
    }
    Some(gsref::Composite {
        width: plates.width,
        height: plates.height,
        cmyk,
        colors: Vec::new(),
    })
}

fn failed(reason: &str, detail: impl Into<String>) -> Refusal {
    Refusal {
        kind: RefusalKind::Failed,
        reason: reason.to_string(),
        detail: detail.into(),
    }
}

/// The 'smooth colour' mask of the render in the form of `gsref`.
fn smooth_of(mask: &SmoothMask) -> gsref::Smooth {
    let mut out = gsref::Smooth::new(mask.width, mask.height);
    for (i, source) in mask.sources.iter().enumerate() {
        let (x, y) = (i as u32 % mask.width.max(1), i as u32 / mask.width.max(1));
        let source = match source {
            Some(Smooth::Interpolate) => Some(gsref::Source::Interpolate),
            Some(Smooth::Shade) => Some(gsref::Source::Shade),
            Some(Smooth::Patch) => Some(gsref::Source::Patch),
            _ => None,
        };
        if source.is_some() {
            out.set(x, y, source);
        }
    }
    out
}

impl Side for Pdfe {
    fn name(&self) -> String {
        "pdfe".into()
    }

    fn render(&self, input: &Input, page: u32, recipe: &Recipe) -> Result<Rendered, Refusal> {
        self.side(input, page, recipe, false, None)
            .map(|(rendered, _, _)| rendered)
    }

    fn render_smooth(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<gsref::Smooth>), Refusal> {
        self.side(input, page, recipe, true, None)
            .map(|(rendered, smooth, _)| (rendered, smooth))
    }

    fn render_standard(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<gsref::Smooth>, ByStandard), Refusal> {
        self.side(input, page, recipe, true, None)
    }

    fn render_gs_mode(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Option<Result<(Rendered, Option<gsref::Smooth>), Refusal>> {
        let key = (input.sha256, page, recipe.key());
        let mut rules = self.take_gates(&key);
        if rules.is_none() {
            // No record (`--resume`): the render by the standard first — it puts the record.
            if let Err(e) = self.side(input, page, recipe, true, None) {
                return Some(Err(e));
            }
            rules = self.take_gates(&key);
        }
        let rules = match rules {
            Some(rules) => rules,
            None => return Some(Err(failed("side.gates", "нет памяти видов рендера"))),
        };
        Some(
            self.side(input, page, recipe, true, Some(rules))
                .map(|(rendered, smooth, _)| (rendered, smooth)),
        )
    }

    /// The gs fit to the format (`research/25` §24) — by the geometry of the render page
    /// (`Geometry::gs_media`): the page size P for the twin reference.
    fn gs_media(&self, input: &Input, page: u32, recipe: &Recipe) -> Option<gsref::Media> {
        let bytes = std::fs::read(&input.path).ok()?;
        let doc = Document::open(Bytes::from(bytes), &Limits::default()).ok()?;
        let page = doc.page(page as usize)?.ok()?;
        let mut options = Options::new(recipe.dpi);
        options.page_box = page_box(recipe.page_box);
        let [w, h] = ifpdf_render::geometry(&page, &options)
            .ok()?
            .value
            .gs_media?
            .page;
        gsref::Media::points(w, h)
    }

    /// The raster size by the render geometry — before gs (brief S1-36, R8 (a)): by it the stand
    /// chooses the frame of the reference and estimates the gs peak.
    fn page_pixels(&self, input: &Input, page: u32, recipe: &Recipe) -> Option<(u32, u32)> {
        let bytes = std::fs::read(&input.path).ok()?;
        let doc = Document::open(Bytes::from(bytes), &Limits::default()).ok()?;
        let page = doc.page(page as usize)?.ok()?;
        let mut options = Options::new(recipe.dpi);
        options.page_box = page_box(recipe.page_box);
        let geometry = ifpdf_render::geometry(&page, &options).ok()?.value;
        Some((geometry.width, geometry.height))
    }

    fn configure(&self, config: &SideConfig) {
        self.memory.store(config.memory, Ordering::Relaxed);
        self.threads.store(config.threads, Ordering::Relaxed);
    }

    /// The side renders plates in passes (S1-75 P4c, E3): `tiffsep` and `psdcmyk16` without
    /// antialiasing.
    fn streams(&self, recipe: &Recipe) -> bool {
        matches!(recipe.device, Device::Tiffsep | Device::Psdcmyk16) && recipe.aa == 1
    }

    /// The page in passes ([`ifpdf_render::render_rows_masked`]) into `sink` (S1-75 P4c, E3).
    /// [`Mode::Gs`] renders by the remembered kinds of the standard render, as
    /// [`Side::render_gs_mode`]; without a record (`--resume`) a standard stream into no
    /// sink leaves it first. The record stays for a repeat of the gs stream.
    fn render_stream(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        mode: Mode,
        repeat: bool,
        sink: &mut dyn Sink,
    ) -> Option<Result<StreamEnd, Stopped>> {
        if !self.streams(recipe) {
            return None;
        }
        let gs = match mode {
            Mode::Standard => None,
            Mode::Gs => {
                let key = (input.sha256, page, recipe.key());
                let mut rules = self.gates_of(&key);
                if rules.is_none() {
                    if let Err(stopped) =
                        self.stream(input, page, recipe, None, false, &mut Discard)
                    {
                        return Some(Err(stopped));
                    }
                    rules = self.gates_of(&key);
                }
                match rules {
                    Some(rules) => Some(rules),
                    None => {
                        return Some(Err(Stopped::Refused(failed(
                            "side.gates",
                            "no remembered kinds of the standard render",
                        ))));
                    }
                }
            }
        };
        Some(self.stream(input, page, recipe, gs, repeat, sink))
    }

    /// The rollback of the S1-39 rules — into the header of the totals and into `report.json` (diff
    /// review of part 1 S1-36, Zh2): continuing `--resume` with another rollback — an error.
    fn settings(&self) -> Vec<(String, String)> {
        let names = self.rollback.stand_names();
        let mut settings = match names.is_empty() {
            true => Vec::new(),
            false => vec![("rollback".into(), names.join(","))],
        };
        // Brief S1-50, part 1: `PDFE_STAND_BPC`.
        let bpc = if self.bpc_off { "0" } else { "1" };
        settings.push(("bpc".into(), bpc.into()));
        // Brief S1-54 Ch1a: `PDFE_STAND_KEEP_BLACK`.
        settings.push(("keep_black".into(), keep_black_name(self.keep_black).into()));
        settings
    }
}

fn page_box(page_box: PageBox) -> BoxKind {
    match page_box {
        PageBox::Media => BoxKind::Media,
        PageBox::Crop => BoxKind::Crop,
        PageBox::Trim => BoxKind::Trim,
        PageBox::Bleed => BoxKind::Bleed,
        PageBox::Art => BoxKind::Art,
    }
}

impl Pdfe {
    /// A record of the kinds memory (it is taken).
    fn take_gates(&self, key: &GateKey) -> Option<GsRules> {
        self.gates.lock().ok()?.remove(key)
    }

    /// A render of a page by the recipe; `smooth` — keep the 'smooth colour' mask, `gs` — the gs
    /// mode of the repeated render (`Options::gs_mode` and the set of kinds), `None` — by the
    /// standard: then the render puts the kinds memory. The third is the count 'by the standard'
    /// ([`gate`]).
    fn side(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        smooth: bool,
        gs: Option<GsRules>,
    ) -> Result<(Rendered, Option<gsref::Smooth>, ByStandard), Refusal> {
        let gs_mode = gs.is_some();
        let bits = match recipe.device {
            Device::Tiffsep => Bits::Eight,
            Device::Psdcmyk16 => Bits::Sixteen,
            _ => return Err(failed("side.kind", "своя сторона даёт только пластины")),
        };
        if recipe.aa != 1 {
            return Err(failed("side.aa", "сглаживания нет (R11)"));
        }
        let Some(profiles) = &recipe.profiles else {
            return Err(failed(
                "side.profiles",
                "профилей gs у движка нет: нужен --profiles (crates/ifpdf-color/profiles/gsref.txt)",
            ));
        };
        let profiles = self.profiles(profiles)?;
        let bytes = std::fs::read(&input.path).map_err(|e| failed("side.io", e.to_string()))?;
        let doc = Document::open(Bytes::from(bytes), &Limits::default())
            .map_err(|e| failed(e.kind.code(), e.message))?;
        let page_number = page;
        let page = match doc.page(page as usize) {
            Some(Ok(page)) => page,
            Some(Err(e)) => return Err(failed(e.kind.code(), e.message)),
            None => return Err(failed("side.page", format!("нет страницы {page}"))),
        };
        let mut options = Options::new(recipe.dpi);
        options.bits = bits;
        options.page_box = page_box(recipe.page_box);
        options.annotations = recipe.annots == Annots::Print;
        options.profiles = profiles;
        options.smooth_mask = smooth;
        let rules = gs.unwrap_or_default();
        options.gs_mode = rules.old;
        options.color_gs = rules.kinds;
        options.rollback = self.rollback;
        // The comparison with gs is in the gs set-up (brief S1-50, part 1, 'Infrastructure' (b)),
        // if `PDFE_STAND_BPC` did not turn the compensation off.
        options.bpc = !self.bpc_off;
        options.keep_black = self.keep_black;
        options.unavailable = self.unavailable.clone();
        let memory = self.memory.load(Ordering::Relaxed);
        if memory > 0 {
            options.limits.memory = memory;
        }
        let threads = self.threads.load(Ordering::Relaxed);
        if threads > 0 {
            options.threads = threads;
        }
        match render_assembled(&doc, &page, &options) {
            Ok(rendered) => {
                let mask = rendered.smooth.as_ref().map(smooth_of);
                let by_standard = gate(&rendered);
                let spent = rendered.spent;
                if !gs_mode {
                    self.remember(input, page_number, recipe, &by_standard);
                }
                let plates = rendered.plates;
                let composite = match recipe.device {
                    Device::Tiffsep => composite(&plates),
                    _ => None,
                };
                let ink = |samples: Samples| match samples {
                    Samples::U8(v) => gsref::Samples::U8(v),
                    Samples::U16(v) => gsref::Samples::U16(v),
                };
                let mut planes: Vec<gsref::Plane> = plates
                    .planes
                    .into_iter()
                    .map(|plane| gsref::Plane {
                        name: plane.name.as_bytes().to_vec(),
                        ink: ink(plane.samples),
                    })
                    .collect();
                // `psdcmyk16`: the free slots are copies of the shared buffer, if it holds a
                // colourant (`gsref` skips an unnamed channel without a colourant).
                if recipe.device == Device::Psdcmyk16
                    && let Some(shared) = plates.shared
                {
                    let shared = ink(shared);
                    if !shared.is_blank() {
                        for _ in 0..plates.free {
                            planes.push(gsref::Plane {
                                name: Vec::new(),
                                ink: shared.clone(),
                            });
                        }
                    }
                }
                let rendered = Rendered {
                    width: plates.width,
                    height: plates.height,
                    bits: match plates.bits {
                        Bits::Eight => gsref::Bits::Eight,
                        Bits::Sixteen => gsref::Bits::Sixteen,
                    },
                    plates: planes,
                    rgb: None,
                    composite,
                };
                self.write_hash(input, page_number, recipe, gs_mode, &rendered, &spent);
                Ok((rendered, mask, by_standard))
            }
            Err(Error::NotReady(missing)) => {
                let list: Vec<String> = missing
                    .iter()
                    .map(|m| {
                        let names: Vec<&str> = m.features.iter().map(|f| f.name()).collect();
                        if m.kinds.is_empty() {
                            format!("{}: {}", m.task, names.join(", "))
                        } else {
                            format!("{}: {} ({})", m.task, names.join(", "), m.kinds.join("; "))
                        }
                    })
                    .collect();
                Err(Refusal {
                    kind: RefusalKind::NotReady,
                    reason: list.join("; "),
                    detail: String::new(),
                })
            }
            Err(e) => Err(failed(e.code(), e.to_string())),
        }
    }
}

impl Pdfe {
    /// Render options of a page by the recipe (whole path and stream alike): `smooth`, the
    /// mask of "smooth colour"; `gs`, the rules of the repeated render in the gs mode.
    fn options(
        &self,
        recipe: &Recipe,
        smooth: bool,
        gs: Option<GsRules>,
    ) -> Result<Options, Refusal> {
        let bits = match recipe.device {
            Device::Tiffsep => Bits::Eight,
            Device::Psdcmyk16 => Bits::Sixteen,
            _ => return Err(failed("side.kind", "своя сторона даёт только пластины")),
        };
        if recipe.aa != 1 {
            return Err(failed("side.aa", "сглаживания нет (R11)"));
        }
        let Some(profiles) = &recipe.profiles else {
            return Err(failed(
                "side.profiles",
                "профилей gs у движка нет: нужен --profiles (crates/ifpdf-color/profiles/gsref.txt)",
            ));
        };
        let profiles = self.profiles(profiles)?;
        let mut options = Options::new(recipe.dpi);
        options.bits = bits;
        options.page_box = page_box(recipe.page_box);
        options.annotations = recipe.annots == Annots::Print;
        options.profiles = profiles;
        options.smooth_mask = smooth;
        let rules = gs.unwrap_or_default();
        options.gs_mode = rules.old;
        options.color_gs = rules.kinds;
        options.rollback = self.rollback;
        // The comparison with gs is in the gs set-up (brief S1-50, part 1, 'Infrastructure' (b)),
        // if `PDFE_STAND_BPC` did not turn the compensation off.
        options.bpc = !self.bpc_off;
        options.keep_black = self.keep_black;
        options.unavailable = self.unavailable.clone();
        let memory = self.memory.load(Ordering::Relaxed);
        if memory > 0 {
            options.limits.memory = memory;
        }
        let threads = self.threads.load(Ordering::Relaxed);
        if threads > 0 {
            options.threads = threads;
        }
        Ok(options)
    }
}

/// A render error as a refusal of the side: not ready, with the list by tasks; any other,
/// by its code.
fn refusal(error: Error) -> Refusal {
    match error {
        Error::NotReady(missing) => {
            let list: Vec<String> = missing
                .iter()
                .map(|m| {
                    let names: Vec<&str> = m.features.iter().map(|f| f.name()).collect();
                    if m.kinds.is_empty() {
                        format!("{}: {}", m.task, names.join(", "))
                    } else {
                        format!("{}: {} ({})", m.task, names.join(", "), m.kinds.join("; "))
                    }
                })
                .collect();
            Refusal {
                kind: RefusalKind::NotReady,
                reason: list.join("; "),
                detail: String::new(),
            }
        }
        e => failed(e.code(), e.to_string()),
    }
}

/// A sink that takes nothing: a standard stream run only for its remembered kinds.
struct Discard;

impl Sink for Discard {
    fn head(&mut self, _: Head) -> Result<(), Stop> {
        Ok(())
    }

    fn rows(&mut self, _: u32, _: &Rows<'_>) -> Result<(), Stop> {
        Ok(())
    }
}

impl Pdfe {
    /// The record of remembered kinds, left in place (a gs stream may be repeated).
    fn gates_of(&self, key: &GateKey) -> Option<GsRules> {
        self.gates.lock().ok()?.get(key).copied()
    }

    /// The page in passes into `sink` (S1-75 P4c, E3): the head at the first pass, then per
    /// pass the rows of the plates as [`Pdfe::side`] builds them, the composite of `tiffsep`
    /// by [`composite`] and the mask by [`smooth_of`]. `psdcmyk16`: the free slots (unnamed
    /// plates, copies of the shared buffer) go whenever the pass has the buffer;
    /// [`StreamEnd::shared_ink`] says whether it had ink. Without `repeat`: the standard
    /// render remembers its kinds, and the `PDFE_STAND_HASHES` line is written after the
    /// stream ends, without unnamed plates when the buffer had no ink: the line of the
    /// whole path.
    fn stream(
        &self,
        input: &Input,
        page_number: u32,
        recipe: &Recipe,
        gs: Option<GsRules>,
        repeat: bool,
        sink: &mut dyn Sink,
    ) -> Result<StreamEnd, Stopped> {
        let gs_mode = gs.is_some();
        let options = self.options(recipe, true, gs).map_err(Stopped::Refused)?;
        let refused = |reason: &str, detail: String| Stopped::Refused(failed(reason, detail));
        let bytes = std::fs::read(&input.path).map_err(|e| refused("side.io", e.to_string()))?;
        let doc = Document::open(Bytes::from(bytes), &Limits::default())
            .map_err(|e| refused(e.kind.code(), e.message))?;
        let page = match doc.page(page_number as usize) {
            Some(Ok(page)) => page,
            Some(Err(e)) => return Err(refused(e.kind.code(), e.message)),
            None => return Err(refused("side.page", format!("нет страницы {page_number}"))),
        };
        let height = ifpdf_render::geometry(&page, &options)
            .map_err(|e| Stopped::Refused(refusal(e)))?
            .value
            .height;
        let hashing = self.hashes.is_some() && !repeat;
        let mut flow = Flow {
            sink,
            height,
            tiffsep: recipe.device == Device::Tiffsep,
            psd: recipe.device == Device::Psdcmyk16,
            hashing,
            head: None,
            hashers: Vec::new(),
            shared_ink: false,
            stopped: false,
            fault: None,
        };
        let result = {
            let mut push = |y0: u32, rows: Plates, mask: Option<SmoothMask>| {
                flow.push(y0, rows, mask)
                    .map_err(|()| Error::Options("stream stopped".into()))
            };
            ifpdf_render::render_rows_masked(&doc, &page, &options, &mut push)
        };
        let rendered = match result {
            Ok(rendered) => rendered,
            Err(_) if flow.stopped => return Err(Stopped::Sink),
            Err(e) => {
                return Err(match flow.fault.take() {
                    Some(fault) => refused("side.stream", fault),
                    None => Stopped::Refused(refusal(e)),
                });
            }
        };
        // A page without a pass: the head alone.
        if flow.head.is_none() {
            let mut plates = rendered.plates.clone();
            plates.height = 0;
            flow.push(
                0,
                plates,
                options.smooth_mask.then(|| SmoothMask {
                    width: rendered.plates.width,
                    height: 0,
                    sources: Vec::new(),
                }),
            )
            .map_err(|()| Stopped::Sink)?;
        }
        let by_standard = gate(&rendered);
        let shared_ink = flow.shared_ink;
        if !repeat {
            if !gs_mode {
                self.remember(input, page_number, recipe, &by_standard);
            }
            if hashing {
                let named = rendered.plates.planes.len();
                let mut all = Vec::with_capacity(flow.hashers.len() * 32);
                for (index, hasher) in flow.hashers.into_iter().enumerate() {
                    if index < named || shared_ink {
                        all.extend_from_slice(&hasher.finish());
                    }
                }
                self.write_hash_line(input, page_number, recipe, gs_mode, &all, &rendered.spent);
            }
        }
        Ok(StreamEnd {
            by_standard: if gs_mode {
                ByStandard::default()
            } else {
                by_standard
            },
            shared_ink,
        })
    }
}

/// State of a side stream ([`Pdfe::stream`]) between the passes.
struct Flow<'a> {
    sink: &'a mut dyn Sink,
    /// Page height: the head carries it before the last pass.
    height: u32,
    tiffsep: bool,
    psd: bool,
    /// Plate hashes for the `PDFE_STAND_HASHES` line are kept.
    hashing: bool,
    /// What the head said: unnamed plates, composite, mask.
    head: Option<(usize, bool, bool)>,
    hashers: Vec<PlaneHasher>,
    shared_ink: bool,
    /// The sink returned `Err`.
    stopped: bool,
    /// A pass differs from the head.
    fault: Option<String>,
}

impl Flow<'_> {
    /// Rows of a pass to the sink; `Err`: the stream stops (`stopped` or `fault` says why).
    fn push(&mut self, y0: u32, rows: Plates, mask: Option<SmoothMask>) -> Result<(), ()> {
        let bits = match rows.bits {
            Bits::Eight => gsref::Bits::Eight,
            Bits::Sixteen => gsref::Bits::Sixteen,
        };
        let unnamed = match (self.psd, &rows.shared) {
            (true, Some(_)) => rows.free,
            _ => 0,
        };
        let composite = match self.tiffsep {
            true => composite(&rows),
            false => None,
        };
        let mask = mask.as_ref().map(smooth_of);
        let said = (unnamed, composite.is_some(), mask.is_some());
        match self.head {
            None => {
                let mut names: Vec<Vec<u8>> = rows
                    .planes
                    .iter()
                    .map(|plane| plane.name.as_bytes().to_vec())
                    .collect();
                names.extend(std::iter::repeat_n(Vec::new(), unnamed));
                if self.hashing {
                    self.hashers = names
                        .iter()
                        .map(|name| PlaneHasher::new(name, rows.width, self.height, bits))
                        .collect();
                }
                self.head = Some(said);
                let head = Head {
                    width: rows.width,
                    height: self.height,
                    bits,
                    names,
                    composite: said.1,
                    mask: said.2,
                };
                if self.sink.head(head).is_err() {
                    self.stopped = true;
                    return Err(());
                }
            }
            Some(head) if head != said => {
                self.fault = Some(format!(
                    "rows from {y0}: unnamed plates, composite, mask {said:?}, the head said {head:?}"
                ));
                return Err(());
            }
            Some(_) => {}
        }
        if rows.height == 0 {
            return Ok(());
        }
        let ink = |samples: Samples| match samples {
            Samples::U8(v) => gsref::Samples::U8(v),
            Samples::U16(v) => gsref::Samples::U16(v),
        };
        let mut plates: Vec<gsref::Samples> = rows
            .planes
            .into_iter()
            .map(|plane| ink(plane.samples))
            .collect();
        if unnamed > 0
            && let Some(shared) = rows.shared
        {
            let shared = ink(shared);
            self.shared_ink |= !shared.is_blank();
            plates.extend(std::iter::repeat_n(shared, unnamed));
        }
        for (hasher, plate) in self.hashers.iter_mut().zip(&plates) {
            hasher.update(plate);
        }
        let pushed = self.sink.rows(
            y0,
            &Rows {
                rows: rows.height,
                plates: &plates,
                composite: composite.as_ref().map(|c| c.cmyk.as_slice()),
                mask: mask.as_ref().map(|m| m.sources.as_slice()),
            },
        );
        if pushed.is_err() {
            self.stopped = true;
            return Err(());
        }
        Ok(())
    }
}

/// The gate of the gs mode (S1-24; brief S1-39, R6): [`ifpdf_render::gs_mode_gate`] — strokes by
/// the standard (kind `stroke`), the gs errors O1–O12 (brief S1-30, R4; O12 — brief S1-40) and the
/// records `pdf.by_standard` of the kinds [`ifpdf_render::GS_MODE_RECORDS`]; other records — no.
/// The `pdf.by_standard` records of the compositor are not in [`ifpdf_render::GS_MODE_RECORDS`]:
/// its count is taken from `Spent`, not from the records.
fn gate(rendered: &ifpdf_render::Rendered) -> ByStandard {
    let (count, kinds) = ifpdf_render::gs_mode_gate(rendered);
    // Substitution of a non-embedded simple font outside the map (brief S1-41, R6): the font notes
    // '… is not embedded — F substituted by flags …' and '… by the gs alias …' — the report line
    // 'text by substitution', it changes neither the gate nor the result.
    let substituted = rendered
        .warnings
        .iter()
        .filter(|w| {
            w.code == "pdf.content"
                && w.text.contains("is not embedded: substituted with")
                && (w.text.contains(SUBSTITUTE_FLAGS) || w.text.contains(SUBSTITUTE_ALIAS))
        })
        .count() as u64;
    // Substitution of a non-embedded CID font (brief S1-41, R8): the names from the font notes and
    // the bytes of the same TTF that the engine drew with — for the twin reference.
    let suffix = format!(" is not embedded: {SUBSTITUTE_CJK}");
    let mut cid_fonts: Vec<String> = rendered
        .warnings
        .iter()
        .filter(|w| w.code == "pdf.content")
        .filter_map(|w| {
            w.text
                .strip_prefix("CID font /")?
                .strip_suffix(suffix.as_str())
                .map(str::to_string)
        })
        .collect();
    cid_fonts.sort();
    cid_fonts.dedup();
    let cid_font = match cid_fonts.is_empty() {
        true => None,
        false => ifpdf_font::cjk::bytes().ok(),
    };
    ByStandard {
        count,
        kinds: kinds.into_iter().map(String::from).collect(),
        substituted,
        cid_font,
        cid_fonts,
        symbol_fonts: symbol_fonts(rendered),
    }
}

/// The symbolic substitution of non-embedded `Symbol` and `ZapfDingbats` (brief S1-74, P2, R2): the
/// font note 'font /N is not embedded — F substituted … (class 2)', F — a file of
/// `ifpdf_content::substitute::SYMBOLIC`. The map name — from the same table, the bytes — from
/// `ifpdf_font::fontmap::SYMBOLIC_FILES`; the list without repeats, in the order of the table: the
/// key of the twin depends on the order.
fn symbol_fonts(rendered: &ifpdf_render::Rendered) -> Vec<gsref::fonts::SymbolFont> {
    let tails: Vec<&str> = rendered
        .warnings
        .iter()
        .filter(|w| w.code == "pdf.content" && w.text.starts_with("font /"))
        .filter_map(|w| w.text.rsplit_once(" is not embedded: substituted with "))
        .map(|(_, tail)| tail)
        .collect();
    symbolic()
        .iter()
        .filter(|(file, _)| {
            tails.iter().any(|tail| {
                tail.strip_prefix(file)
                    .is_some_and(|rest| rest.starts_with([' ', ',']))
            })
        })
        .map(|(_, font)| font.clone())
        .collect()
}

/// The table of the symbolic substitution: the file and the font of the twin's map (the bytes — one
/// `Arc` per process).
fn symbolic() -> &'static [(&'static str, gsref::fonts::SymbolFont)] {
    static TABLE: OnceLock<Vec<(&'static str, gsref::fonts::SymbolFont)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        ifpdf_content::substitute::SYMBOLIC
            .iter()
            .filter_map(|&(name, file)| {
                let name = std::str::from_utf8(name).ok()?;
                let (_, bytes) = ifpdf_font::fontmap::SYMBOLIC_FILES
                    .iter()
                    .find(|(f, _)| *f == file)?;
                Some((file, gsref::fonts::SymbolFont::new(name, Arc::from(*bytes))))
            })
            .collect()
    })
}

/// The own side by bands and passes (brief S1-36, step 12): the streaming render
/// [`ifpdf_render::render_rows_masked`] by the plan `limits.memory` (`--side-memory`), the rows of
/// the passes are collected into the plates of the page — the comparison with gs needs the whole
/// page. With `smooth_mask` the page is one pass (`pass_rows` above any page height; S1-75 P4c,
/// "Whole path"): the whole path renders as before the mask went by passes.
fn render_assembled(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &Options,
) -> Result<ifpdf_render::Rendered, Error> {
    let mut options = options.clone();
    if options.smooth_mask {
        options.pass_rows = u32::MAX;
    }
    let mut parts: Vec<Plates> = Vec::new();
    let mut masks: Vec<SmoothMask> = Vec::new();
    let mut sink = |_: u32, rows: Plates, mask: Option<SmoothMask>| {
        parts.push(rows);
        masks.extend(mask);
        Ok(())
    };
    let mut rendered = ifpdf_render::render_rows_masked(doc, page, &options, &mut sink)?;
    let append = |all: &mut Samples, rows: &Samples| match (all, rows) {
        (Samples::U8(all), Samples::U8(rows)) => all.extend_from_slice(rows),
        (Samples::U16(all), Samples::U16(rows)) => all.extend_from_slice(rows),
        _ => {}
    };
    for part in &parts {
        for (plane, rows) in rendered.plates.planes.iter_mut().zip(&part.planes) {
            append(&mut plane.samples, &rows.samples);
        }
        if let (Some(all), Some(rows)) = (&mut rendered.plates.shared, &part.shared) {
            append(all, rows);
        }
    }
    // The masks of the passes, joined in row order.
    if let Some(first) = masks.first() {
        rendered.smooth = Some(SmoothMask {
            width: first.width,
            height: masks.iter().map(|mask| mask.height).sum(),
            sources: masks
                .iter()
                .flat_map(|mask| mask.sources.iter().copied())
                .collect(),
        });
    }
    Ok(rendered)
}

fn main() -> ExitCode {
    // The rollback of the S1-39 rules on the stand (R6): an unknown name — a start error.
    let rollback = match std::env::var("PDFE_STAND_ROLLBACK") {
        Ok(names) => match Rollback::from_stand(&names) {
            Ok(rollback) => rollback,
            Err(e) => {
                eprintln!("PDFE_STAND_ROLLBACK: {e}");
                return ExitCode::from(2);
            }
        },
        Err(std::env::VarError::NotPresent) => Rollback::default(),
        Err(std::env::VarError::NotUnicode(_)) => {
            eprintln!("PDFE_STAND_ROLLBACK: not UTF-8");
            return ExitCode::from(2);
        }
    };
    // Black point compensation of the side (brief S1-50, part 1): 0 or 1, default 1.
    let bpc_off = match std::env::var("PDFE_STAND_BPC").as_deref() {
        Ok("0") => true,
        Ok("1") | Err(std::env::VarError::NotPresent) => false,
        Ok(other) => {
            eprintln!("PDFE_STAND_BPC: '{other}' — expected 0 or 1");
            return ExitCode::from(2);
        }
        Err(std::env::VarError::NotUnicode(_)) => {
            eprintln!("PDFE_STAND_BPC: not UTF-8");
            return ExitCode::from(2);
        }
    };
    eprintln!(
        "render_stand: black point compensation (PDFE_STAND_BPC) — {}",
        if bpc_off { "нет" } else { "yes" }
    );
    // 'Keep black' of the side (brief S1-54 Ch1a): without the key — off.
    let keep_black = match std::env::var("PDFE_STAND_KEEP_BLACK").as_deref() {
        Err(std::env::VarError::NotPresent) => ifpdf_render::KeepBlack::OFF,
        Ok(value) => match keep_black_of(value) {
            Some(keep) => keep,
            None => {
                eprintln!(
                    "PDFE_STAND_KEEP_BLACK: '{value}' — expected one of: {}",
                    KEEP_BLACK_MODES.map(|(name, _)| name).join(", ")
                );
                return ExitCode::from(2);
            }
        },
        Err(std::env::VarError::NotUnicode(_)) => {
            eprintln!("PDFE_STAND_KEEP_BLACK: not UTF-8");
            return ExitCode::from(2);
        }
    };
    eprintln!(
        "render_stand: keep black (PDFE_STAND_KEEP_BLACK) — {}",
        keep_black_name(keep_black)
    );
    let names = rollback.stand_names();
    eprintln!(
        "render_stand: rule rollback (PDFE_STAND_ROLLBACK) — {}",
        if names.is_empty() {
            "нет".to_string()
        } else {
            names.join(", ")
        }
    );
    let (args, unavailable) = match keys(std::env::args().skip(1).collect()) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("--unavailable: {e}");
            return ExitCode::from(2);
        }
    };
    if !unavailable.is_empty() {
        eprintln!(
            "render_stand: colourants absent from the device (--unavailable) — {}",
            unavailable.len()
        );
    }
    // The side hashes (brief S1-50, 'Side hashes'): the file is appended to.
    let hashes = match std::env::var_os("PDFE_STAND_HASHES") {
        Some(path) => match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            Ok(file) => {
                eprintln!(
                    "render_stand: side hashes (PDFE_STAND_HASHES) — {}",
                    std::path::Path::new(&path).display()
                );
                Some(Mutex::new(file))
            }
            Err(e) => {
                eprintln!("PDFE_STAND_HASHES: {e}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let side = Pdfe {
        rollback,
        unavailable,
        bpc_off,
        keep_black,
        hashes,
        ..Pdfe::default()
    };
    ExitCode::from(gsref::cli::main(&args, &[&side]))
}

/// The arguments for `gsref` and the colourants `--unavailable`.
type Keys = (Vec<String>, Vec<Vec<u8>>);

/// The key `--unavailable <hex>[,<hex>…]` from the arguments: the rest — for `gsref` (the alias key
/// `--alias` is taken off with the reference — brief S1-51, 'D1').
fn keys(args: Vec<String>) -> Result<Keys, String> {
    let mut rest = Vec::with_capacity(args.len());
    let mut unavailable = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--unavailable" {
            let value = args.next().ok_or("no value for <hex>[,<hex>…]")?;
            for name in value.split(',') {
                unavailable.push(hex(name)?);
            }
            continue;
        }
        rest.push(arg);
    }
    Ok((rest, unavailable))
}

fn hex(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err(format!("{text}: odd length"));
    }
    (0..text.len())
        .step_by(2)
        .map(|at| {
            text.get(at..at + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(|| format!("{text}: not hexadecimal notation"))
        })
        .collect()
}

/// Modes of `PDFE_STAND_KEEP_BLACK` (brief S1-54 Ch1a, Ch1b): the value and the option.
const KEEP_BLACK_MODES: [(&str, ifpdf_render::KeepBlack); 7] = [
    ("cmyk:Pure", keep_cmyk(ifpdf_render::KeepCmyk::Pure)),
    ("cmyk:KOnly", keep_cmyk(ifpdf_render::KeepCmyk::KOnly)),
    (
        "cmyk:LcmsKOnly",
        keep_cmyk(ifpdf_render::KeepCmyk::LcmsKOnly),
    ),
    (
        "cmyk:LcmsKPlane",
        keep_cmyk(ifpdf_render::KeepCmyk::LcmsKPlane),
    ),
    (
        "gray:Pure",
        ifpdf_render::KeepBlack {
            gray: ifpdf_render::KeepGray::Pure,
            ..ifpdf_render::KeepBlack::OFF
        },
    ),
    (
        "gray:KOnly",
        ifpdf_render::KeepBlack {
            gray: ifpdf_render::KeepGray::KOnly,
            ..ifpdf_render::KeepBlack::OFF
        },
    ),
    (
        "rgb:Pure",
        ifpdf_render::KeepBlack {
            rgb: ifpdf_render::KeepRgb::Pure,
            ..ifpdf_render::KeepBlack::OFF
        },
    ),
];

const fn keep_cmyk(cmyk: ifpdf_render::KeepCmyk) -> ifpdf_render::KeepBlack {
    ifpdf_render::KeepBlack {
        cmyk,
        ..ifpdf_render::KeepBlack::OFF
    }
}

/// The value of `PDFE_STAND_KEEP_BLACK`.
fn keep_black_of(value: &str) -> Option<ifpdf_render::KeepBlack> {
    KEEP_BLACK_MODES
        .iter()
        .find(|(name, _)| *name == value)
        .map(|(_, keep)| *keep)
}

/// The mode name for `settings()` and stderr: `off` or the value of the key.
fn keep_black_name(keep: ifpdf_render::KeepBlack) -> &'static str {
    KEEP_BLACK_MODES
        .iter()
        .find(|(_, mode)| *mode == keep)
        .map_or("off", |(name, _)| name)
}
