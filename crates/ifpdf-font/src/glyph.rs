//! Загрузка глифа по FAPI (research/25 §5), битмап (§6.3, §7) и контур (§8).

use ifpdf_freetype::{ErrorKind, Face, LoadFlags, Loaded, Segment};

use crate::program::Format;
use crate::scale::{self, Scaled};
use crate::{Refusal, Seg};

/// Флаги §5.1; у простого TrueType ещё `NO_AUTOHINT` (бриф, З1: incremental-подача
/// gs не читает `loca`). У CIDFontType2 gs автохинтит TrueType без байткода, как
/// грань из памяти (замер 2026-11-28, `measurements.md`): флаги §5.1 как есть.
pub(crate) fn flags(format: Format, cid: bool) -> LoadFlags {
    match format {
        Format::TrueType if cid => {
            LoadFlags::MONOCHROME
                | LoadFlags::NO_BITMAP
                | LoadFlags::LINEAR_DESIGN
                | LoadFlags::PEDANTIC
        }
        Format::TrueType => {
            LoadFlags::MONOCHROME
                | LoadFlags::NO_BITMAP
                | LoadFlags::LINEAR_DESIGN
                | LoadFlags::PEDANTIC
                | LoadFlags::NO_AUTOHINT
        }
        Format::Type1 | Format::Cff => {
            LoadFlags::MONOCHROME
                | LoadFlags::NO_HINTING
                | LoadFlags::NO_BITMAP
                | LoadFlags::LINEAR_DESIGN
        }
    }
}

/// `x_ppem = y_ppem` на время `FT_Render_Glyph` (§6.3).
pub(crate) fn ppem(format: Format) -> u16 {
    match format {
        Format::TrueType => 2048,
        Format::Type1 | Format::Cff => 1000,
    }
}

/// Ошибки, после которых gs повторяет загрузку без хинтинга (§5.2):
/// `Invalid_Argument`, `Invalid_Glyph_Index`, `DEF_In_Glyf_Bytecode`,
/// `Invalid_Opcode`…`Too_Many_Instruction_Defs` (в том числе `Invalid_Reference`).
pub(crate) fn retries(code: i32) -> bool {
    matches!(code, 0x06 | 0x10 | 0x9C | 0x80..=0x8D)
}

fn limit(e: &ifpdf_freetype::Error) -> Option<Refusal> {
    (e.kind == ErrorKind::Limit).then_some(Refusal::Limit {
        what: "freetype",
        limit: 0,
    })
}

/// Отказ на LLP64 (`FT_Long` 32 бита, Windows): FreeType разошёлся бы с 64-битным
/// (ревью диффа S1-18; страница не рисуется молча иначе, чем на Linux и macOS).
pub(crate) fn llp64_refusal() -> Refusal {
    Refusal::Limit {
        what: "llp64",
        limit: 1 << 31,
    }
}

/// Проверка глифа на LLP64 перед загрузкой при размере `scaled` грани с `upem`
/// ([`scale::llp64_overflow`]). Рамка глифа — из загрузки `NO_SCALE`, а не `FontBBox`
/// грани (ревью S1-18, Н2: рамка бывает нулевой, контур за 2³¹ при молчащей оценке).
/// При `bits` ≠ 32 FreeType не зовётся.
pub(crate) struct Llp64 {
    pub bits: u32,
    pub scaled: Scaled,
    pub upem: u16,
}

/// Проба рамки: единицы программы без масштаба и матрицы `FT_Set_Transform`, без
/// хинтинга и байткода. У «хитрого» TrueType хинтинг снимает только пара
/// `NO_HINTING` и `NO_AUTOHINT` (`tt_glyph_load`, `src/truetype/ttdriver.c` 2.15.0).
const PROBE: LoadFlags = LoadFlags::NO_SCALE
    .union(LoadFlags::IGNORE_TRANSFORM)
    .union(LoadFlags::NO_HINTING)
    .union(LoadFlags::NO_AUTOHINT)
    .union(LoadFlags::NO_BITMAP);

/// Наибольший модуль рамки, сдвига и метрик загрузки.
fn extent(l: &Loaded) -> i64 {
    let m = &l.metrics;
    l.cbox
        .iter()
        .chain(&l.advance)
        .chain(&[
            m.width,
            m.height,
            m.hori_bearing_x,
            m.hori_bearing_y,
            m.hori_advance,
            m.vert_bearing_x,
            m.vert_bearing_y,
            m.vert_advance,
        ])
        .map(|v| v.saturating_abs())
        .max()
        .unwrap_or(0)
}

impl Llp64 {
    /// `true` — глиф `gid` проверен (или `FT_Long` 64 бита); `false` — проба не
    /// загрузилась, глиф не проверен: его настоящая загрузка — отказ ([`accept`]).
    fn check(&self, face: &mut Face<'_>, gid: u32) -> Result<bool, Refusal> {
        if self.bits != 32 {
            return Ok(true);
        }
        match face.load(gid, PROBE) {
            Ok(probe) if scale::llp64_overflow(&self.scaled, self.upem, extent(&probe)) => {
                Err(llp64_refusal())
            }
            Ok(_) => Ok(true),
            Err(e) => limit(&e).map_or(Ok(false), Err),
        }
    }
}

fn check(llp64: Option<&Llp64>, face: &mut Face<'_>, gid: u32) -> Result<bool, Refusal> {
    llp64.map_or(Ok(true), |g| g.check(face, gid))
}

/// Загрузка удалась: глиф без проверенной рамки на LLP64 — отказ.
fn accept(checked: bool, loaded: Loaded) -> Result<Option<Loaded>, Refusal> {
    if checked {
        Ok(Some(loaded))
    } else {
        Err(llp64_refusal())
    }
}

/// Загрузка §5.2: ошибка из списка — снять tricky (`untricked`), повтор без
/// хинтинга; прочие — глиф 0. `None` — не загрузился и глиф 0 (рисовать нечего).
/// `llp64` — проверка каждого загружаемого глифа на LLP64 ([`Llp64`]).
pub(crate) fn load(
    face: &mut Face<'_>,
    gid: u32,
    flags: LoadFlags,
    untricked: &mut bool,
    llp64: Option<&Llp64>,
) -> Result<Option<Loaded>, Refusal> {
    let checked = check(llp64, face, gid)?;
    let first = match face.load(gid, flags) {
        Ok(loaded) => return accept(checked, loaded),
        Err(e) => e,
    };
    if let Some(r) = limit(&first) {
        return Err(r);
    }
    if first.kind == ErrorKind::Load && retries(first.code) {
        if face.is_tricky() {
            face.untrick();
            *untricked = true;
        }
        match face.load(gid, flags | LoadFlags::NO_HINTING) {
            Ok(loaded) => return accept(checked, loaded),
            Err(e) => {
                if let Some(r) = limit(&e) {
                    return Err(r);
                }
            }
        }
    }
    if gid == 0 {
        return Ok(None);
    }
    let checked = check(llp64, face, 0)?;
    match face.load(0, flags) {
        Ok(loaded) => accept(checked, loaded),
        Err(e) => match limit(&e) {
            Some(r) => Err(r),
            None => Ok(None),
        },
    }
}

/// Контур §8 от целого начала: 26.6 → 24.8 (× 4), ось y вниз; квадратичная
/// кривая → кубическая с ошибкой gs ⌊P0⌋ (п. 4); кривая и отрезок в текущую
/// точку пропускаются.
pub(crate) fn outline(segments: &[Segment]) -> Vec<Seg> {
    let fix = |p: [i64; 2]| [4 * p[0], -4 * p[1]];
    let mut out = Vec::with_capacity(segments.len());
    let mut cur = [0i64; 2];
    for seg in segments {
        match *seg {
            Segment::Move(p) => {
                out.push(Seg::Move(fix(p)));
                cur = p;
            }
            Segment::Line(p) => {
                if p != cur {
                    out.push(Seg::Line(fix(p)));
                }
                cur = p;
            }
            Segment::Conic(c, p3) => {
                if c == cur && p3 == cur {
                    continue;
                }
                // Ось y вверх: C1 = trunc(256·(⌊P0⌋ + 2C)/3), C2 = trunc(256·(P3 + 2C)/3).
                let one = |p0: i64, c: i64| (256 * p0.div_euclid(64) + 8 * c) / 3;
                let two = |p3: i64, c: i64| (4 * p3 + 8 * c) / 3;
                let c1 = [one(cur[0], c[0]), one(cur[1], c[1])];
                let c2 = [two(p3[0], c[0]), two(p3[1], c[1])];
                let down = |q: [i64; 2]| [q[0], -q[1]];
                out.push(Seg::Cubic(down(c1), down(c2), fix(p3)));
                cur = p3;
            }
            Segment::Cubic(c1, c2, p3) => {
                out.push(Seg::Cubic(fix(c1), fix(c2), fix(p3)));
                cur = p3;
            }
        }
    }
    out
}
