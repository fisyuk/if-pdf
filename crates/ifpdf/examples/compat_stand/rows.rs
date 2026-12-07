//! Строки реальных вызывающих gs (бриф S1-47 П6а, п. 6; `design.md`, таблица «П6»):
//! дословно из источников, места файлов — `{in}`, `{in2}`, `{in3}`, `{ps}` (файл из одного
//! пробела), `{x3}` (пустышка `PDFX_def.ps`). Общие для теста `callers` и стенда.

/// Строка вызывающего: номер таблицы, устройство, аргументы с местами файлов `{in}`,
/// `{in2}`, `{in3}`, `{ps}`, `{x3}`.
pub struct Row {
    pub n: &'static str,
    pub device: &'static str,
    /// Коды колонки «Ожидание» (`design.md`, «П6»): наш код 1 допустим только с ними, пусто —
    /// только исход (а) (бриф п. 6, А-6). Строка 1 — `switch.unsupported` на странице с
    /// аннотацией, которую режимы рисуют по-разному; строка 14 — `pages.none` на входе
    /// короче 5 страниц.
    pub codes: &'static [&'static str],
    pub args: &'static [&'static str],
}

// ImageMagick c9b80a95e9ade05a7f7211643ea12e5cbe08dd28: `config/delegates.xml.in`, строка
// 108 (`ps:cmyk`), 107 (`ps:alpha`), 113 (`ps:mono`); `%u` — 4 (сглаживание), `-r%s` —
// `72x72`; опции — `coders/pdf.c`, строки 600–643; `-sOutputFile=%s` — временное имя с
// `%d` (здесь `magick-o%d`); `-f%s` — файл из одного пробела, затем вход.
const IM: [&str; 13] = [
    "-sstdout=%stderr",
    "-dQUIET",
    "-dSAFER",
    "-dBATCH",
    "-dNOPAUSE",
    "-dNOPROMPT",
    "-dMaxBitmap=500000000",
    "-dAlignToPixels=0",
    "-dGridFitTT=2",
    "-sDEVICE=pamcmyk32",
    "-dTextAlphaBits=4",
    "-dGraphicsAlphaBits=4",
    "-r72x72",
];
const IM_TAIL: [&str; 3] = ["-sOutputFile=magick-o%d", "-f{ps}", "-f{in}"];

macro_rules! im {
    ($device:literal, [$($opt:literal),*]) => {
        &[
            IM[0], IM[1], IM[2], IM[3], IM[4], IM[5], IM[6], IM[7], IM[8],
            concat!("-sDEVICE=", $device),
            IM[10], IM[11], IM[12], $($opt,)* IM_TAIL[0], IM_TAIL[1], IM_TAIL[2],
        ]
    };
}

pub const ROWS: &[Row] = &[
    Row {
        n: "1",
        device: "pamcmyk32",
        codes: &["switch.unsupported"],
        args: im!("pamcmyk32", ["-dPrinted=false"]),
    },
    Row {
        n: "2",
        device: "pamcmyk32",
        codes: &[],
        args: im!(
            "pamcmyk32",
            [
                "-dPrinted=false",
                "-dUseCropBox",
                "-dInterpolateControl=-1",
                "-dShowAnnots=false",
                "-dFirstPage=2",
                "-dLastPage=2"
            ]
        ),
    },
    Row {
        n: "3",
        device: "pamcmyk32",
        codes: &[],
        args: im!("pamcmyk32", ["-dPrinted=true"]),
    },
    Row {
        n: "4",
        device: "png16malpha",
        codes: &["device.not_ready"],
        args: im!("png16malpha", ["-dPrinted=false"]),
    },
    Row {
        n: "5",
        device: "pbmraw",
        codes: &["device.unsupported"],
        args: im!("pbmraw", ["-dPrinted=false"]),
    },
    // OCRmyPDF e3c7cb869365dc61882f104cf7a9951c2b8471c9: `src/ocrmypdf/_exec/ghostscript.py`,
    // `rasterize_pdf`, строки 288–311 (страница 1, 300 dpi; `-dUseCropBox`,
    // `-dFILTERVECTOR`, `-dPDFSTOPONERROR` — по флагам).
    Row {
        n: "6",
        device: "png16m",
        codes: &["device.not_ready"],
        args: &[
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dInterpolateControl=-1",
            "-sDEVICE=png16m",
            "-dFirstPage=1",
            "-dLastPage=1",
            "-r300.000000x300.000000",
            "-dTextAlphaBits=4",
            "-dGraphicsAlphaBits=4",
            "-o",
            "out.png",
            "-sstdout=%stderr",
            "-dAutoRotatePages=/None",
            "-f",
            "{in}",
        ],
    },
    Row {
        n: "7 pnggray",
        device: "pnggray",
        codes: &["device.not_ready"],
        args: &[
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dInterpolateControl=-1",
            "-sDEVICE=pnggray",
            "-dFirstPage=1",
            "-dLastPage=1",
            "-r300.000000x300.000000",
            "-dTextAlphaBits=4",
            "-dGraphicsAlphaBits=4",
            "-o",
            "out.png",
            "-sstdout=%stderr",
            "-dAutoRotatePages=/None",
            "-f",
            "{in}",
        ],
    },
    // `pngmono` — без AlphaBits (строки 281–286 того же файла).
    Row {
        n: "7 pngmono",
        device: "pngmono",
        codes: &["device.unsupported"],
        args: &[
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dInterpolateControl=-1",
            "-sDEVICE=pngmono",
            "-dFirstPage=1",
            "-dLastPage=1",
            "-r300.000000x300.000000",
            "-o",
            "out.png",
            "-sstdout=%stderr",
            "-dAutoRotatePages=/None",
            "-f",
            "{in}",
        ],
    },
    Row {
        n: "8",
        device: "png16m",
        codes: &["device.not_ready", "switch.unsupported"],
        args: &[
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dInterpolateControl=-1",
            "-sDEVICE=png16m",
            "-dFirstPage=1",
            "-dLastPage=1",
            "-r300.000000x300.000000",
            "-dTextAlphaBits=4",
            "-dGraphicsAlphaBits=4",
            "-dUseCropBox",
            "-dFILTERVECTOR",
            "-o",
            "out.png",
            "-sstdout=%stderr",
            "-dAutoRotatePages=/None",
            "-f",
            "{in}",
        ],
    },
    // Тот же файл, `generate_pdfa`, строки 510–534: `pdf_version` по умолчанию `1.5`,
    // сжатие — ветка `else` (строки 451–454), `jpeg_quality` по умолчанию — 95, `pdfa_part`
    // — `2`, `stop_on_error`, `jpeg_maxdpi`, `subset_fonts=False` — не заданы.
    // S1-88: the level 1.5 lowers the 1.7 input; the code comes from the PDF/A-2 rules on its
    // DeviceRGB (pdfa2:6.2.4.3-2) under policy 1, the same at level 1.7.
    Row {
        n: "9",
        device: "pdfwrite",
        codes: &["pdfa.cannot_conform"],
        args: &[
            "-dBATCH",
            "-dNOPAUSE",
            "-dSAFER",
            "-dCompatibilityLevel=1.5",
            "-sDEVICE=pdfwrite",
            "-dAutoRotatePages=/None",
            "-sColorConversionStrategy=LeaveColorUnchanged",
            "-dAutoFilterColorImages=true",
            "-dAutoFilterGrayImages=true",
            "-dNONATIVEFONTMAP",
            "-dJPEGQ=95",
            "-dPDFA=2",
            "-dPDFACompatibilityPolicy=1",
            "-o",
            "out.pdf",
            "-sstdout=%stderr",
            "{in}",
        ],
    },
    // https://ghostscript.readthedocs.io/en/gs10.08.0/VectorDevices.html (PDF/X-3):
    // `PDFX_def.ps` — пустышка `x3def.ps`, `input.ps` — вход.
    // S1-88: `-dPDFX=3` is accepted; the dummy `{x3}` (`%!PS` alone, no `pdfmark`) is not
    // a definition file the engine reads, so the run stops on it.
    Row {
        n: "10",
        device: "pdfwrite",
        codes: &["input.not_pdf"],
        args: &[
            "-dPDFX=3",
            "-dBATCH",
            "-dNOPAUSE",
            "-sColorConversionStrategy=CMYK",
            "-sDEVICE=pdfwrite",
            "-sOutputFile=out-x3.pdf",
            "{x3}",
            "{in}",
        ],
    },
    // Там же, `AlwaysOutline`.
    Row {
        n: "11",
        device: "pdfwrite",
        codes: &["postscript.setdistillerparams"],
        args: &[
            "-sDEVICE=pdfwrite",
            "-o",
            "out.pdf",
            "-c",
            "<< /AlwaysOutline [/Calibri (Comic Sans) cvn] >> setdistillerparams",
            "-f",
            "{in}",
        ],
    },
    // https://computing.stat.berkeley.edu/kb/pdf-manipulations/ (копия
    // https://web.archive.org/web/20260322191026/…): Merge, Subsetting (5–10), Compress,
    // Convert to Grayscale, Rotate Pages.
    Row {
        n: "12",
        device: "pdfwrite",
        codes: &[],
        args: &[
            "-dNOPAUSE",
            "-sDEVICE=pdfwrite",
            "-sOutputFile=output.pdf",
            "-dBATCH",
            "{in}",
            "{in2}",
            "{in3}",
        ],
    },
    Row {
        n: "13",
        device: "pdfwrite",
        codes: &["switch.unsupported"],
        args: &[
            "-sDEVICE=pdfwrite",
            "-dCompatibilityLevel=1.4",
            "-dPDFSETTINGS=/ebook",
            "-dNOPAUSE",
            "-dQUIET",
            "-dBATCH",
            "-sOutputFile=output.pdf",
            "{in}",
        ],
    },
    Row {
        n: "14",
        device: "pdfwrite",
        codes: &["pages.none"],
        args: &[
            "-sDEVICE=pdfwrite",
            "-dNOPAUSE",
            "-dQUIET",
            "-dBATCH",
            "-dFirstPage=5",
            "-dLastPage=10",
            "-sOutputFile=output.pdf",
            "{in}",
        ],
    },
    Row {
        n: "15",
        device: "pdfwrite",
        // Перевод в серый (S1-72 П4): изображения и шейдинги — до S1-52 П2, П3; группа и
        // контекст — отказы `run`.
        codes: &[
            "transform.not_ready",
            "transform.context",
            "transform.group_space",
        ],
        args: &[
            "-sDEVICE=pdfwrite",
            "-dNOPAUSE",
            "-dBATCH",
            "-dQUIET",
            "-sColorConversionStrategy=Gray",
            "-dProcessColorModel=/DeviceGray",
            "-sOutputFile=output.pdf",
            "{in}",
        ],
    },
    Row {
        n: "16",
        device: "pdfwrite",
        codes: &["postscript.setpagedevice"],
        args: &[
            "-sDEVICE=pdfwrite",
            "-dNOPAUSE",
            "-dBATCH",
            "-dQUIET",
            "-sOutputFile=output.pdf",
            "-c",
            "<</Orientation 1>> setpagedevice",
            "-f",
            "{in}",
        ],
    },
    // https://ghostscript.readthedocs.io/en/gs10.08.0/Devices.html (Ink coverage).
    Row {
        n: "17",
        device: "inkcov",
        codes: &[],
        args: &[
            "-dSAFER",
            "-dNOPAUSE",
            "-dBATCH",
            "-o-",
            "-sDEVICE=inkcov",
            "{in}",
        ],
    },
    // Своя строка: командной строки `tiffsep` в `Devices.html` нет (замер §1, §2 E).
    Row {
        n: "18",
        device: "tiffsep",
        codes: &[],
        args: &["-sDEVICE=tiffsep", "-r300", "-o", "out%d.tif", "{in}"],
    },
];
