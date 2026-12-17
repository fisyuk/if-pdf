//! S1-233 P3A (A): whole clip areas kept in the prepared page (`design.md`, 'P3A audit'). A put
//! keeps each build of a clip node over the page's base, a rectangle too (S1-238 (R)), under the
//! record's copy of the node; a served call about to make the same build takes the record where
//! its room covers the build's need, and leaves what the build leaves: `far`, the work in the
//! page's count, the same area for the clip cache.
//!
//! The records of the shading draws (S1-238 (G)) share the budget and the charge with the areas.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_content::{Clip, GState};
use ifpdf_raster::{Area, Work};

use super::{Device, Outside, compose};
use crate::Error;
use crate::shading::Kept as KeptShade;

/// One kept build of a clip node over the page's base: the area itself (its memory counts at its
/// capacity, so no copy stands for it), the build's work with its need, the node's `far`.
#[derive(Clone)]
struct KeptArea {
    area: Arc<Area>,
    work: Work,
    far: bool,
}

/// The kept areas of a prepared page, in the order of the addresses of the record's nodes.
pub(crate) struct AreaRecord {
    list: Vec<(usize, KeptArea)>,
    /// The records of the shading draws, by the places their sites name ([`Outside::Shade`]).
    shades: Vec<Arc<KeptShade>>,
    /// The bytes as the allocator's blocks.
    pub(crate) bytes: u64,
}

/// The clip nodes a put or a replay gave the device and their record copies, by address: shared by
/// the holder of the nodes, which pairs them while it holds them, and the device.
#[derive(Clone, Default)]
pub(crate) struct Nodes(Rc<RefCell<HashMap<usize, usize>>>);

fn address(node: &Arc<Clip>) -> usize {
    Arc::as_ptr(node) as usize
}

impl Nodes {
    /// The device's node `node` stands for the record's `copy`.
    pub(crate) fn pair(&self, node: &Arc<Clip>, copy: &Arc<Clip>) {
        if matches!(**node, Clip::Path { .. }) {
            self.0.borrow_mut().insert(address(node), address(copy));
        }
    }

    /// The holder lets go of `node`: its address names no node of the record from here on.
    pub(crate) fn forget(&self, node: &Arc<Clip>) {
        self.0.borrow_mut().remove(&address(node));
    }

    /// The holder lets go of every node.
    pub(crate) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// The record's copy of `node`.
    fn copy_of(&self, node: &Arc<Clip>) -> Option<usize> {
        self.0.borrow().get(&address(node)).copied()
    }
}

/// What the device does with its whole clip builds.
pub(super) struct Areas {
    nodes: Nodes,
    book: Book,
}

enum Book {
    /// A put: the areas and the shading records so far, their blocks without the lists', and the
    /// bytes they may hold.
    Put {
        kept: HashMap<usize, KeptArea>,
        shades: Vec<Arc<KeptShade>>,
        blocks: u64,
        budget: u64,
    },
    /// A served call: the record and the builds taken from it.
    Served { record: Arc<AreaRecord>, count: u64 },
}

impl Device<'_> {
    /// A put: the whole clip areas of the nodes `nodes` pairs are kept from here on, at most
    /// `budget` bytes.
    pub(crate) fn keep_areas(&mut self, nodes: Nodes, budget: u64) {
        self.areas = Some(Areas {
            nodes,
            book: Book::Put {
                kept: HashMap::new(),
                shades: Vec::new(),
                blocks: 0,
                budget,
            },
        });
    }

    /// A put: the areas and shading records kept, `None` where there is none; no more are kept.
    pub(crate) fn take_areas(&mut self) -> Option<AreaRecord> {
        let Book::Put {
            kept,
            mut shades,
            blocks,
            ..
        } = self.areas.take()?.book
        else {
            return None;
        };
        if kept.is_empty() && shades.is_empty() {
            return None;
        }
        let mut list: Vec<(usize, KeptArea)> = kept.into_iter().collect();
        list.sort_unstable_by_key(|(copy, _)| *copy);
        crate::kept::fit(&mut list);
        crate::kept::fit(&mut shades);
        let bytes = blocks
            .saturating_add(crate::kept::vec_block(&list))
            .saturating_add(crate::kept::vec_block(&shades));
        Some(AreaRecord {
            list,
            shades,
            bytes,
        })
    }

    /// A replay: the whole clip builds of the nodes `nodes` pairs are taken from `record`.
    pub(crate) fn serve_areas(&mut self, nodes: Nodes, record: Arc<AreaRecord>) {
        self.areas = Some(Areas {
            nodes,
            book: Book::Served { record, count: 0 },
        });
    }

    /// The clip builds taken from the record so far, taken.
    pub(crate) fn take_areas_served(&mut self) -> u64 {
        match self.areas.as_mut().map(|areas| &mut areas.book) {
            Some(Book::Served { count, .. }) => std::mem::take(count),
            _ => 0,
        }
    }

    /// The whole area of `node` from the record in place of its build, where the record holds it
    /// and the room covers the build's need: under that room the build gives the same area and
    /// work ([`ifpdf_raster::clip::clip`]). Below the need the caller builds, and refuses as a
    /// fresh render.
    pub(super) fn kept_area(&mut self, node: &Arc<Clip>) -> Result<Option<Arc<Area>>, Error> {
        let found = match &self.areas {
            Some(Areas {
                nodes,
                book: Book::Served { record, .. },
            }) => nodes.copy_of(node).and_then(|copy| {
                let at = (record.list.binary_search_by_key(&copy, |(copy, _)| *copy)).ok()?;
                record.list.get(at).map(|(_, kept)| kept.clone())
            }),
            _ => None,
        };
        let Some(KeptArea { area, work, far }) = found else {
            return Ok(None);
        };
        let room = self.raster_limits();
        if work.need.work > room.work || work.need.memory > room.memory {
            return Ok(None);
        }
        self.far |= far;
        self.account(&work)?;
        if let Some(Areas {
            book: Book::Served { count, .. },
            ..
        }) = &mut self.areas
        {
            *count += 1;
        }
        Ok(Some(area))
    }

    /// A put keeps the whole area `area` of `node`, built with `work`, where the budget holds it. A
    /// rectangle costs a slot of the list and its block, less than its path's walk at every call
    /// (S1-238 (R)).
    pub(super) fn keep_area(&mut self, node: &Arc<Clip>, area: &Arc<Area>, work: &Work, far: bool) {
        let Some(Areas {
            nodes,
            book:
                Book::Put {
                    kept,
                    shades,
                    blocks,
                    budget,
                },
        }) = &mut self.areas
        else {
            return;
        };
        let Some(copy) = nodes.copy_of(node) else {
            return;
        };
        if kept.contains_key(&copy) {
            return;
        }
        let more = blocks.saturating_add(crate::image::area_blocks(area));
        if more.saturating_add(lists(kept.len() + 1, shades.len())) > *budget {
            return;
        }
        *blocks = more;
        let area = Arc::clone(area);
        let work = *work;
        kept.insert(copy, KeptArea { area, work, far });
    }

    /// S1-238 (G): the site of a draw by a shading: in a put its place in the drawing's log, in a
    /// served call its record. Neither where the draw's pixels do not land in page device
    /// coordinates, nor the record where the painting would change state that a later drawing reads
    /// ([`Device::uncut_reads`]).
    pub(crate) fn shade_site(
        &mut self,
        state: &GState<'_>,
    ) -> (Option<usize>, Option<Arc<KeptShade>>) {
        let (at, planned) = self.site(false);
        if !self.cuttable() {
            return (None, None);
        }
        match &self.areas {
            Some(Areas {
                book: Book::Put { .. },
                ..
            }) => (at, None),
            Some(Areas {
                book: Book::Served { record, .. },
                ..
            }) if self.sites.shades => {
                let kept = match planned {
                    Some(Outside::Shade(k)) => record.shades.get(k as usize).map(Arc::clone),
                    _ => None,
                };
                let kept = kept.filter(|_| !self.uncut_reads(&compose::Look::of(state)));
                (None, kept)
            }
            _ => (None, None),
        }
    }

    /// A put keeps the record `kept` of the shading draw at the site `at`, where the budget it
    /// shares with the clip areas holds it.
    pub(crate) fn keep_shade(&mut self, at: usize, shade: KeptShade) {
        let Some(Areas {
            book:
                Book::Put {
                    kept,
                    shades,
                    blocks,
                    budget,
                },
            ..
        }) = &mut self.areas
        else {
            return;
        };
        let more = blocks.saturating_add(shade.blocks());
        if more.saturating_add(lists(kept.len(), shades.len() + 1)) > *budget {
            return;
        }
        let Ok(k) = u32::try_from(shades.len()) else {
            return;
        };
        *blocks = more;
        shades.push(Arc::new(shade));
        self.keep_site(at, Outside::Shade(k));
    }

    /// S1-238 (G): the shading draws of this call take the records of the prepared page.
    pub(crate) fn serve_shades(&mut self) {
        self.sites.shades = true;
    }

    /// A shading draw is answered from its record.
    pub(crate) fn shade_served(&mut self) {
        self.sites.shades_taken += 1;
    }

    /// The shading draws answered from their records so far.
    pub(crate) fn shades_taken(&self) -> u64 {
        self.sites.shades_taken
    }
}

/// The blocks of the lists of `areas` clip areas and `shades` shading records.
fn lists(areas: usize, shades: usize) -> u64 {
    crate::kept::block_of::<(usize, KeptArea)>(areas)
        .saturating_add(crate::kept::block_of::<Arc<KeptShade>>(shades))
}
