//! Чтение значений, которые `info` читает сам (бриф S1-9, Р11): ссылка на отсутствующий
//! объект, не тот тип или ошибка `get` дают пропуск и запись в заметки — `info.value` или
//! код ядра ошибки `get`.
use ifpdf_model::{Document, Object, Value};

/// Код значения не того типа там, где `info` читает словарь сам.
pub const VALUE: &str = "info.value";

/// Цепочка ссылок длиннее — значение не найдено.
const CHAIN: usize = 8;

/// Заметка без страницы: код и текст.
pub type Raw = (&'static str, String);

/// Читатель значений документа: ошибки — в `notes`.
pub struct Reader<'d> {
    pub doc: &'d Document,
    pub notes: Vec<Raw>,
}

impl<'d> Reader<'d> {
    pub fn new(doc: &'d Document) -> Reader<'d> {
        Reader {
            doc,
            notes: Vec::new(),
        }
    }

    pub fn note(&mut self, code: &'static str, text: String) {
        self.notes.push((code, text));
    }

    /// Значение с разыменованной цепочкой ссылок; отсутствующий объект — `None` и
    /// `info.value`, ошибка чтения — `None` и код ядра.
    pub fn deref(&mut self, value: Value, what: &str) -> Option<Value> {
        let mut current = value;
        for _ in 0..CHAIN {
            let Some(Object::Ref(id)) = current.object() else {
                return Some(current);
            };
            let id = *id;
            match self.doc.value(id) {
                Ok(Some(found)) => current = found,
                Ok(None) => {
                    self.note(
                        VALUE,
                        format!(
                            "{what}: reference to a missing object {} {}",
                            id.num, id.r#gen
                        ),
                    );
                    return None;
                }
                Err(error) => {
                    self.note(error.code(), format!("{what}: {error}"));
                    return None;
                }
            }
        }
        self.note(
            VALUE,
            format!("{what}: reference chain is longer than {CHAIN}"),
        );
        None
    }

    /// Значение ключа словаря `holder` с разыменованием; нет ключа — `None` без заметки.
    pub fn get(&mut self, holder: &Value, key: &[u8], what: &str) -> Option<Value> {
        let found = holder.key(key)?;
        self.deref(found, what)
    }

    /// Целое ключа; другой тип — `None` и `info.value`.
    pub fn integer(&mut self, holder: &Value, key: &[u8], what: &str) -> Option<i64> {
        let found = self.get(holder, key, what)?;
        match found.object() {
            Some(Object::Int(value)) => Some(*value),
            Some(Object::Null) => None,
            _ => {
                self.note(VALUE, format!("{what}: not an integer"));
                None
            }
        }
    }

    /// Имя ключа; другой тип — `None` и `info.value`.
    pub fn name(&mut self, holder: &Value, key: &[u8], what: &str) -> Option<Vec<u8>> {
        let found = self.get(holder, key, what)?;
        match found.object() {
            Some(Object::Name(name)) => Some(name.as_bytes().to_vec()),
            Some(Object::Null) => None,
            _ => {
                self.note(VALUE, format!("{what}: not a name"));
                None
            }
        }
    }

    /// Строка ключа (байты); другой тип — `None` и `info.value`.
    pub fn string(&mut self, holder: &Value, key: &[u8], what: &str) -> Option<Vec<u8>> {
        let found = self.get(holder, key, what)?;
        match found.object() {
            Some(Object::Str(bytes)) => Some(bytes.clone()),
            Some(Object::Null) => None,
            _ => {
                self.note(VALUE, format!("{what}: not a string"));
                None
            }
        }
    }
}

/// Значение словаря, который `info` держит как `Dict` (каталог, трейлер, `/Info`):
/// прямое или найденное по ссылке.
pub enum Found<'a> {
    Direct(&'a Object),
    Value(Value),
}

impl Found<'_> {
    pub fn object(&self) -> Option<&Object> {
        match self {
            Found::Direct(object) => Some(object),
            Found::Value(value) => value.object(),
        }
    }
}

impl<'d> Reader<'d> {
    /// Прямое значение или найденное по ссылке.
    pub fn found<'a>(&mut self, object: &'a Object, what: &str) -> Option<Found<'a>> {
        match object {
            Object::Ref(id) => match self.doc.value(*id) {
                Ok(Some(value)) => self.deref(value, what).map(Found::Value),
                Ok(None) => {
                    self.note(
                        VALUE,
                        format!(
                            "{what}: reference to a missing object {} {}",
                            id.num, id.r#gen
                        ),
                    );
                    None
                }
                Err(error) => {
                    self.note(error.code(), format!("{what}: {error}"));
                    None
                }
            },
            other => Some(Found::Direct(other)),
        }
    }
}

/// Номер объекта строкой `"N G"`.
pub fn object(id: ifpdf_model::ObjId) -> String {
    format!("{} {}", id.num, id.r#gen)
}
