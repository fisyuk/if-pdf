//! PDF fonts by the Ghostscript 10.08.0 rules (brief S1-18; description:
//! `docs/research/25_gs_text_rules.md`): the font program and the map of non-embedded fonts (R5),
//! glyph selection (R6), widths from the program (R7), the glyph by FAPI from the 16.16 character
//! matrix (R8), caches and limits (R12).
//!
//! FreeType is used only through the facade `ifpdf-freetype`; its types do not leak out, except
//! `Library` (created by the page render, R14). The transcendental functions come from the crate
//! `libm` (decision 2026-11-28).
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

use ifpdf_content::{Font, FontKind, Substitute};
use ifpdf_freetype::Face;
use ifpdf_model::{Document, Name};

mod agl;
mod bytes;
mod cff;
pub mod cidtable;
pub mod cjk;
pub mod embed;
mod encodings;
pub mod fontmap;
mod glyph;
mod info;
mod lru;
mod outline;
mod program;
pub mod scale;
mod select;
mod sfnt;
mod type1;

pub use cff::CidMatrices;
pub use ifpdf_freetype::Library;
pub use outline::{Outline, OutlineKey, OutlineSegment, OutlineSource, control_bbox};
pub use program::{Format, Key};
pub use scale::{Resolution, would_cache};
pub use select::Pick;

use info::Info;
use lru::Lru;
use program::Fault;
use select::{CID_NOTDEF_CLAUSE, Hint, Selector};

/// The limits of `ifpdf-font` (R12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub freetype: ifpdf_freetype::Limits,
    /// The caches of faces and glyphs, in bytes.
    pub cache: usize,
    /// Glyph requests per page.
    pub loads: u64,
    /// Changes of the (font, character matrix) pair per page.
    pub sizes: u64,
    /// The bytes of programs decompressed and prepared per page, with repeats after a face is
    /// evicted from the cache (security review: a page where fonts in a cycle outnumber what the
    /// cache holds would otherwise decompress them in a cycle without a limit), and the
    /// decompression work of `CIDToGIDMap` (diff review, item 2).
    pub programs: u64,
    /// The bytes of font information outside the caches per page: names, `/Differences`,
    /// `CIDToGIDMap`, rules and the glyph selection memory (diff review, items 1, 2, 9).
    pub held: usize,
    /// Rollback A6 of S1-41 'width fitting removed' (tests only): none.
    #[doc(hidden)]
    pub no_fit: bool,
    /// Rollback A6 of S1-41 'CID → Unicode table removed' (CID substitution: GID = CID, tests and
    /// stand only): none.
    #[doc(hidden)]
    pub no_cid_table: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            freetype: ifpdf_freetype::Limits::default(),
            cache: 64 << 20,
            loads: 1 << 22,
            sizes: 1 << 16,
            programs: 1 << 30,
            held: 128 << 20,
            no_fit: false,
            no_cid_table: false,
        }
    }
}

/// A refusal: the font or glyph is not drawn (R5, R11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A non-embedded font without a substitution: `Symbol`, `ZapfDingbats` (brief S1-41, R6 item
    /// 0) and a CID font.
    Unmapped(Name),
    /// A broken program (bounds, R5).
    Broken(&'static str),
    /// gs draws, we do not.
    GsOnly(&'static str),
    /// gs draws, we do not: the Type0 CMap is unknown or the stream was not parsed (brief S1-41,
    /// R5): the text with the CMap name.
    CMap(String),
    /// 'R8+': `MMType1`, `PaintType` ≠ 0, CFF2 and the rest.
    Later(&'static str),
    /// A limit is exhausted: what and how much.
    Limit {
        what: &'static str,
        limit: u64,
    },
    Pdf(ifpdf_model::Error),
}

impl Refusal {
    fn from_fault(fault: Fault) -> Self {
        match fault {
            Fault::Broken(why) => Refusal::Broken(why),
            Fault::Later(why) => Refusal::Later(why),
            Fault::GsOnly(why) => Refusal::GsOnly(why),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Unmapped(name) => write!(f, "Ilya: font outside the map /{}", escape(name)),
            Refusal::Broken(why) => write!(f, "Ilya: broken font program ({why})"),
            Refusal::GsOnly(why) => write!(f, "gs draws, we do not: {why}"),
            Refusal::CMap(why) => write!(f, "gs draws, we do not: {why}"),
            Refusal::Later(why) => write!(f, "R8+: {why}"),
            Refusal::Limit { what, limit } => write!(f, "limit {what}: {limit}"),
            Refusal::Pdf(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// Имя PDF для текста: печатные ASCII как есть, прочие байты — `#xx`.
fn escape(name: &Name) -> String {
    name.as_bytes()
        .iter()
        .map(|&b| {
            if b.is_ascii_graphic() && b != b'#' {
                char::from(b).to_string()
            } else {
                format!("#{b:02x}")
            }
        })
        .collect()
}

/// The font program (R5).
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub format: Format,
    /// The original FontMatrix (TrueType: the identity): §4.1, §13.
    pub matrix: [f64; 6],
    pub cid: bool,
    /// A substitution for a non-embedded font: the map file (a class 2 warning).
    pub substitute: Option<&'static str>,
    /// How the substitution was chosen: the map name, a gs alias or the flags (brief S1-41, R6).
    pub how: Option<Substitute>,
    /// Width fitting of the substitution by flags (`research/25` §15.1 item 6): the FontMatrix
    /// factor ww/fw < 1 on both axes; `None` means no fitting.
    pub fit: Option<f64>,
    /// The type by bytes did not match the descriptor key (a class 2 warning).
    pub mismatch: bool,
    /// The width matrices `/W` of CIDFontType0 (CFF; `research/25` §25.2): `None` if it is not CFF
    /// or FDSelect is not readable.
    pub cid_widths: Option<Arc<CidMatrices>>,
    /// The program holds Multiple Master data (brief S1-34, R4).
    pub masters: bool,
}

/// The glyph width from the program (R7; research/25 §13).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// `linearHoriAdvance` in program units.
    pub units: i64,
    /// `linearVertAdvance` in program units.
    pub vertical: i64,
    /// The width in 1/1000 em: TrueType is units·1000/upem; Type 1 and CFF are
    /// units·hypot(FontMatrix·(1, 0))·1000.
    pub advance: f64,
}

/// An outline segment of a glyph: 24.8 from the integer origin, the y axis down (§8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Seg {
    Move([i64; 2]),
    Line([i64; 2]),
    Cubic([i64; 2], [i64; 2], [i64; 2]),
}

/// The glyph bitmap (§6.3, §7): the top-left pixel is (ox + x, oy + y) from the integer origin (ox,
/// oy), rows top to bottom, `pitch` bytes, the most significant bit on the left.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GlyphBitmap {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub rows: u32,
    pub pitch: u32,
    pub bits: Vec<u8>,
    /// Whether the glyph falls into the gs cache (§9): no is the quirk of §7.3 at the edge.
    pub cached: bool,
}

/// The glyph image.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum GlyphImage {
    Bitmap(GlyphBitmap),
    Outline(Vec<Seg>),
    Empty,
}

impl GlyphImage {
    fn weight(&self) -> usize {
        64 + match self {
            GlyphImage::Bitmap(b) => b.bits.len(),
            GlyphImage::Outline(segs) => segs.len() * std::mem::size_of::<Seg>(),
            GlyphImage::Empty => 0,
        }
    }
}

/// The page count (R12).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    pub loads: u64,
    pub sizes: u64,
    /// Program bytes with repeats (`Limits::programs`).
    pub programs: u64,
    pub opcodes: u64,
    pub runs: u64,
    /// The bytes of the caches, FreeType and the font information (`Limits::held`).
    pub memory: usize,
    /// The bytes of the face and glyph caches.
    pub cache: usize,
    /// The peak of the program decompression buffer (the old and new capacity on growth): temporary
    /// memory beyond `memory` (a Flate bomb, step 6 A8).
    pub decode: usize,
}

/// Счёт страницы, который ведут и разбор сведений, и выбор глифа: байты сведений
/// (`Limits::held`) и программ с работой распаковки (`Limits::programs`).
pub(crate) struct Meter {
    held: usize,
    held_limit: usize,
    programs: u64,
    programs_limit: u64,
}

impl Meter {
    /// `bytes` сведений в счёт `held`; сверх предела — `Limit`.
    pub(crate) fn hold(&mut self, bytes: usize) -> Result<(), Refusal> {
        self.room(bytes)?;
        self.held += bytes;
        Ok(())
    }

    /// Хватит ли остатка `held` на `bytes` (без счёта).
    pub(crate) fn room(&self, bytes: usize) -> Result<(), Refusal> {
        if self.held.saturating_add(bytes) > self.held_limit {
            return Err(Refusal::Limit {
                what: "held",
                limit: self.held_limit as u64,
            });
        }
        Ok(())
    }

    /// `bytes` программ или работы распаковки в счёт `programs`.
    pub(crate) fn work(&mut self, bytes: u64) -> Result<(), Refusal> {
        self.programs = self.programs.saturating_add(bytes);
        if self.programs > self.programs_limit {
            return Err(Refusal::Limit {
                what: "programs",
                limit: self.programs_limit,
            });
        }
        Ok(())
    }
}

/// Байт записи памяти выбора глифа (`State::picks`): пара и байт управления
/// таблицы.
const PICK_WEIGHT: usize = std::mem::size_of::<(u32, (Pick, Option<&'static str>))>() + 1;

/// Состояние шрифта на странице (не вытесняется: малое).
struct State {
    /// Держит `Arc`, чтобы адрес-ключ не достался другому шрифту.
    _font: Arc<Font>,
    info: Option<Info>,
    outcome: Result<Program, Refusal>,
    selector: Option<Selector>,
    /// Правила чтения gs и пункт стандарта, где выбор по стандарту иной (бриф S1-18,
    /// шаг 5): `None` — у CID-шрифтов (правила те же).
    gs: Option<(Selector, &'static str)>,
    untricked: bool,
    /// Выбор кода и пункт стандарта, если глиф gs другой.
    picks: HashMap<u32, (Pick, Option<&'static str>)>,
}

struct Slot<'l> {
    face: Face<'l>,
    /// Матрица символа и биты осей разрешения, при которых грань задана.
    size: Option<([i32; 4], [u64; 2])>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct GlyphKey {
    font: usize,
    gid: u32,
    char_tm: [i32; 4],
    /// Биты осей разрешения.
    res: [u64; 2],
}

/// Пункты `pdf.by_standard` выбора глифа (бриф S1-18, шаг 5; решение Ильи 2026-11-29
/// «стандарт сильнее gs»): глиф по стандарту не тот, что у gs.
const TRUETYPE_CLAUSE: &str = "TrueType glyph selection (ISO 32000-1 §9.6.6.4, Table 115)";
const TYPE1_CLAUSE: &str = "Type 1 encoding (ISO 32000-1 §9.6.6.1, §9.6.6.2, Table 111, Table 114)";
const SUBSTITUTE_CLAUSE: &str =
    "built-in encoding of a non-embedded Type 1 (ISO 32000-1 Table 111, Annex D)";

/// The fonts of one page render (R14).
pub struct Fonts<'d, 'l> {
    doc: &'d Document,
    library: &'l Library,
    limits: Limits,
    states: HashMap<usize, State>,
    faces: Lru<usize, Slot<'l>>,
    glyphs: Lru<GlyphKey, GlyphImage>,
    loads: u64,
    sizes: u64,
    meter: Meter,
    memo: info::Memo,
    last: Option<(usize, [i32; 4], [u64; 2])>,
    /// The peak of the program decompression buffer: the old and new capacity on growth (a Flate
    /// bomb, step 6 A8): `Spent::decode`.
    transient: usize,
    /// The standard clauses of the page's selected glyphs where the gs glyph is different.
    standard: BTreeSet<&'static str>,
}

/// Грань, открытая при чтении программы: в кеш без второй распаковки.
struct Opened<'l> {
    face: Face<'l>,
    len: usize,
    before: usize,
    /// Подтаблицы `cmap` файла у TrueType ([`sfnt::cmap_records`]).
    cmaps: Option<Vec<(u16, u16)>>,
}

/// Подтаблицы `cmap` файла — только у TrueType (правила §12.2).
fn cmaps_of(program: &Program, bytes: &[u8]) -> Option<Vec<(u16, u16)>> {
    (program.format == Format::TrueType)
        .then(|| sfnt::cmap_records(bytes))
        .flatten()
}

fn key_of(font: &Arc<Font>) -> usize {
    Arc::as_ptr(font) as *const () as usize
}

pub(crate) fn face_error(e: &ifpdf_freetype::Error) -> Refusal {
    match e.kind {
        ifpdf_freetype::ErrorKind::Limit => Refusal::Limit {
            what: "freetype",
            limit: 0,
        },
        _ => Refusal::GsOnly("FreeType face did not open"),
    }
}

impl<'d, 'l> Fonts<'d, 'l> {
    pub fn new(doc: &'d Document, library: &'l Library, limits: &Limits) -> Result<Self, Refusal> {
        Ok(Self {
            doc,
            library,
            limits: limits.clone(),
            states: HashMap::new(),
            faces: Lru::new(),
            glyphs: Lru::new(),
            loads: 0,
            transient: 0,
            sizes: 0,
            meter: Meter {
                held: 0,
                held_limit: limits.held,
                programs: 0,
                programs_limit: limits.programs,
            },
            memo: info::Memo::default(),
            last: None,
            standard: BTreeSet::new(),
        })
    }

    /// The standard clauses (`pdf.by_standard`, brief S1-18, step 5): the glyphs selected on the
    /// page whose gs glyph is different, one clause per rule kind.
    pub fn by_standard(&self) -> Vec<&'static str> {
        self.standard.iter().copied().collect()
    }

    /// The font program: the kind and the substitution (R5).
    pub fn program(&mut self, font: &Arc<Font>) -> Result<Program, Refusal> {
        self.state(font);
        let key = key_of(font);
        self.states
            .get(&key)
            .map(|s| s.outcome.clone())
            .unwrap_or(Err(Refusal::Broken("no font state")))
    }

    /// The `/BaseFont` of the font for warning texts: printable ASCII as is, other bytes as `#xx`;
    /// `None` means no information.
    pub fn base_font(&mut self, font: &Arc<Font>) -> Option<String> {
        self.state(font);
        let info = self.states.get(&key_of(font))?.info.as_ref()?;
        Some(escape(&Name::new(info.base_font.clone())))
    }

    /// The glyph width of a code from the program (R7, §13).
    pub fn metrics(&mut self, font: &Arc<Font>, code: u32) -> Result<Metrics, Refusal> {
        self.count_load()?;
        let program = self.program(font)?;
        let key = key_of(font);
        let pick = self.pick(font, code)?;
        let library = self.library;
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return Err(Refusal::Broken("no font face"));
        };
        // Ширина — `linearHoriAdvance` без хинтинга, от размера не зависит; размер
        // нужен грани только до первого глифа.
        if slot.size.is_none() {
            size_face(slot, METRICS_TM, Resolution::from(72))?;
        }
        let cid = state.info.as_ref().is_some_and(|i| i.cid.is_some());
        let flags = glyph::flags(program.format, cid) | ifpdf_freetype::LoadFlags::NO_HINTING;
        // LLP64: координаты глифа ширине не нужны — `linearHoriAdvance` с
        // `LINEAR_DESIGN` в единицах программы, без масштаба (`FT_Load_Glyph`,
        // `src/base/ftobjs.c` 2.15.0); размер проверен в `size_face`.
        let loaded = glyph::load(&mut slot.face, pick.gid, flags, &mut state.untricked, None)?;
        let _ = library;
        let (units, vertical) =
            loaded.map_or((0, 0), |l| (l.linear_advance, l.linear_vert_advance));
        let advance = match program.format {
            Format::TrueType => units as f64 * 1000.0 / f64::from(slot.face.units_per_em().max(1)),
            Format::Type1 | Format::Cff => {
                units as f64 * libm::hypot(program.matrix[0], program.matrix[1]) * 1000.0
            }
        };
        Ok(Metrics {
            units,
            vertical,
            advance,
        })
    }

    /// The matrix M = FD × CIDFont (the linear part xx, xy, yx, yy in `f32`) of the glyph of a code
    /// for a CIDFontType0 with a CFF program (`research/25` §25.1–25.2): FD is by the FDSelect of
    /// the glyph of CID `code` (Identity). `None` if it is not a CIDFontType0 or FDSelect is not
    /// readable.
    pub fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<[f32; 4]>, Refusal> {
        let program = self.program(font)?;
        let cff = self
            .states
            .get(&key_of(font))
            .and_then(|s| s.info.as_ref())
            .and_then(|i| i.cid.as_ref())
            .is_some_and(|c| !c.truetype);
        if !cff || program.format != Format::Cff {
            return Ok(None);
        }
        Ok(program.cid_widths.and_then(|w| w.of_cid(code)))
    }

    /// The glyph of a code with the 16.16 character matrix (§4.2, FreeType order: xx, xy, yx, yy)
    /// and the resolution `res` (per axis, [`Resolution`]): §4.3–§9.
    pub fn glyph_at(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        char_tm: [i32; 4],
        res: impl Into<Resolution>,
    ) -> Result<GlyphImage, Refusal> {
        let res = res.into();
        self.count_load()?;
        let program = self.program(font)?;
        let key = key_of(font);
        self.count_pair(key, char_tm, res)?;
        let pick = self.pick(font, code)?;
        if !pick.draw {
            return Ok(GlyphImage::Empty);
        }
        let gkey = GlyphKey {
            font: key,
            gid: pick.gid,
            char_tm,
            res: res.bits(),
        };
        if let Some(image) = self.glyphs.get(&gkey) {
            return Ok(image.clone());
        }
        let image = self.render(key, &program, pick.gid, char_tm, res)?;
        let weight = image.weight();
        let room = self.limits.cache.saturating_sub(self.faces.bytes());
        if weight <= room {
            self.glyphs.insert(gkey, image.clone(), weight);
            self.glyphs.shrink(room, None);
        }
        Ok(image)
    }

    /// The glyph of a code with the show matrix `show` = Trm × the CTM of the gs chain (`f32`):
    /// char_tm = FontMatrix × show, then char_tm × diag(f32(1/f32(rx/72)), f32(1/f32(ry/72))) by
    /// the chaining of `research/21` §1.4, 16.16 by §4.2, then [`Fonts::glyph_at`]. The 16.16
    /// overflow (an outline with diag(256), §4.2) is not measured (§18 item 6): `Later`.
    pub fn glyph(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        show: [f32; 6],
        res: impl Into<Resolution>,
    ) -> Result<GlyphImage, Refusal> {
        let res = res.into();
        let program = self.program(font)?;
        let char_tm = char_tm(program.matrix, show, res).ok_or(Refusal::Later(
            "16.16 overflow of the glyph matrix (outline with diag(256), not measured)",
        ))?;
        self.glyph_at(font, code, char_tm, res)
    }

    /// The glyph path for `Tr` 1, 2, 4–7 (§11.1): the outline of §8 at the same matrix at the
    /// **exact** origin `origin` (24.8 device, y down), without the threshold of §6.2; second-order
    /// curves per §8 item 4 from the glyph origin.
    pub fn charpath(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        show: [f32; 6],
        res: impl Into<Resolution>,
        origin: [i64; 2],
    ) -> Result<Vec<Seg>, Refusal> {
        let res = res.into();
        self.count_load()?;
        let program = self.program(font)?;
        let char_tm = char_tm(program.matrix, show, res).ok_or(Refusal::Later(
            "16.16 overflow of the glyph matrix (outline with diag(256), not measured)",
        ))?;
        let key = key_of(font);
        self.count_pair(key, char_tm, res)?;
        let pick = self.pick(font, code)?;
        if !pick.draw {
            return Ok(Vec::new());
        }
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return Err(Refusal::Broken("no font face"));
        };
        let scaled = size_face(slot, char_tm, res)?;
        let cid = state.info.as_ref().is_some_and(|i| i.cid.is_some());
        let flags = glyph::flags(program.format, cid);
        let guard = llp64_glyph(&slot.face, scaled);
        let loaded = glyph::load(
            &mut slot.face,
            pick.gid,
            flags,
            &mut state.untricked,
            Some(&guard),
        )?;
        if loaded.is_none() {
            return Ok(Vec::new());
        }
        let segments = slot.face.outline().map_err(|e| face_error(&e))?;
        // Насыщенное сложение: начало приходит насыщенным (ревью диффа S1-18, п. 4).
        let shift = |p: [i64; 2]| {
            [
                p[0].saturating_add(origin[0]),
                p[1].saturating_add(origin[1]),
            ]
        };
        Ok(glyph::outline(&segments)
            .into_iter()
            .map(|s| match s {
                Seg::Move(p) => Seg::Move(shift(p)),
                Seg::Line(p) => Seg::Line(shift(p)),
                Seg::Cubic(a, b, c) => Seg::Cubic(shift(a), shift(b), shift(c)),
            })
            .collect())
    }

    /// The glyph of a code by §12 without loading (for the A3 rules).
    #[doc(hidden)]
    pub fn pick_glyph(&mut self, font: &Arc<Font>, code: u32) -> Result<Pick, Refusal> {
        self.program(font)?;
        self.pick(font, code)
    }

    /// The glyph name of the program (for the A3 rules); `None` means no names.
    #[doc(hidden)]
    pub fn glyph_name(&mut self, font: &Arc<Font>, gid: u32) -> Option<String> {
        self.program(font).ok()?;
        let key = key_of(font);
        self.face(key).ok()?;
        self.faces.get(&key)?.face.glyph_name(gid).ok().flatten()
    }

    /// The page count.
    pub fn spent(&self) -> Spent {
        let ft = self.library.spent();
        let cache = self.faces.bytes() + self.glyphs.bytes();
        Spent {
            loads: self.loads,
            sizes: self.sizes,
            programs: self.meter.programs,
            opcodes: ft.opcodes,
            runs: ft.runs,
            memory: cache + ft.memory + self.meter.held,
            cache,
            decode: self.transient,
        }
    }

    /// The count `sizes` (R12): a change of the pair (font, character matrix, resolution axis bits)
    /// in page order, for `glyph_at` and `charpath` by one counter. The count is logical: it does
    /// not depend on the caches, and every real size change of a face (`size_face`) goes after such
    /// a pair change or after a face open, which `loads` counts.
    fn count_pair(
        &mut self,
        key: usize,
        char_tm: [i32; 4],
        res: Resolution,
    ) -> Result<(), Refusal> {
        let pair = (key, char_tm, res.bits());
        if self.last != Some(pair) {
            self.sizes += 1;
            if self.sizes > self.limits.sizes {
                return Err(Refusal::Limit {
                    what: "sizes",
                    limit: self.limits.sizes,
                });
            }
            self.last = Some(pair);
        }
        Ok(())
    }

    fn count_load(&mut self) -> Result<(), Refusal> {
        self.loads += 1;
        if self.loads > self.limits.loads {
            return Err(Refusal::Limit {
                what: "loads",
                limit: self.limits.loads,
            });
        }
        Ok(())
    }

    /// The font state: the information and the program outcome (once per font).
    fn state(&mut self, font: &Arc<Font>) {
        let key = key_of(font);
        if self.states.contains_key(&key) {
            return;
        }
        let (info, outcome, opened) = match self.read(font) {
            Ok((info, program, opened)) => (Some(info), Ok(program), Some(opened)),
            Err((info, refusal)) => (info, Err(refusal), None),
        };
        self.states.insert(
            key,
            State {
                _font: Arc::clone(font),
                info,
                outcome,
                selector: None,
                gs: None,
                untricked: false,
                picks: HashMap::new(),
            },
        );
        if let Some(opened) = opened
            && let Some(Ok(program)) = self.states.get(&key).map(|s| s.outcome.clone())
        {
            // Отказ здесь (нет сведений) повторится при первом обращении к грани.
            let _ = self.install(key, &program, opened);
            if matches!(program.how, Some(Substitute::Flags(_))) {
                self.fit(font, key);
            }
        }
    }

    /// Width fitting of the substitution by flags (`research/25` §15.1 item 6; brief S1-41, R6):
    /// over the codes 96…122 inside FirstChar…LastChar, the nonzero `/Widths` of the glyphs that
    /// exist in the substituted font (the glyph by the gs rules, without a page selection entry),
    /// ww is their sum, fw is the sum of the font's glyph widths (thousandths); 0 < ww/fw < 1 means
    /// FontMatrix × ww/fw on both axes, the shifts by `/Widths`; ww ≤ 0 means no fitting (ww = 0 as
    /// gs, a measurement of the diff review of part 1, M1). A face error means no fitting (the
    /// glyphs of the same font will give a refusal on show).
    fn fit(&mut self, font: &Arc<Font>, key: usize) {
        if self.limits.no_fit {
            return;
        }
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return;
        };
        let Some(selector) = state
            .gs
            .as_ref()
            .map(|(gs, _)| gs)
            .or(state.selector.as_ref())
        else {
            return;
        };
        if slot.size.is_none() && size_face(slot, METRICS_TM, Resolution::from(72)).is_err() {
            return;
        }
        selector.apply(&mut slot.face);
        let upem = f64::from(slot.face.units_per_em().max(1));
        let flags = glyph::flags(Format::TrueType, false) | ifpdf_freetype::LoadFlags::NO_HINTING;
        let (mut ww, mut fw) = (0.0f64, 0.0f64);
        for code in 96u32..=122 {
            let Some(w) = font.listed_width(code).filter(|w| *w != 0.0) else {
                continue;
            };
            let Ok((pick, _)) = selector.pick(&mut slot.face, code, Hint::default()) else {
                continue;
            };
            if pick.gid == 0 {
                continue;
            }
            let Ok(Some(loaded)) =
                glyph::load(&mut slot.face, pick.gid, flags, &mut state.untricked, None)
            else {
                continue;
            };
            ww += w;
            fw += loaded.linear_advance as f64 * 1000.0 / upem;
        }
        if let Some(sel) = state.selector.as_ref() {
            sel.apply(&mut slot.face);
        }
        let k = ww / fw;
        if fw > 0.0
            && k > 0.0
            && k < 1.0
            && let Ok(program) = &mut state.outcome
        {
            program.matrix = [k, 0.0, 0.0, k, 0.0, 0.0];
            program.fit = Some(k);
        }
    }

    #[allow(clippy::type_complexity, clippy::result_large_err)]
    fn read(
        &mut self,
        font: &Arc<Font>,
    ) -> Result<(Info, Program, Opened<'l>), (Option<Info>, Refusal)> {
        match font.kind {
            FontKind::Type3 => return Err((None, Refusal::Later("Type 3 is not a program"))),
            // Невстроенный MMType1 — «R8+», как прежде; встроенный — как Type 1 (бриф
            // S1-34, Р4; ISO 32000-1 §9.6.2.3: программа — обычный Type 1; у gs так же,
            // замер Ш0.3).
            FontKind::MMType1 if !font.embedded => return Err((None, Refusal::Later("MMType1"))),
            _ => {}
        }
        let budget = self.limits.freetype.program_bytes;
        let info = info::read(
            self.doc,
            &font.value,
            budget,
            &mut self.memo,
            &mut self.meter,
        )
        .map_err(|r| (None, r))?;
        if let Some(why) = font.cmap_refusal() {
            return Err((Some(info), Refusal::CMap(why.to_string())));
        }
        let (bytes, program) = match self.bytes_of(&info, font.substitute) {
            Ok(v) => v,
            Err(r) => return Err((Some(info), r)),
        };
        // Мастера во встроенной программе MMType1 нарушают §9.6.2.3: gs рисует молча, а
        // повторить его мы не умеем — отказ «R8+» (Р4, правило четырёх случаев).
        if matches!(font.kind, FontKind::MMType1) && program.masters {
            return Err((
                Some(info),
                Refusal::Later("MMType1 (masters in the program)"),
            ));
        }
        // Матрицы ширины `/W` (до 64 Ки CID) — в счёт `held`, раз на шрифт.
        let widths = program.cid_widths.as_ref().map_or(0, |w| w.weight());
        if let Err(r) = self.meter.hold(widths) {
            return Err((Some(info), r));
        }
        // Открытие: программа прошла границы, а FreeType её не открывает — «gs рисует,
        // мы нет» (Р5). Открытая грань идёт в кеш (`install`) без второй распаковки.
        let before = self.library.memory();
        let len = bytes.len();
        let cmaps = cmaps_of(&program, &bytes);
        match Face::new(self.library, bytes) {
            Ok(face) => Ok((
                info,
                program,
                Opened {
                    face,
                    len,
                    before,
                    cmaps,
                },
            )),
            Err(e) => Err((Some(info), face_error(&e))),
        }
    }

    /// The count of the program bytes of a page (`Limits::programs`).
    fn count_program(&mut self, bytes: usize) -> Result<(), Refusal> {
        self.meter.work(bytes as u64)
    }

    /// The program bytes for FreeType and its description (a substitution by the map). Each call is
    /// counted into `programs`: the first open and the repeats after a face is evicted.
    fn bytes_of(
        &mut self,
        info: &Info,
        substitute: Option<Substitute>,
    ) -> Result<(Arc<[u8]>, Program), Refusal> {
        let budget = self.limits.freetype.program_bytes;
        match &info.program {
            Some((stream, key)) => {
                let (data, peak) = info::decode(self.doc, stream, budget);
                self.transient = self.transient.max(peak);
                let data = data?;
                self.count_program(data.len())?;
                if data.len() > budget {
                    return Err(Refusal::Limit {
                        what: "program_bytes",
                        limit: budget as u64,
                    });
                }
                let p = program::prepare(&data, *key).map_err(Refusal::from_fault)?;
                Ok((
                    p.bytes,
                    Program {
                        format: p.format,
                        matrix: p.matrix,
                        cid: p.cid,
                        substitute: None,
                        how: None,
                        fit: None,
                        mismatch: p.mismatch,
                        cid_widths: p.widths,
                        masters: p.masters,
                    },
                ))
            }
            // Невстроенный CID-шрифт — PDFE CJK Sans (бриф S1-41, Р7, решение 2026-12-01).
            None if info.cid.is_some() => {
                let bytes = cjk::bytes().map_err(|_| Refusal::Broken("PDFE CJK Sans blob"))?;
                self.count_program(bytes.len())?;
                Ok((
                    bytes,
                    Program {
                        format: Format::TrueType,
                        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                        cid: false,
                        substitute: Some(cjk::FILE),
                        how: Some(Substitute::Cjk),
                        fit: None,
                        mismatch: false,
                        cid_widths: None,
                        masters: false,
                    },
                ))
            }
            // Подстановка — та же функция, что у сведений (бриф S1-41, Р12).
            None => match substitute
                .or_else(|| {
                    Some(ifpdf_content::substitute::choose(
                        &info.base_font,
                        info.flags,
                    ))
                })
                .and_then(|chosen| Some((chosen.file().and_then(fontmap::bytes)?, chosen)))
            {
                Some(((file, bytes), chosen)) => {
                    self.count_program(bytes.len())?;
                    // Symbol, ZapfDingbats — программа Type 1 со встроенной кодировкой
                    // D.5, D.6, у ZapfDingbats ещё коды 128–141 AFM (S1-74 П3; бриф S1-74,
                    // Р3): глиф — ветка программ PS; байты и FontMatrix — как у встроенного
                    // Type 1 (`program::prepare`, §4.1, §13).
                    let (bytes, format, matrix) = match chosen {
                        Substitute::Symbolic(_) => {
                            let p = program::prepare(bytes, Key::FontFile)
                                .map_err(Refusal::from_fault)?;
                            (p.bytes, p.format, p.matrix)
                        }
                        _ => (
                            Arc::from(bytes),
                            Format::TrueType,
                            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                        ),
                    };
                    Ok((
                        bytes,
                        Program {
                            format,
                            matrix,
                            cid: false,
                            substitute: Some(file),
                            how: Some(chosen),
                            fit: None,
                            mismatch: false,
                            cid_widths: None,
                            masters: false,
                        },
                    ))
                }
                None => Err(Refusal::Unmapped(Name::new(info.base_font.clone()))),
            },
        }
    }

    /// The font face in the cache (open again after eviction).
    fn face(&mut self, key: usize) -> Result<(), Refusal> {
        if self.faces.contains(&key) {
            return Ok(());
        }
        let (info, substitute) = self
            .states
            .get(&key)
            .and_then(|s| Some((s.info.clone()?, s._font.substitute)))
            .ok_or(Refusal::Broken("no font information"))?;
        let (bytes, program) = self.bytes_of(&info, substitute)?;
        let before = self.library.memory();
        let len = bytes.len();
        let cmaps = cmaps_of(&program, &bytes);
        let face = Face::new(self.library, bytes).map_err(|e| face_error(&e))?;
        self.install(
            key,
            &program,
            Opened {
                face,
                len,
                before,
                cmaps,
            },
        )
    }

    /// An open face into the cache: removing tricky, the selection rules, evicting the old.
    fn install(
        &mut self,
        key: usize,
        program: &Program,
        opened: Opened<'l>,
    ) -> Result<(), Refusal> {
        let Opened {
            mut face,
            len,
            before,
            cmaps,
        } = opened;
        let state = self
            .states
            .get_mut(&key)
            .ok_or(Refusal::Broken("no font state"))?;
        let info = state
            .info
            .clone()
            .ok_or(Refusal::Broken("no font information"))?;
        if state.untricked {
            face.untrick();
        }
        match &state.selector {
            Some(sel) => sel.apply(&mut face),
            None => {
                let truetype = program.format == Format::TrueType;
                // Правила gs — первыми: cmap грани выбирают правила стандарта, последними.
                let gs = info.cid.is_none().then(|| {
                    // Подстановка Type 1 (Symbol, ZapfDingbats) — тот же пункт при любом
                    // `/Subtype` (бриф S1-74, Р3).
                    let symbolic = matches!(program.how, Some(Substitute::Symbolic(_)));
                    let clause = if info.program.is_none() && (info.type1 || symbolic) {
                        SUBSTITUTE_CLAUSE
                    } else if truetype {
                        TRUETYPE_CLAUSE
                    } else {
                        TYPE1_CLAUSE
                    };
                    let gs = Selector::new(&info, &mut face, truetype, cmaps.as_deref(), true);
                    (gs, clause)
                });
                let mut selector =
                    Selector::new(&info, &mut face, truetype, cmaps.as_deref(), false);
                if self.limits.no_cid_table {
                    selector.drop_cid_table();
                }
                // Правила выбора — раз на шрифт, в счёт `held` (ревью диффа, п. 1).
                let weight = selector.weight() + gs.as_ref().map_or(0, |(gs, _)| gs.weight());
                self.meter.hold(weight)?;
                state.selector = Some(selector);
                state.gs = gs;
            }
        }
        let weight = len + self.library.memory().saturating_sub(before);
        self.faces.insert(key, Slot { face, size: None }, weight);
        self.faces.shrink(self.limits.cache, Some(&key));
        let room = self.limits.cache.saturating_sub(self.faces.bytes());
        self.glyphs.shrink(room, None);
        Ok(())
    }

    /// The glyph of a code (§12), with the memory by code.
    fn pick(&mut self, font: &Arc<Font>, code: u32) -> Result<Pick, Refusal> {
        self.pick_with(font, code, None)
    }

    /// The code of a CID font string before the show (brief S1-41, R2, R7): the CID glyph is
    /// selected by the code `raw` of length `len` (the substitution `/ToUnicode`, the notdef entry
    /// of a CID without a glyph) and remembered to the end of the page: as in gs, the CID glyph
    /// holds by the first code (measurement, `measurements.md`, 'Step 3.2'). `true` means the
    /// substitution glyph is empty (`.notdef` or the empty glyphs 1…[`cjk::PAD`]).
    pub fn cid_code(
        &mut self,
        font: &Arc<Font>,
        cid: u32,
        raw: u64,
        len: u8,
    ) -> Result<bool, Refusal> {
        let program = self.program(font)?;
        let pick = self.pick_with(font, cid, Some((raw, len)))?;
        Ok(program.how == Some(Substitute::Cjk)
            && (!pick.draw || (1..=cjk::PAD).contains(&pick.gid)))
    }

    fn pick_with(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        raw: Option<(u64, u8)>,
    ) -> Result<Pick, Refusal> {
        let key = key_of(font);
        self.face(key)?;
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return Err(Refusal::Broken("no font face"));
        };
        if let Some(&(pick, clause)) = state.picks.get(&code) {
            if let Some(clause) = clause {
                self.standard.insert(clause);
            }
            return Ok(pick);
        }
        let selector = state
            .selector
            .as_ref()
            .ok_or(Refusal::Broken("no selection rules"))?;
        let hint = Hint {
            raw,
            notdef: raw.and_then(|(raw, len)| font.notdef_cid(raw, len)),
        };
        let (pick, differs) = selector.pick(&mut slot.face, code, hint)?;
        // Глиф gs — по правилам gs на той же грани, затем cmap стандарта обратно. Предел
        // FreeType — ошибка; прочий отказ gs — глиф другой.
        let clause = match &state.gs {
            _ if differs => Some(CID_NOTDEF_CLAUSE),
            Some((gs, clause)) => {
                gs.apply(&mut slot.face);
                let theirs = gs.pick(&mut slot.face, code, Hint::default());
                selector.apply(&mut slot.face);
                match theirs {
                    Ok((theirs, _)) if theirs == pick => None,
                    Err(limit @ Refusal::Limit { .. }) => return Err(limit),
                    _ => Some(*clause),
                }
            }
            None => None,
        };
        if let Some(clause) = clause {
            self.standard.insert(clause);
        }
        // Память выбора — в счёт `held` по росту таблицы (ревью диффа, п. 9).
        let before = state.picks.capacity();
        state.picks.insert(code, (pick, clause));
        let grown = state.picks.capacity().saturating_sub(before);
        self.meter.hold(grown * PICK_WEIGHT)?;
        Ok(pick)
    }

    fn render(
        &mut self,
        key: usize,
        program: &Program,
        gid: u32,
        char_tm: [i32; 4],
        res: Resolution,
    ) -> Result<GlyphImage, Refusal> {
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return Err(Refusal::Broken("no font face"));
        };
        let m = char_tm.map(i64::from);
        let scaled = size_face(slot, char_tm, res)?;
        let cid = state.info.as_ref().is_some_and(|i| i.cid.is_some());
        let flags = glyph::flags(program.format, cid);
        let guard = llp64_glyph(&slot.face, scaled);
        let Some(loaded) = glyph::load(
            &mut slot.face,
            gid,
            flags,
            &mut state.untricked,
            Some(&guard),
        )?
        else {
            return Ok(GlyphImage::Empty);
        };
        if !scale::is_bitmap(loaded.cbox, res) {
            let segments = slot.face.outline().map_err(|e| face_error(&e))?;
            return Ok(GlyphImage::Outline(glyph::outline(&segments)));
        }
        let cdim = cdim(&slot.face, &loaded, &scaled, m, res, cid || program.cid);
        let bitmap = slot
            .face
            .render_mono(glyph::ppem(program.format))
            .map_err(|e| face_error(&e))?;
        Ok(GlyphImage::Bitmap(GlyphBitmap {
            x: bitmap.left,
            y: -bitmap.top,
            width: bitmap.width,
            rows: bitmap.rows,
            pitch: bitmap.pitch,
            bits: bitmap.bits,
            cached: would_cache(cdim, res),
        }))
    }
}

/// Матрица символа для ширин (`metrics`): 100 pt при 72 dpi; ширина от неё не
/// зависит (`linearHoriAdvance`, `LINEAR_DESIGN`, без хинтинга). Не 1000 pt: у Type 1
/// и CFF грань с единичной FontMatrix (upem 1) при разложении §4.3 упирается в
/// 512 px, и масштаб FreeType 32 768·65 536 = 2³¹ на LLP64 не влезает в `FT_Long` —
/// ширины из программы отказывали бы на Windows (CI 46187696178).
pub(crate) const METRICS_TM: [i32; 4] = [100 << 16, 0, 0, 100 << 16];

/// Размер и матрица грани по матрице символа (§4.3) — единственное место
/// `FT_Set_Char_Size` и `FT_Set_Transform`; FreeType зовётся только при настоящей
/// смене (`slot.size`).
fn size_face(
    slot: &mut Slot<'_>,
    char_tm: [i32; 4],
    res: Resolution,
) -> Result<scale::Scaled, Refusal> {
    let scaled = scale::decompose(char_tm.map(i64::from), res, slot.face.units_per_em());
    llp64_size(
        ifpdf_freetype::long_bits(),
        &scaled,
        slot.face.units_per_em(),
    )?;
    if slot.size != Some((char_tm, res.bits())) {
        slot.face
            .set_size(scaled.size, scaled.size, scaled.xr, scaled.yr)
            .map_err(|e| face_error(&e))?;
        slot.face.set_transform(scaled.matrix);
        slot.size = Some((char_tm, res.bits()));
    }
    Ok(scaled)
}

/// Отказ на LLP64 (`FT_Long` `bits` бит), где FreeType разошёлся бы с 64-битным уже на
/// размере ([`scale::llp64_size_overflow`]; ревью диффа S1-18): страница не рисуется
/// молча иначе, чем на Linux и macOS (принцип 5). Координаты глифа проверяет
/// [`glyph::Llp64`] перед загрузкой.
pub(crate) fn llp64_size(bits: u32, scaled: &scale::Scaled, upem: u16) -> Result<(), Refusal> {
    if bits == 32 && scale::llp64_size_overflow(scaled, upem) {
        return Err(glyph::llp64_refusal());
    }
    Ok(())
}

/// Проверка глифа на LLP64 при размере `scaled` грани `face` ([`glyph::Llp64`]).
fn llp64_glyph(face: &Face<'_>, scaled: scale::Scaled) -> glyph::Llp64 {
    glyph::Llp64 {
        bits: ifpdf_freetype::long_bits(),
        scaled,
        upem: face.units_per_em(),
    }
}

/// The 16.16 FreeType character matrix (xx, xy, yx, yy) from the program's FontMatrix and the show
/// matrix (§4.1–§4.2): the products are `ifpdf_content::Matrix` (the chaining of `research/21`
/// §1.4), rounded away from zero; `None` means an int32 overflow.
pub fn char_tm(
    font_matrix: [f64; 6],
    show: [f32; 6],
    res: impl Into<Resolution>,
) -> Option<[i32; 4]> {
    use ifpdf_content::Matrix;
    let show = Matrix::read(show.map(f64::from), show.map(f64::from));
    // Деление на разрешение — обращением во float32 матрицы R = diag(f32(rx/72),
    // f32(ry/72)): множители f32(1/f32(r/72)), а не 72/r в double (`research/25` §4.1,
    // §21.3, §23 п. 5; на шаге кегля перед скачком ширины рамки через 64·j —
    // Р-M-150-bitmap). Ось меньше 1 (и не число) — как 1.
    let [inv_x, inv_y] = res.into().0.map(|r| {
        let axis = (r.max(1.0) / 72.0) as f32;
        f64::from((1.0 / f64::from(axis)) as f32)
    });
    let scale = Matrix::new(font_matrix)
        .then(&show)
        .then(&Matrix::new([inv_x, 0.0, 0.0, inv_y, 0.0, 0.0]));
    let [xx, xy, yx, yy, _, _] = scale.gs.map(f64::from);
    let fix = |v: f64| {
        let f = v * 65536.0;
        let r = if f >= 0.0 {
            (f + 0.5).trunc()
        } else {
            (f - 0.5).trunc()
        };
        (r.is_finite() && r >= f64::from(i32::MIN) && r <= f64::from(i32::MAX)).then_some(r as i32)
    };
    // m = [R(xx), −R(xy), R(yx), −R(yy)]; FreeType: xx = m0, xy = m2, yx = m1, yy = m3.
    let (m0, m1, m2, m3) = (
        fix(xx)?,
        fix(xy)?.checked_neg()?,
        fix(yx)?,
        fix(yy)?.checked_neg()?,
    );
    Some([m0, m2, m1, m3])
}

/// Рамка глифа в пикселях для решения кэша (§9): рамка самого глифа из метрик FreeType в
/// единицах программы (§5.1: v·upem·72/(размер·разрешение)), объединённая с
/// FontBBox (у CID — без объединения), через матрицу символа.
fn cdim(
    face: &Face<'_>,
    loaded: &ifpdf_freetype::Loaded,
    scaled: &scale::Scaled,
    m: [i64; 4],
    res: Resolution,
    cid: bool,
) -> [f64; 2] {
    let upem = f64::from(face.units_per_em().max(1));
    let size = scaled.size.max(1) as f64;
    let to_units = |v: i64, res: u32| v as f64 * upem * 72.0 / (size * f64::from(res.max(1)));
    let mt = &loaded.metrics;
    let mut b = [
        to_units(mt.hori_bearing_x, scaled.xr),
        to_units(mt.hori_bearing_y - mt.height, scaled.yr),
        to_units(mt.hori_bearing_x + mt.width, scaled.xr),
        to_units(mt.hori_bearing_y, scaled.yr),
    ];
    if !cid {
        let f = face.bbox().map(|v| v as f64);
        b = [
            b[0].min(f[0]),
            b[1].min(f[1]),
            b[2].max(f[2]),
            b[3].max(f[3]),
        ];
    }
    // m = char_tm × R⁻¹ (§4.1): строка x' — по rx, строка y' — по ry.
    let [kx, ky] = res.0.map(|r| r / 72.0 / 65536.0 / upem);
    let [xx, xy, yx, yy] = [
        m[0] as f64 * kx,
        m[1] as f64 * kx,
        m[2] as f64 * ky,
        m[3] as f64 * ky,
    ];
    let corners = [[b[0], b[1]], [b[0], b[3]], [b[2], b[1]], [b[2], b[3]]];
    let pts = corners.map(|[x, y]| [xx * x + xy * y, yx * x + yy * y]);
    let ext = |axis: fn(&[f64; 2]) -> f64| {
        let lo = pts.iter().map(axis).fold(f64::INFINITY, f64::min);
        let hi = pts.iter().map(axis).fold(f64::NEG_INFINITY, f64::max);
        hi - lo
    };
    [ext(|p| p[0]), ext(|p| p[1])]
}

/// Пути корпуса для сверки A5 (шаг 2): признаки программы без рендера.
#[doc(hidden)]
pub mod probe {
    use crate::program::Key;
    use crate::{cff, sfnt};

    /// `tt-nocmap` — TrueType без `cmap`; `cid-cff` — CID-keyed CFF без
    /// FontMatrix в Top DICT; `type1c-2048` — CFF с FontMatrix 1/2048.
    pub fn path(data: &[u8], key: Key) -> Option<&'static str> {
        match key {
            Key::FontFile2 => {
                sfnt::check_truetype(data).ok()?;
                sfnt::table(data, b"cmap")
                    .ok()?
                    .is_none()
                    .then_some("tt-nocmap")
            }
            Key::FontFile3CidType0C | Key::FontFile3Type1C | Key::FontFile3 => {
                let p = cff::parse(data).ok()?;
                let ros = p.entries.iter().any(|e| e.op == 1230);
                let matrix = p.entries.iter().find(|e| e.op == 1207);
                match (ros, matrix) {
                    (true, None) => Some("cid-cff"),
                    (false, Some(m)) => {
                        let v: Vec<f64> = m.operands.iter().map(|o| o.value).collect();
                        let k = 1.0 / 2048.0;
                        let near = |x: f64| (x - k).abs() < 1e-12;
                        matches!(v.as_slice(), [a, 0.0, 0.0, d, _, _] if near(*a) && near(*d))
                            .then_some("type1c-2048")
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// CID CID-keyed CFF по charset (без CID 0).
    pub fn cids(data: &[u8]) -> Vec<u32> {
        cff::cids(data).unwrap_or_default()
    }

    /// FontMatrix CFF (голого или в обёртке OpenType) для сухого прогона корпуса (ревью
    /// диффа S1-18 шага 6, п. 1): есть ли ROS, FontMatrix верхнего словаря и по FD —
    /// `None` — записи нет, `Some(None)` — битая. Не CFF или битый — `None`.
    #[allow(clippy::type_complexity)]
    pub fn font_matrices(
        data: &[u8],
    ) -> Option<(
        bool,
        Option<Option<[f64; 6]>>,
        Vec<Option<Option<[f64; 6]>>>,
    )> {
        if data.starts_with(b"OTTO") {
            return cff::font_matrices(&sfnt::extract_cff(data).ok()?).ok();
        }
        cff::font_matrices(data).ok()
    }
}

#[cfg(test)]
mod tests;
