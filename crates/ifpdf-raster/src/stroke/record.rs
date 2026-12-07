//! Запись контуров кусков обводки — для равносильного входа gs в тестах (решение Ильи
//! 2026-11-29 «стандарт сильнее gs»; ответ координатора 2026-11-29, `review.md` S1-24).
//!
//! Ненулевая толщина тоньше пикселя по ISO 32000-1 §10.6.4 закрашивает каждый задетый
//! пиксель, gs рисует её тонким путём (`research/22` §4.2). Тот же рисунок у gs — заливка
//! контура обводки: каждый кусок — своей заливкой «любая часть пикселя», итог —
//! объединение (§12). Пока запись включена в этом потоке ([`recorded`]), обводчик кладёт
//! сюда контур каждого куска и концы каждого тонкого отрезка нулевой толщины (§4.2: у gs
//! он зависит только от концов в `fixed`), а рисует как обычно. Вне записи — одна
//! проверка.

use std::cell::RefCell;

use super::piece::Outline;

/// Элемент контура в `fixed` устройства (1/256 пикселя).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Element {
    Line((i64, i64)),
    Curve((i64, i64), (i64, i64), (i64, i64)),
}

/// Замкнутый подпуть контура куска.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Contour {
    pub start: (i64, i64),
    pub items: Vec<Element>,
}

/// Запись по порядку рисования.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Mark {
    /// Кусок: не больше двух подпутей — контур и, у стыка, «под стыком».
    Piece(Vec<Contour>),
    /// Тонкий отрезок нулевой толщины: концы (у точки — один и тот же).
    Thin((i64, i64), (i64, i64)),
}

thread_local! {
    static PIECES: RefCell<Option<Vec<Mark>>> = const { RefCell::new(None) };
}

/// `f` с записью: итог `f` и записи по порядку рисования. Вложенная запись — ошибка
/// вызова.
pub fn recorded<T>(f: impl FnOnce() -> T) -> (T, Vec<Mark>) {
    PIECES.with(|p| {
        let mut p = p.borrow_mut();
        assert!(p.is_none(), "outline recording is already in progress");
        *p = Some(Vec::new());
    });
    let value = f();
    let pieces = PIECES.with(|p| p.borrow_mut().take()).unwrap_or_default();
    (value, pieces)
}

pub(crate) fn push(outline: &Outline) {
    PIECES.with(|p| {
        if let Some(pieces) = p.borrow_mut().as_mut() {
            pieces.push(Mark::Piece(outline.snapshot()));
        }
    });
}

pub(crate) fn thin(a: (i64, i64), b: (i64, i64)) {
    PIECES.with(|p| {
        if let Some(pieces) = p.borrow_mut().as_mut() {
            pieces.push(Mark::Thin(a, b));
        }
    });
}
