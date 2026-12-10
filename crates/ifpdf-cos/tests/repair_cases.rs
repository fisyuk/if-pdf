//! Repair of the input (brief S1-61, P1, step 8): the table of expectations for all cases
//! `measurements.md` §1, §5 and `tt_*` for the sets `off()`, `gs()` and `gs()` without the 'Choice'
//! kinds.
//! The builders are `ifpdf_cos::testing::broken::cases`; the gs column is the gs 10.08.0
//! measurement (`measurements.md`), the differences from it are listed in `DIFFERS` with a reason.
//! The volume cases of §1 are `volume_cases_read_like_gs`; determinism in different processes (R7,
//! check (e)) is `cases_are_deterministic_across_processes`.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::testing::broken::{cases, inks};
use ifpdf_cos::{Bytes, Error, ErrorKind, File, Limits, Repair, RepairKind, SaveOptions, Store};

const X: &str = "pdf.repair_xref";
const D: &str = "pdf.repair_duplicate";
const T: &str = "pdf.repair_trailer";
const CAT: &str = "pdf.repair_catalog";
const CH: &str = "pdf.repair_catalog_choice";
const E19: &str = "pdf.repair_xref_entry";
const SZ: &str = "pdf.repair_size";
const SK: &str = "pdf.repair_stream_keyword";
const G: &str = "pdf.repair_generation";
const L: &str = "pdf.repair_length";
const TR: &str = "pdf.repair_truncated";
const EO: &str = "pdf.repair_endobj";
const BO: &str = "pdf.repair_body";
const A32: &str = "pdf.repair_adler32";

/// Two pages of the reference file.
const P: &[&str] = &["C+Y", "M"];
const PK: &[&str] = &["C+Y", "K"];
const K1: &[&str] = &["K"];
const NONE: &[&str] = &[];
/// Invalid adler32 under `off()`: the data is decompressed in full, decompression is an error; with
/// the kind `adler32` it is read (S1-133 P1, D3).
const BADSUM: &[&str] = &["C+Y (ошибка распаковки)", "M"];

fn open(bytes: &[u8], repair: Repair) -> Result<File, Error> {
    File::open_with(Bytes::from(bytes.to_vec()), &Limits::default(), repair)
}

fn repair_codes(file: &File) -> BTreeSet<&'static str> {
    file.warnings()
        .iter()
        .map(|warning| warning.code)
        .filter(|code| code.starts_with("pdf.repair_"))
        .collect()
}

/// The `gs()` expectation: the root, the `pdf.repair_*` codes of opening, the page colourants;
/// `None` — a refusal.
type Gs = Option<(u32, &'static [&'static str], &'static [&'static str])>;
/// A case: the name; the `off()` colourants (`None` — a refusal); the `gs()` expectation; the gs
/// 10.08.0 pages.
type Row = (
    &'static str,
    Option<&'static [&'static str]>,
    Gs,
    &'static [&'static str],
);

fn read(root: u32, codes: &'static [&'static str], pages: &'static [&'static str]) -> Gs {
    Some((root, codes, pages))
}

#[allow(clippy::too_many_lines)]
fn table() -> Vec<Row> {
    let tree: &[&str] = &["нет /Pages"];
    vec![
        // §1
        ("ok", Some(P), read(1, &[], P), P),
        ("head_junk_rel", Some(P), read(1, &[], P), P),
        ("head_junk_rel_20", Some(P), read(1, &[], P), P),
        ("head_junk_abs", Some(P), read(1, &[], P), P),
        ("head_junk_2k_abs", None, None, NONE),
        ("head_missing", None, None, NONE),
        ("no_startxref", None, read(1, &[X], P), P),
        ("startxref_mid", None, read(1, &[X], P), P),
        ("startxref_beyond", None, read(1, &[X], P), P),
        ("cut_after_objs", None, read(1, &[X, CAT], P), P),
        (
            "cut_mid_obj6",
            None,
            read(1, &[X, CAT, TR], &["C+Y", "пусто"]),
            &["C+Y", "пусто"],
        ),
        (
            "cut_mid_obj4",
            None,
            read(1, &[X, CAT], &["no object", "нечитаемо"]),
            &["пусто"],
        ),
        (
            "cut_mid_obj3",
            None,
            read(1, &[X, CAT], &["нечитаемо", "no object"]),
            NONE,
        ),
        ("concat_two", None, read(1, &[X, D], K1), K1),
        ("eof_twice_junk", Some(P), read(1, &[], P), P),
        ("xref_shift_all", None, read(1, &[X], P), P),
        ("xref_one_bad", None, read(1, &[X], P), P),
        ("xref_swap", None, read(1, &[X], P), P),
        ("xref_entry19", None, read(1, &[E19], P), P),
        ("xref_count_more", None, read(1, &[X], P), P),
        ("xref_obj0_n", None, read(1, &[E19], P), P),
        (
            "xref_zero_off",
            Some(&["C+Y", "ошибка"]),
            read(1, &[], P),
            P,
        ),
        ("size_small", None, read(1, &[SZ], &["C+Y", "no object"]), P),
        ("size_large", Some(P), read(1, &[], P), P),
        ("no_trailer_dict", None, read(1, &[X, CAT], P), P),
        ("trailer_no_root", None, None, NONE),
        ("trailer_no_root_shift", None, None, NONE),
        ("root_not_catalog", Some(tree), read(1, &[X, CAT], P), P),
        ("root_missing_obj", None, None, NONE),
        ("inc_ok", Some(PK), read(1, &[], PK), PK),
        ("inc_prev_bad", None, read(1, &[X, D], PK), PK),
        ("inc_prev_missing", None, read(1, &[X, D], PK), PK),
        ("inc_upd_bad", None, read(1, &[X, D], PK), PK),
        ("inc_base_shift", None, read(1, &[X, D], PK), PK),
        ("dup_broken", None, read(1, &[X, D], PK), PK),
        ("dup_ok_xref", Some(P), read(1, &[], P), P),
        ("len_short", None, read(1, &[L], P), P),
        ("len_long", None, read(1, &[L], P), P),
        ("len_beyond_eof", None, read(1, &[L], P), P),
        ("len_missing", None, read(1, &[L], P), P),
        ("len_ref_missing", None, read(1, &[L], P), &["пусто", "M"]),
        ("len_ref_ok", Some(P), read(1, &[], P), P),
        ("no_endstream", None, read(1, &[L], P), P),
        (
            "no_endstream_endobj",
            None,
            read(1, &[X, L], &["C+Y+M", "no object"]),
            &["M", "пусто"],
        ),
        ("no_endobj_dict", None, read(1, &[X, EO], P), P),
        ("stream_cr", None, read(1, &[SK], P), P),
        ("flate_badsum", Some(BADSUM), read(1, &[], P), P),
        (
            "flate_trunc",
            Some(&["C", "M"]),
            read(1, &[], &["C", "M"]),
            &["C", "M"],
        ),
        (
            "obj_glued",
            None,
            read(1, &[X], &["no object", "M"]),
            &["пусто", "M"],
        ),
        ("gen_mismatch", None, read(1, &[G], P), P),
        (
            "ref_missing_contents",
            Some(&["C+Y", "no object"]),
            read(1, &[], &["C+Y", "no object"]),
            &["C+Y", "пусто"],
        ),
        (
            "ref_body_noentry",
            Some(&["C+Y", "ошибка"]),
            read(1, &[], &["C+Y", "ошибка"]),
            PK,
        ),
        (
            "unterm_string",
            None,
            read(1, &[BO], &["C+Y", "нечитаемо"]),
            &["C+Y"],
        ),
        ("xs_ok", Some(P), read(1, &[], P), P),
        ("xs_bad_flate", None, read(1, &[X], P), P),
        ("xs_startxref_bad", None, None, NONE),
        ("objstm_bad_n", None, None, NONE),
        ("objstm_bad_first", None, None, NONE),
        ("objstm_bad_flate", None, None, NONE),
        ("objstm_bad_offset", None, None, NONE),
        (
            "kids_cycle",
            Some(&["C+Y", "нет /Contents", "M"]),
            read(1, &[], &["C+Y", "нет /Contents", "M"]),
            NONE,
        ),
        ("count_more", Some(P), read(1, &[], P), P),
        ("count_less", Some(P), read(1, &[], P), P),
        ("page_no_type", Some(P), read(1, &[], P), &["C+Y"]),
        (
            "kids_missing_ref",
            Some(&["C+Y", "no object", "M"]),
            read(1, &[], &["C+Y", "no object", "M"]),
            &["C+Y"],
        ),
        ("parent_wrong", Some(P), read(1, &[], P), P),
        ("catalog_no_pages", Some(tree), read(1, &[], tree), NONE),
        ("catalog_no_pages_shift", None, read(1, &[X], tree), NONE),
        ("cut_cat_notype", None, None, NONE),
        ("root_page_cat_notype", Some(tree), None, NONE),
        ("two_trailers_shift", None, read(7, &[X, T], K1), K1),
        ("two_catalogs_cut", None, read(7, &[X, CH], K1), K1),
        ("xs_cut_after_objs", None, None, NONE),
        (
            "no_endstream_endobj_last",
            None,
            read(1, &[X, CAT, TR], &["пусто", "M"]),
            &["пусто", "M"],
        ),
        ("len_short_noeol", None, read(1, &[L], P), P),
        ("endstream_in_data", Some(P), read(1, &[], P), P),
        (
            "endstream_in_data_badlen",
            None,
            read(1, &[L, EO], &["C", "M"]),
            &["C", "M"],
        ),
        // §5
        ("emb_ok", Some(P), read(1, &[], P), P),
        ("emb_shift", None, read(1, &[X], P), P),
        ("emb2_shift", None, read(1, &[X], P), P),
        ("emb_hdr_cut", None, read(1, &[X, CAT], P), P),
        ("emb_hdr_shift", None, read(1, &[X], P), P),
        ("emb_trailer_cut", None, read(8, &[X, CH], K1), K1),
        ("len_ok_noshift", Some(P), read(1, &[], P), P),
        ("len5_shift", None, read(1, &[X, L], P), P),
        ("nolen_shift", None, read(1, &[X, L], P), P),
        ("instr_shift", None, read(1, &[X], P), P),
        ("str4_shift", None, read(1, &[X], P), P),
        ("cmt4_shift", None, read(1, &[X], P), P),
        (
            "dup4_shift",
            None,
            read(1, &[X, D], &["C+Y", "C+Y"]),
            &["C+Y", "C+Y"],
        ),
        ("inline_shift", None, read(1, &[X], P), P),
        ("unterm_then_dup6_shift", None, read(1, &[X, CAT], P), P),
        ("closed_then_dup6_shift", None, read(1, &[X, D], PK), PK),
        ("Tc_trailer_in_stream_cut", None, read(8, &[X, CH], K1), K1),
        ("Td_catalog_in_stream_cut", None, read(1, &[X, CAT], P), P),
        (
            "Td_ctrl_catalog_direct_cut",
            None,
            read(8, &[X, CH], K1),
            K1,
        ),
        (
            "Te_cat_after_inner_endstream_goodlen",
            None,
            read(1, &[X, CAT], P),
            P,
        ),
        (
            "Tf_cat_after_inner_endstream_badlen",
            None,
            read(1, &[X, CAT, EO], P),
            P,
        ),
        (
            "Tg_obj6_after_inner_endstream_goodlen_shift",
            None,
            read(1, &[X], P),
            P,
        ),
        ("V1_endobj_in_data_goodlen", None, read(1, &[X, CAT], P), P),
        ("V2_es_eo_in_data_goodlen", None, read(8, &[X, CH], K1), K1),
        ("V3_es_eo_in_data_len2", None, read(8, &[X, CH], K1), K1),
        (
            "V4_ctrl_direct_after_stream",
            None,
            read(8, &[X, CH], K1),
            K1,
        ),
        ("lin_ok", Some(P), read(1, &[], P), P),
        ("lin_shift", None, read(1, &[X], P), P),
        ("lin_badstartxref", None, read(1, &[X], P), P),
        ("lin_last_noroot_shift", None, read(1, &[X], P), P),
        ("lin_last_root_shift", None, read(1, &[X], P), P),
        ("Ta_lin_shift_extra_cat", None, read(1, &[X], P), P),
        ("Tb_plain_shift_lastnoroot", None, read(1, &[X], P), P),
        (
            "Tb2_plain_shift_lastnoroot_extra_cat",
            None,
            read(1, &[X], P),
            P,
        ),
        ("Tb_ctrl_noshift", Some(P), read(1, &[], P), P),
        (
            "Ti_three_trailers_last_noroot",
            None,
            read(8, &[X, T], K1),
            K1,
        ),
        ("three_last_noroot", None, read(7, &[X, T], K1), K1),
        ("inc_cut_size", None, read(1, &[X, D], PK), PK),
        ("Th_cat8_first_in_file_cut", None, read(8, &[X, CH], K1), K1),
        (
            "three_catalogs_cut",
            None,
            read(12, &[X, CH], &["C"]),
            &["C"],
        ),
        (
            "cut_eof_after_first_piece",
            None,
            read(1, &[X, CAT, TR], &["C+Y", "пусто"]),
            &["C+Y", "пусто"],
        ),
        (
            "cut_eof_flate_mid",
            None,
            read(1, &[X, CAT, TR], &["C+Y", "пусто"]),
            &["C+Y", "пусто"],
        ),
        ("noend_then_catalog_cut", None, None, NONE),
        ("len_ref_wrong", None, read(1, &[L], P), P),
        ("dup_ok_xref_lenbad", None, read(1, &[L], P), P),
        ("no_endobj_stream", None, read(1, &[EO], P), P),
        ("no_endobj_dict_ok", None, read(1, &[EO], P), P),
        ("gen_entry1_body0", None, read(1, &[G], P), P),
        (
            "gen_entry1_body1",
            Some(&["C+Y", "no object"]),
            read(1, &[], &["C+Y", "no object"]),
            P,
        ),
        ("dupok_zero5", Some(&["ошибка", "M"]), read(1, &[], P), PK),
        (
            "dupok_zero3",
            Some(&["нечитаемо", "M"]),
            read(1, &[], P),
            PK,
        ),
        (
            "xref_zero_nobody",
            Some(&["C+Y", "ошибка"]),
            read(1, &[], &["C+Y", "ошибка"]),
            &["C+Y", "пусто"],
        ),
        ("xref_zero_unref", Some(P), read(1, &[], P), P),
        ("head_win_1018", Some(P), read(1, &[], P), P),
        ("head_win_1019", Some(P), read(1, &[], P), NONE),
        ("head_win_1024", None, None, NONE),
        ("head_win_1025", None, None, NONE),
        ("head_tok_1025", None, None, NONE),
        // A stream without `endstream` with a readable table (T9)
        ("tt_mid_endobj_nolen", None, read(1, &[TR], P), P),
        (
            "tt_mid_noendobj_nolen",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["M+K", "M"],
        ),
        ("tt_mid_endobj_badlen", None, read(1, &[TR], P), P),
        (
            "tt_mid_noendobj_badlen",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["M+K", "M"],
        ),
        ("tt_mid_endobj_lenok", None, read(1, &[L], P), P),
        (
            "tt_mid_noendobj_lenok",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["M+K", "M"],
        ),
        ("tt_last_endobj_nolen", None, read(1, &[TR], P), P),
        (
            "tt_last_noendobj_nolen",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["C+Y+K", "M"],
        ),
        ("tt_last_endobj_badlen", None, read(1, &[TR], P), P),
        (
            "tt_last_noendobj_badlen",
            None,
            read(1, &[TR], &["пусто", "M"]),
            &["пусто", "M"],
        ),
        ("tt_last_endobj_lenok", None, read(1, &[L], P), P),
        (
            "tt_last_noendobj_lenok",
            None,
            read(1, &[TR], &["пусто", "M"]),
            &["пусто", "M"],
        ),
        ("tt_midns_endobj_nolen", None, read(1, &[TR], P), P),
        (
            "tt_midns_noendobj_nolen",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["C+Y+K", "M"],
        ),
        ("tt_midns_endobj_badlen", None, read(1, &[TR], P), P),
        (
            "tt_midns_noendobj_badlen",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["C+Y+K", "M"],
        ),
        ("tt_midns_endobj_lenok", None, read(1, &[L], P), P),
        (
            "tt_midns_noendobj_lenok",
            None,
            read(1, &[TR], &["C+Y+K", "M"]),
            &["C+Y+K", "M"],
        ),
        // S1-133 P1 (`cases::size_adler32`); gs pages measured as `sz_xs_cont`.
        (
            "xs_size_beyond",
            Some(&["C+Y", "no object"]),
            read(1, &[], &["C+Y", "no object"]),
            P,
        ),
        // Measured as `fl_xref` and `fl_objstm`.
        ("xs_flate_badsum", None, read(1, &[A32], P), P),
        ("objstm_flate_badsum", None, read(1, &[A32], P), P),
    ]
}

/// The cases where the `gs()` expectation is not the gs pages, and the reason (brief, 'Divergences
/// from gs'; `measurements.md`, 'Part 1').
const DIFFERS: &[(&str, &str)] = &[
    (
        "cut_mid_obj4",
        "page 1 is the same (empty); body 4 is unreadable (R3, 'Index', item 2), the tree is P2 (refusal)",
    ),
    (
        "cut_mid_obj3",
        "(b): opens at file level, body 3 is unreadable; refusal — P2",
    ),
    ("size_small", "Т3: номер больше /Size отсутствует"),
    (
        "len_ref_missing",
        "В-0.1: /Length на отсутствующий — граница по endstream",
    ),
    (
        "no_endstream_endobj",
        "own category 'C+Y…M': the same data, in gs M paints over C and Y",
    ),
    (
        "ref_body_noentry",
        "T5: body without an entry — a read error",
    ),
    (
        "unterm_string",
        "S1-95, R5: page 2 is an unreadable body at a correct entry (`body`), a page error by S1-61 R11; gs measured one page",
    ),
    ("kids_cycle", "(b): the tree validates the model (R9, P2)"),
    ("page_no_type", "R9: the tree validates the model (P2)"),
    ("kids_missing_ref", "R9: the tree validates the model (P2)"),
    (
        "catalog_no_pages",
        "(b): the tree validates the model (R9, P2)",
    ),
    (
        "catalog_no_pages_shift",
        "(b): the tree validates the model (R9, P2)",
    ),
    (
        "gen_entry1_body1",
        "standard: a reference with a foreign generation — null (§7.3.10)",
    ),
    (
        "dupok_zero5",
        "T8: offset 0 — pointwise, page 2 by the table",
    ),
    (
        "dupok_zero3",
        "T8: offset 0 — pointwise, page 2 by the table",
    ),
    ("xref_zero_nobody", "T8: no body — a read error"),
    (
        "xs_size_beyond",
        "Table 15, Table 17: above /Size is missing; gs reads it",
    ),
    ("head_win_1019", "T4: own header window of 1 024"),
    (
        "tt_mid_noendobj_nolen",
        "T9: the body does not extend past the next table offset",
    ),
    (
        "tt_mid_noendobj_badlen",
        "T9: the body does not extend past the next table offset",
    ),
    (
        "tt_mid_noendobj_lenok",
        "T9: the body does not extend past the next table offset",
    ),
];

/// Pages for comparison with gs: `/Contents` to a missing object — an empty page.
fn like_gs(pages: &[&str]) -> Vec<String> {
    pages
        .iter()
        .map(|page| {
            String::from(if *page == "no object" {
                "пусто"
            } else {
                page
            })
        })
        .collect()
}

fn strings(pages: &[&str]) -> Vec<String> {
    pages.iter().map(|page| String::from(*page)).collect()
}

/// Step 8, checks (a), (a′), (b), (v): each case under `off()`, `gs()` and `gs()` without the
/// 'Choice' kinds gives the table's expectation; the `gs()` expectation is the gs pages, except
/// `DIFFERS`.
#[test]
fn cases_read_like_gs() {
    let built = cases::all()
        .into_iter()
        .chain(cases::size_adler32())
        .collect::<BTreeMap<_, _>>();
    let rows = table();
    assert_eq!(built.len(), rows.len(), "cases and table rows");
    assert_eq!(rows.len(), 80 - 3 + 58 + 18 + 3);
    let differs = DIFFERS.iter().copied().collect::<BTreeMap<_, _>>();
    let no_choice = Repair::only(Repair::gs().kinds().filter(|kind| kind.by_default()));
    let mut wrong = Vec::new();
    for (name, off, gs, measured) in rows {
        let Some(bytes) = built.get(name) else {
            wrong.push(format!("{name}: no builder"));
            continue;
        };
        // off()
        let got = open(bytes, Repair::off()).map(|file| {
            assert!(!file.repaired(), "{name}: off() fixed");
            inks(&file)
        });
        match (&got, off) {
            (Err(error), None) if error.kind == ErrorKind::Malformed => {}
            (Ok(pages), Some(want)) if *pages == strings(want) => {}
            _ => wrong.push(format!("{name}: off() — {got:?}, ждали {off:?}")),
        }
        // gs()
        let opened = open(bytes, Repair::gs());
        let got = opened
            .as_ref()
            .map(|file| (file.root().num, repair_codes(file), inks(file)))
            .map_err(|error| error.kind);
        let want = gs.map(|(root, codes, pages)| {
            (
                root,
                codes.iter().copied().collect::<BTreeSet<_>>(),
                strings(pages),
            )
        });
        match (&got, &want) {
            (Err(ErrorKind::Malformed), None) => {}
            (Ok(got), Some(want)) if got == want => {}
            _ => wrong.push(format!("{name}: gs() — {got:?}, ждали {want:?}")),
        }
        if let (Ok(file), Some((_, codes, _))) = (&opened, gs) {
            assert_eq!(file.repaired(), !codes.is_empty(), "{name}: repaired()");
        }
        // The default set (S1-95, R1): a 'Choice' kind is needed — a refusal with its name; `body`
        // or `objstm` — the refusal of off(); otherwise the same.
        let needs = gs
            .into_iter()
            .flat_map(|(_, codes, _)| codes.iter())
            .find_map(|code| {
                Repair::gs()
                    .kinds()
                    .find(|kind| !kind.by_default() && kind.code() == *code)
            });
        let safe = open(bytes, no_choice);
        let refusal = |error: &Error, kind: RepairKind| {
            if kind.choice() {
                error.message.contains(kind.name())
            } else {
                open(bytes, Repair::off()).err().as_ref() == Some(error)
            }
        };
        match (needs, &safe) {
            (Some(kind), Err(error)) if refusal(error, kind) => {}
            (None, Ok(file)) => {
                let same = Some((file.root().num, repair_codes(file), inks(file))) == want;
                if !same {
                    wrong.push(format!("{name}: without 'Choice' — not the same as gs()"));
                }
            }
            (None, Err(_)) if want.is_none() => {}
            _ => wrong.push(format!(
                "{name}: without 'Choice' — {:?}, needs kind {needs:?}",
                safe.as_ref().map(|_| ()).map_err(|error| &error.message)
            )),
        }
        // The gs measurement: the same, except the listed differences.
        let ours = gs.map_or_else(Vec::new, |(_, _, pages)| like_gs(pages));
        let same = ours == strings(measured);
        if same == differs.contains_key(name) {
            wrong.push(format!(
                "{name}: expected {ours:?}, gs {measured:?}, in DIFFERS: {}",
                differs.contains_key(name)
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} divergences:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    // Above `/Size` of an xref stream: missing with the note of Table 15, not a repair.
    let file = open(&built["xs_size_beyond"], Repair::gs()).unwrap();
    assert!(
        file.warnings()
            .iter()
            .any(|warning| warning.code == "pdf.size"),
        "xs_size_beyond: {:?}",
        file.warnings()
    );
    // A wrong adler32 of page content is read lazily: no open code, a repair warning once read.
    let file = open(&built["flate_badsum"], Repair::gs()).unwrap();
    inks(&file);
    assert!(
        file.repair_warnings()
            .iter()
            .any(|warning| warning.code == A32),
        "flate_badsum: {:?}",
        file.repair_warnings()
    );
}

/// A hang guard for the volume cases: not a measurement but a 'not quadratic' bound — a linear open
/// in debug takes seconds, quadratic work on 100,000 bodies takes many minutes. The ratio of time
/// to size is checked by `rebuild_bombs_are_linear` (`tests/repair.rs`).
const VOLUME_GUARD: std::time::Duration = std::time::Duration::from_secs(120);

/// Step 8, volume cases of §1: `big_noxref_50k` and `many_dup_100k` are read by rebuild, as gs does
/// (C+Y · M), equal bodies of one number — without `pdf.repair_duplicate` (R3); `big_noxref_200k` —
/// `pdf.limit` by `Limits::entries` (R8), not a hang and not a panic. `off()` — the refusal 'no
/// startxref' in all three.
#[test]
fn volume_cases_read_like_gs() {
    type Volume = (&'static str, Vec<u8>, Result<Gs, ErrorKind>);
    let rows: Vec<Volume> = vec![
        (
            "big_noxref_50k",
            cases::big_noxref(50_000),
            Ok(read(1, &[X, CAT], P)),
        ),
        (
            "big_noxref_200k",
            cases::big_noxref(200_000),
            Err(ErrorKind::Limit),
        ),
        (
            "many_dup_100k",
            cases::many_dup(100_000),
            Ok(read(1, &[X, CAT], P)),
        ),
    ];
    let no_choice = Repair::only(Repair::gs().kinds().filter(|kind| kind.by_default()));
    for (name, bytes, want) in rows {
        let off = open(&bytes, Repair::off()).map(|_| ());
        assert_eq!(
            off.map_err(|error| error.kind),
            Err(ErrorKind::Malformed),
            "{name}: off()"
        );
        let want = want.map(|gs| {
            gs.map(|(root, codes, pages)| {
                (
                    root,
                    codes.iter().copied().collect::<BTreeSet<_>>(),
                    strings(pages),
                )
            })
        });
        for (set, repair) in [("gs()", Repair::gs()), ("without 'Choice'", no_choice)] {
            let start = std::time::Instant::now();
            let got = open(&bytes, repair)
                .map(|file| Some((file.root().num, repair_codes(&file), inks(&file))))
                .map_err(|error| error.kind);
            let spent = start.elapsed();
            assert_eq!(got, want, "{name}: {set}");
            assert!(spent < VOLUME_GUARD, "{name}: {set} — {spent:?}");
        }
    }
}

/// The name of the environment variable of the 'child' mode and the label of its lines in the
/// output.
const CHILD: &str = "S161_DETERMINISM_CHILD";
const MARK: &str = "S161DET";

/// The result of reading a case in one line: the index, the page colourants, the unreadable bodies,
/// the warnings (after reading the pages) — or an open error.
fn digest(bytes: &[u8], repair: Repair) -> String {
    use sha2::{Digest, Sha256};
    let text = match open(bytes, repair) {
        Err(error) => format!("{error:?}"),
        Ok(file) => {
            let pages = inks(&file);
            format!(
                "{:?} {:?} {pages:?} {:?} {:?} {:?}",
                file.index(),
                file.root(),
                file.unreadable().collect::<Vec<_>>(),
                file.repaired(),
                file.warnings(),
            )
        }
    };
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The SHA-256 of the bytes of the full write of a file opened with `gs()`, or the kind and text of
/// the refusal (P2, check (g)).
fn saved(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let file = match open(bytes, Repair::gs()) {
        Ok(file) => file,
        Err(error) => return format!("open {:?} {}", error.kind, error.message),
    };
    match Store::from_file(file).save(&SaveOptions::default()) {
        Ok(saved) => Sha256::digest(&saved.bytes[..])
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        Err(error) => format!("save {:?} {}", error.kind, error.message),
    }
}

/// Check (e), R7: the test runs itself twice in the 'child' mode; the child prints a line per case
/// and set (`off()`, `gs()`) — the SHA-256 of the index, colourants, unreadable bodies and
/// warnings; the parent compares the lines of the children. `HashMap` has a different seed in
/// different processes: a dependence of the order on the hash gives different lines. The cases are
/// all from (a), (a′), `tt_*` and the volume ones. The SHA of the saved bytes is P2 (the write of
/// the repaired file is there).
/// The S1-95 and S1-107 builders pushed by [`cases_are_deterministic_across_processes`].
const EXTRA: usize = 9;

#[test]
fn cases_are_deterministic_across_processes() {
    if std::env::var_os(CHILD).is_some() {
        let mut built = cases::all();
        built.push(("big_noxref_50k", cases::big_noxref(50_000)));
        built.push(("big_noxref_200k", cases::big_noxref(200_000)));
        built.push(("many_dup_100k", cases::many_dup(100_000)));
        // S1-95: the builders of the new kinds (U2, U5, U6); `EXTRA` counts them.
        built.push(("exp_bbox", cases::exp_bbox()));
        built.push(("body_gt", cases::body_gt()));
        built.push(("body_unterm", cases::body_unterm()));
        for (name, objstm, xref) in [
            ("objstm_xxx", "XXXDecode", "FlateDecode"),
            ("objstm_lzw", "LZWDecode", "FlateDecode"),
            ("xrefstm_xxx", "FlateDecode", "XXXDecode"),
            ("xrefstm_lzw", "FlateDecode", "LZWDecode"),
            ("both_xxx", "XXXDecode", "XXXDecode"),
        ] {
            built.push((name, cases::objstm_filter(objstm, xref)));
        }
        // S1-107: the lost set of a broken `/ObjStm` must not depend on the hash order.
        built.push(("os_brk_mid", cases::os_brk_mid()));
        for (name, bytes) in built {
            for (set, repair) in [("off", Repair::off()), ("gs", Repair::gs())] {
                println!("{MARK}\t{name}\t{set}\t{}", digest(&bytes, repair));
            }
        }
        // P2: the saved bytes of the repaired file — the cases (a) under `gs()`.
        for (name, bytes) in cases::all() {
            println!("{MARK}\t{name}\tsave\t{}", saved(&bytes));
        }
        return;
    }
    let exe = std::env::current_exe().expect("test path");
    let child = || {
        let output = std::process::Command::new(&exe)
            .args([
                "--exact",
                "cases_are_deterministic_across_processes",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .output()
            .expect("launching the child process");
        assert!(output.status.success(), "child: {:?}", output.status);
        String::from_utf8_lossy(&output.stdout)
            .lines()
            // the first line follows the harness's 'test name ... ' without a line break
            .filter_map(|line| line.find(MARK).map(|at| String::from(&line[at..])))
            .collect::<Vec<_>>()
    };
    let (first, second) = (child(), child());
    assert_eq!(
        first.len(),
        (cases::all().len() + 3 + EXTRA) * 2 + cases::all().len(),
        "child lines"
    );
    let differ = first
        .iter()
        .zip(&second)
        .filter(|(a, b)| a != b)
        .map(|(a, b)| format!("{a}\n{b}"))
        .collect::<Vec<_>>();
    assert_eq!(first.len(), second.len());
    assert!(
        differ.is_empty(),
        "{} lines differ:\n{}",
        differ.len(),
        differ.join("\n")
    );
}
