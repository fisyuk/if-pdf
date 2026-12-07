//! Карта невстроенных шрифтов в рецепте (бриф S1-18, Р13): та же таблица
//! `crates/ifpdf-font/fonts/fontmap.txt`, что у движка, и те же TTF Liberation 2.1.5.
//!
//! Каждый TTF карты лежит в кеше эталонов как `fonts/<sha256>.ttf`; сумма сверяется
//! перед каждым запуском gs. Карта в синтаксисе Fontmap (`/Имя (путь) ;`) указывает
//! на эти копии, а не в рабочую копию: удалённый worktree не подменит шрифт под тем же
//! ключом. Ключ рецепта хеширует пары «имя — SHA-256» ([`key`]), путей в нём нет.
//!
//! Выход gs: каждая строка `Loading font X (or substitute) from P`, где X — имя карты,
//! должна указывать P на копию карты ([`check`]); иначе эталон не принят. Прочие
//! строки не проверяются: gs грузит только выбранные `Tf` шрифты, а имя не из карты
//! может взять из своей поставки.
//!
//! TTF подстановки невстроенного CID-шрифта у эталона-двойника (бриф S1-41, Р8,
//! [`CidFont`]) — так же: копия `fonts/<sha256>.ttf` с суммой перед каждым запуском,
//! в ключе рецепта — SHA-256, путь — `-sCIDFSubstFont` при запуске; каждая строка
//! `Loading CIDFont X substitute from P` должна указывать P на копию ([`check_cid`]).
//!
//! Символьные шрифты эталона (бриф S1-74, Р6, [`SymbolFont`]): программы Type 1 `Symbol`
//! и `ZapfDingbats` движка — копии `fonts/<sha256>.pfa` с суммой перед каждым запуском;
//! карта с их строками — отдельный файл `fontmap-<sha256 её текста>.map`
//! ([`prepare_with`]), прежняя карта Liberation не трогается. В ключе рецепта — пары
//! «имя — SHA-256» ([`symbol_key`]); строки `Loading font` этих имён проверяет [`check`].
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use crate::{Error, hex, sha256};

/// Текст карты движка: строки «имя файл», `#` — комментарий.
pub const FONTMAP: &str = include_str!("../../ifpdf-font/fonts/fontmap.txt");

macro_rules! file {
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!("../../ifpdf-font/fonts/liberation-2.1.5/", $name)),
        )
    };
}

/// Файлы карты: те же байты, что вложены в движок.
const FILES: [(&str, &[u8]); 12] = [
    file!("LiberationSans-Regular.ttf"),
    file!("LiberationSans-Bold.ttf"),
    file!("LiberationSans-Italic.ttf"),
    file!("LiberationSans-BoldItalic.ttf"),
    file!("LiberationSerif-Regular.ttf"),
    file!("LiberationSerif-Bold.ttf"),
    file!("LiberationSerif-Italic.ttf"),
    file!("LiberationSerif-BoldItalic.ttf"),
    file!("LiberationMono-Regular.ttf"),
    file!("LiberationMono-Bold.ttf"),
    file!("LiberationMono-Italic.ttf"),
    file!("LiberationMono-BoldItalic.ttf"),
];

/// Строка карты: имя, файл, его SHA-256.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub name: &'static str,
    pub file: &'static str,
    pub sha256: [u8; 32],
}

/// Строки карты в порядке файла; файл без байтов — пропуск (его ловит тест
/// [`tests::every_name_has_a_file`]).
pub fn entries() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let sums: Vec<(&str, [u8; 32])> = FILES
            .iter()
            .map(|(file, bytes)| (*file, sha256(bytes)))
            .collect();
        FONTMAP
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| l.split_once(' '))
            .filter_map(|(name, file)| {
                let file = file.trim();
                let (file, sha256) = sums.iter().find(|(f, _)| *f == file)?;
                Some(Entry {
                    name: name.trim(),
                    file,
                    sha256: *sha256,
                })
            })
            .collect()
    })
}

/// Канонический текст карты для ключа рецепта: «имя sha256» по строке.
pub fn canonical() -> String {
    entries()
        .iter()
        .map(|e| format!("{} {}\n", e.name, hex(&e.sha256)))
        .collect()
}

/// Ключ карты: sha256 канонического текста.
pub fn key() -> String {
    hex(&sha256(canonical().as_bytes()))
}

/// Строка PostScript: `(`, `)` и `\` экранируются.
fn ps_string(path: &Path) -> String {
    let mut out = String::from("(");
    for c in path.to_string_lossy().chars() {
        if matches!(c, '(' | ')' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push(')');
    out
}

/// Пары «имя карты — путь копии».
pub type Named = Vec<(&'static str, PathBuf)>;

/// Имя временного файла рядом с `name`: своё у каждого вызова — потоки одного процесса
/// готовят кеш одновременно.
fn temp_name(name: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!(".{name}.{}.{n}", std::process::id())
}

fn io_error(path: &Path, e: std::io::Error) -> Error {
    Error::new("cache", format!("{}: {e}", path.display()))
}

/// Копия `bytes` с суммой `sum` в `<dir>/<sha256>.<ext>`: сумма сверяется, испорченная
/// пишется заново. `what` — имя в ошибке.
fn copy(dir: &Path, bytes: &[u8], sum: &[u8; 32], ext: &str, what: &str) -> Result<PathBuf, Error> {
    let path = dir.join(format!("{}.{ext}", hex(sum)));
    let fresh = fs::read(&path).is_ok_and(|have| sha256(&have) == *sum);
    if !fresh {
        let temp = dir.join(temp_name(&hex(sum)));
        fs::write(&temp, bytes)
            .and_then(|()| fs::rename(&temp, &path))
            .map_err(|e| {
                let _ = fs::remove_file(&temp);
                io_error(&path, e)
            })?;
        let written = fs::read(&path).map_err(|e| io_error(&path, e))?;
        if sha256(&written) != *sum {
            return Err(Error::new(
                "cache",
                format!("копия шрифта {what}: сумма не сошлась"),
            ));
        }
    }
    Ok(path)
}

/// Копии TTF карты и файл карты в `<корень кеша>/fonts/`; сумма каждой копии
/// сверяется (испорченная пишется заново). Возвращает путь файла карты и пары «имя —
/// путь копии».
pub fn prepare(root: &Path) -> Result<(PathBuf, Named), Error> {
    prepare_with(root, &[])
}

/// [`prepare`] со строками символьных шрифтов `symbols` (бриф S1-74, Р6): их копии —
/// `fonts/<sha256>.pfa` с суммой, карта — `fontmap-<sha256 её текста>.map`, пары «имя —
/// путь копии» — в конце. Пустой список — прежние карта, путь и пары.
pub fn prepare_with(root: &Path, symbols: &[SymbolFont]) -> Result<(PathBuf, Named), Error> {
    let io = io_error;
    let dir = root.join("fonts");
    fs::create_dir_all(&dir).map_err(|e| io(&dir, e))?;
    let mut copies: Vec<(&'static str, PathBuf)> = Vec::new();
    for (file, bytes) in FILES {
        let path = copy(&dir, bytes, &sha256(bytes), "ttf", &format!("карты {file}"))?;
        copies.push((file, path));
    }
    let mut text = String::from("% Карта gsref (бриф S1-18, Р13): копии Liberation 2.1.5.\n");
    let mut named = Vec::new();
    for entry in entries() {
        let Some((_, path)) = copies.iter().find(|(f, _)| *f == entry.file) else {
            continue;
        };
        text.push_str(&format!("/{} {} ;\n", entry.name, ps_string(path)));
        named.push((entry.name, path.clone()));
    }
    let stem = if symbols.is_empty() {
        let short: String = key().chars().take(16).collect();
        format!("fontmap-{short}")
    } else {
        text.push_str("% Символьные шрифты (бриф S1-74, Р6): копии программ Type 1 движка.\n");
        for font in symbols {
            let what = format!("символьного {}", font.name);
            let path = copy(&dir, &font.bytes, &font.sha256, "pfa", &what)?;
            text.push_str(&format!("/{} {} ;\n", font.name, ps_string(&path)));
            named.push((font.name, path));
        }
        format!("fontmap-{}", hex(&sha256(text.as_bytes())))
    };
    let map = dir.join(format!("{stem}.map"));
    if fs::read_to_string(&map).ok().as_deref() != Some(text.as_str()) {
        let temp = dir.join(temp_name(&stem));
        fs::write(&temp, &text)
            .and_then(|()| fs::rename(&temp, &map))
            .map_err(|e| {
                let _ = fs::remove_file(&temp);
                io(&map, e)
            })?;
    }
    Ok((map, named))
}

/// Символьный шрифт карты эталона (бриф S1-74, Р6): имя карты (`Symbol`, `ZapfDingbats`),
/// байты программы Type 1 (`.pfa`) и их SHA-256. Равенство и вид — по имени и сумме: в
/// ключе рецепта только они.
#[derive(Clone)]
pub struct SymbolFont {
    name: &'static str,
    sha256: [u8; 32],
    bytes: Arc<[u8]>,
}

impl SymbolFont {
    pub fn new(name: &'static str, bytes: Arc<[u8]>) -> Self {
        Self {
            name,
            sha256: sha256(&bytes),
            bytes,
        }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }
}

impl PartialEq for SymbolFont {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.sha256 == other.sha256
    }
}

impl Eq for SymbolFont {}

impl fmt::Debug for SymbolFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SymbolFont({} {})", self.name, hex(&self.sha256))
    }
}

/// Ключ символьных шрифтов рецепта: sha256 строк «имя sha256» в порядке списка.
pub fn symbol_key(symbols: &[SymbolFont]) -> String {
    let text: String = symbols
        .iter()
        .map(|f| format!("{} {}\n", f.name, hex(&f.sha256)))
        .collect();
    hex(&sha256(text.as_bytes()))
}

/// TTF подстановки невстроенного CID-шрифта стороны у эталона-двойника (бриф S1-41, Р8):
/// байты и их SHA-256. Равенство и вид — по сумме: в ключе рецепта только она.
#[derive(Clone)]
pub struct CidFont {
    sha256: [u8; 32],
    bytes: Arc<[u8]>,
}

impl CidFont {
    pub fn new(bytes: Arc<[u8]>) -> Self {
        Self {
            sha256: sha256(&bytes),
            bytes,
        }
    }

    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }
}

impl PartialEq for CidFont {
    fn eq(&self, other: &Self) -> bool {
        self.sha256 == other.sha256
    }
}

impl Eq for CidFont {}

impl fmt::Debug for CidFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CidFont({})", hex(&self.sha256))
    }
}

/// Копия TTF подстановки CID в `<корень кеша>/fonts/<sha256>.ttf` (как у шрифтов карты):
/// сумма сверяется перед каждым запуском gs. Возвращает путь копии.
pub fn prepare_cid(root: &Path, font: &CidFont) -> Result<PathBuf, Error> {
    let dir = root.join("fonts");
    fs::create_dir_all(&dir).map_err(|e| io_error(&dir, e))?;
    copy(&dir, &font.bytes, &font.sha256, "ttf", "подстановки CID")
}

/// Строка `Loading CIDFont X substitute from P` (gs с `-sCIDFSubstFont`, замер S1-41,
/// `measurements.md` §6): имя и путь.
pub fn loading_cid(line: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let rest = line.strip_prefix(b"Loading CIDFont ")?;
    let rest = rest.strip_suffix(b"\r").unwrap_or(rest);
    let (name, path) = split_last(rest, b" substitute from ")?;
    Some((name.to_vec(), path.to_vec()))
}

/// Проверка выхода gs у двойника: каждая подстановка CID-шрифта — из копии `copy`.
/// `Err` — имя первой подстановки не из копии (без пути).
pub fn check_cid(loaded: &[(Vec<u8>, Vec<u8>)], copy: &Path) -> Result<(), String> {
    match loaded
        .iter()
        .find(|(_, path)| path.as_slice() != copy.to_string_lossy().as_bytes())
    {
        Some((name, _)) => Err(format!(
            "CID-шрифт /{} gs подставил не из копии кеша",
            String::from_utf8_lossy(name)
        )),
        None => Ok(()),
    }
}

/// Строка `Loading font X (or substitute) from P` (или `Loading font X from P`):
/// имя и путь.
pub fn loading(line: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let rest = line.strip_prefix(b"Loading font ")?;
    let rest = rest.strip_suffix(b"\r").unwrap_or(rest);
    let (name, path) =
        split_last(rest, b" (or substitute) from ").or_else(|| split_last(rest, b" from "))?;
    Some((name.to_vec(), path.to_vec()))
}

fn split_last<'a>(text: &'a [u8], sep: &[u8]) -> Option<(&'a [u8], &'a [u8])> {
    let at = text.windows(sep.len()).rposition(|w| w == sep)?;
    Some((text.get(..at)?, text.get(at + sep.len()..)?))
}

/// Проверка выхода gs: каждая загрузка имени карты — из её копии. `Err` — имя первой
/// загрузки не из копии (без пути: в пути бывает поставка gs).
pub fn check(loaded: &[(Vec<u8>, Vec<u8>)], named: &[(&str, PathBuf)]) -> Result<(), String> {
    for (name, path) in loaded {
        let Some((_, want)) = named.iter().find(|(n, _)| n.as_bytes() == name.as_slice()) else {
            continue;
        };
        if path.as_slice() != want.to_string_lossy().as_bytes() {
            return Err(format!(
                "шрифт карты /{} gs взял не из копии кеша",
                String::from_utf8_lossy(name)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Каждое имя карты — к своему файлу; файлов 12, все в карте.
    #[test]
    fn every_name_has_a_file() {
        let lines = FONTMAP
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .count();
        assert_eq!(entries().len(), lines);
        for (file, _) in FILES {
            assert!(entries().iter().any(|e| e.file == file), "{file}");
        }
        assert!(entries().iter().any(|e| e.name == "Helvetica"));
    }

    /// Копии и карта: суммы, синтаксис Fontmap, испорченная копия пишется заново;
    /// ключ не зависит от корня кеша.
    #[test]
    fn prepare_copies_and_map() {
        let root = std::env::temp_dir().join(format!("gsref-fonts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (map, named) = prepare(&root).unwrap();
        let text = fs::read_to_string(&map).unwrap();
        assert!(
            text.lines()
                .skip(1)
                .all(|l| l.starts_with('/') && l.ends_with(") ;"))
        );
        assert_eq!(named.len(), entries().len());
        let (_, helvetica) = named.iter().find(|(n, _)| *n == "Helvetica").unwrap();
        fs::write(helvetica, b"broken").unwrap();
        let (again, named2) = prepare(&root).unwrap();
        assert_eq!(again, map);
        assert_eq!(named2, named);
        let bytes = fs::read(helvetica).unwrap();
        assert_eq!(
            hex(&sha256(&bytes)),
            helvetica.file_stem().unwrap().to_string_lossy()
        );
        assert_eq!(key().len(), 64);
        fs::remove_dir_all(&root).unwrap();
    }

    /// Символьные шрифты (бриф S1-74, Р6): без них карта и путь прежние; с ними — карта
    /// `fontmap-<sha256 текста>.map` рядом, прежняя не тронута; копия — `<sha256>.pfa` с
    /// суммой, испорченная пишется заново; строка `Loading font Symbol` проверяется по
    /// копии.
    #[test]
    fn symbolic_copies_and_map() {
        let root = std::env::temp_dir().join(format!("gsref-fonts-sym-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (plain, plain_named) = prepare(&root).unwrap();
        let plain_text = fs::read_to_string(&plain).unwrap();
        let short: String = key().chars().take(16).collect();
        assert_eq!(
            plain,
            root.join("fonts").join(format!("fontmap-{short}.map"))
        );
        assert_eq!(
            prepare_with(&root, &[]).unwrap(),
            (plain.clone(), plain_named.clone())
        );

        let font = SymbolFont::new("Symbol", Arc::from(&b"%!PS-AdobeFont-1.0: X"[..]));
        let (map, named) = prepare_with(&root, std::slice::from_ref(&font)).unwrap();
        let text = fs::read_to_string(&map).unwrap();
        assert_ne!(map, plain);
        assert_eq!(
            map.file_name().unwrap().to_string_lossy(),
            format!("fontmap-{}.map", hex(&sha256(text.as_bytes())))
        );
        assert_eq!(fs::read_to_string(&plain).unwrap(), plain_text);
        let copy = root
            .join("fonts")
            .join(format!("{}.pfa", hex(&font.sha256())));
        assert!(text.starts_with(&plain_text));
        assert!(text.ends_with(&format!("/Symbol {} ;\n", ps_string(&copy))));
        assert_eq!(named[..plain_named.len()], plain_named[..]);
        assert_eq!(named[plain_named.len()..], [("Symbol", copy.clone())]);

        fs::write(&copy, b"broken").unwrap();
        assert_eq!(
            prepare_with(&root, std::slice::from_ref(&font)).unwrap().0,
            map
        );
        assert_eq!(fs::read(&copy).unwrap(), b"%!PS-AdobeFont-1.0: X");

        let ours = vec![(
            b"Symbol".to_vec(),
            copy.to_string_lossy().as_bytes().to_vec(),
        )];
        assert!(check(&ours, &named).is_ok());
        let theirs = vec![(b"Symbol".to_vec(), b"/gs/Resource/Font/S".to_vec())];
        assert!(check(&theirs, &named).is_err());
        assert!(check(&theirs, &plain_named).is_ok());
        fs::remove_dir_all(&root).unwrap();
    }

    /// Потоки одного процесса готовят пустой кеш одновременно: у каждого свой временный
    /// файл, все получают одну карту.
    #[test]
    fn prepare_in_parallel() {
        let root = std::env::temp_dir().join(format!("gsref-fonts-par-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let results: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8).map(|_| scope.spawn(|| prepare(&root))).collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let first = results[0].as_ref().unwrap().clone();
        for result in &results {
            assert_eq!(result.as_ref().unwrap(), &first);
        }
        fs::remove_dir_all(&root).unwrap();
    }

    /// Строки `Loading font`: имя и путь; загрузка имени карты не из копии — отказ,
    /// имя не из карты не проверяется.
    #[test]
    fn loading_lines() {
        assert_eq!(
            loading(b"Loading font Helvetica (or substitute) from /c/fonts/a.ttf"),
            Some((b"Helvetica".to_vec(), b"/c/fonts/a.ttf".to_vec()))
        );
        assert_eq!(
            loading(b"Loading font Arial,Bold from /x y/b.ttf"),
            Some((b"Arial,Bold".to_vec(), b"/x y/b.ttf".to_vec()))
        );
        assert_eq!(loading(b"Loading NimbusSans font from x"), None);
        let named = vec![("Helvetica", PathBuf::from("/c/fonts/a.ttf"))];
        let ours = vec![(b"Helvetica".to_vec(), b"/c/fonts/a.ttf".to_vec())];
        assert!(check(&ours, &named).is_ok());
        let theirs = vec![(b"Helvetica".to_vec(), b"/elsewhere/h.ttf".to_vec())];
        assert!(check(&theirs, &named).is_err());
        let other = vec![(b"FooBar".to_vec(), b"/elsewhere/f.ttf".to_vec())];
        assert!(check(&other, &named).is_ok());
    }

    /// Подстановка CID (бриф S1-41, Р8): строки `Loading CIDFont … substitute from P` —
    /// имя и путь; любая подстановка не из копии — отказ; копия — `<sha256>.ttf` с
    /// суммой, испорченная пишется заново; равенство шрифтов — по сумме.
    #[test]
    fn cid_substitute_copy_and_lines() {
        assert_eq!(
            loading_cid(b"Loading CIDFont SimHei substitute from /c/fonts/c.ttf\r"),
            Some((b"SimHei".to_vec(), b"/c/fonts/c.ttf".to_vec()))
        );
        assert_eq!(
            loading_cid(b"Loading font SimHei (or substitute) from x"),
            None
        );
        assert_eq!(loading(b"Loading CIDFont SimHei substitute from x"), None);
        let copy = PathBuf::from("/c/fonts/c.ttf");
        let ours = vec![
            (b"SimHei".to_vec(), b"/c/fonts/c.ttf".to_vec()),
            (b"Gulim".to_vec(), b"/c/fonts/c.ttf".to_vec()),
        ];
        assert!(check_cid(&ours, &copy).is_ok());
        assert!(check_cid(&[], &copy).is_ok());
        let mut theirs = ours.clone();
        theirs.push((b"Gulim".to_vec(), b"/gs/DroidSansFallback.ttf".to_vec()));
        assert!(check_cid(&theirs, &copy).is_err());

        let root = std::env::temp_dir().join(format!("gsref-fonts-cid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let font = CidFont::new(Arc::from(&b"ttf bytes"[..]));
        let path = prepare_cid(&root, &font).unwrap();
        assert_eq!(
            path,
            root.join("fonts")
                .join(format!("{}.ttf", hex(&font.sha256())))
        );
        fs::write(&path, b"broken").unwrap();
        assert_eq!(prepare_cid(&root, &font).unwrap(), path);
        assert_eq!(fs::read(&path).unwrap(), b"ttf bytes");
        assert_eq!(font, CidFont::new(Arc::from(&b"ttf bytes"[..])));
        assert_ne!(font, CidFont::new(Arc::from(&b"other"[..])));
        fs::remove_dir_all(&root).unwrap();
    }
}
