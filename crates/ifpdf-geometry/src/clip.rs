//! Clip nodes (D7; ISO 32000-2, 8.5.4): each node of a paint's clip chain gets a sequential id at
//! first sight and stores its own geometry in default user space.
use std::collections::HashMap;
use std::sync::Arc;

use ifpdf_content::{Clip, FillRule};

use crate::store::{Placed, Seg};

/// The own geometry of a clip node.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shape {
    /// An axis-aligned rectangle `[x0, y0, x1, y1]`.
    Rect([f64; 4]),
    /// A path in default user space under its rule.
    Path { segs: Arc<[Seg]>, rule: FillRule },
    /// The glyphs of a text clip, each under non-zero; none: the node clips everything away.
    Text(Vec<Placed>),
    /// A point not finite after the CTM: the objects under the node are dropped (D22).
    Broken,
}

/// A clip node.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Node {
    pub(crate) parent: Option<u32>,
    pub(crate) shape: Shape,
    /// The box of the node's region: its own box within its parent's.
    pub(crate) bounds: [f64; 4],
    /// The node or one above it is [`Shape::Broken`].
    pub(crate) broken: bool,
}

/// The nodes of a walk. The walker holds each node's `Arc` until the walk ends, so the address
/// that recognises a node is never reused.
#[derive(Default)]
pub(crate) struct Clips {
    pub(crate) nodes: Vec<Node>,
    ids: HashMap<usize, u32>,
    held: Vec<Arc<Clip>>,
}

fn address(clip: &Arc<Clip>) -> usize {
    Arc::as_ptr(clip).cast::<()>() as usize
}

impl Clips {
    /// The id of a node seen before; `Ok(None)` for `Clip::Page`.
    pub(crate) fn known(&self, clip: &Arc<Clip>) -> Option<u32> {
        self.ids.get(&address(clip)).copied()
    }

    /// The nodes of `clip`'s chain not seen yet, outermost first.
    pub(crate) fn unseen(&self, clip: &Arc<Clip>) -> Vec<Arc<Clip>> {
        let mut out = Vec::new();
        let mut at = Some(clip);
        while let Some(node) = at {
            if matches!(**node, Clip::Page) || self.ids.contains_key(&address(node)) {
                break;
            }
            out.push(Arc::clone(node));
            at = node.parent();
        }
        out.reverse();
        out
    }

    /// Adds `clip` with its own shape; its parent is known already.
    pub(crate) fn add(&mut self, clip: Arc<Clip>, shape: Shape, own: [f64; 4]) -> u32 {
        let parent = clip.parent().and_then(|parent| self.known(parent));
        let above = parent.and_then(|id| self.nodes.get(id as usize));
        let bounds = match above {
            Some(node) => meet(own, node.bounds),
            None => own,
        };
        let broken = matches!(shape, Shape::Broken) || above.is_some_and(|node| node.broken);
        let id = u32::try_from(self.nodes.len()).unwrap_or(u32::MAX);
        self.nodes.push(Node {
            parent,
            shape,
            bounds,
            broken,
        });
        self.ids.insert(address(&clip), id);
        self.held.push(clip);
        id
    }

    pub(crate) fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.get(id as usize)
    }
}

/// The intersection of two boxes; empty when `x0 > x1` or `y0 > y1`.
pub(crate) fn meet(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

/// The rectangle a closed subpath of four axis-aligned sides is, if it is one.
pub(crate) fn rectangle(segs: &[Seg]) -> Option<[f64; 4]> {
    let mut points = Vec::with_capacity(5);
    for (at, seg) in segs.iter().enumerate() {
        match (at, seg) {
            (0, Seg::Move(p)) => points.push(*p),
            (0, _) => return None,
            (_, Seg::Line(p)) => points.push(*p),
            (_, Seg::Close) if at + 1 == segs.len() => {}
            _ => return None,
        }
    }
    if points.len() == 5 && points.first() == points.last() {
        points.pop();
    }
    let [a, b, c, d] = <[[f64; 2]; 4]>::try_from(points).ok()?;
    let sides = [(a, b), (b, c), (c, d), (d, a)];
    let flat = |(p, q): ([f64; 2], [f64; 2])| p[1] == q[1] && p[0] != q[0];
    let upright = |(p, q): ([f64; 2], [f64; 2])| p[0] == q[0] && p[1] != q[1];
    let even = sides.iter().step_by(2).all(|side| flat(*side))
        && sides.iter().skip(1).step_by(2).all(|side| upright(*side));
    let odd = sides.iter().step_by(2).all(|side| upright(*side))
        && sides.iter().skip(1).step_by(2).all(|side| flat(*side));
    (even || odd).then(|| {
        [
            a[0].min(c[0]),
            a[1].min(c[1]),
            a[0].max(c[0]),
            a[1].max(c[1]),
        ]
    })
}
