//! A page: inheritable attributes (§7.7.3.3, Table 30), boxes (§14.11.2), rotation, `/UserUnit`,
//! resources.
use std::collections::BTreeMap;

use ifpdf_cos::{Body, Dict, Error, ObjId, Object, Warning};

use crate::Read;
use crate::document::Document;
use crate::read::{
    ABSENT, GS_REPAIR, Got, Nulls, Reader, STOP, kind_of, malformed, number, warning,
};
use crate::resources::Resources;
use crate::tree::{CROP, Deref, Link, MEDIA, NoBox, PageEntry, RESOURCES, ROTATE, Raw, Record};
use crate::value::{Step, Value, empty};

/// The greatest page side that Ghostscript 10.08.0 still draws: 524,292 pt with `/UserUnit` in a
/// `float`, as in gs (measurement S1-11, the 'Attributes' table of the brief): 524,292.03 in a
/// `float` is 524,292, gs is clean; 524,292.05 — no longer.
const GS_PAGE_LIMIT: f32 = 524_292.0;

/// A page side outside the gs reference. As in gs, in a `float`: the corners, their difference and
/// the multiplication by `/UserUnit` (diff review of S1-11, item 5: `[0.03 0 524292.06 100]` — in
/// `f64` 524,292.03, in a `float` 524,292.0625, gs does not draw). The order of the multiplication
/// by `/UserUnit` in gs is not measured. A `float` overflow is also outside the reference.
fn beyond_gs(first: f64, second: f64, user_unit: f64) -> bool {
    let side = (second as f32 - first as f32).abs() * user_unit as f32;
    side.is_nan() || side > GS_PAGE_LIMIT
}

/// A page box (§14.11.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum BoxKind {
    Media,
    Crop,
    Bleed,
    Trim,
    Art,
}

impl BoxKind {
    pub(crate) fn key(self) -> &'static str {
        match self {
            BoxKind::Media => "MediaBox",
            BoxKind::Crop => "CropBox",
            BoxKind::Bleed => "BleedBox",
            BoxKind::Trim => "TrimBox",
            BoxKind::Art => "ArtBox",
        }
    }
}

/// Normalized: left ≤ right, bottom ≤ top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
    pub top: f64,
}

impl Rect {
    pub(crate) fn width(&self) -> f64 {
        self.right - self.left
    }

    pub(crate) fn height(&self) -> f64 {
        self.top - self.bottom
    }
}

/// As in the file: `[x1 y1 x2 y2]`, the order of corners does not change (§7.9.5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corners(pub [f64; 4]);

impl Corners {
    pub fn normalized(&self) -> Rect {
        let [x1, y1, x2, y2] = self.0;
        Rect {
            left: x1.min(x2),
            bottom: y1.min(y2),
            right: x1.max(x2),
            top: y1.max(y2),
        }
    }
}

/// Each coordinate into the MediaBox limits along its axis: for a non-empty intersection that is
/// the intersection, for an empty one — a rectangle of zero area at the edge (§14.11.2).
fn clip(corners: Corners, media: Rect) -> Rect {
    let rect = corners.normalized();
    let x = |value: f64| value.max(media.left).min(media.right);
    let y = |value: f64| value.max(media.bottom).min(media.top);
    Rect {
        left: x(rect.left),
        bottom: y(rect.bottom),
        right: x(rect.right),
        top: y(rect.top),
    }
}

/// A document page: the attributes of the `page` step are checked, the rest is read by its own
/// calls. The page dictionary is not copied.
#[derive(Clone, Debug)]
pub struct Page<'a> {
    doc: &'a Document,
    number: usize,
    value: Value,
    media: Corners,
    crop: Option<Corners>,
    rotate: u16,
    user_unit: f64,
    /// The numbers of MediaBox, CropBox and `/UserUnit` as gs reads them ([`Page::gs_box`]).
    gs: GsNumbers,
    resources: Resources<'a>,
    warnings: Vec<Warning>,
}

#[derive(Clone, Copy, Debug)]
struct GsNumbers {
    media: [Num; 4],
    crop: Option<[Num; 4]>,
    user_unit: Num,
}

impl Document {
    /// Page `number` from 1; outside `1..=page_count()` — `None`.
    pub fn page(&self, number: usize) -> Option<Result<Page<'_>, Error>> {
        let entry = self.tree.pages.get(number.checked_sub(1)?)?;
        Some(Page::read(self, number, entry))
    }

    /// The page `number` that Ghostscript does not draw, under the gs reading
    /// ([`Document::open_gs_reading`]), with its `pdf.gs_repair` note: the `/MediaBox` it takes in
    /// the run ([`Document::set_run`]), own or inherited, is a direct array of 4 items, numbers
    /// but at least one direct `null` or reference to an undefined object (ISO 32000-2 §7.9.5,
    /// §7.3.10). Judged from the open view, no object read. `None` for any other page, a number
    /// outside the pages, the default reading and its stop variant
    /// ([`Document::open_gs_reading_stop`]: such a page refuses). [`Document::page`] still refuses
    /// such a page.
    pub fn skipped_by_gs(&self, number: usize) -> Option<Warning> {
        if !self.gs_reading() || self.gs_stop() {
            return None;
        }
        let entry = self.tree.pages.get(number.checked_sub(1)?)?;
        let link = self.tree.holding(entry, MEDIA)?;
        let item = self.tree.gs_null_item(&self.store, link.record, MEDIA)?;
        let holder = self.tree.records.get(link.record)?.holder;
        Some(warning(
            &self.store,
            GS_REPAIR,
            Some(holder),
            format!(
                "page {number}: /MediaBox item {item} is null or refers to an undefined object: \
                 the page is not drawn, as gs does"
            ),
        ))
    }
}

/// A box number: exact (`f64` by the standard) and as Ghostscript reads it (brief S1-14, R15).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Num {
    exact: f64,
    /// A real — `float32` by `research/21` §1.1, an integer — exact; beyond the gs reading limit —
    /// exact.
    gs: f64,
    /// Beyond the gs reading limit: for a real |integer part| ≥ 2³¹, for an integer |n| > 2³² − 1.
    beyond: bool,
}

fn num_of(object: &Object) -> Option<Num> {
    match object {
        Object::Int(value) => Some(Num {
            exact: *value as f64,
            gs: *value as f64,
            beyond: value.unsigned_abs() > u64::from(u32::MAX),
        }),
        Object::Real(real) => {
            let (gs, beyond) = real.gs();
            Some(Num {
                exact: real.value(),
                gs: if beyond { real.value() } else { f64::from(gs) },
                beyond,
            })
        }
        _ => None,
    }
}

/// A rectangle: an array of exactly 4 numbers, the items may be references. `derefs` — the objects
/// read at open; a reference outside them is read by `reader`.
pub(crate) fn rect_of(
    reader: &mut Reader<'_>,
    object: Option<&Object>,
    key: &str,
    place: Option<ObjId>,
    derefs: Option<&BTreeMap<ObjId, Deref>>,
) -> Result<Corners, Error> {
    rect_nums(reader, object, key, place, derefs).map(|nums| Corners(nums.map(|n| n.exact)))
}

/// The same with the numbers as gs reads them.
fn rect_nums(
    reader: &mut Reader<'_>,
    object: Option<&Object>,
    key: &str,
    place: Option<ObjId>,
    derefs: Option<&BTreeMap<ObjId, Deref>>,
) -> Result<[Num; 4], Error> {
    let file = reader.file();
    let Some(Object::Array(items)) = object else {
        return Err(malformed(
            file,
            place,
            format!("/{key} is not an array: {}", kind_of(object)),
        ));
    };
    if items.len() != 4 {
        return Err(malformed(
            file,
            place,
            format!("/{key} is an array of {} items, not of 4", items.len()),
        ));
    }
    let mut corners = [Num {
        exact: 0.0,
        gs: 0.0,
        beyond: false,
    }; 4];
    for (slot, item) in corners.iter_mut().zip(items) {
        let missing = |id: ObjId| {
            malformed(
                file,
                place,
                format!("/{key} item refers to a missing object {}", number(id)),
            )
        };
        let value = match item {
            Object::Ref(id) if derefs.is_some_and(|derefs| derefs.contains_key(id)) => {
                match derefs.and_then(|derefs| derefs.get(id)) {
                    Some(Deref::Missing) => return Err(missing(*id)),
                    Some(Deref::Failed(error)) => return Err(error.clone()),
                    Some(Deref::Object(Raw::Value(object))) => num_of(object),
                    _ => None,
                }
            }
            Object::Ref(id) => {
                let parsed = reader.get(*id)?.ok_or_else(|| {
                    malformed(
                        file,
                        place,
                        format!("/{key} item refers to a missing object {}", number(*id)),
                    )
                })?;
                match &parsed.body {
                    Body::Object(object) => num_of(object),
                    Body::Stream(_) => None,
                }
            }
            other => num_of(other),
        };
        *slot = value
            .filter(|value| value.exact.is_finite())
            .ok_or_else(|| malformed(file, place, format!("/{key} item is not a number")))?;
    }
    Ok(corners)
}

/// The box and `/UserUnit` by Ghostscript's number reading (`docs/research/21_gs_fill_rules.md`
/// §1.1; brief S1-14, R15): a real is the `float32` value of the gs parse, an integer is exact. The
/// render reference needs it; exact numbers are in [`Page::declared`] and [`Page::user_unit`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GsBox {
    /// Corners in file order.
    pub corners: [f64; 4],
    /// The page `/UserUnit`; missing — 1.
    pub user_unit: f64,
}

/// The rotation by the Ghostscript rule in the working range: the integer part toward zero, a
/// multiple of 90 toward zero, modulo 360. Exact on the whole `i64` and in `f64`.
fn rotate_int(value: i64) -> u16 {
    let rest = (value % 360).abs();
    let quarter = rest / 90 * 90;
    let signed = if value < 0 { -quarter } else { quarter };
    signed.rem_euclid(360) as u16
}

fn rotate_real(value: f64) -> u16 {
    let whole = value.trunc();
    // `%` on `f64` is fmod: exact for integer values of any size.
    let rest = whole.abs() % 360.0;
    let quarter = (rest / 90.0).floor() as i64 * 90;
    let signed = if whole < 0.0 { -quarter } else { quarter };
    signed.rem_euclid(360) as u16
}

impl<'a> Page<'a> {
    fn read(doc: &'a Document, number: usize, entry: &'a PageEntry) -> Result<Page<'a>, Error> {
        let file = &doc.store;
        let mut reader = doc.reader();
        let record = doc
            .tree
            .records
            .get(entry.record)
            .ok_or_else(|| malformed(file, None, "no page entry"))?;
        // A direct page — from the holder pinned at open: the node is not parsed anew on each page
        // (brief S1-32, R3). An indirect one — its own object, its parse is paid for by the run.
        let parsed = match &record.pinned {
            Some(pinned) => pinned.0.clone(),
            None => reader
                .get(record.holder)?
                .ok_or_else(|| malformed(file, Some(record.holder), "page object is missing"))?,
        };
        let value = Value::new(parsed, record.holder, record.path.clone());
        let (media_gs, crop_gs, rotate, user_unit_gs, resources) = {
            let mut attributes = Attributes {
                doc,
                number,
                entry,
                page: record,
                reader: &mut reader,
            };
            let media = attributes.media()?;
            (
                media,
                attributes.crop(media)?,
                attributes.rotate()?,
                attributes.user_unit()?,
                attributes.resources(&value)?,
            )
        };
        let media = Corners(media_gs.map(|n| n.exact));
        let crop = crop_gs.map(|nums| Corners(nums.map(|n| n.exact)));
        let user_unit = user_unit_gs.exact;
        let [x1, y1, x2, y2] = media.0;
        if beyond_gs(x1, x2, user_unit) || beyond_gs(y1, y2, user_unit) {
            reader.warn(warning(
                file,
                "pdf.gs_limit",
                Some(record.holder),
                "no gs reference: MediaBox width or height with /UserUnit exceeds 524 292 pt — Ghostscript does not draw such a page; size by the standard",
            ));
        }
        Ok(Page {
            doc,
            number,
            value,
            media,
            crop,
            rotate,
            user_unit,
            gs: GsNumbers {
                media: media_gs,
                crop: crop_gs,
                user_unit: user_unit_gs,
            },
            resources,
            warnings: reader.warnings,
        })
    }

    /// The page number from 1.
    pub fn number(&self) -> usize {
        self.number
    }

    /// `None` — a direct dictionary in `/Kids`.
    pub fn id(&self) -> Option<ObjId> {
        self.value.id()
    }

    /// The object that holds the page dictionary: its number, and for a direct dictionary in
    /// `/Kids` the nearest indirect object it lies in: a node, an indirect `/Kids` array (`/Kids 7
    /// 0 R`) or, if the node is direct too, the nearest indirect object above it. Taken from the
    /// opening tree, does not depend on the cache (brief S1-31, R3).
    pub fn holder(&self) -> ObjId {
        self.value.holder()
    }

    pub fn dict(&self) -> &Dict {
        self.value.dict().unwrap_or_else(|| empty())
    }

    /// The page dictionary as a value.
    pub(crate) fn value(&self) -> &Value {
        &self.value
    }

    pub(crate) fn document(&self) -> &'a Document {
        self.doc
    }

    /// MediaBox, normalized.
    pub fn media_box(&self) -> Rect {
        self.media.normalized()
    }

    /// The effective CropBox: the given one or the MediaBox, clamped to the MediaBox.
    pub fn crop_box(&self) -> Rect {
        clip(self.crop.unwrap_or(self.media), self.media.normalized())
    }

    /// 0, 90, 180 or 270.
    pub fn rotate(&self) -> u16 {
        self.rotate
    }

    pub fn user_unit(&self) -> f64 {
        self.user_unit
    }

    pub fn resources(&self) -> &Resources<'a> {
        &self.resources
    }

    /// Warnings of the `page` step.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    fn place(&self) -> Option<ObjId> {
        Some(self.value.holder())
    }

    /// The given box with corners in file order. Media and Crop — with inheritance, checked at
    /// `page`; Bleed, Trim, Art — the page's own keys, `null` — no key.
    pub fn declared(&self, kind: BoxKind) -> Result<Read<Option<Corners>>, Error> {
        let mut reader = self.doc.reader();
        let value = self.own_box(&mut reader, kind)?;
        Ok(reader.finish(value))
    }

    fn own_box(&self, reader: &mut Reader<'_>, kind: BoxKind) -> Result<Option<Corners>, Error> {
        match kind {
            BoxKind::Media => return Ok(Some(self.media)),
            BoxKind::Crop => return Ok(self.crop),
            _ => {}
        }
        let key = kind.key();
        match reader.present(
            &self.value,
            key.as_bytes(),
            self.place(),
            &format!("/{key}"),
        )? {
            None => Ok(None),
            Some(found) => rect_of(reader, found.object(), key, self.place(), None).map(Some),
        }
    }

    /// The given box and `/UserUnit` with numbers as gs reads them ([`GsBox`]); no box — `None`. A
    /// number beyond the gs reading limit is taken exact, with `pdf.gs_limit`.
    pub fn gs_box(&self, kind: BoxKind) -> Result<Read<Option<GsBox>>, Error> {
        let mut reader = self.doc.reader();
        let nums = match kind {
            BoxKind::Media => Some(self.gs.media),
            BoxKind::Crop => self.gs.crop,
            _ => {
                let key = kind.key();
                let place = self.place();
                match reader.present(&self.value, key.as_bytes(), place, &format!("/{key}"))? {
                    None => None,
                    Some(found) => Some(rect_nums(
                        &mut reader,
                        found.object(),
                        key,
                        self.place(),
                        None,
                    )?),
                }
            }
        };
        let Some(nums) = nums else {
            return Ok(reader.finish(None));
        };
        let unit = self.gs.user_unit;
        if nums.iter().chain([&unit]).any(|n| n.beyond) {
            let file = reader.file();
            reader.warn(warning(
                file,
                "pdf.gs_limit",
                self.place(),
                format!(
                    "no gs reference: number /{} or /UserUnit is beyond the Ghostscript reading range (|integer part| ≥ 2^31); value by the standard",
                    kind.key()
                ),
            ));
        }
        Ok(reader.finish(Some(GsBox {
            corners: nums.map(|n| n.gs),
            user_unit: unit.gs,
        })))
    }

    /// The effective box (§14.11.2, Table 30): Crop — the given one or Media; Bleed, Trim, Art —
    /// the given one or the effective Crop; everything except Media is clamped to the MediaBox.
    pub fn effective(&self, kind: BoxKind) -> Result<Read<Rect>, Error> {
        let mut reader = self.doc.reader();
        let media = self.media.normalized();
        let rect = match kind {
            BoxKind::Media => media,
            BoxKind::Crop => self.crop_box(),
            _ => match self.own_box(&mut reader, kind)? {
                Some(corners) => clip(corners, media),
                None => self.crop_box(),
            },
        };
        Ok(reader.finish(rect))
    }

    /// The `/Contents` streams in order (Table 30): a reference to a stream or an array of
    /// references to streams, direct or by reference. An empty array — `pdf.contents`; `null` and
    /// a reference to a missing object — the absent key, no streams (§7.3.7, §7.3.10; S1-95 P2);
    /// a dictionary, a non-stream in the array and an array item that refers to a missing object
    /// — a refusal. Under the gs reading ([`crate::Document::open_gs_reading`]) a null item of the
    /// array is skipped wherever it stands and the other streams are returned in array order, as
    /// for the array without the null items (ISO 32000-2 §7.7.3.3: the streams of the array are
    /// concatenated in order); Ghostscript draws no stream after such an item, so a stream read
    /// after one is reported with `pdf.beyond_gs` (S1-102 P3, D3).
    pub fn contents(&self) -> Result<Read<Vec<Value>>, Error> {
        let mut reader = self.doc.reader();
        let file = reader.file();
        let place = self.place();
        let mut streams = Vec::new();
        // S1-121 D6: under the stop variant null and a number past /Size refuse (`contents_n`,
        // `contents_beyond`), a free entry does not (`contents_m`).
        let Some(found) =
            reader.present_or_stop(&self.value, b"Contents", place, "/Contents", false)?
        else {
            return Ok(reader.finish(streams));
        };
        if found.stream().is_some() {
            streams.push(found);
            return Ok(reader.finish(streams));
        }
        let len = match found.object() {
            Some(Object::Array(items)) => items.len(),
            other => {
                return Err(malformed(
                    file,
                    place,
                    format!(
                        "/Contents is neither a stream nor an array: {}",
                        kind_of(other)
                    ),
                ));
            }
        };
        if len == 0 {
            reader.warn(warning(
                file,
                "pdf.contents",
                place,
                "empty /Contents array (Table 30): no streams",
            ));
        }
        // A stream by number — once per call (brief S1-32, R1, place 4): a repeat is a clone.
        let mut known: BTreeMap<ObjId, usize> = BTreeMap::new();
        // The null items under the gs reading (S1-102 P3, D3): skipped wherever they stand. gs
        // draws no stream after the first of them: the collector is told of each stream read, and
        // its note says whether the array is read as gs reads it or beyond it.
        let mut nulls = Nulls::read_past("/Contents");
        for index in 0..len {
            let raw = match found.object() {
                Some(Object::Array(items)) => items.get(index).and_then(Object::as_ref_id),
                _ => None,
            };
            if let Some(seen) = raw
                .and_then(|id| known.get(&id))
                .and_then(|&at| streams.get(at))
            {
                nulls.passed();
                let seen = seen.clone();
                streams.push(seen);
                continue;
            }
            let got = reader.item(&found, index)?;
            // Under the stop variant the item refuses as in the default reading (S1-119 D4).
            let mut tail = "";
            if let Some(item) = reader.null_item(&got, raw.is_none()) {
                if !reader.stops(item) {
                    nulls.add(index, item);
                    continue;
                }
                tail = STOP;
            }
            match got {
                Got::Found(item) if item.stream().is_some() => {
                    nulls.passed();
                    if let Some(id) = raw {
                        known.insert(id, streams.len());
                    }
                    streams.push(item);
                }
                Got::Found(item) => {
                    return Err(malformed(
                        file,
                        place,
                        format!(
                            "/Contents item is not a stream: {}{tail}",
                            kind_of(item.object())
                        ),
                    ));
                }
                Got::Missing(target) => {
                    return Err(malformed(
                        file,
                        place,
                        format!(
                            "/Contents item refers to a missing object {}{tail}",
                            number(target)
                        ),
                    ));
                }
                Got::Absent => return Err(malformed(file, place, "no /Contents item")),
            }
        }
        nulls.finish(&mut reader, place, None);
        Ok(reader.finish(streams))
    }

    /// The page `/Group`; `null` and a reference to a missing object — the absent key (§7.3.7,
    /// §7.3.10; S1-95 P2); a non-dictionary — a refusal.
    pub fn group(&self) -> Result<Read<Option<Value>>, Error> {
        let mut reader = self.doc.reader();
        let file = reader.file();
        // S1-121 D6: under the stop variant null and undefined refuse (`group_m`, `group_n`).
        let group =
            match reader.present_or_stop(&self.value, b"Group", self.place(), "/Group", true)? {
                None => None,
                Some(found)
                    if found.stream().is_none()
                        && matches!(found.object(), Some(Object::Dict(_))) =>
                {
                    Some(found)
                }
                Some(found) => {
                    return Err(malformed(
                        file,
                        self.place(),
                        format!(
                            "page /Group is not a dictionary: {}",
                            kind_of(found.object())
                        ),
                    ));
                }
            };
        Ok(reader.finish(group))
    }
}

/// The inheritable attributes of one page from the entries of the source nodes.
struct Attributes<'r, 'd> {
    doc: &'d Document,
    /// The page number from 1.
    number: usize,
    entry: &'d PageEntry,
    page: &'d Record,
    reader: &'r mut Reader<'d>,
}

/// `null` for a value by reference without a copy.
static NULL: Object = Object::Null;

/// The attribute value after dereferencing a reference from an entry. It refers to the document's
/// entry, not copies it: a huge name in an attribute is not copied on each page (diff review of
/// S1-11, recheck, item 2).
enum Resolved<'d> {
    Null,
    /// A reference to an undefined object: null (§7.3.10); the caller warns or refuses.
    Missing(ObjId),
    Object(&'d Object),
    Parsed(std::sync::Arc<ifpdf_cos::Parsed>),
    Stream,
    Bad {
        kind: &'static str,
        len: usize,
    },
    Holder,
}

impl<'d> Resolved<'d> {
    /// A value of the raw kind: direct from the entry or read by reference at open.
    fn of(raw: &'d Raw) -> Resolved<'d> {
        match raw {
            Raw::Absent | Raw::Value(Object::Null) => Resolved::Null,
            Raw::Value(object) => Resolved::Object(object),
            Raw::Bad { kind, len } => Resolved::Bad { kind, len: *len },
            Raw::Holder => Resolved::Holder,
        }
    }
}

/// The entries a page attribute was taken past (S1-103 P2): some null, some a reference to an
/// undefined object.
#[derive(Clone, Copy, Default)]
struct Passed {
    null: bool,
    missing: bool,
}

impl Passed {
    fn any(self) -> bool {
        self.null || self.missing
    }
}

impl<'d> Attributes<'_, 'd> {
    /// The entry the page takes for the attribute `key` — MediaBox, CropBox or `/Rotate` (§7.7.3.4;
    /// S1-103 P1, P2): the first entry of its chain whose value is not passed. The entries were
    /// judged at open (`Link`): no walk of the chain. Passed references to an undefined object give
    /// one `pdf.missing_object` per key: the nearest one with the tail of the absent key, and the
    /// count of the further ones on the path when there are any (coordinator ruling on the stop of
    /// S1-103 P1: a page read does not cost one note per passed entry).
    fn taken(&mut self, key: usize, what: &str) -> (Option<&'d Record>, Passed) {
        let doc = self.doc;
        let tree = &doc.tree;
        let chain = self.entry.read.get(key).copied().flatten();
        let Some(top) = chain.and_then(|index| tree.links.get(index)) else {
            return (None, Passed::default());
        };
        let passed = Passed {
            null: top.null,
            missing: top.missing.is_some(),
        };
        let nearest = top
            .missing
            .and_then(|index| tree.links.get(index))
            .and_then(|link| tree.records.get(link.record))
            .and_then(|record| match record.attrs.get(key) {
                Some(Raw::Value(Object::Ref(target))) => Some((record.holder, *target)),
                _ => None,
            });
        if let Some((holder, target)) = nearest {
            match top.missed.saturating_sub(1) {
                0 => self.reader.missing(Some(holder), what, target, ABSENT),
                further => {
                    let tail = format!(
                        "{ABSENT}; further {what} entries above it on the page's path that refer to missing objects: {further}"
                    );
                    self.reader.missing(Some(holder), what, target, &tail);
                }
            }
        }
        let record = top
            .held
            .and_then(|index| tree.links.get(index))
            .and_then(|link| tree.records.get(link.record));
        (record, passed)
    }

    /// `pdf.by_standard` at the page: `name` taken from an ancestor past `passed` (S1-103 P2);
    /// `gs` is what Ghostscript does there.
    fn by_standard(&mut self, name: &str, passed: Passed, gs: &str) {
        let why = match (passed.null, passed.missing) {
            (true, true) => "null and a reference to a missing object (§7.3.10) are",
            (false, true) => "a reference to a missing object is null (§7.3.10), so it is",
            _ => "null is",
        };
        self.reader.warn(warning(
            &self.doc.store,
            "pdf.by_standard",
            Some(self.page.holder),
            format!(
                "standard: /{name} {why} an absent key (§7.3.7), /{name} is inherited from an ancestor (§7.7.3.4); gs does not inherit past it: {gs}"
            ),
        ));
    }

    /// The raw value of the source; a reference is dereferenced, a missing one is
    /// `Resolved::Missing`.
    fn resolve(&mut self, record: &'d Record, key: usize) -> Result<Resolved<'d>, Error> {
        match record.attrs.get(key) {
            Some(raw) => self.resolve_raw(raw),
            None => Ok(Resolved::Null),
        }
    }

    /// The raw value; a reference — by the objects read at open, and outside them (`/Resources`) —
    /// through `reader`.
    fn resolve_raw(&mut self, raw: &'d Raw) -> Result<Resolved<'d>, Error> {
        if let Raw::Value(Object::Ref(id)) = raw
            && let Some(deref) = self.doc.tree.derefs.get(id)
        {
            return match deref {
                Deref::Missing => Ok(Resolved::Missing(*id)),
                Deref::Failed(error) => Err(error.clone()),
                Deref::Stream => Ok(Resolved::Stream),
                Deref::Object(Raw::Value(Object::Null)) => Ok(Resolved::Object(&NULL)),
                Deref::Object(raw) => Ok(Resolved::of(raw)),
            };
        }
        Ok(match raw {
            Raw::Absent => Resolved::Null,
            Raw::Value(Object::Null) => Resolved::Null,
            Raw::Value(Object::Ref(id)) => match self.reader.get(*id)? {
                Some(parsed) => Resolved::Parsed(parsed),
                None => Resolved::Missing(*id),
            },
            Raw::Value(object) => Resolved::Object(object),
            Raw::Bad { kind, len } => Resolved::Bad { kind, len: *len },
            Raw::Holder => Resolved::Holder,
        })
    }

    /// A rectangle from a resolved value.
    fn rect(
        &mut self,
        resolved: &Resolved<'_>,
        name: &str,
        place: ObjId,
    ) -> Result<[Num; 4], Error> {
        let file = &self.doc.store;
        let derefs = Some(&self.doc.tree.derefs);
        match resolved {
            Resolved::Object(object) => {
                rect_nums(self.reader, Some(object), name, Some(place), derefs)
            }
            Resolved::Parsed(parsed) => match &parsed.body {
                Body::Object(object) => {
                    rect_nums(self.reader, Some(object), name, Some(place), derefs)
                }
                Body::Stream(_) => {
                    Err(malformed(file, Some(place), format!("/{name} is a stream")))
                }
            },
            Resolved::Stream => Err(malformed(file, Some(place), format!("/{name} is a stream"))),
            Resolved::Missing(id) => Err(malformed(
                file,
                Some(place),
                format!("/{name} refers to a missing object {}", number(*id)),
            )),
            Resolved::Bad { kind, len } if *kind == "array" => Err(malformed(
                file,
                Some(place),
                format!("/{name} is an array of {len} items, not of 4"),
            )),
            Resolved::Bad { kind, .. } => Err(malformed(
                file,
                Some(place),
                format!("/{name} is not an array: {kind}"),
            )),
            Resolved::Null | Resolved::Holder => Err(malformed(
                file,
                Some(place),
                format!("/{name} has no value"),
            )),
        }
    }

    /// MediaBox: required, inherited past passed entries (S1-103 P2); none — a refusal; a zero
    /// width or height — a refusal. Taken past a passed entry — `pdf.by_standard`: gs uses its own
    /// page size with an error. Under the gs reading a page with no `/MediaBox` as gs reads it
    /// (S1-122) takes `[0 0 W H]`, W × H the current page size of
    /// [`Document::set_page_sizes`], with `pdf.gs_repair`.
    fn media(&mut self) -> Result<[Num; 4], Error> {
        let file = &self.doc.store;
        let (record, passed) = self.taken(MEDIA, "/MediaBox");
        if let Some(corners) = self.gs_no_box() {
            return Ok(corners);
        }
        let Some(record) = record else {
            let text = if passed.any() {
                "the page and its ancestors have no /MediaBox but null or a missing object (§7.3.7, §7.3.10)"
            } else {
                "the page and its ancestors have no /MediaBox"
            };
            return Err(malformed(file, Some(self.page.holder), text));
        };
        let place = record.holder;
        let resolved = self.resolve(record, MEDIA)?;
        let corners = self.rect(&resolved, "MediaBox", place)?;
        let rect = Corners(corners.map(|n| n.exact)).normalized();
        if rect.width() == 0.0 || rect.height() == 0.0 {
            return Err(malformed(
                file,
                Some(place),
                "/MediaBox has zero width or height",
            ));
        }
        if passed.any() {
            self.by_standard("MediaBox", passed, "its current page size with an error");
        }
        Ok(corners)
    }

    /// The media box of a page with no `/MediaBox` as Ghostscript reads it (S1-122): `[0 0 W H]`,
    /// W × H the current page size, with its page-level note. Such pages are recorded only under
    /// the gs reading ([`crate::tree::NoBox`]).
    fn gs_no_box(&mut self) -> Option<[Num; 4]> {
        let doc = self.doc;
        let kind = *doc.tree.no_box.get(&self.number.checked_sub(1)?)?;
        let [width, height] = doc.page_size(self.number);
        let size = format!("the current page size {width} x {height} is used, as gs does");
        let text = match kind {
            NoBox::Absent => format!("page has no /MediaBox: {size}"),
            NoBox::SingleReference(id) => format!(
                "/MediaBox refers to object {}, a compressed object that is a single reference: \
                 read as no /MediaBox; {size}",
                number(id)
            ),
        };
        self.reader
            .warn(warning(&doc.store, GS_REPAIR, Some(self.page.holder), text));
        let num = |value: f64| Num {
            exact: value,
            gs: f64::from(value as f32),
            beyond: false,
        };
        Some([num(0.0), num(0.0), num(width), num(height)])
    }

    /// CropBox, inherited past passed entries (S1-103 P2); none — no CropBox. Taken past a passed
    /// entry and not equal to the MediaBox `media` — `pdf.by_standard`: gs has no CropBox there.
    /// Under the gs reading a direct array with an item gs reads as no number is the MediaBox, with
    /// `pdf.gs_repair`, when no `/CropBox` stands above its entry on the path and `/CropBox` does
    /// not differ on the page's paths (S1-119 D3).
    fn crop(&mut self, media: [Num; 4]) -> Result<Option<[Num; 4]>, Error> {
        let (record, passed) = self.taken(CROP, "/CropBox");
        let Some(record) = record else {
            return Ok(None);
        };
        if let Some(item) = self.gs_null_crop() {
            self.reader.warn(warning(
                &self.doc.store,
                GS_REPAIR,
                Some(self.page.holder),
                format!(
                    "/CropBox item {item} is null or refers to an undefined object: the media box \
                     is used, as gs does"
                ),
            ));
            return Ok(Some(media));
        }
        let media = Corners(media.map(|n| n.exact));
        let place = record.holder;
        let resolved = self.resolve(record, CROP)?;
        let corners = self.rect(&resolved, "CropBox", place)?;
        let media = media.normalized();
        if passed.any() && clip(Corners(corners.map(|n| n.exact)), media) != media {
            self.by_standard("CropBox", passed, "no CropBox");
        }
        Ok(Some(corners))
    }

    /// The item of the page's `/CropBox` that gs reads as no number, where gs draws the page at its
    /// MediaBox (S1-119 D3): the gs reading, nothing above the entry that holds it, no difference
    /// on the page's paths.
    fn gs_null_crop(&self) -> Option<usize> {
        let tree = &self.doc.tree;
        if !self.doc.gs_reading() || tree.differs(self.entry.record, CROP) {
            return None;
        }
        let link = tree.holding(self.entry, CROP)?;
        if link.up.is_some() {
            return None;
        }
        tree.gs_null_item(&self.doc.store, link.record, CROP)
    }

    /// `/Rotate`, inherited past passed entries (S1-103 P2); none — 0. Taken past a passed entry
    /// and not 0 — `pdf.by_standard`: gs rotates by 0 there.
    fn rotate(&mut self) -> Result<u16, Error> {
        let (record, passed) = self.taken(ROTATE, "/Rotate");
        // S1-121 D6 (measure `s1121_stop`, `n117-rot_anc_m`): under the stop variant a page without
        // its own `/Rotate` that passes an ancestor's null or undefined one refuses; the page's own
        // passed entry does not stop (`rot_m`, `rot_n`, `rot_n_anc`; `p95-rotate_m_anc`).
        if self.reader.gs_stop
            && passed.any()
            && matches!(self.page.attrs.get(ROTATE), Some(Raw::Absent))
        {
            return Err(malformed(
                &self.doc.store,
                Some(self.page.holder),
                format!(
                    "/Rotate inherited from an ancestor whose entry is null or refers to a missing object{STOP}"
                ),
            ));
        }
        let Some(record) = record else {
            return Ok(0);
        };
        let rotate = self.rotate_of(record)?;
        if passed.any() && rotate != 0 {
            self.by_standard("Rotate", passed, "rotation 0");
        }
        Ok(rotate)
    }

    /// The `/Rotate` of the entry `record` by the Ghostscript rule: a name and other types — 0; not
    /// a multiple of 90 or real — `pdf.rotate`; outside the Ghostscript working range — also
    /// `pdf.gs_limit`, the value exact by the formula.
    fn rotate_of(&mut self, record: &'d Record) -> Result<u16, Error> {
        let file = &self.doc.store;
        let place = Some(record.holder);
        let resolved = self.resolve(record, ROTATE)?;
        let object = match &resolved {
            Resolved::Object(object) => Some(*object),
            Resolved::Parsed(parsed) => match &parsed.body {
                Body::Object(object) => Some(object),
                Body::Stream(_) => None,
            },
            _ => None,
        };
        let mut warn = |code: &'static str, text: String| {
            self.reader.warn(warning(file, code, place, text));
        };
        let (rotate, exact, limit) = match object {
            Some(Object::Int(value)) => (
                rotate_int(*value),
                value % 90 == 0,
                value.unsigned_abs() > 2_000_000_000,
            ),
            Some(Object::Real(value)) => {
                let value = value.value();
                if !value.is_finite() {
                    warn(
                        "pdf.rotate",
                        String::from(
                            "/Rotate is not an integer multiple of 90 (Table 30): rotation 0",
                        ),
                    );
                    warn(
                        "pdf.gs_limit",
                        String::from(
                            "no gs reference: /Rotate is outside the number range; rotation 0",
                        ),
                    );
                    return Ok(0);
                }
                (rotate_real(value), false, value.abs() >= 16_777_216.0)
            }
            other => {
                let kind = match (&resolved, other) {
                    (Resolved::Bad { kind, .. }, _) => kind,
                    (_, other) => kind_of(other),
                };
                warn(
                    "pdf.rotate",
                    format!("/Rotate is not a number ({kind}): rotation 0, as gs does"),
                );
                return Ok(0);
            }
        };
        if !exact {
            warn(
                "pdf.rotate",
                format!(
                    "/Rotate is not an integer multiple of 90 (Table 30): rotation {rotate}, as gs does"
                ),
            );
        }
        if limit {
            warn(
                "pdf.gs_limit",
                format!(
                    "no gs reference: /Rotate is outside the Ghostscript working range; rotation {rotate} exactly by the formula"
                ),
            );
        }
        Ok(rotate)
    }

    /// `/UserUnit` — only on a page (Table 30): none or `null` — 1.0; ≤ 0 — a refusal; another type
    /// — `pdf.user_unit` and 1.0, as in Ghostscript. The raw value is from the page entry, the
    /// reference was read at open.
    fn user_unit(&mut self) -> Result<Num, Error> {
        const ONE: Num = Num {
            exact: 1.0,
            gs: 1.0,
            beyond: false,
        };
        let file = &self.doc.store;
        let place = Some(self.page.holder);
        let resolved = self.resolve_raw(&self.page.user_unit)?;
        let kind = match &resolved {
            Resolved::Null => return Ok(ONE),
            Resolved::Missing(target) => {
                self.reader.missing(place, "/UserUnit", *target, ABSENT);
                return Ok(ONE);
            }
            Resolved::Object(Object::Null) => return Ok(ONE),
            Resolved::Object(object) => kind_of(Some(object)),
            Resolved::Parsed(parsed) => match &parsed.body {
                Body::Object(Object::Null) => return Ok(ONE),
                Body::Object(object) => kind_of(Some(object)),
                Body::Stream(_) => kind_of(None),
            },
            Resolved::Stream => kind_of(None),
            Resolved::Bad { kind, .. } => kind,
            Resolved::Holder => kind_of(None),
        };
        let number = match &resolved {
            Resolved::Object(object) => num_of(object),
            Resolved::Parsed(parsed) => match &parsed.body {
                Body::Object(object) => num_of(object),
                Body::Stream(_) => None,
            },
            _ => None,
        };
        let value = match number {
            Some(value) => Some(value),
            None => {
                self.reader.warn(warning(
                    file,
                    "pdf.user_unit",
                    place,
                    format!("/UserUnit is not a number ({kind}): 1.0, as gs does"),
                ));
                return Ok(ONE);
            }
        };
        match value {
            Some(value) if value.exact > 0.0 && value.exact.is_finite() => Ok(value),
            _ => Err(malformed(
                file,
                place,
                "/UserUnit is not a positive number (Table 30)",
            )),
        }
    }

    /// `/Resources` (§7.7.3.4): the nearest entry along the `/Kids` path whose value is neither
    /// null nor a reference to a null or to an undefined object (§7.3.7, §7.3.10; S1-95 P2, N5
    /// A2); nowhere — `pdf.resources` and empty resources; a non-dictionary — a refusal. An
    /// ancestor's value taken past a null or missing entry — `pdf.by_standard`: gs draws such a
    /// page with no resources.
    fn resources(&mut self, page: &Value) -> Result<Resources<'d>, Error> {
        let doc = self.doc;
        let file = &doc.store;
        // Passed entries: some null, some a reference to an undefined object.
        let mut null = false;
        let mut missing = false;
        let mut at = self.entry.read.get(RESOURCES).copied().flatten();
        while let Some(Link { record, up, .. }) = at.and_then(|index| doc.tree.links.get(index)) {
            at = *up;
            let Some(record) = doc.tree.records.get(*record) else {
                continue;
            };
            let resolved = self.resolve(record, RESOURCES)?;
            let resolved = match resolved {
                Resolved::Null => {
                    null = true;
                    continue;
                }
                Resolved::Missing(target) => {
                    self.reader
                        .missing(Some(record.holder), "/Resources", target, ABSENT);
                    missing = true;
                    continue;
                }
                Resolved::Parsed(parsed) if matches!(parsed.body, Body::Object(Object::Null)) => {
                    null = true;
                    continue;
                }
                // The same null, already read for a page attribute (`tree.derefs`).
                Resolved::Object(Object::Null) => {
                    null = true;
                    continue;
                }
                other => other,
            };
            let resources = self.found(page, record, resolved)?;
            if null || missing {
                let why = match (null, missing) {
                    (true, true) => "null and a reference to a missing object (§7.3.10) are",
                    (false, true) => "a reference to a missing object is null (§7.3.10), so it is",
                    _ => "null is",
                };
                self.reader.warn(warning(
                    file,
                    "pdf.by_standard",
                    Some(self.page.holder),
                    format!(
                        "standard: /Resources {why} an absent key (§7.3.7), resources are inherited from an ancestor (§7.7.3.4); gs draws the page with no resources"
                    ),
                ));
            }
            return Ok(resources);
        }
        let text = if null || missing {
            "the page and its ancestors have no /Resources but null or a missing object (§7.3.7, §7.3.10): resources are empty"
        } else {
            "the page and its ancestors have no /Resources (Table 30): resources are empty"
        };
        self.reader
            .warn(warning(file, "pdf.resources", Some(self.page.holder), text));
        Ok(Resources::empty(doc))
    }

    /// The resources of a holder whose value is neither null nor missing; a non-dictionary — a
    /// refusal.
    fn found(
        &mut self,
        page: &Value,
        record: &'d Record,
        resolved: Resolved<'d>,
    ) -> Result<Resources<'d>, Error> {
        let doc = self.doc;
        let file = &doc.store;
        let place = Some(record.holder);
        let refuse = |kind: &str| {
            malformed(
                file,
                place,
                format!("page /Resources is not a dictionary: {kind}"),
            )
        };
        match resolved {
            Resolved::Null => Err(refuse("null")),
            Resolved::Missing(target) => Err(malformed(
                file,
                place,
                format!("/Resources refers to a missing object {}", number(target)),
            )),
            Resolved::Parsed(parsed) => {
                let id = match record.attrs.get(RESOURCES) {
                    Some(Raw::Value(Object::Ref(id))) => *id,
                    _ => return Err(refuse("reference")),
                };
                match &parsed.body {
                    Body::Object(Object::Dict(_)) => {
                        Ok(Resources::new(doc, Value::whole(parsed, id)))
                    }
                    Body::Object(other) => Err(refuse(kind_of(Some(other)))),
                    Body::Stream(_) => Err(refuse("stream")),
                }
            }
            Resolved::Holder if std::ptr::eq(record, self.page) => {
                Ok(Resources::new(doc, page.child(Step::key(b"Resources"))))
            }
            Resolved::Holder => {
                // An inherited direct `/Resources` — from the node's pinned holder (brief S1-32,
                // R3).
                let parsed = match &record.pinned {
                    Some(pinned) => pinned.0.clone(),
                    None => self.reader.get(record.holder)?.ok_or_else(|| {
                        malformed(file, place, "object with /Resources is missing")
                    })?,
                };
                let mut path = record.path.clone();
                path.push(Step::key(b"Resources"));
                Ok(Resources::new(doc, Value::new(parsed, record.holder, path)))
            }
            Resolved::Object(object) => Err(refuse(kind_of(Some(object)))),
            Resolved::Stream => Err(refuse("stream")),
            Resolved::Bad { kind, .. } => Err(refuse(kind)),
        }
    }
}
