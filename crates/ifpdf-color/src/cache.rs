//! Кеш перевода цвета страницы (бриф Р7, Р14): подготовленные пространства, функции,
//! профили и связи файла. Память — оценкой; сверх `Limits::cache` — вытеснение LRU по
//! порядку обращений (детерминировано: счётчик обращений, без времени); запись больше
//! предела — `Limit`.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_model::ObjId;

use crate::Error;

/// Ключ записи.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Key {
    /// Пространство: адрес `Arc<ColorSpace>`; запись держит сам `Arc`, адрес не
    /// переиспользуется, пока запись жива.
    Space(usize),
    /// Пространство без своего объекта — DeviceGray (0), DeviceRGB (1), DeviceCMYK (2):
    /// по виду, а не по адресу (`g`, `rg`, `k` дают новый `Arc` на каждый оператор;
    /// ревью диффа шага 4, п. 1).
    Device(u8),
    Function(ObjId),
    Profile(ObjId),
    /// Связь файла: байты профиля, намерение, модель входа.
    Link(Arc<[u8]>, u8, u8),
    /// Запись при цели не «пластины» (бриф S1-20, Р9): ключ цели и ключ записи.
    Targeted(Arc<[u8]>, Box<Key>),
    /// Связь цели группы: байты источника, байты приёмника, намерение, модель входа.
    TargetLink(Arc<[u8]>, Arc<[u8]>, u8, u8),
}

struct Entry<V> {
    value: V,
    memory: usize,
    tick: u64,
}

pub(crate) struct Cache<V> {
    entries: BTreeMap<Key, Entry<V>>,
    order: BTreeMap<u64, Key>,
    tick: u64,
    total: usize,
    limit: usize,
    peak: usize,
}

impl<V> Cache<V> {
    pub(crate) fn new(limit: usize) -> Cache<V> {
        Cache {
            entries: BTreeMap::new(),
            order: BTreeMap::new(),
            tick: 0,
            total: 0,
            limit,
            peak: 0,
        }
    }

    /// Взять запись (обращение); вызывающий кладёт её обратно [`Cache::put`].
    pub(crate) fn take(&mut self, key: &Key) -> Option<V> {
        let entry = self.entries.remove(key)?;
        self.order.remove(&entry.tick);
        self.total -= entry.memory;
        Some(entry.value)
    }

    /// Посмотреть запись с обращением.
    pub(crate) fn get(&mut self, key: &Key) -> Option<&V> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.get_mut(key)?;
        self.order.remove(&entry.tick);
        entry.tick = tick;
        self.order.insert(tick, key.clone());
        Some(&entry.value)
    }

    /// Положить запись: запись больше предела — `Limit`; иначе вытесняются самые давние,
    /// пока сумма не войдёт в предел.
    pub(crate) fn put(&mut self, key: Key, value: V, memory: usize) -> Result<(), Error> {
        if memory > self.limit {
            return Err(Error::Limit {
                what: "cache",
                need: memory as u64,
                limit: self.limit as u64,
            });
        }
        if let Some(old) = self.take(&key) {
            drop(old);
        }
        while self.total + memory > self.limit {
            let Some((&tick, _)) = self.order.iter().next() else {
                break;
            };
            if let Some(key) = self.order.remove(&tick)
                && let Some(entry) = self.entries.remove(&key)
            {
                self.total -= entry.memory;
            }
        }
        self.tick += 1;
        self.order.insert(self.tick, key.clone());
        self.entries.insert(
            key,
            Entry {
                value,
                memory,
                tick: self.tick,
            },
        );
        self.total += memory;
        self.peak = self.peak.max(self.total);
        Ok(())
    }

    /// Наибольшая сумма памяти за страницу.
    pub(crate) fn peak(&self) -> usize {
        self.peak
    }

    /// Сумма памяти записей сейчас.
    pub(crate) fn total(&self) -> usize {
        self.total
    }
}
