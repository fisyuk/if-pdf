//! Помощники тестов: кодировщики фильтров, конструкторы PDF и набор синтетики.
//! Код фичи проходит те же `deny`, что и крейт: без `unwrap` и индексации.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use flate2::{Compression, write::ZlibEncoder};

pub mod broken;
pub mod compare;
mod synthetic;

pub use synthetic::{Case, Outcome, Step, synthetic};

/// Псевдослучайные байты из алфавита в `alphabet` символов начиная с `a`.
pub fn noise(length: usize, alphabet: u8, seed: u32) -> Vec<u8> {
    let mut state = seed;
    (0..length)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            b'a'.wrapping_add((state >> 16) as u8 % alphabet.max(1))
        })
        .collect()
}

/// Запись кодов переменной ширины от старшего бита к младшему.
#[derive(Default)]
pub struct BitWriter {
    bytes: Vec<u8>,
    value: u32,
    count: u32,
}

impl BitWriter {
    pub fn write(&mut self, code: usize, width: u32) {
        self.value = self.value << width | code as u32;
        self.count += width;
        while self.count >= 8 {
            self.count -= 8;
            self.bytes.push((self.value >> self.count) as u8);
            self.value &= (1 << self.count) - 1;
        }
    }

    /// Байты; неполный последний байт добивается младшими битами `padding`.
    pub fn finish(mut self, padding: u8) -> Vec<u8> {
        if self.count > 0 {
            let filler = u32::from(padding) & ((1 << (8 - self.count)) - 1);
            self.bytes
                .push((self.value << (8 - self.count) | filler) as u8);
        }
        self.bytes
    }
}

/// Итог [`lzw_encode`]: байты и что встретилось при кодировании.
#[derive(Default)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub widths: BTreeSet<u32>,
    pub full_clears: usize,
    pub late_codes: usize,
}

/// Кодировщик LZW по §7.4.4.2 со стороны кодировщика: при `/EarlyChange 1` первый
/// 10-битный код идёт после записи 511, при 0 — после записи 512; Clear — когда таблица
/// полна, а при `late > 0` — после стольких кодов без новых записей.
pub fn lzw_encode(data: &[u8], early_change: bool, late: usize) -> Encoded {
    let width = |size: usize| match size - usize::from(!early_change) {
        2048.. => 12,
        1024.. => 11,
        512.. => 10,
        _ => 9,
    };
    let mut bits = BitWriter::default();
    let mut encoded = Encoded::default();
    let mut emit = |bits: &mut BitWriter, code: usize, size: usize| {
        encoded.widths.insert(width(size));
        bits.write(code, width(size));
    };
    let mut table = BTreeMap::new();
    let mut size = 258;
    let mut since_clear = 0;
    let mut extra = 0;
    let mut full_clears = 0;
    emit(&mut bits, 256, size);
    let mut current = None;
    for &byte in data {
        let Some(code) = current else {
            current = Some(usize::from(byte));
            continue;
        };
        if let Some(&next) = table.get(&(code, byte)) {
            current = Some(next);
            continue;
        }
        emit(&mut bits, code, size);
        since_clear += 1;
        if size < 4096 {
            table.insert((code, byte), size);
            size += 1;
        } else {
            extra += 1;
        }
        if size == 4096 && extra >= late {
            emit(&mut bits, 256, size);
            full_clears += 1;
            table.clear();
            size = 258;
            since_clear = 0;
            extra = 0;
        }
        current = Some(usize::from(byte));
    }
    if let Some(code) = current {
        emit(&mut bits, code, size);
        // Читатель добавит запись и на последний код: EOD идёт уже с её учётом.
        if since_clear > 0 && size < 4096 {
            size += 1;
        }
    }
    emit(&mut bits, 257, size);
    encoded.bytes = bits.finish(0);
    encoded.full_clears = full_clears;
    encoded.late_codes = late * full_clears;
    encoded
}

/// Поток zlib (RFC 1950) быстрого уровня.
pub fn zlib(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    if encoder.write_all(data).is_err() {
        return Vec::new();
    }
    encoder.finish().unwrap_or_default()
}

/// Поток zlib без конца: все данные со сбросом SYNC, но без последнего блока и суммы.
pub fn zlib_unfinished(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    if encoder.write_all(data).is_err() || encoder.flush().is_err() {
        return Vec::new();
    }
    encoder.get_ref().clone()
}

/// ASCIIHexDecode без EOD: цифры разного регистра и переводы строк.
pub fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (index, byte) in data.iter().enumerate() {
        let digits = if index % 2 == 0 {
            format!("{byte:02x}")
        } else {
            format!("{byte:02X}")
        };
        out.extend_from_slice(digits.as_bytes());
        if index % 16 == 15 {
            out.extend_from_slice(b"\r\n");
        }
    }
    out
}

/// ASCII85Decode с `z`, переводами строк и EOD `~>`.
pub fn ascii85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (index, chunk) in data.chunks(4).enumerate() {
        if chunk == [0; 4] {
            out.push(b'z');
            continue;
        }
        let mut group = [0; 4];
        for (slot, byte) in group.iter_mut().zip(chunk) {
            *slot = *byte;
        }
        let mut value = u32::from_be_bytes(group);
        let mut digits = [0; 5];
        for digit in digits.iter_mut().rev() {
            *digit = (value % 85) as u8 + b'!';
            value /= 85;
        }
        out.extend(digits.iter().take(chunk.len() + 1));
        if index % 13 == 12 {
            out.push(b'\n');
        }
    }
    out.extend_from_slice(b"~>");
    out
}

/// RunLengthDecode: повторы от двух байтов — серией, остальное — буквально; EOD 128.
pub fn run_length(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = data;
    while let Some(&byte) = rest.first() {
        let run = rest
            .iter()
            .take(128)
            .take_while(|other| **other == byte)
            .count();
        if run >= 2 {
            out.extend_from_slice(&[(257 - run) as u8, byte]);
            rest = rest.get(run..).unwrap_or_default();
            continue;
        }
        // Буквальная серия кончается перед парой одинаковых байтов.
        let mut length = 1;
        while length < 128
            && rest
                .get(length)
                .is_some_and(|current| rest.get(length + 1) != Some(current))
        {
            length += 1;
        }
        out.push((length - 1) as u8);
        out.extend(rest.iter().take(length));
        rest = rest.get(length..).unwrap_or_default();
    }
    out.push(128);
    out
}

/// Каталог одной страницы.
pub const CATALOG: &[u8] = b"<< /Type /Catalog /Pages 2 0 R >>";
/// Дерево из одной страницы 3 0 R.
pub const PAGES: &[u8] = b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>";
pub const RED: &str = "1 0 0 rg";
pub const BLUE: &str = "0 0 1 rg";
pub const GREEN: &str = "0 1 0 rg";
pub const STATE: &[u8] = b"<< /Type /ExtGState /ca 0.5 >>";

/// Одноревизионный PDF с классической таблицей; каталог — объект 1, объекты по порядку.
/// Записи xref — по 20 байт (SP LF).
pub fn document(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes(),
    );
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

/// Одноревизионный PDF с потоком xref (`/W [1 4 2]`) и заголовком `%PDF-{version}`;
/// каталог — объект 1, поток xref — следующий за `objects`.
pub fn stream_document(version: &str, objects: &[Vec<u8>]) -> Vec<u8> {
    let mut pdf = format!("%PDF-{version}\n").into_bytes();
    let mut rows = vec![(0u8, 0u32, u16::MAX)];
    for (index, body) in objects.iter().enumerate() {
        rows.push((1, pdf.len() as u32, 0));
        pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    rows.push((1, xref as u32, 0));
    let mut data = Vec::new();
    for (kind, field, generation) in rows {
        data.push(kind);
        data.extend(field.to_be_bytes());
        data.extend(generation.to_be_bytes());
    }
    let size = objects.len() + 2;
    pdf.extend_from_slice(
        format!(
            "{} 0 obj\n<< /Type /XRef /Size {size} /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            size - 1,
            data.len()
        )
        .as_bytes(),
    );
    pdf.extend(data);
    pdf.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    pdf
}

/// Запись секции для [`Builder`].
#[derive(Clone, Copy, Debug)]
pub enum Row {
    Free(u16),
    At(usize, u16),
    Packed(u32, u16),
}

/// Сборка PDF по частям: тела, таблицы, потоки xref и хвосты в порядке вызовов.
pub struct Builder(pub Vec<u8>);

impl Builder {
    /// Заголовок `%PDF-{version}` и строка двоичного комментария.
    pub fn new(version: &str) -> Self {
        let mut pdf = format!("%PDF-{version}\n").into_bytes();
        pdf.extend_from_slice(b"%\xE2\xE3\xCF\xD3\n");
        Self(pdf)
    }

    pub fn obj(&mut self, number: u32, generation: u16, body: &[u8]) -> usize {
        let at = self.0.len();
        self.0
            .extend_from_slice(format!("{number} {generation} obj\n").as_bytes());
        self.0.extend_from_slice(body);
        self.0.extend_from_slice(b"\nendobj\n");
        at
    }

    /// Объекты 1–4 одной страницы; 4 — содержимое с цветом `color`.
    pub fn base(&mut self, color: &str) -> Vec<(u32, Row)> {
        let offsets = [
            self.obj(1, 0, CATALOG),
            self.obj(2, 0, PAGES),
            self.obj(3, 0, &page("4 0 R", "")),
            self.obj(4, 0, &paint(color)),
        ];
        let mut rows = vec![(0, Row::Free(65535))];
        rows.extend((1..).zip(offsets.map(|offset| Row::At(offset, 0))));
        rows
    }

    /// Классическая таблица с трейлером `<< {trailer} >>`; записи по 20 байт.
    pub fn table(&mut self, rows: &[(u32, Row)], trailer: &str) -> usize {
        let at = self.0.len();
        self.0.extend_from_slice(b"xref\n");
        if rows.is_empty() {
            self.0.extend_from_slice(b"0 0\n");
        }
        for run in runs(rows) {
            let first = run.first().map_or(0, |(number, _)| *number);
            self.0
                .extend_from_slice(format!("{first} {}\n", run.len()).as_bytes());
            for (_, row) in run {
                let line = match *row {
                    Row::Free(generation) => format!("0000000000 {generation:05} f \n"),
                    Row::At(offset, generation) => format!("{offset:010} {generation:05} n \n"),
                    Row::Packed(..) => String::from("сжатый объект в классической таблице\n"),
                };
                self.0.extend_from_slice(line.as_bytes());
            }
        }
        self.0
            .extend_from_slice(format!("trailer\n<< {trailer} >>\n").as_bytes());
        at
    }

    /// Поток xref номера `number` (`/W [1 4 2]`); если `rows` не называют этот номер,
    /// поток индексирует себя.
    pub fn stream(&mut self, number: u32, rows: &[(u32, Row)], dict: &str, endobj: bool) -> usize {
        let at = self.0.len();
        let mut rows = rows.to_vec();
        if !rows.iter().any(|(row, _)| *row == number) {
            rows.push((number, Row::At(at, 0)));
        }
        rows.sort_by_key(|(number, _)| *number);
        let mut index = String::new();
        let mut data = Vec::new();
        for run in runs(&rows) {
            let first = run.first().map_or(0, |(number, _)| *number);
            index.push_str(&format!("{first} {} ", run.len()));
            for (_, row) in run {
                let (kind, field, generation) = match *row {
                    Row::Free(generation) => (0u8, 0u32, generation),
                    Row::At(offset, generation) => (1, offset as u32, generation),
                    Row::Packed(stream, slot) => (2, stream, slot),
                };
                data.push(kind);
                data.extend(field.to_be_bytes());
                data.extend(generation.to_be_bytes());
            }
        }
        self.0.extend_from_slice(
            format!(
                "{number} 0 obj\n<< /Type /XRef /W [1 4 2] /Index [{index}] /Length {} {dict} >>\nstream\n",
                data.len()
            )
            .as_bytes(),
        );
        self.0.extend(data);
        self.0.extend_from_slice(b"\nendstream\n");
        if endobj {
            self.0.extend_from_slice(b"endobj\n");
        }
        at
    }

    pub fn startxref(&mut self, at: usize) {
        self.0
            .extend_from_slice(format!("startxref\n{at}\n%%EOF\n").as_bytes());
    }

    /// Заменить первую заглушку `9999999999` смещением той же ширины.
    pub fn patch(&mut self, value: usize) {
        if let Some(at) = position(&self.0, b"9999999999")
            && let Some(slot) = self.0.get_mut(at..at + 10)
        {
            slot.copy_from_slice(format!("{value:010}").as_bytes());
        }
    }
}

/// Записи, разбитые на подсекции с подряд идущими номерами.
pub fn runs(rows: &[(u32, Row)]) -> Vec<&[(u32, Row)]> {
    let mut runs = Vec::new();
    let mut rest = rows;
    while !rest.is_empty() {
        let length = rest
            .windows(2)
            .position(|pair| match pair {
                [(previous, _), (next, _)] => *next != previous + 1,
                _ => false,
            })
            .map_or(rest.len(), |index| index + 1);
        let (run, tail) = rest.split_at(length);
        runs.push(run);
        rest = tail;
    }
    runs
}

pub fn position(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len().max(1))
        .position(|window| window == needle)
}

/// Словарь потока с `/Length` и данные с EOL перед `endstream`.
pub fn stream_object(data: &[u8], entries: &str) -> Vec<u8> {
    let mut bytes = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    bytes.extend_from_slice(data);
    bytes.extend_from_slice(b"\nendstream");
    bytes
}

/// Содержимое страницы: квадрат цвета `color`.
pub fn paint(color: &str) -> Vec<u8> {
    stream_object(format!("{color} 0 0 40 40 re f").as_bytes(), "")
}

pub fn page(contents: &str, resources: &str) -> Vec<u8> {
    format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] {resources} /Contents {contents} >>"
    )
    .into_bytes()
}

/// Поток объектов без сжатия: оглавление и члены, каждый с LF.
pub fn object_stream(members: &[(u32, &[u8])]) -> Vec<u8> {
    let mut directory = String::new();
    let mut body = Vec::new();
    for (number, member) in members {
        directory.push_str(&format!("{number} {} ", body.len()));
        body.extend_from_slice(member);
        body.push(b'\n');
    }
    let entries = format!(
        "/Type /ObjStm /N {} /First {}",
        members.len(),
        directory.len()
    );
    stream_object(&[directory.as_bytes(), &body].concat(), &entries)
}

/// Одноревизионный PDF из живых тел `objects`; каталог — объект 1.
pub fn flat(version: &str, objects: &[(u32, u16, &[u8])]) -> Vec<u8> {
    let mut builder = Builder::new(version);
    let mut rows = vec![(0, Row::Free(65535))];
    let mut sorted = objects.to_vec();
    sorted.sort_by_key(|(number, _, _)| *number);
    for (number, generation, body) in sorted {
        let at = builder.obj(number, generation, body);
        rows.push((number, Row::At(at, generation)));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = builder.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    builder.startxref(xref);
    builder.0
}
