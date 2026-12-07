//! Чтение одного шага: разыменование ссылок, предупреждения прочитанных объектов,
//! место ошибок и предупреждений.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_cos::{Error, ErrorKind, ObjId, Object, Parsed, Store, Warning};

use crate::Read;
use crate::value::{Step, Value};

/// Значение по ключу или индексу после разыменования.
pub(crate) enum Got {
    /// Ключа нет.
    Absent,
    /// Ссылка на отсутствующий или свободный объект (§7.3.10).
    Missing(ObjId),
    Found(Value),
}

/// Контекст одного шага. При открытии копит номера прочитанных объектов; ленивый шаг
/// пропускает предупреждения объектов, прочитанных при открытии.
pub(crate) struct Reader<'d> {
    file: &'d Store,
    skip: Option<&'d BTreeSet<ObjId>>,
    pub(crate) seen: BTreeSet<ObjId>,
    pub(crate) warnings: Vec<Warning>,
    /// Свои предупреждения шага: повтор ищется по множеству, а не перебором `warnings`
    /// — проверка не квадратична по их числу. Порядок задаёт `warnings`.
    own: BTreeSet<(&'static str, String, Option<ObjId>, Option<usize>)>,
    /// Сборка вида открытия: память и бюджет. У ленивых шагов — `None`.
    build: Option<Build>,
}

/// Состояние сборки вида открытия (бриф S1-32, Р2). Память держит `Arc` каждого
/// прочитанного в пределе бюджета объекта, кроме объектов страниц-листов, до конца
/// сборки: повтор номера — тот же `Arc` без `File::get`, при любом `cache_items`.
/// Бюджет — сумма `Parsed::items` каждого логического чтения, которое вернуло объект, из
/// памяти, кеша или с разбором; предел — `Limits::open_items`.
struct Build {
    memo: BTreeMap<ObjId, Arc<Parsed>>,
    used: usize,
    limit: usize,
    /// Первое переполнение: вызывающий мог проглотить ошибку (`tree::derefs`), сборка
    /// всё равно вернёт её. После него сборка больше ничего не читает: каждое чтение —
    /// это же переполнение (ревью диффа S1-32, С1).
    overflow: Option<Error>,
}

impl<'d> Reader<'d> {
    pub(crate) fn new(file: &'d Store, skip: Option<&'d BTreeSet<ObjId>>) -> Self {
        Self {
            file,
            skip,
            seen: BTreeSet::new(),
            warnings: Vec::new(),
            own: BTreeSet::new(),
            build: None,
        }
    }

    /// Контекст сборки вида открытия: память сборки и бюджет `limit` (бриф S1-32, Р2).
    pub(crate) fn building(file: &'d Store, limit: usize) -> Self {
        Self {
            build: Some(Build {
                memo: BTreeMap::new(),
                used: 0,
                limit,
                overflow: None,
            }),
            ..Self::new(file, None)
        }
    }

    /// Первое переполнение бюджета сборки, если было.
    pub(crate) fn take_overflow(&mut self) -> Option<Error> {
        self.build.as_mut().and_then(|build| build.overflow.take())
    }

    /// Слой изменений документа: чтение — как у `File`, с правками.
    pub(crate) fn file(&self) -> &'d Store {
        self.file
    }

    /// `Store::get`; предупреждения значения — один раз на объект за шаг. В сборке вида
    /// открытия — из её памяти и в счёт её бюджета.
    pub(crate) fn get(&mut self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        let parsed = self.load(id)?;
        if let Some(parsed) = &parsed {
            self.settle(id, parsed)?;
        }
        Ok(parsed)
    }

    /// Чтение без списания: память сборки, затем `Store::get`; предупреждения — как у
    /// `get`. Списывает потом `settle` — или никто, если это объект листа. После
    /// переполнения бюджета сборки — сразу оно, без чтения: проглоченная ошибка не даёт
    /// читать и держать дальше (ревью диффа S1-32, С1).
    fn load(&mut self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        if let Some(overflow) = self.build.as_ref().and_then(|build| build.overflow.clone()) {
            return Err(overflow);
        }
        let memo = self.build.as_ref().and_then(|build| build.memo.get(&id));
        let parsed = match memo {
            Some(parsed) => Some(parsed.clone()),
            None => self.file.get(id)?,
        };
        if let Some(parsed) = &parsed {
            let skipped = self.skip.is_some_and(|skip| skip.contains(&id));
            if !skipped && self.seen.insert(id) {
                self.warnings.extend(parsed.warnings.iter().cloned());
            }
        }
        Ok(parsed)
    }

    /// Списать логическое чтение из бюджета сборки и запомнить объект в её памяти, если
    /// сумма в пределе. Сумма сверх предела — `Limit`, объект не запоминается; первое
    /// переполнение запоминается. Вне сборки — ничего.
    pub(crate) fn settle(&mut self, id: ObjId, parsed: &Arc<Parsed>) -> Result<(), Error> {
        let Some(build) = &mut self.build else {
            return Ok(());
        };
        build.used = build.used.saturating_add(parsed.items);
        if build.used <= build.limit {
            build.memo.entry(id).or_insert_with(|| parsed.clone());
            return Ok(());
        }
        let error = limit(
            self.file,
            Some(id),
            format!(
                "document view read more than {} object items (Limits::open_items)",
                build.limit
            ),
        );
        if build.overflow.is_none() {
            build.overflow = Some(error.clone());
        }
        Err(error)
    }

    /// Косвенный объект как значение.
    pub(crate) fn value(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        Ok(self.get(id)?.map(|parsed| Value::whole(parsed, id)))
    }

    /// Ссылка разыменовывается, прямое значение берётся по пути без копии. `raw` —
    /// `None`, если значения нет; `Some(Some(id))` у ссылки. `settle` — списать объект
    /// по ссылке сразу.
    fn follow(
        &mut self,
        raw: Option<Option<ObjId>>,
        direct: impl FnOnce() -> Value,
        settle: bool,
    ) -> Result<Got, Error> {
        match raw {
            None => Ok(Got::Absent),
            Some(Some(id)) => {
                let parsed = if settle {
                    self.get(id)?
                } else {
                    self.load(id)?
                };
                Ok(match parsed {
                    Some(parsed) => Got::Found(Value::whole(parsed, id)),
                    None => Got::Missing(id),
                })
            }
            Some(None) => Ok(Got::Found(direct())),
        }
    }

    /// Значение ключа словаря (или словаря потока) `base`.
    pub(crate) fn key(&mut self, base: &Value, key: &[u8]) -> Result<Got, Error> {
        let raw = base
            .dict()
            .and_then(|dict| dict.get(key))
            .map(Object::as_ref_id);
        self.follow(raw, || base.child(Step::key(key)), true)
    }

    /// Элемент массива `base`.
    pub(crate) fn item(&mut self, base: &Value, index: usize) -> Result<Got, Error> {
        self.element(base, index, true)
    }

    /// Элемент массива `base`; объект по ссылке не списывается: вызывающий списывает его
    /// `settle`, когда узнает вид (элемент `/Kids`: узел — да, лист — нет; бриф S1-32,
    /// Р2).
    pub(crate) fn item_unsettled(&mut self, base: &Value, index: usize) -> Result<Got, Error> {
        self.element(base, index, false)
    }

    fn element(&mut self, base: &Value, index: usize, settle: bool) -> Result<Got, Error> {
        let raw = match base.object() {
            Some(Object::Array(items)) => items.get(index).map(Object::as_ref_id),
            _ => None,
        };
        self.follow(raw, || base.child(Step::Index(index)), settle)
    }

    /// Своё предупреждение; повтор того же — один раз за шаг.
    pub(crate) fn warn(&mut self, warning: Warning) {
        let key = (
            warning.code,
            warning.text.clone(),
            warning.object,
            warning.offset,
        );
        if self.own.insert(key) {
            self.warnings.push(warning);
        }
    }

    pub(crate) fn finish<T>(self, value: T) -> Read<T> {
        Read {
            value,
            warnings: self.warnings,
        }
    }
}

/// Отказ `Malformed` в объекте `object`.
pub(crate) fn malformed(file: &Store, object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Malformed,
        message: message.into(),
        object,
        offset: object.and_then(|id| file.offset_of(id)),
    }
}

/// Байты имён и строк, которые итог вызова копирует из файла в свои элементы: в сумме
/// не больше `Limits::file_bytes`, иначе `Limit`. Иначе ссылка многих элементов на одно
/// имя или строку длиной в файл умножает копию на число элементов.
pub(crate) struct Copies {
    used: usize,
    limit: usize,
}

impl Copies {
    pub(crate) fn new(limit: usize) -> Self {
        Self { used: 0, limit }
    }

    pub(crate) fn spend(
        &mut self,
        file: &Store,
        object: Option<ObjId>,
        bytes: usize,
        what: &str,
    ) -> Result<(), Error> {
        self.used = self.used.saturating_add(bytes);
        if self.used > self.limit {
            return Err(limit(
                file,
                object,
                format!("too many bytes in copies of names and strings {what}"),
            ));
        }
        Ok(())
    }
}

/// Отказ `Limit` в объекте `object`.
pub(crate) fn limit(file: &Store, object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Limit,
        ..malformed(file, object, message)
    }
}

/// Предупреждение в объекте `object`.
pub(crate) fn warning(
    file: &Store,
    code: &'static str,
    object: Option<ObjId>,
    text: impl Into<String>,
) -> Warning {
    Warning {
        code,
        text: text.into(),
        object,
        offset: object.and_then(|id| file.offset_of(id)),
    }
}

/// Тип значения для текстов: без содержимого файла.
pub(crate) fn kind_of(object: Option<&Object>) -> &'static str {
    match object {
        None => "stream",
        Some(Object::Null) => "null",
        Some(Object::Bool(_)) => "boolean",
        Some(Object::Int(_)) => "integer",
        Some(Object::Real(_)) => "real",
        Some(Object::Str(_)) => "string",
        Some(Object::Name(_)) => "name",
        Some(Object::Array(_)) => "array",
        Some(Object::Dict(_)) => "dictionary",
        Some(Object::Ref(_)) => "reference",
    }
}

/// Номер объекта для текстов.
pub(crate) fn number(id: ObjId) -> String {
    format!("{} {}", id.num, id.r#gen)
}
