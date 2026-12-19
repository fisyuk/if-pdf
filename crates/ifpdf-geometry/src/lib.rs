//! The painted geometry of a PDF page, without drawing: the paths painted in one ink, the edges of
//! what is painted in a region of the page, and the raw tree of the page's `/PieceInfo` (ISO
//! 32000-2, 14.5). Every point is in the page's default user space, in points (ISO 32000-2,
//! 8.3.2.3): the space of `/MediaBox`, before `/UserUnit` and `/Rotate`.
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

mod boolean;
mod clip;
mod cut;
mod edges;
mod flat;
mod index;
mod ink;
mod inks;
mod merge;
mod oc;
mod piece;
mod region;
mod store;
mod walk;

use std::fmt;
use std::sync::Arc;

use ifpdf_content::{Feature, Interpreter, Outcome};
use ifpdf_model::{Document, LayerChoiceError, Page};

pub use ifpdf_model::{LayerChoice, Warning};

use store::Stored;

/// What [`PageGeometry::new`] walks.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// The appearances of annotations as a print shows them, as `ifpdf_render::Options::annotations`.
    /// `true`.
    pub annotations: bool,
    /// The layers [`Object::visible`] follows. Every optional content is walked, whatever its state.
    pub layers: LayerChoice,
    pub limits: Limits,
    /// The cancel flag: once set, the call returns [`Error::Cancelled`].
    pub cancel: ifpdf_host::Cancel,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            annotations: true,
            layers: LayerChoice::default(),
            limits: Limits::default(),
            cancel: ifpdf_host::Cancel::new(),
        }
    }
}

/// The limits of the walk and of the queries, inclusive.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// The limits of the content interpreter, as `ifpdf_render::Options::content`.
    pub content: ifpdf_content::Limits,
    /// The painted objects of a page, 2^22.
    pub objects: u32,
    /// The points a prepared page stores, 2^24: the control points of paths, clips and glyph
    /// outlines, and the entries of the interned ink and optional content lists.
    pub points: u64,
    /// The points flattening makes for one [`PageGeometry::ink`] call or one hit of
    /// [`PageGeometry::edges`], 2^25.
    pub flattened: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            content: ifpdf_content::Limits::default(),
            objects: 1 << 22,
            points: 1 << 24,
            flattened: 1 << 25,
        }
    }
}

/// A painted object of a page ([`PageGeometry::objects`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    /// The paint order: the position in [`PageGeometry::objects`].
    pub index: u32,
    pub kind: Kind,
    /// What the fill paints; `None`: not filled.
    pub fill: Option<Paint>,
    /// What the stroke paints; `None`: not stroked.
    pub stroke: Option<Paint>,
    /// The optional content memberships in effect, outermost first: one shared list per distinct
    /// list of the page.
    pub oc: Arc<[OcEntry]>,
    /// Shown under [`Options::layers`]: every entry of `oc` is visible.
    pub visible: bool,
    /// Painted by a glyph procedure of a Type 3 font.
    pub in_glyph: bool,
    /// The box of the object in default user space, `[x0, y0, x1, y1]`, the clip applied: what a
    /// region must meet to hold an edge of it. Empty (`x0 > x1`) when the clip leaves nothing.
    pub bounds: [f64; 4],
}

/// The kind of a painted object.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// A path filled, stroked or both.
    Path,
    /// The glyphs of one text show (`Tj`, `TJ`, `'`, `"`), filled, stroked or both.
    Text,
    Image,
    /// An image mask (`/ImageMask true`): the fill colour through the mask.
    ImageMask,
    /// `sh` (ISO 32000-2, 8.7.4.2).
    Shading,
    /// A form XObject at an executed `Do`: its `/BBox`; its content gives objects of its own.
    Form,
}

/// What a part (fill or stroke) of an object paints.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Paint {
    /// The inks, in the order of the colour space's components; one shared list per distinct list.
    pub inks: Arc<[Ink]>,
    /// The colour is converted to the process inks (RGB, Lab, ICC-based and others), not painted
    /// in inks of its own.
    pub converted: bool,
    /// A pattern paints the part.
    pub pattern: Option<PatternKind>,
}

/// An ink of a paint.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Ink {
    /// The colourant name, `#xx` decoded; process inks as `Cyan`, `Magenta`, `Yellow`, `Black`.
    pub name: Vec<u8>,
    /// The tint, 0 to 1; `None`: it varies (an image, a shading, a pattern).
    pub tint: Option<f32>,
}

/// The kind of a pattern that paints a part.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PatternKind {
    /// A tiling pattern of `/PaintType 2`: the colour is given with the pattern.
    Uncoloured,
    /// A tiling pattern of `/PaintType 1`: the cell's paints give the inks.
    Coloured,
    Shading,
}

/// An optional content membership of an object (ISO 32000-2, 8.11.2).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum OcEntry {
    /// An optional content group: its object (`[0, 0]` for a direct dictionary) and `/Name`.
    Group { object: [u32; 2], name: String },
    /// An optional content membership dictionary: its object (`None` for a direct one) and the
    /// groups of its `/OCGs`.
    Membership {
        object: Option<[u32; 2]>,
        groups: Vec<([u32; 2], String)>,
    },
}

/// Why a call gives no answer.
#[non_exhaustive]
#[derive(Debug)]
pub enum Error {
    /// `geometry.cancelled`.
    Cancelled,
    /// `geometry.limit`: nothing of the answer is returned.
    Limit { what: String, need: u64, limit: u64 },
    /// `geometry.options`: an option out of its range, or a layer of [`LayerChoice::States`] not
    /// in the catalog `/OCGs`.
    Options(String),
    /// The code of the document model (`pdf.*`).
    Pdf(ifpdf_model::Error),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Error::Cancelled => "geometry.cancelled",
            Error::Limit { .. } => "geometry.limit",
            Error::Options(_) => "geometry.options",
            Error::Pdf(error) => error.kind.code(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Cancelled => f.write_str("the geometry call is cancelled"),
            Error::Limit { what, need, limit } => {
                write!(f, "{what}: {need} needed, the limit is {limit}")
            }
            Error::Options(text) => f.write_str(text),
            Error::Pdf(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<ifpdf_model::Error> for Error {
    fn from(error: ifpdf_model::Error) -> Error {
        Error::Pdf(error)
    }
}

/// A polyline in default user space, in points.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Ring {
    pub points: Vec<[f64; 2]>,
    /// The last point joins the first (which is not repeated).
    pub closed: bool,
}

/// An area: an outer ring (counter-clockwise) and its holes (clockwise), every ring closed.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub outer: Ring,
    pub holes: Vec<Ring>,
}

/// The paths painted in one ink ([`PageGeometry::ink`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct InkPaths {
    /// The paths whose fill or stroke reaches the ink, in paint order.
    pub paths: Vec<InkPath>,
    /// The other objects that reach the ink, in paint order: text, images, image masks, shadings,
    /// pattern fills, the paints of Type 3 glyphs; their kind, bounds and groups are on their
    /// [`Object`].
    pub apart: Vec<Apart>,
    /// The tolerance the curves were flattened to, in points: the one asked, or the page's floor.
    pub tolerance: f64,
    /// `geometry.tolerance`: the tolerance was raised, or a curve was flattened coarser.
    pub warnings: Vec<Warning>,
}

/// A path that paints the ink.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct InkPath {
    /// Its index in [`PageGeometry::objects`].
    pub object: u32,
    /// The fill area within the clip, when the fill reaches the ink.
    pub area: Vec<Shape>,
    /// The stroke's path within the clip, when the stroke reaches the ink: a closed subpath kept
    /// whole is a closed ring, the parts of a cut one are open.
    pub lines: Vec<Ring>,
}

/// An object other than a path that reaches the ink.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Apart {
    /// Its index in [`PageGeometry::objects`].
    pub object: u32,
}

/// The work of an [`PageGeometry::edges`] query after which it gives up ([`Query::budget`]): the
/// candidates of the page's index, the points flattened, fed to the polygon operations and made
/// by them, the stroker's segments and the stroke marks' contour points. Twice the largest work
/// of a query of the brief's dense page (T8: 115 662), rounded up to a power of two: 2^18.
pub const DEFAULT_BUDGET: u64 = 1 << 18;

/// What [`PageGeometry::edges`] asks.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    /// [`Region::Page`] by default.
    pub region: Region,
    /// The flattening tolerance in points; 0.1 by default.
    pub tolerance: f64,
    /// [`StrokeAs::Outline`] by default.
    pub strokes: StrokeAs,
    /// The work after which the query gives up ([`Answer::GaveUp`]): the stroker and the
    /// flattening of a hit stop at the budget left. `None`: no bound but the limits.
    /// [`DEFAULT_BUDGET`] by default.
    pub budget: Option<u64>,
    /// The cancel flag, polled every 4 096 work units: once set, [`Error::Cancelled`].
    pub cancel: ifpdf_host::Cancel,
}

impl Default for Query {
    fn default() -> Query {
        Query {
            region: Region::Page,
            tolerance: 0.1,
            strokes: StrokeAs::Outline,
            budget: Some(DEFAULT_BUDGET),
            cancel: ifpdf_host::Cancel::new(),
        }
    }
}

/// The region of a query, in default user space.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Region {
    /// The closed disc of `radius` points around `center`.
    Circle { center: [f64; 2], radius: f64 },
    /// `[x0, y0, x1, y1]`, half-open: `x0 <= x < x1`, `y0 <= y < y1`, so an edge on the line two
    /// tiles share belongs to one of them.
    Rect([f64; 4]),
    /// The whole page: `/MediaBox` grown by its larger side on each side.
    Page,
}

/// How a stroke gives its edges.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StrokeAs {
    /// The boundary of the painted stroke: width, joins, caps and dashes as the renderer paints
    /// them.
    #[default]
    Outline,
    /// The centre line: the path itself.
    Path,
}

/// The edges of one part of one object within the region ([`PageGeometry::edges`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Hit<'a> {
    pub object: &'a Object,
    pub part: Part,
    pub edges: Vec<Edge>,
    /// The tolerance of the edges in points: the query's, or a large stroke's own (coarser) one.
    pub tolerance: f64,
}

/// The part of an object a [`Hit`] gives.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Part {
    /// The boundary of the fill area (text: of its glyphs' union).
    Fill,
    /// The stroke's outline or path ([`StrokeAs`]).
    Stroke,
    /// Images, shadings and forms: their clipped bounds.
    Bounds,
}

/// An edge in default user space, in points.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum Edge {
    /// A polyline; `closed`: a ring the region left whole.
    Line { points: Vec<[f64; 2]>, closed: bool },
    /// A subpath of the object's own, unchanged by the clip, the fill rule and the region: its
    /// cubics (a line as the cubic with control points at its thirds) from `start`.
    Curves {
        start: [f64; 2],
        segments: Vec<[[f64; 2]; 3]>,
        closed: bool,
    },
    /// The centre line of a stroke too thin to have an outline at the tolerance (width 0, or
    /// reaching at most half the tolerance from its path): the stroke lies within half the
    /// tolerance of it.
    Hairline { points: Vec<[f64; 2]> },
}

/// How an [`PageGeometry::edges`] query ended, its work and its warnings (`geometry.tolerance`).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// Every hit was given.
    Done { work: u64, warnings: Vec<Warning> },
    /// The work reached [`Query::budget`]: the hits given are incomplete.
    GaveUp { work: u64, warnings: Vec<Warning> },
    /// The sink answered [`Flow::Stop`].
    Stopped { work: u64, warnings: Vec<Warning> },
}

impl Answer {
    /// The work of the query.
    pub fn work(&self) -> u64 {
        match self {
            Answer::Done { work, .. }
            | Answer::GaveUp { work, .. }
            | Answer::Stopped { work, .. } => *work,
        }
    }

    /// The warnings of the query.
    pub fn warnings(&self) -> &[Warning] {
        match self {
            Answer::Done { warnings, .. }
            | Answer::GaveUp { warnings, .. }
            | Answer::Stopped { warnings, .. } => warnings,
        }
    }
}

/// What the sink of [`PageGeometry::edges`] answers.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Flow {
    Continue,
    /// End the query: [`Answer::Stopped`].
    Stop,
}

/// What [`piece_info`] reads.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct TreeOptions {
    /// The tolerance the curves of forms are flattened to, in points; 0.1.
    pub tolerance: f64,
    pub limits: TreeLimits,
    /// The cancel flag: once set, the call returns [`Error::Cancelled`].
    pub cancel: ifpdf_host::Cancel,
}

impl Default for TreeOptions {
    fn default() -> TreeOptions {
        TreeOptions {
            tolerance: 0.1,
            limits: TreeLimits::default(),
            cancel: ifpdf_host::Cancel::new(),
        }
    }
}

/// The bounds of [`piece_info`], inclusive; the node where one is hit is [`Node::Cut`], with one
/// `geometry.tree_cut` warning naming it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TreeLimits {
    /// Nodes of the tree, 65 536.
    pub nodes: usize,
    /// Bytes of the names and strings of the tree, 4 MiB.
    pub bytes: usize,
    /// Levels of the tree, 64: a container or a followed reference is a level. At most 256 are
    /// walked: a larger value is taken as 256.
    pub depth: usize,
    /// Bytes of one stream's decoded data, 16 MiB; over it the data is `None`, with a
    /// `geometry.stream` warning.
    pub stream: usize,
    /// Bytes of decoded data of the call, 64 MiB.
    pub data: usize,
    /// Walks of forms of the call, 1 024: each form walked, a form invoked again included.
    pub forms: usize,
    /// Operators of forms walked by the call, 2^24, a form walked again included. The operators
    /// a form's walk keeps are charged to `data` by their size.
    pub operators: u64,
    /// Flattened points of the call, 2^24; each path of a form and each of its rings count one
    /// more.
    pub points: u64,
}

impl Default for TreeLimits {
    fn default() -> TreeLimits {
        TreeLimits {
            nodes: 65_536,
            bytes: 4 << 20,
            depth: 64,
            stream: 16 << 20,
            data: 64 << 20,
            forms: 1024,
            operators: 1 << 24,
            points: 1 << 24,
        }
    }
}

/// The raw tree of a page's `/PieceInfo` ([`piece_info`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct PieceInfo {
    /// `None`: the page has no `/PieceInfo`.
    pub tree: Option<Node>,
    pub warnings: Vec<Warning>,
}

/// A node of a raw tree: an object as stored.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    /// A name, `#xx` decoded.
    Name(Vec<u8>),
    String(Vec<u8>),
    Array(Vec<Node>),
    /// A dictionary, keys in byte order.
    Dict(Vec<(Vec<u8>, Node)>),
    /// A stream: its dictionary, its decoded data (`None`: not decodable, or over
    /// [`TreeLimits::stream`]), and for a Form XObject its paths.
    Stream {
        dict: Vec<(Vec<u8>, Node)>,
        data: Option<Vec<u8>>,
        form: Option<FormPaths>,
    },
    /// A reference followed, at its first occurrence: `[number, generation]` and the object.
    Object {
        id: [u32; 2],
        node: Box<Node>,
    },
    /// A later occurrence of a reference, a cycle included.
    Seen([u32; 2]),
    /// A bound was hit here, or the object could not be read.
    Cut,
}

/// The paths of a Form XObject as if it were painted with the identity CTM in default user space:
/// its space through its `/Matrix`, nested forms through theirs; no clip and no fill rule applied.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct FormPaths {
    /// The form's `/Matrix`.
    pub matrix: [f64; 6],
    /// The form's `/BBox`, normalised; given, not applied.
    pub bbox: Option<[f64; 4]>,
    /// The paths in the order they are painted, unpainted ones (`n`) included.
    pub paths: Vec<FormPath>,
}

/// A path of a form: how it is painted and its subpaths, curves flattened; a closed subpath is a
/// closed ring, a lone point is dropped.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct FormPath {
    pub op: PathOp,
    pub subpaths: Vec<Ring>,
}

/// How a path is painted (ISO 32000-2, 8.5.3 and 8.5.4).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PathOp {
    /// The painting operator as written: `n`, `f`, `F`, `f*`, `S`, `s`, `B`, `B*`, `b` or `b*`.
    pub operator: &'static [u8],
    /// `W` or `W*` before it; `None`: the path does not clip.
    pub clip: Option<&'static [u8]>,
}

/// Item 2: the raw tree of `page`'s own `/PieceInfo` (ISO 32000-2, 14.5) as stored, walked in a
/// fixed order (dictionary keys in byte order). A reference is followed at its first occurrence
/// ([`Node::Object`]); every later one, a cycle included, is [`Node::Seen`]; a missing object is
/// [`Node::Null`]. A stream gives its dictionary and its decoded data; a Form XObject also its
/// paths ([`FormPaths`]). The engine interprets no key of the tree: an application's private data
/// is the caller's to read.
///
/// Bounded by [`TreeLimits`]: a hit cuts the tree there ([`Node::Cut`], one `geometry.tree_cut`
/// warning per bound) and the call still returns. A tolerance that is not finite or not above 0
/// is [`Error::Options`]; the cancel flag gives [`Error::Cancelled`].
///
/// ```no_run
/// use ifpdf_geometry::{Node, TreeOptions, piece_info};
/// use ifpdf_model::{Bytes, Document, Limits};
///
/// fn main() -> Result<(), Box<dyn std::error::Error>> {
///     let bytes = std::fs::read("input.pdf")?;
///     let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
///     let page = doc.page(1).ok_or("no page 1")??;
///     let found = piece_info(&doc, &page, &TreeOptions::default())?;
///     // The applications' data dictionaries, by name.
///     if let Some(Node::Dict(entries)) = &found.tree {
///         for (name, _) in entries {
///             println!("{}", String::from_utf8_lossy(name));
///         }
///     }
///     for warning in &found.warnings {
///         eprintln!("Warning: {}: {}", warning.code, warning.text);
///     }
///     Ok(())
/// }
/// ```
pub fn piece_info(
    doc: &Document,
    page: &Page<'_>,
    options: &TreeOptions,
) -> Result<PieceInfo, Error> {
    piece::piece_info(doc, page, options)
}

/// The painted geometry of one page: one walk of its content ([`PageGeometry::new`]) that the
/// queries share. It owns its data: it may be kept, moved and queried from several threads.
#[derive(Debug)]
pub struct PageGeometry {
    objects: Vec<Object>,
    stored: Vec<Stored>,
    /// The clip nodes by id (D7).
    clips: Vec<clip::Node>,
    /// The glyph outlines, once per (font, code).
    outlines: Vec<store::GlyphOutline>,
    warnings: Vec<Warning>,
    /// `/MediaBox` as `[x0, y0, x1, y1]`.
    media: [f64; 4],
    limits: Limits,
    /// The objects by their bounds (D19).
    index: index::Grid,
}

impl PageGeometry {
    /// Walks `page` once: every object a print of the page paints, optional content that is off
    /// included (its [`Object::visible`] is `false`), the annotation appearances when
    /// `options.annotations`. Soft mask groups paint nothing; the paints of a tiling pattern cell
    /// give the inks of the pattern, not objects. Broken content for which a render refuses the
    /// page gives a `geometry.content` warning at its place, not an error.
    ///
    /// Runs on the calling thread; the cost is close to one pass over the page content and the
    /// glyph outlines of its text.
    ///
    /// ```no_run
    /// use ifpdf_geometry::{Answer, Flow, Hit, Options, PageGeometry, Query, Region};
    /// use ifpdf_host::Cancel;
    /// use ifpdf_model::{Bytes, Document, Limits};
    ///
    /// fn main() -> Result<(), Box<dyn std::error::Error>> {
    ///     let bytes = std::fs::read("input.pdf")?;
    ///     let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    ///     let page = doc.page(1).ok_or("no page 1")??;
    ///     let geometry = PageGeometry::new(&doc, &page, &Options::default())?;
    ///
    ///     // The paths painted in the spot ink `X`, curves within 0.05 pt.
    ///     let found = geometry.ink(b"X", 0.05, &Cancel::new())?;
    ///     for path in &found.paths {
    ///         let object = &geometry.objects()[path.object as usize];
    ///         println!(
    ///             "object {}: {} areas, {} lines, shown: {}",
    ///             path.object,
    ///             path.area.len(),
    ///             path.lines.len(),
    ///             object.visible
    ///         );
    ///     }
    ///
    ///     // The edges within 3 mm of a point, given object by object.
    ///     let mut query = Query::default();
    ///     query.region = Region::Circle { center: [100.0, 200.0], radius: 8.5 };
    ///     let answer = geometry.edges(&query, &mut |hit: Hit<'_>| {
    ///         println!("object {} {:?}: {} edges", hit.object.index, hit.part, hit.edges.len());
    ///         Flow::Continue
    ///     })?;
    ///     if let Answer::GaveUp { .. } = answer {
    ///         println!("gave up after {} work", answer.work());
    ///     }
    ///     Ok(())
    /// }
    /// ```
    pub fn new(doc: &Document, page: &Page<'_>, options: &Options) -> Result<PageGeometry, Error> {
        let found = prepare(doc, page, options);
        if options.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        found
    }

    /// Every painted object, in paint order (index = position).
    pub fn objects(&self) -> &[Object] {
        &self.objects
    }

    /// The warnings of the page content and of the walk.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }
}

fn prepare(doc: &Document, page: &Page<'_>, options: &Options) -> Result<PageGeometry, Error> {
    let (layers, mut warnings) = match doc.chosen_layers(&options.layers) {
        Ok(found) => found,
        Err(LayerChoiceError::Pdf(error)) => {
            // As `ifpdf-info`: a refused `/OCProperties` reads as absent, with its warning.
            let warning = Warning {
                code: error.kind.code(),
                text: format!(
                    "/OCProperties is refused ({}): read as absent, all optional content visible",
                    error.message
                ),
                object: None,
                offset: None,
            };
            (doc.layers_absent(), vec![warning])
        }
        Err(unknown) => return Err(Error::Options(unknown.to_string())),
    };
    let limits = ifpdf_font::Limits::default();
    let unready = |error: &dyn fmt::Display| {
        Error::Pdf(ifpdf_model::Error::new(
            ifpdf_model::ErrorKind::Unsupported,
            format!("page fonts: {error}"),
        ))
    };
    let library = ifpdf_font::Library::new(&limits.freetype).map_err(|e| unready(&e))?;
    let fonts = ifpdf_font::Fonts::new(doc, &library, &limits).map_err(|e| unready(&e))?;
    // D1: every optional content executes; visibility is the walker's (D3).
    let mut interpreter = Interpreter::with_layers(
        doc,
        doc.layers_ignored(),
        ifpdf_content::Options {
            limits: options.limits.content,
            annotations: options.annotations,
            ..ifpdf_content::Options::default()
        },
    );
    interpreter.set_gs_reading(true);
    interpreter.set_viewer_appearances(true);
    interpreter.set_cancel(options.cancel.clone());
    let media = page.media_box();
    let media = [media.left, media.bottom, media.right, media.top];
    let mut walk = walk::Walk::new(doc, fonts, layers, options, media);
    let outcome = interpreter.run(page, &mut walk);
    if let Some(error) = walk.error.take() {
        return Err(error);
    }
    let outcome = outcome?;
    content_warnings(&outcome, &mut warnings);
    let fixed = outcome.features.contains(&Feature::AnnotationFixedPrint);
    let mut walked = walk.finish(fixed)?;
    warnings.append(&mut walked.warnings);
    let index = index::Grid::new(media, walked.objects.iter().map(|object| object.bounds));
    Ok(PageGeometry {
        index,
        objects: walked.objects,
        stored: walked.stored,
        clips: walked.clips,
        outlines: walked.outlines,
        warnings,
        media,
        limits: options.limits,
    })
}

/// The warnings of the page content. A repair for which a render refuses the page becomes
/// `geometry.content`, as `ifpdf-text` makes it `text.content`.
fn content_warnings(outcome: &Outcome, warnings: &mut Vec<Warning>) {
    let refuses = outcome.features.contains(&Feature::GsRepair);
    let drawn = |text: &str| {
        outcome.drawn.iter().any(|base| {
            text.strip_prefix(base.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(" (more such cases"))
        })
    };
    for repair in &outcome.repairs {
        let mut warning = repair.clone();
        if refuses && warning.code == "pdf.gs_repair" && !drawn(&warning.text) {
            warning.code = "geometry.content";
        }
        warnings.push(warning);
    }
    warnings.extend_from_slice(&outcome.warnings);
    for (feature, text) in [
        (
            Feature::AnnotationFixedPrint,
            "Watermark with /FixedPrint: its appearance is left out, its place depends on the sheet of a print (ISO 32000-2 12.5.6.22)",
        ),
        (
            Feature::AnnotationNoRotate,
            "annotation with the NoRotate flag on a page with /Rotate: its appearance is left out, the engine does not place it (ISO 32000-2 12.5.3)",
        ),
        (
            Feature::AnnotationSynth,
            "annotation whose appearance the engine does not draw: left out (ISO 32000-2 12.5.5)",
        ),
    ] {
        if outcome.features.contains(&feature) {
            warnings.push(Warning {
                code: "geometry.content",
                text: text.to_owned(),
                object: None,
                offset: None,
            });
        }
    }
}

/// `Send + Sync + 'static`: a prepared page moves to and is shared between threads.
const _: fn() = || {
    fn shared<T: Send + Sync + 'static>() {}
    shared::<PageGeometry>();
};
