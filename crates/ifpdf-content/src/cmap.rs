//! CMap Type0 (бриф S1-41, Р1, Р2, Р13): предопределённые CMap из блоба Adobe
//! `cmap-resources` (выпуск 20171205 — с ним таблицы gs 10.08.0 совпали целиком,
//! `measurements.md`, «Шаг 2.1») и CMap-потоки — один разборщик.
//!
//! Деление строки на коды — по ISO 32000-1 §9.7.6.2 (совпадение с кодовым пространством —
//! побайтно) и §9.7.6.3 (неверный код: а — длина самого короткого пространства, б — самое
//! длинное частичное совпадение, при равенстве — самое короткое пространство; код без
//! отображения — notdef-запись, иначе CID 0). Где стандарт молчит — как gs (замер 2.1):
//! поздняя запись побеждает раннюю; диапазон `lo…hi` — прямоугольник (каждый байт в своих
//! пределах, CID — номер в прямоугольнике, последний байт быстрее); `/WMode` — из тела
//! CMap, от `usecmap` не наследуется. Коды длиннее 4 байт (нарушение §9.7.6.2) gs читает —
//! до 8 байт читаем так же, с заметкой; длиннее — запись отбрасывается.
//!
//! Индекс записей — отсортированные куски без перекрытий, поиск двоичный (Р13); диапазон
//! хранится диапазоном. Основа `usecmap` — общий `Arc`.
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};

/// Наибольшая длина кода, байт (gs читает и длиннее; стандарт — до 4).
pub(crate) const MAX_CODE: usize = 8;
/// Предел числа кодовых пространств (у 141 CMap Adobe — не больше 5 с основой).
pub(crate) const MAX_SPACES: usize = 64;
/// Предел прямоугольников, у которых меняется не только последний байт и которых не
/// разложить на строки (у Adobe — 0): у CID-записей и у notdef-записей — свой, на всю
/// цепочку основ (ревью диффа посадки 2, М1: поиск кода идёт по цепочке).
pub(crate) const MAX_WIDE: usize = 64;
/// Глубина `usecmap` (у Adobe — не больше 2).
pub(crate) const MAX_DEPTH: usize = 8;
/// Предел записей CID и notdef одного тела CMap (ревью диффа посадки 2, Ж2): у Adobe
/// больше всех — `UniCNS-UTF8-H`, 18 569 строк записей; запас — 56×. Индекс строится
/// целиком до счёта в `held`, предел держит память сборки (~220 МБ на 1 млн записей,
/// замер ревью).
pub const MAX_RECORDS: usize = 1 << 20;
/// Строк одного прямоугольника, раскладываемых в одномерные куски.
const SPLIT_ROWS: u64 = 256;
/// Строк всех прямоугольников CMap, раскладываемых в куски (дальше — перебором).
const SPLIT_BUDGET: u64 = 1 << 16;

/// Блоб предопределённых CMap: brotli конкатенации файлов, порядок и суммы — `index.txt`.
static BLOB: &[u8] = include_bytes!("../cmaps/cmaps.br");
/// «имя смещение длина SHA-256» на файл.
static INDEX: &str = include_str!("../cmaps/index.txt");

/// Что дал код строки.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    /// Верный код с CID-записью.
    Mapped,
    /// Верный код с notdef-записью.
    Notdef,
    /// Верный код без записей: CID 0.
    Unmapped,
    /// Неверный код (§9.7.6.3): notdef-запись или CID 0.
    Invalid,
    /// Неполный последний код: CID 0, как gs (`research/25` §12.4, замер e10).
    Partial,
}

/// Код строки после CMap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Decoded {
    /// Значение кода (big-endian).
    pub(crate) code: u64,
    /// Длина кода в байтах строки.
    pub(crate) len: usize,
    pub(crate) cid: u32,
    pub(crate) kind: Kind,
    /// gs, возможно, делит или отображает иначе (замер S1-41, шаг 2.1): код без записей
    /// и неверный код, кроме случаев, где замер дал то же, что стандарт.
    pub(crate) gs_differs: bool,
}

/// Кодовое пространство: длина и границы каждого байта.
#[derive(Clone, Copy, Debug)]
struct Space {
    len: usize,
    lo: [u8; MAX_CODE],
    hi: [u8; MAX_CODE],
}

impl Space {
    /// Сколько первых байтов `bytes` лежат в границах (до длины пространства).
    fn prefix(&self, bytes: &[u8]) -> usize {
        bytes
            .iter()
            .take(self.len)
            .zip(self.lo.iter().zip(&self.hi))
            .take_while(|&(&b, (&lo, &hi))| lo <= b && b <= hi)
            .count()
    }
}

/// Прямоугольник с меняющимися не только последним байтом: ищется перебором.
#[derive(Clone, Debug)]
struct Wide {
    seq: u32,
    len: usize,
    /// Границы кода числом (big-endian, `len` байт): байт `k` — сдвиг `8·(len−1−k)`.
    lo: u64,
    hi: u64,
    cid: u64,
}

impl Wide {
    /// Номер кода в прямоугольнике.
    fn get(&self, len: usize, code: u64) -> Option<u64> {
        if len != self.len {
            return None;
        }
        let mut index = 0u64;
        let mut shift = 8 * len.min(MAX_CODE);
        while shift > 0 {
            shift -= 8;
            let byte = |v: u64| (v >> shift) & 0xFF;
            let (b, lo, hi) = (byte(code), byte(self.lo), byte(self.hi));
            if b < lo || b > hi {
                return None;
            }
            index = index * (hi - lo + 1) + (b - lo);
        }
        Some(index)
    }
}

/// Записи CMap (CID или notdef) с правилом «поздняя побеждает».
#[derive(Clone, Debug, Default)]
struct Table {
    /// Начало одномерного диапазона (ключ — длина и код) и его CID.
    starts: Vec<(u128, u64, u32)>,
    /// Куски `[first, last]` → номер диапазона в `starts`, по возрастанию, без перекрытий.
    pieces: Vec<(u128, u128, u32)>,
    wide: Vec<Wide>,
    /// notdef-записи: весь диапазон — один CID (§9.7.6.3), без сдвига по коду.
    same: bool,
}

/// Ключ кода: длина в старших битах, значение — в младших 64.
fn key(len: usize, code: u64) -> u128 {
    (len as u128) << 64 | u128::from(code)
}

impl Table {
    /// Записи `(seq, len, lo, hi, cid)` в порядке файла.
    fn new(records: Vec<Record>, same: bool) -> Result<Table, String> {
        let mut runs: Vec<(u32, u128, u128, u64)> = Vec::new();
        let mut wide = Vec::new();
        let mut budget = SPLIT_BUDGET;
        for r in records {
            let n = r.len;
            let (Some((&lo_last, lo_head)), Some((&hi_last, hi_head))) = (
                r.lo.get(..n).and_then(<[u8]>::split_last),
                r.hi.get(..n).and_then(<[u8]>::split_last),
            ) else {
                continue;
            };
            let last = n - 1;
            let fixed = lo_head == hi_head;
            let width = u64::from(hi_last - lo_last) + 1;
            let rows: u64 = lo_head
                .iter()
                .zip(hi_head)
                .map(|(&l, &h)| u64::from(h - l) + 1)
                .try_fold(1u64, |acc, v| acc.checked_mul(v))
                .unwrap_or(u64::MAX);
            if fixed || (rows <= SPLIT_ROWS && rows <= budget) {
                if !fixed {
                    budget -= rows;
                }
                // Строки прямоугольника — одномерные куски: номер строки × ширина.
                let mut prefix = r.lo;
                for row in 0..rows {
                    let head = value(prefix.get(..last).unwrap_or_default()) << 8;
                    let (a, b) = (head | u64::from(lo_last), head | u64::from(hi_last));
                    let cid = if same { r.cid } else { r.cid + row * width };
                    runs.push((r.seq, key(n, a), key(n, b), cid));
                    // Следующий префикс: младший байт префикса быстрее.
                    for (p, (&l, &h)) in prefix
                        .iter_mut()
                        .zip(r.lo.iter().zip(&r.hi))
                        .take(last)
                        .rev()
                    {
                        if *p < h {
                            *p += 1;
                            break;
                        }
                        *p = l;
                    }
                }
            } else {
                if wide.len() >= MAX_WIDE {
                    return Err(format!(
                        "more than {MAX_WIDE} CMap ranges that change more than the last byte"
                    ));
                }
                wide.push(Wide {
                    seq: r.seq,
                    len: n,
                    lo: (value(lo_head) << 8) | u64::from(lo_last),
                    hi: (value(hi_head) << 8) | u64::from(hi_last),
                    cid: r.cid,
                });
            }
        }
        // «Поздняя побеждает»: с конца, кусок достаётся первому покрывшему.
        let mut covered: BTreeMap<u128, u128> = BTreeMap::new();
        let mut starts = Vec::with_capacity(runs.len());
        let mut pieces = Vec::new();
        for &(seq, a, b, cid) in runs.iter().rev() {
            let mut overlap: Vec<(u128, u128)> = Vec::new();
            if let Some((&s, &e)) = covered.range(..a).next_back()
                && e >= a
            {
                overlap.push((s, e));
            }
            overlap.extend(covered.range(a..=b).map(|(&s, &e)| (s, e)));
            let index = starts.len() as u32;
            let mut cursor = a;
            let mut used = false;
            for &(s, e) in &overlap {
                if s > cursor {
                    pieces.push((cursor, s - 1, index));
                    used = true;
                }
                cursor = cursor.max(e.saturating_add(1));
            }
            if cursor <= b {
                pieces.push((cursor, b, index));
                used = true;
            }
            let lo = overlap.first().map_or(a, |&(s, _)| s.min(a));
            let hi = overlap.last().map_or(b, |&(_, e)| e.max(b));
            for (s, _) in &overlap {
                covered.remove(s);
            }
            covered.insert(lo, hi);
            if used {
                starts.push((a, cid, seq));
            }
        }
        pieces.sort_unstable_by_key(|p| p.0);
        Ok(Table {
            starts,
            pieces,
            wide,
            same,
        })
    }

    /// CID кода и номер записи.
    fn get(&self, len: usize, code: u64) -> Option<(u64, u32)> {
        let k = key(len, code);
        let mut found = None;
        let at = self.pieces.partition_point(|p| p.0 <= k);
        if let Some(&(_, last, index)) = at.checked_sub(1).and_then(|i| self.pieces.get(i))
            && k <= last
            && let Some(&(start, cid, seq)) = self.starts.get(index as usize)
        {
            let shift = if self.same { 0 } else { (k - start) as u64 };
            found = Some((cid + shift, seq));
        }
        for w in &self.wide {
            if found.is_some_and(|(_, seq)| seq > w.seq) {
                continue;
            }
            if let Some(index) = w.get(len, code) {
                let shift = if self.same { 0 } else { index };
                // 8-байтовый код: номер до 2⁶⁴ − 1; CID за `u32` — CID 0 (`decoded`).
                found = Some((w.cid.saturating_add(shift), w.seq));
            }
        }
        found
    }

    fn weight(&self) -> usize {
        std::mem::size_of::<(u128, u64, u32)>() * self.starts.len()
            + std::mem::size_of::<(u128, u128, u32)>() * self.pieces.len()
            + std::mem::size_of::<Wide>() * self.wide.len()
    }

    fn len(&self) -> usize {
        self.starts.len() + self.wide.len()
    }
}

/// Число из байтов кода (big-endian).
fn value(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |acc, b| acc << 8 | u64::from(*b))
}

/// Запись диапазона в порядке файла.
#[derive(Clone, Copy, Debug)]
struct Record {
    seq: u32,
    len: usize,
    lo: [u8; MAX_CODE],
    hi: [u8; MAX_CODE],
    cid: u64,
}

/// Разобранная CMap.
#[derive(Debug)]
pub struct CMap {
    /// `/WMode` тела (0 — горизонталь).
    pub(crate) wmode: u8,
    /// Пространства основы и свои.
    spaces: Vec<Space>,
    /// Длины пространств по возрастанию, без повторов.
    lens: Vec<usize>,
    cids: Table,
    notdefs: Table,
    base: Option<Arc<CMap>>,
    /// «Широких» прямоугольников CID и notdef — свои и всех основ.
    wide: [usize; 2],
    /// Заметки разбора (отброшенные записи, нарушения), без повторов.
    pub(crate) notes: Vec<String>,
}

impl CMap {
    /// Следующий код строки `bytes` (непустой).
    pub(crate) fn decode(&self, bytes: &[u8]) -> Decoded {
        self.decode_with(bytes, true)
    }

    /// То же; `partial = false` — откат А6 брифа: без частичного совпадения §9.7.6.3 б)
    /// (неверный код — всегда длина самого короткого пространства).
    fn decode_with(&self, bytes: &[u8], partial: bool) -> Decoded {
        let avail = bytes.len();
        // §9.7.6.2: первый байт — с 1-байтовыми пространствами, затем 2 байта — с
        // 2-байтовыми и т. д.
        for &n in &self.lens {
            let Some(head) = bytes.get(..n) else {
                break;
            };
            if self
                .spaces
                .iter()
                .any(|s| s.len == n && s.prefix(bytes) == n)
            {
                let code = value(head);
                return match self.cid(n, code) {
                    Some(cid) => self.decoded(code, n, cid, Kind::Mapped, false),
                    None => match self.notdef(n, code) {
                        Some(cid) => self.decoded(code, n, cid, Kind::Notdef, false),
                        // gs делит код без записей иначе (по байту и т. п.) — только у
                        // многобайтового кода при разных длинах кодов; 1-байтовый (`05 41
                        // 80`, замер 2.1) и одна длина кодов — как стандарт (ревью диффа
                        // посадки 2, М2).
                        None => {
                            let differs = n > 1 && self.lens.len() > 1;
                            self.decoded(code, n, 0, Kind::Unmapped, differs)
                        }
                    },
                };
            }
        }
        // §9.7.6.3: неверный код — частичное совпадение.
        let Some(&first) = bytes.first() else {
            return Decoded {
                code: 0,
                len: 0,
                cid: 0,
                kind: Kind::Partial,
                gs_differs: false,
            };
        };
        let matched = self
            .spaces
            .iter()
            .filter(|s| s.lo[0] <= first && first <= s.hi[0]);
        let mut best: Option<(usize, usize)> = None;
        let mut last = None;
        for s in matched {
            let p = s.prefix(bytes);
            best = match best {
                Some((bp, bl)) if bp > p || (bp == p && bl <= s.len) => Some((bp, bl)),
                _ => Some((p, s.len)),
            };
            last = Some(s.len);
        }
        let n = match best {
            Some((_, len)) if partial => len,
            _ => self.lens.first().copied().unwrap_or(1),
        };
        let Some(head) = bytes.get(..n) else {
            return Decoded {
                code: value(bytes),
                len: avail,
                cid: 0,
                kind: Kind::Partial,
                gs_differs: false,
            };
        };
        let code = value(head);
        let notdef = self.notdef(n, code);
        // gs идёт от записей (замер 2.1): запись кода любой длины действует и вне
        // пространств; без записей — при 1-байтовом пространстве по одному байту, иначе
        // длина последнего по порядку пространства с тем же первым байтом. То же, что
        // по стандарту, замер дал только здесь: записей нет и длина та же — или код
        // под notdef-записью.
        let mapped = self.lens.iter().any(|&k| {
            bytes
                .get(..k)
                .is_some_and(|h| self.cid(k, value(h)).is_some())
        });
        let same_len = match best {
            None => true,
            Some(_) => self.lens.first() != Some(&1) && last == Some(n),
        };
        let gs_same = !mapped && (notdef.is_some() || same_len);
        self.decoded(code, n, notdef.unwrap_or(0), Kind::Invalid, !gs_same)
    }

    /// CID за пределами `u32` — CID 0.
    fn decoded(&self, code: u64, len: usize, cid: u64, kind: Kind, gs_differs: bool) -> Decoded {
        Decoded {
            code,
            len,
            cid: u32::try_from(cid).unwrap_or(0),
            kind,
            gs_differs,
        }
    }

    fn cid(&self, len: usize, code: u64) -> Option<u64> {
        match self.cids.get(len, code) {
            Some((cid, _)) => Some(cid),
            None => self.base.as_ref()?.cid(len, code),
        }
    }

    fn notdef(&self, len: usize, code: u64) -> Option<u64> {
        match self.notdefs.get(len, code) {
            Some((cid, _)) => Some(cid),
            None => self.base.as_ref()?.notdef(len, code),
        }
    }

    /// Байты своих индексов для `Spent::held` (основа — отдельно, один раз).
    pub(crate) fn weight(&self) -> usize {
        64 + self.cids.weight()
            + self.notdefs.weight()
            + std::mem::size_of::<Space>() * self.spaces.len()
            + self.notes.iter().map(|n| 32 + n.len()).sum::<usize>()
    }

    /// Числа записей: CID-диапазонов (после слияния) и notdef — для тестов.
    #[doc(hidden)]
    pub fn counts(&self) -> (usize, usize) {
        (self.cids.len(), self.notdefs.len())
    }

    /// CID кода `bytes` целиком (для тестов): `None` — код не один или не отображён.
    #[doc(hidden)]
    pub fn lookup(&self, bytes: &[u8]) -> Option<(u32, usize)> {
        let d = self.decode(bytes);
        matches!(d.kind, Kind::Mapped | Kind::Notdef).then_some((d.cid, d.len))
    }

    /// `/WMode` тела.
    #[doc(hidden)]
    pub fn wmode(&self) -> u8 {
        self.wmode
    }

    /// CID кода `bytes` по CID-записи (с основой `usecmap`), без кодовых пространств и
    /// notdef-записей: обращение Uni-CMap у подстановки CID-шрифта (бриф S1-41, Р7).
    #[doc(hidden)]
    pub fn mapped(&self, bytes: &[u8]) -> Option<u32> {
        if !(1..=MAX_CODE).contains(&bytes.len()) {
            return None;
        }
        self.cid(bytes.len(), value(bytes))
            .and_then(|cid| u32::try_from(cid).ok())
    }

    /// notdef-запись кода длины `len` (с основой): CID без глифа в CIDFont (§9.7.6.3,
    /// абз. 1; бриф S1-41, Р2).
    pub fn notdef_of(&self, len: usize, code: u64) -> Option<u32> {
        self.notdef(len, code)
            .and_then(|cid| u32::try_from(cid).ok())
    }
}

/// `/ToUnicode` для выбора глифа подстановки невстроенного CID-шрифта (бриф S1-41, Р7; замер
/// gs, `measurements.md`, «Шаг 3.2»): код → назначение. Назначение в 1–2 байта — юникод
/// (значение), длиннее (суррогатная пара, несколько знаков) — gs глифа не находит (GID 0).
/// Читаются только `bfchar`/`bfrange`; повтор кода — поздняя запись.
#[derive(Debug, Default)]
pub struct ToUnicode {
    /// (ключ кода, назначение) по возрастанию ключа, без повторов.
    entries: Vec<(u128, Option<u32>)>,
}

impl ToUnicode {
    /// Назначение кода `code` длины `len`: `None` — записи нет; `Some(None)` — запись
    /// длиннее двух байт; `Some(Some(u))` — юникод.
    pub fn get(&self, len: usize, code: u64) -> Option<Option<u32>> {
        let k = key(len, code);
        self.entries
            .binary_search_by_key(&k, |&(at, _)| at)
            .ok()
            .and_then(|i| self.entries.get(i))
            .map(|&(_, u)| u)
    }

    /// Байты записей для `Spent::held`.
    pub fn weight(&self) -> usize {
        64 + self.entries.len() * std::mem::size_of::<(u128, Option<u32>)>()
    }

    /// Записей.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Записей нет.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Назначение `bfchar`/`bfrange`: 1–2 байта — юникод, иначе нет.
fn unit(dest: &[u8]) -> Option<u32> {
    match dest {
        [a] => Some(u32::from(*a)),
        [a, b] => Some(u32::from(*a) << 8 | u32::from(*b)),
        _ => None,
    }
}

/// Разобрать `/ToUnicode` (`bfchar`, `bfrange` с назначением-строкой или массивом; у
/// строки диапазона растёт значение, как у CID-диапазона). Записей больше
/// [`MAX_RECORDS`] — ошибка.
pub fn load_tounicode(data: &[u8]) -> Result<ToUnicode, String> {
    let mut lex = Lexer { data, at: 0 };
    let mut map: BTreeMap<u128, Option<u32>> = BTreeMap::new();
    let mut count = 0usize;
    let mut put = |map: &mut BTreeMap<u128, Option<u32>>, len: usize, code: u64, u| {
        count += 1;
        if count > MAX_RECORDS {
            return Err(format!("more than {MAX_RECORDS} ToUnicode entries"));
        }
        map.insert(key(len, code), u);
        Ok(())
    };
    while let Some(tok) = lex.next()? {
        let Tok::Word(word) = tok else {
            continue;
        };
        let (end, range): (&[u8], bool) = match word {
            b"beginbfchar" => (b"endbfchar", false),
            b"beginbfrange" => (b"endbfrange", true),
            _ => continue,
        };
        let mut items: Vec<Tok<'_>> = Vec::with_capacity(3);
        let mut array: Option<Vec<Vec<u8>>> = None;
        loop {
            let Some(t) = lex.next()? else {
                return Err("truncated in the middle of a ToUnicode section".into());
            };
            if array.is_none() && t == Tok::Word(end) {
                break;
            }
            match (&mut array, t) {
                (Some(list), Tok::Hex(h)) => list.push(h),
                (Some(list), Tok::Word(b"]")) => {
                    let list = std::mem::take(list);
                    array = None;
                    if let [Tok::Hex(lo), Tok::Hex(hi)] = items.as_slice()
                        && lo.len() == hi.len()
                        && (1..=MAX_CODE).contains(&lo.len())
                    {
                        let (a, b) = (value(lo), value(hi));
                        for (k, dest) in list.iter().enumerate() {
                            let code = a.saturating_add(k as u64);
                            if code > b {
                                break;
                            }
                            put(&mut map, lo.len(), code, unit(dest))?;
                        }
                    }
                    items.clear();
                }
                (Some(_), _) => return Err("a ToUnicode array holds a non-string".into()),
                (None, Tok::Word(b"[")) if range && items.len() == 2 => {
                    array = Some(Vec::new());
                }
                (None, t @ Tok::Hex(_)) => {
                    items.push(t);
                    let need = if range { 3 } else { 2 };
                    if items.len() == need {
                        match items.as_slice() {
                            [Tok::Hex(code), Tok::Hex(dest)]
                                if (1..=MAX_CODE).contains(&code.len()) =>
                            {
                                put(&mut map, code.len(), value(code), unit(dest))?;
                            }
                            [Tok::Hex(lo), Tok::Hex(hi), Tok::Hex(dest)]
                                if lo.len() == hi.len() && (1..=MAX_CODE).contains(&lo.len()) =>
                            {
                                let (a, b) = (value(lo), value(hi));
                                let base = unit(dest);
                                if b >= a && b - a >= MAX_RECORDS as u64 {
                                    return Err(format!(
                                        "more than {MAX_RECORDS} ToUnicode entries"
                                    ));
                                }
                                for (k, code) in (a..=b).enumerate() {
                                    let u = base.map(|u| u.saturating_add(k as u32));
                                    put(&mut map, lo.len(), code, u)?;
                                }
                            }
                            _ => {}
                        }
                        items.clear();
                    }
                }
                (None, _) => items.clear(),
            }
        }
    }
    Ok(ToUnicode {
        entries: map.into_iter().collect(),
    })
}

/// Токен разбора CMap.
#[derive(Clone, Debug, PartialEq)]
enum Tok<'a> {
    Name(&'a [u8]),
    Hex(Vec<u8>),
    Str,
    Int(i64),
    Word(&'a [u8]),
    Open,
}

fn is_white(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0)
}

fn is_delim(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

/// Токены PostScript-подмножества CMap; ошибка — незакрытая строка или неверный hex.
struct Lexer<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Lexer<'a> {
    fn next(&mut self) -> Result<Option<Tok<'a>>, String> {
        let d = self.data;
        let at = |i: usize| d.get(i).copied();
        let word = |b: u8| !is_white(b) && !is_delim(b);
        loop {
            while at(self.at).is_some_and(is_white) {
                self.at += 1;
            }
            if at(self.at) == Some(b'%') {
                while at(self.at).is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
                continue;
            }
            break;
        }
        let Some(c) = at(self.at) else {
            return Ok(None);
        };
        match c {
            b'(' => {
                let mut depth = 0usize;
                while let Some(b) = at(self.at) {
                    match b {
                        b'\\' => self.at += 1,
                        b'(' => depth += 1,
                        b')' => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                self.at += 1;
                                return Ok(Some(Tok::Str));
                            }
                        }
                        _ => {}
                    }
                    self.at += 1;
                }
                Err("unclosed string".into())
            }
            b'<' if at(self.at + 1) == Some(b'<') => {
                self.at += 2;
                Ok(Some(Tok::Open))
            }
            b'>' if at(self.at + 1) == Some(b'>') => {
                self.at += 2;
                Ok(Some(Tok::Word(b">>")))
            }
            b'<' => {
                let start = self.at + 1;
                let rest = d.get(start..).unwrap_or_default();
                let Some(end) = rest.iter().position(|&b| b == b'>') else {
                    return Err("unclosed hexadecimal string".into());
                };
                let mut digits = Vec::with_capacity(end);
                for &b in rest.iter().take(end) {
                    if is_white(b) {
                        continue;
                    }
                    match (b as char).to_digit(16) {
                        Some(v) => digits.push(v as u8),
                        None => return Err("invalid hexadecimal string".into()),
                    }
                }
                if digits.len() % 2 == 1 {
                    digits.push(0);
                }
                self.at = start + end + 1;
                Ok(Some(Tok::Hex(
                    digits
                        .chunks(2)
                        .map(|p| p.iter().fold(0u8, |acc, &v| acc << 4 | v))
                        .collect(),
                )))
            }
            b'[' | b']' | b'{' | b'}' | b')' | b'>' => {
                let start = self.at;
                self.at += 1;
                Ok(Some(Tok::Word(d.get(start..self.at).unwrap_or_default())))
            }
            b'/' => {
                let start = self.at + 1;
                self.at = start;
                while at(self.at).is_some_and(word) {
                    self.at += 1;
                }
                Ok(Some(Tok::Name(d.get(start..self.at).unwrap_or_default())))
            }
            _ => {
                let start = self.at;
                while at(self.at).is_some_and(word) {
                    self.at += 1;
                }
                let text = d.get(start..self.at).unwrap_or_default();
                Ok(Some(
                    match std::str::from_utf8(text).ok().and_then(|s| s.parse().ok()) {
                        Some(v) => Tok::Int(v),
                        None => Tok::Word(text),
                    },
                ))
            }
        }
    }
}

/// Разобранное тело CMap до сборки индексов.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    wmode: u8,
    usecmap: Option<Vec<u8>>,
    spaces: Vec<Space>,
    cids: Vec<Record>,
    notdefs: Vec<Record>,
    dropped: BTreeMap<&'static str, usize>,
    long: bool,
}

impl Parsed {
    /// Имя основы `usecmap` тела.
    pub(crate) fn usecmap(&self) -> Option<&[u8]> {
        self.usecmap.as_deref()
    }
}

/// Раздел записей: конец, вид (0 — пространства, 1 — CID, 2 — notdef), число токенов.
fn section(word: &[u8]) -> Option<(&'static [u8], u8, usize)> {
    Some(match word {
        b"begincodespacerange" => (b"endcodespacerange", 0, 2),
        b"begincidrange" => (b"endcidrange", 1, 3),
        b"begincidchar" => (b"endcidchar", 1, 2),
        b"beginnotdefrange" => (b"endnotdefrange", 2, 3),
        b"beginnotdefchar" => (b"endnotdefchar", 2, 2),
        _ => return None,
    })
}

fn parse(data: &[u8]) -> Result<Parsed, String> {
    let mut lex = Lexer { data, at: 0 };
    let mut out = Parsed::default();
    let mut prev: Vec<Tok<'_>> = Vec::new();
    let mut seq = 0u32;
    while let Some(tok) = lex.next()? {
        if let Tok::Word(word) = tok {
            if let Some((end, kind, arity)) = section(word) {
                let mut buf: Vec<Tok<'_>> = Vec::with_capacity(3);
                loop {
                    let Some(t) = lex.next()? else {
                        return Err("truncated in the middle of a section".into());
                    };
                    if t == Tok::Word(end) {
                        break;
                    }
                    match t {
                        Tok::Hex(_) | Tok::Int(_) => buf.push(t),
                        _ => return Err(
                            "a record section holds something that is neither a code nor a number"
                                .into(),
                        ),
                    }
                    if buf.len() == arity {
                        let items = std::mem::take(&mut buf);
                        seq = seq.saturating_add(1);
                        record(&mut out, kind, items, seq)?;
                    }
                }
                prev.clear();
                continue;
            }
            match word {
                b"beginbfchar" | b"beginbfrange" => {
                    let end: &[u8] = if word == b"beginbfchar" {
                        b"endbfchar"
                    } else {
                        b"endbfrange"
                    };
                    loop {
                        match lex.next()? {
                            None => return Err("truncated in the middle of a section".into()),
                            Some(Tok::Word(w)) if w == end => break,
                            Some(_) => {}
                        }
                    }
                    prev.clear();
                    continue;
                }
                b"usecmap" => {
                    if let Some(Tok::Name(name)) = prev.last() {
                        out.usecmap = Some(name.to_vec());
                    }
                }
                b"def" => {
                    if let [.., Tok::Name(key), value] = prev.as_slice()
                        && *key == b"WMode"
                        && let Tok::Int(v) = value
                    {
                        out.wmode = u8::from(*v == 1);
                    }
                }
                _ => {}
            }
        }
        prev.push(tok);
        if prev.len() > 2 {
            prev.remove(0);
        }
    }
    Ok(out)
}

/// Запись раздела: пространство или диапазон; неверная — отбрасывается со счётом.
fn record(out: &mut Parsed, kind: u8, items: Vec<Tok<'_>>, seq: u32) -> Result<(), String> {
    let hex = |t: &Tok<'_>| match t {
        Tok::Hex(h) => Some(h.clone()),
        _ => None,
    };
    let (lo, hi, cid) = match (kind, items.as_slice()) {
        (0, [a, b]) => (hex(a), hex(b), Some(0)),
        (_, [a, b, Tok::Int(c)]) => (hex(a), hex(b), Some(*c)),
        (_, [a, Tok::Int(c)]) => (hex(a), hex(a), Some(*c)),
        _ => (None, None, None),
    };
    let (Some(lo), Some(hi), Some(cid)) = (lo, hi, cid) else {
        *out.dropped.entry("not a code and a number").or_default() += 1;
        return Ok(());
    };
    if lo.len() != hi.len() || lo.is_empty() {
        *out.dropped
            .entry("lo and hi of different lengths")
            .or_default() += 1;
        return Ok(());
    }
    if lo.len() > MAX_CODE {
        *out.dropped.entry("code longer than 8 bytes").or_default() += 1;
        return Ok(());
    }
    if lo.iter().zip(&hi).any(|(a, b)| a > b) {
        *out.dropped.entry("lo > hi").or_default() += 1;
        return Ok(());
    }
    if !(0..=i64::from(u32::MAX)).contains(&cid) {
        *out.dropped.entry("CID outside 0…2³² − 1").or_default() += 1;
        return Ok(());
    }
    if lo.len() > 4 {
        out.long = true;
    }
    let n = lo.len();
    let mut a = [0u8; MAX_CODE];
    let mut b = [0u8; MAX_CODE];
    for (x, &y) in a.iter_mut().zip(&lo) {
        *x = y;
    }
    for (x, &y) in b.iter_mut().zip(&hi) {
        *x = y;
    }
    match kind {
        0 => {
            if out.spaces.len() >= MAX_SPACES {
                return Err(format!("more than {MAX_SPACES} code spaces"));
            }
            out.spaces.push(Space {
                len: n,
                lo: a,
                hi: b,
            });
        }
        _ => {
            if out.cids.len() + out.notdefs.len() >= MAX_RECORDS {
                return Err(format!("more than {MAX_RECORDS} CMap entries"));
            }
            let r = Record {
                seq,
                len: n,
                lo: a,
                hi: b,
                cid: cid as u64,
            };
            if kind == 1 {
                out.cids.push(r);
            } else {
                out.notdefs.push(r);
            }
        }
    }
    Ok(())
}

/// Разобрать тело CMap-потока; основу (`usecmap` тела или `/UseCMap` словаря) ищет
/// вызывающий, затем [`assemble`].
pub(crate) fn parse_body(data: &[u8]) -> Result<Parsed, String> {
    parse(data)
}

/// CMap из разобранного тела и основы.
pub(crate) fn assemble(parsed: Parsed, base: Option<Arc<CMap>>) -> Result<CMap, String> {
    let mut spaces: Vec<Space> = base.as_ref().map(|b| b.spaces.clone()).unwrap_or_default();
    spaces.extend(parsed.spaces.iter().copied());
    if spaces.len() > MAX_SPACES {
        return Err(format!("more than {MAX_SPACES} code spaces"));
    }
    if spaces.is_empty() {
        return Err("no code space".into());
    }
    let mut lens: Vec<usize> = spaces.iter().map(|s| s.len).collect();
    lens.sort_unstable();
    lens.dedup();
    let mut notes = Vec::new();
    for (why, count) in &parsed.dropped {
        notes.push(format!("CMap entries dropped ({why}): {count}"));
    }
    if parsed.long {
        notes.push(
            "CMap codes longer than 4 bytes (a violation of ISO 32000-1 §9.7.6.2): read, as gs does".into(),
        );
    }
    let cids = Table::new(parsed.cids, false)?;
    let notdefs = Table::new(parsed.notdefs, true)?;
    let below = base.as_ref().map_or([0, 0], |b| b.wide);
    let wide = [below[0] + cids.wide.len(), below[1] + notdefs.wide.len()];
    if wide.iter().any(|&n| n > MAX_WIDE) {
        return Err(format!(
            "more than {MAX_WIDE} CMap ranges that change more than the last byte, together with the base"
        ));
    }
    Ok(CMap {
        wmode: parsed.wmode,
        spaces,
        lens,
        cids,
        notdefs,
        base,
        wide,
        notes,
    })
}

/// Распаковать блоб `compressed` ровно в `expected` байт; иначе — ошибка, не паника.
#[doc(hidden)]
pub fn unpack(compressed: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected);
    let reader = brotli_decompressor::Decompressor::new(compressed, 4096);
    reader
        .take(expected as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("CMap blob did not decompress: {e}"))?;
    if out.len() != expected {
        return Err(format!(
            "CMap blob: {} bytes instead of {expected}",
            out.len()
        ));
    }
    Ok(out)
}

/// Строки индекса: имя, смещение, длина, SHA-256.
#[doc(hidden)]
pub fn index() -> impl Iterator<Item = (&'static str, usize, usize, &'static str)> {
    INDEX.lines().filter_map(|line| {
        let mut parts = line.split(' ');
        let name = parts.next()?;
        let at = parts.next()?.parse().ok()?;
        let len = parts.next()?.parse().ok()?;
        let sum = parts.next()?;
        Some((name, at, len, sum))
    })
}

/// Сжатый блоб (тесты сверяют порог размера и портят копию).
#[doc(hidden)]
pub fn compressed() -> &'static [u8] {
    BLOB
}

/// Распакованный блоб: раз на процесс.
#[doc(hidden)]
pub fn blob() -> Result<&'static [u8], String> {
    static UNPACKED: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();
    UNPACKED
        .get_or_init(|| {
            let total = index().map(|(_, at, len, _)| at + len).max().unwrap_or(0);
            unpack(BLOB, total)
        })
        .as_deref()
        .map_err(Clone::clone)
}

/// Байты файла CMap по имени.
fn file(name: &[u8]) -> Option<Result<&'static [u8], String>> {
    let (_, at, len, _) = index().find(|(n, ..)| n.as_bytes() == name)?;
    Some(blob().and_then(|b| {
        b.get(at..at + len)
            .ok_or_else(|| "CMap index beyond the blob".to_string())
    }))
}

/// `Identity-H`, `Identity-V` — встроенным текстом (ревью диффа посадки 2, Ж1): основа
/// `usecmap` и `/UseCMap` (ISO 32000-1, табл. 118 — предопределённые; табл. 120 —
/// «the name of a predefined CMap»), 2 байта, CID = код; `-V` — `/WMode 1`. Путь
/// `/Encoding /Identity-H|V` шрифта их не берёт: там CID — два байта строки.
fn identity(name: &[u8]) -> Option<&'static [u8]> {
    match name {
        b"Identity-H" => Some(
            b"1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
              1 begincidrange <0000> <FFFF> 0 endcidrange\n",
        ),
        b"Identity-V" => Some(
            b"/WMode 1 def\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
              1 begincidrange <0000> <FFFF> 0 endcidrange\n",
        ),
        _ => None,
    }
}

/// Предопределённая CMap по имени: раз на процесс. `None` — имени нет среди 141 и
/// `Identity-H`/`-V`.
pub(crate) fn predefined(name: &[u8]) -> Option<Result<Arc<CMap>, String>> {
    predefined_at(name, 0)
}

fn predefined_at(name: &[u8], depth: usize) -> Option<Result<Arc<CMap>, String>> {
    type Cache = Mutex<BTreeMap<Vec<u8>, Result<Arc<CMap>, String>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(found) = cache.lock().ok()?.get(name) {
        return Some(found.clone());
    }
    let data = match identity(name) {
        Some(data) => data,
        None => match file(name)? {
            Ok(data) => data,
            Err(e) => return Some(Err(e)),
        },
    };
    let built = (|| {
        let parsed = parse(data)?;
        let base = match &parsed.usecmap {
            Some(base) if depth < MAX_DEPTH => match predefined_at(base, depth + 1) {
                Some(found) => Some(found?),
                None => return Err(format!("usecmap /{}: no such CMap", lossy(base))),
            },
            Some(_) => return Err("usecmap deeper than 8".into()),
            None => None,
        };
        assemble(parsed, base).map(Arc::new)
    })();
    // Разбор шёл без замка: другой поток мог успеть первым — берётся его `Arc`.
    match cache.lock() {
        Ok(mut cache) => Some(cache.entry(name.to_vec()).or_insert(built).clone()),
        Err(_) => Some(built),
    }
}

/// Разобранная предопределённая CMap (тесты).
#[doc(hidden)]
pub fn load_predefined(name: &str) -> Option<Result<Arc<CMap>, String>> {
    predefined(name.as_bytes())
}

/// Разобрать CMap-поток `data` с основой по имени (тесты, бомбы Р13).
#[doc(hidden)]
pub fn load_stream(data: &[u8]) -> Result<CMap, String> {
    let parsed = parse(data)?;
    let base = match &parsed.usecmap {
        Some(name) => match predefined(name) {
            Some(found) => Some(found?),
            None => return Err(format!("usecmap /{}: no such CMap", lossy(name))),
        },
        None => None,
    };
    assemble(parsed, base)
}

/// Деление строки на коды (тесты, бомбы Р13): CID и длины кодов.
#[doc(hidden)]
pub fn split(cmap: &CMap, bytes: &[u8]) -> Vec<(u32, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(rest) = bytes.get(at..).filter(|r| !r.is_empty()) {
        let d = cmap.decode(rest);
        out.push((d.cid, d.len));
        at += d.len.max(1);
    }
    out
}

fn lossy(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

#[cfg(test)]
mod tests;
