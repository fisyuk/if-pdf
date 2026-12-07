//! Запуск gs и разбор его вывода (бриф, Р2, Р5).
//!
//! Окружение — пустое, кроме `PATH=/usr/bin:/bin` и `TMPDIR`: `GS_OPTIONS`, `GS_LIB`,
//! `GS_FONTPATH`, `GS_DEVICE` меняют работу gs (документация, «Summary of environment
//! variables»; З5). stdout и stderr идут в файлы, не в каналы: иначе вывод больше 64 КБ
//! подвесит gs. Из вывода сохраняются только код и флаг жалобы: в тексте бывает
//! `Producer` (З4).
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::inks;
use crate::{Error, Recipe};

/// Служебные строки gs: не говорят о файле. Образец — `SERVICE` стенда S1-10
/// (`crates/ifpdf-cos/examples/gs_stand.rs`); из строк `GPL Ghostscript` служебна только
/// шапка `GPL Ghostscript <версия> (<дата>)` — см. [`is_service`].
///
/// `libpng warning: keyword truncated` (бриф S1-21, Р13): `png16m` пишет путь
/// `-sOutputICCProfile` ключевым словом `iCCP`, libpng режет его до 79 байт и
/// предупреждает. Строка — о длине пути профиля рецепта, а не о файле; без неё флаг
/// жалобы `png16m` с профилями зависел бы от папки (замер З4, `measurements.md`).
pub const SERVICE: [&str; 9] = [
    "Copyright (C)",
    "This software is supplied",
    "see the file COPYING",
    "Processing pages",
    "Page ",
    "Loading ",
    "Querying ",
    "Can't find (or can't open) font",
    "libpng warning: keyword truncated",
];

/// Страница за пределом числа страниц (З4): код 0, файлов нет.
const BEYOND: &str = "Requested FirstPage is greater than the number of pages";

/// Предел плашек gs: остальные уходят в CMYK (З1, З3).
const MAX_SPOTS: &str = "Max spot colorants reached";

/// Строки отказа: страница не нарисована или нарисована не вся.
const FAILURES: [&str; 4] = [
    "Error: /",
    "Could not open the file",
    "Page drawing error occurred",
    "Couldn't initialise file",
];

/// Что сказал gs.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Said {
    /// Имена плашек из `%%SeparationColor` по порядку.
    pub spots: Vec<Vec<u8>>,
    /// Числа `%%SeparationColor` (frac 0…32760) в порядке `spots`; у нечитаемой записи —
    /// нули и флаг `bad_colors`.
    pub colors: Vec<[u16; 4]>,
    /// Число `%%SeparationColor` больше 32 760: вывод gs нечитаем (`gs.unreadable`).
    pub bad_colors: bool,
    /// `Max spot colorants reached`.
    pub max_spots: bool,
    /// Строка отказа.
    pub failure: bool,
    /// `Requested FirstPage is greater than the number of pages`.
    pub beyond: bool,
    /// Непустая строка сверх служебных и `%%SeparationColor`.
    pub complaint: bool,
    /// Строки `Loading font X … from P`: имя и путь (бриф S1-18, Р13). Только в
    /// памяти прогона: в кеш не пишутся.
    pub loaded: Vec<(Vec<u8>, Vec<u8>)>,
    /// Строки `Loading CIDFont X substitute from P`: имя и путь (бриф S1-41, Р8). Только в
    /// памяти прогона.
    pub cid_loaded: Vec<(Vec<u8>, Vec<u8>)>,
}

/// Разбор вывода gs (Р5). Сначала из вывода вырезаются записи `%%SeparationColor`
/// (в имени бывают `"` и перевод строки, З1), затем каждая строка ищется на подстроки
/// отказа — до отсечения служебных. Остальные непустые строки, кроме служебных, ставят
/// флаг жалобы; сообщения с префиксом `GPL Ghostscript <версия>:` — тоже жалоба
/// (ревью диффа, решение координатора 4).
pub fn parse(stdout: &[u8], stderr: &[u8]) -> Said {
    let mut said = Said::default();
    for stream in [stdout, stderr] {
        for (name, numbers) in inks::separation_records(stream) {
            said.spots.push(name);
            said.colors.push(numbers.unwrap_or_default());
            said.bad_colors |= numbers.is_none();
        }
        let mut rest = Vec::with_capacity(stream.len());
        let mut at = 0;
        for (start, end) in inks::separation_spans(stream) {
            rest.extend_from_slice(stream.get(at..start).unwrap_or_default());
            at = end;
        }
        rest.extend_from_slice(stream.get(at..).unwrap_or_default());
        for line in rest.split(|&b| b == b'\n') {
            if contains(line, MAX_SPOTS.as_bytes()) {
                said.max_spots = true;
            }
            if FAILURES.iter().any(|f| contains(line, f.as_bytes())) {
                said.failure = true;
            }
            if contains(line, BEYOND.as_bytes()) {
                said.beyond = true;
            }
            if let Some(load) = crate::fonts::loading(line) {
                said.loaded.push(load);
            }
            if let Some(load) = crate::fonts::loading_cid(line) {
                said.cid_loaded.push(load);
            }
            if line.trim_ascii().is_empty() || is_service(line) {
                continue;
            }
            said.complaint = true;
        }
    }
    said
}

/// Дождаться процесса, запущенного в `started`, не дольше `timeout`. `None` — таймаут:
/// процесс убит.
pub fn wait(
    child: &mut Child,
    started: Instant,
    timeout: Duration,
) -> std::io::Result<Option<ExitStatus>> {
    let mut pause = Duration::from_millis(2);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    }
}

/// Служебная строка: шапка `GPL Ghostscript <версия> (` или префикс из `SERVICE`.
pub fn is_service(line: &[u8]) -> bool {
    if let Some(rest) = line.strip_prefix(b"GPL Ghostscript ") {
        let version = rest.iter().take_while(|&&b| b != b' ').count();
        return rest
            .get(version..)
            .is_some_and(|tail| tail.starts_with(b" ("));
    }
    SERVICE
        .iter()
        .any(|prefix| line.starts_with(prefix.as_bytes()))
}

/// Итог «нет эталона» по концу gs и составу выхода: код и устойчив ли он (кешируется).
/// `None` — файлы есть, их читает вызывающий. Пустой выход — `gs.nopage` только при
/// строке `Requested FirstPage…`, иначе `gs.error` (ревью диффа, решение координатора 6).
pub fn refusal(exit: Exit, said: &Said, no_files: bool) -> Option<(&'static str, bool)> {
    match exit {
        Exit::Timeout => Some(("gs.timeout", false)),
        Exit::Memory => Some(("gs.memory", false)),
        Exit::Signal => Some(("gs.signal", false)),
        Exit::Code(_) if said.max_spots => Some(("gs.spots", true)),
        Exit::Code(code) if code != 0 => Some(("gs.exit", true)),
        Exit::Code(_) if said.failure => Some(("gs.error", false)),
        Exit::Code(_) if said.bad_colors => Some(("gs.unreadable", false)),
        Exit::Code(_) if no_files && said.beyond => Some(("gs.nopage", true)),
        Exit::Code(_) if no_files => Some(("gs.error", false)),
        Exit::Code(_) => None,
    }
}

fn contains(line: &[u8], needle: &[u8]) -> bool {
    line.windows(needle.len()).any(|w| w == needle)
}

/// Как закончился gs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exit {
    Code(i32),
    Signal,
    Timeout,
    /// Снят сторожем: RSS больше бюджета (бриф S1-36, Р8 (в)).
    Memory,
}

/// Итог запуска.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Run {
    pub exit: Exit,
    pub said: Said,
    pub elapsed: Duration,
    /// Наибольший замеренный RSS gs, байт (опрос `ps`; 0 — не замерен).
    pub peak: u64,
}

/// Сторож gs (бриф S1-36, Р8 (в)): бюджет RSS и папка файлов PID.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Watch {
    /// Бюджет RSS процесса gs, байт: выше — снять, итог `gs.memory`.
    pub memory: u64,
    /// Папка файлов PID (`<корень кеша>/gs-pids`); `None` — без файла.
    pub pids: Option<PathBuf>,
}

impl Default for Watch {
    fn default() -> Self {
        Self {
            memory: u64::MAX,
            pids: None,
        }
    }
}

/// Как закончился процесс под сторожем.
pub enum Ended {
    Status(ExitStatus),
    Timeout,
    Memory,
}

/// Опрос RSS сторожем.
const POLL: Duration = Duration::from_millis(250);

/// RSS процесса, байт (`ps -o rss=`, КиБ); `None` — процесса нет.
pub fn rss(pid: u32) -> Option<u64> {
    let out = ps(&["-o", "rss=", "-p", &pid.to_string()])?;
    out.trim().parse::<u64>().ok().map(|kib| kib * 1024)
}

/// Время старта и имя процесса (`ps -o lstart=,comm=`): по ним файл PID узнаёт свой
/// процесс (номер PID переиспользуется; ревью-2 М2). `None` — процесса нет.
pub fn identity(pid: u32) -> Option<String> {
    ps(&["-o", "lstart=,comm=", "-p", &pid.to_string()])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn ps(args: &[&str]) -> Option<String> {
    let out = Command::new("/bin/ps")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Дождаться процесса не дольше `timeout`, снимая его при RSS больше `memory` (опрос `ps`
/// раз в [`POLL`]). Второе — наибольший замеренный RSS.
pub fn wait_watched(
    child: &mut Child,
    started: Instant,
    timeout: Duration,
    memory: u64,
) -> std::io::Result<(Ended, u64)> {
    let mut pause = Duration::from_millis(2);
    let mut peak = 0u64;
    let mut polled = started;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((Ended::Status(status), peak));
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Ok((Ended::Timeout, peak));
        }
        if polled.elapsed() >= POLL || peak == 0 {
            polled = Instant::now();
            let now = rss(child.id()).unwrap_or(0);
            peak = peak.max(now);
            if now > memory {
                let _ = child.kill();
                let _ = child.wait();
                return Ok((Ended::Memory, peak));
            }
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    }
}

/// Файл PID процесса gs: `<папка>/<pid стенда>-<pid gs>.pid` — строки `gs <pid>\t<время
/// старта и имя>` и `stand <pid>\t<…>`. Удаляется, когда gs закончился.
struct PidFile(Option<PathBuf>);

impl PidFile {
    fn new(dir: Option<&Path>, pid: u32) -> Self {
        let Some(dir) = dir else { return Self(None) };
        let own = std::process::id();
        let (Some(gs), Some(stand)) = (identity(pid), identity(own)) else {
            return Self(None);
        };
        let path = dir.join(format!("{own}-{pid}.pid"));
        let text = format!("gs {pid}\t{gs}\nstand {own}\t{stand}\n");
        match fs::create_dir_all(dir).and_then(|()| fs::write(&path, text)) {
            Ok(()) => Self(Some(path)),
            Err(_) => Self(None),
        }
    }
}

impl Drop for PidFile {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

/// Снять процессы gs, оставшиеся от прошлых прогонов (сирота после смерти сессии; бриф
/// S1-36, Р8 (в)): по файлам PID в `dir`, только если имя и время старта gs совпали, а
/// стенд, записавший файл, уже не тот (живой стенд свой gs ждёт сам). Итог — снятых.
pub fn reap(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut killed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "pid") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap_or_default();
        let line = |who: &str| -> Option<(u32, String)> {
            let rest = text.lines().find_map(|l| l.strip_prefix(who))?;
            let (pid, id) = rest.trim_start().split_once('\t')?;
            Some((pid.parse().ok()?, id.to_string()))
        };
        let (Some((gs, gs_ident)), Some((stand, stand_id))) = (line("gs "), line("stand ")) else {
            let _ = fs::remove_file(&path);
            continue;
        };
        if identity(stand).as_deref() == Some(stand_id.as_str()) {
            continue;
        }
        if identity(gs).as_deref() == Some(gs_ident.as_str()) {
            let done = Command::new("/bin/kill")
                .args(["-KILL", &gs.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            killed += usize::from(done);
        }
        let _ = fs::remove_file(&path);
    }
    killed
}

/// Шрифты запуска gs: файл карты (`-sFONTMAP`) и TTF подстановки CID у двойника
/// (`-sCIDFSubstFont`, бриф S1-41, Р8) — пути копий кеша.
#[derive(Clone, Copy, Debug, Default)]
pub struct FontPaths<'a> {
    pub map: Option<&'a Path>,
    pub cid: Option<&'a Path>,
}

/// Запустить gs на одной странице. Выход — в `out/p%d.<ext>`, журналы и `TMPDIR` —
/// в `log/`; журналы читает и разбирает эта функция, папку `log/` удаляет вызывающий.
#[allow(clippy::too_many_arguments)]
pub fn run(
    gs: &Path,
    input: &Path,
    page: u32,
    recipe: &Recipe,
    fonts: FontPaths<'_>,
    out: &Path,
    log: &Path,
    timeout: Duration,
    watch: &Watch,
) -> Result<Run, Error> {
    let io = |what: &str, e: std::io::Error| Error::new("gs", format!("{what}: {e}"));
    let stdout_path = log.join("stdout");
    let stderr_path = log.join("stderr");
    let stdout = File::create(&stdout_path).map_err(|e| io("журнал gs", e))?;
    let stderr = File::create(&stderr_path).map_err(|e| io("журнал gs", e))?;
    let output = out.join(format!("p%d.{}", recipe.device.extension()));
    let mut command = Command::new(gs);
    command
        .args(recipe.gs_args())
        .args(fonts.map.map(|map| format!("-sFONTMAP={}", map.display())))
        .args(
            fonts
                .cid
                .map(|cid| format!("-sCIDFSubstFont={}", cid.display())),
        )
        .arg(format!("-dFirstPage={page}"))
        .arg(format!("-dLastPage={page}"))
        .arg(format!("-sOutputFile={}", output.display()))
        .arg(input)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", log)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr);
    let started = Instant::now();
    let mut child = command
        .spawn()
        .map_err(|e| io(&format!("запуск {}", gs.display()), e))?;
    let pid_file = PidFile::new(watch.pids.as_deref(), child.id());
    let (ended, peak) = wait_watched(&mut child, started, timeout, watch.memory)
        .map_err(|e| io("ожидание gs", e))?;
    drop(pid_file);
    let exit = match ended {
        Ended::Status(status) => status.code().map_or(Exit::Signal, Exit::Code),
        Ended::Timeout => Exit::Timeout,
        Ended::Memory => Exit::Memory,
    };
    let elapsed = started.elapsed();
    let stdout = fs::read(&stdout_path).map_err(|e| io("журнал gs", e))?;
    let stderr = fs::read(&stderr_path).map_err(|e| io("журнал gs", e))?;
    Ok(Run {
        exit,
        said: parse(&stdout, &stderr),
        elapsed,
        peak,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_lines_and_complaints() {
        let banner = b"GPL Ghostscript 10.08.0 (2026-09-08)\nCopyright (C) 2026 Artifex Software, Inc.  All rights reserved.\n\
This software is supplied under the GNU AGPLv3 and comes with NO WARRANTY:\nsee the file COPYING for details.\n\
Processing pages 1 through 1.\nPage 1\nLoading font Helv (or substitute) from x\n";
        let clean = parse(
            banner,
            b"%%SeparationColor: \"Die\" 100% ink = 0 1 2 3 CMYK\n",
        );
        assert_eq!(
            clean,
            Said {
                spots: vec![b"Die".to_vec()],
                colors: vec![[0, 1, 2, 3]],
                loaded: vec![(b"Helv".to_vec(), b"x".to_vec())],
                ..Said::default()
            }
        );
        // Сводка о починке и `warning:` — только флаг.
        let repaired = parse(
            banner,
            b"   **** Error: something repaired\nwarning: ignoring zlib error\n",
        );
        assert!(repaired.complaint && !repaired.failure && !repaired.max_spots);
        // Строка отказа с префиксом `GPL Ghostscript <версия>:` — отказ и жалоба.
        let prefixed = parse(
            b"GPL Ghostscript 10.08.0: **** Could not open the file x\n",
            b"",
        );
        assert!(prefixed.failure);
        assert!(prefixed.complaint);
        let message = parse(b"GPL Ghostscript 10.08.0: Some warning\n", b"");
        assert!(message.complaint && !message.failure);
        assert!(is_service(b"GPL Ghostscript 10.08.0 (2026-09-08)"));
        assert!(!is_service(b"GPL Ghostscript 10.08.0: x"));
        assert!(!is_service(b"GPL Ghostscript"));
        let beyond = parse(
            b"",
            b"Requested FirstPage is greater than the number of pages in the file: 2\n",
        );
        assert!(beyond.beyond && beyond.complaint);
        let error = parse(b"", b"Error: /undefined in --runpdf--\n");
        assert!(error.failure && error.complaint);
        let spots = parse(b"", b"   **** Max spot colorants reached.\n");
        assert!(spots.max_spots && spots.complaint);
        // Имя плашки с переводом строки не даёт жалобы.
        let named = parse(
            b"",
            b"%%SeparationColor: \"a\nb\" 100% ink = 0 0 0 0 CMYK\n",
        );
        assert_eq!(named.spots, [b"a\nb".to_vec()]);
        assert!(!named.complaint);
        // Длинный путь профиля в `iCCP` у `png16m` — не жалоба; прочие строки libpng — да.
        assert!(!parse(b"", b"libpng warning: keyword truncated\n").complaint);
        assert!(parse(b"", b"libpng warning: iCCP: known incorrect sRGB profile\n").complaint);
    }

    /// Сторож (S1-36, Р8 (в)): процесс выше бюджета снят, пик замерен; файл PID сироты —
    /// процесс снят при совпадении имени и времени старта, а файл живого стенда не трогается.
    #[test]
    fn watchdog_and_orphans() {
        if !Path::new("/bin/ps").exists() || identity(std::process::id()).is_none() {
            eprintln!("пропуск: нет /bin/ps");
            return;
        }
        let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let started = Instant::now();
        let (ended, peak) = wait_watched(&mut child, started, Duration::from_secs(20), 1).unwrap();
        assert!(matches!(ended, Ended::Memory));
        assert!(peak > 1);
        assert!(started.elapsed() < Duration::from_secs(10));

        let dir = std::env::temp_dir().join(format!("gsref-pids-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut orphan = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let own = std::process::id();
        let orphan_pid = orphan.id();
        let gs_ident = identity(orphan_pid).unwrap();
        let stand_id = identity(own).unwrap();
        // Живой стенд — файл и процесс остаются.
        let live = dir.join("live.pid");
        let text = |stand: &str| format!("gs {orphan_pid}\t{gs_ident}\nstand {own}\t{stand}\n");
        fs::write(&live, text(&stand_id)).unwrap();
        assert_eq!(reap(&dir), 0);
        assert!(live.exists());
        assert!(orphan.try_wait().unwrap().is_none());
        // Стенд не тот (время старта другое) — сирота снят, файл удалён.
        fs::remove_file(&live).unwrap();
        fs::write(dir.join("dead.pid"), text("Thu Jan  1 00:00:00 1970 stand")).unwrap();
        // Имя или время gs не совпали — процесс не трогается.
        fs::write(
            dir.join("other.pid"),
            format!("gs {orphan_pid}\tчужой\nstand 1\tнет\n"),
        )
        .unwrap();
        assert_eq!(reap(&dir), 1);
        let status = orphan.wait().unwrap();
        assert!(!status.success());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refusal_codes() {
        let said = Said::default();
        // Число `%%SeparationColor` больше 32 760 — нечитаемо, не в кеш (ревью диффа S1-16,
        // п. 7).
        let over = parse(
            b"%%SeparationColor: \"Die\" 100% ink = 0 0 40000 0 CMYK\n",
            b"",
        );
        assert!(over.bad_colors);
        assert_eq!(over.spots, [b"Die".to_vec()]);
        assert_eq!(
            refusal(Exit::Code(0), &over, false),
            Some(("gs.unreadable", false))
        );
        let beyond = Said {
            beyond: true,
            ..Said::default()
        };
        assert_eq!(refusal(Exit::Code(0), &said, false), None);
        assert_eq!(
            refusal(Exit::Code(0), &beyond, true),
            Some(("gs.nopage", true))
        );
        // Пустой выход без строки о странице — не кешируемый `gs.error`.
        assert_eq!(
            refusal(Exit::Code(0), &said, true),
            Some(("gs.error", false))
        );
        assert_eq!(refusal(Exit::Code(1), &said, true), Some(("gs.exit", true)));
        assert_eq!(
            refusal(Exit::Timeout, &said, false),
            Some(("gs.timeout", false))
        );
        assert_eq!(
            refusal(Exit::Signal, &said, false),
            Some(("gs.signal", false))
        );
        // Снят сторожем памяти — не в кеш (S1-36, Р8 (в)).
        assert_eq!(
            refusal(Exit::Memory, &said, false),
            Some(("gs.memory", false))
        );
        let spots = Said {
            max_spots: true,
            ..Said::default()
        };
        assert_eq!(
            refusal(Exit::Code(0), &spots, false),
            Some(("gs.spots", true))
        );
        let failure = Said {
            failure: true,
            ..Said::default()
        };
        assert_eq!(
            refusal(Exit::Code(0), &failure, false),
            Some(("gs.error", false))
        );
    }
}
