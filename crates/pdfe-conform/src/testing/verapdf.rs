//! Обвязка veraPDF для тестов (бриф S1-53, Р7; бриф S1-60, «Сверка с veraPDF», пп. 1–3, 6).
//!
//! veraPDF — внешняя программа сверки (решение 2026-12-03), в зависимости движка не входит.
//! Сценарий — из `PDFE_VERAPDF`, Java даёт окружение. Сборка закреплена манифестом
//! `verapdf-manifest.txt`; смена — только решением Ильи. Вердикт — только из XML отчёта.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

/// Переменная с абсолютным путём сценария veraPDF.
pub const VAR: &str = "PDFE_VERAPDF";
/// `1` — отсутствие veraPDF не пропуск, а паника (CI и полный прогон посадки).
pub const REQUIRED_VAR: &str = "PDFE_VERAPDF_REQUIRED";
/// Манифест закреплённой сборки: `version`, `archive`, хеши jar относительно папки сценария.
pub const MANIFEST: &str = include_str!("verapdf-manifest.txt");

/// Профиль проверки — значение `--flavour`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Flavour {
    A1b,
    A2b,
    A3b,
    A1a,
    A2a,
    A2u,
    A3a,
    A3u,
}

impl Flavour {
    pub fn arg(self) -> &'static str {
        match self {
            Flavour::A1b => "1b",
            Flavour::A2b => "2b",
            Flavour::A3b => "3b",
            Flavour::A1a => "1a",
            Flavour::A2a => "2a",
            Flavour::A2u => "2u",
            Flavour::A3a => "3a",
            Flavour::A3u => "3u",
        }
    }
}

/// Правило отчёта veraPDF: пункт, номер теста, статус. Порядок `<rule>` в отчёте не важен.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Rule {
    pub clause: String,
    pub test: String,
    pub status: String,
}

/// Итог по файлу.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// Файл разобран: `isCompliant` и правила отчёта (по умолчанию — только нарушенные).
    Validated {
        compliant: bool,
        rules: BTreeSet<Rule>,
    },
    /// `taskException type="PARSE"` — ошибка разбора.
    ParseError,
    /// `PARSE` в папке, где зашифрованы все файлы (`batchSummary@encrypted`).
    Encrypted,
    /// `taskException` другого типа — значение `type` (нет атрибута — пустая строка):
    /// исключение veraPDF на одном файле не обрывает сверку папки.
    Exception(String),
}

impl Outcome {
    /// Нарушено ли правило `clause`-`test` (`status="failed"`).
    pub fn failed(&self, clause: &str, test: &str) -> bool {
        match self {
            Outcome::Validated { rules, .. } => rules
                .iter()
                .any(|rule| rule.clause == clause && rule.test == test && rule.status == "failed"),
            Outcome::ParseError | Outcome::Encrypted | Outcome::Exception(_) => false,
        }
    }
}

/// Итог вызова на папку.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Run {
    /// Код выхода veraPDF: 0, 1, 7 или 8.
    pub code: i32,
    /// Итог по имени файла папки.
    pub files: BTreeMap<String, Outcome>,
}

/// Проверенный сценарий veraPDF.
#[derive(Clone, Debug)]
pub struct VeraPdf {
    script: PathBuf,
}

static VERIFIED: OnceLock<()> = OnceLock::new();

/// `ETXTBSY`, "Text file busy": `exec` of a file that some process holds open for writing
/// (<https://man7.org/linux/man-pages/man2/execve.2.html>, ERRORS). A test's wrapper script
/// just written by one thread is still open for writing in a child that another thread forked
/// before its `exec`; the value 26 is the one Linux CI reported (bundle 22, "os error 26").
#[cfg(unix)]
const ETXTBSY: i32 = 26;
/// Spawn retries on [`ETXTBSY`], 50 ms apart: the forked child closes the descriptor at its
/// `exec`.
#[cfg(unix)]
const BUSY_RETRIES: u32 = 20;

impl VeraPdf {
    /// Сценарий из окружения. Нет `PDFE_VERAPDF` — `None` и строка в stderr (тест
    /// пропускается); при `PDFE_VERAPDF_REQUIRED=1` — паника. Сборка проверяется один раз на
    /// процесс.
    pub fn find() -> Option<VeraPdf> {
        VeraPdf::locate(std::env::var_os(VAR), std::env::var_os(REQUIRED_VAR))
    }

    /// [`VeraPdf::find`] по значениям переменных `PDFE_VERAPDF` и `PDFE_VERAPDF_REQUIRED`.
    pub fn locate(script: Option<OsString>, required: Option<OsString>) -> Option<VeraPdf> {
        let required = required.is_some_and(|value| value == "1");
        let Some(script) = script.filter(|script| !script.is_empty()) else {
            if required {
                panic!("veraPDF: {REQUIRED_VAR}=1, а {VAR} не задана");
            }
            eprintln!("veraPDF: {VAR} не задана — сверка пропущена");
            return None;
        };
        let script = PathBuf::from(script);
        assert!(
            script.is_absolute(),
            "veraPDF: {VAR} — не абсолютный путь: {}",
            script.display()
        );
        VERIFIED.get_or_init(|| verify(&script));
        Some(VeraPdf { script })
    }

    /// Проверить папку `dir` профилем `flavour`: один вызов `--format xml -r <dir>`.
    ///
    /// В папке — только файлы `*.pdf` с именами без пробелов и `%^&|<>"`; зашифрованные —
    /// своей папкой. Код выхода не 0, 1, 7, 8 — паника. Печатает `veraPDF: сверено <n> файлов`.
    pub fn validate(&self, dir: &Path, flavour: Flavour) -> Run {
        let names = inputs(dir);
        let output = self
            .spawn(dir, flavour)
            .unwrap_or_else(|e| panic!("veraPDF: не запускается {}: {e}", self.script.display()));
        let stderr = String::from_utf8_lossy(&output.stderr);
        let Some(code) = output.status.code() else {
            panic!("veraPDF: прерван сигналом; stderr: {stderr}");
        };
        assert!(
            matches!(code, 0 | 1 | 7 | 8),
            "veraPDF: код выхода {code} на {}; stderr: {stderr}",
            dir.display()
        );
        let xml = String::from_utf8(output.stdout)
            .unwrap_or_else(|e| panic!("veraPDF: отчёт не UTF-8: {e}"));
        let files = report(&xml, &names);
        println!("veraPDF: сверено {} файлов", files.len());
        Run { code, files }
    }

    /// One veraPDF run on `dir`; on Unix a spawn refused with [`ETXTBSY`] is retried
    /// [`BUSY_RETRIES`] times.
    fn spawn(&self, dir: &Path, flavour: Flavour) -> std::io::Result<std::process::Output> {
        let run = || {
            Command::new(&self.script)
                .args(["--flavour", flavour.arg(), "--format", "xml", "-r"])
                .arg(dir)
                .output()
        };
        #[cfg(unix)]
        for _ in 0..BUSY_RETRIES {
            match run() {
                Err(e) if e.raw_os_error() == Some(ETXTBSY) => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                other => return other,
            }
        }
        run()
    }
}

/// Имена файлов папки сверки: только `*.pdf` (`-r` берёт только их), без вложенных папок,
/// пробелов и `%^&|<>"` (на Windows сценарий — `.bat`).
fn inputs(dir: &Path) -> Vec<String> {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|e| panic!("veraPDF: папка {}: {e}", dir.display()));
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("veraPDF: папка {}: {e}", dir.display()));
        let name = entry.file_name().into_string().unwrap_or_else(|name| {
            panic!("veraPDF: имя не UTF-8: {name:?}");
        });
        let is_file = entry
            .file_type()
            .map(|kind| kind.is_file())
            .unwrap_or(false);
        assert!(
            is_file
                && name.ends_with(".pdf")
                && !name.contains([' ', '%', '^', '&', '|', '<', '>', '"']),
            "veraPDF: в папке сверки — только файлы *.pdf без пробелов и %^&|<>\": {name:?}"
        );
        names.push(name);
    }
    assert!(
        !names.is_empty(),
        "veraPDF: в папке {} нет PDF",
        dir.display()
    );
    names.sort();
    names
}

/// Разобрать XML отчёта veraPDF о папке с файлами `names`.
///
/// `<job>` сопоставляется файлу по имени; входной файл без своего `<job>`, `<job>` чужого
/// файла — паника; исключение не `PARSE` — [`Outcome::Exception`]. Все файлы с `PARSE` и
/// `batchSummary@encrypted`, равным числу файлов, — `Encrypted`; иное число зашифрованных
/// — паника (своей папкой).
pub fn report(xml: &str, names: &[String]) -> BTreeMap<String, Outcome> {
    let document =
        roxmltree::Document::parse(xml).unwrap_or_else(|e| panic!("veraPDF: отчёт не XML: {e}"));
    let root = document.root_element();
    assert!(
        root.has_tag_name("report"),
        "veraPDF: корень отчёта — {:?}",
        root.tag_name().name()
    );
    let mut files = BTreeMap::new();
    let jobs = child(root, "jobs")
        .into_iter()
        .flat_map(|jobs| jobs.children().filter(|node| node.has_tag_name("job")));
    for job in jobs {
        let path = child(job, "item")
            .and_then(|item| child(item, "name"))
            .and_then(|name| name.text())
            .unwrap_or_else(|| panic!("veraPDF: <job> без имени файла"));
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
        assert!(
            names.contains(&name),
            "veraPDF: <job> чужого файла {path:?}"
        );
        let outcome = if let Some(validation) = child(job, "validationReport") {
            let compliant = match validation.attribute("isCompliant") {
                Some("true") => true,
                Some("false") => false,
                other => panic!("veraPDF: isCompliant = {other:?} у {name}"),
            };
            let rules = validation
                .descendants()
                .filter(|node| node.has_tag_name("rule"))
                .map(|rule| {
                    let attribute = |key: &str| {
                        rule.attribute(key)
                            .unwrap_or_else(|| panic!("veraPDF: <rule> без {key} у {name}"))
                            .to_owned()
                    };
                    Rule {
                        clause: attribute("clause"),
                        test: attribute("testNumber"),
                        status: attribute("status"),
                    }
                })
                .collect();
            Outcome::Validated { compliant, rules }
        } else if let Some(exception) = child(job, "taskException") {
            match exception.attribute("type") {
                Some("PARSE") => Outcome::ParseError,
                other => Outcome::Exception(other.unwrap_or_default().to_owned()),
            }
        } else {
            panic!("veraPDF: <job> {name} без validationReport и taskException");
        };
        assert!(
            files.insert(name.clone(), outcome).is_none(),
            "veraPDF: два <job> файла {name}"
        );
    }
    for name in names {
        assert!(files.contains_key(name), "veraPDF: нет <job> файла {name}");
    }
    let encrypted: usize = child(root, "batchSummary")
        .and_then(|summary| summary.attribute("encrypted"))
        .map(|count| {
            count
                .parse()
                .unwrap_or_else(|e| panic!("veraPDF: encrypted = {count:?}: {e}"))
        })
        .unwrap_or_else(|| panic!("veraPDF: нет batchSummary@encrypted"));
    if encrypted > 0 {
        assert!(
            encrypted == names.len()
                && files
                    .values()
                    .all(|outcome| *outcome == Outcome::ParseError),
            "veraPDF: зашифровано {encrypted} из {} файлов — зашифрованные кладутся своей папкой",
            names.len()
        );
        for outcome in files.values_mut() {
            *outcome = Outcome::Encrypted;
        }
    }
    files
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(name))
}

/// Проверка сборки: первая строка `--version` и хеши jar из манифеста.
fn verify(script: &Path) {
    let output = Command::new(script)
        .arg("--version")
        .output()
        .unwrap_or_else(|e| panic!("veraPDF: не запускается {}: {e}", script.display()));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.lines().next().unwrap_or("").trim_end_matches('\r');
    assert!(
        first.starts_with("veraPDF "),
        "veraPDF: нет Java — первая строка `--version`: {first:?}; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut version = None;
    let mut jars = Vec::new();
    for line in MANIFEST.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once(' ') {
            Some(("version", value)) => version = Some(value),
            Some(("archive", _)) => {}
            Some((jar, hash)) if jar.ends_with(".jar") => jars.push((jar, hash)),
            _ => panic!("veraPDF: строка манифеста {line:?}"),
        }
    }
    let version = version.unwrap_or_else(|| panic!("veraPDF: в манифесте нет version"));
    assert!(
        first == format!("veraPDF {version}"),
        "veraPDF не той сборки; смена — решением Ильи: `--version` даёт {first:?}, манифест — {version}"
    );
    assert!(!jars.is_empty(), "veraPDF: в манифесте нет jar");
    let dir = script
        .parent()
        .unwrap_or_else(|| panic!("veraPDF: у {} нет папки", script.display()));
    for (jar, hash) in jars {
        let path = jar
            .split('/')
            .fold(dir.to_path_buf(), |path, part| path.join(part));
        let bytes = fs::read(&path).unwrap_or_else(|e| panic!("veraPDF: {}: {e}", path.display()));
        let actual: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert!(
            actual == hash,
            "veraPDF не той сборки; смена — решением Ильи: SHA-256 {jar} = {actual}, манифест — {hash}"
        );
    }
}
