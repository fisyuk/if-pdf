//! Чтение объектов прогоном: только через `Document::get`, `value` и API модели, с
//! памятью прогона по `ObjId` (бриф S1-12, п. 9).
use ifpdf_model::{Error, ObjId, Object, Value};

/// Разыменование через память прогона.
pub(crate) trait Reads {
    /// Косвенный объект как значение; `None` — объект отсутствует (§7.3.10).
    fn fetch(&mut self, id: ObjId) -> Result<Option<Value>, Error>;
}

/// Значение после разыменования ссылки; ссылка на отсутствующий — `None`.
pub(crate) fn resolve(reads: &mut dyn Reads, value: Value) -> Result<Option<Value>, Error> {
    match value.object() {
        Some(Object::Ref(id)) => reads.fetch(*id),
        _ => Ok(Some(value)),
    }
}

/// Число: целое или вещественное.
pub(crate) fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// Число по чтению Ghostscript (`docs/research/21_gs_fill_rules.md` §1.1; бриф S1-14,
/// Р15): вещественное — значение `float32` разбора gs, целое — точно. Второе — предел
/// чтения gs (у вещественного |целая часть| ≥ 2³¹, у целого |n| > 2³² − 1): тогда
/// значение точное, по стандарту.
pub(crate) fn gs_number(object: &Object) -> Option<(f64, bool)> {
    match object {
        Object::Int(value) => Some((*value as f64, value.unsigned_abs() > u64::from(u32::MAX))),
        Object::Real(real) => {
            let (value, beyond) = real.gs();
            Some((
                if beyond {
                    real.value()
                } else {
                    f64::from(value)
                },
                beyond,
            ))
        }
        _ => None,
    }
}

/// Элементов значения: само значение и всё вложенное — вес операнда на стеке и копии
/// значения в памяти прогона.
pub(crate) fn items(object: &Object) -> usize {
    measure(object).0
}

/// Элементы значения и оценка его памяти в байтах: узлы `Object`, буферы массивов и
/// словарей, байты имён и строк (без общих частей — потока данных файла).
pub(crate) fn measure(object: &Object) -> (usize, usize) {
    const NODE: usize = std::mem::size_of::<Object>();
    const PAIR: usize = std::mem::size_of::<(ifpdf_model::Name, Object)>() + 4;
    /// Ребёнок узла: массив и словарь — в стек обхода, скаляр — сразу.
    fn child<'a>(
        child: &'a Object,
        stack: &mut Vec<&'a Object>,
        count: &mut usize,
        bytes: &mut usize,
    ) {
        match child {
            Object::Array(_) | Object::Dict(_) => stack.push(child),
            _ => {
                *count += 1;
                *bytes += heap(child);
            }
        }
    }
    // Скаляр — без стека обхода (бриф S1-37, Р8: без выделения на каждый операнд).
    if !matches!(object, Object::Array(_) | Object::Dict(_)) {
        return (1, NODE + heap(object));
    }
    let mut count = 0usize;
    let mut bytes = NODE;
    let mut stack = vec![object];
    while let Some(next) = stack.pop() {
        count += 1;
        bytes += heap(next);
        match next {
            Object::Array(items) => {
                bytes += NODE * items.len();
                for item in items {
                    child(item, &mut stack, &mut count, &mut bytes);
                }
            }
            Object::Dict(dict) => {
                for (name, _) in dict.iter() {
                    bytes += PAIR + round(16 + name.as_bytes().len());
                }
                for (_, value) in dict.iter() {
                    child(value, &mut stack, &mut count, &mut bytes);
                }
            }
            _ => {}
        }
    }
    (count, bytes)
}

/// Мера поддерева прямого словаря `dict` (бриф S1-31, Р4): элементы и оценка памяти в
/// байтах. Так прогон считает прямое значение страницы в чужом держателе — словарь
/// прямой страницы в `/Kids` или унаследованный прямой `/Resources` (Р1 (б)).
///
/// Элементы — по правилу `Parsed::items` парсера: пары словарей и элементы массивов на
/// всех уровнях, ссылки не разворачиваются, не меньше 1. Это узлы [`measure`] без
/// самого словаря. Без повторов ключей мера равна `Parsed::items` того же словаря как
/// косвенного объекта. При повторе ключа она меньше на всю отброшенную пару вместе с
/// элементами её значения: парсер разбирает и считает отброшенное, а в словаре остаётся
/// только первое значение (у `<</A 5 /A [1 2 3]>>` — на 4).
///
/// Память — как у [`measure`] того же словаря как значения.
pub(crate) fn subtree(dict: &ifpdf_model::Dict) -> (usize, usize) {
    const NODE: usize = std::mem::size_of::<Object>();
    const PAIR: usize = std::mem::size_of::<(ifpdf_model::Name, Object)>() + 4;
    let mut items = 0usize;
    let mut bytes = NODE;
    for (name, value) in dict.iter() {
        // Узлы значения: сама пара и всё вложенное в её значение.
        let (nodes, size) = measure(value);
        items = items.saturating_add(nodes);
        bytes = bytes.saturating_add(PAIR + round(16 + name.as_bytes().len()) + size - NODE);
    }
    (items.max(1), bytes)
}

/// Оценка временной памяти разбора значения не больше чем из `items` элементов:
/// узел или пара словаря на элемент с запасом на удвоение буфера при росте. Нужна,
/// когда разбор отказал и готового значения для [`measure`] нет.
pub(crate) fn bound(items: usize) -> usize {
    const NODE: usize = std::mem::size_of::<Object>();
    const PAIR: usize = std::mem::size_of::<(ifpdf_model::Name, Object)>() + 4;
    items.saturating_mul(2 * NODE.max(PAIR))
}

/// Байты в куче у скалярного значения: имя — `Arc<[u8]>`, строка — буфер.
fn heap(object: &Object) -> usize {
    match object {
        Object::Name(name) => round(16 + name.as_bytes().len()),
        Object::Str(bytes) => round(bytes.len()),
        _ => 0,
    }
}

/// Размер блока кучи: кратно 16.
fn round(bytes: usize) -> usize {
    bytes.div_ceil(16) * 16
}

/// Оценка памяти разобранного объекта в байтах (как [`measure`]); данные потока —
/// срез файла, их нет.
pub(crate) fn parsed_bytes(parsed: &ifpdf_model::Parsed) -> usize {
    let body = match &parsed.body {
        ifpdf_model::Body::Object(object) => measure(object).1,
        ifpdf_model::Body::Stream(stream) => stream
            .dict
            .iter()
            .map(|(name, value)| {
                std::mem::size_of::<ifpdf_model::Name>()
                    + 4
                    + round(16 + name.as_bytes().len())
                    + measure(value).1
            })
            .sum(),
    };
    std::mem::size_of::<ifpdf_model::Parsed>() + body
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_model::{Bytes, Document, Limits};

    /// Файл: каталог 1, узел 2, страница 3, содержимое 4; тело `body` — объект 5 и
    /// прямое значение `/V` объекта 6.
    fn file(body: &str) -> Vec<u8> {
        let objects = [
            "<</Type /Catalog /Pages 2 0 R>>".to_string(),
            "<</Type /Pages /Kids [3 0 R] /Count 1>>".to_string(),
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R>>".to_string(),
            "<</Length 0>>stream\n\nendstream".to_string(),
            body.to_string(),
            format!("<</V {}>>", body.split("stream").next().unwrap_or(body)),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
        }
        let xref = out.len();
        let size = objects.len() + 1;
        out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f\r\n").as_bytes());
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        out
    }

    /// `Parsed::items` тела как косвенного объекта 5 и мера того же тела прямым
    /// значением в объекте 6; ещё — память меры против [`measure`] словаря.
    fn both(body: &str) -> (usize, usize) {
        let doc = Document::open(Bytes::from(file(body)), &Limits::default()).expect("файл");
        let parsed = doc
            .get(ObjId::new(5, 0))
            .expect("разбор")
            .expect("объект 5");
        let holder = doc
            .value(ObjId::new(6, 0))
            .expect("разбор")
            .expect("объект 6");
        let direct = holder.key(b"V").expect("/V");
        let dict = direct.dict().expect("словарь");
        let (items, bytes) = subtree(dict);
        assert_eq!(
            bytes,
            measure(&Object::Dict(dict.clone())).1,
            "память меры — как у measure: {body}"
        );
        (parsed.items, items)
    }

    /// A2 брифа S1-31: мера прямого значения равна `Parsed::items` того же тела.
    #[test]
    fn subtree_matches_parsed_items() {
        for body in [
            "<<>>",
            "<</A 5>>",
            "<</A []>>",
            "<</A [1 [2 <</B 3 /C [4 5]>>]] /D <</E <<>>>> /F (s) /G /N>>",
            "<</A 7 0 R /B [7 0 R 8 0 R] /C <</D 7 0 R>>>>",
            "<</Length 3 /X [1 2] /Y <</Z 1>>>>stream\nabc\nendstream",
        ] {
            let (parsed, direct) = both(body);
            assert_eq!(direct, parsed, "{body}");
        }
    }

    /// Повтор ключа: парсер считает и отброшенную пару со значением, мера — нет.
    #[test]
    fn subtree_skips_dropped_duplicate() {
        let (parsed, direct) = both("<</A 5 /A [1 2 3]>>");
        assert_eq!(direct + 4, parsed);
        assert_eq!(direct, 1);
    }
}
