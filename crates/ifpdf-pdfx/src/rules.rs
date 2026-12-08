//! The PDF/X rules table (R2): all identifiers of `requirements.md` sections 1–4, except the rows
//! 'queued', with clauses by part. A clause is written as '15930-<part> <clause>'; a part to which
//! the rule does not apply is not named in `clauses`. One status for all parts: a variant for an
//! old part before P6 gives `unchecked` (lib.rs, `run`).
use ifpdf_conform::{Rule, Scope, Status, Strength};

use crate::{Check, X1_2001, X1a2001, X1a2003, X3_2002, X3_2003, X4, X4p};
use crate::{
    base, boxes, color, fonts, gstate, intent, interactive, jpx, meta, names, oc, ops, streams,
    transparency,
};

const OK: Status = Status::Checked;

/// A rule: id, severity, walk, status, check, clauses by part. Abbreviations of parts: `x4` — X-4
/// and X-4p in one clause, `x4only` — X-4 only, `x4p` — X-4p only, `x1` — X-1 and X-1a:2001 in one
/// clause, `x3a` — X-3:2002, `x1b` — X-1a:2003, `x3b` — X-3:2003.
macro_rules! rule {
    ($id:literal, $strength:ident, $scope:ident, $status:expr, $check:expr,
     [$($items:tt)*]) => {
        (
            Rule {
                id: $id,
                clauses: clauses!(@acc [] $($items)*),
                strength: Strength::$strength,
                scope: Scope::$scope,
                status: $status,
            },
            $check,
        )
    };
}

macro_rules! clauses {
    (@acc [$($done:expr,)*]) => { &[$($done,)*] };
    (@acc [$($done:expr,)*] x4 $c:literal $(, $($rest:tt)*)?) => {
        clauses!(@acc [$($done,)* (&X4, concat!("15930-7 ", $c)), (&X4p, concat!("15930-7 ", $c)),] $($($rest)*)?)
    };
    (@acc [$($done:expr,)*] x4only $c:literal $(, $($rest:tt)*)?) => {
        clauses!(@acc [$($done,)* (&X4, concat!("15930-7 ", $c)),] $($($rest)*)?)
    };
    (@acc [$($done:expr,)*] x4p $c:literal $(, $($rest:tt)*)?) => {
        clauses!(@acc [$($done,)* (&X4p, concat!("15930-7 ", $c)),] $($($rest)*)?)
    };
    (@acc [$($done:expr,)*] x1 $c:literal $(, $($rest:tt)*)?) => {
        clauses!(@acc [$($done,)* (&X1_2001, concat!("15930-1 ", $c)), (&X1a2001, concat!("15930-1 ", $c)),] $($($rest)*)?)
    };
    (@acc [$($done:expr,)*] x3a $c:literal $(, $($rest:tt)*)?) => {
        clauses!(@acc [$($done,)* (&X3_2002, concat!("15930-3 ", $c)),] $($($rest)*)?)
    };
    (@acc [$($done:expr,)*] x1b $c:literal $(, $($rest:tt)*)?) => {
        clauses!(@acc [$($done,)* (&X1a2003, concat!("15930-4 ", $c)),] $($($rest)*)?)
    };
    (@acc [$($done:expr,)*] x3b $c:literal $(, $($rest:tt)*)?) => {
        clauses!(@acc [$($done,)* (&X3_2003, concat!("15930-6 ", $c)),] $($($rest)*)?)
    };
}

const NONE: Check = Check::None;

/// All rules of the PDF/X set in the order of `requirements.md`.
pub static RULES: &[(Rule, Check)] = &[
    rule!("pdfx.preseparated", Shall, Content,
        Status::NotChecked { reason: "cannot be decided by the file: a one-colour book cannot be told from a preseparated one (T3)" },
        NONE, [x4 "6.1.2", x1 "6.2", x3a "6.1", x1b "6.1", x3b "6.1"]),
    rule!("pdfx.single_condition", Shall, Document,
        Status::NotChecked { reason: "'prepared for one output condition' cannot be decided by the file" },
        NONE, [x4 "6.3", x3a "6.1", x3b "6.1"]),
    rule!("pdfx.oi.channels", Shall, Document, OK, Check::Fn(intent::channels),
        [x4 "6.4.1", x1 "6.3.2", x1b "6.2.2"]),
    rule!("pdfx.oi.count", Shall, Document, OK, Check::Fn(intent::count),
        [x4 "6.4.2.1", x1 "6.3.2", x3a "6.2.2", x1b "6.2.2", x3b "6.2.2"]),
    rule!("pdfx.oi.identifier", Shall, Document, OK, Check::Fn(intent::identifier),
        [x4 "6.4.2.1", x1 "6.3.2", x3a "6.2.2", x1b "6.2.2", x3b "6.2.2"]),
    rule!("pdfx.oi.custom", Should, Document, OK, Check::Fn(intent::custom), [x4 "6.4.2.1"]),
    rule!("pdfx.oi.registry_name", Shall, Document, OK, Check::Fn(intent::registry_name),
        [x4 "6.4.2.1", x1 "6.3.2", x3a "6.2.2", x1b "6.2.2", x3b "6.2.2"]),
    rule!("pdfx.oi.registry_entry", Shall, Document, OK, Check::Fn(intent::registry_entry),
        [x4 "6.4.2.1", x1 "6.3.2", x1b "6.2.2", x3b "6.2.2"]),
    rule!("pdfx.oi.registry_url", Should, Document, OK, Check::Fn(intent::registry_url),
        [x4 "6.4.2.1", x1 "6.3.2", x1b "6.2.2", x3b "6.2.2"]),
    rule!("pdfx.oi.profile_embedded", Shall, Document, OK, Check::Fn(intent::profile_embedded),
        [x4only "6.4.2.1", x1 "6.3.2", x3a "6.2.2", x1b "6.2.2", x3b "6.2.2"]),
    rule!("pdfx.oi.profile_class", Shall, Document, OK, Check::Fn(intent::profile_class),
        [x4 "6.4.2.1", x3a "6.2.2", x1b "6.2.2", x3b "6.2.2"]),
    rule!("pdfx.oi.profile_version", Shall, Document, OK, Check::Fn(intent::profile_version),
        [x4 "6.4.2.1", x1 "6.3.2", x3a "6.2.2", x1b "6.2.2", x3b "6.2.2"]),
    rule!("pdfx.oi.condition", Should, Document, OK, Check::Fn(intent::condition),
        [x4 "6.4.2.1", x1 "6.3.2", x1b "6.2.2", x3b "6.2.2"]),
    rule!("pdfx.oi.info", Shall, Document, OK, Check::Fn(intent::info),
        [x4 "6.4.2.1 NOTE 7", x3a "6.2.2"]),
    rule!("pdfx.color.device_space", Shall, Content, OK, Check::Fn(color::device_space),
        [x4 "6.4.3.2", x1 "6.3.1", x1b "6.2.1", x3a "6.2.3", x3b "6.2.3"]),
    rule!("pdfx.color.icc_version", Shall, Content, OK, Check::Fn(color::icc_version), [x4 "6.4.3.3"]),
    rule!("pdfx.color.icc_cmyk_opm", Shall, Content, OK, Check::Fn(color::icc_cmyk_opm), [x4 "6.4.3.3"]),
    rule!("pdfx.color.icc_same_as_oi", Shall, Content, OK, Check::Fn(color::icc_same_as_oi), [x4 "6.4.3.3"]),
    rule!("pdfx.color.devicen_colorants", Shall, Content, OK, Check::Fn(color::devicen_colorants), [x4 "6.4.3.4"]),
    rule!("pdfx.color.separation_consistent", Shall, Content, OK, Check::Fn(color::separation_consistent),
        [x4 "6.4.3.4", x3a "6.2.7 NOTE 2"]),
    rule!("pdfx.color.spot_name_confusing", Should, Content, OK, Check::Fn(color::spot_name_confusing),
        [x4 "6.4.3.4", x1 "6.3.3 NOTE", x1b "6.2.3 NOTE"]),
    rule!("pdfx.color.process_space", Shall, Content, OK, Check::Fn(color::process_space), [x4 "6.4.3.4"]),
    rule!("pdfx.color.mixing_dotgain", Shall, Content, OK, Check::Fn(color::mixing_dotgain), [x4 "6.4.3.4"]),
    rule!("pdfx.color.mixing_consistent", Shall, Content, OK, Check::Fn(color::mixing_consistent), [x4 "6.4.3.4"]),
    rule!("pdfx.font.embedded", Shall, Fonts, OK, Check::Fn(fonts::embedded),
        [x4 "6.5.1", x1 "6.4", x1b "6.3", x3a "6.3", x3b "6.3"]),
    rule!("pdfx.font.notdef", Shall, Fonts, OK, Check::Fn(fonts::notdef), [x4 "6.5.2"]),
    rule!("pdfx.font.widths", Shall, Fonts, OK, Check::Fn(fonts::widths), [x4 "6.5.3"]),
    rule!("pdfx.font.truetype_encoding", Shall, Fonts, OK, Check::Fn(fonts::truetype_encoding),
        [x4 "6.5.4"]),
    rule!("pdfx.name.utf8", Shall, Bytes, OK, Check::Fn(names::utf8), [x4 "6.6"]),
    rule!("pdfx.name.escaped", Shall, Bytes, OK, Check::Fn(names::escaped), [x4 "6.6"]),
    rule!("pdfx.external.opi", Shall, Objects, OK, Check::Fn(streams::opi),
        [x4 "6.7", x1 "6.5", x3a "6.15", x3b "6.4"]),
    rule!("pdfx.external.ref", Shall, Objects, OK, Check::Fn(streams::reference), [x4 "6.7", x3a "6.15", x3b "6.4"]),
    rule!("pdfx.external.filespec_ef", Shall, Objects, OK, Check::Fn(streams::filespec_ef), [x4 "6.7"]),
    rule!("pdfx.external.stream_f", Shall, Objects, OK, Check::Fn(streams::stream_f),
        [x4 "6.7", x1 "6.2", x3a "6.15", x3b "6.4"]),
    rule!("pdfx.filter.allowed", Shall, Objects, OK, Check::Fn(streams::filter),
        [x4 "6.8", x1 "6.8", x1b "6.5", x3a "6.4", x3b "6.5"]),
    rule!("pdfx.filter.codec_conformance", Shall, Objects,
        Status::NotChecked { reason: "the conformance of the codec to the standard is the parse by the engine: a decompression error is a refusal" },
        NONE, [x4 "6.8"]),
    rule!("pdfx.trapped.value", Shall, Document, OK, Check::Fn(meta::trapped_value),
        [x4 "6.9", x1 "6.9", x1b "6.6", x3a "6.5", x3b "6.6"]),
    rule!("pdfx.trapped.trapnet", Shall, Document, OK, Check::Fn(meta::trapped_trapnet),
        [x4 "6.9", x1 "6.9", x1b "6.6", x3a "6.5", x3b "6.6"]),
    rule!("pdfx.trapped.trapnet_keys", Shall, Document, OK, Check::Fn(meta::trapnet_keys),
        [x4 "6.9", x1 "6.9", x1b "6.6", x3a "6.5", x3b "6.6"]),
    rule!("pdfx.meta.present", Shall, Document, OK, Check::Fn(meta::present), [x4 "6.10.1"]),
    rule!("pdfx.meta.prefixes", Shall, Document, OK, Check::Fn(meta::prefixes), [x4 "6.10.1"]),
    rule!("pdfx.meta.unfiltered", Shall, Objects, OK, Check::Fn(meta::unfiltered), [x4 "6.10.1"]),
    rule!("pdfx.meta.info_xmp", Shall, Document, OK, Check::Fn(meta::info_xmp), [x4 "6.10.2"]),
    rule!("pdfx.meta.version_encoding", Shall, Document, OK, Check::Fn(meta::version_encoding),
        [x4 "6.10.2"]),
    rule!("pdfx.meta.creator_single", Shall, Document, OK, Check::Fn(meta::creator_single),
        [x4 "6.10.2"]),
    rule!("pdfx.meta.packet_header", Shall, Document, OK, Check::Fn(meta::packet_header),
        [x4 "6.10.3"]),
    rule!("pdfx.meta.file_ids", Shall, Document, OK, Check::Fn(meta::file_ids), [x4 "6.10.4"]),
    rule!("pdfx.meta.document_uuid", Should, Document, OK, Check::Fn(meta::document_uuid),
        [x4 "6.10.4"]),
    rule!("pdfx.meta.required", Shall, Document, OK, Check::Fn(meta::required), [x4 "6.10.4"]),
    rule!("pdfx.meta.recommended", Should, Document, OK, Check::Fn(meta::recommended),
        [x4 "6.10.4"]),
    rule!("pdfx.trailer.id", Shall, Document, OK, Check::Fn(meta::trailer_id),
        [x4 "6.10.4", x1 "6.13", x1b "6.7", x3a "6.6", x3b "6.7"]),
    rule!("pdfx.meta.wellformed", Shall, Document, OK, Check::Fn(meta::wellformed),
        [x4 "6.10.6"]),
    rule!("pdfx.id.version", Shall, Document, OK, Check::Fn(meta::id_version),
        [x4only "6.11", x4p "A.3", x1 "6.13", x1b "6.7", x3a "6.6", x3b "6.7"]),
    rule!("pdfx.id.other_pdfxid", Shall, Document, OK, Check::Fn(meta::other_pdfxid),
        [x4 "6.11"]),
    rule!("pdfx.id.conformance_key", Shall, Document, OK, Check::Fn(meta::conformance_key),
        [x4 "6.11", x1 "6.13"]),
    rule!("pdfx.boxes.trim_xor_art", Shall, Objects, OK, Check::Fn(boxes::trim_xor_art),
        [x4 "6.12", x1 "6.14", x1b "6.8", x3b "6.8"]),
    rule!("pdfx.boxes.nesting", Shall, Objects, OK, Check::Fn(boxes::nesting),
        [x4 "6.12", x1 "6.14", x1b "6.8", x3a "6.7", x3b "6.8"]),
    rule!("pdfx.boxes.prefer_trim", Should, Objects, OK, Check::Fn(boxes::prefer_trim),
        [x4 "6.12", x1 "6.14", x1b "6.8", x3b "6.8"]),
    rule!("pdfx.gs.transfer", Shall, Objects, OK, Check::Fn(gstate::transfer),
        [x4 "6.13", x1 "6.15", x1b "6.9", x3a "6.8", x3b "6.9"]),
    rule!("pdfx.gs.halftone", Shall, Objects, OK, Check::Fn(gstate::halftone),
        [x4 "6.13", x1 "6.15", x1b "6.9", x3a "6.8", x3b "6.9"]),
    rule!("pdfx.ps.xobject", Shall, Objects, OK, Check::Fn(streams::ps_xobject),
        [x4 "6.14", x1 "6.16", x1b "6.10", x3a "6.9", x3b "6.10"]),
    rule!("pdfx.encrypt", Shall, Document, OK, Check::Fn(meta::encrypt),
        [x4 "6.15", x1 "6.17", x1b "6.11", x3a "6.10", x3b "6.11"]),
    rule!("pdfx.perms", Shall, Document, OK, Check::Fn(meta::perms), [x4 "6.15"]),
    rule!("pdfx.image.alternates_default", Shall, Objects, OK, Check::Fn(streams::alternates_default),
        [x4 "6.16", x1 "6.18", x1b "6.12", x3a "6.11", x3b "6.12"]),
    rule!("pdfx.image.alternates_same_area", Shall, Objects,
        Status::NotChecked { reason: "needs a comparison of pictures (render), not of information" },
        NONE, [x4 "6.16", x1 "6.18", x1b "6.12", x3a "6.11", x3b "6.12"]),
    rule!("pdfx.annot.outside", Shall, Objects, OK, Check::Fn(boxes::annot_outside),
        [x4 "6.17", x1 "6.19", x1b "6.13", x3a "6.12", x3b "6.13"]),
    rule!("pdfx.actions", Shall, Objects, OK, Check::Fn(interactive::actions),
        [x4 "6.18", x1 "6.20", x1b "6.14", x3a "6.13", x3b "6.14"]),
    rule!("pdfx.content.unknown_operator", Shall, Content, OK, Check::Fn(ops::unknown_operator),
        [x4 "6.19", x1 "6.21", x1b "6.15", x3a "6.9, 6.14", x3b "6.15"]),
    rule!("pdfx.content.bx", Should, Content, OK, Check::Fn(ops::bx),
        [x4 "6.19", x1 "6.21", x1b "6.15", x3a "6.14", x3b "6.15"]),
    rule!("pdfx.gs.blend_mode", Shall, Objects, OK, Check::Fn(gstate::blend_mode),
        [x4 "6.20"]),
    rule!("pdfx.viewer_prefs", Shall, Objects, OK, Check::Fn(boxes::viewer_prefs),
        [x4 "6.21", x1b "6.17", x3b "6.17"]),
    rule!("pdfx.presentations", Shall, Objects, OK, Check::Fn(interactive::presentations),
        [x4 "6.22"]),
    rule!("pdfx.intent", Shall, Objects, OK, Check::Fn(gstate::intent), [x4 "6.23"]),
    rule!("pdfx.oc.name", Shall, Objects, OK, Check::Fn(oc::name), [x4 "6.24"]),
    rule!("pdfx.oc.order", Shall, Objects, OK, Check::Fn(oc::order), [x4 "6.24"]),
    rule!("pdfx.oc.as", Shall, Objects, OK, Check::Fn(oc::auto_state), [x4 "6.24"]),
    rule!("pdfx.limits.integer", Shall, Content, OK, Check::Fn(ops::integer), [x4 "6.25"]),
    rule!("pdfx.limits.real", Shall, Content, OK, Check::Fn(ops::real), [x4 "6.25"]),
    rule!("pdfx.limits.string", Shall, Content, OK, Check::Fn(ops::string), [x4 "6.25"]),
    rule!("pdfx.limits.name", Shall, Content, OK, Check::Fn(ops::name), [x4 "6.25"]),
    rule!("pdfx.limits.objects", Shall, Content, OK, Check::Fn(ops::objects), [x4 "6.25"]),
    rule!("pdfx.limits.q_depth", Shall, Content, OK, Check::Fn(ops::q_depth), [x4 "6.25"]),
    rule!("pdfx.limits.devicen", Shall, Content, OK, Check::Fn(ops::devicen), [x4 "6.25"]),
    rule!("pdfx.limits.cid", Shall, Content, OK, Check::Fn(ops::cid), [x4 "6.25"]),
    rule!("pdfx.xfa", Shall, Objects, OK, Check::Fn(interactive::xfa), [x4 "6.26"]),
    rule!("pdfx.jpx.channels", Shall, Objects, OK, Check::Fn(jpx::channels), [x4 "6.27"]),
    rule!("pdfx.jpx.colr_count", Shall, Objects, OK, Check::Fn(jpx::colr_count), [x4 "6.27"]),
    rule!("pdfx.jpx.ciejab", Shall, Objects, OK, Check::Fn(jpx::ciejab), [x4 "6.27"]),
    rule!("pdfx.jpx.depth", Shall, Objects, OK, Check::Fn(jpx::depth), [x4 "6.27"]),
    rule!("pdfx.jpx.baseline", Shall, Objects,
        Status::NotChecked { reason: "there is no text of ISO 15444-2 (T17)" }, NONE, [x4 "6.27"]),
    rule!("pdfx.x4p.set", Shall, Document, OK, Check::Fn(intent::x4p_set), [x4p "A.1"]),
    rule!("pdfx.x4p.profile_ref", Shall, Document, OK, Check::Fn(intent::x4p_profile_ref),
        [x4p "A.2"]),
    rule!("pdfx.info.required", Shall, Document, OK, Check::Fn(meta::info_required),
        [x1 "6.13", x1b "6.7", x3a "6.6", x3b "6.7"]),
    rule!("pdfx.info.recommended", Should, Document, OK, Check::Fn(meta::info_recommended),
        [x1 "6.13", x1b "6.7", x3a "6.6", x3b "6.7"]),
    rule!("pdfx.color.colorimetric_forbidden", Shall, Content, OK, Check::Fn(color::colorimetric_forbidden),
        [x1 "6.3.1", x1b "6.2.1"]),
    rule!("pdfx.color.alt_space", Shall, Content, OK, Check::Fn(color::alt_space), [x1 "6.3.3", x1b "6.2.3"]),
    rule!("pdfx.color.default_forbidden", Shall, Content, OK, Check::Fn(color::default_forbidden),
        [x1 "6.3.1", x1b "6.2.1 NOTE"]),
    rule!("pdfx.oi.registry_required", Shall, Document, OK, Check::Fn(intent::registry_required),
        [x1 "6.3.2", x3a "6.2.2"]),
    rule!("pdfx.oi.profile_atob1", Shall, Document, OK, Check::Fn(intent::profile_atob1),
        [x1 "6.3.2"]),
    rule!("pdfx.font.embeddable", Should, Fonts, OK, Check::Fn(fonts::embeddable),
        [x1 "6.4", x1b "6.3", x3a "6.3", x3b "6.3"]),
    rule!("pdfx.filter.image_only", Shall, Objects, OK, Check::Fn(streams::image_only),
        [x1 "6.8"]),
    rule!("pdfx.intent.forbidden", Should, Objects, OK, Check::Fn(gstate::intent_forbidden),
        [x1 "Annex A"]),
    rule!("pdfx.transparency.smask", Shall, Objects, OK, Check::Fn(transparency::smask),
        [x1 "(base PDF 1.3)", x1b "6.16", x3a "Annex D", x3b "6.16"]),
    rule!("pdfx.transparency.group", Shall, Objects, OK, Check::Fn(transparency::group),
        [x1 "(base PDF 1.3)", x1b "6.16", x3a "Annex D", x3b "6.16"]),
    rule!("pdfx.transparency.blend", Shall, Objects, OK, Check::Fn(transparency::blend),
        [x1 "(base PDF 1.3)", x1b "6.16", x3a "Annex D", x3b "6.16"]),
    rule!("pdfx.transparency.alpha", Shall, Objects, OK, Check::Fn(transparency::alpha),
        [x1 "(base PDF 1.3)", x1b "6.16", x3a "Annex D", x3b "6.16"]),
    rule!("pdfx.base.beyond", Shall, Bytes, OK, Check::Fn(base::beyond),
        [x1 "(base PDF 1.3)", x1b "(base PDF 1.4)", x3a "(base PDF 1.3)", x3b "(base PDF 1.4)"]),
    rule!("pdfx.external.filespec_none", Shall, Objects, OK, Check::Fn(streams::filespec_none),
        [x1b "6.4", x3a "6.15", x3b "6.4"]),
    rule!("pdfx.color.default_colorimetric", Shall, Content, OK, Check::Fn(color::default_colorimetric),
        [x3a "6.2.3", x3b "6.2.3"]),
];
