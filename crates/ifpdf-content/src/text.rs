//! Текст (§9.4): текстовый объект, состояние, показ глифов пачками, глифы Type 3,
//! текстовая обтравка.
//!
//! Положение идёт двумя цепочками с общими решениями чтения (бриф S1-18, Р7): точная —
//! `f64` по стандарту (§9.4.4), gs — по `docs/research/25_gs_text_rules.md` §10:
//! числа текстового состояния во `f32`, текущая точка устройства в `f64`, начало глифа
//! в 24.8, сдвиг в 24.8 с усечением по слагаемым, числа `TJ` в `f64`, возврат в Tm
//! через `f32` после строки.
use std::sync::Arc;

use ifpdf_model::{Category, Error, Name, Object, Value};

use crate::census::Feature;
use crate::content::Content;
use crate::events::{PaintKind, StreamRef};
use crate::font::{CMapKind, Font, FontKind, Glyph, GlyphGs, Num, Refusal, Width};
use crate::force::Dropped;
use crate::matrix::Matrix;
use crate::memo::{ENTRY, Owner, Place};
use crate::ops::{Arg, Cell, name_of, num};
use crate::read::{gs_number, number};
use crate::run::{At, Cont, Level, NewFrame, Run, ScopeData, TextObject, quoted};
use crate::state::{Clip, GState};

/// Наибольшая пачка глифов одного события (бриф S1-12, п. 2).
pub(crate) const BATCH: usize = 65_536;

/// Тексты `pdf.by_standard` чтения текста (решение Ильи 2026-11-29 «стандарт сильнее
/// gs»; бриф S1-18, шаг 5): раз на страницу каждый — запись без места.
const TR3_ADVANCE: Clause = Clause {
    bit: 1,
    text: "showing in mode 3 moves the position (ISO 32000-1 §9.4.4); gs does not: the following glyphs of the BT are in another place",
};
const HIDDEN_ADVANCE: Clause = Clause {
    bit: 1 << 1,
    text: "hidden showing moves the position (ISO 32000-1 §8.11.3.1); gs does not execute hidden content: the following glyphs of the BT are in another place",
};
const HIDDEN_CLIP: Clause = Clause {
    bit: 1 << 2,
    text: "hidden glyphs enter the text clipping (ISO 32000-1 §8.11.3.1); gs does not do so",
};
const T3_WIDTH: Clause = Clause {
    bit: 1 << 3,
    text: "width of a Type 3 code outside FirstChar…LastChar is 0 (ISO 32000-1 Table 112); gs uses /MissingWidth: the following glyphs are in another place",
};
const T3_NO_PROC: Clause = Clause {
    bit: 1 << 4,
    text: "name of a Type 3 code is not in /CharProcs: there is no glyph (ISO 32000-1 §9.6.5); gs draws /.notdef",
};
/// The text of `pdf.by_standard` for clipping without glyphs, shared with the renderer (clipping
/// from glyphs without an outline): repeats on a page merge into one entry.
pub const CLIP_NO_GLYPHS: &str =
    "text clipping without glyphs does not clip (ISO 32000-1 §9.3.6); gs clips everything";
const CLIP_EMPTY: Clause = Clause {
    bit: 1 << 5,
    text: CLIP_NO_GLYPHS,
};
/// The text of `pdf.by_standard` for an invalid or unmapped CMap code (brief S1-41, R2; the gs
/// measurement is in `measurements.md`, 'Step 2.1').
pub const CMAP_CODE_TEXT: &str = "invalid or unmapped code of a Type0 string: the CID by ISO 32000-1 §9.7.6.2–9.7.6.3 (notdef entry, else 0); gs splits such codes differently";
const CMAP_CODE: Clause = Clause {
    bit: 1 << 6,
    text: CMAP_CODE_TEXT,
};
const CLAUSES: [Clause; 7] = [
    TR3_ADVANCE,
    HIDDEN_ADVANCE,
    HIDDEN_CLIP,
    T3_WIDTH,
    T3_NO_PROC,
    CLIP_EMPTY,
    CMAP_CODE,
];

/// Пункт `pdf.by_standard` чтения текста: бит во множестве [`Clauses`] и текст записи.
#[derive(Clone, Copy, Debug)]
struct Clause {
    bit: u8,
    text: &'static str,
}

/// Множество пунктов чтения текста без выделения памяти: сказанные на странице
/// (`Run::said`) и сдвиги положения, которых у gs нет (`TextObject::moved`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Clauses(u8);

impl Clauses {
    /// Добавить пункт; `true` — его не было.
    fn insert(&mut self, clause: Clause) -> bool {
        let new = self.0 & clause.bit == 0;
        self.0 |= clause.bit;
        new
    }

    fn iter(self) -> impl Iterator<Item = Clause> {
        CLAUSES.into_iter().filter(move |c| self.0 & c.bit != 0)
    }
}

/// `pdf.by_standard` страницы: без места, раз на страницу — по флагу, без записи и
/// выделения памяти у повтора (ревью диффа шага 5, п. 7).
fn by_standard(run: &mut Run<'_, '_>, clause: Clause) {
    if !run.said.insert(clause) {
        return;
    }
    let object = run.page.id();
    run.memo.notes.push(ifpdf_model::Warning {
        code: crate::BY_STANDARD,
        text: clause.text.into(),
        object,
        offset: None,
    });
}

/// Показ текста, который может прерваться глифом Type 3.
pub(crate) struct Show {
    font: Arc<Font>,
    item: usize,
    byte: usize,
    name: Vec<u8>,
    operands: Vec<Object>,
    at: At,
    batch: Vec<Glyph>,
    /// Вес и оценка байтов операндов: считаются при первом откладывании.
    weight: Option<(usize, usize)>,
    /// Цепочка gs строки; `None` — позиции неизвестны.
    chain: Option<Chain>,
    /// Tm и известность позиции до оператора: к ним возвращает ошибка показа gs (Н11).
    before: (Matrix, bool),
    /// `Tr` 2, 6 с заливкой узором-плиткой: пачка, чья обводка рисуется после плиток
    /// заливки (бриф S1-49, посадка 3). Пачка — один глиф (§9.3.6), в режиме gs — строка.
    stroke_late: Option<Vec<Glyph>>,
}

/// Цепочка положения gs на время строки (`research/25` §10.1): матрица показа
/// M = [fs·Th 0 0 fs 0 Ts] × Tm × CTM во `f32` и текущая точка устройства в `f64`.
#[derive(Clone, Copy, Debug)]
struct Chain {
    matrix: [f32; 6],
    point: [f64; 2],
    /// FontMatrix·(1, 0) программы Type 1 или CFF ([`crate::events::Sink::font_matrix`]).
    program: Option<[f32; 2]>,
}

impl Chain {
    /// Линейная часть M в `f64`.
    fn linear(&self) -> [f64; 4] {
        let [a, b, c, d, ..] = self.matrix.map(f64::from);
        [a, b, c, d]
    }

    /// Вектор (u, v) пространства Trm в 24.8 устройства по слагаемым, каждое с
    /// усечением к нулю (§10.2 п. 3, §10.4).
    fn fixed(&self, u: f64, v: f64) -> [i64; 2] {
        let [xx, xy, yx, yy] = self.linear();
        let t = |p: f64| (p * 256.0).trunc() as i64;
        [
            t(u * xx).saturating_add(t(v * yx)),
            t(u * xy).saturating_add(t(v * yy)),
        ]
    }

    /// Сдвиг текущей точки на 24.8.
    fn advance(&mut self, by: [i64; 2]) {
        self.point[0] += by[0] as f64 / 256.0;
        self.point[1] += by[1] as f64 / 256.0;
    }

    /// Начало глифа: `round½↑(v·256)` текущей точки (§3).
    fn origin(&self) -> [i64; 2] {
        self.point.map(|v| (v * 256.0 + 0.5).floor() as i64)
    }
}

impl Show {
    /// Вес и оценка байтов операндов отложенного показа.
    pub(crate) fn weight(&self) -> (usize, usize) {
        self.weight.unwrap_or((0, 0))
    }

    /// Элементы показа — из последнего операнда, без копии: строка `Tj`, `'`, `"` или
    /// элементы массива `TJ` (строка в 100 МБ не удваивается, бомбы A6).
    fn items(&self) -> &[Object] {
        match self.operands.last() {
            Some(Object::Array(items)) => items,
            Some(last) => std::slice::from_ref(last),
            None => &[],
        }
    }
}

/// Текстовые операторы.
pub(crate) fn operator(
    run: &mut Run<'_, '_>,
    name: &[u8],
    ops: Vec<Object>,
    at: At,
) -> Result<(), Error> {
    match name {
        b"BT" => {
            run.args(name, &ops, &[], at);
            begin_text(run);
            run.emit(name, &ops, at);
            Ok(())
        }
        b"ET" => {
            run.args(name, &ops, &[], at);
            close_text(run, at.from)?;
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Ts" => {
            let Some(args) = run.args(name, &ops, &[Arg::Num], at) else {
                return Ok(());
            };
            let value = args.first().map_or(0.0, num);
            let gs = run
                .gs_values(name, args, at)
                .first()
                .map_or(0.0, |v| *v as f32);
            if let Some(frame) = run.frame_mut() {
                let text = &mut frame.state.text;
                match name {
                    b"Tc" => (text.char_spacing, text.gs.char_spacing) = (value, gs),
                    b"Tw" => (text.word_spacing, text.gs.word_spacing) = (value, gs),
                    b"Tz" => (text.scale, text.gs.scale) = (value, gs),
                    b"TL" => (text.leading, text.gs.leading) = (value, gs),
                    _ => (text.rise, text.gs.rise) = (value, gs),
                }
            }
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Tr" => {
            let Some(args) = run.args(name, &ops, &[Arg::Num], at) else {
                return Ok(());
            };
            let value = args.first().map_or(0.0, num);
            if !(0.0..=7.0).contains(&value) || value.fract() != 0.0 {
                run.repair("Tr outside 0…7: skipped", at.from);
                return Ok(());
            }
            let mode = value as u8;
            let Some(frame) = run.frame() else {
                return Ok(());
            };
            let shown = frame.text.as_ref().map(|text| text.shown);
            let current = frame.state.text.render;
            if let Some(shown) = shown
                && current >= 4
                && mode < 4
            {
                // gs: неявный `ET` (обтравка вступает в силу) и `BT` со сбросом Tm и Tlm
                // (`research/25` §11.2, З2 брифа S1-18). Жалоба gs — только после
                // показанного глифа шрифта не Type 3: Г; в событиях — как gs.
                if shown {
                    run.repair(
                        "Tr from a clipping mode to a non-clipping one inside BT after a glyph: gs complains, implicit ET and BT, Tm and Tlm reset",
                        at.from,
                    );
                } else {
                    run.content(
                        "Tr from a clipping mode to a non-clipping one inside BT: gs makes an implicit ET and BT, Tm and Tlm reset (research/25 §11.2)",
                        at.from,
                    );
                }
                end_text(run, at.from, true)?;
                begin_text(run);
            }
            if let Some(frame) = run.frame_mut() {
                frame.state.text.render = mode;
                if mode >= 4
                    && let Some(text) = &mut frame.text
                {
                    text.clipping = true;
                }
            }
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Tf" => {
            let Some(args) = run.args(name, &ops, &[Arg::Name, Arg::Num], at) else {
                return Ok(());
            };
            let resource = args
                .first()
                .map(name_of)
                .unwrap_or_else(|| Name::new(Vec::new()));
            let size = args.get(1).map_or(0.0, num);
            let size_gs = run
                .gs_values(name, args.get(1..).unwrap_or_default(), at)
                .first()
                .map_or(0.0, |v| *v as f32);
            let Some((value, place, _)) = run.resolve(Category::Font, &resource)? else {
                run.repair(
                    format!(
                        "Tf: resource /Font /{} not found",
                        quoted(resource.as_bytes())
                    ),
                    at.from,
                );
                return Ok(());
            };
            let font = match font_of(run, value, place)? {
                Ok(font) => font,
                Err(refusal) => {
                    run.repair(format!("Tf: {refusal}"), at.from);
                    return Ok(());
                }
            };
            font_set(run, &font, at.from);
            if let Some(frame) = run.frame_mut() {
                frame.state.text.font = Some(font);
                frame.state.text.size = size;
                frame.state.text.gs.size = size_gs;
            }
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Td" | b"TD" => {
            let Some(args) = run.args(name, &ops, &[Arg::Num; 2], at) else {
                return Ok(());
            };
            let (tx, ty) = (args.first().map_or(0.0, num), args.get(1).map_or(0.0, num));
            let gs = run.gs_values(name, args, at);
            let (gx, gy) = (
                gs.first().copied().unwrap_or(0.0),
                gs.get(1).copied().unwrap_or(0.0),
            );
            move_line(run, [tx, ty], [gx, gy], name == b"TD");
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Tm" => {
            let Some(args) = run.args(name, &ops, &[Arg::Num; 6], at) else {
                return Ok(());
            };
            let mut m = [0.0; 6];
            for (slot, value) in m.iter_mut().zip(args) {
                *slot = num(value);
            }
            let mut gs = [0.0; 6];
            for (slot, value) in gs.iter_mut().zip(run.gs_values(name, args, at)) {
                *slot = value;
            }
            if let Some(frame) = run.frame_mut() {
                if let Some(object) = &mut frame.text {
                    object.moved = Clauses::default();
                }
                let text = &mut frame.state.text;
                text.matrix = Matrix::read(m, gs);
                text.line = text.matrix;
                text.known = true;
            }
            run.emit(name, &ops, at);
            Ok(())
        }
        b"T*" => {
            run.args(name, &ops, &[], at);
            next_line(run);
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Tj" => {
            if run.args(name, &ops, &[Arg::Str], at).is_none() {
                return Ok(());
            }
            show(run, name, ops, at)
        }
        b"'" => {
            if run.args(name, &ops, &[Arg::Str], at).is_none() {
                return Ok(());
            }
            next_line(run);
            show(run, name, ops, at)
        }
        b"\"" => {
            let Some(args) = run.args(name, &ops, &[Arg::Num, Arg::Num, Arg::Str], at) else {
                return Ok(());
            };
            let (aw, ac) = (args.first().map_or(0.0, num), args.get(1).map_or(0.0, num));
            let gs = run.gs_values(name, args.get(..2).unwrap_or_default(), at);
            if let Some(frame) = run.frame_mut() {
                let text = &mut frame.state.text;
                text.word_spacing = aw;
                text.char_spacing = ac;
                text.gs.word_spacing = gs.first().map_or(0.0, |v| *v as f32);
                text.gs.char_spacing = gs.get(1).map_or(0.0, |v| *v as f32);
            }
            next_line(run);
            show(run, name, ops, at)
        }
        b"TJ" => {
            let Some(args) = run.args(name, &ops, &[Arg::Array], at) else {
                return Ok(());
            };
            let Some(Object::Array(items)) = args.first() else {
                return Ok(());
            };
            if items
                .iter()
                .any(|item| !matches!(item, Object::Str(_)) && number(item).is_none())
            {
                run.repair(
                    "TJ with an element that is neither a string nor a number: skipped",
                    at.from,
                );
                return Ok(());
            }
            show(run, name, ops, at)
        }
        _ => Ok(()),
    }
}

/// Признаки шрифта при `Tf` (Р1, «Шрифты при Tf»).
/// Признаки переписи и заметки шрифта при установке — `Tf` и `/Font` ExtGState
/// (ревью диффа S1-18, п. 6: один механизм для обоих).
pub(crate) fn font_set(run: &mut Run<'_, '_>, font: &Font, at: usize) {
    font_features(run, font);
    for (code, text) in &font.notes {
        run.note(code, text.clone(), at);
    }
}

fn font_features(run: &mut Run<'_, '_>, font: &Font) {
    let mut add = |feature| run.memo.feature(feature);
    match font.kind {
        FontKind::Type1 => add(Feature::TextType1),
        // Встроенный MMType1 рисуется как Type 1 (бриф S1-34, Р4); мастера в программе
        // перепись не видит — отказ даёт рендер.
        FontKind::MMType1 if font.embedded => add(Feature::TextType1),
        FontKind::MMType1 => add(Feature::TextMMType1),
        FontKind::TrueType => add(Feature::TextTrueType),
        FontKind::Type3 => add(Feature::TextType3),
        FontKind::Type0 => add(match &font.cmap {
            Some(CMapKind::IdentityH) => Feature::TextType0Identity,
            Some(CMapKind::IdentityV) => Feature::TextType0Vertical,
            Some(CMapKind::Predefined(_)) => Feature::TextType0Predefined,
            _ => Feature::TextType0Stream,
        }),
    }
    // Рендер отказывает шрифту с неизвестной или битой CMap (Р5) — перепись тоже.
    if font.cmap_refusal().is_some() {
        add(Feature::TextType0CMapRefused);
    }
    if font.program_widths() {
        add(Feature::FontProgramMetrics);
    }
    if !font.embedded {
        add(Feature::TextUnembedded);
    }
}

/// Шрифт словаря `value` с памятью прогона по месту словаря: косвенный — по номеру, под
/// сколькими бы именами он ни стоял; прямой — по месту записи (ревью диффа S1-12,
/// п. 2). Индекс `/W` и `/Widths` строится один раз на шрифт.
pub(crate) fn font_of(
    run: &mut Run<'_, '_>,
    value: Value,
    place: Place,
) -> Result<Result<Arc<Font>, Refusal>, Error> {
    if let Some(found) = run.cache.fonts.get(&place) {
        return Ok(found.clone());
    }
    let holder = value.holder();
    let found = crate::font::load(&mut run.memo, value, place.clone())?.map(Arc::new);
    let weight = match &found {
        Ok(font) => font.weight(),
        Err(refusal) => refusal.len(),
    };
    run.memo.retain(ENTRY + weight, Some(holder))?;
    run.cache.fonts.insert(place, found.clone());
    Ok(found)
}

/// `BT` и неявный `BT` (§11.2): текстовый объект, Tm и Tlm — единичные.
fn begin_text(run: &mut Run<'_, '_>) {
    if let Some(frame) = run.frame_mut() {
        if frame.text.is_none() {
            frame.text = Some(TextObject::default());
        }
        if let Some(object) = &mut frame.text {
            object.moved = Clauses::default();
        }
        let text = &mut frame.state.text;
        text.matrix = Matrix::IDENTITY;
        text.line = Matrix::IDENTITY;
        text.known = true;
    }
}

/// `Td`/`TD`: новая строка; сдвиг — точный и по чтению gs.
fn move_line(run: &mut Run<'_, '_>, [tx, ty]: [f64; 2], [gx, gy]: [f64; 2], leading: bool) {
    if let Some(frame) = run.frame_mut() {
        // Tm от Tlm: положение снова то же, что у gs.
        if let Some(object) = &mut frame.text {
            object.moved = Clauses::default();
        }
        let text = &mut frame.state.text;
        if leading {
            text.leading = -ty;
            text.gs.leading = -(gy as f32);
        }
        text.line = Matrix::read([1.0, 0.0, 0.0, 1.0, tx, ty], [1.0, 0.0, 0.0, 1.0, gx, gy])
            .then(&text.line);
        text.matrix = text.line;
        text.known = true;
    }
}

/// `T*`.
fn next_line(run: &mut Run<'_, '_>) {
    let (leading, gs) = run.frame().map_or((0.0, 0.0), |frame| {
        (frame.state.text.leading, frame.state.text.gs.leading)
    });
    move_line(run, [0.0, -leading], [0.0, -f64::from(gs)], false);
}

/// Конец текстового объекта (`ET`): текстовая обтравка, если ставился режим 4–7.
pub(crate) fn close_text(run: &mut Run<'_, '_>, at: usize) -> Result<(), Error> {
    end_text(run, at, false)
}

/// Конец текстового объекта; `implicit` — неявный `ET` при смене `Tr` 4–7 → 0–3 внутри
/// `BT` (вход нарушает ISO 32000-1 §9.3.6 — читаем как gs, `research/25` §11.2).
fn end_text(run: &mut Run<'_, '_>, at: usize, implicit: bool) -> Result<(), Error> {
    let Some(frame) = run.frame_mut() else {
        return Ok(());
    };
    let Some(text) = frame.text.take() else {
        return Ok(());
    };
    let clipping = text.clipping || frame.state.text.render >= 4;
    if !clipping {
        return Ok(());
    }
    let parent = frame.state.clip.clone();
    let flatness = frame.state.flatness;
    let count = text.clip.len();
    if count > 0 && run.drops(Dropped::TextClip) {
        // `Force::drop_text`: the glyphs shown in a clipping mode are not there, and
        // the clip they leave is empty (a text clip without glyphs clips everything).
        run.memo.feature(Feature::TextClip);
        return run.push_clip(
            Clip::Text {
                parent,
                glyphs: Arc::from(Vec::new()),
                flatness,
                implicit,
            },
            0,
        );
    }
    if count == 0 {
        run.memo.feature(Feature::TextClipEmpty);
        if !implicit {
            // ISO 32000-1 §9.3.6: «If no glyphs are shown … no clipping shall occur»;
            // gs обтравливает всё (`research/25` §11.1) — стандарт сильнее gs (решение
            // Ильи 2026-11-29). Глифы Type 3 в обтравку не идут (§9.3.6: у Type 3
            // действует только режим 3).
            by_standard(run, CLIP_EMPTY);
            return Ok(());
        }
        run.reading(
            "implicit ET on a Tr change: text clipping without glyphs, gs clips everything (research/25 §11.2)",
            at,
        );
    }
    run.memo.feature(Feature::TextClip);
    let glyphs: Arc<[(Arc<Font>, Glyph)]> = text.clip.into_arc();
    run.push_clip(
        Clip::Text {
            parent,
            glyphs,
            flatness,
            implicit,
        },
        count,
    )
}

/// Матрица параметров строки [fs·Th 0 0 fs 0 Ts]: точная и по чтению gs (§9.4.4;
/// `research/25` §4.1, §10.1).
fn params(text: &crate::state::TextState) -> Matrix {
    let th = text.gs.scale / 100.0;
    Matrix {
        exact: [
            text.size * text.scale / 100.0,
            0.0,
            0.0,
            text.size,
            0.0,
            text.rise,
        ],
        gs: [text.gs.size * th, 0.0, 0.0, text.gs.size, 0.0, text.gs.rise],
    }
}

/// Начать показ текста.
fn show(run: &mut Run<'_, '_>, name: &[u8], operands: Vec<Object>, at: At) -> Result<(), Error> {
    let Some(frame) = run.frame() else {
        return Ok(());
    };
    let Some(font) = frame.state.text.font.clone() else {
        run.repair(format!("{} without a font: skipped", quoted(name)), at.from);
        return Ok(());
    };
    if frame.state.text.size == 0.0 || frame.state.text.scale == 0.0 {
        run.repair(
            format!("{} with font size 0 or Tz 0: skipped", quoted(name)),
            at.from,
        );
        return Ok(());
    }
    // Ширина `/Widths` у программы Type 1 и CFF идёт через FontMatrix (§13).
    let program = if font.type3.is_none() && font.single_byte() && !font.program_widths() {
        run.sink.font_matrix(&font)
    } else {
        None
    };
    let Some(frame) = run.frame() else {
        return Ok(());
    };
    let text = &frame.state.text;
    let before = (text.matrix, text.known);
    let chain = text.known.then(|| {
        let matrix = params(text).then(&text.matrix).then(&frame.state.ctm).gs;
        Chain {
            matrix,
            point: [f64::from(matrix[4]), f64::from(matrix[5])],
            program,
        }
    });
    resume(
        run,
        Show {
            font,
            item: 0,
            byte: 0,
            name: name.to_vec(),
            operands,
            at,
            batch: Vec::new(),
            weight: None,
            chain,
            before,
            stroke_late: None,
        },
    )
}

/// Отдать пачку глифов приёмнику. Заливка узором-плиткой (не Type 3, видимый текст,
/// `Tr` 0, 2, 4, 6; бриф S1-49, посадка 3, правило 1) — ячейка после пачки: её отдаёт
/// ответ, показ продолжается после плиток ([`defer`]). У `Tr` 2, 6 пачка сначала рисуется
/// заливкой (`Tr` 0), обводка — после плиток (`Show::stroke_late`). Обводка узором-плиткой
/// (`Tr` 1, 2, 5, 6; бриф S1-73 П2, Т3) — ячейка обводки после рисования обводки пачки:
/// здесь, если заливка пачки не плитка, иначе — после `stroke_late` ([`resume`]).
fn flush<'d>(run: &mut Run<'_, 'd>, show: &mut Show) -> Result<Option<Cell<'d>>, Error> {
    if show.batch.is_empty() {
        return Ok(None);
    }
    let visible = run.visible();
    let mut render = None;
    if visible && let Some(frame) = run.frame() {
        let r = frame.state.text.render;
        render = Some(r);
        let fill = matches!(r, 0 | 2 | 4 | 6).then(|| frame.state.fill.clone());
        let stroke = matches!(r, 1 | 2 | 5 | 6).then(|| frame.state.stroke.clone());
        for color in fill.into_iter().chain(stroke) {
            run.color_features(&color)?;
        }
    }
    // `Force`: dropped text paints nothing and runs no tiling cell.
    if run.drops(Dropped::Text {
        type3: show.font.type3.is_some(),
    }) {
        show.batch.clear();
        return Ok(None);
    }
    let own = show.font.type3.is_none();
    let cell = match render {
        Some(0 | 2 | 4 | 6) if own => crate::ops::fill_cell(run),
        _ => None,
    };
    let split = cell.is_some() && matches!(render, Some(2 | 6));
    let stroke = match render {
        Some(1 | 2 | 5 | 6) if own && !split => crate::ops::stroke_cell(run),
        _ => None,
    };
    let spans: Vec<_> = run.span(show.at).into_iter().collect();
    let font = show.font.clone();
    if split {
        with_render(run, 0, |run| {
            run.paint(
                PaintKind::Text {
                    font: &font,
                    glyphs: &show.batch,
                },
                &spans,
            );
        });
        show.stroke_late = Some(std::mem::take(&mut show.batch));
    } else {
        run.paint(
            PaintKind::Text {
                font: &font,
                glyphs: &show.batch,
            },
            &spans,
        );
        show.batch.clear();
    }
    Ok(cell.or(stroke))
}

/// Рисование с режимом `Tr` `render` на время `f` (заливка и обводка `Tr` 2, 6 узором-
/// плиткой — порознь).
fn with_render(run: &mut Run<'_, '_>, render: u8, f: impl FnOnce(&mut Run<'_, '_>)) {
    let saved = run.frame_mut().map(|frame| {
        let was = frame.state.text.render;
        frame.state.text.render = render;
        was
    });
    f(run);
    if let Some(was) = saved
        && let Some(frame) = run.frame_mut()
    {
        frame.state.text.render = was;
    }
}

/// Плитки ячейки `cell` после пачки, затем — остаток показа `show`.
fn defer<'d>(run: &mut Run<'_, 'd>, mut cell: Cell<'d>, mut show: Show) -> Result<(), Error> {
    let (items, weight) = *show.weight.get_or_insert_with(|| {
        show.operands
            .iter()
            .map(crate::read::measure)
            .fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1))
    });
    run.deferred.0 += items;
    run.deferred.1 += weight;
    cell.then = Some(crate::ops::Then::Show(Box::new(show)));
    if let Some(frame) = run.frame_mut() {
        frame.cont = Some(Cont::Cells(vec![cell]));
    }
    Ok(())
}

/// Обводка пачки `Tr` 2, 6 после плиток её заливки (`Tr` 1). `true` — пачка была.
fn stroke_late(run: &mut Run<'_, '_>, show: &mut Show) -> bool {
    let Some(batch) = show.stroke_late.take() else {
        return false;
    };
    let spans: Vec<_> = run.span(show.at).into_iter().collect();
    let font = show.font.clone();
    with_render(run, 1, |run| {
        run.paint(
            PaintKind::Text {
                font: &font,
                glyphs: &batch,
            },
            &spans,
        );
    });
    true
}

/// Откуда ширина кода (§10.2 п. 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// `/Widths` простого шрифта.
    Widths,
    /// `/W`, `/DW` CIDFont.
    Cid,
    /// Программа шрифта (приёмник).
    Program,
}

/// Ширина кода и её путь (§10.2 п. 1). `None` — неизвестна. Программу (приёмник)
/// спрашивает и скрытый показ: он тоже сдвигает позицию (ISO 32000-1 §8.11.3.1; ревью
/// диффа S1-18 шага 4, Н2).
fn width_of(
    run: &mut Run<'_, '_>,
    font: &Arc<Font>,
    code: u32,
    hidden: bool,
) -> Option<(Num, Source)> {
    match font.raw_width(code) {
        Width::Widths(w) => Some((w, Source::Widths)),
        Width::Cid(w) => Some((w, Source::Cid)),
        Width::Program if font.type3.is_none() => run.sink.width(font, code, hidden).map(|w| {
            (
                Num {
                    exact: w,
                    gs: w as f32,
                },
                Source::Program,
            )
        }),
        Width::Program | Width::Unknown => None,
    }
}

/// Сдвиг цепочки gs после глифа (`research/25` §10.2, §10.4, §26) в 24.8.
fn gs_advance(
    chain: &Chain,
    font: &Font,
    text: &crate::state::TextState,
    raw: Num,
    widths: bool,
    vertical: Option<Num>,
    space: bool,
) -> [i64; 2] {
    let g = &text.gs;
    let size = f64::from(g.size);
    if let Some(w1y) = vertical {
        let w = (f64::from(w1y.gs) / 1000.0) as f32;
        let a = chain.fixed(0.0, f64::from(w));
        let b = chain.fixed(0.0, extra(text, space));
        return [a[0].saturating_add(b[0]), a[1].saturating_add(b[1])];
    }
    if widths {
        // Ширина `/Widths` (§26.1): w₀ = f32(W·k), k по типу — 1 у Type 3, 0,001 у
        // TrueType, 0,001/|FontMatrix·(1, 0)| (`f64` от `f32`) у Type 1 и CFF; затем
        // f32(sign w₀·|w₀·FontMatrix·(1, 0)|) — длина вектора, обе составляющие, сдвиг по x
        // (у TrueType FontMatrix единичная). Точность — замер шага 6 и §26.1 по коду.
        let wx = match &font.type3 {
            Some(type3) => crate::font::type3_width(
                f64::from(raw.gs),
                f64::from(type3.matrix_gs[0]),
                f64::from(type3.matrix_gs[1]),
            ) as f32,
            None => match chain.program {
                Some([a, b]) => {
                    let (a, b) = (f64::from(a), f64::from(b));
                    let k = 0.001 / a.hypot(b);
                    let wk = (f64::from(raw.gs) * k) as f32;
                    crate::font::type3_width(f64::from(wk), a, b) as f32
                }
                None => (f64::from(raw.gs) * 0.001) as f32,
            },
        };
        // `Tc`/fs — деление в `f64` от `f32`-значений, сумма с шириной → `f32` (§26.1 п.
        // 4); `Tw`/fs у пробела — тоже в `f64` и прибавляется без округления, перевод
        // один (§26.2; замер шага 6, `measurements.md`, «Шаг 6: сдвиг края глифов»).
        let w = (f64::from(wx) + f64::from(g.char_spacing) / size) as f32;
        let w = if space {
            f64::from(w) + f64::from(g.word_spacing) / size
        } else {
            f64::from(w)
        };
        chain.fixed(w, 0.0)
    } else {
        let w = (f64::from(raw.gs) / 1000.0) as f32;
        let a = chain.fixed(f64::from(w), 0.0);
        let b = chain.fixed(extra(text, space), 0.0);
        [a[0].saturating_add(b[0]), a[1].saturating_add(b[1])]
    }
}

/// Сдвиг цепочки gs после глифа CIDFontType0 с шириной `/W` (`research/25` §25.1), в
/// 24.8: ширина W — как её прочитал gs (вещественное число во `f32`, `research/21` §1.1;
/// §25.1 п. 1 — значение хранится в `double`), назад через N = M⁻¹ (`f32`) — gx =
/// f32(W·N.xx/1000), gy = f32(W·N.xy/1000); вперёд матрицей символа C = f32(M × S) с
/// усечением по слагаемым; `Tc` и `Tw` — отдельным вектором (d, 0) через S, d = Tc/fs +
/// Tw/fs в `f64` (§25.1 п. 7).
fn cid_advance(
    chain: &Chain,
    text: &crate::state::TextState,
    raw: Num,
    m: [f32; 4],
    space: bool,
) -> [i64; 2] {
    let n = inverse(m);
    let w = f64::from(raw.gs);
    let gx = (w * f64::from(n[0]) / 1000.0) as f32;
    let gy = (w * f64::from(n[1]) / 1000.0) as f32;
    let [s0, s1, s2, s3] = chain.linear();
    let [m0, m1, m2, m3] = m.map(f64::from);
    let c = [
        f64::from((m0 * s0 + m1 * s2) as f32),
        f64::from((m0 * s1 + m1 * s3) as f32),
        f64::from((m2 * s0 + m3 * s2) as f32),
        f64::from((m2 * s1 + m3 * s3) as f32),
    ];
    let t = |p: f64| (p * 256.0).trunc() as i64;
    let (gx, gy) = (f64::from(gx), f64::from(gy));
    let a = [
        t(gx * c[0]).saturating_add(if c[2] != 0.0 { t(gy * c[2]) } else { 0 }),
        t(gy * c[3]).saturating_add(if c[1] != 0.0 { t(gx * c[1]) } else { 0 }),
    ];
    let b = chain.fixed(extra(text, space), 0.0);
    [a[0].saturating_add(b[0]), a[1].saturating_add(b[1])]
}

/// Обратная к линейной части M во `f32` (`research/25` §25.1 п. 3): у диагональной —
/// f32(1/xx), f32(1/yy); иначе det = f32(xx·yy) − f32(xy·yx) в `f64`, элементы
/// f32(yy/det), f32(−xy/det), f32(−yx/det), f32(xx/det). Вырожденная — нули (ширина 0).
fn inverse(m: [f32; 4]) -> [f32; 4] {
    let [a, b, c, d] = m;
    if b == 0.0 && c == 0.0 {
        let r = |v: f32| {
            if v == 0.0 {
                0.0
            } else {
                (1.0 / f64::from(v)) as f32
            }
        };
        return [r(a), 0.0, 0.0, r(d)];
    }
    let det = f64::from(a * d) - f64::from(b * c);
    if det == 0.0 || !det.is_finite() {
        return [0.0; 4];
    }
    let e = |v: f64| (v / det) as f32;
    [
        e(f64::from(d)),
        e(-f64::from(b)),
        e(-f64::from(c)),
        e(f64::from(a)),
    ]
}

/// Добавка `Tc` и `Tw` без `/Widths` (`research/25` §10.2 п. 3, §25.1 п. 7, §26.2):
/// Tc/fs + Tw/fs (у однобайтового кода 32), каждое деление и сумма — в `f64` от
/// `f32`-значений состояния.
fn extra(text: &crate::state::TextState, space: bool) -> f64 {
    let g = &text.gs;
    let size = f64::from(g.size);
    let tc = f64::from(g.char_spacing) / size;
    if space {
        tc + f64::from(g.word_spacing) / size
    } else {
        tc
    }
}

/// Возврат цепочки gs в Tm после строки (§10.2 п. 6): текущая точка → пространство Trm
/// (`f64`) → вектор через [fs·Th 0 0 fs] × Tm → прибавка к Tm.tx, Tm.ty во `f32`.
fn gs_return(text: &mut crate::state::TextState, chain: &Chain) {
    let m = chain.matrix.map(f64::from);
    let det = m[0] * m[3] - m[1] * m[2];
    if det == 0.0 || !det.is_finite() {
        return;
    }
    let (dx, dy) = (chain.point[0] - m[4], chain.point[1] - m[5]);
    let u = (dx * m[3] - dy * m[2]) / det;
    let v = (dy * m[0] - dx * m[1]) / det;
    let line = params(text).then(&Matrix {
        exact: text.matrix.exact,
        gs: text.matrix.gs,
    });
    let [a, b, c, d, ..] = line.gs.map(f64::from);
    let tm = &mut text.matrix.gs;
    tm[4] = (f64::from(tm[4]) + u * a + v * c) as f32;
    tm[5] = (f64::from(tm[5]) + u * b + v * d) as f32;
}

/// Продолжить показ: глиф за глифом; у видимого Type 3 — область глифа.
pub(crate) fn resume(run: &mut Run<'_, '_>, mut show: Show) -> Result<(), Error> {
    // Обводка пачки после плиток заливки, за ней — ячейка обводки узором-плиткой (Т3).
    if stroke_late(run, &mut show)
        && let Some(cell) = crate::ops::stroke_cell(run)
    {
        return defer(run, cell, show);
    }
    let visible = run.visible();
    let font = show.font.clone();
    let vertical = font.vertical();
    let type3 = font.type3.is_some();
    // `Force::drop_text`: no Type 3 glyph procedure runs.
    let procedure_off = type3 && run.drops(Dropped::Text { type3: true });
    // `Tr` 2, 6 с заливкой или обводкой узором-плиткой — по глифу: глиф заливается (плитки)
    // и обводится (плитки) отдельно, перекрытия — как у глифов по одному (ISO 32000-2
    // §9.3.6; решение координатора S1-49 на шаге 5, п. 2; бриф S1-73 П2, Т3). gs заливает
    // всю пачку, затем обводит её (класс «gs против стандарта») — так и режим gs.
    let batch_cap = if visible
        && !type3
        && !run.it.gs_mode
        && run
            .frame()
            .is_some_and(|frame| matches!(frame.state.text.render, 2 | 6))
        && (crate::ops::fill_cell(run).is_some() || crate::ops::stroke_cell(run).is_some())
    {
        1
    } else {
        BATCH
    };
    loop {
        // Из элемента — только код и длина или число: заём операндов не держится дальше.
        let next = match show.items().get(show.item) {
            None => break,
            Some(Object::Str(bytes)) => {
                let rest = bytes.get(show.byte..).unwrap_or_default();
                Ok((!rest.is_empty()).then(|| font.next_code(rest)))
            }
            Some(other) => Err((number(other), gs_number(other).map(|(v, _)| v))),
        };
        let next = match next {
            Ok(next) => next,
            Err((adjust, n)) => {
                // Число TJ: сдвиг в тысячных, и у скрытого текста (ISO 32000-1 §8.11.3.1;
                // gs скрытый не сдвигает — стандарт сильнее gs, Н2). Цепочка gs — в
                // `f64` без усечения (§10.2 п. 5).
                if let Some(adjust) = adjust
                    && let Some(frame) = run.frame_mut()
                {
                    if !visible
                        && adjust != 0.0
                        && let Some(object) = &mut frame.text
                    {
                        object.moved.insert(HIDDEN_ADVANCE);
                    }
                    let text = &mut frame.state.text;
                    let shift = -adjust / 1000.0;
                    let translate = if vertical {
                        [1.0, 0.0, 0.0, 1.0, 0.0, shift * text.size]
                    } else {
                        [
                            1.0,
                            0.0,
                            0.0,
                            1.0,
                            shift * text.size * text.scale / 100.0,
                            0.0,
                        ]
                    };
                    text.matrix.exact = Matrix::new(translate).then(&text.matrix).exact;
                    if let Some(chain) = &mut show.chain {
                        let shift = -n.unwrap_or(adjust) / 1000.0;
                        let [xx, xy, yx, yy] = chain.linear();
                        let (dx, dy) = if vertical {
                            (shift * yx, shift * yy)
                        } else {
                            (shift * xx, shift * xy)
                        };
                        chain.point[0] += dx;
                        chain.point[1] += dy;
                    }
                }
                None
            }
        };
        let Some(next) = next else {
            show.item += 1;
            show.byte = 0;
            continue;
        };
        show.byte += next.len.max(1);
        let code = next.code;
        if visible
            && let Some(type3) = &font.type3
            && type3.broken.contains(&code)
        {
            // Значение `/CharProcs` не поток (битый вход, ISO 32000-1 табл. 112): gs —
            // ошибка оператора («error executing PDF token»): нарисованное остаётся,
            // остаток строки нет, Tm — как до оператора (замер `Т-proc-*`, Н11).
            flush(run, &mut show)?;
            if let Some(frame) = run.frame_mut() {
                (frame.state.text.matrix, frame.state.text.known) = show.before;
            }
            run.repair(
                "/CharProcs value of a Type 3 font is not a stream: gs gives a showing operator error, the rest of the string is not drawn, the position is as before the operator",
                show.at.from,
            );
            run.emit(&show.name, &show.operands, show.at);
            return Ok(());
        }
        if next.partial {
            run.content(
                "incomplete code of a Type0 string: CID 0, as gs does (research/25 §12.4)",
                show.at.from,
            );
        }
        if next.by_standard {
            by_standard(run, CMAP_CODE);
        }
        run.glyph()?;
        // Глиф обтравки — сегмент: предел проверяется до того, как список вырастет.
        // Глиф Type 3 в обтравку не идёт (`research/25` §11.3); скрытый — идёт (ISO
        // 32000-1 §8.11.3.1: обтравка действует и у скрытого содержимого; gs — нет, Н2).
        let render = run.frame().map_or(0, |frame| frame.state.text.render);
        if render >= 4 && !type3 {
            run.segments_with(1)?;
        }
        // Правила стандарта, где gs иначе (бриф S1-18, шаг 5): видимый глиф после сдвига
        // не по gs, скрытый глиф обтравки, код Type 3 без процедуры.
        let moved = run
            .frame()
            .and_then(|frame| frame.text.as_ref())
            .map(|object| object.moved)
            .unwrap_or_default();
        if visible && render != 3 {
            for clause in moved.iter() {
                by_standard(run, clause);
            }
        }
        if !visible && render >= 4 && !type3 {
            by_standard(run, HIDDEN_CLIP);
        }
        if visible
            && render != 3
            && font
                .type3
                .as_ref()
                .is_some_and(|t| t.gs_notdef.contains(&code))
        {
            by_standard(run, T3_NO_PROC);
        }
        if visible && !type3 && matches!(render, 1 | 2 | 5 | 6) {
            run.memo.feature(Feature::TextStroke);
        }
        let width = width_of(run, &font, code, !visible);
        // Ширина `/W` у CIDFontType0 — через FontMatrix глифа (`research/25` §25.1).
        let cid_matrix = match width {
            Some((_, Source::Cid)) if !font.single_byte() && !vertical => {
                run.sink.cid_matrix(&font, code)
            }
            _ => None,
        };
        let vmetrics = match (vertical, width) {
            (true, Some((w0, _))) => font.vmetrics(code, w0),
            _ => None,
        };
        let Some(frame) = run.frame_mut() else {
            return Ok(());
        };
        let state = &mut frame.state;
        let text = &state.text;
        // `Tw` — у однобайтового кода 32 (`research/25` §10.2 п. 2; у CMap — замер S1-41,
        // шаг 2.1).
        let space = !next.partial && next.len == 1 && next.raw == 32;
        let mut trm = params(text).then(&text.matrix).then(&state.ctm);
        if let Some(v) = vmetrics {
            // Начало глифа WMode 1 — со сдвигом −v (§9.7.4.3): точная цепочка.
            let shift = Matrix::new([
                1.0,
                0.0,
                0.0,
                1.0,
                -v.vx.exact / 1000.0,
                -v.vy.exact / 1000.0,
            ]);
            trm.exact = shift.then(&trm).exact;
        }
        let known = text.known && (!vertical || vmetrics.is_some());
        let chain = show.chain.filter(|_| known);
        let gs = chain.map(|chain| {
            let mut origin = chain.origin();
            if let Some(v) = vmetrics {
                // §10.4: к округлённой до 24.8 точке — усечённые слагаемые −v.
                let shift = chain.fixed(-f64::from(v.vx.gs) / 1000.0, -f64::from(v.vy.gs) / 1000.0);
                origin = [
                    origin[0].saturating_add(shift[0]),
                    origin[1].saturating_add(shift[1]),
                ];
            }
            GlyphGs {
                origin,
                matrix: chain.matrix,
            }
        });
        let glyph = Glyph {
            code,
            raw: next.raw,
            len: u8::try_from(next.len).unwrap_or(u8::MAX),
            width: width.map(|(w, _)| font.text_width(w.exact)),
            matrix: known.then_some(trm),
            gs,
        };
        // Сдвиг позиции — и у скрытого показа (ISO 32000-1 §8.11.3.1: «the current text
        // position shall be updated even for text wrapped in optional content»; gs
        // скрытый не сдвигает — стандарт сильнее gs, ревью диффа шага 4, Н2). Ширины
        // скрытого глифа нет — позиция не сдвигается, как gs, с предупреждением
        // (короткое повторное ревью, Н2).
        let mut unknown_hidden = false;
        let at_glyph = state.text.matrix.exact;
        {
            let text = &mut state.text;
            match (width, vertical) {
                (Some((w, source)), false) => {
                    let space_exact = if space { text.word_spacing } else { 0.0 };
                    let tx =
                        (font.text_width(w.exact) * text.size + text.char_spacing + space_exact)
                            * text.scale
                            / 100.0;
                    text.matrix.exact = Matrix::new([1.0, 0.0, 0.0, 1.0, tx, 0.0])
                        .then(&text.matrix)
                        .exact;
                    if let Some(chain) = &mut show.chain {
                        let by = match cid_matrix {
                            Some(m) => cid_advance(chain, text, w, m, space),
                            None => gs_advance(
                                chain,
                                &font,
                                text,
                                w,
                                source == Source::Widths,
                                None,
                                space,
                            ),
                        };
                        chain.advance(by);
                    }
                }
                (Some(_), true) if vmetrics.is_some() => {
                    let v = vmetrics.map_or(
                        Num {
                            exact: 0.0,
                            gs: 0.0,
                        },
                        |v| v.w1y,
                    );
                    let space_exact = if space { text.word_spacing } else { 0.0 };
                    let ty = v.exact / 1000.0 * text.size + text.char_spacing + space_exact;
                    text.matrix.exact = Matrix::new([1.0, 0.0, 0.0, 1.0, 0.0, ty])
                        .then(&text.matrix)
                        .exact;
                    if let Some(chain) = &mut show.chain {
                        let by = gs_advance(chain, &font, text, v, false, Some(v), space);
                        chain.advance(by);
                    }
                }
                _ if !visible => unknown_hidden = true,
                _ => {
                    text.known = false;
                    show.chain = None;
                }
            }
        }
        if let Some(object) = &mut frame.text {
            if render >= 4 && !type3 {
                object.clip.push((font.clone(), glyph));
            }
            // Сдвиг, которого у gs нет: режим 3, скрытый показ; ширина Type 3 вне
            // FirstChar…LastChar, у gs — `/MissingWidth`.
            if state.text.matrix.exact != at_glyph {
                if !visible {
                    object.moved.insert(HIDDEN_ADVANCE);
                } else if render == 3 {
                    object.moved.insert(TR3_ADVANCE);
                }
            }
            if visible && render != 3 && font.type3_width_differs(code) {
                object.moved.insert(T3_WIDTH);
            }
            // Жалоба gs при смене `Tr` — только после видимого: скрытый gs не исполняет.
            object.shown |= visible && !type3;
        }
        if unknown_hidden {
            run.reading(
                "width of a hidden glyph is unknown: the position does not move, as gs does",
                show.at.from,
            );
        }
        show.batch.push(glyph);
        if show.batch.len() >= batch_cap
            && let Some(cell) = flush(run, &mut show)?
        {
            return defer(run, cell, show);
        }
        // Глиф Type 3: область на каждый показ, только в видимом; рисуется во всех
        // режимах, кроме 3 (рендер), в начале, округлённом до целого пикселя (§3, §14).
        if visible
            && !procedure_off
            && let Some(type3) = &font.type3
            && let Some(proc) = type3.procs.get(&code).cloned()
        {
            flush(run, &mut show)?;
            let integral = match gs {
                Some(GlyphGs { origin, matrix }) => {
                    let [a, b, c, d, ..] = matrix;
                    // Начало насыщено (`Chain::origin`): сложение тоже насыщенное
                    // (ревью диффа S1-18, п. 4; принцип 7).
                    let ox = (origin[0].saturating_add(128) >> 8) as f32;
                    let oy = (origin[1].saturating_add(128) >> 8) as f32;
                    [a, b, c, d, ox, oy]
                }
                None => trm.gs,
            };
            let show_matrix = Matrix {
                exact: trm.exact,
                gs: integral,
            };
            let ctm = Matrix::read(type3.matrix, type3.matrix_gs.map(f64::from)).then(&show_matrix);
            let degenerate = type3.degenerate;
            let at = show.at;
            let Some(id) = proc.id() else {
                continue;
            };
            if run.active(id) {
                run.repair("Type 3 glyph loop: a glyph shows itself", at.from);
                continue;
            }
            if degenerate {
                run.repair(
                    "degenerate Type 3 /FontMatrix: nothing is drawn (SG9)",
                    at.from,
                );
            }
            // Прямой словарь Type 3 — по месту записи: два прямых шрифта одного
            // держателя не делят `/Resources` (ревью диффа S1-12, п. 10).
            let owner = match font.value.id() {
                Some(id) => Owner::Object(id),
                None => Owner::Font(font.place.clone()),
            };
            let (context, inherited) = run.bound_resources(owner, &font.value)?;
            let bytes = run.memo.decode(&proc)?;
            let Some(frame) = run.frame() else {
                return Ok(());
            };
            let mut state: GState<'_> = frame.state.clone();
            state.ctm = ctm;
            state.base = ctm;
            let mut mode = frame.mode;
            mode.paint_off |= degenerate;
            let key = run.key_for(Level::Glyph, id, code, inherited.map(|_| context));
            let font_value = font.value.clone();
            // Отложенный показ уносит операнды на время глифа: их вес на всех уровнях
            // вместе — в пределе одного стека операндов (перепроверка ревью диффа, Н3).
            let (items, weight) = *show.weight.get_or_insert_with(|| {
                show.operands
                    .iter()
                    .map(crate::read::measure)
                    .fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1))
            });
            run.deferred.0 += items;
            run.deferred.1 += weight;
            if let Some(frame) = run.frame_mut() {
                frame.cont = Some(Cont::Show(Box::new(show)));
            }
            let cap = run.it.options.limits.operands.value_items + crate::run::OPERANDS;
            if run.deferred.0 > cap {
                return Err(crate::memo::limit(
                    format!(
                        "limit on the operands of nested Type 3 glyph showing exceeded: more than {cap} elements"
                    ),
                    Some(id),
                ));
            }
            run.enter(NewFrame {
                scope: ScopeData::Glyph {
                    font: font_value,
                    code,
                    render,
                },
                level: Level::Glyph,
                content: Arc::new(Content::single(bytes, StreamRef::Object(id))),
                context,
                inherited,
                state,
                mode,
                object: Some(id),
                key,
            })?;
            return Ok(());
        }
    }
    if let Some(cell) = flush(run, &mut show)? {
        return defer(run, cell, show);
    }
    if let Some(chain) = &show.chain
        && let Some(frame) = run.frame_mut()
        && frame.state.text.known
    {
        gs_return(&mut frame.state.text, chain);
    }
    run.emit(&show.name, &show.operands, show.at);
    Ok(())
}
