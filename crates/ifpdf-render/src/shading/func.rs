//! Тип 1 — функциональный шейдинг (`research/26` §9): один патч в пространстве
//! параметров, цвет — функция двух аргументов, деление §6.5 с `k_len` по `smoothness`.

use super::axial::straight;
use super::num::{self, Inverse, P};
use super::patch::Filler;

/// Разобранный словарь типа 1 (§2).
pub(crate) struct Functional {
    /// `/Domain` — `[x0 x1 y0 y1]`, по умолчанию `[0 1 0 1]`.
    pub(crate) domain: [f32; 4],
    /// `/Matrix` — параметры → пространство шейдинга, по умолчанию единичная.
    pub(crate) matrix: ifpdf_content::Matrix,
}

/// Рисование (§9): рамка параметров — обратный образ `rect_user` через `/Matrix` (§1.2),
/// пересечённая с `/Domain`; патч с прямыми краями, углы — в `fixed` матрицей
/// `/Matrix` × CTM (§1.1); цвет угла — пара (x, y).
pub(crate) fn draw(
    f: &mut Filler<'_, '_, '_>,
    s: &Functional,
    ctm: &ifpdf_content::Matrix,
    rect_user: [f64; 4],
) {
    let full = s.matrix.then(ctm);
    let Some(inverse) = Inverse::of(&s.matrix.gs) else {
        return;
    };
    let [px0, py0, px1, py1] = inverse.rect(rect_user[0], rect_user[1], rect_user[2], rect_user[3]);
    let [d0, d1, d2, d3] = s.domain.map(f64::from);
    let (x0, x1) = (px0.max(d0), px1.min(d1));
    let (y0, y1) = (py0.max(d2), py1.min(d3));
    if !(x0 <= x1 && y0 <= y1) {
        return;
    }
    // Вершины 0…3 — углы §9 п. 3 в их порядке: кривая 0 (v) идёт по x. Маска
    // монотонности при этом не переставляется — вход x даёт «по u» (§6.8); с вершинами
    // (x0, y0), (x0, y1), (x1, y1), (x1, y0) случаи 74–79 расходятся с gs до 5 уровней,
    // с этими — побайтно (`measurements.md`, «Часть 3», тип 1).
    let params = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    let corners = params.map(|(x, y)| point(f, &full.gs, x, y));
    let cols = params.map(|(x, y)| f.colors.at2(x as f32, y as f32));
    if f.stopped() {
        return;
    }
    f.patch(&straight(corners, cols));
}

/// Точка в `fixed` (§1.1); вне `fixed` — с насыщением и пометкой «вне эталона» (Р13).
fn point(f: &mut Filler<'_, '_, '_>, m: &[f32; 6], x: f64, y: f64) -> P {
    match num::to_fixed(m, x, y) {
        Some(p) => p,
        None => {
            f.far = true;
            num::to_fixed_saturated(m, x, y)
        }
    }
}
