//! Контур глифа для записи в файл (бриф S1-55, Р3): глиф — тем же выбором, что у рендера
//! (`pick`), контур — FreeType при ppem = upem (единица программы = 1.0 в 26.6) без
//! хинтинга, без растров; квадратичные сегменты — в кубические точно. Tricky-шрифт —
//! при том же ppem с родным хинтингом: справка FreeType, `FT_FACE_FLAG_TRICKY` («You have
//! to set both FT_LOAD_NO_HINTING and FT_LOAD_NO_AUTOHINT to really disable hinting») и
//! `FT_LOAD_NO_SCALE` (у tricky — грузить при размере = upem),
//! https://freetype.org/freetype2/docs/reference/ft2-face_creation.html,
//! https://freetype.org/freetype2/docs/reference/ft2-glyph_retrieval.html.
use std::sync::Arc;

use ifpdf_content::Font;
use ifpdf_freetype::{LoadFlags, Segment as FtSegment};
use ifpdf_model::ObjId;

use crate::{Fonts, Format, Program, Refusal, face_error, glyph, key_of};

/// The outline source: a program stream or a substitution file with fitting.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OutlineSource {
    /// The font program stream (the object number).
    Program(ObjId),
    /// The substitution file and the factor `fit` (the bits of an `f64`).
    Substitute {
        file: &'static str,
        fit: Option<u64>,
    },
}

/// The identity of an outline in the document (R3): the source, the gid and the matrix (the bits of
/// `f64`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutlineKey {
    pub source: OutlineSource,
    pub gid: u32,
    pub matrix: [u64; 6],
}

/// An outline segment in program units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OutlineSegment {
    Move([f64; 2]),
    Line([f64; 2]),
    Cubic([f64; 2], [f64; 2], [f64; 2]),
    Close,
}

/// A glyph outline: the segments in program units, the control point box, and the transition
/// 'program units → text space' (row vectors, as in the standard).
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub key: OutlineKey,
    pub segments: Vec<OutlineSegment>,
    /// The point outlines (all outline points coincide) dropped from `segments`, one point per
    /// outline, in program units, in program order (brief S1-55, P2, item 7). Only a stroke takes
    /// them: ISO 32000-2 §9.3.6, NOTE 3: a degenerate glyph subpath may become visible when
    /// stroked. Fill, clip and raster take only `segments`.
    pub points: Vec<[f64; 2]>,
    /// The control point box of `segments`; a glyph of points only gets the box of the points.
    pub bbox: [f64; 4],
    pub matrix: [f64; 6],
}

/// Флаги загрузки контура: без растров; без хинтинга — кроме tricky-шрифта, у которого
/// хинтинг собирает глифы (снимают его только оба флага вместе).
pub(crate) fn load_flags(tricky: bool) -> LoadFlags {
    if tricky {
        LoadFlags::NO_BITMAP
    } else {
        LoadFlags::NO_BITMAP | LoadFlags::NO_HINTING | LoadFlags::NO_AUTOHINT
    }
}

/// The control point box (it contains the curves); empty is `None`.
pub fn control_bbox(segments: &[OutlineSegment]) -> Option<[f64; 4]> {
    let mut b: Option<[f64; 4]> = None;
    let mut add = |p: [f64; 2]| {
        let r = b.get_or_insert([p[0], p[1], p[0], p[1]]);
        r[0] = r[0].min(p[0]);
        r[1] = r[1].min(p[1]);
        r[2] = r[2].max(p[0]);
        r[3] = r[3].max(p[1]);
    };
    for s in segments {
        match *s {
            OutlineSegment::Move(p) | OutlineSegment::Line(p) => add(p),
            OutlineSegment::Cubic(a, c, p) => {
                add(a);
                add(c);
                add(p);
            }
            OutlineSegment::Close => {}
        }
    }
    b
}

/// Сегменты FreeType (26.6) → единицы программы; квадратичные — в кубические точно:
/// c₁ = p₀ + ⅔(q − p₀), c₂ = p₂ + ⅔(q − p₂). Контур закрывается перед следующим и в конце.
/// Контур-точка (все его точки совпадают) опускается: площади у него нет, и растр глифа
/// его не рисует, а заливка пути закрасила бы пиксель — ISO 32000-2 §10.7.4: пиксель
/// закрашивается, если его область пересекает фигуру, примечание 1 — и при пустой
/// внутренности; глиф стандарт разрешает растрировать иначе (стенд шага 7,
/// `docs/tasks/S1-55/measurements.md`). Его точка — во втором списке (`Outline::points`).
fn convert(segments: &[FtSegment]) -> (Vec<OutlineSegment>, Vec<[f64; 2]>) {
    let at = |p: [i64; 2]| [p[0] as f64 / 64.0, p[1] as f64 / 64.0];
    let mut out = Vec::with_capacity(segments.len() + 8);
    let mut points = Vec::new();
    let mut cur = [0.0f64; 2];
    // Открытый контур: начало в `out`, первая точка, все ли точки равны первой.
    let mut open: Option<(usize, [i64; 2], bool)> = None;
    let finish = |out: &mut Vec<OutlineSegment>,
                  points: &mut Vec<[f64; 2]>,
                  open: Option<(usize, [i64; 2], bool)>| match open {
        Some((start, first, true)) => {
            out.truncate(start);
            points.push(at(first));
        }
        Some(_) => out.push(OutlineSegment::Close),
        None => {}
    };
    for s in segments {
        if let Some((_, first, point)) = open.as_mut() {
            *point &= match *s {
                FtSegment::Move(_) => true,
                FtSegment::Line(p) => p == *first,
                FtSegment::Conic(q, p) => q == *first && p == *first,
                FtSegment::Cubic(a, c, p) => a == *first && c == *first && p == *first,
            };
        }
        match *s {
            FtSegment::Move(p) => {
                finish(&mut out, &mut points, open.take());
                cur = at(p);
                open = Some((out.len(), p, true));
                out.push(OutlineSegment::Move(cur));
            }
            FtSegment::Line(p) => {
                cur = at(p);
                out.push(OutlineSegment::Line(cur));
            }
            FtSegment::Conic(q, p) => {
                let (q, p) = (at(q), at(p));
                let c1 = [
                    cur[0] + 2.0 / 3.0 * (q[0] - cur[0]),
                    cur[1] + 2.0 / 3.0 * (q[1] - cur[1]),
                ];
                let c2 = [
                    p[0] + 2.0 / 3.0 * (q[0] - p[0]),
                    p[1] + 2.0 / 3.0 * (q[1] - p[1]),
                ];
                out.push(OutlineSegment::Cubic(c1, c2, p));
                cur = p;
            }
            FtSegment::Cubic(a, c, p) => {
                cur = at(p);
                out.push(OutlineSegment::Cubic(at(a), at(c), cur));
            }
        }
    }
    finish(&mut out, &mut points, open);
    (out, points)
}

/// Рамка точек; пусто — `None`.
fn points_bbox(points: &[[f64; 2]]) -> Option<[f64; 4]> {
    let (first, rest) = points.split_first()?;
    let mut b = [first[0], first[1], first[0], first[1]];
    for p in rest {
        b = [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ];
    }
    Some(b)
}

/// Переход «единицы программы при ppem = upem → пространство текста» (Р3), тем же путём,
/// что у рендера (`char_tm` от `Program::matrix`). TrueType — 1/upem × `Program::matrix`
/// (у подстановки — подгонка `fit`). Type 1 и CFF — `Program::matrix`: при ppem = upem
/// FreeType отдаёт единицы charstring без FontMatrix (замер `t1-matrix.pfb`: косая часть
/// в контуре не видна), так что она применяется здесь один раз (`t1-skew`).
fn text_matrix(program: &Program, upem: u16) -> [f64; 6] {
    let m = program.matrix;
    match program.format {
        Format::TrueType => {
            let k = 1.0 / f64::from(upem.max(1));
            [m[0] * k, m[1] * k, m[2] * k, m[3] * k, m[4], m[5]]
        }
        Format::Type1 | Format::Cff => m,
    }
}

impl Fonts<'_, '_> {
    /// The outline of the glyph of code `code` for writing to a file (brief S1-55, R3); `None`
    /// means there is no glyph or it is empty. A font without outlines (bitmap glyphs) is
    /// `Refusal::Later`.
    pub fn outline(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<Outline>, Refusal> {
        self.count_load()?;
        let program = self.program(font)?;
        let key = key_of(font);
        let pick = self.pick(font, code)?;
        if !pick.draw {
            return Ok(None);
        }
        let source = match program.substitute {
            Some(file) => OutlineSource::Substitute {
                file,
                fit: program.fit.map(f64::to_bits),
            },
            None => {
                let stream = self
                    .states
                    .get(&key)
                    .and_then(|s| s.info.as_ref())
                    .and_then(|i| i.program.as_ref())
                    .and_then(|(value, _)| value.id())
                    .ok_or(Refusal::Broken("no program stream"))?;
                OutlineSource::Program(stream)
            }
        };
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return Err(Refusal::Broken("no font face"));
        };
        let upem = slot.face.units_per_em();
        if upem == 0 {
            return Err(Refusal::Broken("units_per_EM = 0"));
        }
        let size = i64::from(upem) * 64;
        // Размер грани сбрасывается: следующий растр или метрика поставят свой.
        slot.size = None;
        slot.face
            .set_size(size, size, 72, 72)
            .map_err(|e| face_error(&e))?;
        slot.face.set_transform([0x10000, 0, 0, 0x10000]);
        let flags = load_flags(slot.face.is_tricky());
        let Some(_loaded) =
            glyph::load(&mut slot.face, pick.gid, flags, &mut state.untricked, None)?
        else {
            return Ok(None);
        };
        let raw = slot
            .face
            .outline()
            .map_err(|_| Refusal::Later("glyph without an outline (bitmap font)"))?;
        let (segments, points) = convert(&raw);
        let Some(bbox) = control_bbox(&segments).or_else(|| points_bbox(&points)) else {
            return Ok(None);
        };
        let matrix = text_matrix(&program, upem);
        Ok(Some(Outline {
            key: OutlineKey {
                source,
                gid: pick.gid,
                matrix: matrix.map(f64::to_bits),
            },
            segments,
            points,
            bbox,
            matrix,
        }))
    }

    /// The font face is recognised as tricky by FreeType (`FT_FACE_FLAG_TRICKY`).
    pub fn is_tricky(&mut self, font: &Arc<Font>) -> Result<bool, Refusal> {
        self.program(font)?;
        let key = key_of(font);
        self.face(key)?;
        Ok(self
            .faces
            .get(&key)
            .is_some_and(|slot| slot.face.is_tricky()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face_flags(file: &str) -> (bool, LoadFlags) {
        let path = format!("{}/tests/fixtures/{file}", env!("CARGO_MANIFEST_DIR"));
        let bytes: Arc<[u8]> = Arc::from(std::fs::read(path).unwrap());
        let library = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
        let face = ifpdf_freetype::Face::new(&library, bytes).unwrap();
        let tricky = face.is_tricky();
        (tricky, load_flags(tricky))
    }

    /// Откат 20: tricky-грань грузится с родным хинтингом — без `NO_HINTING` и без
    /// `NO_AUTOHINT`; обычная — с обоими.
    #[test]
    fn tricky_face_keeps_native_hinting() {
        let (tricky, flags) = face_flags("tricky.ttf");
        assert!(tricky);
        assert!(!flags.contains(LoadFlags::NO_HINTING));
        assert!(!flags.contains(LoadFlags::NO_AUTOHINT));
        let (tricky, flags) = face_flags("pdfetest-sans.ttf");
        assert!(!tricky);
        assert!(flags.contains(LoadFlags::NO_HINTING | LoadFlags::NO_AUTOHINT));
    }

    /// Откат 8: рамка — по опорным точкам; кубическая кривая, чьи опорные точки выходят
    /// за точки на кривой, расширяет рамку до них.
    #[test]
    fn bbox_holds_control_points() {
        let segments = [
            OutlineSegment::Move([0.0, 0.0]),
            OutlineSegment::Cubic([0.0, 100.0], [100.0, 100.0], [100.0, 0.0]),
            OutlineSegment::Close,
        ];
        // Точки на кривой не выше 75 (t = ½); опорные — 100.
        assert_eq!(control_bbox(&segments), Some([0.0, 0.0, 100.0, 100.0]));
    }

    /// Контур-точка опускается из сегментов (стенд шага 7): глиф из одних точек без
    /// сегментов, а рядом с настоящим контуром точки сегментов не меняют. Точка каждого
    /// такого контура — в `points`, по порядку (П2, п. 7).
    #[test]
    fn point_contour_is_dropped() {
        let p = [64, 128];
        let point = [FtSegment::Move(p), FtSegment::Conic(p, p)];
        let (segments, points) = convert(&point);
        assert_eq!(segments, Vec::<OutlineSegment>::new());
        assert_eq!(control_bbox(&segments), None);
        assert_eq!(points, vec![[1.0, 2.0]]);
        assert_eq!(points_bbox(&points), Some([1.0, 2.0, 1.0, 2.0]));
        let square = [
            FtSegment::Move([0, 0]),
            FtSegment::Line([64, 0]),
            FtSegment::Line([64, 64]),
            FtSegment::Line([0, 0]),
        ];
        let other = [FtSegment::Move([-32, 640]), FtSegment::Line([-32, 640])];
        let around: Vec<FtSegment> = point.iter().chain(&square).chain(&other).copied().collect();
        let (with_points, points) = convert(&around);
        assert_eq!(with_points, convert(&square).0);
        assert_eq!(points, vec![[1.0, 2.0], [-0.5, 10.0]]);
        assert!(convert(&square).1.is_empty());
    }
}
