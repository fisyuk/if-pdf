//! Решение по страницам и аннотациям и нейтрализация остаточных ключей (бриф S1-59, П1а,
//! шаги 3–4; Т2, Т10, Т12, Т15).
//!
//! Подготовка ([`prepare`]) — на `&Document`: обнаружение на всех страницах; растр
//! сводимых страниц (по Q или `force`; П1б, `raster`); решения по аннотациям; обход
//! объектов, достижимых с несводимых страниц, с оставленных аннотаций и с `/AcroForm /DR`;
//! предупреждения. Запись ([`Plan::commit`]) — в транзакции вызывающего (`edit_pages`; П3,
//! Р2): правки ключей на месте, снятие аннотаций, затем растр сведённых страниц; при отказе
//! документ прежний.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::edit::annots::{self as content_annots, Unlink};
use ifpdf_model::{
    Annotation, Body, Dict, Document, ErrorKind, Name, ObjId, Object, Page, PageEdit, Put,
};

use crate::detect::{Detection, Detector, Reason};
use crate::error::{
    ANNOTATION, ANNOTATION_DROPPED, ANNOTATION_VIEW, Error, FORM, INPUT, LAYERS, NEED_APPEARANCES,
    NOT_READY, STRUCTURE, Warning,
};
use crate::raster::{self, Raster};
use crate::walk::{self, Change, Role, Step, Target, Walker, locate, navigate};
use crate::{AnnotRef, Annotations, Flatten, Limits, PageReport, Report};

/// Что записать.
#[derive(Default)]
pub(crate) struct Plan {
    /// Правки ключей по держателям.
    changes: BTreeMap<ObjId, Vec<Change>>,
    /// Снимаемые с `/Annots` по номеру в массиве (и всплывающие при разметке): страница
    /// (с 0) → номера. Запись — одна перезапись `/Annots` на страницу (ревью диффа П1а,
    /// С1 (а)).
    dropped: BTreeMap<u32, BTreeSet<usize>>,
    /// Растры сведённых страниц по порядку страниц и имена ресурсов страницы, которые
    /// берут виды оставленных аннотаций (П1б, шаг 6).
    rasters: Vec<(Raster, BTreeSet<Vec<u8>>)>,
    /// Links of the annotations painted into the raster at `Render` (П4, D7): fields of
    /// widgets, `/Popup` of parents of popups.
    unlink: Option<Unlink>,
    report: Report,
}

/// Подготовка: обнаружение, решения, правки. Документ не меняется.
pub(crate) fn prepare(doc: &Document, flatten: &Flatten, limits: &Limits) -> Result<Plan, Error> {
    let count =
        u32::try_from(doc.page_count()).map_err(|_| Error::new(INPUT, "pages exceed u32"))?;
    let mut detector = Detector::new(doc, limits)?;
    let mut detections = Vec::with_capacity(doc.page_count());
    let mut flat = Vec::new();
    for number in 0..count {
        let detection = detector.page(number)?;
        let forced = flatten.force.contains(&number);
        if forced || detection.transparent() {
            flat.push((number, forced));
        }
        detections.push(detection);
    }
    // Шаг 7: нарисованная прозрачная аннотация сводимой страницы при `Keep` — впечатать
    // её без растра нельзя (Т10).
    let drawn: Vec<(u32, String)> = flat
        .iter()
        .filter_map(|(number, _)| {
            let detection = detections.get(*number as usize)?;
            let index = detection
                .annotations
                .iter()
                .find(|annotation| annotation.drawn_transparent)
                .map(|annotation| annotation.at.index)?;
            Some((
                *number,
                format!("annotation {index}: the drawn appearance is transparent"),
            ))
        })
        .collect();
    if !drawn.is_empty() && flatten.annotations == Annotations::Keep {
        let mut error = Error::new(
            ANNOTATION,
            "Annotations::Keep: drawn transparent annotation on a flattenable page (T10)",
        );
        error.pages = drawn;
        return Err(error);
    }
    let render = flatten.annotations == Annotations::Render;
    // П4, D7: at `Render` a painted widget leaves with its field and a painted popup leaves
    // the `/Popup` of its staying parent; decided and refused before rendering (T12).
    let (unlink, widgets) = if render {
        unlink_rendered(doc, &flat, &detections)?
    } else {
        (None, 0)
    };

    let mut plan = Plan::default();
    if let Some(unlink) = unlink {
        let unlinked = unlink.report().clone();
        if !unlinked.fields.is_empty() {
            let removed = if unlinked.acroform_removed {
                "/AcroForm removed: no field stays"
            } else {
                "/AcroForm kept"
            };
            plan.report.warnings.push(Warning {
                code: FORM,
                text: format!(
                    "{} nodes taken out of the form field tree (fields and widget kids): their \
                     widgets ({widgets}) are painted into the raster; {removed}",
                    unlinked.fields.len()
                ),
                page: None,
                object: None,
            });
        }
        plan.report.fields = unlinked.fields;
        plan.report.acroform_removed = unlinked.acroform_removed;
        plan.report
            .warnings
            .extend(unlinked.warnings.into_iter().map(|warning| Warning {
                code: warning.code,
                text: warning.text,
                page: None,
                object: warning.object,
            }));
        plan.unlink = Some(unlink);
    }
    if widgets > 0 && need_appearances(doc)? {
        plan.report.warnings.push(Warning {
            code: NEED_APPEARANCES,
            text: format!(
                "/NeedAppearances true: {widgets} widgets painted into the raster as their \
                 appearance streams are, not built from /V (ISO 32000-2 table 224: the key is \
                 deprecated in PDF 2.0)"
            ),
            page: None,
            object: None,
        });
    }
    // Растр сводимых страниц (П1б): всё — до записи (Т12).
    let mut spent = 0u64;
    let mut flattened = BTreeSet::new();
    for (number, forced) in &flat {
        let page = page_of(doc, *number)?;
        let detection = detections
            .get(*number as usize)
            .ok_or_else(|| Error::new(INPUT, "page outside the document"))?;
        let raster = raster::render(doc, &page, *number, flatten, limits, spent)?;
        let bytes = raster.data.len() as u64;
        spent = spent.saturating_add(bytes);
        let names =
            carried(doc, &page, detection, render).map_err(|error| error.on_page(*number))?;
        plan.report.pages.push(PageReport {
            page: *number,
            reasons: detection.content.clone(),
            forced: *forced,
            width: raster.width,
            height: raster.height,
            dpi: flatten.dpi,
            spots: raster.spots(),
            bytes,
            unavailable: raster.unavailable.clone(),
            rendered_annotations: Vec::new(),
            rendered_popups: Vec::new(),
        });
        flattened.insert(*number);
        plan.rasters.push((raster, names));
    }

    let mut walker = Walker::new(doc, limits.walk, false);
    // Остаток предела поиска мест прямых словарей на документ.
    let mut left = limits.walk;
    let mut claims = Claims::new();
    // Косвенные массивы `/Annots`: номер страницы → массив (ревью диффа П1а, Ср2).
    let mut arrays: BTreeMap<u32, (ObjId, Option<ObjId>)> = BTreeMap::new();
    acroform_root(doc, &mut walker)?;
    walker.run()?;
    // Корни страницы — и сразу обход: отказ по пределу или месту несёт номер страницы
    // (ревью диффа П1а, М5); пройденное раньше не обходится снова (`seen`).
    for (number, detection) in (0..count).zip(&detections) {
        // Ресурсы сведённой страницы растр больше не берёт; обходятся, только если виды
        // оставленных аннотаций берут из них имена (они переносятся в новый словарь).
        let walk_resources = !flattened.contains(&number)
            || plan
                .rasters
                .iter()
                .any(|(raster, names)| raster.page == number && !names.is_empty());
        page_roots(
            doc,
            (number, walk_resources, flattened.contains(&number), render),
            detection,
            &mut walker,
            &mut plan,
            &mut arrays,
            (&mut left, &mut claims),
        )
        .and_then(|()| walker.run())
        .map_err(|error| error.on_page(number))?;
    }
    plan.changes = std::mem::take(&mut walker.changes);
    move_to_pages(&mut plan, &arrays);
    let neutralized: BTreeSet<(ObjId, Name)> = plan
        .changes
        .iter()
        .flat_map(|(holder, list)| {
            list.iter()
                .map(move |change| (*holder, Name::new(change.key)))
        })
        .collect();
    plan.report.neutralized = neutralized.into_iter().collect();
    Ok(plan)
}

/// Корни обхода страницы `number` (ресурсы, оставленные аннотации), снятие аннотаций и
/// предупреждения.
fn page_roots(
    doc: &Document,
    (number, walk_resources, flat, render): (u32, bool, bool, bool),
    detection: &Detection,
    walker: &mut Walker<'_>,
    plan: &mut Plan,
    arrays: &mut BTreeMap<u32, (ObjId, Option<ObjId>)>,
    (left, claims): (&mut usize, &mut Claims),
) -> Result<(), Error> {
    let page = page_of(doc, number)?;
    let key = page.id().map_or(PageKey::Number(number), PageKey::Object);
    let mut places = Places {
        left,
        claims,
        page: number,
    };
    if walk_resources {
        resources_root(doc, &page, key, walker, &mut places)?;
    }
    if let Some(Object::Ref(array)) = page.dict().get(b"Annots") {
        arrays.insert(number, (*array, page.id()));
    }
    let annots = page.annotations()?.value;
    let removed = removal(&annots, detection, flat && render);
    // Р7: снятая при `Render` аннотация — элемент структуры.
    let mut structure = false;
    for (index, annotation) in annots.iter().enumerate() {
        let at = AnnotRef {
            page: number,
            index,
            id: annotation.id,
        };
        if let Some(cause) = removed.get(&index) {
            plan.dropped.entry(number).or_default().insert(index);
            if let Some(list) = rendered_list(&mut plan.report, number, *cause) {
                list.push(at);
                structure |= annotation.dict().get(b"StructParent").is_some();
                continue;
            }
            let subtype = String::from_utf8_lossy(annotation.subtype.as_bytes());
            let text = match cause {
                Cause::PopupOf(parent) => format!(
                    "popup annotation {index} /{subtype} removed from /Annots together with its markup {parent}"
                ),
                _ => format!(
                    "annotation {index} /{subtype} is not drawn when printing, appearance is transparent: removed from /Annots"
                ),
            };
            plan.report.dropped_annotations.push(at);
            plan.report.warnings.push(Warning {
                code: ANNOTATION_DROPPED,
                text,
                page: Some(number),
                object: annotation.id,
            });
            continue;
        }
        annotation_root(doc, annotation, (key, index), walker, &mut places)?;
        if let Some(found) = detection.annotations.get(index) {
            plan.report
                .warnings
                .extend(annotation_warnings(annotation, found));
        }
    }
    // Нейтрализованное скрытое (П1а). На сведённой странице скрытое содержимого ушло в
    // растр (о слоях говорит `flat_warnings`, Р6); остаются виды оставленных нарисованных
    // аннотаций — при `Keep`; при `Render` нарисованные сняты (ревью диффа П2, п. 1).
    let hidden: &[Reason] = match (flat, render) {
        (false, _) => &detection.hidden,
        (true, false) => &detection.hidden_views,
        (true, true) => &[],
    };
    if !hidden.is_empty() {
        plan.report.warnings.push(Warning {
            code: LAYERS,
            text: format!(
                "transparency in hidden content ({}) neutralised: the appearance changes when the layer is switched on",
                labels(hidden)
            ),
            page: Some(number),
            object: None,
        });
    }
    if flat {
        flat_warnings(
            &page,
            detection,
            (number, render, structure),
            &mut plan.report,
        );
    }
    Ok(())
}

/// Предупреждения сведённой страницы о слоях (Р6) и структуре (Р7, Т15). Части про
/// аннотации — только при `Render`: при `Keep` виды не в растре.
fn flat_warnings(
    page: &Page<'_>,
    detection: &Detection,
    (number, render, removed): (u32, bool, bool),
    report: &mut Report,
) {
    if detection.layers.rastered(render) {
        report.warnings.push(Warning {
            code: LAYERS,
            text: "flattened page touches optional content: hidden content did not reach the raster, visible content lost its layer; /OCProperties not touched (T15)"
                .to_string(),
            page: Some(number),
            object: None,
        });
    }
    if page.dict().get(b"StructParents").is_some()
        || detection.structure.rastered(render)
        || removed
    {
        report.warnings.push(Warning {
            code: STRUCTURE,
            text: "flattened page carries structure: marked content went into the raster, the structure tree and /StructParents not touched (T15)"
                .to_string(),
            page: Some(number),
            object: None,
        });
    }
}

/// Перечень отчёта сведённой страницы для снятой при `Render` (Р8); снятые П1а — `None`
/// (они в `Report::dropped_annotations`).
fn rendered_list(report: &mut Report, number: u32, cause: Cause) -> Option<&mut Vec<AnnotRef>> {
    let page = report.pages.iter_mut().find(|page| page.page == number)?;
    match cause {
        Cause::Rendered => Some(&mut page.rendered_annotations),
        Cause::RenderedPopup(_) => Some(&mut page.rendered_popups),
        Cause::Transparent | Cause::PopupOf(_) => None,
    }
}

/// D7: annotations painted into the raster of flattened pages at `Render` (causes
/// `Rendered`, `RenderedPopup`) leave the document with their links
/// ([`content_annots::unlink`]); and the number of widgets painted. An `unlink` refusal is
/// `flatten.not_ready` on the page of the first pair with the refused object.
fn unlink_rendered(
    doc: &Document,
    flat: &[(u32, bool)],
    detections: &[Detection],
) -> Result<(Option<Unlink>, usize), Error> {
    let mut gone = Vec::new();
    let mut widgets = 0usize;
    for (number, _) in flat {
        let page = page_of(doc, *number)?;
        let annots = page
            .annotations()
            .map_err(|error| Error::from(error).on_page(*number))?
            .value;
        let Some(detection) = detections.get(*number as usize) else {
            continue;
        };
        for (index, cause) in removal(&annots, detection, true) {
            let Some(annotation) = annots.get(index) else {
                continue;
            };
            match cause {
                Cause::Rendered if annotation.subtype.as_bytes() == b"Widget" => widgets += 1,
                Cause::Rendered | Cause::RenderedPopup(_) => {}
                Cause::Transparent | Cause::PopupOf(_) => continue,
            }
            // Direct dictionaries need nothing: fields and `/Popup` refer by reference.
            if let Some(id) = annotation.id {
                gone.push((*number as usize + 1, id));
            }
        }
    }
    let unlink = content_annots::unlink(doc, &gone).map_err(|failure| {
        let mut error = Error::new(NOT_READY, failure.message.clone());
        error.object = failure.object;
        if let Some((page, _)) = failure
            .object
            .and_then(|object| gone.iter().find(|(_, id)| *id == object))
        {
            error.pages.push(((*page - 1) as u32, failure.message));
        }
        error
    })?;
    Ok(((!unlink.is_empty()).then_some(unlink), widgets))
}

/// `/AcroForm /NeedAppearances` is true (a reference resolved one level).
fn need_appearances(doc: &Document) -> Result<bool, Error> {
    let resolve = |object: Option<&Object>| -> Result<Option<Object>, Error> {
        Ok(match object {
            Some(Object::Ref(id)) => match doc.get(*id)? {
                Some(parsed) => match &parsed.body {
                    Body::Object(object) => Some(object.clone()),
                    Body::Stream(_) => None,
                },
                None => None,
            },
            other => other.cloned(),
        })
    };
    let Some(Object::Dict(form)) = resolve(doc.catalog().get(b"AcroForm"))? else {
        return Ok(false);
    };
    Ok(matches!(
        resolve(form.get(b"NeedAppearances"))?,
        Some(Object::Bool(true))
    ))
}

impl Plan {
    /// Писать нечего: правок ключей, снятий и растров нет (П3, Р2).
    pub(crate) fn is_empty(&self) -> bool {
        self.changes.is_empty()
            && self.dropped.is_empty()
            && self.rasters.is_empty()
            && self.unlink.is_none()
    }

    /// Сводимые страницы (с 0) по порядку: их содержимое заменяет растр.
    pub(crate) fn pages(&self) -> Vec<usize> {
        self.rasters
            .iter()
            .map(|(raster, _)| raster.page as usize)
            .collect()
    }

    /// Итог без записи.
    pub(crate) fn into_report(self) -> Report {
        self.report
    }

    /// Writes into the transaction `edit`: key changes, then removal of annotations by
    /// number in `/Annots` (one rewrite of the array per page), then the links of the
    /// removed annotations (П4, D7: fields, `/Popup`), then the raster of the flattened
    /// pages (Т12).
    /// `/LastModified` не ставится: его ставит вызывающий (П3, Р2).
    pub(crate) fn commit(self, edit: &mut PageEdit<'_>) -> Result<Report, ifpdf_model::Error> {
        let Plan {
            changes,
            dropped,
            rasters,
            unlink,
            mut report,
        } = self;
        // Страницы со снятием: их правки — вместе с перезаписью `/Annots`.
        let mut pages = BTreeMap::new();
        for (page, indices) in &dropped {
            let number = *page as usize + 1;
            pages.insert(edit.page_id(number)?, (number, indices));
        }
        for (holder, list) in &changes {
            if pages.contains_key(holder) {
                continue;
            }
            edit.batch().edit(*holder, |put| {
                for change in list {
                    if !walk::apply(put, change) {
                        return Err(misplaced(*holder));
                    }
                }
                Ok(())
            })?;
        }
        for (id, (number, indices)) in &pages {
            let list = changes.get(id).map_or(&[][..], Vec::as_slice);
            drop_annots(edit, *number, indices, list)?;
        }
        // No new objects before the rasters: their numbering stays (П3).
        if let Some(unlink) = unlink {
            unlink.commit(edit)?;
        }
        // Растр сведённых страниц по порядку страниц (П1б, шаги 5–6): функция запасного,
        // изображение, содержимое, словарь страницы.
        let mut images = Vec::with_capacity(rasters.len());
        for (mut raster, names) in rasters {
            images.push(put_raster(edit, &mut raster, &names)?);
        }
        report.images = images;
        Ok(report)
    }
}

/// Записать растр страницы: новые объекты, новое содержимое `q … cm /ImN Do Q` (Т18),
/// новый прямой `/Resources` (изображение и перенесённые имена видов аннотаций), без
/// `/Group` (Т9); `/Rotate`, боксы, `/Annots` — как были.
fn put_raster(
    edit: &mut PageEdit<'_>,
    raster: &mut Raster,
    names: &BTreeSet<Vec<u8>>,
) -> Result<ObjId, ifpdf_model::Error> {
    let number = raster.page as usize + 1;
    let function = match raster.function() {
        Some(function) => Some(edit.batch().add(function)?),
        None => None,
    };
    let space = raster.space(function);
    let mut resources = Dict::default();
    if !names.is_empty() {
        for (category, value) in edit.resources(number)?.iter() {
            let Some(entries) = category_dict(edit, value)? else {
                continue;
            };
            let kept: Vec<(Name, Object)> = entries
                .iter()
                .filter(|(name, _)| names.contains(name.as_bytes()))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect();
            if !kept.is_empty() {
                resources.insert(category.clone(), Object::Dict(Dict::from_pairs(kept)?));
            }
        }
    }
    let mut xobjects = match resources.remove(b"XObject") {
        Some(Object::Dict(dict)) => dict,
        _ => Dict::default(),
    };
    let name = (0u32..)
        .map(|i| Name::new(format!("Im{i}")))
        .find(|name| xobjects.get(name.as_bytes()).is_none())
        .unwrap_or_else(|| Name::new("Im"));
    let image = edit.batch().add(raster.image(space))?;
    let content = edit.batch().add(raster.content(&name))?;
    xobjects.insert(name, Object::Ref(image));
    resources.insert(Name::new("XObject"), Object::Dict(xobjects));
    let id = edit.page_id(number)?;
    let mut dict = edit.page_dict(number)?;
    dict.insert(Name::new("Contents"), Object::Ref(content));
    dict.insert(Name::new("Resources"), Object::Dict(resources));
    dict.remove(b"Group");
    edit.batch().put(id, Put::Object(Object::Dict(dict)))?;
    Ok(image)
}

/// Словарь категории ресурсов — прямой или по ссылке; иное — `None`.
fn category_dict(
    edit: &mut PageEdit<'_>,
    value: &Object,
) -> Result<Option<Dict>, ifpdf_model::Error> {
    match value {
        Object::Dict(dict) => Ok(Some(dict.clone())),
        Object::Ref(id) => Ok(match edit.batch().get(*id)?.as_deref().map(|p| &p.body) {
            Some(Body::Object(Object::Dict(dict))) => Some(dict.clone()),
            _ => None,
        }),
        _ => Ok(None),
    }
}

/// Имена, которые потоки вида оставленных аннотаций сводимой страницы без своего
/// `/Resources` берут из ресурсов страницы (П1б, шаг 6): имена операндов их операторов
/// (`ifpdf_content::edit::operators`); поток не читается — `flatten.not_ready`.
fn carried(
    doc: &Document,
    page: &Page<'_>,
    detection: &Detection,
    render: bool,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let mut names = BTreeSet::new();
    let annots = page.annotations()?.value;
    let removed = removal(&annots, detection, render);
    for (index, annotation) in annots.iter().enumerate() {
        if removed.contains_key(&index) {
            continue;
        }
        let Some(ap) = annotation.dict().get(b"AP") else {
            continue;
        };
        let (streams, _) = walk::appearance_streams(doc, ap)?;
        for id in streams {
            let own = match doc.get(id)?.as_deref().map(|parsed| &parsed.body) {
                Some(Body::Stream(stream)) => stream.dict.get(b"Resources").is_some(),
                _ => true,
            };
            if own {
                continue;
            }
            let records =
                ifpdf_content::edit::operators(doc, ifpdf_content::edit::OpTarget::Stream(id))
                    .map_err(|error| {
                        let mut error = Error::new(
                            NOT_READY,
                            format!(
                                "resource names of the appearance of annotation {index} cannot be determined: {}",
                                error.message
                            ),
                        );
                        error.object = Some(id);
                        error
                    })?;
            for record in records {
                let inline = record
                    .inline
                    .iter()
                    .filter_map(|inline| inline.dict.as_ref())
                    .flat_map(|dict| dict.iter().map(|(_, value)| value.clone()));
                for value in record.operands.into_iter().chain(inline) {
                    if let Object::Name(name) = value {
                        names.insert(name.as_bytes().to_vec());
                    }
                }
            }
        }
    }
    Ok(names)
}

fn misplaced(holder: ObjId) -> ifpdf_model::Error {
    let mut error =
        ifpdf_model::Error::new(ErrorKind::Malformed, "neutralisation edit place not found");
    error.object = Some(holder);
    error
}

/// Страница со снятием получает прямой массив `/Annots` (как `remove_annotation`): правки
/// прямых словарей в её косвенном массиве переходят в словарь страницы (путь `/Annots`,
/// номер в массиве), держатель в `neutralized` — страница (ревью диффа П1а, Ср2). Массив,
/// на который ссылается и страница без снятия, правится и сам.
fn move_to_pages(plan: &mut Plan, arrays: &BTreeMap<u32, (ObjId, Option<ObjId>)>) {
    let mut kept: BTreeSet<ObjId> = BTreeSet::new();
    let mut moves: Vec<(ObjId, ObjId)> = Vec::new();
    for (number, (array, page)) in arrays {
        match page {
            Some(page) if plan.dropped.contains_key(number) => moves.push((*array, *page)),
            _ => {
                kept.insert(*array);
            }
        }
    }
    for (array, page) in &moves {
        let Some(list) = plan.changes.get(array) else {
            continue;
        };
        let moved: Vec<Change> = list
            .iter()
            .map(|change| {
                let mut path = vec![Step::Key(b"Annots".to_vec())];
                path.extend(change.path.iter().cloned());
                Change {
                    path,
                    key: change.key,
                    value: change.value.clone(),
                }
            })
            .collect();
        plan.changes.entry(*page).or_default().extend(moved);
    }
    for (array, _) in &moves {
        if !kept.contains(array) {
            plan.changes.remove(array);
        }
    }
}

/// Снять с `/Annots` элементы с номерами `indices` (косвенные и прямые словари, всплывающие
/// при разметке): новой записью массива в словаре страницы (прямой массив, как
/// `remove_annotation`); пустой — ключ убирается. Правки `changes` держателя-страницы
/// (и перенесённые из косвенного массива, путь `/Annots`) применяются до снятия, по
/// прежним номерам.
fn drop_annots(
    edit: &mut PageEdit<'_>,
    page: usize,
    indices: &BTreeSet<usize>,
    changes: &[Change],
) -> Result<(), ifpdf_model::Error> {
    let id = edit.page_id(page)?;
    let before = edit.page_dict(page)?;
    let malformed = || {
        let mut error = ifpdf_model::Error::new(ErrorKind::Malformed, "/Annots is not an array");
        error.object = Some(id);
        error
    };
    let items = match before.get(b"Annots") {
        Some(Object::Array(items)) => items.clone(),
        Some(Object::Ref(target)) => match edit.batch().get(*target)?.as_deref() {
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Array(items)) => items.clone(),
                _ => return Err(malformed()),
            },
            None => return Err(malformed()),
        },
        _ => return Err(malformed()),
    };
    let mut dict = before;
    dict.insert(Name::new("Annots"), Object::Array(items));
    let mut put = Put::Object(Object::Dict(dict));
    for change in changes {
        if !walk::apply(&mut put, change) {
            return Err(misplaced(id));
        }
    }
    let Put::Object(Object::Dict(mut dict)) = put else {
        return Err(malformed());
    };
    // Копия, а не `remove`: ключ `/Annots` остаётся на своём месте в словаре.
    let Some(Object::Array(items)) = dict.get(b"Annots").cloned() else {
        return Err(malformed());
    };
    let kept: Vec<Object> = items
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !indices.contains(index))
        .map(|(_, item)| item)
        .collect();
    if kept.is_empty() {
        dict.remove(b"Annots");
    } else {
        dict.insert(Name::new("Annots"), Object::Array(kept));
    }
    edit.batch().put(id, Put::Object(Object::Dict(dict)))
}

/// Снимаемые аннотации страницы (Т10), номер → причина: `None` — ненарисованная с
/// прозрачным видом, кроме Widget, Popup и скрытой слоем; `Some(разметка)` — всплывающая
/// снятой разметки (как `remove_annotation`; свой текст предупреждения — ревью диффа П1а,
/// М3).
fn dropped(annots: &[Annotation], detection: &Detection) -> BTreeMap<usize, Option<usize>> {
    let mut out = BTreeMap::new();
    for found in &detection.annotations {
        if found.drawn || found.other_transparent.is_empty() || found.layer_hidden {
            continue;
        }
        if matches!(found.subtype.as_bytes(), b"Widget" | b"Popup") {
            continue;
        }
        out.insert(found.at.index, None);
    }
    let mut popups: BTreeMap<ObjId, usize> = BTreeMap::new();
    for index in out.keys() {
        if let Some(popup) = annots
            .get(*index)
            .and_then(|annotation| annotation.dict().get(b"Popup"))
            .and_then(Object::as_ref_id)
        {
            popups.entry(popup).or_insert(*index);
        }
    }
    for (index, annotation) in annots.iter().enumerate() {
        if let Some(parent) = annotation.id.and_then(|id| popups.get(&id)) {
            out.entry(index).or_insert(Some(*parent));
        }
    }
    out
}

/// Почему аннотация снимается.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    /// П1а: ненарисованная с прозрачным видом (Т10).
    Transparent,
    /// П1а: всплывающая снятой разметки (номер разметки).
    PopupOf(usize),
    /// `Render`: нарисованная, впечатана в растр (Р1, Р2).
    Rendered,
    /// `Render`: всплывающая снятой при `Render` разметки (номер разметки; §12.5.6.14).
    RenderedPopup(usize),
}

/// Annotations of a page to remove. Without `render`: the П1а removals ([`dropped`]).
/// With `render` (a flattened page, `Annotations::Render`): also the painted ones not
/// removed by П1а, widgets and popups included (П4, D7: their links leave by `unlink`);
/// and the popups of markups removed, found by `/Popup` (§12.5.6.14: "It shall not appear
/// alone").
fn removal(annots: &[Annotation], detection: &Detection, render: bool) -> BTreeMap<usize, Cause> {
    let mut out: BTreeMap<usize, Cause> = dropped(annots, detection)
        .into_iter()
        .map(|(index, parent)| (index, parent.map_or(Cause::Transparent, Cause::PopupOf)))
        .collect();
    if !render {
        return out;
    }
    for found in &detection.annotations {
        let index = found.at.index;
        if !found.drawn || out.contains_key(&index) {
            continue;
        }
        out.insert(index, Cause::Rendered);
    }
    let mut parents: BTreeMap<ObjId, usize> = BTreeMap::new();
    for (index, cause) in &out {
        if *cause == Cause::Rendered
            && let Some(popup) = annots.get(*index).and_then(popup_of)
        {
            parents.entry(popup).or_insert(*index);
        }
    }
    for (index, annotation) in annots.iter().enumerate() {
        let Some(&parent) = annotation.id.and_then(|id| parents.get(&id)) else {
            continue;
        };
        if parent != index && matches!(out.get(&index), None | Some(Cause::Rendered)) {
            out.insert(index, Cause::RenderedPopup(parent));
        }
    }
    out
}

/// Ссылка `/Popup` аннотации.
fn popup_of(annotation: &Annotation) -> Option<ObjId> {
    annotation.dict().get(b"Popup").and_then(Object::as_ref_id)
}

/// Предупреждения оставленной аннотации.
fn annotation_warnings(annotation: &Annotation, found: &crate::AnnotDetection) -> Vec<Warning> {
    let mut out = Vec::new();
    let page = Some(found.at.page);
    let index = found.at.index;
    let subtype = String::from_utf8_lossy(annotation.subtype.as_bytes()).into_owned();
    if !found.other_transparent.is_empty() {
        let streams = found
            .other_transparent
            .iter()
            .map(|id| format!("{} {}", id.num, id.r#gen))
            .collect::<Vec<_>>()
            .join(", ");
        let (code, text) = if found.layer_hidden {
            (
                LAYERS,
                format!(
                    "annotation {index} /{subtype} is hidden by a layer, appearance is transparent: streams {streams} neutralised; the appearance changes when the layer is switched on"
                ),
            )
        } else if found.drawn {
            (
                ANNOTATION_VIEW,
                format!(
                    "annotation {index} /{subtype}: appearance streams on screen neutralised ({streams})"
                ),
            )
        } else {
            (
                ANNOTATION_VIEW,
                format!(
                    "annotation {index} /{subtype} is not drawn when printing and stays: appearance streams neutralised ({streams})"
                ),
            )
        };
        out.push(Warning {
            code,
            text,
            page,
            object: annotation.id,
        });
    }
    if annotation.appearance.is_none() && keys_set(annotation.dict()) {
        out.push(Warning {
            code: ANNOTATION_VIEW,
            text: format!(
                "annotation {index} /{subtype} without appearance: /CA, /ca, /BM of the dictionary neutralised"
            ),
            page,
            object: annotation.id,
        });
    }
    out
}

/// В словаре аннотации `/CA`, `/ca` не 1 или `/BM` не Normal и не Compatible (правило
/// обхода, `walk`).
fn keys_set(dict: &Dict) -> bool {
    let one = |value: &Object| match value {
        Object::Int(1) => true,
        Object::Real(real) => real.value() == 1.0,
        _ => false,
    };
    [&b"CA"[..], b"ca"]
        .iter()
        .any(|key| dict.get(key).is_some_and(|value| !one(value)))
        || dict
            .get(b"BM")
            .is_some_and(|bm| !matches!(bm.as_name(), Some(b"Normal" | b"Compatible")))
}

fn page_of(doc: &Document, number: u32) -> Result<Page<'_>, Error> {
    match doc.page(number as usize + 1) {
        Some(page) => Ok(page?),
        None => Err(Error::new(
            INPUT,
            format!("page {number} (from 0) does not exist"),
        )),
    }
}

/// Страница — владелец места: номер объекта, у прямого словаря в `/Kids` — номер
/// страницы.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageKey {
    Object(ObjId),
    Number(u32),
}

/// Чей прямой словарь лежит в месте (ревью диффа П1а, М2): ресурсы страницы (свои — её,
/// унаследованные — общие) или аннотация (страница, номер в `/Annots`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Claim {
    Resources(Option<PageKey>),
    Annotation(PageKey, usize),
}

impl PageKey {
    fn label(self) -> String {
        match self {
            PageKey::Object(id) => format!("page {} {}", id.num, id.r#gen),
            PageKey::Number(number) => format!("page {number} (from 0)"),
        }
    }
}

impl Claim {
    fn label(self) -> String {
        match self {
            Claim::Resources(None) => "inherited resources".to_string(),
            Claim::Resources(Some(page)) => format!("resources: {}", page.label()),
            Claim::Annotation(page, index) => format!("annotation {index}: {}", page.label()),
        }
    }
}

/// Места прямых словарей, найденные по равенству: держатель и путь → владелец.
type Claims = BTreeMap<(ObjId, Vec<Step>), Claim>;

/// Поиск мест прямых словарей страницы: остаток предела на документ, владельцы мест,
/// номер страницы (с 0) — для адреса отказа.
struct Places<'a> {
    left: &'a mut usize,
    claims: &'a mut Claims,
    page: u32,
}

/// Место прямого словаря `target` в держателе: сначала пути-кандидаты, затем поиск. Место
/// ищется по равенству словарей: если одно место достаётся двум владельцам (два прямых
/// словаря с одинаковым значением, вход недопустим), правка одного из них потерялась бы —
/// `flatten.not_ready` (М2).
fn place(
    doc: &Document,
    holder: ObjId,
    target: &Dict,
    candidates: &[Vec<Step>],
    places: &mut Places<'_>,
    claim: Claim,
) -> Result<Vec<Step>, Error> {
    let mut found = None;
    if let Some(parsed) = doc.get(holder)? {
        for path in candidates {
            if let Some(Target::Object(Object::Dict(dict))) = navigate(&parsed, path)
                && dict == target
            {
                found = Some(path.clone());
                break;
            }
        }
    }
    let path = match found {
        Some(path) => path,
        None => locate(doc, holder, target, places.left)?,
    };
    match places.claims.get(&(holder, path.clone())) {
        Some(owner) if *owner != claim => {
            let text = match (*owner, claim) {
                // Р9 П2: один массив `/Annots` у двух страниц — прямой словарь тот же.
                (Claim::Annotation(first, at), Claim::Annotation(second, index))
                    if first != second && at == index =>
                {
                    format!(
                        "one /Annots array on two pages (object {} {}): the direct dictionary of annotation {index} ({} and {}) is edited for both",
                        holder.num,
                        holder.r#gen,
                        first.label(),
                        second.label()
                    )
                }
                _ => format!(
                    "place of a direct dictionary in object {} {} is that of two dictionaries with the same value ({} and {}): which of them is edited cannot be determined",
                    holder.num,
                    holder.r#gen,
                    owner.label(),
                    claim.label()
                ),
            };
            let mut error = Error::new(NOT_READY, text.clone());
            error.object = Some(holder);
            error.pages.push((places.page, text));
            Err(error)
        }
        Some(_) => Ok(path),
        None => {
            places.claims.insert((holder, path.clone()), claim);
            Ok(path)
        }
    }
}

/// Ресурсы страницы — корень обхода.
fn resources_root(
    doc: &Document,
    page: &Page<'_>,
    key: PageKey,
    walker: &mut Walker<'_>,
    places: &mut Places<'_>,
) -> Result<(), Error> {
    let resources = page.resources();
    if let Some(id) = resources.id() {
        return walker.root(Role::Resources, id, Vec::new());
    }
    let Some(holder) = resources.holder() else {
        return Ok(());
    };
    let owner = page.dict().get(b"Resources").map(|_| key);
    let path = place(
        doc,
        holder,
        resources.dict(),
        &[vec![Step::Key(b"Resources".to_vec())]],
        places,
        Claim::Resources(owner),
    )?;
    walker.root(Role::Resources, holder, path)
}

/// Оставленная аннотация — корень обхода: косвенная — объект, прямая — место в держателе
/// (массив `/Annots` или словарь страницы).
fn annotation_root(
    doc: &Document,
    annotation: &Annotation,
    (key, index): (PageKey, usize),
    walker: &mut Walker<'_>,
    places: &mut Places<'_>,
) -> Result<(), Error> {
    if let Some(id) = annotation.id {
        return walker.root(Role::Annotation, id, Vec::new());
    }
    let holder = annotation.value.holder();
    let candidates = [
        vec![Step::Index(index)],
        vec![Step::Key(b"Annots".to_vec()), Step::Index(index)],
    ];
    let path = place(
        doc,
        holder,
        annotation.dict(),
        &candidates,
        places,
        Claim::Annotation(key, index),
    )?;
    walker.root(Role::Annotation, holder, path)
}

/// `/AcroForm /DR` каталога — корень обхода (ресурсы полей).
fn acroform_root(doc: &Document, walker: &mut Walker<'_>) -> Result<(), Error> {
    let Some(catalog) = doc.store().root() else {
        return Ok(());
    };
    let (holder, mut path, form) = match doc.catalog().get(b"AcroForm") {
        Some(Object::Ref(id)) => match doc.get(*id)? {
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Dict(dict)) => (*id, Vec::new(), dict.clone()),
                _ => return Ok(()),
            },
            None => return Ok(()),
        },
        Some(Object::Dict(dict)) => (catalog, vec![Step::Key(b"AcroForm".to_vec())], dict.clone()),
        _ => return Ok(()),
    };
    match form.get(b"DR") {
        Some(Object::Ref(id)) => walker.root(Role::Resources, *id, Vec::new()),
        Some(Object::Dict(_)) => {
            path.push(Step::Key(b"DR".to_vec()));
            walker.root(Role::Resources, holder, path)
        }
        _ => Ok(()),
    }
}

fn labels(reasons: &[Reason]) -> String {
    reasons.iter().map(label).collect::<Vec<_>>().join(", ")
}

/// Вид причины и объект: `alpha 5 0`.
fn label(reason: &Reason) -> String {
    let object = match reason {
        Reason::Alpha { stream } | Reason::Blend { stream } | Reason::SoftMask { stream } => {
            *stream
        }
        Reason::Group { form } => Some(*form),
        Reason::ImageMask { image } => Some(*image),
        Reason::PatternState { pattern } => *pattern,
    };
    match object {
        Some(id) => format!("{} {} {}", reason.kind(), id.num, id.r#gen),
        None => reason.kind().to_string(),
    }
}
