//! Поиск ресурсов по имени — единственный путь к памяти ресурсов: [`Memo::lookup`]
//! берёт [`Probe`], а его строит только этот модуль. Каждый исход поиска — событие
//! [`crate::Sink::lookup`] (бриф S1-44, решения координатора о поиске ресурсов; четвёртое
//! ревью правок посадки 1a, С2: `/DefaultRGB`, `/DefaultGray`, `/DefaultCMYK`, шрифт `/DA`
//! виджета — тоже здесь, [`Run::resolve_in`]).
//!
//! [`Memo::lookup`]: crate::memo::Memo::lookup

use std::collections::BTreeSet;

use ifpdf_model::{Category, Error, ErrorKind, Name, Value};

use super::{Found, bound, cuts};
use crate::events::Lookup;
use crate::memo::Place;
use crate::run::{Run, quoted};

/// Право обратиться к памяти ресурсов ([`crate::memo::Memo::lookup`]): строится только
/// здесь, и поиск мимо события не собрать.
pub(crate) struct Probe(());

impl Run<'_, '_> {
    /// Ресурс, его место и контекст, где он найден — как gs (замер S1-22,
    /// `docs/tasks/S1-22/method/measure.py`). Для верхнего кадра T:
    /// 1. ресурсы T;
    /// 2. у привязанного T (ячейка, глиф Type 3, группа маски, вид) — ресурсы страницы:
    ///    gs молчит, класс 2;
    /// 3. кадры ниже T, от ближнего к странице; за привязанным кадром сразу — ресурсы
    ///    страницы. Поиск ушёл ниже кадра ячейки, глифа или маски — класс Г (у gs —
    ///    раздел errors); иначе — Гп, `pdf.gs_accepted` (решение 2026-11-28; у gs —
    ///    warnings).
    ///
    /// Каждый шаг 2–3 считается в операторы, и с повтором контекста: иначе глубина ×
    /// имена (ревью диффа S1-12, п. 11). Повтор контекста пропускается без пробы. Итог
    /// шагов 2–3 не запоминается: промахи не растят память (п. 7).
    ///
    /// Поиск, ушедший дальше шага 1, а у привязанного T — дальше шага 2, ставит T признак
    /// «брал у вызывающих» при любом итоге, за O(1): итог T зависит от вызывающих, а
    /// `Run::leave` передаёт признак вниз до кадра над страницей (бриф S1-22, правка 4).
    ///
    /// Каждый исход поиска — событие [`crate::Sink::lookup`] (бриф S1-44, решения
    /// координатора о поиске ресурсов): категория, имя, найденное и словарь ресурсов
    /// контекста находки, номер кадра находки.
    pub(crate) fn resolve(
        &mut self,
        category: Category,
        name: &Name,
    ) -> Result<Option<(Value, Place, usize)>, Error> {
        self.form_resources_probe(category, name)?;
        let (found, frame) = self.search(category, name)?;
        let resources = found
            .as_ref()
            .and_then(|(_, _, context)| self.memo.contexts.get(*context))
            .map(|context| &context.resources);
        let value = found.as_ref().map(|(value, _, _)| value);
        self.sink.lookup(&Lookup {
            category,
            name: name.as_bytes(),
            found: value.zip(resources),
            frame,
        });
        Ok(found)
    }

    /// Счёт Ц6 (посадка Ц6 S1-50): если в стеке есть кадр, чей контекст gs — не его
    /// контекст (форма без своих `/Resources`, вызванная не со страницы), итог цепочки gs
    /// (поиск [`Run::search`] по контекстам gs кадров — как с правилом gs) сравнивается с
    /// итогом по стандарту (тот же поиск по контекстам кадров). Событие — места находок
    /// разные или промахнулся только один поиск; ошибка чтения цепочки gs, кроме `Limit`, —
    /// тоже событие: стандарт этот словарь не читает (ревью диффа Ц6, п. 2), а ошибка
    /// цепочки по стандарту — та же, что у поиска. Без события [`crate::Sink::lookup`] и
    /// заметок; шаги по вызывающим — в счёт операторов, как у поиска; ушедшая к
    /// вызывающим проба ставит кадру признак «брал у вызывающих». С правилом gs — нет.
    fn form_resources_probe(&mut self, category: Category, name: &Name) -> Result<(), Error> {
        if self.it.form_resources_gs || self.gs_split == 0 {
            return Ok(());
        }
        let by_gs = match self.probe_chain(true, category, name) {
            Err(error) if error.kind != ErrorKind::Limit => None,
            by_gs => Some(by_gs?),
        };
        let by_standard = self.probe_chain(false, category, name)?;
        if by_gs != Some(by_standard) {
            self.form_resources_differs += 1;
        }
        Ok(())
    }

    /// Цепочка пробы Ц6 — шаги [`Run::search`] по контекстам gs кадров (`gs`) или по их
    /// контекстам: место находки.
    fn probe_chain(
        &mut self,
        gs: bool,
        category: Category,
        name: &Name,
    ) -> Result<Option<Place>, Error> {
        let Some(frame) = self.frame() else {
            return Ok(None);
        };
        let first = if gs { frame.gs_context } else { frame.context };
        let level = frame.level;
        if let Some((_, place)) = self.memo.lookup(Probe(()), first, category, name)? {
            return Ok(Some(place));
        }
        let mut seen = BTreeSet::from([first]);
        if bound(level)
            && let Some((_, place, _)) = self.page_step(&mut seen, category, name)?
        {
            return Ok(Some(place));
        }
        if self.frames.len() > 1
            && let Some(frame) = self.frame_mut()
        {
            frame.borrowed = true;
        }
        Ok(self
            .callers(gs, &mut seen, category, name)?
            .map(|((_, place, _), _, _)| place))
    }

    /// Поиск [`Run::resolve`]: найденное и номер кадра находки (шаг страницы и «не
    /// найдено» — 0).
    fn search(&mut self, category: Category, name: &Name) -> Result<(Option<Found>, usize), Error> {
        let top = self.frames.len().saturating_sub(1);
        let Some(frame) = self.frame() else {
            return Ok((None, 0));
        };
        let context = frame.context;
        let inherited = frame.inherited;
        let level = frame.level;
        let at = frame.current;
        if let Some((found, place)) = self.memo.lookup(Probe(()), context, category, name)? {
            match inherited {
                Some(true) => self.content(
                    "stream without /Resources takes the page resources (§7.8.3, class A)",
                    at,
                ),
                Some(false) => self.accepted(
                    "nested stream without /Resources takes the resources of the calling stream, as gs does (it warns that the stream inherited a resource; Gp, decision 2026-11-28); the standard says the page",
                    at,
                ),
                None => {}
            }
            return Ok((Some((found, place, context)), top));
        }
        let missing = || {
            format!(
                "resource /{} /{} is not in the stream resources",
                String::from_utf8_lossy(crate::memo::category_key(category)),
                quoted(name.as_bytes())
            )
        };
        let mut seen = BTreeSet::from([context]);
        if bound(level)
            && let Some(found) = self.page_step(&mut seen, category, name)?
        {
            self.content(
                format!(
                    "{}: taken from the page resources, as gs does; gs is silent (class 2)",
                    missing()
                ),
                at,
            );
            return Ok((Some(found), 0));
        }
        if self.frames.len() > 1
            && let Some(frame) = self.frame_mut()
        {
            frame.borrowed = true;
        }
        let Some((found, cut, index)) = self.callers(false, &mut seen, category, name)? else {
            return Ok((None, 0));
        };
        if cut {
            self.repair(
                format!(
                    "{}: taken from the calling stream, as gs does (it warns that the stream inherited a resource): the search went below the frame of a cell, glyph or mask",
                    missing()
                ),
                at,
            );
        } else {
            self.accepted(
                format!(
                    "{}: taken from the calling stream, as gs does (it warns that the stream inherited a resource; Gp, decision 2026-11-28)",
                    missing()
                ),
                at,
            );
        }
        Ok((Some(found), index))
    }

    /// Шаг 3 поиска: кадры ниже верхнего, от ближнего к странице; за привязанным кадром —
    /// шаг страницы, его место — этот кадр. Итог — найденное и признак «среди кадров от
    /// верхнего включительно до места находки, не включая его, есть кадр ячейки, глифа
    /// или группы маски», и номер кадра находки (шаг страницы — 0). `gs` — по контекстам
    /// gs кадров (цепочка gs пробы Ц6), иначе — по их контекстам.
    fn callers(
        &mut self,
        gs: bool,
        seen: &mut BTreeSet<usize>,
        category: Category,
        name: &Name,
    ) -> Result<Option<(Found, bool, usize)>, Error> {
        let top = self.frames.len().saturating_sub(1);
        let mut cut = self.frame().is_some_and(|frame| cuts(frame.level));
        for index in (0..top).rev() {
            self.walk()?;
            let Some((context, level)) = self.frames.get(index).map(|frame| {
                let context = if gs { frame.gs_context } else { frame.context };
                (context, frame.level)
            }) else {
                continue;
            };
            if seen.insert(context)
                && let Some((found, place)) =
                    self.memo.lookup(Probe(()), context, category, name)?
            {
                return Ok(Some(((found, place, context), cut, index)));
            }
            if bound(level)
                && let Some(found) = self.page_step(seen, category, name)?
            {
                return Ok(Some((found, cut, 0)));
            }
            cut |= cuts(level);
        }
        Ok(None)
    }

    /// Шаг страницы поиска: оператор в счёт, повтор контекста — без пробы.
    fn page_step(
        &mut self,
        seen: &mut BTreeSet<usize>,
        category: Category,
        name: &Name,
    ) -> Result<Option<Found>, Error> {
        self.walk()?;
        let page = self.page_context;
        if !seen.insert(page) {
            return Ok(None);
        }
        Ok(self
            .memo
            .lookup(Probe(()), page, category, name)?
            .map(|(found, place)| (found, place, page)))
    }

    /// Поиск в одном словаре ресурсов — контекста `context` кадра `frame` (`/DefaultRGB`,
    /// `/DefaultGray`, `/DefaultCMYK` потока; шрифт `/DA` виджета у страницы): событие
    /// при каждом вызове, на каждом исходе, с кадром `frame` и при промахе — итог от
    /// вызывающих не зависит (четвёртое ревью правок посадки 1a, С2).
    pub(crate) fn resolve_in(
        &mut self,
        context: usize,
        frame: usize,
        category: Category,
        name: &[u8],
    ) -> Result<Option<(Value, Place)>, Error> {
        let found = self
            .memo
            .lookup(Probe(()), context, category, &Name::new(name))?;
        self.report(
            category,
            name,
            found.as_ref().map(|(value, _)| (value, context)),
            frame,
        );
        Ok(found)
    }

    /// Событие поиска без нового обращения к памяти — итог [`Run::resolve_in`], взятый из
    /// кеша разбора вызывающего: разбор кешируется, событие — нет (С2).
    pub(crate) fn report(
        &mut self,
        category: Category,
        name: &[u8],
        found: Option<(&Value, usize)>,
        frame: usize,
    ) {
        let resources = found
            .and_then(|(_, context)| self.memo.contexts.get(context))
            .map(|context| &context.resources);
        self.sink.lookup(&Lookup {
            category,
            name,
            found: found.map(|(value, _)| value).zip(resources),
            frame,
        });
    }
}
