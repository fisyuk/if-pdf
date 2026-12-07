//! Проход рисований (бриф S1-56, П2, шаг 2; Т1, Т14, Т15).
//!
//! `Interpreter::run` по всем страницам с печатными аннотациями; у каждого изображения —
//! матрицы его рисований (a, b, c, d с `UserUnit`), из них — наименьшее разрешение для
//! любых размеров (`Painted::ppi`: у маски — свои W, H на рисованиях родителя, Т5).
//! Рисования под выключенным `BDC /OC` (`visible = false`) учитываются. Скрытый `Do`
//! (XObject с выключенным `/OC` интерпретатор не исполняет): у изображения — матрица
//! `Do` (объект — по последнему `Lookup` категории `XObject`), у формы — всё, что в ней
//! (с вложенными формами, узорами, глифами, встроенными), в «скрытый слой»; так же —
//! аннотация с выключенным `/OC`. Страница, чей прогон вернул `Err`, — всё из её
//! ресурсов, потоков и видов аннотаций в «неполный прогон».
//!
//! Порядок событий интерпретатора у `Do` (перепись, «Посадка 2, шаг 0»): у формы
//! `Operator` `Do` приходит до `enter`, между ними возможны `Lookup`; у изображения
//! `Paint` — до `Operator` `Do`. `Do` формы без следующего `enter` — не исполнен.
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use ifpdf_content::{
    Flow, Image, Interpreter, Lookup, Operator, Options, Paint, PaintKind, Scope, Sink, Span, Src,
    StreamRef,
};
use ifpdf_image::resample;
use ifpdf_model::{Body, Category, Document, ObjId, Object};

use crate::{Error, Limits, Target, codes};

/// Рисования одного изображения.
pub(crate) struct Painted {
    /// Событие первого рисования; `None` — только скрытый `Do`.
    pub image: Option<Image>,
    /// Встроенное: span `BI … EI` первого рисования и номер страницы (с 1), если поток —
    /// часть `/Contents` (перечитывание после записи, Т10).
    pub inline: Option<(Span, Option<usize>)>,
    /// Матрицы рисований (a, b, c, d, умноженные на `UserUnit`), без повторов.
    pub matrices: Vec<[f64; 4]>,
    known: HashSet<[u64; 4]>,
}

impl Painted {
    fn new() -> Painted {
        Painted {
            image: None,
            inline: None,
            matrices: Vec::new(),
            known: HashSet::new(),
        }
    }

    fn add(&mut self, ctm: &[f64; 6], unit: f64) {
        let m = [ctm[0] * unit, ctm[1] * unit, ctm[2] * unit, ctm[3] * unit];
        if self.known.insert(m.map(f64::to_bits)) {
            self.matrices.push(m);
        }
    }

    /// Наименьшее разрешение изображения `width × height` по рисованиям `matrices` (Т1,
    /// Т2: ppi рисования — как у gs, `resample::ppi`); рисования без площади (ppi 0)
    /// не считаются; `None` — нет ни одного рисования с площадью.
    pub fn ppi(matrices: &[[f64; 4]], width: u32, height: u32) -> Option<f64> {
        matrices
            .iter()
            .map(|m| resample::ppi([m[0], m[1], m[2], m[3], 0.0, 0.0], width, height))
            .filter(|p| *p > 0.0 && p.is_finite())
            .reduce(f64::min)
    }
}

/// Итог прохода.
pub(crate) struct Scan {
    pub painted: BTreeMap<Target, Painted>,
    /// В форме или аннотации с выключенным `/OC` (Т1).
    pub hidden: BTreeSet<ObjId>,
    /// Объекты страниц с неполным прогоном: ресурсы, потоки, виды аннотаций (Т1).
    pub incomplete: BTreeSet<ObjId>,
    /// Страница не открылась: неполон весь документ.
    pub all_incomplete: bool,
}

impl Scan {
    /// Причина оставить изображение по проходу (Т1).
    pub fn kept(&self, target: &Target) -> Option<crate::Reason> {
        let id = match target {
            Target::Object(id) => *id,
            Target::Inline { stream, .. } => *stream,
        };
        if self.all_incomplete || self.incomplete.contains(&id) {
            Some(crate::Reason::IncompleteRun)
        } else if self.hidden.contains(&id) {
            Some(crate::Reason::HiddenLayer)
        } else {
            None
        }
    }
}

struct Pass {
    unit: f64,
    /// Номер страницы прогона (с 1).
    page: usize,
    painted: BTreeMap<Target, Painted>,
    /// Последний найденный XObject и было ли после него рисование.
    pending: Option<ObjId>,
    executed: bool,
    /// Форма, чей `Do` пришёл: исполнена, если следующее событие — вход в неё.
    form_check: Option<(ObjId, bool)>,
    hidden_forms: BTreeSet<ObjId>,
}

impl Pass {
    fn flush(&mut self) {
        if let Some((id, visible)) = self.form_check.take()
            && !visible
        {
            self.hidden_forms.insert(id);
        }
    }
}

impl Sink for Pass {
    fn lookup(&mut self, l: &Lookup<'_>) {
        // Поиски между `Do` формы и входом в неё (группа, ресурсы) решения не меняют.
        if l.category == Category::XObject {
            self.pending = l.found.and_then(|(v, _)| v.id());
            self.executed = false;
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Form { form, .. } = scope
            && self.form_check.is_some_and(|(id, _)| form.id() == Some(id))
        {
            self.form_check = None;
        }
        self.flush();
        self.pending = None;
        Flow::Continue
    }

    fn leave(&mut self, _: &Scope<'_>) {
        self.flush();
        self.pending = None;
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.flush();
        if op.name != b"Do" {
            return Flow::Continue;
        }
        let Some(id) = self.pending.take() else {
            return Flow::Continue;
        };
        if self.executed {
            return Flow::Continue;
        }
        // `Do` без рисования: XObject не исполнен (выключенный `/OC`) или форма, вход в
        // которую придёт следующим событием.
        if op.visible {
            // Видимый `Do` без рисования — форма (вход следом или нулевой `BBox`).
            self.form_check = Some((id, true));
            return Flow::Continue;
        }
        let unit = self.unit;
        let ctm = op.state.ctm.exact;
        // Тип XObject решает словарь: изображение — матрица `Do`, форма — «скрытый слой».
        self.form_check = Some((id, false));
        self.painted
            .entry(Target::Object(id))
            .or_insert_with(Painted::new)
            .add(&ctm, unit);
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.flush();
        self.executed = true;
        let PaintKind::Image(image) = &paint.kind else {
            return Flow::Continue;
        };
        let image: &Image = image;
        let (target, inline) = match &image.dict {
            Src::Value(v) if !image.inline() => match v.id() {
                Some(id) => (Target::Object(id), None),
                None => return Flow::Continue,
            },
            _ => match paint.spans.first() {
                Some(span) => {
                    let page =
                        matches!(span.from.stream, StreamRef::Contents { .. }).then_some(self.page);
                    (
                        Target::Inline {
                            stream: span.from.stream.id(),
                            offset: span.from.offset,
                        },
                        Some((*span, page)),
                    )
                }
                None => return Flow::Continue,
            },
        };
        let painted = self.painted.entry(target).or_insert_with(Painted::new);
        if painted.image.is_none() {
            painted.image = Some(image.clone());
            painted.inline = inline;
        }
        painted.add(&paint.state.ctm.exact, self.unit);
        Flow::Continue
    }
}

fn stream_subtype(doc: &Document, id: ObjId) -> Option<Vec<u8>> {
    match &doc.get(id).ok()??.body {
        Body::Stream(s) => s
            .dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .map(<[u8]>::to_vec),
        Body::Object(_) => None,
    }
}

fn resolve(doc: &Document, o: &Object) -> Option<Object> {
    match o {
        Object::Ref(r) => match &doc.get(*r).ok()??.body {
            Body::Object(x) => Some(x.clone()),
            Body::Stream(_) => Some(Object::Ref(*r)),
        },
        x => Some(x.clone()),
    }
}

/// Объекты, достижимые от `roots` по ссылкам значений (словари потоков — тоже), кроме
/// ключей `/Parent` и `/P`: ресурсы с вложенными формами, узорами, шрифтами Type 3.
fn closure(
    doc: &Document,
    roots: Vec<Object>,
    limit: usize,
    out: &mut BTreeSet<ObjId>,
) -> Result<(), Error> {
    let mut queue: VecDeque<Object> = roots.into();
    let mut count = 0usize;
    while let Some(o) = queue.pop_front() {
        count += 1;
        if count > limit {
            return Err(Error::at(
                codes::LIMIT,
                format!("resource walk: more than {limit} values"),
                crate::Place::Plan("limits.reachable"),
            ));
        }
        match o {
            Object::Ref(id) => {
                if !out.insert(id) {
                    continue;
                }
                let Ok(Some(p)) = doc.get(id) else { continue };
                match &p.body {
                    Body::Object(x) => queue.push_back(x.clone()),
                    Body::Stream(s) => queue.push_back(Object::Dict(s.dict.clone())),
                }
            }
            Object::Array(a) => queue.extend(a.iter().cloned()),
            Object::Dict(d) => queue.extend(
                d.iter()
                    .filter(|(k, _)| !matches!(k.as_bytes(), b"Parent" | b"P"))
                    .map(|(_, v)| v.clone()),
            ),
            _ => {}
        }
    }
    Ok(())
}

/// Проход по всем страницам.
pub(crate) fn scan(doc: &Document, limits: &Limits) -> Result<Scan, Error> {
    let mut out = Scan {
        painted: BTreeMap::new(),
        hidden: BTreeSet::new(),
        incomplete: BTreeSet::new(),
        all_incomplete: false,
    };
    let options = Options {
        limits: limits.content,
        ..Options::default()
    };
    let Ok(interp) = Interpreter::new(doc, options) else {
        out.all_incomplete = true;
        return Ok(out);
    };
    let interp = interp.value;
    let layers = doc.layers().ok();
    let mut pass = Pass {
        unit: 1.0,
        page: 0,
        painted: BTreeMap::new(),
        pending: None,
        executed: false,
        form_check: None,
        hidden_forms: BTreeSet::new(),
    };
    let mut hidden_roots = Vec::new();
    for n in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(n) else {
            out.all_incomplete = true;
            continue;
        };
        let annots: Vec<Object> = match page.dict().get(b"Annots").and_then(|a| resolve(doc, a)) {
            Some(Object::Array(a)) => a.iter().filter_map(|x| resolve(doc, x)).collect(),
            _ => Vec::new(),
        };
        let mut appearances = Vec::new();
        for a in &annots {
            let a = match a {
                Object::Dict(d) => d.clone(),
                _ => continue,
            };
            let Some(ap) = a.get(b"AP").cloned() else {
                continue;
            };
            let hidden = a.get(b"OC").is_some_and(|oc| {
                layers
                    .as_ref()
                    .and_then(|l| l.visible(oc).ok())
                    .is_some_and(|r| !r.value)
            });
            if hidden {
                hidden_roots.push(ap.clone());
            }
            appearances.push(ap);
        }
        pass.unit = page.user_unit();
        pass.page = n;
        pass.pending = None;
        pass.executed = false;
        pass.form_check = None;
        let failed = interp.run(&page, &mut pass).is_err();
        pass.flush();
        if failed {
            let mut roots = vec![Object::Dict(page.resources().dict().clone())];
            if let Some(c) = page.dict().get(b"Contents") {
                roots.push(c.clone());
            }
            roots.extend(appearances);
            closure(doc, roots, limits.reachable, &mut out.incomplete)?;
        }
    }
    // Скрытый `Do`: формы — в «скрытый слой», изображения остаются с матрицей `Do`.
    let mut forms = BTreeSet::new();
    for id in std::mem::take(&mut pass.hidden_forms) {
        if stream_subtype(doc, id).as_deref() == Some(b"Image") {
            continue;
        }
        forms.insert(id);
        pass.painted.remove(&Target::Object(id));
    }
    hidden_roots.extend(forms.into_iter().map(Object::Ref));
    closure(doc, hidden_roots, limits.reachable, &mut out.hidden)?;
    out.painted = pass.painted;
    Ok(out)
}
