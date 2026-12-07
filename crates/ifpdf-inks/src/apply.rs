//! The edit by the plan (brief S1-43, R8, R12): one `Document::edit_pages` transaction: the
//! resource entries and the conversion objects go through `PageEdit::batch().edit` (copy on write,
//! the stream data byte for byte), `/LastModified` through `PageEdit::touch_contents`. An error or
//! a panic inside rolls back and the document stays as it was. [`update`] edits a value by a path
//! of the walk over the name places (`walk`).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::edit::Rewrite;
use ifpdf_model::{
    Bytes, Dict, Document, EditOptions, Name, ObjId, Object, PageEdit, Put, StreamData,
};

use crate::convert::{ImageEdit, ImageSpace, ShadingEdit, process_function};

use crate::plan::Plan;
use crate::walk::Step;
use crate::{Applied, Error, Touched, Warning};

/// Applies the edits of the plan in one transaction.
pub fn apply(doc: &mut Document, plan: &Plan, options: &EditOptions) -> Result<Applied, Error> {
    run(doc, plan, options, true)
}

/// As [`apply`], but without `/LastModified`: the pages and forms of the rewritten conversion
/// streams are in [`Applied::touched`]; the caller sets the date in one call (brief S1-44, R1,
/// R13).
pub fn apply_untouched(
    doc: &mut Document,
    plan: &Plan,
    options: &EditOptions,
) -> Result<Applied, Error> {
    run(doc, plan, options, false)
}

fn run(
    doc: &mut Document,
    plan: &Plan,
    options: &EditOptions,
    touch: bool,
) -> Result<Applied, Error> {
    let mut warnings = plan.warnings.clone();
    if plan.is_empty() {
        return Ok(Applied {
            warnings,
            objects: Vec::new(),
            touched: Touched::default(),
        });
    }
    let options = EditOptions {
        modified: plan.modified.clone().or_else(|| options.modified.clone()),
    };
    let mut objects = Vec::new();
    // Страницы и формы переписанных потоков перевода без `/LastModified` (`touch` = false).
    let mut rewritten = (Vec::new(), Vec::new());
    // Правки потоков перевода — до транзакции (чтения), запись — внутри (Р12).
    let prepared = match &plan.convert {
        Some(_) => {
            let mut rewrite = Rewrite::new();
            for (scope, span, bytes) in plan.stream_edits() {
                rewrite.replace(scope, span, bytes.to_vec());
            }
            Some(rewrite.prepare(doc)?)
        }
        None => None,
    };
    let edited = doc.edit_pages(|edit| {
        // Без `/LastModified` (`touch` = false): страницы и формы переписанных потоков
        // перевода уходят в `Applied::touched`, дату ставит вызывающий одним
        // `touch_contents` (бриф S1-44, Р1, решение п. 13).
        let Some(prepared) = prepared else {
            return Ok(Vec::new());
        };
        objects.extend(write(edit, plan)?);
        let written = match touch {
            true => prepared.commit(edit, &options, &[], &[])?,
            false => prepared.commit_untouched(edit)?,
        };
        objects.extend(written.streams.iter().map(|(_, new)| *new));
        rewritten = (written.pages, written.forms);
        Ok(written.warnings)
    })?;
    for edited in edited {
        warnings.push(Warning {
            object: None,
            code: edited.code,
            text: edited.text,
        });
    }
    objects.sort_unstable();
    objects.dedup();
    let touched = match touch {
        true => Touched::default(),
        false => Touched {
            pages: union(&[], rewritten.0),
            forms: union(&[], rewritten.1),
        },
    };
    Ok(Applied {
        warnings,
        objects,
        touched,
    })
}

/// The conversion entries other than streams (S1-52 P1g): the DeviceN functions, the `/ColorSpace`
/// entries by paths, the images and masks, the shadings: in the caller's transaction, by its
/// current state (a holder already edited in it is edited further). The result is the new and
/// edited objects in the order of writing. The stream edits ([`Plan::stream_edits`]) are put in by
/// the caller.
pub fn write(edit: &mut PageEdit<'_>, plan: &Plan) -> Result<Vec<ObjId>, ifpdf_model::Error> {
    let mut objects = Vec::new();
    let Some(convert) = plan.convert.as_ref() else {
        return Ok(objects);
    };
    let list = convert.entries.as_slice();
    let images_list = convert.images.as_slice();
    let shadings = convert.shadings.as_slice();
    let functions = functions(edit.batch(), list, images_list, shadings, &mut objects)?;
    let mut shared = Shared::default();
    let mut entries: BTreeMap<ObjId, Vec<(&[Step], Object)>> = BTreeMap::new();
    for (holder, path, new) in list {
        if let Some(new) = new.resolve(&functions) {
            let new = shared.get(edit.batch(), new, &mut objects)?;
            entries.entry(*holder).or_default().push((path, new));
        }
    }
    for (&id, list) in &entries {
        edit.batch().edit(id, |put| {
            for (path, new) in list {
                update(Target::of(put), path, &mut |object| {
                    *object = new.clone();
                    Ok(())
                })?;
            }
            Ok(())
        })?;
        objects.push(id);
    }
    images(
        edit.batch(),
        images_list,
        shadings,
        &functions,
        &mut shared,
        &mut objects,
    )?;
    Ok(objects)
}

/// Объединение `list` и `more` по возрастанию, без повторов.
fn union<T: Ord + Copy>(list: &[T], more: Vec<T>) -> Vec<T> {
    let all: BTreeSet<T> = list.iter().copied().chain(more).collect();
    all.into_iter().collect()
}

/// Функции DeviceN из процессных (записи ресурсов п. 10, изображения Р13, шейдинги Р14) —
/// новые объекты, по одному на маску, по порядку масок.
fn functions(
    batch: &mut ifpdf_model::Batch<'_>,
    entries: &[Entry],
    list: &[ImageEdit],
    shadings: &[ShadingEdit],
    objects: &mut Vec<ObjId>,
) -> Result<BTreeMap<u8, ObjId>, ifpdf_model::Error> {
    let masks: BTreeSet<u8> = entries
        .iter()
        .filter_map(|entry| entry.2.mask())
        .chain(
            list.iter()
                .filter_map(|image| image.space.as_ref().and_then(|(s, _)| s.mask())),
        )
        .chain(shadings.iter().filter_map(|shading| shading.space.mask()))
        .collect();
    let mut functions = BTreeMap::new();
    for mask in masks {
        let (dict, program) = process_function(mask);
        let id = batch.add(Put::Stream {
            dict,
            data: StreamData::Plain(Bytes::from(program)),
        })?;
        functions.insert(mask, id);
        objects.push(id);
    }
    Ok(functions)
}

/// Переведённые пространства — один новый объект на значение (бриф, Р16; повторное ревью
/// диффа посадки 2, В-Ж2): один исходный ключ и вариант перевода дают одно значение,
/// держатели и изображения ссылаются на объект; исходный объект не правится. Имя
/// устройства (`/DeviceCMYK`) остаётся именем. Новые объекты — в порядке записи.
#[derive(Default)]
struct Shared {
    written: BTreeMap<Vec<u8>, ObjId>,
}

impl Shared {
    fn get(
        &mut self,
        batch: &mut ifpdf_model::Batch<'_>,
        value: Object,
        objects: &mut Vec<ObjId>,
    ) -> Result<Object, ifpdf_model::Error> {
        if !matches!(value, Object::Array(_)) {
            return Ok(value);
        }
        let mut key = Vec::new();
        ifpdf_cos::write::object(&mut key, &value)?;
        if let Some(id) = self.written.get(&key) {
            return Ok(Object::Ref(*id));
        }
        let id = batch.add(Put::Object(value))?;
        objects.push(id);
        self.written.insert(key, id);
        Ok(Object::Ref(id))
    }
}

/// Изображения и шейдинги перевода (Р13, Р14): словари (и данные) изображений и масок.
fn images(
    batch: &mut ifpdf_model::Batch<'_>,
    list: &[ImageEdit],
    shadings: &[ShadingEdit],
    functions: &BTreeMap<u8, ObjId>,
    shared: &mut Shared,
    objects: &mut Vec<ObjId>,
) -> Result<(), ifpdf_model::Error> {
    for image in list {
        let mut value = None;
        if let Some((space, table)) = &image.space {
            // Функции нет — изображение не правится (как прежде).
            let Some(base) = space.resolve(functions) else {
                batch.edit(image.id, |_| Ok(()))?;
                objects.push(image.id);
                continue;
            };
            let space = match table {
                Some((hival, table)) => Object::Array(vec![
                    Object::Name(Name::new("Indexed")),
                    base,
                    Object::Int(*hival),
                    Object::Str(table.clone()),
                ]),
                None => base,
            };
            value = Some(shared.get(batch, space, objects)?);
        }
        batch.edit(image.id, |put| {
            let Put::Stream { dict, data } = put else {
                return Ok(());
            };
            if let Some(value) = &value {
                dict.insert(Name::new("ColorSpace"), value.clone());
            }
            for (key, value) in &image.keys {
                match value {
                    Some(value) => {
                        dict.insert(key.clone(), value.clone());
                    }
                    None => {
                        dict.remove(key.as_bytes());
                    }
                }
            }
            if let Some(bytes) = &image.data {
                *data = StreamData::Plain(Bytes::from(bytes.clone()));
            }
            Ok(())
        })?;
        objects.push(image.id);
    }
    // Шейдинги (Р14): новые функции — потоки, затем `/ColorSpace`, `/Function`,
    // `/Background` словаря по пути.
    // Новая функция с тем же номером — один объект на все шейдинги (Б-С1, принцип 3).
    let mut written: BTreeMap<usize, Option<Object>> = BTreeMap::new();
    for shading in shadings {
        let slot = shading.function.slot();
        let function = match slot.and_then(|slot| written.get(&slot)) {
            Some(function) => function.clone(),
            None => {
                let mut added = Vec::new();
                let function = shading.function.write(&mut |dict, data| {
                    let id = batch.add(Put::Stream {
                        dict,
                        data: StreamData::Plain(Bytes::from(data)),
                    })?;
                    added.push(id);
                    Ok(id)
                })?;
                objects.extend(added);
                if let Some(slot) = slot {
                    written.insert(slot, function.clone());
                }
                function
            }
        };
        let Some(space) = shading.space.resolve(functions) else {
            continue;
        };
        let space = shared.get(batch, space, objects)?;
        batch.edit(shading.holder, |put| {
            update(Target::of(put), &shading.path, &mut |object| {
                if let Object::Dict(dict) = object {
                    dict.insert(Name::new("ColorSpace"), space.clone());
                    if let Some(function) = &function {
                        dict.insert(Name::new("Function"), function.clone());
                    }
                    if let Some(background) = &shading.background {
                        dict.insert(Name::new("Background"), background.clone());
                    }
                }
                Ok(())
            })
        })?;
        objects.push(shading.holder);
    }
    Ok(())
}

/// Запись ресурса перевода: держатель, путь, новое значение.
type Entry = (ObjId, Vec<Step>, ImageSpace);

/// The root of an edit: an object value or a stream dictionary.
pub enum Target<'a> {
    Object(&'a mut Object),
    Dict(&'a mut Dict),
}

impl<'a> Target<'a> {
    /// The root of the edit of the value `put`.
    pub fn of(put: &'a mut Put) -> Target<'a> {
        match put {
            Put::Object(object) => Target::Object(object),
            Put::Stream { dict, .. } => Target::Dict(dict),
        }
    }
}

/// Edits a value in place.
pub type Change<'f> = dyn FnMut(&mut Object) -> Result<(), ifpdf_model::Error> + 'f;

/// The value by a path: the edit `f` in place; if the path is not found, nothing happens.
pub fn update(
    target: Target<'_>,
    path: &[Step],
    f: &mut Change<'_>,
) -> Result<(), ifpdf_model::Error> {
    match target {
        Target::Object(object) => update_object(object, path, f),
        Target::Dict(dict) => match path.split_first() {
            None => {
                let mut object = Object::Dict(std::mem::take(dict));
                let result = f(&mut object);
                if let Object::Dict(new) = object {
                    *dict = new;
                }
                result
            }
            Some((Step::Key(key), rest)) => update_key(dict, key, rest, f),
            Some((Step::Index(_), _)) => Ok(()),
        },
    }
}

fn update_object(
    object: &mut Object,
    path: &[Step],
    f: &mut Change<'_>,
) -> Result<(), ifpdf_model::Error> {
    match path.split_first() {
        None => f(object),
        Some((Step::Index(index), rest)) => match object {
            Object::Array(items) => match items.get_mut(*index) {
                Some(item) => update_object(item, rest, f),
                None => Ok(()),
            },
            _ => Ok(()),
        },
        Some((Step::Key(key), rest)) => match object {
            Object::Dict(dict) => update_key(dict, key, rest, f),
            _ => Ok(()),
        },
    }
}

/// Значение ключа правится на месте: берётся из словаря без копии поддерева (на его
/// место — `null`) и возвращается (ревью диффа посадки 1, С3: у держателя с N местами
/// копия поддерева на каждое место — работа N²).
fn update_key(
    dict: &mut Dict,
    key: &Name,
    rest: &[Step],
    f: &mut Change<'_>,
) -> Result<(), ifpdf_model::Error> {
    if !dict.contains_key(key.as_bytes()) {
        return Ok(());
    }
    let Some(mut child) = dict.insert(key.clone(), Object::Null) else {
        return Ok(());
    };
    let result = update_object(&mut child, rest, f);
    dict.insert(key.clone(), child);
    result
}
