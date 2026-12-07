//! Вызовы прослойки `csrc/shim.c`. Единственное место крейта с `unsafe`;
//! наружу — безопасные обёртки.

use std::ffi::{c_char, c_long, c_uint, c_ulong};
use std::ptr::NonNull;

pub(crate) const KIND_OK: i32 = 0;
pub(crate) const KIND_MALFORMED: i32 = 1;
pub(crate) const KIND_UNSUPPORTED: i32 = 2;
pub(crate) const KIND_LIMIT: i32 = 3;
pub(crate) const KIND_USAGE: i32 = 4;

pub(crate) const COLOR_UNKNOWN: i32 = 0;
pub(crate) const COLOR_GRAY: i32 = 1;
pub(crate) const COLOR_YCBCR: i32 = 2;
pub(crate) const COLOR_RGB: i32 = 3;
pub(crate) const COLOR_CMYK: i32 = 4;
pub(crate) const COLOR_YCCK: i32 = 5;

/// `JMSG_LENGTH_MAX` в `jpeglib.h` 3.2.1.
const MSG: usize = 200;
const WARNINGS: usize = 16;

#[repr(C)]
pub(crate) struct Report {
    kind: i32,
    msg_code: i32,
    message: [c_char; MSG],
    warning_count: u64,
    warnings_stored: i32,
    warnings: [[c_char; MSG]; WARNINGS],
    warning_codes: [u64; 4],
}

fn c_text(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c.to_ne_bytes()[0])
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Report {
    fn new() -> Box<Report> {
        Box::new(Report {
            kind: KIND_OK,
            msg_code: 0,
            message: [0; MSG],
            warning_count: 0,
            warnings_stored: 0,
            warnings: [[0; MSG]; WARNINGS],
            warning_codes: [0; 4],
        })
    }

    pub(crate) fn kind(&self) -> i32 {
        self.kind
    }

    pub(crate) fn message(&self) -> String {
        c_text(&self.message)
    }

    pub(crate) fn warning_count(&self) -> u64 {
        self.warning_count
    }

    /// Коды всех предупреждений (`msg_code` libjpeg) без повторов, по возрастанию.
    pub(crate) fn warning_codes(&self) -> Vec<i32> {
        (0..256)
            .filter(|code| {
                self.warning_codes
                    .get(code / 64)
                    .is_some_and(|word| word >> (code % 64) & 1 == 1)
            })
            .map(|code| code as i32)
            .collect()
    }

    pub(crate) fn warnings(&self) -> Vec<String> {
        let n = usize::try_from(self.warnings_stored)
            .unwrap_or(0)
            .min(WARNINGS);
        self.warnings.iter().take(n).map(|w| c_text(w)).collect()
    }
}

/// Заголовок и размеры выхода, как их видит libjpeg.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RawHeader {
    pub width: u32,
    pub height: u32,
    pub components: i32,
    pub precision: i32,
    pub color: i32,
    pub jfif: i32,
    pub adobe: i32,
    pub adobe_transform: i32,
    pub progressive: i32,
    pub arithmetic: i32,
    pub lossless: i32,
    pub out_width: u32,
    pub out_height: u32,
    pub out_components: i32,
    pub out_color: i32,
}

#[repr(C)]
struct RawDecoder {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pdfe_jpeg_decoder_new() -> *mut RawDecoder;
    fn pdfe_jpeg_decoder_free(d: *mut RawDecoder);
    fn pdfe_jpeg_decoder_header(
        d: *mut RawDecoder,
        data: *const u8,
        len: c_ulong,
        max_memory: c_long,
        max_scans: c_uint,
        color: i32,
        header: *mut RawHeader,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_decoder_start(d: *mut RawDecoder, report: *mut Report) -> i32;
    fn pdfe_jpeg_decoder_read(
        d: *mut RawDecoder,
        out: *mut u8,
        len: usize,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_encode(
        data: *const u8,
        width: u32,
        height: u32,
        pixels: i32,
        quality: i32,
        subsampling: i32,
        ycc: i32,
        dpi: u32,
        progressive: i32,
        lossless: i32,
        out_cap: usize,
        icc: *const u8,
        icc_len: usize,
        out: *mut *mut u8,
        out_len: *mut usize,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_buffer_free(buffer: *mut u8);
    fn pdfe_jpeg_warning_eof() -> i32;
    fn pdfe_jpeg_stream_new() -> *mut RawStream;
    fn pdfe_jpeg_stream_free(s: *mut RawStream);
    fn pdfe_jpeg_stream_start(
        s: *mut RawStream,
        width: u32,
        height: u32,
        pixels: i32,
        quality: i32,
        subsampling: i32,
        ycc: i32,
        dpi: u32,
        icc: *const u8,
        icc_len: usize,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_stream_start_scaled(
        s: *mut RawStream,
        width: u32,
        height: u32,
        pixels: i32,
        scale: i32,
        subsampling: i32,
        ycc: i32,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_stream_write(
        s: *mut RawStream,
        data: *const u8,
        rows: u32,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_stream_finish(s: *mut RawStream, report: *mut Report) -> i32;
    fn pdfe_jpeg_stream_take(s: *const RawStream, out: *mut *const u8, len: *mut usize);
    fn pdfe_jpeg_stream_clear(s: *mut RawStream);
}

#[repr(C)]
struct RawStream {
    _private: [u8; 0],
}

/// Сжатие строками (бриф S1-36, Р5): объект прослойки, выход — в её накопителе до
/// [`Stream::clear`].
pub(crate) struct Stream {
    raw: NonNull<RawStream>,
    report: Box<Report>,
    /// Байт строки: ширина × компоненты.
    stride: usize,
}

// SAFETY: объект прослойки принадлежит только этой обёртке и не держит ссылок на
// данные вызывающего между вызовами; у libjpeg нет привязки объекта к потоку.
unsafe impl Send for Stream {}

impl Stream {
    /// Начать сжатие с профилем ICC в APP2 (пусто — без маркеров; бриф S1-78, П1);
    /// аргументы проверены в Rust так же, как у [`encode`].
    pub(crate) fn start_icc(args: &EncodeArgs, icc: &[u8]) -> Result<Stream, Box<Report>> {
        let mut report = Report::new();
        let components: usize = match args.pixels {
            0 => 1,
            1 => 3,
            2 => 4,
            _ => 0,
        };
        // SAFETY: функция без аргументов; итог проверяется на NULL.
        let Some(raw) = NonNull::new(unsafe { pdfe_jpeg_stream_new() }) else {
            report.kind = KIND_LIMIT;
            return Err(report);
        };
        let mut stream = Stream {
            raw,
            report,
            stride: (args.width as usize).saturating_mul(components),
        };
        // SAFETY: `raw` — живой объект прослойки; `icc` — живой срез, прослойка его только
        // читает до возврата; `report` — свой буфер.
        let kind = unsafe {
            pdfe_jpeg_stream_start(
                stream.raw.as_ptr(),
                args.width,
                args.height,
                args.pixels,
                args.quality,
                args.subsampling,
                args.ycc,
                args.dpi,
                icc.as_ptr(),
                icc.len(),
                &mut *stream.report,
            )
        };
        if kind != KIND_OK {
            let mut report = Report::new();
            std::mem::swap(&mut report, &mut stream.report);
            return Err(report);
        }
        Ok(stream)
    }

    /// Строки подряд: длина `data` — целое число строк (проверено в Rust).
    pub(crate) fn write(&mut self, data: &[u8]) -> Result<(), &Report> {
        let rows = data.len().checked_div(self.stride).unwrap_or(0);
        let rows = u32::try_from(rows).unwrap_or(u32::MAX);
        // SAFETY: `data` живёт весь вызов и содержит `rows × stride` байт; прослойка
        // читает не больше строк, чем осталось у кодера.
        let kind = unsafe {
            pdfe_jpeg_stream_write(self.raw.as_ptr(), data.as_ptr(), rows, &mut *self.report)
        };
        if kind == KIND_OK {
            Ok(())
        } else {
            Err(&self.report)
        }
    }

    pub(crate) fn finish(&mut self) -> Result<(), &Report> {
        // SAFETY: `raw` — живой объект прослойки.
        let kind = unsafe { pdfe_jpeg_stream_finish(self.raw.as_ptr(), &mut *self.report) };
        if kind == KIND_OK {
            Ok(())
        } else {
            Err(&self.report)
        }
    }

    /// Накопленные байты; живут до следующего вызова, меняющего кодер.
    pub(crate) fn output(&self) -> &[u8] {
        let mut out: *const u8 = std::ptr::null();
        let mut len = 0usize;
        // SAFETY: прослойка отдаёт указатель на свой накопитель и его длину.
        unsafe { pdfe_jpeg_stream_take(self.raw.as_ptr(), &mut out, &mut len) };
        if out.is_null() || len == 0 {
            return &[];
        }
        // SAFETY: `out` указывает на `len` байт накопителя, который не меняется, пока
        // жив заём `&self` (менять его могут только методы с `&mut self`).
        unsafe { std::slice::from_raw_parts(out, len) }
    }

    /// Забыть накопленные байты (память накопителя остаётся).
    pub(crate) fn clear(&mut self) {
        // SAFETY: `raw` — живой объект прослойки.
        unsafe { pdfe_jpeg_stream_clear(self.raw.as_ptr()) }
    }
}

/// Аргументы сжатия с масштабом таблиц (бриф S1-56, Т7); проверены в Rust.
pub(crate) struct ScaledArgs {
    pub width: u32,
    pub height: u32,
    pub pixels: i32,
    pub scale: i32,
    pub subsampling: i32,
    pub ycc: i32,
}

impl Stream {
    /// Начать сжатие с масштабом таблиц (`pdfe_jpeg_stream_start_scaled`).
    pub(crate) fn start_scaled(args: &ScaledArgs) -> Result<Stream, Box<Report>> {
        let mut report = Report::new();
        let components: usize = match args.pixels {
            0 => 1,
            1 => 3,
            2 => 4,
            _ => 0,
        };
        // SAFETY: функция без аргументов; итог проверяется на NULL.
        let Some(raw) = NonNull::new(unsafe { pdfe_jpeg_stream_new() }) else {
            report.kind = KIND_LIMIT;
            return Err(report);
        };
        let mut stream = Stream {
            raw,
            report,
            stride: (args.width as usize).saturating_mul(components),
        };
        // SAFETY: `raw` — живой объект прослойки; `report` — свой буфер.
        let kind = unsafe {
            pdfe_jpeg_stream_start_scaled(
                stream.raw.as_ptr(),
                args.width,
                args.height,
                args.pixels,
                args.scale,
                args.subsampling,
                args.ycc,
                &mut *stream.report,
            )
        };
        if kind != KIND_OK {
            let mut report = Report::new();
            std::mem::swap(&mut report, &mut stream.report);
            return Err(report);
        }
        Ok(stream)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: объект создан `pdfe_jpeg_stream_new` и освобождается один раз.
        unsafe { pdfe_jpeg_stream_free(self.raw.as_ptr()) }
    }
}

/// Код `JWRN_JPEG_EOF` сборки.
pub(crate) fn warning_eof() -> i32 {
    // SAFETY: функция без аргументов возвращает константу перечисления.
    unsafe { pdfe_jpeg_warning_eof() }
}

/// Разжатие по шагам. Держит заём `data`: libjpeg читает его до конца разжатия.
pub(crate) struct Decoder<'a> {
    raw: NonNull<RawDecoder>,
    data: &'a [u8],
    report: Box<Report>,
}

impl<'a> Decoder<'a> {
    /// `None` — не хватило памяти на структуру прослойки.
    pub(crate) fn new(data: &'a [u8]) -> Option<Decoder<'a>> {
        // SAFETY: функция прослойки без аргументов; NULL — отказ calloc.
        let raw = NonNull::new(unsafe { pdfe_jpeg_decoder_new() })?;
        Some(Decoder {
            raw,
            data,
            report: Report::new(),
        })
    }

    pub(crate) fn report(&self) -> &Report {
        &self.report
    }

    /// Заголовок и размеры выхода; `color` — номер `COLOR_*` или −1.
    pub(crate) fn header(
        &mut self,
        max_memory: c_long,
        max_scans: c_uint,
        color: i32,
    ) -> Result<RawHeader, ()> {
        let len = c_ulong::try_from(self.data.len()).map_err(|_| ())?;
        let mut header = RawHeader::default();
        // SAFETY: `raw` живо; `data` заимствован на всё время жизни декодера,
        // libjpeg читает из него `len` байт и в него не пишет; `header` и
        // `report` — свои структуры раскладки C.
        let kind = unsafe {
            pdfe_jpeg_decoder_header(
                self.raw.as_ptr(),
                self.data.as_ptr(),
                len,
                max_memory,
                max_scans,
                color,
                &mut header,
                &mut *self.report,
            )
        };
        if kind == KIND_OK { Ok(header) } else { Err(()) }
    }

    pub(crate) fn start(&mut self) -> Result<(), ()> {
        // SAFETY: `raw` живо, `data` всё ещё заимствован; прослойка сама
        // отказывает, если заголовок не прочитан.
        let kind = unsafe { pdfe_jpeg_decoder_start(self.raw.as_ptr(), &mut *self.report) };
        if kind == KIND_OK { Ok(()) } else { Err(()) }
    }

    /// Строки в `out`; прослойка проверяет, что длина ровно равна размеру выхода.
    pub(crate) fn read(&mut self, out: &mut [u8]) -> Result<(), ()> {
        // SAFETY: `out` — живой буфер длины `out.len()`; прослойка пишет в
        // него не больше, сверив длину с размером выхода.
        let kind = unsafe {
            pdfe_jpeg_decoder_read(
                self.raw.as_ptr(),
                out.as_mut_ptr(),
                out.len(),
                &mut *self.report,
            )
        };
        if kind == KIND_OK { Ok(()) } else { Err(()) }
    }
}

impl Drop for Decoder<'_> {
    fn drop(&mut self) {
        // SAFETY: указатель получен от `pdfe_jpeg_decoder_new` и
        // освобождается один раз.
        unsafe { pdfe_jpeg_decoder_free(self.raw.as_ptr()) }
    }
}

/// Параметры сжатия в числах прослойки.
pub(crate) struct EncodeArgs {
    pub width: u32,
    pub height: u32,
    pub pixels: i32,
    pub quality: i32,
    pub subsampling: i32,
    pub ycc: i32,
    pub dpi: u32,
    /// Только для тестов: `jpeg_simple_progression`, как `cjpeg -progressive`.
    pub progressive: bool,
    /// Только для тестов: `jpeg_enable_lossless(1, 0)`, как `cjpeg -lossless 1`.
    pub lossless: bool,
    /// Только для тестов: предел размера выхода ниже предела прослойки
    /// (`ULONG_MAX`); 0 — предел прослойки.
    pub out_cap: usize,
}

/// Сжатие; `data` — ровно `width × height × компоненты` байт (проверено в Rust).
pub(crate) fn encode(data: &[u8], args: &EncodeArgs) -> Result<Vec<u8>, Box<Report>> {
    encode_icc(data, args, &[])
}

/// Сжатие с профилем ICC в APP2 (пусто — без маркеров; бриф S1-78, П1).
pub(crate) fn encode_icc(
    data: &[u8],
    args: &EncodeArgs,
    icc: &[u8],
) -> Result<Vec<u8>, Box<Report>> {
    let components: usize = match args.pixels {
        0 => 1,
        1 => 3,
        2 => 4,
        _ => 0,
    };
    let expected = (args.width as usize)
        .checked_mul(args.height as usize)
        .and_then(|n| n.checked_mul(components));
    let mut report = Report::new();
    if components == 0 || expected != Some(data.len()) {
        report.kind = KIND_USAGE;
        return Err(report);
    }
    let mut out: *mut u8 = std::ptr::null_mut();
    let mut out_len = 0usize;
    // SAFETY: `data` — живой буфер ровно на `width × height × компоненты`
    // байт (проверено выше), `icc` — живой срез; прослойка их только читает; `out`,
    // `out_len`, `report` — свои переменные.
    let kind = unsafe {
        pdfe_jpeg_encode(
            data.as_ptr(),
            args.width,
            args.height,
            args.pixels,
            args.quality,
            args.subsampling,
            args.ycc,
            args.dpi,
            i32::from(args.progressive),
            i32::from(args.lossless),
            args.out_cap,
            icc.as_ptr(),
            icc.len(),
            &mut out,
            &mut out_len,
            &mut *report,
        )
    };
    if kind != KIND_OK || out.is_null() {
        return Err(report);
    }
    // SAFETY: при успехе `out` указывает на `out_len` байт, выделенных
    // libjpeg (`jpeg_mem_dest`); копируем и освобождаем один раз.
    let bytes = unsafe { std::slice::from_raw_parts(out, out_len) }.to_vec();
    // SAFETY: см. выше.
    unsafe { pdfe_jpeg_buffer_free(out) };
    Ok(bytes)
}
