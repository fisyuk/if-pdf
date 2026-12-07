//! Сборка FreeType 2.15.0 из среза `vendor/` и прослойки `csrc/shim.c`
//! (бриф S1-18, Р2; образец — бриф S1-23, п. 4).
//!
//! `ftoption.h` генерируется из вложенного шаблона правками Homebrew (бриф,
//! З5), кроме внешних библиотек и невключённых модулей, и снятием
//! `FT_CONFIG_OPTION_ENVIRONMENT_PROPERTIES` (gs не зовёт
//! `FT_Set_Default_Properties`, research/25 §2). Каждая правка находит свою
//! строку ровно один раз, иначе `panic!`. `ftmodule.h` — свой список модулей в
//! порядке Homebrew. Оба кладутся в `OUT_DIR/cfg` и подставляются через
//! `FT_CONFIG_OPTIONS_H` и `FT_CONFIG_MODULES_H`.
//!
//! `-O2` в любом профиле cargo, `warnings(false)`, `inherit_rustflags(false)`,
//! флаги точности не передаются; заданные `CC`/`CFLAGS` — предупреждение.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Переменные, через которые `cc` или сам компилятор берут флаги из окружения.
const FLAG_VARS: [&str; 3] = ["CC", "CFLAGS", "CRATE_CC_NO_DEFAULTS"];
const COMPILER_VARS: [&str; 2] = ["CL", "_CL_"];

/// Компилируемые файлы среза (бриф, Р2): база, нужные расширения и модули.
const SOURCES: [&str; 17] = [
    "src/base/ftsystem.c",
    "src/base/ftinit.c",
    "src/base/ftdebug.c",
    "src/base/ftbase.c",
    "src/base/ftbitmap.c",
    "src/base/ftmm.c",
    "src/truetype/truetype.c",
    "src/type1/type1.c",
    "src/cff/cff.c",
    "src/cid/type1cid.c",
    "src/sfnt/sfnt.c",
    "src/autofit/autofit.c",
    "src/pshinter/pshinter.c",
    "src/smooth/smooth.c",
    "src/raster/raster.c",
    "src/psaux/psaux.c",
    "src/psnames/psnames.c",
];

/// Модули в порядке `ftmodule.h` Homebrew, без форматов вне PDF (бриф, Р2).
const MODULES: [&str; 11] = [
    "FT_Driver_ClassRec, tt_driver_class",
    "FT_Driver_ClassRec, t1_driver_class",
    "FT_Driver_ClassRec, cff_driver_class",
    "FT_Driver_ClassRec, t1cid_driver_class",
    "FT_Module_Class, sfnt_module_class",
    "FT_Module_Class, autofit_module_class",
    "FT_Module_Class, pshinter_module_class",
    "FT_Renderer_Class, ft_smooth_renderer_class",
    "FT_Renderer_Class, ft_raster1_renderer_class",
    "FT_Module_Class, psaux_module_class",
    "FT_Module_Class, psnames_module_class",
];

/// Правки шаблона `ftoption.h`: строка шаблона → строка результата.
const OPTION_EDITS: [(&str, &str); 5] = [
    // Свои: gs не зовёт FT_Set_Default_Properties (research/25 §2).
    (
        "#define FT_CONFIG_OPTION_ENVIRONMENT_PROPERTIES",
        "/* #define FT_CONFIG_OPTION_ENVIRONMENT_PROPERTIES */",
    ),
    // Модулей gzip и lzw в срезе нет: без внешних библиотек и форматов вне PDF.
    (
        "#define FT_CONFIG_OPTION_USE_LZW",
        "/* #define FT_CONFIG_OPTION_USE_LZW */",
    ),
    (
        "#define FT_CONFIG_OPTION_USE_ZLIB",
        "/* #define FT_CONFIG_OPTION_USE_ZLIB */",
    ),
    // Правки Homebrew (`--without-harfbuzz`).
    (
        "/* #define FT_CONFIG_OPTION_USE_HARFBUZZ */",
        "/* #undef FT_CONFIG_OPTION_USE_HARFBUZZ */",
    ),
    (
        "/* #define FT_CONFIG_OPTION_USE_HARFBUZZ_DYNAMIC */",
        "/* #undef FT_CONFIG_OPTION_USE_HARFBUZZ_DYNAMIC */",
    ),
];

struct Upstream {
    version: String,
    dir: String,
    patches: usize,
}

fn read_upstream(vendor: &Path) -> Upstream {
    let path = vendor.join("UPSTREAM");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut version = None;
    let mut dir = None;
    let mut patches = 0;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once(' ') {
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

/// `ftoption.h` из шаблона: каждая правка — ровно одна строка шаблона.
fn generate_options(template: &str) -> String {
    let mut lines: Vec<String> = template.lines().map(str::to_string).collect();
    for (from, to) in OPTION_EDITS {
        let hits: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.trim_end() == from)
            .map(|(i, _)| i)
            .collect();
        assert!(
            hits.len() == 1,
            "ftoption.h: line `{from}` found {} times, expected one",
            hits.len()
        );
        lines[hits[0]] = to.to_string();
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn generate_modules() -> String {
    let mut out = String::from(
        "/* ifpdf-freetype modules in Homebrew order (brief S1-18, R2); written by build.rs. */\n",
    );
    for module in MODULES {
        out.push_str(&format!("FT_USE_MODULE( {module} )\n"));
    }
    out
}

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let vendor = root.join("vendor");
    let upstream = read_upstream(&vendor);
    // Механизм заплаток (бриф S1-23, п. 3) пишется вместе с первой заплаткой.
    assert!(
        upstream.patches == 0,
        "vendor/UPSTREAM has patches, but build.rs does not apply them yet (brief S1-23, item 3)"
    );
    warn_env_flags();

    let lib = vendor.join(&upstream.dir);
    let template_path = lib.join("include/freetype/config/ftoption.h");
    let template = fs::read_to_string(&template_path)
        .unwrap_or_else(|e| panic!("{}: {e}", template_path.display()));
    let cfg = out.join("cfg");
    fs::create_dir_all(&cfg).expect("OUT_DIR/cfg");
    fs::write(cfg.join("pdfe_ftoption.h"), generate_options(&template)).expect("ftoption.h");
    fs::write(cfg.join("pdfe_ftmodule.h"), generate_modules()).expect("ftmodule.h");

    let mut build = cc::Build::new();
    for source in SOURCES {
        build.file(lib.join(source));
    }
    build
        .file(root.join("csrc/shim.c"))
        .define("FT2_BUILD_LIBRARY", None)
        .define("FT_CONFIG_OPTIONS_H", "<pdfe_ftoption.h>")
        .define("FT_CONFIG_MODULES_H", "<pdfe_ftmodule.h>")
        .include(&cfg)
        .include(lib.join("include"))
        // Прослойке нужен внутренний `ttinterp.h` (хук байткода, Р4).
        .include(lib.join("src/truetype"))
        .opt_level(2)
        .warnings(false)
        .inherit_rustflags(false)
        .compile("pdfe_freetype");

    println!("cargo:rustc-env=PDFE_FREETYPE_VERSION={}", upstream.version);
    println!("cargo:rerun-if-changed=vendor");
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-changed=build.rs");
}
