//! Покрытие таблицы правил (бриф S1-60, П1, шаг 1): перечень профилей veraPDF 1.30.4
//! (`tests/data/verapdf-1.30.4-rules.tsv`, только идентификаторы) и [`ifpdf_pdfa::RULES`]
//! совпадают; у каждой строки — класс, посадка и строка требований.
use std::collections::BTreeSet;

use ifpdf_conform::{RuleSet, Status};
use ifpdf_pdfa::{RULES, SET, entry};

const TSV: &str = include_str!("data/verapdf-1.30.4-rules.tsv");
const ATTRIBUTION: &str = "# veraPDF validation profiles v1.30.4 \
     (github.com/veraPDF/veraPDF-validation-profiles), CC BY 4.0";

/// id правил профилей: `pdfa<часть>:<пункт>-<номер>`.
fn profile_ids() -> Vec<String> {
    let mut lines = TSV.lines();
    assert_eq!(lines.next(), Some(ATTRIBUTION), "первая строка — атрибуция");
    lines
        .map(|line| {
            let cells: Vec<&str> = line.split('\t').collect();
            assert_eq!(cells.len(), 3, "строка перечня: {line}");
            format!("pdfa{}:{}-{}", cells[0], cells[1], cells[2])
        })
        .collect()
}

#[test]
fn every_profile_rule_has_a_row_and_every_row_a_source() {
    let ids = profile_ids();
    assert_eq!(
        ids.len(),
        443,
        "rules of the profiles 1b, 2b, 3b (129 + 144 + 146) and beyond them in 1a, 2a, 2u, \
         3a, 3u (6 + 9 + 9, S1-86 D1)"
    );
    let unique: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
    assert_eq!(unique.len(), ids.len(), "повтор id в перечне");
    for id in &ids {
        let row = entry(id).unwrap_or_else(|| panic!("правило профиля {id} без строки RULES"));
        assert!(!row.own, "{id}: правило профиля помечено своим");
    }
    let mut seen = BTreeSet::new();
    for row in &RULES {
        let id = row.rule.id;
        assert!(seen.insert(id), "повтор id {id} в RULES");
        assert!(
            row.own || unique.contains(id),
            "{id}: строка RULES без правила профиля и не своя"
        );
    }
    assert_eq!(SET.rules().len(), RULES.len());
}

#[test]
fn every_row_has_class_landing_requirement_and_part_of_its_prefix() {
    for row in &RULES {
        let id = row.rule.id;
        assert!(!row.landing.is_empty(), "{id}: нет посадки");
        assert!(
            // The last row of `requirements.md` after the level rows of S1-86 (D1).
            row.own || (1..=59).contains(&row.row),
            "{id}: нет строки requirements.md"
        );
        let prefix = id.split(':').next().unwrap_or_default();
        let standard = match prefix {
            "pdfa1" => "ISO 19005-1:2005",
            "pdfa2" => "ISO 19005-2:2011",
            "pdfa3" => "ISO 19005-3:2012",
            other => panic!("{id}: префикс {other}"),
        };
        assert!(!row.rule.clauses.is_empty(), "{id}: нет пунктов");
        for (part, _) in row.rule.clauses {
            assert_eq!(
                part.standard, standard,
                "{id}: часть {} не своей части",
                part.name
            );
        }
        match row.rule.status {
            Status::NotChecked { reason } => assert!(
                reason.contains("queue") || names_t_line(reason),
                "{id}: «не проверяем» без строки очереди или Т"
            ),
            Status::NotImplemented { landing } => {
                assert_eq!(landing, row.landing, "{id}: посадка статуса и строки")
            }
            Status::Checked => {}
        }
    }
}

/// A T-line of a design (`T138`): a Latin `T` followed by a digit.
fn names_t_line(reason: &str) -> bool {
    reason
        .as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'T' && pair[1].is_ascii_digit())
}

/// Levels of the level rules of S1-86 (D1) by part and clause: `6.2.11.7.2` of parts 2
/// and 3 at A and U, the other level clauses at A only; `None` for a rule of every level.
fn level_rule_levels(id: &str) -> Option<&'static [&'static str]> {
    let (prefix, tail) = id.split_once(':')?;
    let clause = tail.rsplit_once('-').map_or(tail, |(clause, _)| clause);
    match prefix {
        "pdfa1" if clause == "6.3.8" || clause.starts_with("6.8.") => Some(&["PDF/A-1a"]),
        "pdfa2" | "pdfa3" if clause == "6.2.11.7.2" => Some(if prefix == "pdfa2" {
            &["PDF/A-2a", "PDF/A-2u"]
        } else {
            &["PDF/A-3a", "PDF/A-3u"]
        }),
        "pdfa2" if clause == "6.2.11.7.3" || clause.starts_with("6.7.") => Some(&["PDF/A-2a"]),
        "pdfa3" if clause == "6.2.11.7.3" || clause.starts_with("6.7.") => Some(&["PDF/A-3a"]),
        _ => None,
    }
}

#[test]
fn profile_rule_lists_every_level_of_its_part() {
    for row in RULES.iter().filter(|row| !row.own) {
        let names: BTreeSet<&str> = row.rule.clauses.iter().map(|(part, _)| part.name).collect();
        let every: &[&str] = match row.rule.id.split(':').next() {
            Some("pdfa1") => &["PDF/A-1a", "PDF/A-1b"],
            Some("pdfa2") => &["PDF/A-2a", "PDF/A-2b", "PDF/A-2u"],
            _ => &["PDF/A-3a", "PDF/A-3b", "PDF/A-3u"],
        };
        let expected = level_rule_levels(row.rule.id).unwrap_or(every);
        assert_eq!(names, expected.iter().copied().collect(), "{}", row.rule.id);
        let clauses: BTreeSet<&str> = row.rule.clauses.iter().map(|(_, clause)| *clause).collect();
        assert_eq!(
            clauses.len(),
            1,
            "{}: один пункт на все уровни",
            row.rule.id
        );
    }
}
