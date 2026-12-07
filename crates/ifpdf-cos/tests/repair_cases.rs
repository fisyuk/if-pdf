//! Починка входа (бриф S1-61, П1, шаг 8): таблица ожиданий по всем случаям
//! `measurements.md` §1, §5 и `tt_*` для наборов `off()`, `gs()` и `gs()` без видов «Выбор».
//! Построители — `ifpdf_cos::testing::broken::cases`; столбец gs — замер gs 10.08.0
//! (`measurements.md`), отличия от него перечислены в `DIFFERS` с причиной.
//! Объёмные случаи §1 — `volume_cases_read_like_gs`; детерминизм в разных процессах
//! (Р7, проверка (е)) — `cases_are_deterministic_across_processes`.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::testing::broken::{cases, inks};
use ifpdf_cos::{Bytes, Error, ErrorKind, File, Limits, Repair, SaveOptions, Store};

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

/// Две страницы опорного файла.
const P: &[&str] = &["C+Y", "M"];
const PK: &[&str] = &["C+Y", "K"];
const K1: &[&str] = &["K"];
const NONE: &[&str] = &[];
/// Неверная adler32: данные распакованы целиком, распаковка — ошибка (Г12, как сейчас).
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

/// Ожидание `gs()`: корень, коды `pdf.repair_*` открытия, краски страниц; `None` — отказ.
type Gs = Option<(u32, &'static [&'static str], &'static [&'static str])>;
/// Случай: имя; краски `off()` (`None` — отказ); ожидание `gs()`; страницы gs 10.08.0.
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
        ("flate_badsum", Some(BADSUM), read(1, &[], BADSUM), P),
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
        ("unterm_string", None, None, &["C+Y"]),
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
        // Поток без `endstream` при читаемой таблице (Т9)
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
    ]
}

/// Случаи, где ожидание `gs()` — не страницы gs, и причина (бриф, «Расхождения с gs»;
/// `measurements.md`, «Посадка 1»).
const DIFFERS: &[(&str, &str)] = &[
    (
        "cut_mid_obj4",
        "стр. 1 та же (пусто); тело 4 нечитаемо (Р3, «Индекс», п. 2), дерево — П2 (отказ)",
    ),
    (
        "cut_mid_obj3",
        "(б): открывается на уровне файла, тело 3 нечитаемо; отказ — П2",
    ),
    ("size_small", "Т3: номер больше /Size отсутствует"),
    (
        "len_ref_missing",
        "В-0.1: /Length на отсутствующий — граница по endstream",
    ),
    (
        "no_endstream_endobj",
        "своя категория «C+Y…M»: те же данные, у gs M закрашивает C и Y",
    ),
    ("ref_body_noentry", "Т5: тело без записи — ошибка чтения"),
    (
        "flate_badsum",
        "Г12, как сейчас: данные те же, неверная сумма — ошибка распаковки",
    ),
    (
        "unterm_string",
        "исключён в (а): незакрытая строка — отказ при открытии",
    ),
    ("kids_cycle", "(б): дерево проверяет модель (Р9, П2)"),
    ("page_no_type", "Р9: дерево проверяет модель (П2)"),
    ("kids_missing_ref", "Р9: дерево проверяет модель (П2)"),
    ("catalog_no_pages", "(б): дерево проверяет модель (Р9, П2)"),
    (
        "catalog_no_pages_shift",
        "(б): дерево проверяет модель (Р9, П2)",
    ),
    (
        "gen_entry1_body1",
        "ст.: ссылка с чужим поколением — null (§7.3.10)",
    ),
    ("dupok_zero5", "Т8: смещение 0 — точечно, стр. 2 по таблице"),
    ("dupok_zero3", "Т8: смещение 0 — точечно, стр. 2 по таблице"),
    ("xref_zero_nobody", "Т8: тела нет — ошибка чтения"),
    ("head_win_1019", "Т4: своё окно заголовка 1 024"),
    (
        "tt_mid_noendobj_nolen",
        "Т9: тело не выходит за следующее смещение таблицы",
    ),
    (
        "tt_mid_noendobj_badlen",
        "Т9: тело не выходит за следующее смещение таблицы",
    ),
    (
        "tt_mid_noendobj_lenok",
        "Т9: тело не выходит за следующее смещение таблицы",
    ),
];

/// Страницы для сравнения с gs: `/Contents` на отсутствующий объект — пустая страница.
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

/// Шаг 8, проверки (а), (а′), (б), (в): каждый случай при `off()`, `gs()` и `gs()` без
/// видов «Выбор» даёт ожидание таблицы; ожидание `gs()` — страницы gs, кроме `DIFFERS`.
#[test]
fn cases_read_like_gs() {
    let built = cases::all().into_iter().collect::<BTreeMap<_, _>>();
    let rows = table();
    assert_eq!(built.len(), rows.len(), "случаев и строк таблицы");
    assert_eq!(rows.len(), 80 - 3 + 58 + 18);
    let differs = DIFFERS.iter().copied().collect::<BTreeMap<_, _>>();
    let no_choice = Repair::only(Repair::gs().kinds().filter(|kind| !kind.choice()));
    let mut wrong = Vec::new();
    for (name, off, gs, measured) in rows {
        let Some(bytes) = built.get(name) else {
            wrong.push(format!("{name}: нет построителя"));
            continue;
        };
        // off()
        let got = open(bytes, Repair::off()).map(|file| {
            assert!(!file.repaired(), "{name}: off() починен");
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
        // gs() без видов «Выбор»: нужен вид выбора — отказ с его именем, иначе то же.
        let needs = gs
            .into_iter()
            .flat_map(|(_, codes, _)| codes.iter())
            .find_map(|code| {
                Repair::gs()
                    .kinds()
                    .find(|kind| kind.choice() && kind.code() == *code)
            });
        let safe = open(bytes, no_choice);
        match (needs, &safe) {
            (Some(kind), Err(error)) if error.message.contains(kind.name()) => {}
            (None, Ok(file)) => {
                let same = Some((file.root().num, repair_codes(file), inks(file))) == want;
                if !same {
                    wrong.push(format!("{name}: без «Выбор» — не то же, что gs()"));
                }
            }
            (None, Err(_)) if want.is_none() => {}
            _ => wrong.push(format!(
                "{name}: без «Выбор» — {:?}, нужен вид {needs:?}",
                safe.as_ref().map(|_| ()).map_err(|error| &error.message)
            )),
        }
        // Замер gs: то же, кроме перечисленных отличий.
        let ours = gs.map_or_else(Vec::new, |(_, _, pages)| like_gs(pages));
        let same = ours == strings(measured);
        if same == differs.contains_key(name) {
            wrong.push(format!(
                "{name}: ожидание {ours:?}, gs {measured:?}, в DIFFERS: {}",
                differs.contains_key(name)
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} расхождений:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Сторож зависания для объёмных случаев: не замер, а граница «не квадратично» — линейное
/// открытие в debug занимает секунды, квадратичная работа на 100 000 тел — много минут.
/// Отношение времени к размеру проверяет `rebuild_bombs_are_linear` (`tests/repair.rs`).
const VOLUME_GUARD: std::time::Duration = std::time::Duration::from_secs(120);

/// Шаг 8, объёмные случаи §1: `big_noxref_50k` и `many_dup_100k` читаются перестройкой,
/// как у gs (C+Y · M), одинаковые тела одного номера — без `pdf.repair_duplicate` (Р3);
/// `big_noxref_200k` — `pdf.limit` по `Limits::entries` (Р8), а не зависание и не паника.
/// `off()` — отказ «нет startxref» во всех трёх.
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
    let no_choice = Repair::only(Repair::gs().kinds().filter(|kind| !kind.choice()));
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
        for (set, repair) in [("gs()", Repair::gs()), ("без «Выбор»", no_choice)] {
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

/// Имя переменной окружения режима «ребёнок» и метка его строк в выводе.
const CHILD: &str = "S161_DETERMINISM_CHILD";
const MARK: &str = "S161DET";

/// Итог чтения случая одной строкой: индекс, краски страниц, нечитаемые тела,
/// предупреждения (после чтения страниц) — или ошибка открытия.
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

/// SHA-256 байтов полной записи файла, открытого с `gs()`, или вид и текст отказа (П2,
/// проверка (г)).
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

/// Проверка (е), Р7: тест запускает сам себя дважды в режиме «ребёнок»; ребёнок печатает
/// по строке на случай и набор (`off()`, `gs()`) — SHA-256 индекса, красок, нечитаемых тел
/// и предупреждений; родитель сравнивает строки детей. У `HashMap` в разных процессах
/// разное зерно: зависимость порядка от хеша даёт разные строки. Случаи — все из (а), (а′),
/// `tt_*` и объёмные. SHA сохранённых байтов — П2 (запись починенного — там).
#[test]
fn cases_are_deterministic_across_processes() {
    if std::env::var_os(CHILD).is_some() {
        let mut built = cases::all();
        built.push(("big_noxref_50k", cases::big_noxref(50_000)));
        built.push(("big_noxref_200k", cases::big_noxref(200_000)));
        built.push(("many_dup_100k", cases::many_dup(100_000)));
        for (name, bytes) in built {
            for (set, repair) in [("off", Repair::off()), ("gs", Repair::gs())] {
                println!("{MARK}\t{name}\t{set}\t{}", digest(&bytes, repair));
            }
        }
        // П2: сохранённые байты починенного — случаи (а) при `gs()`.
        for (name, bytes) in cases::all() {
            println!("{MARK}\t{name}\tsave\t{}", saved(&bytes));
        }
        return;
    }
    let exe = std::env::current_exe().expect("путь теста");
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
            .expect("запуск ребёнка");
        assert!(output.status.success(), "ребёнок: {:?}", output.status);
        String::from_utf8_lossy(&output.stdout)
            .lines()
            // первая строка идёт за «test имя ... » обвязки без перевода строки
            .filter_map(|line| line.find(MARK).map(|at| String::from(&line[at..])))
            .collect::<Vec<_>>()
    };
    let (first, second) = (child(), child());
    assert_eq!(
        first.len(),
        (cases::all().len() + 3) * 2 + cases::all().len(),
        "строк ребёнка"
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
        "{} строк различаются:\n{}",
        differ.len(),
        differ.join("\n")
    );
}
