//! Даты PDF (ISO 32000-1 §7.9.4) для `/LastModified` и `/ModDate` (бриф S1-26, Р15):
//! разбор в секунды UTC, запись `D:YYYYMMDDHHmmSSZ`. Календарь — григорианский, без
//! часов системы (принцип 5).

/// Секунды от 1970-01-01T00:00:00Z.
pub(crate) type Moment = i64;

/// Разобрать дату §7.9.4: `D:` (можно без него), год, затем подряд необязательные месяц,
/// день, часы, минуты, секунды и пояс `Z`, `+HH'mm'` или `-HH'mm'` (апострофы и минуты
/// пояса — необязательны). По умолчанию месяц и день — 01, прочее — 00; без пояса — как
/// UTC. Неразборчивая — `None`.
pub(crate) fn parse(text: &[u8]) -> Option<Moment> {
    let text = text.strip_prefix(b"D:").unwrap_or(text);
    let mut at = 0usize;
    let digits = |at: &mut usize, count: usize| -> Option<i64> {
        let part = text.get(*at..*at + count)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        *at += count;
        Some(
            part.iter()
                .fold(0i64, |sum, digit| sum * 10 + i64::from(digit - b'0')),
        )
    };
    let year = digits(&mut at, 4)?;
    let mut fields = [1i64, 1, 0, 0, 0];
    for slot in &mut fields {
        if text.get(at).is_some_and(u8::is_ascii_digit) {
            *slot = digits(&mut at, 2)?;
        } else {
            break;
        }
    }
    let [month, day, hour, minute, second] = fields;
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let mut offset = 0i64;
    match text.get(at) {
        None => {}
        Some(b'Z') => {
            at += 1;
            // `Z00'00'` встречается у писателей: допускаем нулевой хвост.
            let rest = text.get(at..).unwrap_or_default();
            if !rest.iter().all(|byte| matches!(byte, b'0' | b'\'')) {
                return None;
            }
            at = text.len();
        }
        Some(sign @ (b'+' | b'-')) => {
            let sign = if *sign == b'-' { -1 } else { 1 };
            at += 1;
            let hours = digits(&mut at, 2)?;
            let mut minutes = 0;
            if text.get(at) == Some(&b'\'') {
                at += 1;
            }
            if text.get(at).is_some_and(u8::is_ascii_digit) {
                minutes = digits(&mut at, 2)?;
                if text.get(at) == Some(&b'\'') {
                    at += 1;
                }
            }
            if hours > 23 || minutes > 59 {
                return None;
            }
            offset = sign * (hours * 3600 + minutes * 60);
        }
        Some(_) => return None,
    }
    if at != text.len() {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// Первый и последний моменты, которые пишутся четырьмя цифрами года (§7.9.4):
/// 0000-01-01T00:00:00Z и 9999-12-31T23:59:59Z.
const FIRST: Moment = -62_167_219_200;
const LAST: Moment = 253_402_300_799;

/// `D:YYYYMMDDHHmmSSZ`; момент вне [`FIRST`]…[`LAST`] — ближний край (ревью диффа
/// посадки 2, п. 8: иначе год из пяти цифр или со знаком).
pub(crate) fn format(instant: Moment) -> Vec<u8> {
    let instant = instant.clamp(FIRST, LAST);
    let days = instant.div_euclid(86_400);
    let seconds = instant.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "D:{year:04}{month:02}{day:02}{:02}{:02}{:02}Z",
        seconds / 3600,
        seconds % 3600 / 60,
        seconds % 60
    )
    .into_bytes()
}

fn leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Дни от 1970-01-01 (алгоритм «days from civil», пролептический григорианский).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}
