//! The canvas geometry (brief S1-27, R7): rectangle, matrix, path, line. Own types: `kurbo` leaves
//! the graph together with Hayro.
use crate::error::{Error, finite, usage, within};

/// A rectangle `[llx lly urx ury]` in user units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub llx: f64,
    pub lly: f64,
    pub urx: f64,
    pub ury: f64,
}

impl Rect {
    pub fn new(llx: f64, lly: f64, urx: f64, ury: f64) -> Rect {
        Rect { llx, lly, urx, ury }
    }

    /// Finite numbers, not empty and not inverted: `llx < urx`, `lly < ury` (R5);
    /// otherwise `draw.box`.
    pub(crate) fn check(&self, what: &str) -> Result<(), Error> {
        let values = [self.llx, self.lly, self.urx, self.ury];
        if values.iter().any(|value| !value.is_finite()) {
            return Err(usage(
                "draw.box",
                format!("{what}: the number is not finite"),
            ));
        }
        if self.llx >= self.urx || self.lly >= self.ury {
            return Err(usage(
                "draw.box",
                format!(
                    "{what}: empty or inverted rectangle [{} {} {} {}]",
                    self.llx, self.lly, self.urx, self.ury
                ),
            ));
        }
        Ok(())
    }

    /// Inside `outer` (borders inclusive).
    pub(crate) fn inside(&self, outer: &Rect) -> bool {
        self.llx >= outer.llx
            && self.lly >= outer.lly
            && self.urx <= outer.urx
            && self.ury <= outer.ury
    }

    pub(crate) fn values(&self) -> [f64; 4] {
        [self.llx, self.lly, self.urx, self.ury]
    }
}

/// A matrix `[a b c d e f]` (§8.3.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine(pub [f64; 6]);

impl Affine {
    pub const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub fn translate(x: f64, y: f64) -> Affine {
        Affine([1.0, 0.0, 0.0, 1.0, x, y])
    }

    pub fn scale(x: f64, y: f64) -> Affine {
        Affine([x, 0.0, 0.0, y, 0.0, 0.0])
    }

    /// Rotation by `degrees` counterclockwise; sine and cosine from `libm` (decision
    /// 2026-11-28). Multiples of 90° give exact 0 and ±1.
    pub fn rotate(degrees: f64) -> Affine {
        let turns = degrees / 90.0;
        if turns.fract() == 0.0 && turns.is_finite() {
            let (sin, cos) = match (turns as i64).rem_euclid(4) {
                0 => (0.0, 1.0),
                1 => (1.0, 0.0),
                2 => (0.0, -1.0),
                _ => (-1.0, 0.0),
            };
            return Affine([cos, sin, -sin, cos, 0.0, 0.0]);
        }
        let radians = degrees.to_radians();
        let (sin, cos) = (libm::sin(radians), libm::cos(radians));
        Affine([cos, sin, -sin, cos, 0.0, 0.0])
    }

    /// `self` first, then `next`: `self × next` (§8.3.4).
    pub fn then(&self, next: &Affine) -> Affine {
        let [a, b, c, d, e, f] = self.0;
        let [a2, b2, c2, d2, e2, f2] = next.0;
        Affine([
            a * a2 + b * c2,
            a * b2 + b * d2,
            c * a2 + d * c2,
            c * b2 + d * d2,
            e * a2 + f * c2 + e2,
            e * b2 + f * d2 + f2,
        ])
    }

    /// The point `(x, y)` after the matrix.
    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    pub(crate) fn check(&self, what: &str) -> Result<(), Error> {
        for value in self.0 {
            finite(value, what)?;
        }
        Ok(())
    }
}

/// A path segment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(f64, f64),
    Line(f64, f64),
    Curve([f64; 6]),
    Rect(f64, f64, f64, f64),
    Close,
}

/// A path (§8.5.2): `m`, `l`, `c`, `re`, `h`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    segments: Vec<Segment>,
}

impl Path {
    pub fn new() -> Path {
        Path::default()
    }

    pub fn move_to(&mut self, x: f64, y: f64) -> &mut Path {
        self.segments.push(Segment::Move(x, y));
        self
    }

    pub fn line_to(&mut self, x: f64, y: f64) -> &mut Path {
        self.segments.push(Segment::Line(x, y));
        self
    }

    pub fn curve_to(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, x3: f64, y3: f64) -> &mut Path {
        self.segments.push(Segment::Curve([x1, y1, x2, y2, x3, y3]));
        self
    }

    /// A rectangle `x y w h re`.
    pub fn rect(&mut self, x: f64, y: f64, width: f64, height: f64) -> &mut Path {
        self.segments.push(Segment::Rect(x, y, width, height));
        self
    }

    pub fn close(&mut self) -> &mut Path {
        self.segments.push(Segment::Close);
        self
    }

    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// A path of one rectangle.
    pub fn from_rect(x: f64, y: f64, width: f64, height: f64) -> Path {
        let mut path = Path::new();
        path.rect(x, y, width, height);
        path
    }

    pub(crate) fn check(&self) -> Result<(), Error> {
        let bad = |values: &[f64]| values.iter().any(|value| !value.is_finite());
        for segment in &self.segments {
            let broken = match segment {
                Segment::Move(x, y) | Segment::Line(x, y) => bad(&[*x, *y]),
                Segment::Curve(values) => bad(values),
                Segment::Rect(x, y, w, h) => bad(&[*x, *y, *w, *h]),
                Segment::Close => false,
            };
            if broken {
                return Err(usage("draw.number", "path: the number is not finite"));
            }
        }
        match self.segments.first() {
            None => Err(usage("draw.path", "path is empty")),
            // §8.5.2.1: 'the first one invoked shall be m or re to begin a new subpath'; `l`, `c`,
            // `h` without a current point — an error.
            Some(Segment::Move(..) | Segment::Rect(..)) => Ok(()),
            Some(_) => Err(usage(
                "draw.path",
                "path does not start with move_to or rect: no current point",
            )),
        }
    }
}

/// Fill rule (§8.5.3.3).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

/// Line caps `J` (§8.4.3.3).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Cap {
    #[default]
    Butt,
    Round,
    Square,
}

/// Line joins `j` (§8.4.3.4).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Join {
    #[default]
    Miter,
    Round,
    Bevel,
}

/// Line parameters (§8.4.3): width `w`, caps `J`, joins `j`, miter limit `M`,
/// dash `d` (array and phase).
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter: f64,
    pub dash: Option<(Vec<f64>, f64)>,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            width: 1.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter: 10.0,
            dash: None,
        }
    }
}

impl Line {
    pub(crate) fn check(&self) -> Result<(), Error> {
        within(self.width, 0.0, f64::MAX, "draw.line", "line width")?;
        within(self.miter, 1.0, f64::MAX, "draw.line", "miter limit")?;
        if let Some((array, phase)) = &self.dash {
            finite(*phase, "dash phase")?;
            for value in array {
                within(*value, 0.0, f64::MAX, "draw.line", "dash element")?;
            }
            if !array.is_empty() && array.iter().all(|value| *value == 0.0) {
                return Err(usage("draw.line", "all dash elements are zeros (§8.4.3.6)"));
            }
        }
        Ok(())
    }
}
