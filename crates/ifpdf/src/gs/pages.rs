//! The choice of the input pages: `-dFirstPage`, `-dLastPage`, `-sPageList` (brief S1-47, R5;
//! `Use.html`; measurements §2 E, §3 C, part P1, Table E).

use crate::CliError;

/// The pages of an input by its keys; `count` is the number of pages of the document. Empty —
/// nothing
/// to do (`FirstPage > LastPage`, `FirstPage` greater than the number of pages).
pub fn select(
    first: Option<i64>,
    last: Option<i64>,
    list: Option<&str>,
    count: u32,
) -> Result<Vec<u32>, CliError> {
    if let Some(list) = list {
        return page_list(list, count);
    }
    let first = first.unwrap_or(1).max(1);
    // `LastPage` past the end of the document is cut silently, as in gs (§3 C).
    let last = last.unwrap_or(i64::from(count)).min(i64::from(count));
    if first > last {
        return Ok(Vec::new());
    }
    Ok((first..=last)
        .filter_map(|p| u32::try_from(p).ok())
        .collect())
}

/// `PageList`: numbers and ranges separated by commas, `even`/`odd` with a range after `:`.
/// Not strictly increasing, with a leading `-`, `0` or not of the form — `pages.list` (gs —
/// 'Bad PageList', 255). A number past the end of the document — `pages.not_found` (a deliberate
/// difference: gs — code 0, `**** Error: page not found.`, the other pages are written).
pub fn page_list(list: &str, count: u32) -> Result<Vec<u32>, CliError> {
    let bad = |why: &str| CliError::new("pages.list", format!("-sPageList={list}: {why}"));
    let mut pages: Vec<u32> = Vec::new();
    for item in list.split(',') {
        let (parity, range) = match item.split_once(':') {
            Some((p @ ("even" | "odd"), r)) => (Some(p == "even"), r),
            None if matches!(item, "even" | "odd") => (Some(item == "even"), ""),
            _ => (None, item),
        };
        let (from, to) = if range.is_empty() && parity.is_some() {
            (1, count.max(1))
        } else {
            let number = |s: &str| s.parse::<u32>().ok().filter(|n| *n >= 1);
            match range.split_once('-') {
                Some(("", _)) => return Err(bad("reverse ranges are not supported")),
                Some((a, "")) => (
                    number(a).ok_or_else(|| bad("not a page range"))?,
                    count.max(1),
                ),
                Some((a, b)) => (
                    number(a).ok_or_else(|| bad("not a page range"))?,
                    number(b).ok_or_else(|| bad("not a page range"))?,
                ),
                None => {
                    let n = number(range).ok_or_else(|| bad("not a page range"))?;
                    (n, n)
                }
            }
        };
        if from > to {
            return Err(bad("pages must be in increasing order"));
        }
        for page in from..=to {
            if parity.is_some_and(|even| (page % 2 == 0) != even) {
                continue;
            }
            if pages.last().is_some_and(|&p| p >= page) {
                return Err(bad("pages must be in increasing order"));
            }
            if page > count {
                return Err(CliError::new(
                    "pages.not_found",
                    format!("-sPageList={list}: page {page} not found; the document has {count}"),
                ));
            }
            pages.push(page);
        }
    }
    Ok(pages)
}
