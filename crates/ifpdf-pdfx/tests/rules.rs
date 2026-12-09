//! Completeness of the rule table (brief, P1b 'Completeness test'): the set of `RULES` ids = the
//! set of ids of `requirements.md` sections 1–4 without the 'queued' rows; the status is by rows;
//! the clauses by parts are by sections.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::Status;
use ifpdf_pdfx::{RULES, X1_2001, X1a2001, X1a2003, X3_2002, X3_2003, X4, X4p};

struct Row {
    section: u32,
    of: String,
    landing: String,
    not_checked: bool,
    not_applied: bool,
}

fn rows() -> BTreeMap<String, Vec<Row>> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/tasks/S1-53/requirements.md"
    );
    let text = std::fs::read_to_string(path).unwrap();
    let mut section = 0;
    let mut out: BTreeMap<String, Vec<Row>> = BTreeMap::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            section = rest.split('.').next().unwrap().parse().unwrap_or(0);
            continue;
        }
        if !(1..=4).contains(&section) || !line.starts_with("| ") {
            continue;
        }
        let mut cells: Vec<&str> = line
            .trim()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells[0] == "Clause" || cells[0] == "Part" {
            continue;
        }
        let of = if section == 4 {
            cells.remove(0).to_string()
        } else {
            String::new()
        };
        let (rule, decision, landing) = (cells[3], cells[5], cells[6]);
        if landing == "queued" {
            continue;
        }
        for id in rule.split('`').filter(|part| part.starts_with("pdfx.")) {
            out.entry(id.to_string()).or_default().push(Row {
                section,
                of: of.clone(),
                landing: landing.to_string(),
                not_checked: decision.starts_with("not checked"),
                not_applied: decision.starts_with("not applied"),
            });
        }
    }
    out
}

#[test]
fn ids_match_requirements() {
    if closed_absent("docs/tasks/S1-53/requirements.md") {
        return;
    }
    let rows = rows();
    let table: BTreeSet<&str> = RULES.iter().map(|(rule, _)| rule.id).collect();
    let wanted: BTreeSet<&str> = rows.keys().map(String::as_str).collect();
    assert_eq!(table, wanted);
    assert_eq!(table.len(), RULES.len(), "repeated id in RULES");
    assert_eq!(table.len(), 109);
}

#[test]
fn statuses_follow_rows() {
    if closed_absent("docs/tasks/S1-53/requirements.md") {
        return;
    }
    let rows = rows();
    for (rule, _) in RULES {
        let rows = &rows[rule.id];
        let expected = if rows.iter().all(|row| row.not_checked) {
            "NotChecked".to_string()
        } else if rows.iter().any(|row| {
            let first = row.landing.split_whitespace().next().unwrap_or("");
            ["П1б", "П3а", "П3б", "П3в", "П4", "П5", "П6"].contains(&first.trim_end_matches(','))
        }) {
            "Checked".to_string()
        } else {
            let landing = rows
                .iter()
                .find_map(|row| {
                    let landing = row.landing.split_whitespace().next()?;
                    landing.starts_with('П').then(|| landing.to_string())
                })
                .unwrap();
            format!("NotImplemented {landing}")
        };
        let actual = match rule.status {
            Status::Checked => "Checked".to_string(),
            Status::NotChecked { .. } => "NotChecked".to_string(),
            Status::NotImplemented { landing } => format!("NotImplemented {landing}"),
        };
        assert_eq!(actual, expected, "{}", rule.id);
    }
}

#[test]
fn clauses_cover_sections() {
    if closed_absent("docs/tasks/S1-53/requirements.md") {
        return;
    }
    let rows = rows();
    for (rule, _) in RULES {
        for row in &rows[rule.id] {
            if row.not_applied {
                continue;
            }
            let parts: Vec<&ifpdf_conform::Part> = match (row.section, row.of.as_str()) {
                (1, _) if rule.id.starts_with("pdfx.x4p.") => vec![&X4p],
                (1, _) => vec![&X4],
                (2, _) => vec![&X1_2001, &X1a2001],
                (3, _) => vec![&X1a2003],
                (4, "3") => vec![&X3_2002],
                (4, "6") => vec![&X3_2003],
                (4, _) => vec![&X3_2002, &X3_2003],
                _ => unreachable!(),
            };
            for part in parts {
                assert!(
                    rule.clause(part).is_some(),
                    "{} without a clause {}",
                    rule.id,
                    part.name
                );
            }
        }
    }
}

/// Whether the closed directory `path` starts with (`docs/tasks/` or `docs/research/`) is
/// absent, as in the public tree; if so, prints the skip line.
fn closed_absent(path: &str) -> bool {
    let dir: String = path.split_inclusive('/').take(2).collect();
    let absent = !std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(dir)
        .is_dir();
    if absent {
        eprintln!("skipped: {path} is not in this tree");
    }
    absent
}
