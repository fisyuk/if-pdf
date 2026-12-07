//! Сборка libjpeg-turbo 3.2.1 из среза `vendor/` и прослойки `csrc/shim.c`
//! (бриф S1-23, пп. 4 и 5). Настройки — как у CMake Homebrew с `-DWITH_JPEG8=1`,
//! кроме SIMD: заголовки `jconfig.h`, `jconfigint.h`, `jversion.h` генерируются
//! в `OUT_DIR` из вложенных шаблонов `.in`. `-O2` в любом профиле cargo; флаги
//! точности не передаются, флаги из `RUSTFLAGS` не наследуются.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Переменные, через которые `cc` или сам компилятор берут флаги из окружения.
const FLAG_VARS: [&str; 3] = ["CC", "CFLAGS", "CRATE_CC_NO_DEFAULTS"];
const COMPILER_VARS: [&str; 2] = ["CL", "_CL_"];

/// Год в строке авторских прав — как `COPYRIGHT_YEAR` в `CMakeLists.txt` 3.2.1.
const COPYRIGHT_YEAR: &str = "1991-2026";

struct Upstream {
    version: String,
    formula: String,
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

/// Подстановка шаблона CMake: `@VAR@` — из `vars` (нет значения — `panic!`);
/// `#cmakedefine X [v]` — `#define X [v]`, если X в `defined`, иначе
/// `/* #undef X */`.
fn configure(
    name: &str,
    template: &str,
    vars: &BTreeMap<&str, String>,
    defined: &[&str],
) -> String {
    let mut out = String::with_capacity(template.len());
    for line in template.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let ending = &line[body.len()..];
        if let Some(rest) = body.strip_prefix("#cmakedefine ") {
            let (var, value) = match rest.split_once(' ') {
                Some((var, value)) => (var, value.trim()),
                None => (rest.trim(), ""),
            };
            if defined.contains(&var) {
                if value.is_empty() {
                    out.push_str(&format!("#define {var}{ending}"));
                } else {
                    out.push_str(&format!("#define {var} {value}{ending}"));
                }
            } else {
                out.push_str(&format!("/* #undef {var} */{ending}"));
            }
            continue;
        }
        let mut rest = body;
        while let Some(start) = rest.find('@') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            let end = after
                .find('@')
                .unwrap_or_else(|| panic!("{name}: unclosed substitution in string {body:?}"));
            let var = &after[..end];
            let value = vars
                .get(var)
                .unwrap_or_else(|| panic!("{name}: no value for @{var}@"));
            out.push_str(value);
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        out.push_str(ending);
    }
    out
}

fn version_number(version: &str) -> String {
    let parts: Vec<u32> = version
        .split('.')
        .map(|p| p.parse().unwrap_or_else(|_| panic!("version {version}")))
        .collect();
    let [major, minor, patch] = parts[..] else {
        panic!("version {version}: expected three numbers");
    };
    (major * 1_000_000 + minor * 1_000 + patch).to_string()
}

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let vendor = root.join("vendor");
    let upstream = read_upstream(&vendor);
    // Механизм заплаток (бриф, п. 3) пишется вместе с первой заплаткой.
    assert!(
        upstream.patches == 0,
        "vendor/UPSTREAM has patches, but build.rs does not apply them yet (brief S1-23, item 3)"
    );
    warn_env_flags();

    let src = vendor.join(&upstream.dir).join("src");
    let build = cc::Build::new();
    let msvc = build.get_compiler().is_like_msvc();
    let pointer_width: u32 = env::var("CARGO_CFG_TARGET_POINTER_WIDTH")
        .expect("CARGO_CFG_TARGET_POINTER_WIDTH")
        .parse()
        .expect("pointer width");
    let windows = env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let long_width = if windows { 32 } else { pointer_width };

    let mut vars = BTreeMap::new();
    vars.insert("JPEG_LIB_VERSION", "80".to_string());
    vars.insert("VERSION", upstream.version.clone());
    vars.insert(
        "LIBJPEG_TURBO_VERSION_NUMBER",
        version_number(&upstream.version),
    );
    vars.insert("BUILD", "pdfe".to_string());
    vars.insert("CMAKE_PROJECT_NAME", "libjpeg-turbo".to_string());
    vars.insert("SIZE_T", (pointer_width / 8).to_string());
    vars.insert("SIMD_ARCHITECTURE", "NONE".to_string());
    vars.insert("COPYRIGHT_YEAR", COPYRIGHT_YEAR.to_string());
    if msvc {
        vars.insert("HIDDEN", String::new());
        vars.insert("INLINE", "__forceinline".to_string());
        vars.insert("THREAD_LOCAL", "__declspec(thread)".to_string());
    } else {
        vars.insert(
            "HIDDEN",
            "__attribute__((visibility(\"hidden\")))".to_string(),
        );
        vars.insert(
            "INLINE",
            "__inline__ __attribute__((always_inline))".to_string(),
        );
        vars.insert("THREAD_LOCAL", "__thread".to_string());
    }
    let mut defined = vec!["C_ARITH_CODING_SUPPORTED", "D_ARITH_CODING_SUPPORTED"];
    if !msvc && long_width == pointer_width {
        defined.push("HAVE_BUILTIN_CTZL");
    }
    if msvc {
        defined.push("HAVE_INTRIN_H");
    }

    let include = out_dir.join("include");
    fs::create_dir_all(&include).expect("OUT_DIR/include");
    for (template, header) in [
        ("jconfig.h.in", "jconfig.h"),
        ("jconfigint.h.in", "jconfigint.h"),
        ("jversion.h.in", "jversion.h"),
    ] {
        let path = src.join(template);
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        fs::write(
            include.join(header),
            configure(template, &text, &vars, &defined),
        )
        .unwrap_or_else(|e| panic!("{header}: {e}"));
    }

    let sources = jpeg_sources(&src);
    let mut build = build;
    build
        .files(sources)
        .file(root.join("csrc/shim.c"))
        .include(&include)
        .include(&src)
        .define("NO_GETENV", None)
        .opt_level(2)
        .warnings(false)
        .inherit_rustflags(false)
        .compile("pdfe_jpeg_turbo");

    println!(
        "cargo:rustc-env=PDFE_JPEG_LIBRARY_NAME={}",
        upstream.formula
    );
    println!(
        "cargo:rustc-env=PDFE_JPEG_LIBRARY_VERSION={}",
        upstream.version
    );
    println!("cargo:rerun-if-changed=vendor");
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-changed=build.rs");
}

/// Компилируемые файлы: `JPEG_SOURCES` цели `jpeg-static` в `CMakeLists.txt`
/// 3.2.1 (обёртки 8/12/16 бит из `src/wrapper/`) плюс арифметика
/// (`jaricom.c`, `jcarith.c`, `jdarith.c`). Прочие `.c` среза включаются этими.
fn jpeg_sources(src: &Path) -> Vec<PathBuf> {
    const TOP: [&str; 30] = [
        "jcapimin.c",
        "jchuff.c",
        "jcicc.c",
        "jcinit.c",
        "jclhuff.c",
        "jcmarker.c",
        "jcmaster.c",
        "jcomapi.c",
        "jcparam.c",
        "jcphuff.c",
        "jctrans.c",
        "jdapimin.c",
        "jdatadst.c",
        "jdatasrc.c",
        "jdhuff.c",
        "jdicc.c",
        "jdinput.c",
        "jdlhuff.c",
        "jdmarker.c",
        "jdmaster.c",
        "jdphuff.c",
        "jdtrans.c",
        "jerror.c",
        "jfdctflt.c",
        "jmemmgr.c",
        "jmemnobs.c",
        "jpeg_nbits.c",
        "jaricom.c",
        "jcarith.c",
        "jdarith.c",
    ];
    const WRAPPED_3: [&str; 15] = [
        "jcapistd", "jccolor", "jcdiffct", "jclossls", "jcmainct", "jcprepct", "jcsample",
        "jdapistd", "jdcolor", "jddiffct", "jdlossls", "jdmainct", "jdpostct", "jdsample",
        "jutils",
    ];
    const WRAPPED_2: [&str; 13] = [
        "jccoefct", "jcdctmgr", "jdcoefct", "jddctmgr", "jdmerge", "jfdctfst", "jfdctint",
        "jidctflt", "jidctfst", "jidctint", "jidctred", "jquant1", "jquant2",
    ];
    let mut files: Vec<PathBuf> = TOP.iter().map(|f| src.join(f)).collect();
    for base in WRAPPED_3 {
        for bits in ["8", "12", "16"] {
            files.push(src.join("wrapper").join(format!("{base}-{bits}.c")));
        }
    }
    for base in WRAPPED_2 {
        for bits in ["8", "12"] {
            files.push(src.join("wrapper").join(format!("{base}-{bits}.c")));
        }
    }
    files
}
