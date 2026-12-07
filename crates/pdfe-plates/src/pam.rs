//! PAM CMYK 8 бит — композит устройства `pamcmyk32` (бриф S1-47, П3).
//!
//! Формат — Netpbm PAM (https://netpbm.sourceforge.net/doc/pam.html): заголовок строками
//! `P7`, `WIDTH`, `HEIGHT`, `DEPTH 4`, `MAXVAL 255`, `TUPLTYPE CMYK`, `ENDHDR`, затем
//! отсчёты строка за строкой, C, M, Y, K на пиксель, 255 — полная краска. Строки-комментария
//! (у gs — имя программы) нет: выход без времени и имени программы (принцип 5).

use std::io::{Seek, Write};

use crate::error::Error;
use crate::out::Out;

/// The header of a PAM CMYK 8 bits `w × h`.
pub fn pam_header(w: u32, h: u32) -> String {
    format!("P7\nWIDTH {w}\nHEIGHT {h}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE CMYK\nENDHDR\n")
}

/// Файл PAM в записи: заголовок уже записан, строки — по порядку.
pub(crate) struct PamFile<W> {
    out: Out<W>,
}

impl<W: Write + Seek> PamFile<W> {
    pub(crate) fn start(mut out: Out<W>, w: u32, h: u32) -> Result<Self, Error> {
        out.write(pam_header(w, h).as_bytes())?;
        Ok(PamFile { out })
    }

    pub(crate) fn row(&mut self, data: &[u8]) -> Result<(), Error> {
        self.out.write(data)
    }

    pub(crate) fn finish(self) -> Result<(W, u64), Error> {
        self.out.finish()
    }
}
