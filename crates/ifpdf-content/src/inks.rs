//! Краски страницы — пластины `tiffsep` (бриф S1-12, п. 7; К1, Е1).
//!
//! Плашка регистрируется, когда устанавливается пространство с ней. Перед первой
//! регистрацией (или первой установкой `All`) прогон один раз просматривает ресурсы
//! страницы и находит ёмкость N — число разных имён плашек по счёту gs; регистрация
//! сверх N — сброс (класс Г). Какие имена регистрируются и считаются — правила gs
//! (бриф S1-15, Р10 пп. 1–3; `research/23` §1.1, §1.3, §1.4), а не `color::spot()`.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_model::{Category, Error, ErrorKind, Name, ObjId, Object, Value};

use crate::census::Feature;
use crate::color::{ColorSpace, Src};
use crate::memo::{ENTRY, Owner, Place};
use crate::read::{number, resolve};
use crate::run::Run;
use crate::space::{Node, declared, parse};

/// gs ставит не больше 60 плашек (`-dMaxSpots`, S1-13, З1).
const MAX_SPOTS: usize = 60;

/// С какого числа плашек пространство запоминается как зарегистрированное: меньшие
/// регистрируются заново за O(число плашек), без памяти на каждый вызов.
const REMEMBER: usize = 8;

/// `/Alternate` links of not processed ICCBased spaces the registration follows (S1-50
/// C7): as the painting, ≤ 8 deep.
const ICC_LINKS: usize = 8;

/// The next link of an ICCBased `/Alternate` chain (S1-50 C7; ISO 32000-2 Table 65): the
/// alternate that paints when the profile is not processed — not Pattern, with `/N`
/// components — by its registering space.
fn icc_next(space: &ColorSpace) -> Option<&ColorSpace> {
    match space {
        ColorSpace::IccBased {
            n,
            alternate: Some(alternate),
            ..
        } if !matches!(**alternate, ColorSpace::Pattern { .. })
            && alternate.components() == usize::from(*n) =>
        {
            Some(alternate.registering())
        }
        _ => None,
    }
}

/// `owner` after `links` links of [`icc_next`].
fn icc_follow(mut owner: &ColorSpace, links: usize) -> &ColorSpace {
    for _ in 0..links {
        match icc_next(owner) {
            Some(next) => owner = next,
            None => break,
        }
    }
    owner
}

/// The first registration of a spot colourant (brief S1-15, R10 item 11): the space, the component
/// and the intent at the moment of setting. The CMYK equivalent of the spot colourant is taken by
/// it; the intent is that of the setting, not of the painting (measurement
/// `docs/tasks/S1-15/method/m_equiv.py`: `/Perceptual ri` before `cs` changes `%%SeparationColor`,
/// after `cs` it does not).
#[derive(Clone, Debug)]
pub struct First {
    /// The Separation or DeviceN whose setting registered the spot colourant; for a `/Colorants`
    /// entry, its Separation.
    pub space: Arc<ColorSpace>,
    /// The component of the space `space`.
    pub component: usize,
    /// The intent (`ri`, `/RI`) at the moment of registration.
    pub intent: Name,
    /// `/UseBlackPtComp` at registration (S1-50 landing 8: the BPC mode of the equivalent,
    /// as the intent).
    pub black_point: crate::BlackPoint,
}

/// Equality by content: two runs of one page give equal ones.
impl PartialEq for First {
    fn eq(&self, other: &First) -> bool {
        self.component == other.component
            && self.intent == other.intent
            && self.black_point == other.black_point
            && self.space.same(&other.space)
    }
}

impl Eq for First {}

/// Регистрация плашек прогона.
#[derive(Default)]
pub(crate) struct Registrar {
    pub(crate) spots: Vec<Name>,
    /// Первая регистрация каждой плашки `spots`, по тому же порядку; `None` — запись
    /// `/Colorants`, которая не разобралась как Separation.
    pub(crate) first: Vec<Option<First>>,
    set: BTreeSet<Name>,
    pub(crate) dropped: Vec<Name>,
    dropped_set: BTreeSet<Name>,
    pub(crate) all: bool,
    pub(crate) capacity: Option<usize>,
    /// Пространства больше `REMEMBER` плашек, все плашки которых уже прошли
    /// регистрацию: повтор ничего не меняет (ревью диффа S1-12, п. 4). Ключ — адрес
    /// `Arc`, значение держит `Arc`, так что адрес за прогон не переиспользуется.
    registered: BTreeMap<usize, Arc<ColorSpace>>,
    /// Answers of the ICCBased check ([`Run::icc_owner`]) for spaces from the memo by place:
    /// how many `/Alternate` links the registration follows. Key — the `Arc` address, the
    /// value holds the `Arc`.
    icc: BTreeMap<usize, (Arc<ColorSpace>, usize)>,
}

impl Run<'_, '_> {
    /// Установка пространства `space`: регистрация его плашек. Внутри группы мягкой
    /// маски и в глифе `d1` — ничего.
    pub(crate) fn register(&mut self, space: &Arc<ColorSpace>, at: usize) -> Result<(), Error> {
        self.register_as(space, at, true)
    }

    /// Регистрация; `shared` — пространство из памяти по месту, его `Arc` один на
    /// прогон и его можно запомнить. Пространство встроенного изображения — новое на
    /// каждый `BI`: память по нему держала бы все (перепроверка ревью диффа, Н2).
    pub(crate) fn register_as(
        &mut self,
        space: &Arc<ColorSpace>,
        at: usize,
        shared: bool,
    ) -> Result<(), Error> {
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        if frame.mode.mask || frame.mode.d1 {
            return Ok(());
        }
        let owner = self.icc_owner(space, shared)?;
        let all = owner.is_all();
        if all {
            self.inks.all = true;
        }
        self.readings(space, at);
        let plates = owner.plates();
        if plates.is_empty() && !(all && self.inks.capacity.is_none()) {
            return Ok(());
        }
        let address = Arc::as_ptr(space) as usize;
        let remember = shared && plates.len() > REMEMBER;
        if remember && self.inks.registered.contains_key(&address) {
            return Ok(());
        }
        // Ёмкость — при первой регистрации или первой установке `All` (Р10 п. 2).
        let capacity = match self.inks.capacity {
            Some(capacity) => capacity,
            None => {
                let capacity = self.capacity()?;
                self.inks.capacity = Some(capacity);
                capacity
            }
        };
        // Копия базы Indexed или Pattern — одна на регистрацию, общая у её плашек
        // (промежуточное ревью диффа S1-15, п. 6).
        let mut base = None;
        for index in 0..plates.len() {
            let Some((name, component)) = plates.get(index) else {
                continue;
            };
            if self.inks.set.contains(name) {
                continue;
            }
            if self.inks.spots.len() < capacity {
                self.memo.retain(3 * ENTRY, None)?;
                let first = self.first(space, owner, name, component, &mut base)?;
                self.inks.set.insert(name.clone());
                self.inks.spots.push(name.clone());
                self.inks.first.push(first);
                if self.inks.spots.len() == MAX_SPOTS + 1 {
                    self.note(
                        "pdf.gs_limit",
                        format!(
                            "no gs reference: more than {MAX_SPOTS} spot colourants on the page, in gs -dMaxSpots is at most 60; the colourants by the standard"
                        ),
                        at,
                    );
                }
            } else if !self.inks.dropped_set.contains(name) {
                self.memo.retain(2 * ENTRY, None)?;
                self.inks.dropped_set.insert(name.clone());
                self.inks.dropped.push(name.clone());
                self.memo.feature(Feature::InkDrop);
                self.repair(
                    "spot colourant beyond the page capacity: gs loses it and warns that it skipped part of the separation",
                    at,
                );
            }
        }
        if remember {
            self.memo.retain(ENTRY, None)?;
            self.inks.registered.insert(address, space.clone());
        }
        Ok(())
    }

    /// The space that registers the plates of `space` (S1-50 C7, coordinator ruling
    /// 2026-12-06 on D:209): [`ColorSpace::registering`]; for an ICCBased whose profile the
    /// check [`Run::icc`] says is not processed, its `/Alternate` (ISO 32000-2 §8.6.5.5,
    /// Table 65: the alternate paints), link by link ([`Run::icc_links`]). Asked once per
    /// space from the memo by place (`shared`).
    fn icc_owner<'s>(
        &mut self,
        space: &'s Arc<ColorSpace>,
        shared: bool,
    ) -> Result<&'s ColorSpace, Error> {
        let owner = space.registering();
        let address = Arc::as_ptr(space) as usize;
        if shared && let Some((_, links)) = self.inks.icc.get(&address) {
            return Ok(icc_follow(owner, *links));
        }
        let Some(links) = self.icc_links(owner) else {
            return Ok(owner);
        };
        if shared {
            self.memo.retain(ENTRY, None)?;
            self.inks.icc.insert(address, (space.clone(), links));
        }
        Ok(icc_follow(owner, links))
    }

    /// How many `/Alternate` links of not processed ICCBased spaces the registration of
    /// `owner` follows (S1-50 C7): the check [`Run::icc`] per link, ≤ [`ICC_LINKS`]. `None` —
    /// no question: no check, or the chain does not end in a space with plates.
    fn icc_links(&mut self, owner: &ColorSpace) -> Option<usize> {
        self.icc.as_ref()?;
        let end = icc_follow(owner, ICC_LINKS);
        if std::ptr::eq(end, owner) || (end.plates().is_empty() && !end.is_all()) {
            return None;
        }
        let mut links = 0;
        let mut at = owner;
        while links < ICC_LINKS
            && let Some(next) = icc_next(at)
            && self.icc.as_mut().is_some_and(|icc| icc(at))
        {
            at = next;
            links += 1;
        }
        Some(links)
    }

    /// Первая регистрация плашки: пространство, компонента, намерение (Р10 п. 11). У
    /// записи `/Colorants` — её Separation из атрибутов DeviceN (pdfi ставит каждую
    /// запись как Separation до самого DeviceN); не разобралась — `None`. `base` —
    /// the copy of the Indexed or Pattern base (or of the `/Alternate` of a not processed
    /// ICCBased, S1-50 C7) of this registration, made once. `owner` — the space that
    /// registers ([`Run::icc_owner`]).
    fn first(
        &mut self,
        space: &Arc<ColorSpace>,
        owner: &ColorSpace,
        name: &Name,
        component: Option<usize>,
        base: &mut Option<Arc<ColorSpace>>,
    ) -> Result<Option<First>, Error> {
        let intent = self
            .frame()
            .map(|frame| frame.state.intent.clone())
            .unwrap_or_else(|| Name::new(&b"RelativeColorimetric"[..]));
        let black_point = self
            .frame()
            .map(|frame| frame.state.black_point)
            .unwrap_or_default();
        let Some(component) = component else {
            let ColorSpace::DeviceN {
                attributes: Some(Src::Value(attributes)),
                ..
            } = owner
            else {
                return Ok(None);
            };
            let colorants = match attributes.key(b"Colorants") {
                Some(child) => resolve(&mut self.memo, child)?,
                None => None,
            };
            let entry = match colorants.and_then(|colorants| colorants.key(name.as_bytes())) {
                Some(child) => resolve(&mut self.memo, child)?,
                None => None,
            };
            let Some(entry) = entry else {
                return Ok(None);
            };
            return Ok(match parse(&mut self.memo, Node::File(entry), 0) {
                Ok(Ok(separation @ ColorSpace::Separation { .. })) => {
                    self.memo.retain(separation.weight(), None)?;
                    Some(First {
                        space: Arc::new(separation),
                        component: 0,
                        intent,
                        black_point,
                    })
                }
                Ok(_) => None,
                Err(error) if error.kind == ErrorKind::Limit => return Err(error),
                Err(_) => None,
            });
        };
        let shared = if std::ptr::eq(owner, &**space) {
            space.clone()
        } else if let Some(copy) = base {
            copy.clone()
        } else {
            self.memo.retain(owner.weight(), None)?;
            let copy = Arc::new(owner.clone());
            *base = Some(copy.clone());
            copy
        };
        Ok(Some(First {
            space: shared,
            component,
            intent,
            black_point,
        }))
    }

    /// Where gs reads the space otherwise than the standard (1≠): `All` in a DeviceN is a gs
    /// complaint (Г, Р10 item 3 and the table measurement of S1-15 Р10). An empty name and
    /// `N`, `No`, `Non` of a Separation or DeviceN are inks (S1-50 Ц5а), the `/Process
    /// /Components` names of an NChannel with a CMYK `/Process` are process components
    /// (S1-50 C5b): the render's count of kind C5 carries that difference, there is no note.
    fn readings(&mut self, space: &ColorSpace, at: usize) {
        match space {
            ColorSpace::DeviceN { derived, .. } => {
                if !space.nchannel() && derived.repeated {
                    self.content(
                        "DeviceN with a repeated colourant name (class 2): one plate",
                        at,
                    );
                }
                if derived.all_name {
                    self.repair(
                        "DeviceN with the name All: gs warns about the colourant name All in DeviceN; among several names All is a spot colourant, a lone one acts as Separation All",
                        at,
                    );
                }
            }
            ColorSpace::Indexed { base, .. } => self.readings(base, at),
            ColorSpace::Pattern { base: Some(base) } => self.readings(base, at),
            _ => {}
        }
    }

    /// Ёмкость N (Е1, «Вывод»): просмотр ресурсов страницы без исполнения и распаковки.
    /// Входят `/ColorSpace`, рекурсивно ресурсы форм, изображений, шейдингов,
    /// паттернов, шрифтов Type 3 и `/AP /N` всех аннотаций, если это поток и аннотации
    /// рисуются (`Options::annotations`); не входят
    /// группы мягких масок и словари состояний `/AP`. Каждое место значения
    /// просматривается один раз (ревью диффа S1-12, п. 3): общее пространство под N
    /// именами разбирается один раз.
    fn capacity(&mut self) -> Result<usize, Error> {
        let mut names = BTreeSet::new();
        let mut seen: BTreeSet<ObjId> = BTreeSet::new();
        let mut places: BTreeSet<Place> = BTreeSet::new();
        let mut contexts = vec![self.page_context];
        let mut done_contexts = BTreeSet::new();
        // `/AP /N` всех аннотаций страницы, если это поток, — только когда аннотации
        // рисуются (`-dShowAnnots`, `research/29` §1.11, замер А50).
        let list = if self.it.options.annotations {
            self.memo.annotations(self.page)?
        } else {
            Default::default()
        };
        for annotation in list.iter() {
            let ap = match annotation.value.key(b"AP") {
                Some(child) => resolve(&mut self.memo, child)?,
                None => None,
            };
            let normal = match ap.as_ref().and_then(|ap| ap.key(b"N")) {
                Some(child) => resolve(&mut self.memo, child)?,
                None => None,
            };
            if let Some(normal) = normal
                && normal.stream().is_some()
                && let Some(id) = normal.id()
                && seen.insert(id)
                && let Some(context) = self.scan_resources(Owner::Object(id), &normal)?
            {
                contexts.push(context);
            }
        }
        while let Some(context) = contexts.pop() {
            if !done_contexts.insert(context) {
                continue;
            }
            for (_, value, place) in self.scan_entries(context, Category::ColorSpace)? {
                if places.insert(place) {
                    self.declare(value, &mut seen, &mut names)?;
                }
            }
            for (_, value, _) in self.scan_entries(context, Category::XObject)? {
                let Some(id) = value.id() else { continue };
                if !seen.insert(id) {
                    continue;
                }
                if self.name_is(&value, b"Subtype", b"Image")? {
                    if let Some(space) = self.scan_key(&value, b"ColorSpace")? {
                        self.declare(space, &mut seen, &mut names)?;
                    }
                } else if let Some(next) = self.scan_resources(Owner::Object(id), &value)? {
                    contexts.push(next);
                }
            }
            for (_, value, place) in self.scan_entries(context, Category::Shading)? {
                if !places.insert(place) {
                    continue;
                }
                if let Some(space) = self.scan_key(&value, b"ColorSpace")? {
                    self.declare(space, &mut seen, &mut names)?;
                }
            }
            for (_, value, place) in self.scan_entries(context, Category::Pattern)? {
                if !places.insert(place) {
                    continue;
                }
                let kind = self
                    .scan_key(&value, b"PatternType")?
                    .and_then(|found| found.object().and_then(number));
                if kind == Some(2.0) {
                    if let Some(shading) = self.scan_key(&value, b"Shading")?
                        && let Some(space) = self.scan_key(&shading, b"ColorSpace")?
                    {
                        self.declare(space, &mut seen, &mut names)?;
                    }
                } else if let Some(id) = value.id()
                    && let Some(next) = self.scan_resources(Owner::Object(id), &value)?
                {
                    contexts.push(next);
                }
            }
            for (_, value, place) in self.scan_entries(context, Category::Font)? {
                if !places.insert(place.clone()) || !self.name_is(&value, b"Subtype", b"Type3")? {
                    continue;
                }
                let owner = match value.id() {
                    Some(id) => Owner::Object(id),
                    None => Owner::Font(place),
                };
                if let Some(next) = self.scan_resources(owner, &value)? {
                    contexts.push(next);
                }
            }
        }
        Ok(names.len())
    }

    /// Свой `/Resources` объекта для просмотра; ошибки чтения, кроме пределов, —
    /// пропуск.
    fn scan_resources(&mut self, owner: Owner, holder: &Value) -> Result<Option<usize>, Error> {
        match self.memo.resources_of(owner, holder) {
            Ok(found) => Ok(found),
            Err(error) if error.kind == ErrorKind::Limit => Err(error),
            Err(_) => Ok(None),
        }
    }

    fn scan_entries(
        &mut self,
        context: usize,
        category: Category,
    ) -> Result<Vec<(Name, Value, Place)>, Error> {
        match self.memo.entries(context, category) {
            Ok(found) => Ok(found),
            Err(error) if error.kind == ErrorKind::Limit => Err(error),
            Err(_) => Ok(Vec::new()),
        }
    }

    fn scan_key(&mut self, value: &Value, key: &[u8]) -> Result<Option<Value>, Error> {
        match value.key(key) {
            Some(child) => match resolve(&mut self.memo, child) {
                Ok(found) => Ok(found),
                Err(error) if error.kind == ErrorKind::Limit => Err(error),
                Err(_) => Ok(None),
            },
            None => Ok(None),
        }
    }

    /// Значение ключа — имя `name`; сравнение без копии байтов (ревью диффа S1-12,
    /// п. 9).
    fn name_is(&mut self, value: &Value, key: &[u8], name: &[u8]) -> Result<bool, Error> {
        Ok(self
            .scan_key(value, key)?
            .is_some_and(|found| found.object().and_then(Object::as_name) == Some(name)))
    }

    /// Имена плашек объявленного пространства; пространство по ссылке — один раз.
    fn declare(
        &mut self,
        value: Value,
        seen: &mut BTreeSet<ObjId>,
        names: &mut BTreeSet<Name>,
    ) -> Result<(), Error> {
        if let Some(id) = value.id()
            && !seen.insert(id)
        {
            return Ok(());
        }
        match parse(&mut self.memo, Node::File(value), 0) {
            Ok(Ok(space)) => {
                // The alternate of a not processed ICCBased registers (S1-50 C7).
                let owner = space.registering();
                match self.icc_links(owner) {
                    Some(links) => declared(icc_follow(owner, links), names),
                    None => declared(&space, names),
                }
            }
            Ok(Err(_)) => {}
            Err(error) if error.kind == ErrorKind::Limit => return Err(error),
            Err(_) => {}
        }
        Ok(())
    }
}
