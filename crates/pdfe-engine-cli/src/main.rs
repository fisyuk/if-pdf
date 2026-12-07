//! Бинарник `if-pdf-engine`: передаёт аргументы и окружение gs в [`pdfe_engine_cli::run`].
#![deny(unsafe_code)]

use pdfe_engine_cli::{GsEnv, run};

fn main() {
    // Имя файла бинарника (`argv[0]`) на поведение не влияет (бриф П4).
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // Окружение gs читается всегда (бриф П4, Т1).
    let env = GsEnv {
        options: std::env::var("GS_OPTIONS").ok(),
        device: std::env::var("GS_DEVICE").ok(),
    };
    let stdout = std::io::stdout();
    let stderr = std::io::stderr();
    let stdin = std::io::stdin();
    let code = run(
        &args,
        &env,
        &mut stdin.lock(),
        &mut stdout.lock(),
        &mut stderr.lock(),
    );
    std::process::exit(code);
}
