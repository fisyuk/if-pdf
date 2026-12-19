//! The static spatial index of a prepared page (D19): a uniform grid over `/MediaBox`, each cell
//! listing the objects whose bounds meet it (a box beyond `/MediaBox` falls in the border cells);
//! an object over more than [`MANY`] cells is kept in one list that every query scans.

/// Cells per side.
const SIDE: usize = 64;
/// The most cells an object is listed in.
const MANY: usize = 16;

#[derive(Debug, Default)]
pub(crate) struct Grid {
    origin: [f64; 2],
    cell: [f64; 2],
    cells: Vec<Vec<u32>>,
    big: Vec<u32>,
}

impl Grid {
    /// The grid of the objects' `bounds` (index = position); an empty or non-finite box is left
    /// out (it meets no query).
    pub(crate) fn new(media: [f64; 4], bounds: impl Iterator<Item = [f64; 4]>) -> Grid {
        let (x0, x1) = (media[0].min(media[2]), media[0].max(media[2]));
        let (y0, y1) = (media[1].min(media[3]), media[1].max(media[3]));
        let cell = |a: f64, z: f64| {
            let w = (z - a) / SIDE as f64;
            if w.is_finite() && w > 0.0 { w } else { 1.0 }
        };
        let mut grid = Grid {
            origin: [x0, y0],
            cell: [cell(x0, x1), cell(y0, y1)],
            cells: vec![Vec::new(); SIDE * SIDE],
            big: Vec::new(),
        };
        for (index, b) in bounds.enumerate() {
            let Ok(index) = u32::try_from(index) else {
                break;
            };
            if !(b[0] <= b[2] && b[1] <= b[3]) {
                continue;
            }
            let ([c0, r0], [c1, r1]) = (grid.at([b[0], b[1]]), grid.at([b[2], b[3]]));
            if (c1 - c0 + 1) * (r1 - r0 + 1) > MANY {
                grid.big.push(index);
                continue;
            }
            for row in r0..=r1 {
                for col in c0..=c1 {
                    if let Some(list) = grid.cells.get_mut(row * SIDE + col) {
                        list.push(index);
                    }
                }
            }
        }
        grid
    }

    /// The cell of a point, clamped to the grid (a NaN coordinate: the first cell).
    fn at(&self, p: [f64; 2]) -> [usize; 2] {
        let one = |v: f64, o: f64, w: f64| {
            let k = ((v - o) / w).floor();
            if k >= SIDE as f64 {
                SIDE - 1
            } else if k > 0.0 {
                k as usize
            } else {
                0
            }
        };
        [
            one(p[0], self.origin[0], self.cell[0]),
            one(p[1], self.origin[1], self.cell[1]),
        ]
    }

    /// The objects whose cells meet the box `q`, in paint order (a superset of those whose bounds
    /// meet it).
    pub(crate) fn find(&self, q: [f64; 4]) -> Vec<u32> {
        let mut found = self.big.clone();
        if self.cells.is_empty() {
            return found;
        }
        let ([c0, r0], [c1, r1]) = (self.at([q[0], q[1]]), self.at([q[2], q[3]]));
        for row in r0..=r1 {
            for col in c0..=c1 {
                if let Some(list) = self.cells.get(row * SIDE + col) {
                    found.extend_from_slice(list);
                }
            }
        }
        found.sort_unstable();
        found.dedup();
        found
    }
}
