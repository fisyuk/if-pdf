//! Набор синтетики проверки A3 брифа S1-10: в каждом файле испорчено одно место,
//! остальное верно. У каждого файла — ожидание `ifpdf-cos` (шаг и исход) и строка
//! таблицы брифа, к которой он относится.
//!
//! Устройство файла: 1 — каталог, 2 — дерево страниц, 3 — страница с `/Contents 4 0 R`,
//! 4 — содержимое (красный квадрат), 5 — объект, на который никто не ссылается
//! («нечитаемый»). Ghostscript рисует страницу и читает 1–4, но не 5.
use crate::ErrorKind;

use super::{Builder, Row, page, paint, stream_object, zlib};

/// Шаг, на котором проверяется исход.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    /// `File::open`.
    Open,
    /// `File::get` объекта с этим номером (поколение 0).
    Get(u32),
    /// `File::decode` потока с этим номером.
    Decode(u32),
}

/// Исход на шаге.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// Без предупреждений и ошибок.
    Clean,
    /// Предупреждение с этим кодом.
    Warn(&'static str),
    /// Отказ этого вида; текст ошибки содержит подстроку.
    Refuse(ErrorKind, &'static str),
    /// `get` даёт `None`.
    Absent,
}

/// Синтетический файл и ожидание.
#[derive(Clone, Debug)]
pub struct Case {
    /// Имя файла без `.pdf`.
    pub name: &'static str,
    /// Строка таблицы брифа.
    pub defect: &'static str,
    /// Случай правила четырёх случаев по брифу.
    pub case: &'static str,
    pub bytes: Vec<u8>,
    pub step: Step,
    pub outcome: Outcome,
}

const CATALOG: &str = "<< /Type /Catalog /Pages 2 0 R >>";
const PAGES: &str = "<< /Type /Pages /Count 1 /Kids [3 0 R] >>";
const UNREAD: &str = "<< /Unread true >>";

/// Тело `N G obj … endobj` с EOL.
fn obj(number: u32, body: &[u8]) -> Vec<u8> {
    [format!("{number} 0 obj\n").as_bytes(), body, b"\nendobj\n"].concat()
}

fn page3() -> Vec<u8> {
    page("4 0 R", "")
}

/// Объекты 1–5 по умолчанию; `replace` подменяет готовые куски.
fn chunks(replace: &[(u32, Vec<u8>)]) -> Vec<(u32, Vec<u8>)> {
    let defaults = [
        (1, obj(1, CATALOG.as_bytes())),
        (2, obj(2, PAGES.as_bytes())),
        (3, obj(3, &page3())),
        (4, obj(4, &paint(super::RED))),
        (5, obj(5, UNREAD.as_bytes())),
    ];
    defaults
        .into_iter()
        .map(|(number, chunk)| {
            replace
                .iter()
                .find(|(target, _)| *target == number)
                .map_or((number, chunk), |(_, chunk)| (number, chunk.clone()))
        })
        .collect()
}

/// Настройки классической однсекционной сборки.
struct Layout {
    version: &'static str,
    /// Сдвиг смещения записи объекта.
    shift: Option<(u32, usize)>,
    /// Поколение записи объекта вместо 0.
    generation: Option<(u32, u16)>,
    /// Строка записи вместо стандартной (номер, 20 байт).
    rows: Vec<(u32, String)>,
    /// Конец строки записи.
    eol: &'static str,
    trailer: String,
    /// Байты между телами и таблицей.
    before_xref: Vec<u8>,
    /// Хвост после `startxref`: число и далее.
    tail: Option<String>,
    /// Сдвиг числа `startxref`.
    startxref_shift: isize,
    /// Номера без записи (тела остаются в файле).
    skip: Vec<u32>,
    /// `/Size`, если не по числу записей.
    size: Option<u32>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            version: "1.7",
            shift: None,
            generation: None,
            rows: Vec::new(),
            eol: " \n",
            trailer: String::new(),
            before_xref: Vec::new(),
            tail: None,
            startxref_shift: 0,
            skip: Vec::new(),
            size: None,
        }
    }
}

/// Однсекционный PDF с классической таблицей из кусков `chunks`.
fn classic(chunks: &[(u32, Vec<u8>)], layout: &Layout) -> Vec<u8> {
    let mut pdf = format!("%PDF-{}\n%\u{e2}\u{e3}\n", layout.version).into_bytes();
    let mut offsets = Vec::new();
    for (number, chunk) in chunks {
        offsets.push((*number, pdf.len()));
        pdf.extend_from_slice(chunk);
    }
    pdf.extend_from_slice(&layout.before_xref);
    let xref = pdf.len();
    let last = chunks
        .iter()
        .map(|(number, _)| *number)
        .chain(layout.rows.iter().map(|(number, _)| *number))
        .max()
        .unwrap_or(0);
    let size = layout.size.unwrap_or(last + 1);
    pdf.extend_from_slice(format!("xref\n0 {}\n", last + 1).as_bytes());
    for number in 0..=last {
        if let Some((_, row)) = layout.rows.iter().find(|(target, _)| *target == number) {
            pdf.extend_from_slice(row.as_bytes());
            continue;
        }
        let offset = offsets
            .iter()
            .find(|(target, _)| *target == number)
            .map(|(_, offset)| *offset)
            .filter(|_| !layout.skip.contains(&number));
        let line = match (number, offset) {
            (0, _) => format!("0000000000 65535 f{}", layout.eol),
            (_, None) => format!("0000000000 00000 f{}", layout.eol),
            (_, Some(offset)) => {
                let shift = layout
                    .shift
                    .filter(|(target, _)| *target == number)
                    .map_or(0, |(_, shift)| shift);
                let generation = layout
                    .generation
                    .filter(|(target, _)| *target == number)
                    .map_or(0, |(_, generation)| generation);
                format!("{:010} {generation:05} n{}", offset + shift, layout.eol)
            }
        };
        pdf.extend_from_slice(line.as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {size} /Root 1 0 R {} >>\n",
            layout.trailer
        )
        .as_bytes(),
    );
    let target = xref.saturating_add_signed(layout.startxref_shift);
    match &layout.tail {
        Some(tail) => pdf.extend_from_slice(format!("startxref\n{target}\n{tail}").as_bytes()),
        None => pdf.extend_from_slice(format!("startxref\n{target}\n%%EOF\n").as_bytes()),
    }
    pdf
}

fn plain(replace: &[(u32, Vec<u8>)]) -> Vec<u8> {
    classic(&chunks(replace), &Layout::default())
}

/// Тело потока с данными `data` и словарём `entries` (без `/Length`).
fn stream_chunk(number: u32, entries: &str, data: &[u8]) -> Vec<u8> {
    obj(number, &stream_object(data, entries))
}

/// Тело потока с произвольными байтами между `>>` и `endobj`.
fn raw_stream(number: u32, dict: &str, framing: &[u8]) -> Vec<u8> {
    [
        format!("{number} 0 obj\n<< {dict} >>\n").as_bytes(),
        framing,
        b"\nendobj\n",
    ]
    .concat()
}

const CONTENT: &[u8] = b"1 0 0 rg 0 0 40 40 re f";

/// Содержимое страницы под Flate с подменой сжатых байтов.
fn flate_content(edit: impl Fn(Vec<u8>) -> Vec<u8>) -> Vec<u8> {
    let packed = edit(zlib(CONTENT));
    stream_chunk(4, "/Filter /FlateDecode", &packed)
}

/// Страница с изображением 2×2 (объект 6) под Flate с подменой сжатых байтов.
fn flate_image(edit: impl Fn(Vec<u8>) -> Vec<u8>) -> Vec<u8> {
    image_file("/Filter /FlateDecode", |pixels| edit(zlib(pixels)), true)
}

/// Изображение 2×2 (объект 6) с фильтром `filter` и данными `encode(пиксели)`;
/// `drawn` — страница рисует его, иначе на него никто не ссылается.
fn image_file(filter: &str, encode: impl Fn(&[u8]) -> Vec<u8>, drawn: bool) -> Vec<u8> {
    let pixels = [255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
    let image = stream_chunk(
        6,
        &format!(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 {filter}"
        ),
        &encode(&pixels),
    );
    let mut parts = if drawn {
        chunks(&[
            (
                3,
                obj(
                    3,
                    &page("4 0 R", "/Resources << /XObject << /Im 6 0 R >> >>"),
                ),
            ),
            (4, stream_chunk(4, "", b"q 40 0 0 40 0 0 cm /Im Do Q")),
        ])
    } else {
        chunks(&[])
    };
    parts.push((6, image));
    classic(&parts, &Layout::default())
}

/// LZW содержимого страницы с кодом больше размера таблицы в середине.
fn lzw_bad_code() -> Vec<u8> {
    let mut bits = super::BitWriter::default();
    for byte in b"0 0 1 rg " {
        bits.write(usize::from(*byte), 9);
    }
    bits.write(400, 9);
    for byte in b"0 0 40 40 re f" {
        bits.write(usize::from(*byte), 9);
    }
    bits.write(257, 9);
    bits.finish(0)
}

fn cut(bytes: Vec<u8>, count: usize) -> Vec<u8> {
    let keep = bytes.len().saturating_sub(count);
    bytes.into_iter().take(keep).collect()
}

/// Однсекционный PDF с потоком xref (`/W [1 4 2]`); `edit` правит словарь и строки.
struct StreamLayout {
    version: &'static str,
    dict: String,
    /// Строки записей вместо стандартных (номер → тип, поле, поколение).
    rows: Vec<(u32, (u8, u32, u16))>,
    endobj: bool,
    /// Сжать данные xref без конца потока zlib.
    unfinished: bool,
    /// `/W` и упаковка записей.
    widths: [usize; 3],
    /// Первый номер записей.
    first: u32,
}

impl Default for StreamLayout {
    fn default() -> Self {
        Self {
            version: "1.5",
            dict: String::new(),
            rows: Vec::new(),
            endobj: true,
            unfinished: false,
            widths: [1, 4, 2],
            first: 0,
        }
    }
}

fn xref_stream(chunks: &[(u32, Vec<u8>)], layout: &StreamLayout) -> Vec<u8> {
    let mut pdf = format!("%PDF-{}\n%\u{e2}\u{e3}\n", layout.version).into_bytes();
    let mut offsets = Vec::new();
    for (number, chunk) in chunks {
        offsets.push((*number, pdf.len()));
        pdf.extend_from_slice(chunk);
    }
    let xref = pdf.len();
    let own = chunks.iter().map(|(number, _)| *number).max().unwrap_or(0) + 1;
    let mut data = Vec::new();
    for number in layout.first..=own {
        let row = layout
            .rows
            .iter()
            .find(|(target, _)| *target == number)
            .map(|(_, row)| *row)
            .unwrap_or_else(|| {
                if number == own {
                    return (1, xref as u32, 0);
                }
                match offsets.iter().find(|(target, _)| *target == number) {
                    Some((_, offset)) if number != 0 => (1, *offset as u32, 0),
                    _ => (0, 0, if number == 0 { u16::MAX } else { 0 }),
                }
            });
        let (kind, field, generation) = row;
        let [kind_width, field_width, generation_width] = layout.widths;
        data.extend(kind.to_be_bytes().iter().rev().take(kind_width).rev());
        data.extend(field.to_be_bytes().iter().rev().take(field_width).rev());
        data.extend(
            generation
                .to_be_bytes()
                .iter()
                .rev()
                .take(generation_width)
                .rev(),
        );
    }
    let (data, filter) = if layout.unfinished {
        (super::zlib_unfinished(&data), "/Filter /FlateDecode")
    } else {
        (data, "")
    };
    let [w0, w1, w2] = layout.widths;
    pdf.extend_from_slice(
        format!(
            "{own} 0 obj\n<< /Type /XRef /Size {} /W [{w0} {w1} {w2}] /Root 1 0 R {filter} {} /Length {} >>\nstream\n",
            own + 1,
            layout.dict,
            data.len()
        )
        .as_bytes(),
    );
    pdf.extend(data);
    pdf.extend_from_slice(b"\nendstream\n");
    if layout.endobj {
        pdf.extend_from_slice(b"endobj\n");
    }
    pdf.extend_from_slice(format!("startxref\n{xref}\n%%EOF\n").as_bytes());
    pdf
}

/// Поток объектов 7 с членами 5 и 6 и поток xref; страница ссылается на 6.
fn object_stream_file(member5: &str, member6: &str, length: Option<&str>) -> Vec<u8> {
    let members: [(u32, &[u8]); 2] = [(5, member5.as_bytes()), (6, member6.as_bytes())];
    let mut directory = String::new();
    let mut body = Vec::new();
    for (number, member) in members {
        directory.push_str(&format!("{number} {} ", body.len()));
        body.extend_from_slice(member);
        body.push(b'\n');
    }
    let data = [directory.as_bytes(), &body].concat();
    let entries = format!("/Type /ObjStm /N 2 /First {}", directory.len());
    let container = match length {
        None => stream_chunk(7, &entries, &data),
        Some(reference) => [
            format!("7 0 obj\n<< {entries} /Length {reference} >>\nstream\n").as_bytes(),
            &data,
            b"\nendstream\nendobj\n",
        ]
        .concat(),
    };
    let mut parts = chunks(&[(
        3,
        obj(
            3,
            &page("4 0 R", "/Resources << /ExtGState << /G 6 0 R >> >>"),
        ),
    )]);
    parts.retain(|(number, _)| *number != 5);
    parts.push((7, container));
    let rows = vec![(5, (2, 7, 0)), (6, (2, 7, 1))];
    if length.is_some() {
        parts.push((8, obj(8, data.len().to_string().as_bytes())));
    }
    xref_stream(
        &parts,
        &StreamLayout {
            rows,
            ..StreamLayout::default()
        },
    )
}

/// Обновление по `/Prev`: база из 1–5 и вторая секция с синим содержимым.
fn incremental(prev: Option<usize>) -> Vec<u8> {
    let mut file = Builder::new("1.4");
    let rows = file.base(super::RED);
    let first = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(first);
    let blue = file.obj(4, 0, &paint(super::BLUE));
    let previous = prev.unwrap_or(first);
    let second = file.table(
        &[(4, Row::At(blue, 0))],
        &format!("/Size 5 /Root 1 0 R /Prev {previous}"),
    );
    file.startxref(second);
    file.0
}

fn replace_first(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    match super::position(bytes, from) {
        Some(at) => [
            bytes.get(..at).unwrap_or_default(),
            to,
            bytes.get(at + from.len()..).unwrap_or_default(),
        ]
        .concat(),
        None => bytes.to_vec(),
    }
}

/// Весь набор синтетики.
#[allow(clippy::too_many_lines)]
pub fn synthetic() -> Vec<Case> {
    use ErrorKind::{Malformed, Unsupported};
    use Outcome::{Absent, Clean, Refuse, Warn};
    use Step::{Decode, Get, Open};
    let case = |name, defect, case, bytes, step, outcome| Case {
        name,
        defect,
        case,
        bytes,
        step,
        outcome,
    };
    let unread = |body: &str| plain(&[(5, obj(5, body.as_bytes()))]);
    let page_with = |extra: &str| {
        plain(&[(
            3,
            obj(
                3,
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] {extra} /Contents 4 0 R >>"
                )
                .as_bytes(),
            ),
        )])
    };
    let content_frame = |framing: &[u8]| plain(&[(4, raw_stream(4, "/Length 23", framing))]);
    let unread_frame = |framing: &[u8]| plain(&[(5, raw_stream(5, "/Length 23", framing))]);
    let framed = |inner: &[u8]| [&b"stream\n"[..], CONTENT, inner].concat();
    vec![
        // Структура файла и xref.
        case("ok", "верный файл", "1", plain(&[]), Open, Clean),
        case(
            "off_plus2",
            "смещение записи +2, внутрь объекта",
            "3",
            classic(
                &chunks(&[]),
                &Layout {
                    shift: Some((4, 2)),
                    ..Layout::default()
                },
            ),
            Open,
            Refuse(Malformed, "N G obj"),
        ),
        case(
            "off_ws_ref",
            "смещение на пробел перед N G obj",
            "2",
            classic(
                &chunks(&[(4, [&b"  "[..], &obj(4, &paint(super::RED))].concat())]),
                &Layout::default(),
            ),
            Open,
            Warn("pdf.xref_offset"),
        ),
        case(
            "off_comment_ref",
            "смещение на комментарий перед N G obj",
            "2",
            classic(
                &chunks(&[(4, [&b"% c\n"[..], &obj(4, &paint(super::RED))].concat())]),
                &Layout::default(),
            ),
            Open,
            Warn("pdf.xref_offset"),
        ),
        case(
            "no_eof",
            "нет %%EOF",
            "2",
            classic(
                &chunks(&[]),
                &Layout {
                    tail: Some(String::new()),
                    ..Layout::default()
                },
            ),
            Open,
            Warn("pdf.eof"),
        ),
        case(
            "eof_garbage",
            "мусор после %%EOF",
            "2",
            classic(
                &chunks(&[]),
                &Layout {
                    tail: Some("%%EOF\ngarbage\n".into()),
                    ..Layout::default()
                },
            ),
            Open,
            Warn("pdf.eof"),
        ),
        case(
            "startxref_mid",
            "startxref мимо, в середину объекта",
            "3",
            classic(
                &chunks(&[]),
                &Layout {
                    startxref_shift: -30,
                    ..Layout::default()
                },
            ),
            Open,
            Refuse(Malformed, "/XRef"),
        ),
        case(
            "startxref_ws",
            "startxref на пробел перед xref",
            "2",
            classic(
                &chunks(&[]),
                &Layout {
                    before_xref: b"\n\n".to_vec(),
                    startxref_shift: -1,
                    ..Layout::default()
                },
            ),
            Open,
            Warn("pdf.startxref"),
        ),
        case(
            "gen_mismatch",
            "поколение тела не равно записи",
            "3",
            classic(
                &chunks(&[]),
                &Layout {
                    generation: Some((4, 1)),
                    ..Layout::default()
                },
            ),
            Open,
            Refuse(Malformed, "different number"),
        ),
        case(
            "entry19",
            "запись xref 19 байт",
            "3",
            classic(
                &chunks(&[]),
                &Layout {
                    eol: "\n",
                    ..Layout::default()
                },
            ),
            Open,
            Refuse(Malformed, "classic xref table"),
        ),
        case(
            "entry_crlf",
            "записи с EOL CR LF без пробела",
            "1",
            classic(
                &chunks(&[]),
                &Layout {
                    eol: "\r\n",
                    ..Layout::default()
                },
            ),
            Open,
            Clean,
        ),
        case(
            "nzero_unref",
            "запись n со смещением 0, номер не разыменован",
            "2",
            classic(
                &chunks(&[]),
                &Layout {
                    rows: vec![(5, "0000000000 00000 n \n".into())],
                    ..Layout::default()
                },
            ),
            Open,
            Warn("pdf.xref_zero"),
        ),
        case(
            "nzero_get",
            "запись n со смещением 0: get этого номера",
            "3",
            classic(
                &chunks(&[]),
                &Layout {
                    rows: vec![(5, "0000000000 00000 n \n".into())],
                    ..Layout::default()
                },
            ),
            Get(5),
            Refuse(Malformed, "offset 0"),
        ),
        case(
            "nzero_ref",
            "запись n со смещением 0, номер разыменован, тело есть",
            "3",
            classic(
                &chunks(&[]),
                &Layout {
                    rows: vec![(4, "0000000000 00000 n \n".into())],
                    ..Layout::default()
                },
            ),
            Get(4),
            Refuse(Malformed, "offset 0"),
        ),
        case(
            "obj0_gen0",
            "объект 0 с поколением 0",
            "2",
            classic(
                &chunks(&[]),
                &Layout {
                    rows: vec![(0, "0000000000 00000 f \n".into())],
                    ..Layout::default()
                },
            ),
            Open,
            Warn("pdf.xref_free0"),
        ),
        case(
            "obj0_n",
            "n у объекта 0",
            "3",
            classic(
                &chunks(&[]),
                &Layout {
                    rows: vec![(0, "0000000000 65535 n \n".into())],
                    ..Layout::default()
                },
            ),
            Open,
            Refuse(Malformed, "object 0"),
        ),
        case(
            "subsection_not0",
            "единственная секция: подсекция не с 0",
            "2",
            {
                let mut file = Builder::new("1.7");
                let rows = file.base(super::RED);
                let rows = rows
                    .into_iter()
                    .filter(|(number, _)| *number != 0)
                    .collect::<Vec<_>>();
                let xref = file.table(&rows, "/Size 5 /Root 1 0 R");
                file.startxref(xref);
                file.0
            },
            Open,
            Warn("pdf.xref_subsection"),
        ),
        case(
            "two_subsections",
            "единственная секция: две подсекции",
            "2",
            {
                let mut file = Builder::new("1.7");
                let mut rows = file.base(super::RED);
                let unread = file.obj(6, 0, UNREAD.as_bytes());
                rows.push((6, Row::At(unread, 0)));
                let xref = file.table(&rows, "/Size 7 /Root 1 0 R");
                file.startxref(xref);
                file.0
            },
            Open,
            Warn("pdf.xref_subsection"),
        ),
        case(
            "size3",
            "запись за /Size",
            "3",
            classic(
                &chunks(&[]),
                &Layout {
                    size: Some(5),
                    ..Layout::default()
                },
            ),
            Open,
            Refuse(Malformed, "not less than /Size"),
        ),
        case(
            "xs_type3",
            "запись типа 3 в потоке xref — ссылка на null (§7.5.8.3; S1-61, Т1)",
            "1",
            xref_stream(
                &chunks(&[]),
                &StreamLayout {
                    rows: vec![(5, (3, 0, 0))],
                    ..StreamLayout::default()
                },
            ),
            Open,
            Warn("pdf.xref_type"),
        ),
        case(
            "xs_type9",
            "запись типа 9 в потоке xref — ссылка на null (§7.5.8.3; S1-61, Т1)",
            "1",
            xref_stream(
                &chunks(&[]),
                &StreamLayout {
                    rows: vec![(5, (9, 123, 0))],
                    ..StreamLayout::default()
                },
            ),
            Open,
            Warn("pdf.xref_type"),
        ),
        case(
            "xs_index_empty",
            "подсекция /Index из нуля записей",
            "1",
            xref_stream(
                &chunks(&[]),
                &StreamLayout {
                    dict: "/Index [0 7 7 0]".into(),
                    ..StreamLayout::default()
                },
            ),
            Open,
            Clean,
        ),
        case(
            "xs_w0",
            "нулевая ширина первого поля /W",
            "1",
            xref_stream(
                &chunks(&[]),
                &StreamLayout {
                    widths: [0, 4, 2],
                    first: 1,
                    dict: "/Index [1 6]".into(),
                    ..StreamLayout::default()
                },
            ),
            Open,
            Clean,
        ),
        case(
            "xs_v14",
            "поток xref при заголовке 1.4",
            "2",
            xref_stream(
                &chunks(&[]),
                &StreamLayout {
                    version: "1.4",
                    ..StreamLayout::default()
                },
            ),
            Open,
            Warn("pdf.version"),
        ),
        case(
            "xs_no_endobj",
            "нет endobj у секции-потока xref",
            "2",
            xref_stream(
                &chunks(&[]),
                &StreamLayout {
                    endobj: false,
                    ..StreamLayout::default()
                },
            ),
            Open,
            Warn("pdf.endobj"),
        ),
        case(
            "xs_flate_truncated",
            "поток xref оборван внутри данных Flate",
            "2",
            xref_stream(
                &chunks(&[]),
                &StreamLayout {
                    unfinished: true,
                    ..StreamLayout::default()
                },
            ),
            Open,
            Warn("pdf.flate_truncated"),
        ),
        case(
            "header_18",
            "заголовок 1.8",
            "2",
            classic(
                &chunks(&[]),
                &Layout {
                    version: "1.8",
                    ..Layout::default()
                },
            ),
            Open,
            Warn("pdf.header"),
        ),
        case(
            "header_21",
            "заголовок 2.1",
            "2",
            classic(
                &chunks(&[]),
                &Layout {
                    version: "2.1",
                    ..Layout::default()
                },
            ),
            Open,
            Warn("pdf.header"),
        ),
        case(
            "header_30",
            "заголовок 3.0",
            "2",
            classic(
                &chunks(&[]),
                &Layout {
                    version: "3.0",
                    ..Layout::default()
                },
            ),
            Open,
            Warn("pdf.header"),
        ),
        case(
            "header_170",
            "заголовок 1.70",
            "2",
            classic(
                &chunks(&[]),
                &Layout {
                    version: "1.70",
                    ..Layout::default()
                },
            ),
            Open,
            Warn("pdf.header"),
        ),
        case(
            "garbage_header",
            "мусор перед %PDF-, смещения от % (§7.5.2; S1-61, Т1)",
            "1",
            [&b"junk\n"[..], &plain(&[])].concat(),
            Open,
            Warn("pdf.header"),
        ),
        case(
            "gap_junk",
            "мусор, не объект, между объектами",
            "2",
            classic(
                &chunks(&[(
                    5,
                    [&b"junk junk\n"[..], &obj(5, UNREAD.as_bytes())].concat(),
                )]),
                &Layout {
                    shift: Some((5, 10)),
                    ..Layout::default()
                },
            ),
            Open,
            Warn("pdf.gap"),
        ),
        case(
            "body_noentry_unref",
            "тело без записи, номер не разыменован",
            "2",
            classic(
                &chunks(&[]),
                &Layout {
                    skip: vec![5],
                    ..Layout::default()
                },
            ),
            Open,
            Warn("pdf.gap"),
        ),
        case(
            "body_noentry_get",
            "тело без записи: get этого номера",
            "3",
            classic(
                &chunks(&[]),
                &Layout {
                    skip: vec![5],
                    ..Layout::default()
                },
            ),
            Get(5),
            Refuse(Malformed, "outside the xref tables"),
        ),
        case(
            "body_noentry_ref",
            "тело без записи, номер разыменован",
            "3",
            classic(
                &chunks(&[]),
                &Layout {
                    skip: vec![4],
                    ..Layout::default()
                },
            ),
            Get(4),
            Refuse(Malformed, "outside the xref tables"),
        ),
        case(
            "prev_off",
            "инкрементальный, /Prev мимо",
            "3",
            incremental(Some(15)),
            Open,
            Refuse(Malformed, "/Prev"),
        ),
        // Границы тел.
        case(
            "obj_no_space",
            "3 0 obj<< без пробела",
            "1",
            plain(&[(
                3,
                [
                    &b"3 0 obj<<"[..],
                    page3().get(2..).unwrap_or_default(),
                    b"\nendobj\n",
                ]
                .concat(),
            )]),
            Open,
            Clean,
        ),
        case(
            "obj_glued",
            "3 0obj",
            "3",
            plain(&[(3, [&b"3 0obj\n"[..], &page3(), b"\nendobj\n"].concat())]),
            Open,
            Refuse(Malformed, "N G obj"),
        ),
        case(
            "len_ref",
            "/Length короче, объект читается",
            "3",
            plain(&[(4, raw_stream(4, "/Length 20", &framed(b"\nendstream")))]),
            Open,
            Refuse(Malformed, "/Length"),
        ),
        case(
            "len_long_ref",
            "/Length длиннее, объект читается",
            "3",
            plain(&[(4, raw_stream(4, "/Length 26", &framed(b"\nendstream")))]),
            Open,
            Refuse(Malformed, "/Length"),
        ),
        case(
            "len_unref",
            "/Length неверен в нечитаемом объекте",
            "2 (строже gs)",
            plain(&[(5, raw_stream(5, "/Length 20", &framed(b"\nendstream")))]),
            Open,
            Refuse(Malformed, "/Length"),
        ),
        case(
            "stream_end_ws",
            "лишние пробельные перед endstream",
            "2",
            content_frame(&framed(b"\n\n  endstream")),
            Open,
            Warn("pdf.stream_end"),
        ),
        case(
            "stream_sp_lf",
            "stream, пробел, LF",
            "2",
            content_frame(&[&b"stream \n"[..], CONTENT, b"\nendstream"].concat()),
            Open,
            Warn("pdf.stream_keyword"),
        ),
        case(
            "stream_cr",
            "stream, затем только CR",
            "3",
            content_frame(&[&b"stream\r"[..], CONTENT, b"\nendstream"].concat()),
            Open,
            Refuse(Malformed, "missing end-of-line"),
        ),
        case(
            "stream_no_eol",
            "stream без EOL",
            "3",
            content_frame(&[&b"stream"[..], CONTENT, b"\nendstream"].concat()),
            Open,
            Refuse(Malformed, "endobj"),
        ),
        case(
            "comment_endstream_endobj",
            "комментарий между endstream и endobj — пробельный (§7.2.4; S1-61, Т1)",
            "1",
            content_frame(&framed(b"\nendstream % c")),
            Open,
            Clean,
        ),
        case(
            "noendobj_ref",
            "нет endobj у обычного объекта, объект читается",
            "3",
            plain(&[(3, [&b"3 0 obj\n"[..], &page3(), b"\nendobx\n"].concat())]),
            Open,
            Refuse(Malformed, "endobj"),
        ),
        case(
            "noendobj_unref",
            "нет endobj в нечитаемом объекте",
            "2 (строже gs)",
            plain(&[(
                5,
                [&b"5 0 obj\n"[..], UNREAD.as_bytes(), b"\nendobx\n"].concat(),
            )]),
            Open,
            Refuse(Malformed, "endobj"),
        ),
        case(
            "unterm_ref",
            "незакрытая строка, объект читается",
            "3",
            page_with("/X (abc"),
            Open,
            Refuse(Malformed, "unclosed"),
        ),
        case(
            "unterm_unref",
            "незакрытая строка в нечитаемом объекте",
            "2 (строже gs)",
            unread("<< /X (abc >>"),
            Open,
            Refuse(Malformed, "unclosed"),
        ),
        case(
            "cr_in_string",
            "CR в строке",
            "1",
            page_with("/X (a\rb)"),
            Open,
            Clean,
        ),
        case(
            "odd_hex",
            "нечётная hex-строка",
            "1",
            page_with("/X <414>"),
            Open,
            Clean,
        ),
        case(
            "no_eol_endstream",
            "нет EOL перед endstream",
            "1",
            content_frame(&framed(b"endstream")),
            Open,
            Clean,
        ),
        case(
            "len_unref_endstream_ws",
            "лишние пробельные перед endstream в нечитаемом объекте",
            "2",
            unread_frame(&framed(b"\r\n\r\nendstream")),
            Open,
            Warn("pdf.stream_end"),
        ),
        // Значения.
        case(
            "dup_mediabox",
            "повтор ключа, разные значения, объект читается",
            "2",
            page_with("/MediaBox [0 0 100 100]"),
            Get(3),
            Warn("pdf.duplicate_key"),
        ),
        case(
            "dup_unref",
            "повтор ключа в нечитаемом объекте",
            "2",
            unread("<< /A 1 /A 2 >>"),
            Get(5),
            Warn("pdf.duplicate_key"),
        ),
        case(
            "badname_page",
            "/A#ZZ, объект читается",
            "3",
            page_with("/A#ZZ 1"),
            Get(3),
            Refuse(Malformed, "#xx"),
        ),
        case(
            "badname_unref",
            "/A#ZZ в нечитаемом объекте",
            "3 при чтении",
            unread("<< /A#ZZ 1 >>"),
            Get(5),
            Refuse(Malformed, "#xx"),
        ),
        case(
            "exp_page",
            "1e0, объект читается",
            "3",
            page_with("/UserUnit 1e0"),
            Get(3),
            Refuse(Malformed, "1e0"),
        ),
        case(
            "exp_unref",
            "1e0 в нечитаемом объекте",
            "3 при чтении",
            unread("<< /A 1e0 >>"),
            Get(5),
            Refuse(Malformed, "1e0"),
        ),
        case(
            "big_page",
            "целое больше i64, объект читается",
            "3",
            page_with("/Rotate 99999999999999999999"),
            Get(3),
            Refuse(Malformed, "i64"),
        ),
        case(
            "big_unref",
            "целое больше i64 в нечитаемом объекте",
            "3 при чтении",
            unread("<< /A 99999999999999999999 >>"),
            Get(5),
            Refuse(Malformed, "i64"),
        ),
        case(
            "bigref_unref",
            "номер ссылки больше i64 в нечитаемом объекте",
            "3 при чтении",
            unread("<< /Pg 18446744073386459286 0 R >>"),
            Get(5),
            Refuse(Malformed, "invalid reference"),
        ),
        case(
            "big_struct",
            "номер ссылки больше i64 в StructElem",
            "3 при чтении",
            {
                let catalog = "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 5 0 R >>";
                plain(&[
                    (1, obj(1, catalog.as_bytes())),
                    (5, obj(5, b"<< /Type /StructTreeRoot /K << /Type /StructElem /S /P /Pg 18446744073386459286 0 R >> >>")),
                ])
            },
            Get(5),
            Refuse(Malformed, "invalid reference"),
        ),
        case(
            "dotdot",
            "1..0",
            "3",
            page_with("/UserUnit 1..0"),
            Get(3),
            Refuse(Malformed, "1..0"),
        ),
        case(
            "name00",
            "/A#00B",
            "?",
            unread("<< /A#00B 1 >>"),
            Get(5),
            Refuse(Malformed, "#00"),
        ),
        case(
            "gen70000",
            "3 70000 R",
            "?",
            unread("<< /A 3 70000 R >>"),
            Get(5),
            Refuse(Malformed, "invalid reference"),
        ),
        case(
            "brace",
            "{ в значении",
            "?",
            unread("<< /A { 1 } >>"),
            Get(5),
            Refuse(Malformed, "curly"),
        ),
        case(
            "word",
            "незнакомое слово в значении",
            "?",
            unread("<< /A foo >>"),
            Get(5),
            Refuse(Malformed, "word"),
        ),
        case(
            "stdict_exp_unref",
            "1e0 в словаре нерисуемого потока",
            "3 при чтении",
            plain(&[(5, stream_chunk(5, "/A 1e0", b"x"))]),
            Get(5),
            Refuse(Malformed, "1e0"),
        ),
        case(
            "stdict_big_unref",
            "целое больше i64 в словаре нерисуемого потока",
            "3 при чтении",
            plain(&[(5, stream_chunk(5, "/A 99999999999999999999", b"x"))]),
            Get(5),
            Refuse(Malformed, "i64"),
        ),
        case(
            "stdict_badname_unref",
            "/A#ZZ в словаре нерисуемого потока",
            "3 при чтении",
            plain(&[(5, stream_chunk(5, "/A#ZZ 1", b"x"))]),
            Get(5),
            Refuse(Malformed, "#xx"),
        ),
        case(
            "stdict_big_ref",
            "целое больше i64 в словаре рисуемого потока",
            "3",
            plain(&[(4, stream_chunk(4, "/A 99999999999999999999", CONTENT))]),
            Get(4),
            Refuse(Malformed, "i64"),
        ),
        case(
            "objstm_ok",
            "/ObjStm без дефекта",
            "1",
            object_stream_file("<< /Unread true >>", "<< /Type /ExtGState /ca 0.5 >>", None),
            Get(6),
            Clean,
        ),
        case(
            "objstm_big_sibling",
            "целое больше i64 в соседнем члене /ObjStm: читаемый член",
            "2",
            object_stream_file(
                "<< /A 99999999999999999999 >>",
                "<< /Type /ExtGState /ca 0.5 >>",
                None,
            ),
            Get(6),
            Clean,
        ),
        case(
            "objstm_big_member",
            "целое больше i64 в члене /ObjStm",
            "3 при чтении",
            object_stream_file(
                "<< /A 99999999999999999999 >>",
                "<< /Type /ExtGState /ca 0.5 >>",
                None,
            ),
            Get(5),
            Refuse(Malformed, "i64"),
        ),
        case(
            "objstm_badname_sibling",
            "/A#ZZ в соседнем члене /ObjStm",
            "3 при чтении",
            object_stream_file("<< /A#ZZ 1 >>", "<< /Type /ExtGState /ca 0.5 >>", None),
            Get(5),
            Refuse(Malformed, "#xx"),
        ),
        case(
            "objstm_word_sibling",
            "1e0 в соседнем члене /ObjStm",
            "3 при чтении",
            object_stream_file("<< /A 1e0 >>", "<< /Type /ExtGState /ca 0.5 >>", None),
            Get(5),
            Refuse(Malformed, "1e0"),
        ),
        case(
            "objstm_length_ref",
            "косвенный /Length у /ObjStm",
            "1",
            object_stream_file(
                "<< /Unread true >>",
                "<< /Type /ExtGState /ca 0.5 >>",
                Some("8 0 R"),
            ),
            Open,
            Clean,
        ),
        // Ссылки.
        case(
            "missing_ref",
            "ссылка на отсутствующий номер, тела нет",
            "1 / 4",
            replace_first(&plain(&[]), b"/Contents 4 0 R", b"/Contents 9 0 R"),
            Get(9),
            Absent,
        ),
        case(
            "ref_free",
            "ссылка на свободную запись, тела нет",
            "1 / 4",
            {
                let mut parts = chunks(&[]);
                parts.retain(|(number, _)| *number != 5);
                classic(
                    &parts,
                    &Layout {
                        rows: vec![(5, "0000000000 00001 f \n".into())],
                        ..Layout::default()
                    },
                )
            },
            Get(5),
            Absent,
        ),
        // Flate.
        case(
            "flate_ok",
            "Flate без дефекта",
            "1",
            plain(&[(4, flate_content(|packed| packed))]),
            Decode(4),
            Clean,
        ),
        case(
            "flate_badsum",
            "adler32 есть, но неверна",
            "3",
            plain(&[(
                4,
                flate_content(|mut packed| {
                    if let Some(last) = packed.last_mut() {
                        *last ^= 1;
                    }
                    packed
                }),
            )]),
            Decode(4),
            Refuse(Malformed, "adler32"),
        ),
        case(
            "flate_nosum",
            "adler32 нет совсем",
            "2",
            plain(&[(4, flate_content(|packed| cut(packed, 4)))]),
            Decode(4),
            Warn("pdf.flate_checksum"),
        ),
        case(
            "flate_partsum",
            "adler32 неполная, содержимое",
            "2",
            plain(&[(4, flate_content(|packed| cut(packed, 2)))]),
            Decode(4),
            Warn("pdf.flate_checksum"),
        ),
        case(
            "flate_partsum_image",
            "adler32 неполная, изображение",
            "3 (политика R7)",
            flate_image(|packed| cut(packed, 2)),
            Decode(6),
            Warn("pdf.flate_checksum"),
        ),
        case(
            "flate_partsum_a85_image",
            "adler32 неполная, изображение под [/ASCII85Decode /FlateDecode] (курсоры macOS)",
            "2",
            image_file(
                "/Filter [/ASCII85Decode /FlateDecode]",
                |pixels| super::ascii85(&cut(zlib(pixels), 2)),
                true,
            ),
            Decode(6),
            Warn("pdf.flate_checksum"),
        ),
        case(
            "flate_partsum_a85_unref",
            "то же, изображение не рисуется",
            "2",
            image_file(
                "/Filter [/ASCII85Decode /FlateDecode]",
                |pixels| super::ascii85(&cut(zlib(pixels), 2)),
                false,
            ),
            Decode(6),
            Warn("pdf.flate_checksum"),
        ),
        case(
            "flate_truncated",
            "оборван внутри данных, содержимое",
            "2",
            plain(&[(
                4,
                stream_chunk(4, "/Filter /FlateDecode", &super::zlib_unfinished(CONTENT)),
            )]),
            Decode(4),
            Warn("pdf.flate_truncated"),
        ),
        case(
            "flate_garbage",
            "мусор после конца внутри /Length",
            "2",
            plain(&[(
                4,
                flate_content(|packed| [packed, b"xyz".to_vec()].concat()),
            )]),
            Decode(4),
            Warn("pdf.flate_tail"),
        ),
        case(
            "flate_eol",
            "один EOL после конца внутри /Length",
            "1",
            plain(&[(
                4,
                flate_content(|packed| [packed, b"\r\n".to_vec()].concat()),
            )]),
            Decode(4),
            Clean,
        ),
        case(
            "zpad",
            "больше пробельных после конца внутри /Length",
            "2",
            plain(&[(
                4,
                flate_content(|packed| [packed, b"\r\n  \n".to_vec()].concat()),
            )]),
            Decode(4),
            Warn("pdf.flate_padding"),
        ),
        // Классы причин Ghostscript вне разбора: файл устроен верно.
        case(
            "form_cycle",
            "две формы ссылаются друг на друга (hayro/xobject_cycle_two_forms.pdf)",
            "вне структуры",
            {
                let form = |other: u32| {
                    stream_chunk(
                        other ^ 13,
                        &format!(
                            "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources << /XObject << /F {other} 0 R >> >>"
                        ),
                        b"/F Do",
                    )
                };
                let mut parts = chunks(&[
                    (
                        3,
                        obj(
                            3,
                            &page("4 0 R", "/Resources << /XObject << /F 6 0 R >> >>"),
                        ),
                    ),
                    (4, stream_chunk(4, "", b"/F Do")),
                ]);
                parts.push((6, form(11)));
                parts.push((11, form(6)));
                classic(&parts, &Layout::default())
            },
            Open,
            Clean,
        ),
        case(
            "xobject_no_subtype",
            "XObject без /Subtype рисуется (qpdf/sample-form.pdf: в аннотации)",
            "вне структуры",
            {
                let mut parts = chunks(&[
                    (
                        3,
                        obj(
                            3,
                            &page("4 0 R", "/Resources << /XObject << /X 6 0 R >> >>"),
                        ),
                    ),
                    (4, stream_chunk(4, "", b"/X Do")),
                ]);
                parts.push((
                    6,
                    stream_chunk(6, "/Type /XObject /BBox [0 0 10 10]", CONTENT),
                ));
                classic(&parts, &Layout::default())
            },
            Open,
            Clean,
        ),
        case(
            "lzw_bad_code_ref",
            "неверный код LZWDecode в содержимом страницы (qpdf/damaged-stream.pdf)",
            "3",
            plain(&[(4, stream_chunk(4, "/Filter /LZWDecode", &lzw_bad_code()))]),
            Decode(4),
            Refuse(Malformed, "invalid LZWDecode code"),
        ),
        case(
            "lzw_bad_code_unref",
            "неверный код LZWDecode в нерисуемом потоке",
            "3 при чтении",
            plain(&[(5, stream_chunk(5, "/Filter /LZWDecode", &lzw_bad_code()))]),
            Decode(5),
            Refuse(Malformed, "invalid LZWDecode code"),
        ),
        case(
            "external_stream",
            "внешний поток /F",
            "—",
            plain(&[(5, stream_chunk(5, "/F (data.bin)", b""))]),
            Decode(5),
            Refuse(Unsupported, "external stream"),
        ),
    ]
}
