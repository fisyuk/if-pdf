//! Манифест эталонной сборки Ghostscript (бриф, Р3). `brew` не вызывается.
//!
//! Хешируемая часть — строки `bin`, `lib`, `share` по порядку байтов; её sha256 —
//! хеш манифеста. Пути — от корня `Cellar`, поэтому тот же код считает манифест и по
//! кегам, распакованным в другую папку (`manifest_in_cellar`, проверка A9).
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use crate::{Error, hex, sha256};

/// Версия эталонного gs (DECISIONS, «Эталонная сборка…»).
pub const GS_VERSION: &str = "10.08.0";
/// Путь gs по умолчанию.
pub const DEFAULT_GS: &str = "/opt/homebrew/bin/gs";
/// `Cellar` установки Homebrew.
const LIVE_CELLAR: &str = "/opt/homebrew/Cellar";
/// Ожидаемый манифест из git. Смена файла — только решением Ильи.
pub const EXPECTED: &str = include_str!("../manifest.txt");
/// Путь `manifest.txt` в исходниках (для `gsref manifest --write`).
pub const EXPECTED_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/manifest.txt");

/// Библиотеки, которые хешируются: так в DECISIONS («Эталонная сборка…»).
pub const HASHED_LIBS: [&str; 7] = [
    "freetype",
    "little-cms2",
    "jpeg-turbo",
    "openjpeg",
    "jbig2dec",
    "libpng",
    "libtiff",
];
/// Библиотеки без хеша: на пиксели эталона не влияют (`fontconfig` — при
/// `-dNONATIVEFONTMAP`, З5; остальные — OCR и прочее, З6).
pub const IGNORED_LIBS: [&str; 5] = [
    "fontconfig",
    "libidn",
    "tesseract",
    "leptonica",
    "libarchive",
];

/// Подсказка при расхождении манифеста: шаги восстановления (FACTS, бриф Р12).
pub const RESTORE_HINT: &str = "\
Эталонная сборка gs изменилась. Восстановление — docs/FACTS.md, «Восстановление эталонной \
сборки Ghostscript» (бриф S1-13, Р12):
  основной путь — архивы кегов corpus-private/brew-kegs/ основной копии:
    1) shasum -a 256 -c SHA256SUMS в папке кегов;
    2) для формулы, у которой при той же версии разошлись файлы или пропал кег:
       rm -rf /opt/homebrew/Cellar/<формула>/<версия>, затем
       tar -xpf <папка кегов>/<формула>-<версия>.tar -C /opt/homebrew/Cellar;
    3) cargo xtask gsref manifest — код 0;
  запасной путь — бутылки corpus-private/brew-bottles/, если Homebrew поставил другую версию:
    shasum -a 256 -c SHA256SUMS; brew unpin <формула>;
    brew uninstall --ignore-dependencies <формула>;
    HOMEBREW_NO_AUTO_UPDATE=1 brew install <папка>/<формула>--<версия>.bottle.tar.gz;
    brew pin <формула>; cargo xtask gsref manifest.
Пропустить тесты с gs: PDFE_GSREF_SKIP=1.";

/// Манифест сборки.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Manifest {
    /// Хешируемая часть: строки `bin`, `lib`, `share` по порядку байтов.
    pub hashed: Vec<String>,
    /// Строки `ignored <формула>/<версия>` по порядку.
    pub ignored: Vec<String>,
    /// Строка `os <сборка macOS>`.
    pub os: Option<String>,
}

/// Итог сверки с ожидаемым манифестом.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Comparison {
    /// Ожидаемые хешируемые строки, которых нет.
    pub missing: Vec<String>,
    /// Хешируемые строки, которых не ждали.
    pub extra: Vec<String>,
    /// Расхождения `ignored` и `os`.
    pub warnings: Vec<String>,
}

impl Comparison {
    pub fn matches(&self) -> bool {
        self.missing.is_empty() && self.extra.is_empty()
    }
}

impl Manifest {
    /// Хеш манифеста: sha256 хешируемых строк, каждая с переводом строки.
    pub fn hash(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        for line in &self.hashed {
            hasher.update(line.as_bytes());
            hasher.update(b"\n");
        }
        hasher.finalize().into()
    }

    /// Первые 12 знаков хеша — имя папки кеша.
    pub fn short(&self) -> String {
        hex(&self.hash()).chars().take(12).collect()
    }

    /// Текст `manifest.txt`.
    pub fn text(&self) -> String {
        let mut text = String::from(
            "# Манифест эталонной сборки Ghostscript (бриф S1-13, Р3). Пишет `gsref manifest --write`.\n\
             # Смена файла — только решением Ильи. Хешируются строки bin, lib, share.\n",
        );
        for line in self.hashed.iter().chain(&self.ignored).chain(&self.os) {
            text.push_str(line);
            text.push('\n');
        }
        text
    }

    pub fn parse(text: &str) -> Result<Self, Error> {
        let mut manifest = Self::default();
        for line in text.lines() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match line.split(' ').next() {
                Some("bin" | "lib" | "share") => manifest.hashed.push(line.to_string()),
                Some("ignored") => manifest.ignored.push(line.to_string()),
                Some("os") => manifest.os = Some(line.to_string()),
                _ => return Err(Error::new("manifest", format!("строка манифеста «{line}»"))),
            }
        }
        manifest.hashed.sort();
        manifest.ignored.sort();
        Ok(manifest)
    }

    /// Сверка с ожидаемым: хешируемая часть — по строкам, `ignored` и `os` — предупреждения.
    pub fn compare(&self, expected: &Self) -> Comparison {
        let have: BTreeSet<&String> = self.hashed.iter().collect();
        let want: BTreeSet<&String> = expected.hashed.iter().collect();
        let mut warnings = Vec::new();
        if self.ignored != expected.ignored {
            warnings.push(format!(
                "библиотеки без хеша: ожидалось [{}], есть [{}]",
                expected.ignored.join("; "),
                self.ignored.join("; ")
            ));
        }
        if self.os != expected.os {
            warnings.push(format!(
                "сборка macOS: ожидалось «{}», есть «{}»",
                expected.os.as_deref().unwrap_or("—"),
                self.os.as_deref().unwrap_or("—")
            ));
        }
        Comparison {
            missing: want.difference(&have).map(|s| s.to_string()).collect(),
            extra: have.difference(&want).map(|s| s.to_string()).collect(),
            warnings,
        }
    }
}

/// Ожидаемый манифест из `manifest.txt`.
pub fn expected() -> Result<Manifest, Error> {
    Manifest::parse(EXPECTED)
}

fn fail(message: impl Into<String>) -> Error {
    Error::new("manifest", message)
}

/// Манифест установленной сборки по пути gs (`/opt/homebrew/bin/gs`).
pub fn manifest(gs: &Path) -> Result<Manifest, Error> {
    build(gs, None)
}

/// Манифест по кегам, распакованным в `cellar` (`<cellar>/<формула>/<версия>/…`):
/// зависимости `…/opt/<формула>/lib/<файл>` ищутся в `cellar`, а не в установке.
pub fn manifest_in_cellar(cellar: &Path) -> Result<Manifest, Error> {
    let cellar =
        fs::canonicalize(cellar).map_err(|e| fail(format!("{}: {e}", cellar.display())))?;
    let version = single_version(&cellar, "ghostscript")?;
    build(&version.join("bin").join("gs"), Some(&cellar))
}

/// Посчитать манифест и сверить с `manifest.txt`. Расхождение хешируемой части и любая
/// ошибка подсчёта — отказ с подсказкой восстановления. Возвращает манифест и
/// предупреждения (`ignored`, `os`).
pub fn verify(gs: &Path) -> Result<(Manifest, Vec<String>), Error> {
    let with_hint = |message: String| fail(format!("{message}\n\n{RESTORE_HINT}"));
    let actual = manifest(gs).map_err(|e| with_hint(e.message))?;
    let expected = expected().map_err(|e| with_hint(e.message))?;
    let comparison = actual.compare(&expected);
    if !comparison.matches() {
        let mut message = format!(
            "манифест gs {} не совпал с crates/gsref/manifest.txt:\n",
            gs.display()
        );
        for line in &comparison.missing {
            message.push_str(&format!("- {line}\n"));
        }
        for line in &comparison.extra {
            message.push_str(&format!("+ {line}\n"));
        }
        return Err(with_hint(message));
    }
    Ok((actual, comparison.warnings))
}

fn build(gs: &Path, cellar_override: Option<&Path>) -> Result<Manifest, Error> {
    if !cfg!(target_os = "macos") {
        return Err(fail("манифест считается только на macOS (бриф, Р1)"));
    }
    let version = capture(gs, &["--version"], true)?;
    if version.trim() != GS_VERSION {
        return Err(fail(format!(
            "gs --version: «{}», нужно {GS_VERSION}",
            version.trim()
        )));
    }
    let bin = fs::canonicalize(gs).map_err(|e| fail(format!("{}: {e}", gs.display())))?;
    let (cellar, keg) = keg_of(&bin)?;
    if let Some(expected) = cellar_override
        && expected != cellar
    {
        return Err(fail(format!(
            "gs {} не в {}",
            bin.display(),
            expected.display()
        )));
    }
    let mut hashed = Vec::new();
    let mut ignored = BTreeSet::new();
    hashed.push(format!(
        "bin {} {}",
        relative(&cellar, &bin)?,
        hex(&sha256(&read(&bin)?))
    ));

    let share = keg.join("share").join("ghostscript");
    if !share.is_dir() {
        return Err(fail(format!("нет {}", share.display())));
    }
    let (files, tree) = tree_hash(&share)?;
    hashed.push(format!(
        "share {} {files} {}",
        relative(&cellar, &share)?,
        hex(&tree)
    ));

    let listing = capture(
        Path::new("otool"),
        &[OsStr::new("-L"), bin.as_os_str()],
        false,
    )?;
    let mut dependencies = 0;
    for line in listing.lines().skip(1) {
        let Some((path, _)) = line.trim().split_once(" (") else {
            continue;
        };
        dependencies += 1;
        if path.starts_with("/usr/lib/") || path.starts_with("/System/") {
            continue;
        }
        let live = || fs::canonicalize(path).map_err(|e| fail(format!("{path}: {e}")));
        let resolved = match cellar_override {
            None => live()?,
            // Хешируемые библиотеки — только из распакованных кегов; библиотеки без хеша,
            // которых среди кегов нет, — из установки.
            Some(cellar) => match opt_formula(path) {
                Some(formula)
                    if !HASHED_LIBS.contains(&formula.as_str())
                        && !cellar.join(&formula).is_dir() =>
                {
                    live()?
                }
                _ => in_cellar(cellar, path)?,
            },
        };
        let rel = resolved
            .strip_prefix(&cellar)
            .or_else(|_| resolved.strip_prefix(LIVE_CELLAR))
            .map_err(|_| fail(format!("незнакомая зависимость вне Cellar: {path}")))?;
        let parts: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let [formula, version, lib, file @ ..] = parts.as_slice() else {
            return Err(fail(format!("незнакомая зависимость: {path}")));
        };
        if lib != "lib" || file.is_empty() {
            return Err(fail(format!("незнакомая зависимость: {path}")));
        }
        if HASHED_LIBS.contains(&formula.as_str()) {
            hashed.push(format!(
                "lib {formula}/{version} {} {}",
                file.join("/"),
                hex(&sha256(&read(&resolved)?))
            ));
        } else if IGNORED_LIBS.contains(&formula.as_str()) {
            ignored.insert(format!("ignored {formula}/{version}"));
        } else {
            return Err(fail(format!("незнакомая несистемная зависимость: {path}")));
        }
    }
    if dependencies == 0 {
        return Err(fail(format!("otool -L {} не дал списка", bin.display())));
    }
    let os = capture(Path::new("sw_vers"), &["-buildVersion"], false)?;
    hashed.sort();
    Ok(Manifest {
        hashed,
        ignored: ignored.into_iter().collect(),
        os: Some(format!("os {}", os.trim())),
    })
}

/// `<cellar>/<формула>/<версия>/bin/gs` → корень `Cellar` и кег.
fn keg_of(bin: &Path) -> Result<(PathBuf, PathBuf), Error> {
    let not_keg = || fail(format!("gs {} не в кеге Homebrew", bin.display()));
    let dir = bin.parent().ok_or_else(not_keg)?;
    if dir.file_name().is_none_or(|n| n != "bin") {
        return Err(not_keg());
    }
    let keg = dir.parent().ok_or_else(not_keg)?;
    let cellar = keg.parent().and_then(Path::parent).ok_or_else(not_keg)?;
    Ok((cellar.to_path_buf(), keg.to_path_buf()))
}

fn relative(cellar: &Path, path: &Path) -> Result<String, Error> {
    let rel = path
        .strip_prefix(cellar)
        .map_err(|_| fail(format!("{} вне {}", path.display(), cellar.display())))?;
    Ok(slash_path(rel))
}

fn slash_path(rel: &Path) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Единственная версия формулы в `cellar`.
fn single_version(cellar: &Path, formula: &str) -> Result<PathBuf, Error> {
    let dir = cellar.join(formula);
    let mut versions = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| fail(format!("{}: {e}", dir.display())))? {
        let entry = entry.map_err(|e| fail(e.to_string()))?;
        if !entry.file_name().to_string_lossy().starts_with('.') {
            versions.push(entry.path());
        }
    }
    match versions.as_slice() {
        [one] => Ok(one.clone()),
        _ => Err(fail(format!(
            "в {} не одна версия: {}",
            dir.display(),
            versions.len()
        ))),
    }
}

/// Формула и путь внутри `lib/` зависимости `…/opt/<формула>/lib/<файл>`.
fn opt_parts(path: &str) -> Option<(String, Vec<String>)> {
    let names: Vec<String> = Path::new(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let at = names
        .iter()
        .enumerate()
        .rev()
        .find(|(i, n)| *n == "opt" && names.get(i + 2).is_some_and(|l| l == "lib"))
        .map(|(i, _)| i)?;
    Some((names.get(at + 1)?.clone(), names.get(at + 3..)?.to_vec()))
}

fn opt_formula(path: &str) -> Option<String> {
    opt_parts(path).map(|(formula, _)| formula)
}

/// Зависимость `…/opt/<формула>/lib/<файл>` внутри распакованного `cellar`.
fn in_cellar(cellar: &Path, path: &str) -> Result<PathBuf, Error> {
    let (formula, rest) =
        opt_parts(path).ok_or_else(|| fail(format!("незнакомая зависимость: {path}")))?;
    let mut candidate = single_version(cellar, &formula)?.join("lib");
    candidate.extend(rest);
    let resolved =
        fs::canonicalize(&candidate).map_err(|e| fail(format!("{}: {e}", candidate.display())))?;
    if !resolved.starts_with(cellar) {
        return Err(fail(format!("{} ведёт вне {}", path, cellar.display())));
    }
    Ok(resolved)
}

fn read(path: &Path) -> Result<Vec<u8>, Error> {
    fs::read(path).map_err(|e| fail(format!("{}: {e}", path.display())))
}

/// sha256 дерева: пути файлов по порядку байтов и sha256 каждого; символьная ссылка —
/// её цель. Возвращает число записей и хеш.
pub fn tree_hash(root: &Path) -> Result<(usize, [u8; 32]), Error> {
    let mut entries = Vec::new();
    walk(root, root, &mut entries)?;
    entries.sort();
    let mut hasher = Sha256::new();
    for (path, digest) in &entries {
        hasher.update(path);
        hasher.update(b"\t");
        hasher.update(digest.as_bytes());
        hasher.update(b"\n");
    }
    Ok((entries.len(), hasher.finalize().into()))
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(Vec<u8>, String)>) -> Result<(), Error> {
    for entry in fs::read_dir(dir).map_err(|e| fail(format!("{}: {e}", dir.display())))? {
        let path = entry.map_err(|e| fail(e.to_string()))?.path();
        let meta =
            fs::symlink_metadata(&path).map_err(|e| fail(format!("{}: {e}", path.display())))?;
        let rel = path
            .strip_prefix(root)
            .map_err(|_| fail("путь вне дерева"))?;
        let mut key = Vec::new();
        for (k, component) in rel.components().enumerate() {
            if k > 0 {
                key.push(b'/');
            }
            key.extend_from_slice(component.as_os_str().as_encoded_bytes());
        }
        if meta.is_symlink() {
            let target = fs::read_link(&path).map_err(|e| fail(e.to_string()))?;
            out.push((key, format!("link {}", target.display())));
        } else if meta.is_dir() {
            walk(root, &path, out)?;
        } else {
            out.push((key, hex(&sha256(&read(&path)?))));
        }
    }
    Ok(())
}

/// Вывод команды. `clean` — пустое окружение, как у запуска gs.
fn capture(program: &Path, args: &[impl AsRef<OsStr>], clean: bool) -> Result<String, Error> {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null());
    if clean {
        command.env_clear().env("PATH", "/usr/bin:/bin");
    }
    let output = command
        .output()
        .map_err(|e| fail(format!("{}: {e}", program.display())))?;
    if !output.status.success() {
        return Err(fail(format!(
            "{} завершился с {}",
            program.display(),
            output.status
        )));
    }
    String::from_utf8(output.stdout)
        .map_err(|_| fail(format!("{}: вывод не UTF-8", program.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Версии `manifest.txt` равны строке DECISIONS 2026-11-27 «Эталонная сборка
    /// Ghostscript — Homebrew этой машины: `ghostscript` 10.08.0 … freetype 2.15.0,
    /// jpeg-turbo 3.2.1, libpng 1.6.59, libtiff 4.7.2, little-cms2 2.19.1, openjpeg
    /// 2.5.4_1; jbig2dec 0.20 …».
    #[test]
    fn expected_versions_follow_decisions() {
        let manifest = expected().unwrap();
        let mut versions: Vec<String> = manifest
            .hashed
            .iter()
            .filter_map(|line| {
                let mut words = line.split(' ');
                match (words.next(), words.next()) {
                    (Some("lib"), Some(version)) => Some(version.to_string()),
                    (Some("bin"), Some(path)) => {
                        Some(path.split('/').take(2).collect::<Vec<_>>().join("/"))
                    }
                    _ => None,
                }
            })
            .collect();
        versions.sort();
        assert_eq!(
            versions,
            [
                "freetype/2.15.0",
                "ghostscript/10.08.0",
                "jbig2dec/0.20",
                "jpeg-turbo/3.2.1",
                "libpng/1.6.59",
                "libtiff/4.7.2",
                "little-cms2/2.19.1",
                "openjpeg/2.5.4_1",
            ]
        );
        assert!(
            manifest
                .hashed
                .iter()
                .any(|l| l.starts_with("share ghostscript/10.08.0/"))
        );
        assert!(manifest.os.is_some());
    }

    #[test]
    fn comparison_separates_hashed_part() {
        let base = Manifest::parse("bin a 1\nlib b/1 x 2\nignored c/1\nos A\n").unwrap();
        let mut other = base.clone();
        other.os = Some("os B".into());
        other.ignored = vec!["ignored c/2".into()];
        let comparison = other.compare(&base);
        assert!(comparison.matches());
        assert_eq!(comparison.warnings.len(), 2);
        assert_eq!(base.hash(), other.hash());
        other.hashed[0] = "bin a 3".into();
        let comparison = other.compare(&base);
        assert!(!comparison.matches());
        assert_eq!(comparison.missing, ["bin a 1"]);
        assert_eq!(comparison.extra, ["bin a 3"]);
        assert_ne!(base.hash(), other.hash());
        assert_eq!(Manifest::parse(&base.text()).unwrap(), base);
        assert!(Manifest::parse("what 1\n").is_err());
    }
}
