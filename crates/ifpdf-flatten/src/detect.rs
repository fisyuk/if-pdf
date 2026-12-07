//! Обнаружение прозрачности по приложению Q ISO 32000-2 (бриф S1-59, П1а, шаг 2; Т1, Т10,
//! Т15): свой приёмник событий поверх `Interpreter::census` с печатными аннотациями.
//!
//! Элемент, который рисуется (`visible`: содержимое скрытого слоя — не признак, Q.2 «to be
//! rendered»), прозрачен, если в его состоянии мягкая маска, `ca` < 1 или `CA` < 1 (любой
//! из двух, Q.2 буквально), режим `/BM` не Normal и не Compatible (массив — первый режим,
//! который знает рендер); то же — `/ExtGState` узора-шейдинга, которым он рисуется (табл.
//! 75, §11.6.7; Т1). Элемент — путь с заливкой или обводкой, показ текста в рисующем режиме
//! (у Type 3 — во всех, кроме 3), изображение, `sh`, вызов формы `Do`. Прозрачное
//! состояние на `Do` — причина «в ожидании»: вошли сразу за `Do` в область формы — форму
//! судят её события (пустая форма не прозрачна); не вошли (повтор формы, который перепись
//! пропускает, форма с нулевым `BBox`) — форма прозрачна (Q.2), так повтор не теряет
//! унаследованную прозрачность. Форма с `/Group /S /Transparency`, которая
//! исполняется, — прозрачность (Q.3); изображение с `/SMask`-потоком или `SMaskInData` > 0
//! (Q.4); ячейка узора и глиф Type 3 — как формы: их рисование судится по своим событиям
//! (Q.2, Q.5). Содержимое группы мягкой маски — не элемент страницы: оно не рисуется, а
//! рисование под маской уже прозрачно. Группа страницы — не признак (Q её не называет).
//!
//! Аннотации (Т10): нарисованный поток — при рисовании (область `Scope::Annotation`);
//! прочие потоки `/AP` — по наличию ключей ISO 15930-4 §6.16 в ресурсах вглубь (обход
//! [`crate::walk`]). Ключи `/CA`, `/ca`, `/BM` словаря аннотации — не признак (§12.5.2).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_blend::Mode;
use ifpdf_content::{
    Flow, GState, Interpreter, Operator, Options, Paint, PaintKind, Scope, Sink, Src,
};
use ifpdf_model::{Annotation, Body, Document, Layers, Name, ObjId, Object, Value};

use crate::error::{Error, INPUT, LIMIT};
use crate::walk::{Place, Role, Walker, appearance_streams};
use crate::{AnnotRef, Limits};

/// Why an element is transparent; `stream` is the content stream in which it is drawn.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    /// `ca` or `CA` < 1 (Q.2).
    Alpha { stream: Option<ObjId> },
    /// `/BM` is not Normal and not Compatible (Q.2; T1).
    Blend { stream: Option<ObjId> },
    /// The soft mask is a dictionary (Q.2).
    SoftMask { stream: Option<ObjId> },
    /// An executed form with `/Group /S /Transparency` (Q.3).
    Group { form: ObjId },
    /// An image with an `/SMask` stream or `SMaskInData` > 0 (Q.4).
    ImageMask { image: ObjId },
    /// Transparency keys of the `/ExtGState` of the shading pattern with which the element is drawn
    /// (T1).
    PatternState { pattern: Option<ObjId> },
}

impl Reason {
    /// A stable name of the kind: for reports and the census.
    pub fn kind(&self) -> &'static str {
        match self {
            Reason::Alpha { .. } => "alpha",
            Reason::Blend { .. } => "blend",
            Reason::SoftMask { .. } => "soft_mask",
            Reason::Group { .. } => "group",
            Reason::ImageMask { .. } => "image_mask",
            Reason::PatternState { .. } => "pattern_state",
        }
    }
}

/// Result of detection on a page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detection {
    /// Transparent drawn elements of the page content (without annotations).
    pub content: Vec<Reason>,
    /// Transparency only in hidden content (layers, T15): not a sign; its keys
    /// are neutralised with `flatten.layers`.
    pub hidden: Vec<Reason>,
    /// Those of `hidden` that were found in the drawn appearances of annotations (diff review of
    /// P2, item 1): on a
    /// flattened page with `Keep` their neutralisation stays.
    pub hidden_views: Vec<Reason>,
    /// A transparent state was set by `gs`, but there is no transparent drawing on the page (for
    /// the census: '`gs` without drawing').
    pub idle: bool,
    /// Annotations of `/Annots` in order.
    pub annotations: Vec<AnnotDetection>,
    /// The executed content touches optional content (T15; P2, R6): `BDC` with `/OC`,
    /// a form or image with `/OC`, a drawn annotation with `/OC`, drawing with
    /// `visible` = false.
    pub layers: Touched,
    /// The executed content carries structure keys (T15; P2, R7): `/StructParents` or
    /// `/StructParent` of a form, `/StructParent` of a drawn image.
    pub structure: Touched,
}

/// Where the sign was found: in the page content or in the drawn appearances of annotations (with
/// `Keep` annotations are not in the raster: only `content` counts).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Touched {
    pub content: bool,
    pub annotations: bool,
}

impl Touched {
    /// The sign concerns the raster: the content, and with `Render` the drawn appearances too.
    pub fn rastered(self, render: bool) -> bool {
        self.content || (render && self.annotations)
    }
}

impl Detection {
    /// The page is transparent by Annex Q: the content or a drawn annotation stream
    /// is transparent.
    pub fn transparent(&self) -> bool {
        !self.content.is_empty() || self.annotations.iter().any(|a| a.drawn_transparent)
    }
}

/// A page annotation (T10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotDetection {
    pub at: AnnotRef,
    pub subtype: Name,
    /// The renderer executed it: printable, an appearance stream exists, the `/OC` layer is on.
    pub drawn: bool,
    /// Printable with `/OC` (on the dictionary or on the appearance stream) that the renderer did
    /// not execute: hidden
    /// by a layer (T15).
    pub layer_hidden: bool,
    /// The drawn stream is transparent when drawn.
    pub drawn_transparent: bool,
    /// Other `/AP` streams (for a drawn annotation, all but the drawn one; for an undrawn one,
    /// all), transparent by the presence of the §6.16 keys.
    pub other_transparent: Vec<ObjId>,
    /// The first reason why the drawn stream is transparent.
    pub reason: Option<Reason>,
}

/// Detection on page `page` (from 0) by Annex Q.
pub fn detect(doc: &Document, page: u32, limits: &Limits) -> Result<Detection, Error> {
    Detector::new(doc, limits)?.page(page)
}

/// Обнаружение по страницам одного документа: интерпретатор и слои — один раз.
pub(crate) struct Detector<'d> {
    doc: &'d Document,
    interpreter: Interpreter<'d>,
    layers: Layers<'d>,
    /// Остаток предела `Limits::walk` суждений «по наличию» на документ: обходы потоков вида
    /// делят один предел.
    left: usize,
    /// `Limits::walk` — для текста отказа.
    walk: usize,
    /// Суждение «по наличию» по номеру потока вида.
    presence: BTreeMap<ObjId, bool>,
    /// Места, пройденные чистыми обходами: общее чистое поддерево ресурсов обходится один
    /// раз.
    clean: BTreeSet<Place>,
}

impl<'d> Detector<'d> {
    pub(crate) fn new(doc: &'d Document, limits: &Limits) -> Result<Detector<'d>, Error> {
        let options = Options {
            limits: limits.content,
            annotations: true,
            ..Options::default()
        };
        let interpreter = Interpreter::new(doc, options)?.value;
        let layers = doc.layers()?;
        Ok(Detector {
            doc,
            interpreter,
            layers,
            left: limits.walk,
            walk: limits.walk,
            presence: BTreeMap::new(),
            clean: BTreeSet::new(),
        })
    }

    pub(crate) fn page(&mut self, number: u32) -> Result<Detection, Error> {
        let doc = self.doc;
        let place = |error: ifpdf_model::Error| {
            let mut error = Error::from(error);
            error.pages.push((number, error.text.clone()));
            error
        };
        let page = match doc.page(number as usize + 1) {
            Some(page) => page.map_err(place)?,
            None => {
                return Err(Error::new(
                    INPUT,
                    format!(
                        "page {number} (from 0) does not exist: {} pages",
                        doc.page_count()
                    ),
                ));
            }
        };
        let annots = page.annotations().map_err(place)?.value;
        let mut probe = Probe {
            doc,
            annots: &annots,
            cursor: 0,
            current: None,
            mask: 0,
            last_do: None,
            pending: Vec::new(),
            content: BTreeSet::new(),
            hidden: BTreeSet::new(),
            hidden_views: BTreeSet::new(),
            idle: false,
            drawn: BTreeMap::new(),
            patterns: BTreeMap::new(),
            layers: Touched::default(),
            structure: Touched::default(),
            error: None,
        };
        self.interpreter.census(&page, &mut probe).map_err(place)?;
        probe.flush();
        if let Some(error) = probe.error.take() {
            return Err(error);
        }
        let content: Vec<Reason> = probe.content.iter().cloned().collect();
        let mut detection = Detection {
            idle: probe.idle && content.is_empty(),
            content,
            hidden: probe.hidden.iter().cloned().collect(),
            hidden_views: probe.hidden_views.iter().cloned().collect(),
            annotations: Vec::with_capacity(annots.len()),
            layers: probe.layers,
            structure: probe.structure,
        };
        let drawn = std::mem::take(&mut probe.drawn);
        for (index, annotation) in annots.iter().enumerate() {
            let seen = drawn.get(&index);
            let reason = seen.cloned().flatten();
            let layer_hidden =
                seen.is_none() && annotation.printed() && self.hidden_by_layer(annotation);
            let drawn_stream = seen.and(annotation.appearance.as_ref()).and_then(Value::id);
            let mut other = Vec::new();
            if let Some(ap) = annotation.dict().get(b"AP") {
                let (streams, viewed) =
                    appearance_streams(doc, ap).map_err(|error| error.on_page(number))?;
                self.left = self.left.checked_sub(viewed).ok_or_else(|| {
                    Error::new(
                        LIMIT,
                        format!(
                            "'by presence' judgement of appearance streams: more than {} dictionary items per document (Limits::walk)",
                            self.walk
                        ),
                    )
                    .on_page(number)
                })?;
                for stream in streams {
                    if Some(stream) != drawn_stream
                        && self
                            .present(stream)
                            .map_err(|error| error.on_page(number))?
                    {
                        other.push(stream);
                    }
                }
            }
            detection.annotations.push(AnnotDetection {
                at: AnnotRef {
                    page: number,
                    index,
                    id: annotation.id,
                },
                subtype: annotation.subtype.clone(),
                drawn: seen.is_some(),
                layer_hidden,
                drawn_transparent: reason.is_some(),
                other_transparent: other,
                reason,
            });
        }
        Ok(detection)
    }

    /// Скрыта ли печатная аннотация слоем: `/OC` словаря или потока вида выключен (§8.11.3.3;
    /// как интерпретатор). `/OC` не словарь — не скрыта (починка gs: рисует).
    fn hidden_by_layer(&self, annotation: &Annotation) -> bool {
        let off = |oc: &Object| matches!(self.layers.visible(oc), Ok(read) if !read.value);
        annotation.oc().is_some_and(off)
            || annotation
                .appearance
                .as_ref()
                .and_then(Value::dict)
                .and_then(|dict| dict.get(b"OC"))
                .is_some_and(off)
    }

    /// Поток вида прозрачен по наличию ключей §6.16 в нём и в ресурсах вглубь (Т10).
    pub(crate) fn present(&mut self, stream: ObjId) -> Result<bool, Error> {
        if let Some(&known) = self.presence.get(&stream) {
            return Ok(known);
        }
        let mut walker = Walker::new(self.doc, self.left, true);
        walker.limit = self.walk;
        walker.known = std::mem::take(&mut self.clean);
        let walked = walker
            .root(Role::Form, stream, Vec::new())
            .and_then(|()| walker.run());
        self.left = self.left.saturating_sub(walker.spent());
        self.clean = std::mem::take(&mut walker.known);
        walked?;
        let found = walker.found();
        if !found {
            // Обход дошёл до конца без правки: каждое его место чисто вместе с поддеревом.
            // По одному: `append` сливает оба множества целиком — O(чистых мест) на поток
            // (ревью диффа П1а, С1 (б)).
            self.clean.extend(std::mem::take(&mut walker.seen));
        }
        self.presence.insert(stream, found);
        Ok(found)
    }
}

/// Режим `/BM` состояния прозрачен: имя — режим (Compatible — Normal); массив — первое имя,
/// которое знает рендер (кроме CompatibleOverprint), иначе Normal (§11.3.5; как рендер,
/// `ifpdf-render` `mode_of`).
pub(crate) fn blend_transparent(blend: &Object) -> bool {
    let mode = match blend {
        Object::Name(name) => Mode::from_name(name.as_bytes()),
        Object::Array(items) => items.iter().filter_map(Object::as_name).find_map(|name| {
            Mode::from_name(name).filter(|mode| *mode != Mode::CompatibleOverprint)
        }),
        _ => None,
    };
    mode.is_some_and(|mode| mode != Mode::Normal)
}

/// Причины прозрачности состояния (Q.2).
fn state_reasons(state: &GState<'_>, stream: Option<ObjId>) -> Vec<Reason> {
    let mut out = Vec::new();
    if state.alpha.fill < 1.0 || state.alpha.stroke < 1.0 {
        out.push(Reason::Alpha { stream });
    }
    if blend_transparent(&state.blend) {
        out.push(Reason::Blend { stream });
    }
    if state.soft_mask.is_some() {
        out.push(Reason::SoftMask { stream });
    }
    out
}

fn number(value: &Object) -> Option<f64> {
    match value {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// Приёмник событий прогона страницы.
struct Probe<'a, 'd> {
    doc: &'d Document,
    annots: &'a [Annotation],
    /// Следующая аннотация `/Annots` для сопоставления области (рисуются по порядку).
    cursor: usize,
    /// Номер аннотации, которая рисуется.
    current: Option<usize>,
    /// Глубина групп мягких масок.
    mask: usize,
    /// Видимость последнего оператора `Do`: область формы входит сразу за ним.
    last_do: Option<bool>,
    /// Причины прозрачного состояния на `Do` «в ожидании» (ревью диффа П1а, М1): вошли сразу
    /// за `Do` в область формы — сброс, форму судят её события; иначе (повтор области,
    /// который перепись пропускает, форма с нулевым `BBox`) — запись следующим событием.
    pending: Vec<(bool, Reason)>,
    content: BTreeSet<Reason>,
    hidden: BTreeSet<Reason>,
    hidden_views: BTreeSet<Reason>,
    idle: bool,
    /// Нарисованные аннотации: номер → первая причина прозрачности.
    drawn: BTreeMap<usize, Option<Reason>>,
    /// Прозрачен ли `/ExtGState` узора-шейдинга, по номеру узора.
    patterns: BTreeMap<ObjId, bool>,
    /// Слои и структура исполненного (П2, Р6, Р7).
    layers: Touched,
    structure: Touched,
    error: Option<Error>,
}

impl Probe<'_, '_> {
    /// Отметить признак: в виде аннотации, если она рисуется, иначе в содержимом.
    fn touch(current: Option<usize>, touched: &mut Touched) {
        match current {
            Some(_) => touched.annotations = true,
            None => touched.content = true,
        }
    }

    /// Слой и структура рисования (Р6, Р7): скрытое рисование — слой; изображение с
    /// `/OC` — слой, нарисованное с `/StructParent` — структура.
    fn marks(&mut self, paint: &Paint<'_>) {
        if !paint.visible {
            Self::touch(self.current, &mut self.layers);
        }
        if let PaintKind::Image(image) = &paint.kind
            && let Src::Value(value) = &image.dict
            && let Some(dict) = value.dict()
        {
            if dict.get(b"OC").is_some() {
                Self::touch(self.current, &mut self.layers);
            }
            if paint.visible && dict.get(b"StructParent").is_some() {
                Self::touch(self.current, &mut self.structure);
            }
        }
    }

    /// Записать причины `Do` «в ожидании».
    fn flush(&mut self) {
        for (visible, reason) in std::mem::take(&mut self.pending) {
            self.record(visible, reason);
        }
    }

    fn record(&mut self, visible: bool, reason: Reason) {
        if !visible {
            if self.current.is_some() {
                self.hidden_views.insert(reason.clone());
            }
            self.hidden.insert(reason);
            return;
        }
        match self.current {
            Some(index) => {
                let slot = self.drawn.entry(index).or_insert(None);
                if slot.is_none() {
                    *slot = Some(reason);
                }
            }
            None => {
                self.content.insert(reason);
            }
        }
    }

    /// Номер аннотации области: следующая по порядку с тем же номером объекта и словарём.
    fn locate(&mut self, annotation: &Annotation) -> Option<usize> {
        let same =
            |other: &Annotation| other.id == annotation.id && other.dict() == annotation.dict();
        let found = self
            .annots
            .iter()
            .enumerate()
            .skip(self.cursor)
            .find(|(_, other)| same(other))
            .map(|(index, _)| index)
            .or_else(|| self.annots.iter().position(same));
        if let Some(index) = found {
            self.cursor = index + 1;
        }
        found
    }

    /// Прозрачен ли `/ExtGState` узора-шейдинга цвета `color` (Т1).
    fn pattern(&mut self, color: &ifpdf_content::Color<'_>) -> Result<Option<Reason>, Error> {
        let Some(pattern) = color.pattern.as_ref() else {
            return Ok(None);
        };
        if pattern.tiling {
            return Ok(None);
        }
        let id = pattern.id;
        if let Some(id) = id
            && let Some(&known) = self.patterns.get(&id)
        {
            return Ok(known.then_some(Reason::PatternState { pattern: Some(id) }));
        }
        // Словарь состояния читается на месте, без копии: у прямого узора номера нет, и
        // память по номеру его не держит (ревью диффа П1а, сверх С1 (в)).
        let transparent = match pattern
            .pattern
            .dict()
            .and_then(|dict| dict.get(b"ExtGState"))
        {
            Some(Object::Ref(target)) => {
                match self.doc.get(*target)?.as_deref().map(|parsed| &parsed.body) {
                    Some(Body::Object(Object::Dict(dict))) => self.state_transparent(dict)?,
                    _ => false,
                }
            }
            Some(Object::Dict(dict)) => self.state_transparent(dict)?,
            _ => false,
        };
        if let Some(id) = id {
            self.patterns.insert(id, transparent);
        }
        Ok(transparent.then_some(Reason::PatternState { pattern: id }))
    }

    /// Ключи прозрачности словаря `/ExtGState` узора-шейдинга: `ca`/`CA` < 1, режим не
    /// Normal, мягкая маска — словарь.
    fn state_transparent(&self, dict: &ifpdf_model::Dict) -> Result<bool, Error> {
        let alpha = [&b"CA"[..], b"ca"].iter().any(|key| {
            dict.get(key)
                .and_then(number)
                .is_some_and(|value| value < 1.0)
        });
        let blend = dict.get(b"BM").is_some_and(blend_transparent);
        let mask = match dict.get(b"SMask") {
            Some(Object::Dict(_)) => true,
            Some(Object::Ref(target)) => self
                .doc
                .get(*target)?
                .is_some_and(|parsed| matches!(parsed.body, Body::Object(Object::Dict(_)))),
            _ => false,
        };
        Ok(alpha || blend || mask)
    }

    /// Изображение с `/SMask`-потоком или `SMaskInData` > 0 (Q.4).
    fn image_mask(&self, image: &ifpdf_content::Image) -> Result<Option<ObjId>, Error> {
        let Src::Value(value) = &image.dict else {
            return Ok(None);
        };
        let Some(dict) = value.dict() else {
            return Ok(None);
        };
        let smask = match dict.get(b"SMask") {
            Some(Object::Ref(target)) => self
                .doc
                .get(*target)?
                .is_some_and(|parsed| matches!(parsed.body, Body::Stream(_))),
            _ => false,
        };
        let in_data = dict
            .get(b"SMaskInData")
            .and_then(number)
            .is_some_and(|flag| flag > 0.0);
        Ok((smask || in_data).then(|| value.id().unwrap_or_else(|| value.holder())))
    }

    fn paint_checked(&mut self, paint: &Paint<'_>) -> Result<(), Error> {
        let render = paint.state.text.render;
        let (painting, fill, stroke) = match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                (fill.is_some() || *stroke, fill.is_some(), *stroke)
            }
            PaintKind::Text { font, .. } => {
                let fill = matches!(render, 0 | 2 | 4 | 6);
                let stroke = matches!(render, 1 | 2 | 5 | 6);
                let painting = if font.type3.is_some() {
                    render != 3
                } else {
                    fill || stroke
                };
                (painting, fill, stroke)
            }
            PaintKind::Image(image) => (true, image.masks.stencil, false),
            PaintKind::Shading { .. } => (true, false, false),
        };
        if !painting {
            return Ok(());
        }
        let stream = paint.spans.first().map(|span| span.from.stream.id());
        for reason in state_reasons(paint.state, stream) {
            self.record(paint.visible, reason);
        }
        if let PaintKind::Image(image) = &paint.kind
            && let Some(id) = self.image_mask(image)?
        {
            self.record(paint.visible, Reason::ImageMask { image: id });
        }
        for (used, color) in [(fill, &paint.state.fill), (stroke, &paint.state.stroke)] {
            if used && let Some(reason) = self.pattern(color)? {
                self.record(paint.visible, reason);
            }
        }
        Ok(())
    }
}

impl Sink for Probe<'_, '_> {
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        // Р6: разметка слоя и скрытое исполнение — и в группе мягкой маски (она в растре).
        let layer_mark = op.name == b"BDC"
            && op
                .operands
                .first()
                .and_then(Object::as_name)
                .is_some_and(|tag| tag == b"OC");
        if layer_mark || !op.visible {
            Self::touch(self.current, &mut self.layers);
        }
        if self.mask > 0 {
            return Flow::Continue;
        }
        self.flush();
        let stream = Some(op.span.from.stream.id());
        if op.name == b"Do" {
            self.last_do = Some(op.visible);
            self.pending = state_reasons(op.state, stream)
                .into_iter()
                .map(|reason| (op.visible, reason))
                .collect();
        } else {
            self.last_do = None;
            if op.name == b"gs" && op.visible && !state_reasons(op.state, stream).is_empty() {
                self.idle = true;
            }
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.flush();
        self.marks(paint);
        if self.mask > 0 {
            return Flow::Continue;
        }
        match self.paint_checked(paint) {
            Ok(()) => Flow::Continue,
            Err(error) => {
                self.error = Some(error);
                Flow::Stop
            }
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if matches!(scope, Scope::Form { .. }) {
            // Форма исполняется: её рисование судится своими событиями.
            self.pending.clear();
        } else {
            self.flush();
        }
        match scope {
            Scope::SoftMask { .. } => {
                self.last_do = None;
                self.mask += 1;
            }
            Scope::Form { form, group, .. } => {
                if let Some(dict) = form.dict() {
                    if dict.get(b"OC").is_some() {
                        Self::touch(self.current, &mut self.layers);
                    }
                    if dict.get(b"StructParents").is_some() || dict.get(b"StructParent").is_some() {
                        Self::touch(self.current, &mut self.structure);
                    }
                }
                let visible = self.last_do.take().unwrap_or(true);
                if self.mask == 0
                    && group.is_some_and(|group| group.transparency)
                    && let Some(id) = form.id()
                {
                    self.record(visible, Reason::Group { form: id });
                }
            }
            Scope::Annotation { annotation, .. } => {
                self.last_do = None;
                self.current = self.locate(annotation);
                if let Some(index) = self.current {
                    self.drawn.entry(index).or_insert(None);
                }
                // Р6: нарисованная аннотация с `/OC` словаря или потока вида.
                let view_oc = annotation
                    .appearance
                    .as_ref()
                    .and_then(Value::dict)
                    .is_some_and(|dict| dict.get(b"OC").is_some());
                if annotation.oc().is_some() || view_oc {
                    self.layers.annotations = true;
                }
            }
            _ => self.last_do = None,
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.flush();
        match scope {
            Scope::SoftMask { .. } => self.mask = self.mask.saturating_sub(1),
            Scope::Annotation { .. } => self.current = None,
            _ => {}
        }
    }
}
