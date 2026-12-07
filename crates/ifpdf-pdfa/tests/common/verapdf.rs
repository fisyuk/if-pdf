//! veraPDF для тестов и стенда (`examples/pdfa_stand.rs` подключает этот файл через
//! `#[path]`, без копии): один способ задать пояс процесса veraPDF.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ifpdf_conform::testing::verapdf::VeraPdf;

/// veraPDF с поясом процесса UTC (`TZ` и `-Duser.timezone`): дату без пояса veraPDF
/// читает в поясе JVM, и вердикт 6.7.3 зависел бы от машины (замер — `measurements.md`,
/// «Пояс veraPDF»). UTC — единственный пояс, который стандарт даёт дате без пояса
/// (ISO 32000-1 и -2, 7.9.4: «shall be considered to be GMT»); `-Duser.timezone` — последним,
/// поверх внешнего `JAVA_TOOL_OPTIONS`. Обёртка — сценарий в папке `root`; сборку veraPDF проверяет `VeraPdf::find` по настоящему сценарию — один раз на
/// процесс, обёртка её не повторяет.
///
/// The wrapper is written once per process and folder: to a temporary name, made executable,
/// then renamed. Tests call this from parallel threads; rewriting a script that another
/// thread executes, or that a child forked between its `fork` and `exec` still holds open for
/// writing, fails on Linux with `ETXTBSY` (Linux CI of bundle 22). The rest of that race —
/// the first write — is retried by `VeraPdf::validate`. A wrapper whose folder a test has
/// removed is written again.
pub fn verapdf_utc(root: &Path) -> Option<VeraPdf> {
    VeraPdf::find()?;
    let script = std::env::var_os("PDFE_VERAPDF")?;
    let script = script.to_str().expect("PDFE_VERAPDF — UTF-8");
    let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    let wrapper = if cfg!(windows) {
        assert!(!script.contains('"'), "PDFE_VERAPDF с кавычкой");
        let wrapper = root.join("verapdf-utc.cmd");
        let text = format!(
            "@echo off\r\nset TZ=UTC\r\nset \"JAVA_TOOL_OPTIONS=%JAVA_TOOL_OPTIONS% -Duser.timezone=UTC\"\r\ncall \"{script}\" %*\r\nexit /b %ERRORLEVEL%\r\n"
        );
        write_once(&mut written, root, &wrapper, &text);
        wrapper
    } else {
        assert!(!script.contains('\''), "PDFE_VERAPDF с апострофом");
        let wrapper = root.join("verapdf-utc.sh");
        let text = format!(
            "#!/bin/sh\nTZ=UTC\nJAVA_TOOL_OPTIONS=\"$JAVA_TOOL_OPTIONS -Duser.timezone=UTC\"\nexport TZ JAVA_TOOL_OPTIONS\nexec '{script}' \"$@\"\n"
        );
        write_once(&mut written, root, &wrapper, &text);
        wrapper
    };
    drop(written);
    VeraPdf::locate(
        Some(wrapper.into_os_string()),
        std::env::var_os("PDFE_VERAPDF_REQUIRED"),
    )
}

/// Wrappers written by this process.
static WRITTEN: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Write `text` to `wrapper` in `root` unless this process already did and the file is still
/// there: a temporary name first, permissions, then `rename`, so no caller sees a partial or
/// non-executable wrapper and no executed wrapper is ever opened for writing.
fn write_once(written: &mut BTreeSet<PathBuf>, root: &Path, wrapper: &Path, text: &str) {
    if written.contains(wrapper) && wrapper.is_file() {
        return;
    }
    std::fs::create_dir_all(root).expect("папка");
    let temporary = root.join(format!(".verapdf-utc-{}.tmp", std::process::id()));
    std::fs::write(&temporary, text).expect("обёртка");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755))
            .expect("права обёртки");
    }
    std::fs::rename(&temporary, wrapper).expect("обёртка");
    written.insert(wrapper.to_path_buf());
}
