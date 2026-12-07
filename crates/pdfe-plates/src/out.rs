//! Приёмник байтов файла (бриф S1-36, Р5): `Write + Seek` вызывающего с общим потолком
//! страницы. Потолок — сумма байтов всех файлов страницы, счёт атомарный: файлы пишутся
//! из нескольких потоков. Превышение — [`Error::Cap`] с потолком (не с суммой в момент
//! превышения: она зависит от расписания потоков, а факт превышения — нет).

use std::io::{Seek, SeekFrom, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::Error;

/// Потолок байтов страницы и счёт записанного.
#[derive(Debug)]
pub(crate) struct Budget {
    cap: u64,
    used: AtomicU64,
}

impl Budget {
    pub(crate) fn new(cap: u64) -> Arc<Budget> {
        Arc::new(Budget {
            cap,
            used: AtomicU64::new(0),
        })
    }

    /// Взять `n` байт; сверх потолка — отказ.
    fn take(&self, n: u64) -> Result<(), Error> {
        let before = self.used.fetch_add(n, Ordering::Relaxed);
        if before.saturating_add(n) > self.cap {
            return Err(Error::Cap { cap: self.cap });
        }
        Ok(())
    }
}

/// Ошибка приёмника: нехватка памяти буфера в памяти — потолок, прочее — запись.
pub(crate) fn io_error(err: &std::io::Error, budget: &Budget) -> Error {
    match err.kind() {
        std::io::ErrorKind::OutOfMemory => Error::Cap { cap: budget.cap },
        _ => Error::Io(err.to_string()),
    }
}

/// Файл: приёмник, длина записанного и потолок страницы.
pub(crate) struct Out<W> {
    w: W,
    pos: u64,
    budget: Arc<Budget>,
}

impl<W: Write + Seek> Out<W> {
    pub(crate) fn new(w: W, budget: Arc<Budget>) -> Self {
        Out { w, pos: 0, budget }
    }

    /// Записано байт (длина файла).
    pub(crate) fn len(&self) -> u64 {
        self.pos
    }

    pub(crate) fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        if data.is_empty() {
            return Ok(());
        }
        self.budget.take(data.len() as u64)?;
        self.w
            .write_all(data)
            .map_err(|err| io_error(&err, &self.budget))?;
        self.pos += data.len() as u64;
        Ok(())
    }

    /// Записать `data` с `at` (плоскости PSD): за концом файла — с ростом длины, промежуток
    /// до `at` — нули приёмника; потолок — по росту длины. Позиция приёмника — снова конец.
    pub(crate) fn write_at(&mut self, at: u64, data: &[u8]) -> Result<(), Error> {
        if data.is_empty() {
            return Ok(());
        }
        let end = at.saturating_add(data.len() as u64);
        if end > self.pos {
            self.budget.take(end - self.pos)?;
        }
        let io = |err: std::io::Error| io_error(&err, &self.budget);
        self.w.seek(SeekFrom::Start(at)).map_err(io)?;
        self.w.write_all(data).map_err(io)?;
        self.pos = self.pos.max(end);
        if end != self.pos {
            self.w.seek(SeekFrom::Start(self.pos)).map_err(io)?;
        }
        Ok(())
    }

    /// Переписать уже записанные байты с `at` (смещение IFD в заголовке TIFF).
    pub(crate) fn patch(&mut self, at: u64, data: &[u8]) -> Result<(), Error> {
        let io = |err: std::io::Error| io_error(&err, &self.budget);
        if at.saturating_add(data.len() as u64) > self.pos {
            return Err(Error::Codec(format!(
                "edit {at} is outside what was written"
            )));
        }
        self.w.seek(SeekFrom::Start(at)).map_err(io)?;
        self.w.write_all(data).map_err(io)?;
        self.w.seek(SeekFrom::Start(self.pos)).map_err(io)?;
        Ok(())
    }

    /// Приёмник после записи (сброшен) и длина файла.
    pub(crate) fn finish(mut self) -> Result<(W, u64), Error> {
        self.w.flush().map_err(|err| io_error(&err, &self.budget))?;
        Ok((self.w, self.pos))
    }
}
