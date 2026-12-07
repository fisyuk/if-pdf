//! Сборка LittleCMS 2.19.1 из среза `vendor/` и прослойки `csrc/shim.c`
//! (бриф S1-23, пп. 4 и 6). Настройки — как у `./configure` Homebrew: из макросов
//! конфигурации только `HAVE_GMTIME_R` (эталон импортирует `gmtime_r`; на MSVC
//! вместо него `HAVE_GMTIME_S`, ревью диффа, п. 4), плагины GPL-3 в срез не
//! входят. `-O2` в любом профиле cargo: при `-O0` расходятся double-функции
//! lcms2 (бриф, З4). Флаги точности (`-ffp-contract`, `-ffast-math`, `-march`,
//! `-mfma`, `/fp:*`, `/arch:*`) не передаются, флаги из `RUSTFLAGS` не
//! наследуются.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Переменные, через которые `cc` или сам компилятор берут флаги из окружения.
const FLAG_VARS: [&str; 3] = ["CC", "CFLAGS", "CRATE_CC_NO_DEFAULTS"];
const COMPILER_VARS: [&str; 2] = ["CL", "_CL_"];

struct Upstream {
    formula: String,
    version: String,
    dir: String,
    patches: usize,
}

fn read_upstream(vendor: &Path) -> Upstream {
    let path = vendor.join("UPSTREAM");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut formula = None;
    let mut version = None;
    let mut dir = None;
    let mut patches = 0;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once(' ') {
            Some(("formula", v)) => formula = Some(v.trim().to_string()),
            Some(("version", v)) => version = Some(v.trim().to_string()),
            Some(("dir", v)) => dir = Some(v.trim().to_string()),
            Some(("patch", _)) => patches += 1,
            _ => {}
        }
    }
    let need = |v: Option<String>, key: &str| {
        v.unwrap_or_else(|| panic!("{}: missing field `{key}`", path.display()))
    };
    Upstream {
        formula: need(formula, "formula"),
        version: need(version, "version"),
        dir: need(dir, "dir"),
        patches,
    }
}

/// Предупреждение о флагах из окружения: они могут изменить пиксели.
fn warn_env_flags() {
    let target = env::var("TARGET").unwrap_or_default();
    let target_us = target.replace(['-', '.'], "_");
    let mut names = Vec::new();
    for var in FLAG_VARS {
        names.push(format!("{var}_{target}"));
        names.push(format!("{var}_{target_us}"));
        names.push(format!("TARGET_{var}"));
        names.push(format!("HOST_{var}"));
        names.push(var.to_string());
    }
    names.extend(COMPILER_VARS.iter().map(|v| v.to_string()));
    for name in names {
        println!("cargo:rerun-if-env-changed={name}");
        if env::var_os(&name).is_some() {
            println!(
                "cargo:warning=variable {name} is set: flags from the environment may change pixels against the reference"
            );
        }
    }
}

fn c_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "c"))
        .collect();
    files.sort();
    files
}

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let vendor = root.join("vendor");
    let upstream = read_upstream(&vendor);
    // Механизм заплаток (бриф, п. 3) пишется вместе с первой заплаткой.
    assert!(
        upstream.patches == 0,
        "vendor/UPSTREAM has patches, but build.rs does not apply them yet (brief S1-23, item 3)"
    );
    warn_env_flags();

    let lib = vendor.join(&upstream.dir);
    // Потокобезопасное время для `_cmsGetTime` (cmsplugin.c): без макроса
    // lcms2 зовёт `gmtime` под общим мьютексом.
    let gmtime = if env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc") {
        "HAVE_GMTIME_S"
    } else {
        "HAVE_GMTIME_R"
    };
    cc::Build::new()
        .files(c_files(&lib.join("src")))
        .define(gmtime, "1")
        .file(root.join("csrc/shim.c"))
        .include(lib.join("include"))
        .include(lib.join("src"))
        .opt_level(2)
        .warnings(false)
        .inherit_rustflags(false)
        .compile("pdfe_lcms2");

    println!("cargo:rustc-env=PDFE_ICC_LIBRARY_NAME={}", upstream.formula);
    println!(
        "cargo:rustc-env=PDFE_ICC_LIBRARY_VERSION={}",
        upstream.version
    );
    println!("cargo:rerun-if-changed=vendor");
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-changed=build.rs");
}
