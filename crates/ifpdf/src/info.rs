//! Подкоманда `info [--repair] <файл>`: паспорт `ifpdf_info::info` без тикета (Р1). `Data`
//! — JSON в stdout; заметки — строками `Warning: <код>: <текст>` в stderr. Вход читается
//! с починкой, как в режиме gs (S1-61 П4): без ключа — все виды, кроме видов «Выбор»; с
//! `--repair` — все.

use std::io::Write;

use ifpdf_model::{Bytes, Document};

use crate::gs::exec::repair_set;
use crate::gs::parse::REPAIR;
use crate::{BIN, CliError, fail};

pub(crate) fn run(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    // `--repair` — точное слово, до или после файла; прочее — имя файла.
    let repairs = args.iter().filter(|a| *a == REPAIR).count();
    let operands: Vec<&String> = args.iter().filter(|a| *a != REPAIR).collect();
    let ([path], 0 | 1) = (operands.as_slice(), repairs) else {
        return fail(
            &CliError::new(
                "cli.usage",
                format!("usage: {BIN} info [--repair] <file.pdf>"),
            ),
            err,
        );
    };
    match report(path, repairs == 1) {
        Ok((json, notes)) => {
            for note in notes {
                let _ = writeln!(err, "{note}");
            }
            let _ = out.write_all(json.as_bytes());
            0
        }
        Err(e) => fail(&e, err),
    }
}

/// Открыть файл и снять паспорт: JSON с переводом строки и строки предупреждений.
pub(crate) fn report(path: &str, repair: bool) -> Result<(String, Vec<String>), CliError> {
    let doc = open(path, repair)?;
    let report = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())
        .map_err(|e| CliError::new(e.kind.code(), e.message))?;
    let mut json = serde_json::to_string_pretty(&report.data)
        .map_err(|e| CliError::new("cli.json", e.to_string()))?;
    json.push('\n');
    let notes = report
        .notes
        .iter()
        .map(|n| format!("Warning: {}: {}", n.code, n.text))
        .collect();
    Ok((json, notes))
}

/// Прочитать и открыть PDF с набором починки (`-dPDFSTOPONERROR` у `info` нет). Нет файла
/// — `input.not_found`; не открылся — код ядра.
pub(crate) fn open(path: &str, repair: bool) -> Result<Document, CliError> {
    let bytes = std::fs::read(path)
        .map_err(|e| CliError::new("input.not_found", format!("{path}: {e}")))?;
    let repair = repair_set(false, repair);
    Document::open_with(Bytes::from(bytes), &ifpdf_model::Limits::default(), repair)
        .map_err(|e| CliError::new(e.kind.code(), format!("{path}: {}", e.message)))
}
