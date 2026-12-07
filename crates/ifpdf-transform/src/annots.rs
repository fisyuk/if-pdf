//! Шаг аннотаций `run` (бриф S1-57 П3, Р1–Р2): операция
//! [`ifpdf_content::edit::annots`] готовится на исходном `&Document` раньше прочих шагов,
//! а пишется последней в той же транзакции и без `/LastModified`: дату всем шагам ставит
//! один `touch_contents` ([`touch`]). По смыслу аннотации — первые (впечатанный вид —
//! содержимое страницы), по записи — последние: `commit` перечитывает из транзакции всё,
//! что правит, кроме `/Annots` страниц — его он пишет по `prepare` (S1-57 design, «Стык с
//! S1-52 и S1-47», п. 1).
use ifpdf_content::edit::Rewritten;
use ifpdf_content::edit::annots::{self, Annotations, Report};
use ifpdf_model::{Document, EditOptions, PageEdit};

use crate::error::Error;

/// Подготовленный шаг аннотаций.
pub(crate) struct Step(annots::Prepared);

/// Подготовка на исходном документе: выбор, проверки, отказы; документ не меняется.
pub(crate) fn prepare(doc: &Document, plan: &Annotations) -> Result<Step, Error> {
    annots::prepare(doc, plan, &EditOptions::default())
        .map(Step)
        .map_err(error)
}

impl Step {
    /// Нечего менять: сочетание со сведением не проверяется (бриф S1-59 П3, Р4 (5)).
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Запись в транзакции `run`, последней; страницы для даты — в [`Report::pages`].
    pub(crate) fn commit(self, edit: &mut PageEdit<'_>) -> Result<Report, ifpdf_model::Error> {
        self.0.commit_untouched(edit)
    }
}

/// Один `touch_contents` на страницы и формы всех шагов (`EditOptions::default()`).
/// Его предупреждения (`/PieceInfo`) — в отчёт аннотаций, если шаг есть; без шага они,
/// как прежде, не сообщаются.
///
/// Шаг плашек (S1-52 П1г) без шага аннотаций: предупреждения общей `Rewrite` и
/// `touch_contents` — в `general` (`Some`).
pub(crate) fn touch(
    edit: &mut PageEdit<'_>,
    streams: Rewritten,
    annotations: Option<Report>,
    general: Option<&mut Vec<crate::report::Warning>>,
) -> Result<Option<Report>, ifpdf_model::Error> {
    let mut pages = streams.pages;
    if let Some(report) = &annotations {
        pages.extend(report.pages.iter().copied());
    }
    pages.sort_unstable();
    pages.dedup();
    let touched = edit.touch_contents(&pages, &streams.forms, &EditOptions::default())?;
    if let Some(general) = general {
        let warning = |code: &str, text: &str| crate::report::Warning {
            code: code.to_string(),
            message: text.to_string(),
            places: Vec::new(),
        };
        general.extend(streams.warnings.iter().map(|w| warning(w.code, &w.text)));
        if annotations.is_none() {
            general.extend(touched.warnings.iter().map(|w| warning(w.code, &w.text)));
        }
    }
    Ok(annotations.map(|mut report| {
        report.warnings.extend(touched.warnings);
        report
    }))
}

/// Ошибка модели → отказ `run` (Р2): текст `annots.<код>: …` — код `annots.<код>` и
/// остаток текста; иначе — как [`From`]. Место — `obj N G`.
pub(crate) fn error(error: ifpdf_model::Error) -> Error {
    let split = error
        .message
        .strip_prefix("annots.")
        .and_then(|rest| rest.split_once(": "))
        .filter(|(code, _)| {
            !code.is_empty()
                && code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .map(|(code, rest)| (format!("annots.{code}"), rest.to_string()));
    match split {
        Some((code, message)) => {
            let place = error
                .object
                .map(|id| format!("obj {} {}", id.num, id.r#gen));
            Error::new(&code, message).with_places(place)
        }
        None => Error::from(error),
    }
}
