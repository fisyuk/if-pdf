//! Decoded page parts kept between renders (brief S1-178, P1): the ICC links of the colour
//! converter and the decoded image rows of one document, in a bounded store.

use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use ifpdf_color::{LinkKey, LinkStore, LinkTable, SharedLink};
use ifpdf_model::{Document, ObjId};

use crate::image::Kept;
use crate::{ColorLimits, KeepBlack, Options, PageRecord, Profiles};

/// What a render decodes once and can serve again, kept for one document: the ICC links of the
/// colour converter and the decoded image rows at any resolution, and per page and options the
/// page record: what the render derived from the page's content before rasterisation.
///
/// A render whose [`Options::kept`] names the store gives the same result as a fresh render of the
/// same document, page and options, byte for byte: the same plates, warnings, repairs, counters
/// and refusals. A served entry replaces only its creation (the link build, the image decode);
/// every counter and limit check of the creation runs as in a fresh render. Only the actual work
/// that the `*_measured` functions report as their second value is lower.
///
/// - **One document.** A render uses the store only when its `doc` is the kept document (the same
///   `Document` value, [`KeptDocument::document`]); another document renders as without the store.
///   The store holds an `Arc` of the document: while it lives the document cannot be edited or
///   dropped.
/// - **One `Profiles` value.** A link is kept for the colour configuration of the render
///   ([`Options::profiles`], [`Options::color`], [`Options::draft`], [`Options::bpc`],
///   [`Options::keep_black`], the colour keys, [`Options::color_gs`] and its rollback). `Profiles`
///   compares by pointer: a caller reuses one `Profiles` value across the renders of a store; a new
///   one is another configuration and builds its links again.
/// - **Bound.** The store holds at most `limit` bytes (the links' transform memory, the image rows
///   and their notes), the least recently used entries evicted first; an entry larger than the
///   limit is not kept, `0` keeps nothing. The store's bytes are outside the render's `memory`
///   limit. An image record is not reserved before its decode: it grows with the decoded rows
///   and is dropped once it would pass the limit or [`crate::Limits::image_bytes`].
/// - **Windows and levels.** A page record is kept per page and per options, the
///   [`Options::window`] aside: every window of one resolution (a zoom level of a viewer) shares
///   it, and a tile of a kept level replays only the rasterisation of the page's fill list. Records
///   of several resolutions live at once, evicted least recently used first with the other entries.
/// - **Not served.** A record serves only a render whose fresh path is the fill list in one pass
///   ([`Options::threads`] above 1 or [`Options::band_rows`] set, and a page taller than one band,
///   or a window that leaves out page rows (or columns of a composed page)) and whose own planes'
///   memory, with the record's largest need of the content's run above it, is within
///   [`crate::Limits::memory`]. A whole page painted in one band and a render in several passes
///   ([`crate::render_rows`]) render fresh, with links and images still served.
///   [`KeptStats::pages`] counts the records, [`KeptStats::page_hits`] the renders served.
/// - **Entries of other crates.** [`KeptDocument::entry`] keeps a value another crate builds for
///   this document (the preview's output link), counted and evicted with the rest.
/// - **External data.** An image stream with `/F` (its data in an external file, ISO 32000-2,
///   7.3.8.2) is not kept: it is decoded on every render, so a changed file is never served.
/// - **Threads.** A clone shares the store. Renders of one store may run at once on several
///   threads; the store is locked only to look up, put and evict.
///
/// ```no_run
/// use std::sync::Arc;
///
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_render::{KeptDocument, Options, render};
///
/// let bytes = std::fs::read("in.pdf").unwrap();
/// let doc = Arc::new(Document::open(Bytes::from(bytes), &Limits::default()).unwrap());
/// // One store per document, at most 256 MiB.
/// let kept = KeptDocument::new(doc.clone(), 256 << 20);
/// let page = doc.page(1).unwrap().unwrap();
/// for dpi in [72, 150] {
///     let mut options = Options::new(dpi);
///     options.kept = Some(kept.clone());
///     let rendered = render(&doc, &page, &options).unwrap();
///     println!("{dpi} dpi: {} plates", rendered.plates.planes.len());
/// }
/// println!("{:?}", kept.stats());
/// ```
#[derive(Clone)]
pub struct KeptDocument(Arc<Inner>);

/// The counters of a [`KeptDocument`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KeptStats {
    /// The bytes the entries hold now.
    pub held: u64,
    /// The entries now.
    pub items: u64,
    /// Lookups that found an entry. An image record over the `image_work` left is still counted,
    /// though the image is then decoded as without the store.
    pub hits: u64,
    /// Lookups that found no entry.
    pub misses: u64,
    /// Entries evicted by the limit.
    pub evicted: u64,
    /// The page records now (of [`KeptStats::items`]).
    pub pages: u64,
    /// Renders served from a page record: phase A skipped.
    pub page_hits: u64,
}

struct Inner {
    doc: Arc<Document>,
    limit: u64,
    store: Mutex<Store>,
}

#[derive(Default)]
struct Store {
    tick: u64,
    stats: KeptStats,
    /// The colour configurations with their link entries, by id.
    confs: BTreeMap<u64, Conf>,
    next: u64,
    entries: BTreeMap<EntryKey, Entry>,
    /// The keys compared by equality only (page records, values of other crates), by the id of
    /// their [`EntryKey::Keyed`] entry.
    keys: BTreeMap<u64, Box<dyn Any + Send + Sync>>,
    /// The entries by their last use: the least recent first.
    order: BTreeMap<u64, EntryKey>,
}

struct Conf {
    config: Arc<Config>,
    /// The link entries of the configuration.
    links: u64,
}

/// The colour configuration of a render: the [`Options`] fields from which the render builds the
/// options of its colour converter. A link is served only to a render of an equal configuration
/// (brief S1-178, D4), compared by the equality of `Options`; the store holds the clones, so a
/// field compared by pointer ([`Profiles`]) cannot match a new value at a reused address.
#[derive(Clone, PartialEq)]
struct Config {
    profiles: Profiles,
    /// Whole: `icc_memory` and `profile_bytes` refuse inside the link build, whose peak
    /// `ifpdf-icc` does not report, so a hit could not replay their refusal.
    color: ColorLimits,
    draft: bool,
    bpc: bool,
    keep_black: KeepBlack,
    keys_color: Option<Arc<ifpdf_color::Overrides>>,
    color_gs: ifpdf_color::ColorGs,
    rollback_color_gs: ifpdf_color::ColorGs,
}

impl Config {
    fn of(options: &Options) -> Config {
        Config {
            profiles: options.profiles.clone(),
            color: options.color,
            draft: options.draft,
            bpc: options.bpc,
            keep_black: options.keep_black,
            keys_color: options.keys.color.clone(),
            color_gs: options.color_gs,
            rollback_color_gs: options.rollback.color_gs,
        }
    }
}

/// The key of a decoded image record (brief S1-178, D4). The rows of a decode depend on:
/// - `id`, `row_bytes`, `height`: the key of the pass record (S1-75 P3): the image stream after
///   the choice of `/Alternates` (for a mask, the mask stream) and the row slicing;
/// - `mask`: the stream is decoded as a soft or stencil mask, whose decoding faults refuse where
///   an image's are drawn (S1-165 D6);
/// - `image_bytes`, `codec_memory` ([`crate::Limits`]): the decode reads them as budgets inside
///   the codecs (the Flate output budget, the DCT and JPX decoder caps), not only as a final
///   check; they are not resolution limits ([`crate::Limits::for_dpi`] keeps them).
///
/// The [`ifpdf_image::Layout`] of the opened image (the dictionary, the codec header, the colour
/// space after `/Default*`) is held by the record and must be equal at a hit. `image_work` is not
/// in the key: a hit is served only when the work left covers the record's charge, else the image
/// is decoded as without the store.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ImageKey {
    pub(crate) id: ObjId,
    pub(crate) row_bytes: usize,
    pub(crate) height: u32,
    pub(crate) mask: bool,
    pub(crate) image_bytes: u64,
    pub(crate) codec_memory: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EntryKey {
    Link(u64, LinkKey),
    Image(ImageKey),
    /// A key compared by equality only ([`Store::keys`]): a page record or a value of another
    /// crate (brief S1-178 P2, D12, D15).
    Keyed(u64),
}

enum Value {
    Link(SharedLink),
    Image(ifpdf_image::Layout, Arc<Kept>),
    /// A value of another crate (D15).
    Other(Arc<dyn Any + Send + Sync>),
    /// A page record (P2, D9).
    Page(Arc<PageRecord>),
}

struct Entry {
    value: Value,
    bytes: u64,
    tick: u64,
}

impl KeptDocument {
    /// A store for `doc` holding at most `limit` bytes; `0` keeps nothing.
    pub fn new(doc: Arc<Document>, limit: u64) -> KeptDocument {
        KeptDocument(Arc::new(Inner {
            doc,
            limit,
            store: Mutex::new(Store::default()),
        }))
    }

    /// The kept document: a render uses the store only for it.
    pub fn document(&self) -> &Arc<Document> {
        &self.0.doc
    }

    /// The counters now.
    pub fn stats(&self) -> KeptStats {
        let store = self.0.store.lock().unwrap_or_else(|e| e.into_inner());
        KeptStats {
            held: store.stats.held,
            items: store.entries.len() as u64,
            pages: store
                .entries
                .values()
                .filter(|entry| matches!(entry.value, Value::Page(_)))
                .count() as u64,
            ..store.stats
        }
    }

    /// A value another crate keeps for this document (brief S1-178 P2, D15), looked up by the
    /// type and the equality of `key`. On a miss `build` gives the value and its bytes; the value
    /// is put when the bytes fit the limit, and counted and evicted with the store's other
    /// entries. A failed build puts nothing. Lookups count as [`KeptStats::hits`] and
    /// [`KeptStats::misses`]. A value of one key type and another value type is not served: the
    /// value is built again and replaces it.
    pub fn entry<K, T, E>(
        &self,
        key: K,
        build: impl FnOnce() -> Result<(T, u64), E>,
    ) -> Result<Arc<T>, E>
    where
        K: Any + PartialEq + Send + Sync,
        T: Any + Send + Sync,
    {
        if let Some(mut store) = self.lock() {
            let found = match store.keyed(&key) {
                Some(id) => match store.get(&EntryKey::Keyed(id)) {
                    Some(Value::Other(value)) => value.clone().downcast::<T>().ok(),
                    _ => None,
                },
                None => None,
            };
            match found {
                Some(value) => {
                    store.stats.hits += 1;
                    return Ok(value);
                }
                None => store.stats.misses += 1,
            }
        }
        let (value, bytes) = build()?;
        let value = Arc::new(value);
        if let Some(mut store) = self.lock() {
            let shared: Arc<dyn Any + Send + Sync> = value.clone();
            store.put_keyed(self.0.limit, key, Value::Other(shared), bytes);
        }
        Ok(value)
    }

    /// Drop every entry; the counters of hits, misses and evictions stay.
    pub fn clear(&self) {
        let mut store = self.0.store.lock().unwrap_or_else(|e| e.into_inner());
        store.entries.clear();
        store.order.clear();
        store.confs.clear();
        store.keys.clear();
        store.stats.held = 0;
    }

    /// The store lock; `None` when poisoned: the render goes on as without the store.
    fn lock(&self) -> Option<MutexGuard<'_, Store>> {
        self.0.store.lock().ok()
    }

    /// The link table of the configuration of `options` (brief S1-178, step 3).
    pub(crate) fn links(&self, options: &Options) -> LinkTable {
        let config = Config::of(options);
        let found = self.lock().map(|mut store| {
            match store.confs.iter().find(|(_, conf)| *conf.config == config) {
                Some((id, conf)) => (*id, conf.config.clone()),
                None => {
                    let id = store.next;
                    store.next += 1;
                    let config = Arc::new(config.clone());
                    store.confs.insert(
                        id,
                        Conf {
                            config: config.clone(),
                            links: 0,
                        },
                    );
                    (id, config)
                }
            }
        });
        let (id, config) = found.unwrap_or((u64::MAX, Arc::new(config)));
        LinkTable::new(Arc::new(Links {
            kept: self.clone(),
            id,
            config,
        }))
    }

    /// The image record of `key` when its layout is `layout` (a hit), else a miss.
    pub(crate) fn image(&self, key: &ImageKey, layout: &ifpdf_image::Layout) -> Option<Arc<Kept>> {
        let mut store = self.lock()?;
        let key = EntryKey::Image(key.clone());
        let found = match store.get(&key) {
            Some(Value::Image(held, record)) if held == layout => Some(record.clone()),
            _ => None,
        };
        match found {
            Some(_) => store.stats.hits += 1,
            None => store.stats.misses += 1,
        }
        found
    }

    /// The page record of `key` (a hit, its place refreshed), else a miss (brief S1-178 P2, D12).
    pub(crate) fn page(&self, key: &PageKey) -> Option<Arc<PageRecord>> {
        let mut store = self.lock()?;
        let found = match store.keyed(key) {
            Some(id) => match store.get(&EntryKey::Keyed(id)) {
                Some(Value::Page(record)) => Some(record.clone()),
                _ => None,
            },
            None => None,
        };
        match found {
            Some(_) => store.stats.hits += 1,
            None => store.stats.misses += 1,
        }
        found
    }

    /// A render served from a page record.
    pub(crate) fn served(&self) {
        if let Some(mut store) = self.lock() {
            store.stats.page_hits += 1;
        }
    }

    /// Put a page record of `bytes` (brief S1-178 P2, D12): it replaces the record of an equal key.
    pub(crate) fn put_page(&self, key: PageKey, record: Arc<PageRecord>, bytes: u64) {
        if let Some(mut store) = self.lock() {
            store.put_keyed(self.0.limit, key, Value::Page(record), bytes);
        }
    }

    /// The limit of the store, bytes.
    pub(crate) fn limit(&self) -> u64 {
        self.0.limit
    }

    /// Put a whole image record of a decode.
    pub(crate) fn put_image(&self, key: &ImageKey, layout: ifpdf_image::Layout, record: Arc<Kept>) {
        let bytes = record.bytes();
        if let Some(mut store) = self.lock() {
            store.put(
                self.0.limit,
                EntryKey::Image(key.clone()),
                Value::Image(layout, record),
                bytes,
                None,
            );
        }
    }
}

/// The key of a page record (brief S1-178 P2, D10): the page (its number and every field a render
/// reads), the pass mode (in memory or streaming), and the whole [`Options`] except `window`,
/// `cancel` and `kept`, compared by equality. The clone holds no store: a key holding `kept` would
/// hold its own store in an `Arc` cycle, and no store or document would ever be freed.
#[derive(PartialEq)]
pub(crate) struct PageKey {
    number: usize,
    id: Option<ObjId>,
    media: ifpdf_model::Rect,
    crop: ifpdf_model::Rect,
    rotate: u16,
    user_unit: f64,
    streaming: bool,
    options: Options,
}

impl PageKey {
    pub(crate) fn of(page: &ifpdf_model::Page<'_>, options: &Options, streaming: bool) -> PageKey {
        PageKey {
            number: page.number(),
            id: page.id(),
            media: page.media_box(),
            crop: page.crop_box(),
            rotate: page.rotate(),
            user_unit: page.user_unit(),
            streaming,
            options: Options {
                kept: None,
                window: None,
                cancel: ifpdf_host::Cancel::default(),
                ..options.clone()
            },
        }
    }
}

/// The store a render uses: `options.kept` when `doc` is its document (brief S1-178, D1).
pub(crate) fn of(doc: &Document, options: &Options) -> Option<KeptDocument> {
    options
        .kept
        .as_ref()
        .filter(|kept| std::ptr::eq(doc, &**kept.document()))
        .cloned()
}

impl Store {
    /// The value of `key` with an access.
    fn get(&mut self, key: &EntryKey) -> Option<&Value> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.get_mut(key)?;
        self.order.remove(&entry.tick);
        entry.tick = tick;
        self.order.insert(tick, key.clone());
        Some(&entry.value)
    }

    /// The id of the keyed entry whose key equals `key`.
    fn keyed<K: Any + PartialEq>(&self, key: &K) -> Option<u64> {
        self.keys
            .iter()
            .find(|(_, held)| held.downcast_ref::<K>() == Some(key))
            .map(|(id, _)| *id)
    }

    /// Put a keyed entry: it replaces the entry of an equal key, with the accounting of
    /// [`Store::put`].
    fn put_keyed<K: Any + PartialEq + Send + Sync>(
        &mut self,
        limit: u64,
        key: K,
        value: Value,
        bytes: u64,
    ) {
        let id = match self.keyed(&key) {
            Some(id) => id,
            None => {
                self.next += 1;
                self.next - 1
            }
        };
        let key_of = EntryKey::Keyed(id);
        // The entry it replaces leaves first, with its key.
        let _replaced = self.remove(&key_of);
        if bytes > limit {
            return;
        }
        self.keys.insert(id, Box::new(key));
        self.put(limit, key_of, value, bytes, None);
    }

    /// Remove the entry of `key`: its bytes leave `held`, a link leaves its configuration, and a
    /// configuration without links leaves the store; a keyed entry takes its key along.
    fn remove(&mut self, key: &EntryKey) -> Option<Entry> {
        let entry = self.entries.remove(key)?;
        self.order.remove(&entry.tick);
        self.stats.held = self.stats.held.saturating_sub(entry.bytes);
        if let EntryKey::Keyed(id) = key {
            self.keys.remove(id);
        }
        if let EntryKey::Link(id, _) = key
            && let Some(conf) = self.confs.get_mut(id)
        {
            conf.links = conf.links.saturating_sub(1);
            if conf.links == 0 {
                self.confs.remove(id);
            }
        }
        Some(entry)
    }

    /// Put an entry (brief S1-178, D6): it replaces an entry of the same key; an entry larger than
    /// the limit is not kept; then the least recently used entries leave until `held ≤ limit`.
    /// `config` is the configuration of a link, re-entered when it has left meanwhile.
    fn put(
        &mut self,
        limit: u64,
        key: EntryKey,
        value: Value,
        bytes: u64,
        config: Option<&Arc<Config>>,
    ) {
        // A second put of one key (two renders created it at once) replaces the first.
        let _replaced = self.remove(&key);
        if bytes > limit {
            return;
        }
        if let (EntryKey::Link(id, _), Some(config)) = (&key, config) {
            self.confs
                .entry(*id)
                .or_insert_with(|| Conf {
                    config: config.clone(),
                    links: 0,
                })
                .links += 1;
        }
        self.tick += 1;
        let tick = self.tick;
        self.order.insert(tick, key.clone());
        self.entries.insert(key, Entry { value, bytes, tick });
        self.stats.held = self.stats.held.saturating_add(bytes);
        while self.stats.held > limit {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            self.remove(&oldest);
            self.stats.evicted += 1;
        }
    }
}

/// The link table of one configuration in one render (brief S1-178, step 1).
struct Links {
    kept: KeptDocument,
    id: u64,
    config: Arc<Config>,
}

impl LinkStore for Links {
    fn get(&self, key: &LinkKey) -> Option<SharedLink> {
        let mut store = self.kept.lock()?;
        let found = match store.get(&EntryKey::Link(self.id, key.clone())) {
            Some(Value::Link(link)) => Some(link.clone()),
            _ => None,
        };
        match found {
            Some(_) => store.stats.hits += 1,
            None => store.stats.misses += 1,
        }
        found
    }

    fn put(&self, key: LinkKey, link: SharedLink, bytes: u64) {
        if let Some(mut store) = self.kept.lock() {
            store.put(
                self.kept.0.limit,
                EntryKey::Link(self.id, key),
                Value::Link(link),
                bytes,
                Some(&self.config),
            );
        }
    }
}

impl Drop for Links {
    /// The render ends: a configuration it left without links leaves the store (D6).
    fn drop(&mut self) {
        if let Some(mut store) = self.kept.lock()
            && store
                .confs
                .get(&self.id)
                .is_some_and(|conf| conf.links == 0)
        {
            store.confs.remove(&self.id);
        }
    }
}

impl fmt::Debug for KeptDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeptDocument")
            .field("limit", &self.0.limit)
            .field("stats", &self.stats())
            .finish()
    }
}

/// Any two stores compare equal, as [`Options::cancel`]: the equality of `Options` compares the
/// settings.
impl PartialEq for KeptDocument {
    fn eq(&self, _: &KeptDocument) -> bool {
        true
    }
}

const _: fn() = || {
    fn shared<T: Clone + Send + Sync>() {}
    shared::<KeptDocument>();
};
