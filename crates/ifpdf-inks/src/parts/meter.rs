//! Счёт памяти `decide` и `write` (бриф S1-76 П2, `design.md` §2, «Правило»): оценка
//! продолжается с `held` конца прохода; сверх `Limits::edit_memory` — `pdf.limit` с
//! названием исчерпанного и стадией.
use crate::Error;

/// Оценка записи — одна на план частей (бриф S1-76 П3, п. 3).
pub(crate) use super::pass::NODE;

/// Элемент `Vec` правок `ifpdf_content::edit::Rewrite` по распределителю (замер аудита,
/// `docs/tasks/S1-76/measurements.md` §5): 88 Б на 2¹⁴ и 2¹⁵ вставок. Повтор замера —
/// `docs/tasks/S1-76/method/audit.patch`.
pub(crate) const REWRITE_EDIT: usize = 88;

/// Оценка памяти плана после прохода.
#[derive(Debug)]
pub(crate) struct Meter {
    /// Начислено и не снято.
    pub held: usize,
    /// Пик `held` с начала стадии.
    pub peak: usize,
    /// Предел `Limits::edit_memory`.
    pub cap: usize,
    /// Стадия — в текст отказа.
    pub stage: &'static str,
    /// Снято при выходе из `decide`: итог прохода без начисленного через канон
    /// определений (бриф П2, п. 3). Прочие `release` его не меняют.
    pub released: usize,
}

impl Meter {
    /// Счёт с `held` конца прохода и пределом `cap`.
    pub(crate) fn new(held: usize, cap: usize) -> Meter {
        Meter {
            held,
            peak: held,
            cap,
            stage: "",
            released: 0,
        }
    }

    /// Начислить `bytes`: сверх предела — `pdf.limit` с названием исчерпанного `what`.
    pub(crate) fn charge(&mut self, bytes: usize, what: &str) -> Result<(), Error> {
        self.held = self.held.saturating_add(bytes);
        self.peak = self.peak.max(self.held);
        if self.held > self.cap {
            return Err(Error::new(
                "pdf.limit",
                format!(
                    "parts edit: the plan memory estimate of {} bytes exceeds the Limits::edit_memory limit ({} bytes); exhausted: {what} ({})",
                    self.held, self.cap, self.stage
                ),
            ));
        }
        Ok(())
    }

    /// Снять освобождённое (не больше начисленного; `saturating_sub` — охрана).
    pub(crate) fn release(&mut self, bytes: usize) {
        self.held = self.held.saturating_sub(bytes);
    }

    /// Новая стадия: пик считается от её начала.
    pub(crate) fn stage(&mut self, name: &'static str) {
        self.stage = name;
        self.peak = self.held;
    }

    /// Снятие итога прохода при выходе из `decide`: число пишется в `released`.
    pub(crate) fn release_pass(&mut self, bytes: usize) {
        self.release(bytes);
        self.released = bytes;
    }
}

/// Рост ёмкости `Vec` с `before` до `after` элементов размера `size` (`Vec` считается по
/// `capacity()`).
pub(crate) fn grown(before: usize, after: usize, size: usize) -> usize {
    after.saturating_sub(before) * size
}

/// Буфер сортировки `len` элементов размера `size`: `len · size` (замер аудита, §5).
pub(crate) fn sort_scratch(len: usize, size: usize) -> usize {
    len * size
}

/// Ёмкость `Vec`, собранного по одному `push` из пустого: вдвое, с 4 (замер аудита, §5).
pub(crate) fn pushed(len: usize) -> usize {
    match len {
        0 => 0,
        _ => len.next_power_of_two().max(4),
    }
}
