//! Вызовы прослойки `csrc/shim.c`. Единственное место крейта с `unsafe`
//! (кроме `ffi::homebrew` в тестах); наружу — безопасные обёртки.

use std::ffi::{c_char, c_int};
use std::ptr::NonNull;

#[cfg(all(test, target_os = "macos"))]
#[allow(unsafe_code)]
pub(crate) mod homebrew;

const STATUS_OK: c_int = 0;
const STATUS_LIMIT: c_int = 1;
const STATUS_LCMS: c_int = 2;
const STATUS_USAGE: c_int = 3;

const BUILTIN_NONE: c_int = 0;
const BUILTIN_LAB_D50: c_int = 1;

const TEXT: usize = 256;

#[repr(C)]
struct RawError {
    code: u32,
    text: [c_char; TEXT],
}

impl RawError {
    fn new() -> Self {
        RawError {
            code: 0,
            text: [0; TEXT],
        }
    }

    fn text(&self) -> String {
        let bytes: Vec<u8> = self
            .text
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c.to_ne_bytes()[0])
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[repr(C)]
#[derive(Default)]
struct RawInfo {
    color_space: u32,
    pcs: u32,
    device_class: u32,
    channels: i32,
}

#[repr(C)]
struct RawSide {
    bytes: *const u8,
    len: usize,
    builtin: c_int,
    model: c_int,
}

/// Непрозрачное преобразование прослойки.
#[repr(C)]
struct RawTransform {
    _private: [u8; 0],
}

unsafe extern "C" {
    #[cfg(test)]
    fn pdfe_icc_lcms_version() -> c_int;
    fn pdfe_icc_profile_info(
        bytes: *const u8,
        len: usize,
        builtin: c_int,
        budget: usize,
        info: *mut RawInfo,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_icc_transform_new(
        src: *const RawSide,
        dst: *const RawSide,
        intent: c_int,
        precalc: c_int,
        bpc: c_int,
        budget: usize,
        out: *mut *mut RawTransform,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_icc_transform_chain(
        sides: *const RawSide,
        count: c_int,
        in_model: c_int,
        out_model: c_int,
        intent: c_int,
        precalc: c_int,
        bpc: c_int,
        budget: usize,
        out: *mut *mut RawTransform,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_icc_transform_freeze(
        t: *mut RawTransform,
        bytes: *mut *mut u8,
        len: *mut usize,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_icc_bytes_free(bytes: *mut u8);
    fn pdfe_icc_transform_apply(
        t: *mut RawTransform,
        input: *const u16,
        output: *mut u16,
        pixels: u32,
    );
    fn pdfe_icc_transform_memory(t: *mut RawTransform) -> usize;
    fn pdfe_icc_transform_not_lcms(t: *const RawTransform) -> c_int;
    fn pdfe_icc_transform_free(t: *mut RawTransform);
}

/// Отказ прослойки.
#[derive(Debug)]
pub(crate) enum Failure {
    /// Плагин памяти отказал хоть раз.
    Limit,
    /// lcms2 вернул NULL; первый код и текст обработчика ошибок.
    Lcms { code: u32, text: String },
    /// Неверные аргументы прослойки.
    Usage,
}

fn failure(status: c_int, err: &RawError) -> Failure {
    match status {
        STATUS_LIMIT => Failure::Limit,
        STATUS_LCMS => Failure::Lcms {
            code: err.code,
            text: err.text(),
        },
        STATUS_USAGE => Failure::Usage,
        // Неизвестный итог прослойки — тоже ошибка вызова.
        _ => Failure::Usage,
    }
}

/// Источник профиля для прослойки.
#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    Bytes(&'a [u8]),
    LabD50,
}

impl Source<'_> {
    fn raw(self, model: c_int) -> RawSide {
        match self {
            Source::Bytes(bytes) => RawSide {
                bytes: bytes.as_ptr(),
                len: bytes.len(),
                builtin: BUILTIN_NONE,
                model,
            },
            Source::LabD50 => RawSide {
                bytes: std::ptr::null(),
                len: 0,
                builtin: BUILTIN_LAB_D50,
                model,
            },
        }
    }
}

/// Поля заголовка профиля, прочитанные lcms2.
pub(crate) struct Info {
    pub color_space: u32,
    pub pcs: u32,
    pub device_class: u32,
    pub channels: i32,
}

/// `LCMS_VERSION` вложенного `lcms2.h`.
#[cfg(test)]
pub(crate) fn lcms_version() -> i32 {
    // SAFETY: функция прослойки без аргументов возвращает константу.
    unsafe { pdfe_icc_lcms_version() }
}

/// Читает заголовок профиля во временном контексте с бюджетом `budget`.
pub(crate) fn profile_info(source: Source<'_>, budget: usize) -> Result<Info, Failure> {
    let side = source.raw(0);
    let mut info = RawInfo::default();
    let mut err = RawError::new();
    // SAFETY: `side.bytes` указывает на `side.len` живых байт (или NULL у
    // встроенного профиля); прослойка их только читает и не хранит после
    // возврата. `info` и `err` — свои структуры с раскладкой C.
    let status = unsafe {
        pdfe_icc_profile_info(
            side.bytes,
            side.len,
            side.builtin,
            budget,
            &mut info,
            &mut err,
        )
    };
    if status == STATUS_OK {
        Ok(Info {
            color_space: info.color_space,
            pcs: info.pcs,
            device_class: info.device_class,
            channels: info.channels,
        })
    } else {
        Err(failure(status, &err))
    }
}

/// Преобразование прослойки со своим контекстом lcms2.
pub(crate) struct Handle {
    raw: NonNull<RawTransform>,
    in_channels: usize,
    out_channels: usize,
}

// SAFETY: преобразование и его контекст принадлежат только этому `Handle`;
// `cmsDoTransform` повторно входим (документация lcms2 2.19, `cmsDoTransform`;
// кэш копируется в локальную, `cmsxform.c`), счётчики плагина памяти атомарны.
unsafe impl Send for Handle {}
// SAFETY: см. `Send`; через `&Handle` доступны только `apply`, `memory` и `freeze`.
// `freeze` only reads the transform (lcms2 copies its pipeline) and allocates
// through the memory plugin, whose counters are atomic.
unsafe impl Sync for Handle {}

/// Сторона преобразования: источник профиля, модель прослойки, число каналов.
pub(crate) struct Side<'a> {
    pub source: Source<'a>,
    pub model: c_int,
    pub channels: usize,
}

impl Handle {
    pub(crate) fn new(
        src: &Side<'_>,
        dst: &Side<'_>,
        intent: c_int,
        precalc: impl Into<c_int>,
        bpc: c_int,
        budget: usize,
    ) -> Result<Handle, Failure> {
        // The precalculation code of the shim; `false` and `true` are its codes
        // 0 (default grid) and 1 (high resolution).
        let precalc: c_int = precalc.into();
        let raw_src = src.source.raw(src.model);
        let raw_dst = dst.source.raw(dst.model);
        let mut out: *mut RawTransform = std::ptr::null_mut();
        let mut err = RawError::new();
        // SAFETY: стороны указывают на живые байты профилей (или NULL у
        // встроенного); прослойка копирует их в свой контекст и не хранит
        // указатели после возврата. `out` и `err` — свои переменные.
        let status = unsafe {
            pdfe_icc_transform_new(
                &raw_src, &raw_dst, intent, precalc, bpc, budget, &mut out, &mut err,
            )
        };
        if status != STATUS_OK {
            return Err(failure(status, &err));
        }
        let raw = NonNull::new(out).ok_or(Failure::Usage)?;
        Ok(Handle {
            raw,
            in_channels: src.channels,
            out_channels: dst.channels,
        })
    }

    /// The multi-profile transform over `sources` in a row; `src` and `dst` give
    /// the models and channel counts of the data (their `source` is not read).
    pub(crate) fn chain(
        sources: &[Source<'_>],
        src: &Side<'_>,
        dst: &Side<'_>,
        intent: c_int,
        precalc: c_int,
        bpc: c_int,
        budget: usize,
    ) -> Result<Handle, Failure> {
        let sides: Vec<RawSide> = sources.iter().map(|source| source.raw(0)).collect();
        let count = c_int::try_from(sides.len()).map_err(|_| Failure::Usage)?;
        let mut out: *mut RawTransform = std::ptr::null_mut();
        let mut err = RawError::new();
        // SAFETY: `sides` holds `count` sides, each pointing to live profile bytes
        // (or NULL for the built-in one); the shim copies them into its own
        // context and keeps no pointer after it returns. `out` and `err` are own
        // variables.
        let status = unsafe {
            pdfe_icc_transform_chain(
                sides.as_ptr(),
                count,
                src.model,
                dst.model,
                intent,
                precalc,
                bpc,
                budget,
                &mut out,
                &mut err,
            )
        };
        if status != STATUS_OK {
            return Err(failure(status, &err));
        }
        let raw = NonNull::new(out).ok_or(Failure::Usage)?;
        Ok(Handle {
            raw,
            in_channels: src.channels,
            out_channels: dst.channels,
        })
    }

    /// The transform as the bytes of a device-link profile (version 3.4, the
    /// flags of the transform).
    pub(crate) fn freeze(&self) -> Result<Vec<u8>, Failure> {
        let mut bytes: *mut u8 = std::ptr::null_mut();
        let mut len: usize = 0;
        let mut err = RawError::new();
        // SAFETY: the transform lives as long as `Handle`; the shim only reads it
        // and writes the block pointer and its length into own variables.
        let status =
            unsafe { pdfe_icc_transform_freeze(self.raw.as_ptr(), &mut bytes, &mut len, &mut err) };
        if status != STATUS_OK {
            return Err(failure(status, &err));
        }
        if bytes.is_null() {
            return Err(Failure::Usage);
        }
        // SAFETY: on success the shim returns a malloc block of exactly `len`
        // initialised bytes; it is copied and freed once, here.
        let copy = unsafe {
            let copy = std::slice::from_raw_parts(bytes, len).to_vec();
            pdfe_icc_bytes_free(bytes);
            copy
        };
        Ok(copy)
    }

    /// Преобразует `pixels` пикселей. Длины проверяются здесь, чтобы прослойка
    /// не вышла за буферы; `false` — длины не согласованы.
    pub(crate) fn apply(&self, input: &[u16], output: &mut [u16], pixels: u32) -> bool {
        let n = pixels as usize;
        if self.in_channels.checked_mul(n) != Some(input.len())
            || self.out_channels.checked_mul(n) != Some(output.len())
        {
            return false;
        }
        // SAFETY: длины буферов ровно `pixels` пикселей входного и выходного
        // формата (проверено выше), буферы не перекрываются (`&` и `&mut`);
        // `cmsDoTransform` повторно входим.
        unsafe {
            pdfe_icc_transform_apply(
                self.raw.as_ptr(),
                input.as_ptr(),
                output.as_mut_ptr(),
                pixels,
            )
        };
        true
    }

    /// Живые байты пула контекста по счётчику плагина памяти.
    /// The ISO 18619 link of mode 2 uses its own matrix, not the lcms one.
    pub(crate) fn not_lcms(&self) -> bool {
        // SAFETY: the transform lives as long as `Handle`; the call reads one field.
        unsafe { pdfe_icc_transform_not_lcms(self.raw.as_ptr()) != 0 }
    }

    pub(crate) fn memory(&self) -> usize {
        // SAFETY: преобразование живо, пока жив `Handle`; функция читает
        // атомарный счётчик.
        unsafe { pdfe_icc_transform_memory(self.raw.as_ptr()) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: указатель получен от `pdfe_icc_transform_new` и
        // освобождается один раз.
        unsafe { pdfe_icc_transform_free(self.raw.as_ptr()) }
    }
}
