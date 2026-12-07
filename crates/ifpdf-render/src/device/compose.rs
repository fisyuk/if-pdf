//! Компоновщик прозрачности в устройстве (бриф S1-20, шаг 4; `research/27`): при
//! включённом компоновщике (модуль [`crate::gs_compositor`]) всё рисование страницы идёт
//! через стек буферов `ifpdf-blend` — группа страницы (§2.2, §6.6), группы форм (§6),
//! мягкие маски (§8), временные группы pdfi (§7.2, §9.3), оверпринт (§9), вывод на месте
//! (§11). Типы `ifpdf-blend` и `ifpdf-color` наружу не выходят.
//!
//! **Маска состояния и `q`/`Q`** (замер S1-20, `measurements.md`, правило 2): маска
//! строится при `gs` (событие `Scope::SoftMask`), а «берётся» первым объектом, которому
//! нужна; взятая на более глубоком уровне `q`, чем уровень `gs`, теряется на `Q`,
//! закрывающем этот уровень, до нового `gs`. Уровень — `q` всех потоков вместе и область
//! формы, ячейки, глифа или аннотации (`Do` у gs — в своём `gsave`).
//!
//! **Готовая маска** держится, пока её `Arc<SoftMask>` кто-то держит (Р12): запись —
//! слабая ссылка; записи без держателя снимаются перед каждым новым построением.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use ifpdf_blend::{
    Convert, D8, D16, Depth, Drawn, Layout, Mode, PageGroup, Rect, Rules, Stack, Work,
};
use ifpdf_color::{BufferConvert, GroupSpace, Target};
use ifpdf_content::{Clip, ColorSpace, GState, Group, Scope, SoftMask};
use ifpdf_model::Object;
use ifpdf_raster::{PixelRect, Runs};

use super::Device;
use crate::Error;

/// Виды без модели (Р13).
pub(crate) const UNMODELED: &str = "R10+";

/// Состояние компоновщика страницы.
pub(crate) struct Compose {
    /// Стек буферов; `None` — до события `Scope::Page` (тогда он и строится).
    stack: Option<Blend>,
    /// Список закраски (бриф S1-36, Р2): стек строится записью команд полосам.
    sink: Option<crate::list::Sink>,
    /// Разрядность пластин 16 бит (бриф S1-30): стек `D16`.
    sixteen: bool,
    /// Правила стека: работа — `Rules::ENGINE`, `Options::gs_mode` — `Rules::GS`.
    rules: Rules,
    /// Режим gs (`Options::gs_mode`): правила режима gs брифа S1-40 (Р1а, Р2, Р3).
    gs_mode: bool,
    /// Закрытий группы изображения с `op` под маской по набору рисуемых, не равному всем
    /// каналам слоя (бриф S1-40, Р1; `Spent::image_drawn_close`).
    pub(crate) image_drawn_close: u64,
    pub(crate) work: Work,
    spots: usize,
    width: u32,
    height: u32,
    /// Пространство буфера страницы без группы (бриф S1-71, шаг 3): пластины CMYK или
    /// устройство RGB или серого ([`ifpdf_color::Converter::output_space`]).
    output: GroupSpace,
    /// Выход устройства RGB или серого (бриф S1-71, шаг 3): каналов устройства и альфа;
    /// `None` — пластины.
    device: Option<(u8, bool)>,
    /// Буфер устройства RGB или серого на странице, где gs компоновщик не включает
    /// (бриф S1-71, Н1): правила растра gs под компоновщиком (глиф — контур с заливкой
    /// «центр», правило Т1) не действуют, растр — как без компоновщика.
    plain: bool,
    /// cv → 8 бит верхнего буфера: [`ifpdf_color::Converter::eight`] при цели верхнего
    /// буфера (ставит `Device::set_target`; бриф S1-71, шаг 1 п. 4).
    eight: fn(u16) -> u8,
    /// Конец фазы А списка закраски пройден ([`Compose::seal`]).
    sealed: bool,
    /// Пространство каждого уровня стека: `Some` — процессные каналы буфера, `None` —
    /// серый маски. Нулевой — буфер страницы.
    spaces: Vec<Option<GroupSpace>>,
    /// Что открыла каждая вошедшая область, с её уровнем вложенности, — снимается на
    /// выходе. Запись кладёт каждый вход, и пропущенный (`Flow::Skip`): его выход
    /// интерпретатор зовёт тоже.
    opens: Vec<(usize, Open)>,
    /// Уровень вложенности областей (без страницы): входы минус выходы.
    level: usize,
    /// Уровень `q` (с областями форм).
    depth: usize,
    masks: Vec<Built>,
    /// На странице рисовался объект с `op` (замер S1-20, правило 4).
    op_seen: bool,
    /// Идёт заливка узором-шейдингом в группе шейдинга ([`Device::compose_shading_cut`]).
    pattern_group: bool,
    /// Идёт заливка узором-шейдингом под маской, при режиме, не идемпотентном для шейдинга
    /// ([`Device::compose_shading_cut`]; бриф S1-39, Р3).
    pattern_mask_cut: bool,
    /// Перевод буфера страницы в пластины (группа страницы не в выходном профиле).
    page_convert: Option<BufferConvert>,
    /// Жалобы gs компоновщика (Р13) и виды без модели — после прохода.
    pub(crate) repairs: Vec<String>,
    pub(crate) unmodeled: Vec<String>,
    /// По стандарту, gs иначе (`pdf.by_standard`, решение 2026-11-29).
    pub(crate) standard: Vec<String>,
    /// Читаем как gs там, где стандарт запрещает (`pdf.gs_reading`; бриф S1-40, Р5).
    pub(crate) reading: Vec<String>,
    /// Ошибка перевода буфера (связь lcms отказала на данных буфера).
    convert_failed: bool,
    /// Изображение, которое рисуется сейчас (шаг 5): как наносится каждый отрезок.
    object: Option<Marking>,
    /// Маски состояния, под которыми рисовалось изображение со своей `/SMask`: объект
    /// под той же маской после него — запись `pdf.by_standard` (gs иначе). Ключ — адрес
    /// держателя (`Weak` не даёт адресу перейти к другой маске); каждая маска — один раз,
    /// поиск без перебора; после записи не копится.
    after_own: HashMap<usize, Weak<SoftMask>>,
    /// `BT…ET` по уровням областей (§10): `ET` и показ относятся к записи своего уровня,
    /// вложенный поток (глиф Type 3, форма) чужую группу не трогает.
    texts: Vec<TextLevel>,
    /// Номер текущего глифа (`next_glyph`).
    glyph: u64,
    /// Цвет объекта в отсчётах стека: 8 бит — cv ≫ 8, 16 бит — cv (бриф S1-30, Р3).
    ink: Vec<u8>,
    ink16: Vec<u16>,
    drawn: Vec<bool>,
    /// Набор рисуемых и OPM 1 последнего нанесения (группа `TK` gs на `ET`, ошибка О8;
    /// `research/27` §21.2).
    last_drawn: Vec<bool>,
    last_opm1: bool,
    wide: Vec<u16>,
    out: Vec<u16>,
}

/// Альфа или форма на обеих разрядностях (бриф S1-30, Р1, Р2): 8 бит — `research/27`
/// §3.2, 16 бит — §19.4; какую взять, решает стек.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Alpha {
    d8: u8,
    d16: u16,
}

/// Альфа 1.
const FULL: Alpha = Alpha {
    d8: 255,
    d16: 65535,
};

impl Alpha {
    /// Альфа 1 на разрядности стека.
    fn full_at(self, sixteen: bool) -> bool {
        if sixteen {
            self.d16 == 65535
        } else {
            self.d8 == 255
        }
    }
}

/// Альфа объекта (§3.2, §19.4).
fn object_alpha(opacity: f32, shape: f32) -> Alpha {
    Alpha {
        d8: ifpdf_blend::object_alpha(opacity, shape),
        d16: D16::object_alpha(opacity, shape),
    }
}

/// Альфа группы (§3.2, §19.4: на 16 битах одна формула с альфой объекта).
fn group_alpha(opacity: f32, shape: f32) -> Alpha {
    Alpha {
        d8: ifpdf_blend::group_alpha(opacity, shape),
        d16: D16::group_alpha(opacity, shape, &Rules::GS),
    }
}

/// Параметры группы на обеих разрядностях ([`ifpdf_blend::Params`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Params {
    isolated: bool,
    knockout: bool,
    alpha: Alpha,
    mode: Mode,
}

/// Цвет нанесения ([`ifpdf_blend::Ink`]): постоянный на объект или по пикселю, в
/// отсчётах стека.
#[derive(Clone, Copy)]
enum Paint<'a> {
    Const8(&'a [u8]),
    Const16(&'a [u16]),
    Row8(&'a [u8]),
    Row16(&'a [u16]),
}

/// Объект на нанесение на обеих разрядностях ([`ifpdf_blend::Source`]).
#[derive(Clone, Copy)]
struct Source<'a> {
    ink: Paint<'a>,
    alpha: Alpha,
    shape: Alpha,
    mode: Mode,
    overprint: Option<Drawn<'a>>,
}

/// Готовая мягкая маска разрядности стека.
pub(crate) enum Mask {
    D8(ifpdf_blend::Mask<D8>),
    D16(ifpdf_blend::Mask<D16>),
    /// Маска в списке закраски (бриф S1-36, Р2): номер в таблице масок полосы.
    List(ListMask),
}

/// Маска списка закраски: освобождение — команда полосам перед следующей.
pub(crate) struct ListMask {
    id: usize,
    released: Arc<Mutex<Vec<usize>>>,
}

impl Mask {
    pub(crate) fn release(self, work: &mut Work) {
        match self {
            Mask::D8(m) => m.release(work),
            Mask::D16(m) => m.release(work),
            Mask::List(m) => m
                .released
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(m.id),
        }
    }
}

/// Таблица `/TR` мягкой маски: 256 узлов (8 бит) или 257 (16 бит, §19.9).
#[derive(Clone)]
pub(crate) enum Transfer {
    D8(Box<[u8; 256]>),
    D16(Box<[u16; 257]>),
}

/// Пластины буфера страницы.
pub(crate) enum Planes {
    U8(Vec<Vec<u8>>),
    U16(Vec<Vec<u16>>),
}

/// Стек буферов разрядности страницы (бриф S1-30, Р1): `Device::compose` — один тип,
/// разрядность — здесь; ветвление — раз на вызов стека (объект, строку), не на пиксель.
enum Blend {
    D8(Stack<D8>),
    D16(Stack<D16>),
    /// Фаза А списка закраски (бриф S1-36, Р2): запись команд и тень структуры стека.
    List(Recorder),
}

/// Разрядность маски или таблицы не как у стека.
const DEPTH_MISMATCH: ifpdf_blend::Error =
    ifpdf_blend::Error::Order("mask bit depth is not as in the stack");

/// Байт на пиксель буфера страницы компоновщика (бриф S1-75 П3, Р3): `channels` каналов
/// (процессные и плашки) и альфа, отсчёт — `u16` при `sixteen` (стек `D16`), иначе `u8`.
/// Одна формула для выделения ([`Blend::new`] сверяет с ней память стека) и плана
/// проходов (`plan_rows`); уровни групп — сверх неё.
pub(crate) fn pixel_bytes(channels: usize, sixteen: bool) -> u64 {
    let sample = if sixteen {
        std::mem::size_of::<u16>()
    } else {
        std::mem::size_of::<u8>()
    };
    (channels as u64)
        .saturating_add(1)
        .saturating_mul(sample as u64)
}

/// Channels of the compositor page buffer without alpha (S1-75 P3, diff review 1): process
/// channels of the page group (`group`) when there is one, else of the output (`output`),
/// plus `spots` ([`spot_channels`]). One formula for the allocation ([`Blend::new`]) and
/// the pass plan (`plan_rows`).
pub(crate) fn page_channels(group: Option<usize>, output: usize, spots: usize) -> usize {
    group.unwrap_or(output).saturating_add(spots)
}

/// Spot channels of the compositor buffer: the output spots and, at 16 bits with free
/// places (`psdcmyk16`), one unnamed free-place channel. One formula for the compositor
/// of the device and the pass plan (`plan_rows`).
pub(crate) fn spot_channels(spots: usize, free: usize, sixteen: bool) -> usize {
    spots.saturating_add(usize::from(sixteen && free > 0))
}

impl Blend {
    fn new(
        sixteen: bool,
        page: Rect,
        layout: Layout,
        page_group: Option<PageGroup>,
        rules: Rules,
        work: &mut Work,
    ) -> Result<Blend, ifpdf_blend::Error> {
        // Буфер страницы — по [`pixel_bytes`]: процессные каналы — группы страницы, если
        // она есть (как у стека).
        let channels = page_channels(
            page_group.map(|g| usize::from(g.process)),
            usize::from(layout.process),
            layout.spots,
        );
        let before = work.memory;
        let blend = Blend::with_depth(sixteen, page, layout, page_group, rules, work)?;
        debug_assert_eq!(
            work.memory.saturating_sub(before),
            pixel_bytes(channels, sixteen).saturating_mul(page.area()),
            "compositor page buffer does not follow pixel_bytes"
        );
        Ok(blend)
    }

    fn with_depth(
        sixteen: bool,
        page: Rect,
        layout: Layout,
        page_group: Option<PageGroup>,
        rules: Rules,
        work: &mut Work,
    ) -> Result<Blend, ifpdf_blend::Error> {
        Ok(if sixteen {
            Blend::D16(Stack::<D16>::with_depth(
                page, layout, page_group, rules, work,
            )?)
        } else {
            Blend::D8(Stack::<D8>::with_depth(
                page, layout, page_group, rules, work,
            )?)
        })
    }

    /// Охват нанесений верхней группы на всей странице (бриф S1-36, Р4).
    fn set_cover(&mut self, cover: Rect) {
        match self {
            Blend::D8(s) => s.set_cover(cover),
            Blend::D16(s) => s.set_cover(cover),
            Blend::List(_) => {}
        }
    }

    /// Решение страницы о первом событии базового буфера (бриф S1-36, Р4).
    fn set_base_by_mark(&mut self, by_mark: bool) {
        match self {
            Blend::D8(s) => s.set_base_by_mark(by_mark),
            Blend::D16(s) => s.set_base_by_mark(by_mark),
            Blend::List(_) => {}
        }
    }

    fn depth(&self) -> usize {
        match self {
            Blend::D8(s) => s.depth(),
            Blend::D16(s) => s.depth(),
            Blend::List(r) => r.levels.len().saturating_sub(1),
        }
    }

    fn top_layout(&self) -> Layout {
        match self {
            Blend::D8(s) => s.top_layout(),
            Blend::D16(s) => s.top_layout(),
            Blend::List(r) => r.levels.last().map_or(
                Layout {
                    process: 4,
                    spots: 0,
                },
                |l| l.layout,
            ),
        }
    }

    fn top_frame(&self) -> Rect {
        match self {
            Blend::D8(s) => s.top_frame(),
            Blend::D16(s) => s.top_frame(),
            Blend::List(r) => r.levels.last().map(|l| l.frame).unwrap_or_default(),
        }
    }

    fn top_knockout(&self) -> bool {
        match self {
            Blend::D8(s) => s.top_knockout(),
            Blend::D16(s) => s.top_knockout(),
            Blend::List(r) => r.levels.last().is_some_and(|l| l.knockout),
        }
    }

    /// Состояние «после маски» верхнего уровня (`research/27` §21.6): в состоянии графики
    /// объекта `/SMask` — словарь.
    fn mask_state(&mut self, on: bool) {
        match self {
            Blend::D8(s) => s.mask_state(on),
            Blend::D16(s) => s.mask_state(on),
            Blend::List(r) => r.record(BlendCmd::MaskState(on), 0),
        }
    }

    /// Нанести [x0, x1) строки y; `ink8` — рабочий буфер сведения цвета к 8 битам.
    fn mark(
        &mut self,
        y: u32,
        x0: u32,
        x1: u32,
        src: &Source<'_>,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => {
                let ink = match src.ink {
                    Paint::Const8(v) => ifpdf_blend::Ink::Const(v),
                    Paint::Row8(v) => ifpdf_blend::Ink::Row(v),
                    Paint::Const16(_) | Paint::Row16(_) => return Err(DEPTH_MISMATCH),
                };
                let src = ifpdf_blend::Source::<D8> {
                    ink,
                    alpha: src.alpha.d8,
                    shape: src.shape.d8,
                    mode: src.mode,
                    overprint: src.overprint,
                };
                s.mark(y, x0, x1, &src, work)
            }
            Blend::D16(s) => {
                let ink = match src.ink {
                    Paint::Const16(v) => ifpdf_blend::Ink::Const(v),
                    Paint::Row16(v) => ifpdf_blend::Ink::Row(v),
                    Paint::Const8(_) | Paint::Row8(_) => return Err(DEPTH_MISMATCH),
                };
                let src = ifpdf_blend::Source::<D16> {
                    ink,
                    alpha: src.alpha.d16,
                    shape: src.shape.d16,
                    mode: src.mode,
                    overprint: src.overprint,
                };
                s.mark(y, x0, x1, &src, work)
            }
            Blend::List(r) => {
                r.mark(y, x0, x1, src);
                Ok(())
            }
        }
    }

    fn push_group(
        &mut self,
        frame: Rect,
        p: Params,
        layout: Option<Layout>,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => s.push_group(
                frame,
                ifpdf_blend::Params {
                    isolated: p.isolated,
                    knockout: p.knockout,
                    alpha: p.alpha.d8,
                    mode: p.mode,
                },
                layout,
                work,
            ),
            Blend::D16(s) => s.push_group(
                frame,
                ifpdf_blend::Params {
                    isolated: p.isolated,
                    knockout: p.knockout,
                    alpha: p.alpha.d16,
                    mode: p.mode,
                },
                layout,
                work,
            ),
            Blend::List(r) => r.push_group(frame, p, layout),
        }
    }

    /// Закрыть группу `TK` (`co` — набор рисуемых последнего нанесения, если при первом
    /// показе был `op`; ошибка gs О8).
    fn pop_text_group(
        &mut self,
        co: Option<Drawn<'_>>,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => s.pop_text_group(co, work),
            Blend::D16(s) => s.pop_text_group(co, work),
            Blend::List(r) => r.pop(BlendCmd::PopText {
                co: co.map(|d| OwnDrawn::of(&d)),
            }),
        }
    }

    /// Открыть вложенную группу глифа Type 3 (ошибка gs О9) с альфой `alpha`.
    fn push_glyph_group(
        &mut self,
        frame: Rect,
        alpha: Alpha,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => s.push_glyph_group(frame, alpha.d8, work),
            Blend::D16(s) => s.push_glyph_group(frame, alpha.d16, work),
            Blend::List(r) => {
                let p = Params {
                    isolated: false,
                    knockout: false,
                    alpha,
                    mode: Mode::CompatibleOverprint,
                };
                r.push_group_cmd(frame, p, None, BlendCmd::PushGlyph { frame, alpha })
            }
        }
    }

    /// Закрыть вложенную группу глифа Type 3 (ошибка gs О9).
    fn pop_glyph_group(
        &mut self,
        drawn: Drawn<'_>,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => s.pop_glyph_group(drawn, work),
            Blend::D16(s) => s.pop_glyph_group(drawn, work),
            Blend::List(r) => r.pop(BlendCmd::PopGlyph {
                drawn: OwnDrawn::of(&drawn),
            }),
        }
    }

    fn push_mask(
        &mut self,
        frame: Rect,
        backdrop: Option<f32>,
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => s.push_mask(frame, backdrop, work),
            Blend::D16(s) => s.push_mask(frame, backdrop, work),
            Blend::List(r) => {
                r.push_mask(frame, backdrop);
                Ok(())
            }
        }
    }

    fn pop_mask(
        &mut self,
        alpha: bool,
        transfer: &Transfer,
        work: &mut Work,
    ) -> Result<Mask, ifpdf_blend::Error> {
        match (self, transfer) {
            (Blend::D8(s), Transfer::D8(t)) => Ok(Mask::D8(s.pop_mask(alpha, t, work)?)),
            (Blend::D16(s), Transfer::D16(t)) => Ok(Mask::D16(s.pop_mask(alpha, t, work)?)),
            (Blend::List(r), transfer) => r.pop_mask(alpha, transfer, work),
            _ => Err(DEPTH_MISMATCH),
        }
    }

    /// Тождественная таблица `/TR` разрядности стека.
    fn identity(&self) -> Transfer {
        match self {
            Blend::D8(_) => Transfer::D8(Box::new(D8::identity())),
            Blend::D16(_) => Transfer::D16(Box::new(D16::identity())),
            Blend::List(r) if r.sixteen => Transfer::D16(Box::new(D16::identity())),
            Blend::List(_) => Transfer::D8(Box::new(D8::identity())),
        }
    }

    /// Закрыть группу (`matte` — m₁₆ `/Matte`, только у своей маски изображения; маска
    /// состояния — `own` false).
    #[allow(clippy::too_many_arguments)]
    fn pop_group(
        &mut self,
        mask: Option<&Mask>,
        own: bool,
        matte: Option<&[u16]>,
        through: Option<&mut Through<'_>>,
        (matte8, eight): (&mut Vec<u8>, fn(u16) -> u8),
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        match self {
            Blend::D8(s) => {
                let mask = match mask {
                    Some(Mask::D8(m)) => Some(m),
                    Some(Mask::D16(_) | Mask::List(_)) => return Err(DEPTH_MISMATCH),
                    None => None,
                };
                let matte = matte.map(|m| {
                    matte8.clear();
                    matte8.extend(m.iter().map(|&v| eight(v)));
                    matte8.as_slice()
                });
                let convert = through.map(|t| t as &mut dyn Convert<u8>);
                if own {
                    s.pop_group_matte(mask, matte, convert, work)
                } else {
                    s.pop_group(mask, convert, work)
                }
            }
            Blend::D16(s) => {
                let mask = match mask {
                    Some(Mask::D16(m)) => Some(m),
                    Some(Mask::D8(_) | Mask::List(_)) => return Err(DEPTH_MISMATCH),
                    None => None,
                };
                let convert = through.map(|t| t as &mut dyn Convert<u16>);
                if own {
                    s.pop_group_matte(mask, matte, convert, work)
                } else {
                    s.pop_group(mask, convert, work)
                }
            }
            Blend::List(r) => {
                let cmd = BlendCmd::PopGroup {
                    mask: list_mask(mask)?,
                    own,
                    matte: matte.map(<[u16]>::to_vec),
                    convert: through.map(|t| t.link.clone()),
                    eight,
                };
                r.pop(cmd)
            }
        }
    }

    /// Закрыть группу изображения с `op` под маской (бриф S1-40, Р1;
    /// [`Stack::pop_image_group`]): маска состояния — `state`, своя — `matte` (m₁₆);
    /// `drawn` — набор рисуемых в каналах родителя, `gs_co` — действует ошибка gs О12.
    #[allow(clippy::too_many_arguments)]
    fn pop_image_group(
        &mut self,
        mask: Option<&Mask>,
        state: bool,
        matte: Option<&[u16]>,
        through: Option<&mut Through<'_>>,
        (matte8, eight): (&mut Vec<u8>, fn(u16) -> u8),
        (drawn, gs_co): (&[bool], bool),
        work: &mut Work,
    ) -> Result<(), ifpdf_blend::Error> {
        let drawn = Drawn {
            channels: drawn,
            opm1: false,
            flat: false,
        };
        match self {
            Blend::D8(s) => {
                let mask = match mask {
                    Some(Mask::D8(m)) => Some(m),
                    Some(Mask::D16(_) | Mask::List(_)) => return Err(DEPTH_MISMATCH),
                    None => None,
                };
                let matte = matte.map(|m| {
                    matte8.clear();
                    matte8.extend(m.iter().map(|&v| eight(v)));
                    matte8.as_slice()
                });
                let convert = through.map(|t| t as &mut dyn Convert<u8>);
                s.pop_image_group(mask, matte, state, convert, drawn, gs_co, work)
            }
            Blend::D16(s) => {
                let mask = match mask {
                    Some(Mask::D16(m)) => Some(m),
                    Some(Mask::D8(_) | Mask::List(_)) => return Err(DEPTH_MISMATCH),
                    None => None,
                };
                let convert = through.map(|t| t as &mut dyn Convert<u16>);
                s.pop_image_group(mask, matte, state, convert, drawn, gs_co, work)
            }
            Blend::List(r) => {
                let cmd = BlendCmd::PopImage {
                    mask: list_mask(mask)?,
                    state,
                    matte: matte.map(<[u16]>::to_vec),
                    convert: through.map(|t| t.link.clone()),
                    drawn: drawn.channels.to_vec(),
                    gs_co,
                    eight,
                };
                r.pop(cmd)
            }
        }
    }

    /// Закончить страницу: пластины или, при `device` (каналов устройства RGB или серого и
    /// альфа; бриф S1-71, шаг 3), выход устройства ([`Stack::finish_device`]).
    fn finish(
        self,
        through: Option<&mut Through<'_>>,
        device: Option<(u8, bool)>,
        work: &mut Work,
    ) -> Result<Planes, ifpdf_blend::Error> {
        match (self, device) {
            (Blend::D8(s), None) => Ok(Planes::U8(
                s.finish(through.map(|t| t as &mut dyn Convert<u8>), work)?,
            )),
            (Blend::D8(s), Some((to, alpha))) => Ok(Planes::U8(s.finish_device(
                to,
                through.map(|t| t as &mut dyn Convert<u8>),
                alpha,
                work,
            )?)),
            (Blend::D16(s), None) => Ok(Planes::U16(
                s.finish(through.map(|t| t as &mut dyn Convert<u16>), work)?,
            )),
            (Blend::D16(s), Some((to, alpha))) => Ok(Planes::U16(s.finish_device(
                to,
                through.map(|t| t as &mut dyn Convert<u16>),
                alpha,
                work,
            )?)),
            (Blend::List(mut r), device) => {
                if r.levels.len() != 1 {
                    return Err(ifpdf_blend::Error::Order("groups or masks are open"));
                }
                let convert = through.map(|t| t.link.clone());
                r.record(BlendCmd::Finish { convert, device }, 0);
                r.sink.flush();
                Ok(if r.sixteen {
                    Planes::U16(Vec::new())
                } else {
                    Planes::U8(Vec::new())
                })
            }
        }
    }
}

/// Мягкая маска списка закраски по номеру (`None` — без маски).
fn list_mask(mask: Option<&Mask>) -> Result<Option<usize>, ifpdf_blend::Error> {
    match mask {
        None => Ok(None),
        Some(Mask::List(m)) => Ok(Some(m.id)),
        Some(_) => Err(DEPTH_MISMATCH),
    }
}

/// Цвет нанесения во владении (команда списка закраски).
#[derive(PartialEq)]
enum OwnPaint {
    Const8(Vec<u8>),
    Const16(Vec<u16>),
    Row8(Vec<u8>),
    Row16(Vec<u16>),
}

/// Набор рисуемых во владении ([`Drawn`]).
#[derive(PartialEq)]
pub(crate) struct OwnDrawn {
    channels: Vec<bool>,
    opm1: bool,
    flat: bool,
}

impl OwnDrawn {
    fn of(d: &Drawn<'_>) -> OwnDrawn {
        OwnDrawn {
            channels: d.channels.to_vec(),
            opm1: d.opm1,
            flat: d.flat,
        }
    }

    fn drawn(&self) -> Drawn<'_> {
        Drawn {
            channels: &self.channels,
            opm1: self.opm1,
            flat: self.flat,
        }
    }
}

/// Объект на нанесение во владении ([`Source`]).
#[derive(PartialEq)]
pub(crate) struct OwnSource {
    ink: OwnPaint,
    alpha: Alpha,
    shape: Alpha,
    mode: Mode,
    overprint: Option<OwnDrawn>,
}

impl OwnSource {
    fn of(src: &Source<'_>) -> OwnSource {
        OwnSource {
            ink: match src.ink {
                Paint::Const8(v) => OwnPaint::Const8(v.to_vec()),
                Paint::Const16(v) => OwnPaint::Const16(v.to_vec()),
                Paint::Row8(v) => OwnPaint::Row8(v.to_vec()),
                Paint::Row16(v) => OwnPaint::Row16(v.to_vec()),
            },
            alpha: src.alpha,
            shape: src.shape,
            mode: src.mode,
            overprint: src.overprint.as_ref().map(OwnDrawn::of),
        }
    }

    /// Тот же объект, что `src` — сравнение без копии (запись списка: копия — только у
    /// нового объекта).
    fn is(&self, src: &Source<'_>) -> bool {
        let ink = match (&self.ink, src.ink) {
            (OwnPaint::Const8(a), Paint::Const8(b)) | (OwnPaint::Row8(a), Paint::Row8(b)) => {
                a[..] == *b
            }
            (OwnPaint::Const16(a), Paint::Const16(b)) | (OwnPaint::Row16(a), Paint::Row16(b)) => {
                a[..] == *b
            }
            _ => false,
        };
        let overprint = match (&self.overprint, &src.overprint) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.channels[..] == *b.channels && a.opm1 == b.opm1 && a.flat == b.flat
            }
            _ => false,
        };
        ink && overprint
            && self.alpha == src.alpha
            && self.shape == src.shape
            && self.mode == src.mode
    }

    fn source(&self) -> Source<'_> {
        Source {
            ink: match &self.ink {
                OwnPaint::Const8(v) => Paint::Const8(v),
                OwnPaint::Const16(v) => Paint::Const16(v),
                OwnPaint::Row8(v) => Paint::Row8(v),
                OwnPaint::Row16(v) => Paint::Row16(v),
            },
            alpha: self.alpha,
            shape: self.shape,
            mode: self.mode,
            overprint: self.overprint.as_ref().map(OwnDrawn::drawn),
        }
    }

    fn bytes(&self) -> usize {
        match &self.ink {
            OwnPaint::Const8(v) | OwnPaint::Row8(v) => v.len(),
            OwnPaint::Const16(v) | OwnPaint::Row16(v) => v.len() * 2,
        }
    }
}

/// Действие стека компоновщика в списке закраски (бриф S1-36, Р2): то же, что вызов
/// [`Blend`] у рендера одной полосой; полоса повторяет его на своём стеке ([`Replay`]).
pub(crate) enum BlendCmd {
    Start {
        layout: Layout,
        page_group: Option<PageGroup>,
    },
    /// Решение страницы о первом событии базового буфера (Р4).
    BaseByMark(bool),
    MaskState(bool),
    /// Отрезки множества: строки страницы, в полосе — её строки.
    Runs {
        runs: Runs,
        src: Arc<OwnSource>,
    },
    Mark {
        y: u32,
        x: (u32, u32),
        src: Arc<OwnSource>,
    },
    PushGroup {
        frame: Rect,
        p: Params,
        layout: Option<Layout>,
    },
    PushGlyph {
        frame: Rect,
        alpha: Alpha,
    },
    PopText {
        co: Option<OwnDrawn>,
    },
    PopGlyph {
        drawn: OwnDrawn,
    },
    PushMask {
        frame: Rect,
        backdrop: Option<f32>,
    },
    PopMask {
        alpha: bool,
        transfer: Transfer,
        id: usize,
    },
    PopGroup {
        mask: Option<usize>,
        own: bool,
        matte: Option<Vec<u16>>,
        convert: Option<BufferConvert>,
        /// cv → 8 бит `matte` ([`Compose::eight`]).
        eight: fn(u16) -> u8,
    },
    PopImage {
        mask: Option<usize>,
        state: bool,
        matte: Option<Vec<u16>>,
        convert: Option<BufferConvert>,
        drawn: Vec<bool>,
        gs_co: bool,
        /// cv → 8 бит `matte` ([`Compose::eight`]).
        eight: fn(u16) -> u8,
    },
    /// Маска больше не нужна.
    Release(usize),
    /// Охват нанесений верхней группы на всей странице ([`Stack::set_cover`]).
    Cover(Rect),
    Finish {
        convert: Option<BufferConvert>,
        /// Выход устройства RGB или серого ([`Blend::finish`]).
        device: Option<(u8, bool)>,
    },
}

/// Уровень тени стека: то, что фаза А читает у стека.
#[derive(Clone, Copy)]
struct Shadow {
    frame: Rect,
    layout: Layout,
    knockout: bool,
    mask: bool,
    /// Рамка задетых пикселей уровня (16 бит: охват О7 у [`Stack::set_cover`]).
    bbox: Option<Rect>,
}

/// Рамка двух рамок.
fn hull(a: Option<Rect>, b: Rect) -> Option<Rect> {
    Some(match a {
        None => b,
        Some(a) => Rect::new(
            a.x0.min(b.x0),
            a.y0.min(b.y0),
            a.x1.max(b.x1),
            a.y1.max(b.y1),
        ),
    })
}

/// Фаза А компоновщика списка закраски: команды — в список, структура стека (глубина,
/// каналы, рамки, выбивание, первое событие базового буфера) — тенью по правилам
/// [`Stack`] на всей странице.
pub(crate) struct Recorder {
    sink: crate::list::Sink,
    sixteen: bool,
    page: Rect,
    levels: Vec<Shadow>,
    base_by_mark: Option<bool>,
    masks: usize,
    released: Arc<Mutex<Vec<usize>>>,
    last: Option<Arc<OwnSource>>,
}

impl Recorder {
    fn new(
        sink: crate::list::Sink,
        sixteen: bool,
        page: Rect,
        layout: Layout,
        page_group: Option<PageGroup>,
    ) -> Result<Recorder, ifpdf_blend::Error> {
        let mut base = layout;
        if let Some(g) = page_group {
            base.process = g.process;
        }
        if !matches!(base.process, 1 | 3 | 4) {
            return Err(ifpdf_blend::Error::Order(
                "process colourant count is not 1, 3 or 4",
            ));
        }
        let mut recorder = Recorder {
            sink,
            sixteen,
            page,
            levels: vec![Shadow {
                frame: page,
                layout: base,
                knockout: page_group.is_some_and(|g| g.knockout),
                mask: false,
                bbox: None,
            }],
            base_by_mark: page_group.is_some().then_some(false),
            masks: 0,
            released: Arc::new(Mutex::new(Vec::new())),
            last: None,
        };
        recorder.record(BlendCmd::Start { layout, page_group }, 0);
        Ok(recorder)
    }

    /// Команда в список; освобождённые до неё маски — раньше неё.
    fn record(&mut self, cmd: BlendCmd, bytes: usize) {
        // Освобождать нечего, пока не было ни одной маски (без замка на каждую команду).
        if self.masks > 0 {
            let released =
                std::mem::take(&mut *self.released.lock().unwrap_or_else(|e| e.into_inner()));
            for id in released {
                self.sink
                    .push(crate::list::Cmd::Blend(BlendCmd::Release(id)), 0);
            }
        }
        self.sink.push(crate::list::Cmd::Blend(cmd), bytes);
    }

    /// Первое событие базового буфера (§6.3): решает страница (Р4).
    fn first_event(&mut self, by_mark: bool) {
        if self.levels.len() == 1 && self.base_by_mark.is_none() {
            self.base_by_mark = Some(by_mark);
            self.record(BlendCmd::BaseByMark(by_mark), 0);
        }
    }

    /// Объект во владении: та же `Arc`, что у прошлого, если он тот же.
    fn source(&mut self, src: &Source<'_>) -> Arc<OwnSource> {
        if let Some(last) = &self.last
            && last.is(src)
        {
            return Arc::clone(last);
        }
        let own = Arc::new(OwnSource::of(src));
        self.last = Some(Arc::clone(&own));
        own
    }

    fn mark(&mut self, y: u32, x0: u32, x1: u32, src: &Source<'_>) {
        if let Some(top) = self.levels.last_mut()
            && y >= top.frame.y0
            && y < top.frame.y1
            && x0.max(top.frame.x0) < x1.min(top.frame.x1)
        {
            if self.sixteen {
                let span = Rect::new(x0.max(top.frame.x0), y, x1.min(top.frame.x1), y + 1);
                top.bbox = hull(top.bbox, span);
            }
            if self.levels.len() == 1 {
                self.first_event(true);
            }
        }
        let src = self.source(src);
        let bytes = src.bytes();
        self.record(
            BlendCmd::Mark {
                y,
                x: (x0, x1),
                src,
            },
            bytes,
        );
    }

    /// Отрезки `runs` страницы `width × height` ([`Compose::mark_runs`]).
    fn mark_runs(&mut self, runs: &Runs, src: &Source<'_>, width: u32, height: u32) {
        if self.sixteen
            && self.levels.len() > 1
            && let Some(top) = self.levels.last_mut()
        {
            let f = top.frame;
            for (row, spans) in runs.rows() {
                let Ok(y) = u32::try_from(row) else {
                    continue;
                };
                if y >= height || y < f.y0 || y >= f.y1 {
                    continue;
                }
                for &[a, b] in spans {
                    let a = (a.clamp(0, width as i32) as u32).max(f.x0);
                    let b = (b.clamp(0, width as i32) as u32).min(f.x1);
                    if a < b {
                        top.bbox = hull(top.bbox, Rect::new(a, y, b, y + 1));
                    }
                }
            }
        }
        if self.levels.len() == 1 && self.base_by_mark.is_none() {
            let any = runs.rows().any(|(row, spans)| {
                u32::try_from(row).is_ok_and(|y| y < height)
                    && spans
                        .iter()
                        .any(|&[a, b]| a.clamp(0, width as i32) < b.clamp(0, width as i32))
            });
            if any {
                self.first_event(true);
            }
        }
        let src = self.source(src);
        let bytes = src.bytes() + runs.memory() as usize;
        self.record(
            BlendCmd::Runs {
                runs: runs.clone(),
                src,
            },
            bytes,
        );
    }

    fn push_group(
        &mut self,
        frame: Rect,
        p: Params,
        layout: Option<Layout>,
    ) -> Result<(), ifpdf_blend::Error> {
        self.push_group_cmd(frame, p, layout, BlendCmd::PushGroup { frame, p, layout })
    }

    /// [`Stack::push_group`] тенью; `cmd` — команда полосам.
    fn push_group_cmd(
        &mut self,
        frame: Rect,
        p: Params,
        layout: Option<Layout>,
        cmd: BlendCmd,
    ) -> Result<(), ifpdf_blend::Error> {
        let Some(parent) = self.levels.last().copied() else {
            return Err(ifpdf_blend::Error::Order("no buffer"));
        };
        self.first_event(false);
        let layout = match layout {
            Some(l) if p.isolated => {
                if !matches!(l.process, 1 | 3 | 4) || l.spots != parent.layout.spots {
                    return Err(ifpdf_blend::Error::Order("group channels"));
                }
                l
            }
            _ => parent.layout,
        };
        self.levels.push(Shadow {
            frame: frame.intersect(&parent.frame),
            layout,
            knockout: p.knockout,
            mask: false,
            bbox: None,
        });
        self.record(cmd, 0);
        Ok(())
    }

    fn push_mask(&mut self, frame: Rect, backdrop: Option<f32>) {
        self.levels.push(Shadow {
            frame: frame.intersect(&self.page),
            layout: Layout {
                process: 1,
                spots: 0,
            },
            knockout: false,
            mask: true,
            bbox: None,
        });
        self.record(BlendCmd::PushMask { frame, backdrop }, 0);
    }

    fn pop_mask(
        &mut self,
        alpha: bool,
        transfer: &Transfer,
        work: &mut Work,
    ) -> Result<Mask, ifpdf_blend::Error> {
        if !self.levels.last().is_some_and(|l| l.mask) || self.levels.len() < 2 {
            return Err(ifpdf_blend::Error::Order("no mask under construction"));
        }
        self.levels.pop();
        work.masks += 1;
        let id = self.masks;
        self.masks += 1;
        self.record(
            BlendCmd::PopMask {
                alpha,
                transfer: transfer.clone(),
                id,
            },
            0,
        );
        Ok(Mask::List(ListMask {
            id,
            released: Arc::clone(&self.released),
        }))
    }

    /// Закрытие группы любого вида: верхний уровень — группа.
    fn pop(&mut self, cmd: BlendCmd) -> Result<(), ifpdf_blend::Error> {
        if self.levels.len() < 2 || self.levels.last().is_some_and(|l| l.mask) {
            return Err(ifpdf_blend::Error::Order("no open group"));
        }
        // Охват О7 (16 бит) — от страницы; составление задевает родителя на строках
        // группы.
        if let Some(bbox) = self.levels.pop().and_then(|l| l.bbox) {
            if matches!(cmd, BlendCmd::PopGroup { .. } | BlendCmd::PopImage { .. }) {
                self.record(BlendCmd::Cover(bbox), 0);
            }
            if self.levels.len() > 1
                && let Some(parent) = self.levels.last_mut()
            {
                parent.bbox = hull(parent.bbox, bbox);
            }
        }
        self.record(cmd, 0);
        Ok(())
    }
}

/// Фаза Б компоновщика: стек полосы [y0, y1) страницы и повтор команд [`BlendCmd`] на
/// нём — те же вызовы [`Blend`], что у рендера одной полосой.
pub(crate) struct Replay {
    stack: Option<Blend>,
    pub(crate) work: Work,
    sixteen: bool,
    rules: Rules,
    rect: Rect,
    width: u32,
    height: u32,
    masks: Vec<Option<Mask>>,
    wide: Vec<u16>,
    out: Vec<u16>,
    matte8: Vec<u8>,
    /// Связь lcms буфера группы отказала (проверка — в конце, как у страницы).
    pub(crate) failed: bool,
    /// Пластины полосы и ошибка составления страницы ([`BlendCmd::Finish`]).
    pub(crate) planes: Option<Result<Planes, Error>>,
    /// Работа `pixels` составления страницы: в счёт — только когда до него доходит
    /// рендер одной полосой (`Device::finish`, после отказов прохода).
    pub(crate) finish_pixels: u64,
}

impl Replay {
    /// Стек полосы `rows` страницы `width × height`; предел памяти — как у страницы,
    /// предел `pixels` — общий атомарный ([`crate::list::Pipeline`]); правила — как у
    /// [`Compose::new`] (`gs`, `softlight16_gs`, `luminosity_gs`).
    pub(crate) fn new(
        width: u32,
        height: u32,
        rows: std::ops::Range<u32>,
        (sixteen, gs, softlight16_gs, luminosity_gs): (bool, bool, bool, bool),
        memory: u64,
    ) -> Replay {
        let mut rules = if gs { Rules::GS } else { Rules::ENGINE };
        rules.gs_softlight16 |= softlight16_gs;
        rules.luminosity_int |= luminosity_gs;
        Replay {
            stack: None,
            work: Work::new(memory, u64::MAX),
            sixteen,
            rules,
            rect: Rect::new(0, rows.start, width, rows.end),
            width,
            height,
            masks: Vec::new(),
            wide: Vec::new(),
            out: Vec::new(),
            matte8: Vec::new(),
            failed: false,
            planes: None,
            finish_pixels: 0,
        }
    }

    /// Работа `pixels` стека полосы.
    pub(crate) fn pixels(&self) -> u64 {
        self.work.pixels
    }

    /// Повтор команды на стеке полосы.
    pub(crate) fn apply(
        &mut self,
        cmd: &BlendCmd,
        _band: &mut crate::band::Band,
    ) -> Result<(), Error> {
        if let BlendCmd::Start { layout, page_group } = cmd {
            let stack = Blend::new(
                self.sixteen,
                self.rect,
                *layout,
                *page_group,
                self.rules,
                &mut self.work,
            )
            .map_err(blend_error)?;
            self.stack = Some(stack);
            return Ok(());
        }
        if let BlendCmd::Finish { convert, device } = cmd {
            let before = self.work.pixels;
            let result = match self.stack.take() {
                Some(stack) => {
                    let mut through = convert.as_ref().map(|link| Through {
                        link,
                        wide: &mut self.wide,
                        out: &mut self.out,
                        failed: &mut self.failed,
                    });
                    stack
                        .finish(through.as_mut(), *device, &mut self.work)
                        .map_err(blend_error)
                }
                None => Err(blend_error(ifpdf_blend::Error::Order("no buffer"))),
            };
            self.finish_pixels = self.work.pixels.saturating_sub(before);
            self.planes = Some(result);
            return Ok(());
        }
        if let BlendCmd::Release(id) = cmd {
            if let Some(mask) = self.masks.get_mut(*id).and_then(Option::take) {
                mask.release(&mut self.work);
            }
            return Ok(());
        }
        let Some(stack) = self.stack.as_mut() else {
            return Err(blend_error(ifpdf_blend::Error::Order("no page buffer")));
        };
        let work = &mut self.work;
        let result = match cmd {
            BlendCmd::Start { .. } | BlendCmd::Finish { .. } | BlendCmd::Release(_) => Ok(()),
            BlendCmd::BaseByMark(by_mark) => {
                stack.set_base_by_mark(*by_mark);
                Ok(())
            }
            BlendCmd::Cover(cover) => {
                stack.set_cover(*cover);
                Ok(())
            }
            BlendCmd::MaskState(on) => {
                stack.mask_state(*on);
                Ok(())
            }
            BlendCmd::Runs { runs, src } => {
                let src = src.source();
                let (width, height) = (self.width, self.height);
                let Some(b) = runs.bounds() else {
                    return Ok(());
                };
                let y0 = b.y0.max(self.rect.y0 as i32);
                let y1 = b.y1.min(self.rect.y1.min(height) as i32);
                for row in y0.max(0)..y1 {
                    for &[a, b] in runs.row(row) {
                        let a = a.clamp(0, width as i32) as u32;
                        let b = b.clamp(0, width as i32) as u32;
                        if a < b {
                            stack
                                .mark(row as u32, a, b, &src, work)
                                .map_err(blend_error)?;
                        }
                    }
                }
                Ok(())
            }
            BlendCmd::Mark { y, x, src } => {
                if *y < self.rect.y0 || *y >= self.rect.y1 {
                    return Ok(());
                }
                stack.mark(*y, x.0, x.1, &src.source(), work)
            }
            BlendCmd::PushGroup { frame, p, layout } => stack.push_group(*frame, *p, *layout, work),
            BlendCmd::PushGlyph { frame, alpha } => stack.push_glyph_group(*frame, *alpha, work),
            BlendCmd::PopText { co } => {
                stack.pop_text_group(co.as_ref().map(OwnDrawn::drawn), work)
            }
            BlendCmd::PopGlyph { drawn } => stack.pop_glyph_group(drawn.drawn(), work),
            BlendCmd::PushMask { frame, backdrop } => stack.push_mask(*frame, *backdrop, work),
            BlendCmd::PopMask {
                alpha,
                transfer,
                id,
            } => stack.pop_mask(*alpha, transfer, work).map(|mask| {
                if self.masks.len() <= *id {
                    self.masks.resize_with(*id + 1, || None);
                }
                if let Some(slot) = self.masks.get_mut(*id) {
                    *slot = Some(mask);
                }
            }),
            BlendCmd::PopGroup {
                mask,
                own,
                matte,
                convert,
                eight,
            } => {
                let mask = mask
                    .and_then(|id| self.masks.get(id))
                    .and_then(Option::as_ref);
                let mut through = convert.as_ref().map(|link| Through {
                    link,
                    wide: &mut self.wide,
                    out: &mut self.out,
                    failed: &mut self.failed,
                });
                stack.pop_group(
                    mask,
                    *own,
                    matte.as_deref(),
                    through.as_mut(),
                    (&mut self.matte8, *eight),
                    work,
                )
            }
            BlendCmd::PopImage {
                mask,
                state,
                matte,
                convert,
                drawn,
                gs_co,
                eight,
            } => {
                let mask = mask
                    .and_then(|id| self.masks.get(id))
                    .and_then(Option::as_ref);
                let mut through = convert.as_ref().map(|link| Through {
                    link,
                    wide: &mut self.wide,
                    out: &mut self.out,
                    failed: &mut self.failed,
                });
                stack.pop_image_group(
                    mask,
                    *state,
                    matte.as_deref(),
                    through.as_mut(),
                    (&mut self.matte8, *eight),
                    (drawn, *gs_co),
                    work,
                )
            }
        };
        result.map_err(blend_error)
    }
}

/// Что объекту нужно из состояния графики: альфа и `AIS`, режим, оверпринт, пространство
/// цвета, мягкая маска. Хранится у глифа Type 3 с кэшем до его конца (шаг 5б).
#[derive(Clone, Debug)]
pub(crate) struct Look {
    alpha: f64,
    is_shape: bool,
    mode: Mode,
    overprint: bool,
    /// Флаг `op` состояния (у обводки — для ошибки gs О10).
    fill_op: bool,
    space: Arc<ColorSpace>,
    soft_mask: Option<Arc<SoftMask>>,
    /// В состоянии графики объекта `/SMask` — словарь: объект без буфера маски gs кладёт в
    /// неявную группу (`research/27` §21.6, «после маски»). Внутри неявной группы объекта
    /// ([`Look::inner`]) — снято.
    masked_state: bool,
    /// У обводки — `ca` состояния: во временной группе объекта gs берёт его вместо `CA`
    /// (запись «по стандарту», [`STROKE_TEMP_CA`]).
    stroke_ca: Option<f64>,
}

impl Look {
    /// Заливка: `ca`, `op`, пространство заливки.
    pub(crate) fn of(state: &GState<'_>) -> Look {
        Look {
            alpha: state.alpha.fill,
            is_shape: state.alpha.is_shape,
            mode: mode_of(&state.blend),
            overprint: state.overprint.fill,
            fill_op: state.overprint.fill,
            space: state.fill.space.clone(),
            soft_mask: state.soft_mask.clone(),
            masked_state: state.soft_mask.is_some(),
            stroke_ca: None,
        }
    }

    /// Обводка (шаг 5в): `CA` (§7.1; ISO 32000-1 §11.6.4.4, табл. 58 — и во временной
    /// группе объекта, где gs берёт `ca`, `measurements.md` «Шаг 5в»), флаг `OP`,
    /// пространство обводки.
    pub(crate) fn stroke(state: &GState<'_>) -> Look {
        Look {
            alpha: state.alpha.stroke,
            overprint: state.overprint.stroke,
            space: state.stroke.space.clone(),
            stroke_ca: Some(state.alpha.fill),
            ..Look::of(state)
        }
    }

    /// Объект внутри неявной группы (`B` по ISO 32000-1 §11.7.4.4, `B` под маской §7.2):
    /// альфа `alpha` и режим `mode`, маска — у группы. Своя альфа обводки сохраняет
    /// сверку с `ca`, альфа группы — нет.
    fn inner(&self, alpha: f64, mode: Mode) -> Look {
        Look {
            alpha,
            mode,
            soft_mask: None,
            masked_state: false,
            stroke_ca: self.stroke_ca.filter(|_| alpha == self.alpha),
            ..self.clone()
        }
    }

    /// The graphics state a pattern part of `B` paints with inside the implicit group (brief
    /// S1-85, R2): `state` with the part's inner alpha (`ca` of the fill, `CA` of the stroke)
    /// and blend mode, without the soft mask (the mask belongs to the group).
    pub(crate) fn part_state<'d>(&self, state: &GState<'d>, stroke: bool) -> GState<'d> {
        let mut inner = state.clone();
        if stroke {
            inner.alpha.stroke = self.alpha;
        } else {
            inner.alpha.fill = self.alpha;
        }
        if self.mode == Mode::Normal && mode_of(&state.blend) != Mode::Normal {
            inner.blend = Arc::new(Object::Name(ifpdf_model::Name::new(b"Normal")));
        }
        inner.soft_mask = None;
        inner
    }
}

/// Часть пути под компоновщиком (`B`, `b`; шаг 5в): отрезки, цвет перевода S1-15 и его
/// OPM 1, вид из состояния.
pub(crate) struct Part {
    pub(crate) runs: Runs,
    pub(crate) ink: ifpdf_color::Ink,
    pub(crate) opm1: bool,
    pub(crate) look: Look,
    /// Пикселей, закрашенных растром дважды ([`ifpdf_raster::Work::double`]).
    pub(crate) double: u64,
}

/// Записи «по стандарту»: альфа обводки во временной группе объекта (ISO 32000-1
/// §11.6.4.4, табл. 58; замер Г1–Г3, К9–К15).
const STROKE_TEMP_CA: &str = "stroke: by the standard (ISO 32000-1 §11.6.4.4, Table 58), gs differs: in the temporary group of the object (soft mask; overprint at a mode other than Normal) the stroke alpha is CA; gs takes ca";
/// Пиксель, который построчный вариант gs закрашивает дважды (узкий вырез уже пикселя: два
/// отрезка строки задевают его; замер шага 5в, стенд s112) — gs составляет его дважды;
/// объект по стандарту — одна альфа и один режим на пиксель (ISO 32000-1 §11.3.3, §11.6.2).
pub(crate) const DOUBLE_PAINT: &str = "fill or stroke: by the standard (ISO 32000-1 §11.3.3, §11.6.2), gs differs: a pixel touched by two segments of a line of the scanline painting (a narrow notch) is composed twice by gs";
/// Режимы `Tr` 1, 2, 5, 6: глифы показа перекрылись там, где объект показа и объекты
/// глифов дают разный итог (замер шага 5г, `method/m_tstroke.py`).
const TEXT_GLYPHS: &str = "text in modes 1, 2, 5, 6: by the standard (ISO 32000-1 §9.3.6, §9.3.8, §11.7.4.4) a glyph is its own object, fill and stroke by glyph; gs differs: the path of the whole show is stroked (and filled with a stroke) once: the overlap of glyphs is composed once, the stroke lies over the fills of all glyphs";
/// Режимы 2 и 6 с `op`, `OP` и `ca` = `CA` ≠ 1 (замер шага 5г, `method/m_tstroke_op.py`):
/// над закрашенным фоном gs обводку не наносит (пластины обводки — как фон), над пустым —
/// наносит; путь `B` с тем же состоянием — наносит.
const TEXT_OP_GROUP: &str = "text in modes 2, 6 with op, OP and ca = CA ≠ 1: by the standard (ISO 32000-1 §11.7.4.4) an implicit non-knockout group, fill and stroke with CompatibleOverprint; gs differs: over a painted backdrop the stroke of glyphs disappears";
const FILL_STROKE_MASK_CA: &str = "fill and stroke by one operator: by the standard (ISO 32000-1 §11.7.4.4, §11.6.4.4), gs differs: under a soft mask at ca ≠ CA a knockout group, fill with ca, stroke with CA; gs puts both into a temporary group with ca";

/// Заливка узором-шейдингом во временной группе шейдинга (`research/27` §7.4: `ca` ≠ 1 или
/// режим, не идемпотентный для шейдинга; замер шага 5г, `method/m_shade.py`, наборы `pat`,
/// `op2`): gs теряет пиксели края — охват урезан прямоугольником, — и оверпринт; `sh` с
/// той же обтравкой рисует как без группы.
pub(crate) const SHADING_PATTERN_GROUP: &str = "fill with a shading pattern: by the standard (ISO 32000-1 §8.7.4.4, §11.7.4.3) the coverage is as for a fill, overprint works; gs differs: at ca ≠ 1 or a mode that is not idempotent for a shading it trims the edge and loses overprint (sh with the same clip is as by the standard)";

/// Заливка узором-шейдингом под мягкой маской при режиме, не идемпотентном для шейдинга
/// (бриф S1-39, Р3; замеры `method/brief_mask.py`, `brief_mask2.py`): gs режет рамкой группы
/// шейдинга то, что рисует узор (`research/27` §18.5).
pub(crate) const PATTERN_MASK_CUT: &str = "fill with a shading pattern under a soft mask: by the standard (ISO 32000-1 §8.7.4.4) the coverage is as for a fill; gs differs: at a mode that is not idempotent for a shading it trims the edge by the box of the shading group (research/27 §18.5)";

/// Вид без модели: `B` с `/BM /CompatibleOverprint` (замер шага 5в, Ж37: gs обводку не
/// рисует, механизм не установлен).
const FILL_STROKE_COMPATIBLE: &str = "fill and stroke by one operator with /BM /CompatibleOverprint: gs does not draw the stroke, the model is not measured";

/// Записи «по стандарту» изображений: `/Mask` и своя `/SMask` против маски состояния.
const MASK_OVER_STATE: &str = "image: by the standard (ISO 32000-1 §11.6.4.3), gs differs: the /Mask of an image (a stream or a key) cancels the mask of the state; gs applies it";
const SMASK_OVER_STATE: &str = "image: by the standard (ISO 32000-1, Table 89, SMask), gs differs: its own /SMask cancels the mask of the state only for the image; gs masks the next objects of the same state with the mask of the image";

/// Записи «по стандарту»: текст под маской состояния (ISO 32000-1 §9.3.8, §11.6.4.3
/// NOTE). gs кладёт каждый показ под маской в свою группу (`research/27` §7.2).
const TK_MASK: &str = "text: by the standard (ISO 32000-1 §9.3.8), gs differs: at TK true and a soft mask each glyph is masked, a later one knocks out an earlier one; for overlapping shows gs masks the later show over the earlier one";
const TK_FALSE_MASK: &str = "text: by the standard (ISO 32000-1 §9.3.8, §11.6.4.3 NOTE), gs differs: at TK false and a soft mask each glyph is its own object under the mask, the overlap of glyphs of one show is masked twice; gs puts the show into one group under the mask";

const NESTED_ET: &str = "text: by the standard (ISO 32000-1 §9.3.8), gs differs: ET of a nested text (a Type 3 glyph, a form) does not release the TK group of the outer text; gs releases it and complains";

/// Сколько последних глифов (их частей: у заливки с обводкой — две) под маской помнит
/// учёт перекрытий (для записи `pdf.by_standard`; перекрытие с более ранним глифом записи
/// не даёт).
const OVERLAP_KEEP: usize = 256;

/// `BT…ET` уровня области `level` (§10).
struct TextLevel {
    level: usize,
    /// Группа `TK`: глубина стека с ней.
    group: Option<usize>,
    /// Идёт показ под маской (до события его оператора); номер показа (растёт на
    /// событии оператора показа), показ ещё не начат и `TK` показа.
    showing: bool,
    show: u32,
    fresh: bool,
    tk: bool,
    /// Группа `TK` открыта при `op` (gs составит её в `CompatibleOverprint` — ошибка О8).
    co: bool,
    /// Глифы под маской: номер показа, номер глифа, рамка и отрезки — для записи «по
    /// стандарту» там, где выход отличается от gs (перекрытие глифов разных показов при
    /// `TK` true, разных глифов одного показа при `TK` false).
    /// Последнее — байты копии отрезков (оценка до выделения).
    seen: std::collections::VecDeque<(u32, u64, PixelRect, Runs, u64)>,
    /// Байты отрезков `seen` — в `Work::memory` компоновщика (ревью диффа шага 5г, п. 1).
    bytes: u64,
}

impl TextLevel {
    /// Забыть глифы `seen`; байты — к освобождению вызывающим.
    fn forget(&mut self) -> u64 {
        self.seen.clear();
        std::mem::take(&mut self.bytes)
    }
}

/// Группа (форма с `/Group`, группа `TK` вложенного текста) или мягкая маска внутри
/// глифа Type 3 с кэшем (`d1`): gs рисует иначе (замер `Т-группа-в-глифе-d1*`,
/// `Т-маска-в-глифе-d1*`: свой ≠ gs; форма с `/Group` у gs не рисуется), модели нет.
/// Обводка текста без заливки (`Tr` 1, 5) внутри глифа Type 3 с кэшем (`d1`): gs рисует
/// иначе, чем объединение обводки глифа (замер A3 `О-глиф-текст-d1-1-*`: свой ≠ gs при
/// всех dpi; при 72 dpi у gs `1 Tr` = `2 Tr`), модели нет. Заливка с обводкой (`Tr` 2, 6) —
/// объединение глифа, как gs (`О-глиф-текст-d1-2-*`).
pub(crate) const GLYPH_TEXT_STROKE: &str = "text stroke in a Type 3 glyph with a cache (d1): gs draws it differently, the model is not measured";

const GLYPH_GROUP: &str = "group or soft mask inside a Type 3 glyph with a cache (d1): gs draws it differently, the model is not measured";

/// Мягкая маска, заданная в процедуре глифа Type 3 (`d0` и `d1`): поток маски у gs
/// рисуется не цветом, снятым при `gs`, — на `tiffsep` значение маски равно Cyan цвета
/// текста в выходном CMYK, если цвет пришёл из текста, и снятому цвету, если глиф ставит
/// его сам; на `pamcmyk32` — другая составляющая (замер ревью диффа шага 6, С1). Модели
/// нет.
const GLYPH_MASK: &str = "soft mask set in a Type 3 glyph procedure: gs draws it with a device-dependent colour, the model is not built";

/// Заливки одного глифа Type 3 без кэша перекрываются под маской при `TK` false: по
/// стандарту глиф — один объект (§9.3.8, §11.6.2), у нас заливки — по одной (как без
/// маски у gs); gs кладёт показ в группу. Модели нет.
const GLYPH_PARTS_MASK: &str = "fills of one Type 3 glyph without a cache overlap under a soft mask at TK false: by the standard the glyph is one object, the model is not built";

/// Построенная маска состояния.
struct Built {
    holder: Weak<SoftMask>,
    mask: Option<Mask>,
    /// Уровень `q` при `gs`.
    set: usize,
    /// Уровень, где маску взял первый объект.
    used: Option<usize>,
    lost: bool,
}

/// Что открыла область.
enum Open {
    Nothing {
        depth: usize,
    },
    Group {
        depth: usize,
        mask: Option<usize>,
        convert: Option<BufferConvert>,
        target: Target,
    },
    Mask {
        depth: usize,
        holder: Weak<SoftMask>,
        alpha: bool,
        transfer: Transfer,
        target: Target,
    },
}

/// Изображение в компоновщике (шаг 5; §7.2, §7.3, §8.6, §9): нанесение каждого отрезка и
/// что закрыть в конце.
struct Marking {
    alpha: Alpha,
    shape: Alpha,
    mode: Mode,
    /// Оверпринт: `Some(opm1)`.
    overprint: Option<bool>,
    close: Close,
    /// Изображение или трафарет с `op` под маской (бриф S1-40): набор рисуемых и закрытие.
    image: Option<ImageOp>,
    /// Режим gs (бриф S1-39, Р3): рамка группы шейдинга gs у заливки узором
    /// (`research/27` §18.5) — вне неё отрезки объекта не наносятся.
    cut: Option<PixelRect>,
}

/// Изображение или трафарет с `op` под маской — своей `/SMask` или маской состояния (бриф
/// S1-40, Р1–Р3, Р1а): набор рисуемых отрезков и как закрыть группу.
struct ImageOp {
    /// Объединение рисуемых каналов отрезков в каналах верхнего буфера (группы).
    seen: Vec<bool>,
    /// Каналы родителя группы.
    parent: Layout,
    /// OPM 1 в CMYK (плашки не рисуются; у трафарета — как у заливки).
    opm1: bool,
    /// Группа закрывается по Р1 — элементарным объектом с оверпринтом (`op` действует,
    /// внутренняя группа — Normal); иначе — как прежде (по всем каналам).
    close: bool,
    /// Для группы действует ошибка gs О12: своя `/SMask` в пространстве оверпринта gs.
    gs_co: bool,
    /// Р2 по стандарту: внешняя неизолированная группа с режимом и `ca` — закрыть после.
    outer: bool,
    /// Маска состояния (Р3): запись, если набор рисуемых — не все каналы.
    state_note: bool,
}

impl ImageOp {
    /// Набор рисуемых в каналах родителя (OPM 1 учтён); `None` — пуст или все каналы:
    /// нерисуемых нет, закрытие по всем каналам даёт то же.
    fn drawn(&self) -> Option<Vec<bool>> {
        let parent = self.parent;
        let process = usize::from(parent.process);
        let own = self.seen.len().saturating_sub(parent.spots);
        let any = self.seen.iter().take(own).any(|&d| d);
        let mut out: Vec<bool> = (0..process)
            .map(|p| {
                if own == process {
                    self.seen.get(p).copied().unwrap_or(false)
                } else {
                    any
                }
            })
            .collect();
        out.extend((0..parent.spots).map(|i| {
            !(self.opm1 && process == 4) && self.seen.get(own + i).copied().unwrap_or(false)
        }));
        let all = out.iter().all(|&d| d);
        (!all && out.iter().any(|&d| d)).then_some(out)
    }
}

enum Close {
    Nothing,
    /// Временная группа: с маской состояния (индекс записи) или без.
    Group(Option<usize>),
    /// Группа изображения со своей `/SMask`: маска, m₈ `/Matte` по каналам буфера
    /// группы, перевод группы в пространство родителя и цель до группы.
    Own(Own),
}

struct Own {
    mask: Mask,
    /// m₁₆ `/Matte` (8 бит — ≫ 8 при составлении).
    matte: Option<Vec<u16>>,
    convert: Option<BufferConvert>,
    target: Target,
}

/// Своя маска изображения (§8.6): готовая маска и `/Matte`.
pub(crate) struct OwnMask {
    pub(crate) mask: Mask,
    /// m₁₆ `/Matte` по каналам буфера группы: ⌊65535·v + ½⌋ (8 бит — ≫ 8).
    pub(crate) matte: Option<Vec<u16>>,
}

/// Перевод `ifpdf-blend` через связь буфера `ifpdf-color`.
struct Through<'a> {
    link: &'a BufferConvert,
    wide: &'a mut Vec<u16>,
    out: &'a mut Vec<u16>,
    failed: &'a mut bool,
}

impl Convert<u8> for Through<'_> {
    fn convert(&mut self, _from: u8, _to: u8, src: &[u8], dst: &mut [u8]) {
        if self.link.convert(src, dst, self.wide, self.out).is_err() {
            *self.failed = true;
            dst.fill(0);
        }
    }
}

impl Convert<u16> for Through<'_> {
    fn convert(&mut self, _from: u8, _to: u8, src: &[u16], dst: &mut [u16]) {
        if self.link.convert16(src, dst).is_err() {
            *self.failed = true;
            dst.fill(0);
        }
    }
}

/// Работа `work` — в счёт страницы до неё; сверх предела — `Limit` `work`.
fn charge_work(spent: &mut crate::Spent, limits: &crate::Limits, work: u64) -> Result<(), Error> {
    spent.work = spent.work.saturating_add(work);
    if spent.work > limits.work {
        return Err(Error::Limit {
            what: "work",
            need: spent.work,
            limit: limits.work,
        });
    }
    Ok(())
}

/// Строк в рамке.
fn rows_of(rect: &PixelRect) -> u64 {
    (i64::from(rect.y1) - i64::from(rect.y0)).max(0) as u64
}

fn blend_error(error: ifpdf_blend::Error) -> Error {
    match error {
        ifpdf_blend::Error::Limit { what, need, limit } => Error::Limit { what, need, limit },
        ifpdf_blend::Error::Order(what) => Error::Pdf(ifpdf_model::Error::new(
            ifpdf_model::ErrorKind::Unsupported,
            format!("compositor: {what}"),
        )),
    }
}

/// Режим `/BM` состояния (Р3 п. 5): имя — режим (`Compatible` — Normal; неизвестное
/// интерпретатор уже отверг); массив — первое известное имя, иначе Normal (§11.3.5).
pub(crate) fn mode_of(blend: &Object) -> Mode {
    match blend {
        Object::Name(name) => Mode::from_name(name.as_bytes()).unwrap_or(Mode::Normal),
        Object::Array(items) => items
            .iter()
            .filter_map(Object::as_name)
            .find_map(|name| {
                Mode::from_name(name).filter(|mode| *mode != Mode::CompatibleOverprint)
            })
            .unwrap_or(Mode::Normal),
        _ => Mode::Normal,
    }
}

/// Операция, для которой решается признак «прозрачная покраска» ([`variant`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Op {
    Fill,
    Stroke,
    /// Заливка в `B`, `b`.
    FillOfB,
    /// Обводка в `B`, `b`.
    StrokeOfB,
}

/// Вариант закраски объекта в компоновщике — признак «прозрачная покраска» gs
/// (`research/27` §17.1, §17.8; замер шага 5в, `measurements.md`, «Охват под
/// прозрачностью»): построчно — если `ca` или `CA` ≠ 1 (в `f32`, обе при любой операции),
/// режим не Normal, Compatible, Darken, Lighten или флаг оверпринта своей операции при
/// DeviceGray, DeviceCMYK, Separation, DeviceN. Мягкая маска признака не даёт: объект — во
/// временной группе с альфами 1, остаётся режим. `B`, `b` — по частям: без группы (альфы 1,
/// Normal) обе без признака; в группе оверпринта (`op` и `OP`, `ca` = `CA`) обе с
/// признаком; в выбивающей заливка — по `ca`, `CA`, режиму и `op`, обводка — по `CA`,
/// режиму и `OP`, флаги — без проверки пространства. Эталон рисуется одним проходом
/// (`-dMaxBitmap`): правило полос (§17.1, признак заливки на всю `B`) не повторяется.
pub(crate) fn variant(state: &GState<'_>, op: Op) -> ifpdf_raster::Variant {
    variant_of(state, op, false, true)
}

/// Вариант закраски пути глифа на устройстве компоновщика (`research/27` §17.11): контур
/// FreeType (`Tr` 0, 4) — как заливка, обводка (1, 5) — как обводка, режимы 2 и 6 — части
/// `B`, но флаг оверпринта своей операции у заливки и обводки глифа даёт признак только
/// при режиме Darken или Lighten: с Normal — нет (замер шага 5г, `method/m_text17.py`,
/// `m_text17b.py`: `op`, `OP` при OPM 0 и 1 — как без них, с Darken — как `ca` ≠ 1).
/// Части `B` — по правилу [`variant`] (там же: `/ca 0.9999999 /OP true` даёт обводке
/// признак).
pub(crate) fn text_variant(state: &GState<'_>, op: Op) -> ifpdf_raster::Variant {
    variant_of(state, op, true, true)
}

/// `overprint` — флаги `op`, `OP` дают признак; ложно — как без них.
fn variant_of(state: &GState<'_>, op: Op, text: bool, overprint: bool) -> ifpdf_raster::Variant {
    let mode = mode_of(&state.blend);
    let (ca, sa) = if state.soft_mask.is_some() {
        (1.0, 1.0)
    } else {
        (unit(state.alpha.fill), unit(state.alpha.stroke))
    };
    let blends = !matches!(mode, Mode::Normal | Mode::Darken | Mode::Lighten);
    let (fill_op, stroke_op) = if overprint {
        (state.overprint.fill, state.overprint.stroke)
    } else {
        (false, false)
    };
    let alpha = ca != 1.0 || sa != 1.0;
    // Глиф: флаг оверпринта — только при режиме не Normal (Darken, Lighten).
    let own_op = !text || mode != Mode::Normal;
    let transparent = match op {
        Op::Fill => alpha || blends || (own_op && fill_op && overprint_space(&state.fill.space)),
        Op::Stroke => {
            alpha || blends || (own_op && stroke_op && overprint_space(&state.stroke.space))
        }
        Op::FillOfB | Op::StrokeOfB => {
            if !alpha && mode == Mode::Normal {
                false
            } else if fill_op && stroke_op && ca == sa {
                true
            } else if op == Op::FillOfB {
                alpha || blends || fill_op
            } else {
                sa != 1.0 || blends || stroke_op
            }
        }
    };
    if transparent {
        ifpdf_raster::Variant::Transparent
    } else {
        ifpdf_raster::Variant::Opaque
    }
}

/// Повторное нанесение пикселя меняет итог: альфа или форма объекта не 1 либо режим не
/// Normal, Darken, Lighten, `CompatibleOverprint` (копия рисуемых каналов).
fn repeat_changes(alpha: Alpha, shape: Alpha, mode: Mode, sixteen: bool) -> bool {
    !alpha.full_at(sixteen)
        || !shape.full_at(sixteen)
        || !matches!(
            mode,
            Mode::Normal | Mode::Darken | Mode::Lighten | Mode::CompatibleOverprint
        )
}

/// `ca` в `f32`, зажатое в [0, 1] (§3.2; вне диапазона — Г у интерпретатора).
fn unit(value: f64) -> f32 {
    if value.is_nan() {
        return 1.0;
    }
    (value.clamp(0.0, 1.0)) as f32
}

/// Рамка `/BBox` × матрица в пикселях: ⌊⌋/⌈⌉ и пересечение со страницей (§2.3).
pub(crate) fn device_rect(bbox: &ifpdf_model::Rect, m: &[f64; 6], width: u32, height: u32) -> Rect {
    let corners = [
        (bbox.left, bbox.bottom),
        (bbox.right, bbox.bottom),
        (bbox.left, bbox.top),
        (bbox.right, bbox.top),
    ];
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (x, y) in corners {
        let (dx, dy) = (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        if !dx.is_finite() || !dy.is_finite() {
            return Rect::default();
        }
        x0 = x0.min(dx);
        y0 = y0.min(dy);
        x1 = x1.max(dx);
        y1 = y1.max(dy);
    }
    let clamp = |v: f64, hi: u32| v.clamp(0.0, f64::from(hi)) as u32;
    Rect::new(
        clamp(x0.floor(), width),
        clamp(y0.floor(), height),
        clamp(x1.ceil(), width),
        clamp(y1.ceil(), height),
    )
}

/// Пространства оверпринта §9.1 `research/27`; вне их откат A3 (ОП) снимает `op`.
fn overprint_space(space: &ColorSpace) -> bool {
    matches!(
        space,
        ColorSpace::DeviceGray
            | ColorSpace::DeviceCMYK
            | ColorSpace::Separation { .. }
            | ColorSpace::DeviceN { .. }
    )
}

/// Объект с `op` вне пространств оверпринта (`research/27` §9.1) при режиме не Normal:
/// без временной группы, своим режимом и без оверпринта (`measurements.md`, М4). При
/// плашках — по стандарту (ISO 32000-1 §11.7.4.3, табл. 149): временная неизолированная
/// группа с `CompatibleOverprint` внутри; gs плашку сохраняет (замер М4: Screen,
/// Luminosity) — `pdf.by_standard`.
const PLAIN_SPOTS: &str = "op at a mode other than Normal outside the overprint spaces with spot colourants: by the standard (ISO 32000-1 §11.7.4.3, Table 149) a temporary non-isolated group with CompatibleOverprint; gs differs: it keeps the spot colourant";

/// Бриф S1-40, Р5: предупреждение `pdf.gs_reading` — группа мягкой маски с `/CS` Lab или
/// ICCBased с данными Lab.
pub(crate) const MASK_CS_LAB: &str = "soft mask: the /CS of the mask group is Lab or ICCBased with Lab data and cannot be a blending space (ISO 32000-1 §11.3.4); read as gs does: the profile of the mask /CS is not applied, /BC goes by the number of components of /CS (measurement docs/tasks/S1-40/method/case3_*)";

/// Бриф S1-40, Р1а: запись `pdf.by_standard` — изображение с `op` и своей `/SMask` вне
/// пространства оверпринта gs при плашках (вид `image_smask_op_space`).
pub(crate) const IMAGE_SMASK_OP_SPACE: &str = "image with op and its own /SMask outside the gs overprint spaces with spot colourants: by the standard (ISO 32000-1 §11.7.4.3 NOTE 2, Table 149) the spot colourants are kept; gs differs: it removes op, the spot colourants are knocked out by the mask (measurement docs/tasks/S1-40/method/case1_spaces_*)";

/// Бриф S1-40, Р2: запись — изображение с `op` и своей `/SMask` в пространстве оверпринта
/// gs при режиме не Normal (вид `image_smask_op_mode`).
pub(crate) const IMAGE_SMASK_OP_MODE: &str = "image with op and its own /SMask at a mode other than Normal: by the standard (ISO 32000-1 §11.7.4.3) an implicit non-isolated group with CompatibleOverprint, composed by the mode of the state; gs differs: it does not apply the mode (measurement docs/tasks/S1-40/method/case1_*)";

/// Бриф S1-40, Р3: запись — изображение или трафарет с `op` под маской состояния, набор
/// рисуемых — не все каналы (вид `image_state_mask_op`).
pub(crate) const IMAGE_STATE_MASK_OP: &str = "image or stencil mask with op under a soft mask of the state: by the standard (ISO 32000-1 §11.6.4.3, §11.7.4.3) overprint works; gs differs: it removes op (measurement docs/tasks/S1-40/method/case1_*)";

/// Процессное пространство объекта (ISO 32000-1 табл. 149, «any process colour space»;
/// Indexed — по базе, §11.7.4.3 NOTE 2): при `op` рисуются все процессные каналы.
fn process_space(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } | ColorSpace::Pattern { .. } => {
            false
        }
        ColorSpace::Indexed { base, .. } => process_space(base),
        _ => true,
    }
}

fn plain_mode(space: &ColorSpace, mode: Mode) -> bool {
    !matches!(mode, Mode::Normal | Mode::CompatibleOverprint) && !overprint_space(space)
}

/// `B`, `b` в неявной группе ISO 32000-1 §11.7.4.4 или во временной группе маски: без
/// них — `ca` = `CA` = 1, Normal, без маски (как [`Device::compose_fill_stroke`]).
pub(crate) fn fill_stroke_grouped(state: &GState<'_>) -> bool {
    state.soft_mask.is_some()
        || unit(state.alpha.fill) != 1.0
        || unit(state.alpha.stroke) != 1.0
        || mode_of(&state.blend) != Mode::Normal
}

/// Режим, при котором шейдинг рисуется прямо, без временной группы (`research/27` §7.4):
/// повторное нанесение того же цвета итога не меняет.
fn shading_idempotent(mode: Mode) -> bool {
    matches!(
        mode,
        Mode::Normal
            | Mode::Darken
            | Mode::Lighten
            | Mode::Luminosity
            | Mode::Hue
            | Mode::Saturation
            | Mode::Color
    )
}

/// Цвет отрезка объекта: 16-битные значения плоскостей устройства (один на отрезок,
/// процессные с 0, плашки с 4) или 8-битные значения верхнего буфера по пикселю (его
/// каналы подряд, [`Compose::span_channels`]).
pub(crate) enum SpanInk<'a> {
    Planes(&'a [u16]),
    Row(&'a [u8]),
    /// То же, 16-битные значения буфера (стек `D16`, бриф S1-30).
    Row16(&'a [u16]),
}

/// Цвет объекта в отсчётах стека по c16 (бриф S1-30, Р3): 8 бит — `eight` верхнего
/// буфера ([`Compose::eight`]: cv ≫ 8, у буфера устройства RGB или серого — округление;
/// бриф S1-71), 16 бит — cv как есть.
fn fill_ink(
    (sixteen, eight): (bool, fn(u16) -> u8),
    ink: &mut Vec<u8>,
    ink16: &mut Vec<u16>,
    cv: impl Iterator<Item = u16>,
) {
    if sixteen {
        ink16.clear();
        ink16.extend(cv);
    } else {
        ink.clear();
        ink.extend(cv.map(eight));
    }
}

/// Постоянный цвет объекта ([`fill_ink`]) разрядности стека.
fn const_paint<'a>(sixteen: bool, ink: &'a [u8], ink16: &'a [u16]) -> Paint<'a> {
    if sixteen {
        Paint::Const16(ink16)
    } else {
        Paint::Const8(ink)
    }
}

/// Наименьший прямоугольник, накрывающий оба (пустой не в счёт).
fn cover(a: &Rect, b: &Rect) -> Rect {
    if a.is_empty() {
        return *b;
    }
    if b.is_empty() {
        return *a;
    }
    Rect::new(
        a.x0.min(b.x0),
        a.y0.min(b.y0),
        a.x1.max(b.x1),
        a.y1.max(b.y1),
    )
}

/// Рамка отрезков: наименьший прямоугольник.
/// Рамка нарисованного двумя множествами (неявная группа заливки и обводки глифа).
pub(crate) fn drawn_frame(a: &Runs, b: &Runs) -> Rect {
    cover(&runs_rect(a), &runs_rect(b))
}

/// Повторное нанесение объекта (заливка `fill`, обводка `stroke`) меняет итог: альфа своей
/// части ≠ 1 или режим не Normal, Darken, Lighten (оверпринт — `CompatibleOverprint`, копия
/// рисуемых каналов).
pub(crate) fn text_repeat_changes(state: &GState<'_>, fill: bool, stroke: bool) -> bool {
    (fill && unit(state.alpha.fill) != 1.0)
        || (stroke && unit(state.alpha.stroke) != 1.0)
        || !matches!(
            mode_of(&state.blend),
            Mode::Normal | Mode::Darken | Mode::Lighten
        )
}

/// Пикселей в отрезках.
fn runs_area(runs: &Runs) -> u64 {
    runs.rows()
        .flat_map(|(_, spans)| spans.iter())
        .map(|&[a, b]| u64::from(b.saturating_sub(a).max(0) as u32))
        .sum()
}

fn runs_rect(runs: &Runs) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for (row, spans) in runs.rows() {
        for &[a, b] in spans {
            if a < b {
                x0 = x0.min(a);
                x1 = x1.max(b);
                y0 = y0.min(row);
                y1 = y1.max(row + 1);
            }
        }
    }
    if x0 >= x1 || y0 >= y1 {
        return Rect::default();
    }
    let u = |v: i32| v.max(0) as u32;
    Rect::new(u(x0), u(y0), u(x1), u(y1))
}

impl Compose {
    /// Page compositor: `sixteen` gives 16-bit plates (the `D16` stack), `gs` the gs mode
    /// (`Options::gs_mode`: `Rules::GS`, the 16-bit gs errors repeated); `softlight16_gs` is the
    /// rollback `Rollback::softlight16_iso` (16-bit SoftLight by §16.4 in the work too);
    /// `luminosity_gs` is kind `luminosity` in `Options::color_gs` (S1-50 C8b): the gs integer
    /// rule of the non-separable modes (`Rules::luminosity_int`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        width: u32,
        height: u32,
        spots: usize,
        memory: u64,
        pixels: u64,
        sixteen: bool,
        gs: bool,
        (softlight16_gs, luminosity_gs): (bool, bool),
        sink: Option<crate::list::Sink>,
    ) -> Compose {
        let mut rules = if gs { Rules::GS } else { Rules::ENGINE };
        rules.gs_softlight16 |= softlight16_gs;
        rules.luminosity_int |= luminosity_gs;
        Compose {
            stack: None,
            sink,
            sixteen,
            rules,
            gs_mode: gs,
            image_drawn_close: 0,
            work: Work::new(memory, pixels),
            spots,
            width,
            height,
            output: GroupSpace::output(),
            device: None,
            plain: false,
            eight: ifpdf_color::quant::eight,
            sealed: false,
            spaces: Vec::new(),
            opens: Vec::new(),
            level: 0,
            depth: 0,
            masks: Vec::new(),
            op_seen: false,
            pattern_group: false,
            pattern_mask_cut: false,
            page_convert: None,
            repairs: Vec::new(),
            unmodeled: Vec::new(),
            standard: Vec::new(),
            reading: Vec::new(),
            convert_failed: false,
            object: None,
            after_own: HashMap::new(),
            texts: Vec::new(),
            glyph: 0,
            ink: Vec::new(),
            ink16: Vec::new(),
            drawn: Vec::new(),
            last_drawn: Vec::new(),
            last_opm1: false,
            wide: Vec::new(),
            out: Vec::new(),
        }
    }

    fn page(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    /// Устройство RGB или серого (бриф S1-71, шаг 3): буфер страницы без группы — в
    /// `output` ([`ifpdf_color::Converter::output_space`]), выход — каналы устройства и
    /// при `alpha` альфа ([`Stack::finish_device`]).
    pub(crate) fn set_device(&mut self, output: GroupSpace, alpha: bool, plain: bool) {
        self.device = Some((output.channels() as u8, alpha));
        self.output = output;
        self.plain = plain;
    }

    /// Компоновщик gs на странице не включён (бриф S1-71, Н1): буфер — только буфер
    /// устройства RGB или серого, растр — как без компоновщика.
    pub(crate) fn plain(&self) -> bool {
        self.plain
    }

    /// Глиф — контур с заливкой «центр» (правило Т1 компоновщика, замер S1-20, шаг 5б):
    /// только на CMYK. На устройстве RGB или серого глиф всегда битмапом, как без
    /// компоновщика (решение координатора S1-71 П2а, вариант (А)): ISO 32000-2 §10.7.4
    /// алгоритм растра глифа не задаёт, а gs на `png16m` и `pnggray` растрирует глифы
    /// одинаково со страницей прозрачности и без неё (`docs/FACTS.md`, R10). Признак
    /// [`Compose::plain`] (вариант закраски обводки) этим не меняется: обводка с `/CA`
    /// на странице с прозрачностью и у `png16m` — «прозрачная покраска» (замер П2а).
    pub(crate) fn glyph_outline(&self) -> bool {
        self.device.is_none()
    }

    /// cv → 8 бит верхнего буфера ([`ifpdf_color::Converter::eight`] при его цели).
    pub(crate) fn eight(&self) -> fn(u16) -> u8 {
        self.eight
    }

    /// Цель перевода сменилась: `eight` — [`ifpdf_color::Converter::eight`] новой цели.
    pub(crate) fn set_eight(&mut self, eight: fn(u16) -> u8) {
        self.eight = eight;
    }

    /// Список закраски: недописанное окно — полосам.
    pub(crate) fn flush(&mut self) {
        if let Some(Blend::List(recorder)) = self.stack.as_mut() {
            recorder.sink.flush();
        }
        if let Some(sink) = self.sink.as_mut() {
            sink.flush();
        }
    }

    /// Список закраски (бриф S1-36, Р2): стек — записью команд полосам.
    pub(crate) fn set_sink(&mut self, sink: crate::list::Sink) {
        self.sink = Some(sink);
    }

    /// Буфер страницы (§2.2): с группой страницы или без.
    fn start(&mut self, group: Option<(bool, &GroupSpace)>) -> Result<(), Error> {
        let process = group.map_or(self.output.channels() as u8, |(_, space)| {
            space.channels() as u8
        });
        let layout = Layout {
            process,
            spots: self.spots,
        };
        let page_group = group.map(|(knockout, space)| PageGroup {
            knockout,
            process: space.channels() as u8,
        });
        let page = self.page();
        let stack = match self.sink.take() {
            Some(sink) => {
                Recorder::new(sink, self.sixteen, page, layout, page_group).map(Blend::List)
            }
            None => Blend::new(
                self.sixteen,
                page,
                layout,
                page_group,
                self.rules,
                &mut self.work,
            ),
        }
        .map_err(blend_error)?;
        self.stack = Some(stack);
        self.spaces = vec![Some(
            group.map_or_else(|| self.output.clone(), |(_, space)| space.clone()),
        )];
        Ok(())
    }

    /// Действие над стеком (буфер страницы строится, если его ещё нет).
    fn with_stack<T>(
        &mut self,
        f: impl FnOnce(&mut Blend, &mut Work) -> Result<T, ifpdf_blend::Error>,
    ) -> Result<T, Error> {
        if self.stack.is_none() {
            self.start(None)?;
        }
        match self.stack.as_mut() {
            Some(stack) => f(stack, &mut self.work).map_err(blend_error),
            None => Err(blend_error(ifpdf_blend::Error::Order("no page buffer"))),
        }
    }

    /// Запись области текущего уровня.
    fn open(&mut self, open: Open) {
        self.opens.push((self.level, open));
    }

    /// Верхний буфер — серый маски или буфер вложенной в неё изолированной группы со
    /// служебным пространством (`research/27` §18.3 п. 5): плашек нет.
    fn in_mask(&self) -> bool {
        match self.spaces.last() {
            Some(None) => true,
            Some(Some(space)) => space.is_mask(),
            None => false,
        }
    }

    /// Верхний буфер маски аддитивный — серый маски, служебный серый или RGB вложенной
    /// группы: оверпринт снимается (ревью диффа шага 5в, п. 9). У служебного CMYK
    /// вложенной группы маски оверпринт действует, как у gs (замер ревью диффа шага 6, С2;
    /// A3 `ШМ-5-cmyk-op`).
    fn overprint_off(&self) -> bool {
        match self.spaces.last() {
            Some(None) => true,
            Some(Some(space)) => space.is_mask() && space.model() != ifpdf_color::link::Model::Cmyk,
            None => false,
        }
    }

    fn top_space(&self) -> Option<&GroupSpace> {
        self.spaces.last().and_then(Option::as_ref)
    }

    /// Маска состояния к объекту по правилу `q`/`Q`: `None` — маски нет (снята,
    /// потеряна, не построена).
    fn take_mask(&mut self, holder: &Arc<SoftMask>) -> Option<usize> {
        let key = Arc::as_ptr(holder);
        if !self.after_own.is_empty() && self.after_own.remove(&(key as usize)).is_some() {
            self.standard_note(SMASK_OVER_STATE);
            self.after_own.clear();
        }
        let depth = self.depth;
        let index = self
            .masks
            .iter()
            .rposition(|built| std::ptr::eq(built.holder.as_ptr(), key))?;
        let built = self.masks.get_mut(index)?;
        if built.lost || built.mask.is_none() {
            return None;
        }
        if built.used.is_none() {
            built.used = Some(depth);
        }
        Some(index)
    }

    /// Уровень `q` опустился до `depth`: маски, взятые глубже уровня своего `gs`, —
    /// потеряны, если их уровень закрылся.
    fn lower(&mut self, depth: usize) {
        self.depth = depth;
        for built in &mut self.masks {
            if let Some(used) = built.used
                && used > built.set
                && depth < used
            {
                built.lost = true;
            }
        }
    }

    /// Снять записи, чей `Arc<SoftMask>` никто не держит (Р12), и мёртвые держатели
    /// учёта масок после своей `/SMask` (ревью диффа шагов 5а и 5б, п. 4).
    fn purge(&mut self) {
        self.after_own.retain(|_, holder| holder.strong_count() > 0);
        let work = &mut self.work;
        self.masks.retain_mut(|built| {
            if built.holder.strong_count() > 0 {
                return true;
            }
            if let Some(mask) = built.mask.take() {
                mask.release(work);
            }
            false
        });
    }

    /// Состояние «после маски» верхнего уровня перед объектом (`research/27` §21.6): `on` —
    /// в состоянии графики объекта `/SMask` — словарь (буфер маски может быть потерян).
    fn mask_state(&mut self, on: bool) {
        if let Some(stack) = self.stack.as_mut() {
            stack.mask_state(on);
        }
    }

    /// Нанести отрезки `runs` верхнего буфера.
    fn mark_runs(&mut self, runs: &Runs, src: &Source<'_>) -> Result<(), Error> {
        let (width, height) = (self.width, self.height);
        let Some(stack) = self.stack.as_mut() else {
            return Ok(());
        };
        if let Blend::List(recorder) = stack {
            recorder.mark_runs(runs, src, width, height);
            return Ok(());
        }
        for (row, spans) in runs.rows() {
            let Ok(y) = u32::try_from(row) else {
                continue;
            };
            if y >= height {
                continue;
            }
            for &[a, b] in spans {
                let a = a.clamp(0, width as i32) as u32;
                let b = b.clamp(0, width as i32) as u32;
                if a < b {
                    stack
                        .mark(y, a, b, src, &mut self.work)
                        .map_err(blend_error)?;
                }
            }
        }
        Ok(())
    }

    /// Режим gs (бриф S1-39, Р4; `research/27` §17.2 п. 3, §17.3): ещё одно нанесение `src`
    /// на каждый пиксель списка `pixels` (строка, столбец) — по разу на лишний отрезок
    /// строки, который его задевает.
    fn mark_again(&mut self, pixels: &[(i32, i32)], src: &Source<'_>) -> Result<(), Error> {
        let (width, height) = (self.width, self.height);
        let Some(stack) = self.stack.as_mut() else {
            return Ok(());
        };
        for &(row, col) in pixels {
            let (Ok(y), Ok(x)) = (u32::try_from(row), u32::try_from(col)) else {
                continue;
            };
            if y < height && x < width {
                stack
                    .mark(y, x, x + 1, src, &mut self.work)
                    .map_err(blend_error)?;
            }
        }
        Ok(())
    }

    /// Закрыть верхнюю группу с маской `mask` и переводом `convert`.
    fn pop(&mut self, mask: Option<usize>, convert: Option<&BufferConvert>) -> Result<(), Error> {
        let Some(stack) = self.stack.as_mut() else {
            return Ok(());
        };
        let mask = mask
            .and_then(|i| self.masks.get(i))
            .and_then(|built| built.mask.as_ref());
        let mut through = convert.map(|link| Through {
            link,
            wide: &mut self.wide,
            out: &mut self.out,
            failed: &mut self.convert_failed,
        });
        let result = stack.pop_group(
            mask,
            false,
            None,
            through.as_mut(),
            (&mut Vec::new(), self.eight),
            &mut self.work,
        );
        self.spaces.pop();
        result.map_err(blend_error)
    }

    /// Изображение со своей `/SMask` под маской состояния `holder`: запомнить маску, пока
    /// записи о ней нет.
    fn after_own_push(&mut self, holder: &Arc<SoftMask>) {
        if !self.standard.iter().any(|t| t == SMASK_OVER_STATE) {
            self.after_own
                .entry(Arc::as_ptr(holder) as usize)
                .or_insert_with(|| Arc::downgrade(holder));
        }
    }

    /// Запись «по стандарту, gs иначе» (`pdf.by_standard`) без повторов.
    fn standard_note(&mut self, text: &str) {
        if !self.standard.iter().any(|t| t == text) {
            self.standard.push(text.into());
        }
    }

    /// Предупреждение `pdf.gs_reading` (бриф S1-40, Р5) — раз на страницу каждый текст.
    fn reading_note(&mut self, text: &str) {
        if !self.reading.iter().any(|t| t == text) {
            self.reading.push(text.into());
        }
    }

    /// Снять верхнюю запись `BT…ET` и закрыть её группу `TK` (§10), если она открыта.
    fn close_text(&mut self) -> Result<(), Error> {
        let Some(text) = self.texts.pop() else {
            return Ok(());
        };
        self.work.free(text.bytes);
        let Some(depth) = text.group else {
            return Ok(());
        };
        if self.stack.as_ref().map_or(0, Blend::depth) != depth {
            return Err(blend_error(ifpdf_blend::Error::Order(
                "text group: the stack is not at its level",
            )));
        }
        let Some(stack) = self.stack.as_mut() else {
            return Ok(());
        };
        let co = text.co.then_some(Drawn {
            channels: &self.last_drawn,
            opm1: self.last_opm1,
            flat: true,
        });
        let result = stack.pop_text_group(co, &mut self.work);
        self.spaces.pop();
        result.map_err(blend_error)
    }

    /// Верхний буфер — группа `TK` текущего `BT…ET`.
    fn in_text_group(&self) -> bool {
        self.texts
            .last()
            .and_then(|t| t.group)
            .is_some_and(|depth| self.stack.as_ref().map_or(0, Blend::depth) == depth)
    }

    /// Счёт ошибки gs вида О(`kind` + 1) — пиксели объекта `runs` (оценка сверху).
    fn count_gs(&mut self, kind: usize, runs: &Runs) {
        let area = runs_area(runs);
        if let Some(c) = self.work.gs_differs.get_mut(kind) {
            *c = c.saturating_add(area);
        }
    }

    /// Запись `BT…ET` уровня `level`, если она верхняя.
    fn text_at(&mut self, level: usize) -> Option<&mut TextLevel> {
        self.texts.last_mut().filter(|t| t.level == level)
    }

    /// Работа [`Compose::text_overlap`] над частями `parts`: отрезки и строки обеих сторон
    /// каждого пересечения — в работу страницы до него (ревью диффа шага 5г, п. 1).
    fn overlap_work(&self, parts: &[&Runs]) -> u64 {
        let Some(text) = self.texts.last().filter(|t| t.showing) else {
            return 0;
        };
        let mut work = 0u64;
        for runs in parts {
            let Some(bounds) = runs.bounds() else {
                continue;
            };
            let own = runs.spans() as u64 + rows_of(&bounds);
            for (_, _, rect, seen, _) in &text.seen {
                if !rect.intersect(&bounds).is_empty() {
                    work = work.saturating_add(own + seen.spans() as u64 + rows_of(rect));
                }
            }
        }
        work
    }

    /// Объект (его части `parts` — у заливки с обводкой две, они друг с другом не
    /// сверяются) под маской состояния во время показа: запись «по стандарту», если он
    /// перекрывает глиф, с которым gs и стандарт расходятся (`TextLevel::seen`). Копии
    /// частей — в памяти компоновщика до выделения (ревью диффа шага 5г, п. 1).
    fn text_overlap(&mut self, parts: &[&Runs]) -> Result<(), Error> {
        let glyph = self.glyph;
        let Some(text) = self.texts.last_mut().filter(|t| t.showing) else {
            return Ok(());
        };
        let (show, tk) = (text.show, text.tk);
        let mut hit = None;
        let mut fresh = Vec::new();
        for runs in parts {
            let Some(bounds) = runs.bounds() else {
                continue;
            };
            for (at, of, rect, seen, _) in &text.seen {
                let same_glyph = *of == glyph;
                let differs = if tk { *at != show } else { *at == show };
                if (differs || (!tk && same_glyph))
                    && !rect.intersect(&bounds).is_empty()
                    && !seen.intersect(runs).is_empty()
                {
                    // «Части одного глифа» сильнее записи «по стандарту».
                    hit = hit.max(Some(same_glyph && !tk));
                    if hit == Some(true) {
                        break;
                    }
                }
            }
            fresh.push((show, glyph, bounds, *runs));
        }
        for (show, glyph, bounds, runs) in fresh {
            if text.seen.len() == OVERLAP_KEEP
                && let Some((.., freed)) = text.seen.pop_front()
            {
                text.bytes = text.bytes.saturating_sub(freed);
                self.work.free(freed);
            }
            // Копия не больше оригинала: его байты — оценка до выделения.
            let bytes = runs.memory();
            self.work.alloc(bytes).map_err(blend_error)?;
            text.bytes = text.bytes.saturating_add(bytes);
            text.seen
                .push_back((show, glyph, bounds, runs.clone(), bytes));
        }
        match hit {
            Some(true) => {
                if !self.unmodeled.iter().any(|k| k == GLYPH_PARTS_MASK) {
                    self.unmodeled.push(GLYPH_PARTS_MASK.into());
                }
            }
            Some(false) => self.standard_note(if tk { TK_MASK } else { TK_FALSE_MASK }),
            None => {}
        }
        Ok(())
    }

    /// Глубина стека компоновщика (групп и масок).
    pub(crate) fn stack_depth(&self) -> usize {
        self.stack.as_ref().map_or(0, Blend::depth)
    }

    /// Идёт показ под маской состояния (§9.3.8).
    pub(crate) fn masked_show(&self) -> bool {
        self.texts.last().is_some_and(|t| t.showing)
    }

    /// Стек 16 бит (бриф S1-30): [`SpanInk::Row16`] вместо [`SpanInk::Row`].
    pub(crate) fn sixteen(&self) -> bool {
        self.sixteen
    }

    /// Каналы верхнего буфера для [`SpanInk::Row`]: процессные и плашки (в маске — без
    /// плашек).
    pub(crate) fn span_channels(&self) -> (usize, usize) {
        let layout = match self.stack.as_ref() {
            Some(stack) => stack.top_layout(),
            None => Layout {
                process: 4,
                spots: self.spots,
            },
        };
        let spots = if self.in_mask() { 0 } else { layout.spots };
        (usize::from(layout.process), spots)
    }

    /// Отрезок [x0, x1) строки y начатого объекта ([`Device::compose_image_begin`],
    /// [`Device::compose_shading_begin`]): цвет `ink`, рисуемые плоскости `drawn` (у
    /// оверпринта — набор §9.2).
    pub(crate) fn object_span(
        &mut self,
        y: i32,
        x0: i32,
        x1: i32,
        ink: SpanInk<'_>,
        drawn: &[bool],
    ) -> Result<(), Error> {
        let Some(marking) = self.object.as_ref() else {
            return Ok(());
        };
        let (alpha, shape, mode, overprint, cut) = (
            marking.alpha,
            marking.shape,
            marking.mode,
            marking.overprint,
            marking.cut,
        );
        let (width, height) = (self.width as i32, self.height as i32);
        if y < 0 || y >= height {
            return Ok(());
        }
        // Режим gs (бриф S1-39, Р3): строки вне рамки группы шейдинга gs пропускаются,
        // отрезок — пересечение с ней.
        let (x0c, x1c) = match cut {
            Some(f) if y < f.y0 || y >= f.y1 => return Ok(()),
            Some(f) => (x0.max(f.x0), x1.min(f.x1)),
            None => (x0, x1),
        };
        let (a, b) = (x0c.clamp(0, width), x1c.clamp(0, width));
        if a >= b {
            return Ok(());
        }
        let in_mask = self.in_mask();
        let Some(stack) = self.stack.as_mut() else {
            return Ok(());
        };
        let layout = stack.top_layout();
        let process = usize::from(layout.process);
        let is_drawn = |plane: usize| drawn.get(plane).copied().unwrap_or(false);
        // Набор рисуемых изображения с `op` под маской (бриф S1-40, Р1): объединение по
        // отрезкам в каналах буфера (как набор оверпринта ниже), и при снятом `op`.
        if let Some(image) = self.object.as_mut().and_then(|m| m.image.as_mut()) {
            let n = process + layout.spots;
            if image.seen.len() != n {
                image.seen.clear();
                image.seen.resize(n, false);
            }
            let any = (0..4).any(is_drawn);
            for (p, seen) in image.seen.iter_mut().enumerate() {
                *seen |= if p >= process {
                    is_drawn(4 + p - process)
                } else if process == 4 {
                    is_drawn(p)
                } else {
                    any
                };
            }
        }
        // Отрезок по пикселю начинается с x0 вызова: обрезка слева сдвигает начало.
        let n = process + if in_mask { 0 } else { layout.spots };
        let skip = (a - x0) as usize * n;
        let paint = match ink {
            SpanInk::Planes(values) => {
                let spots = if in_mask { 0 } else { layout.spots };
                let cv = values
                    .iter()
                    .take(process)
                    .copied()
                    .chain((0..spots).map(|i| values.get(4 + i).copied().unwrap_or(0)));
                fill_ink(
                    (self.sixteen, self.eight),
                    &mut self.ink,
                    &mut self.ink16,
                    cv,
                );
                const_paint(self.sixteen, &self.ink, &self.ink16)
            }
            SpanInk::Row(row) => Paint::Row8(row.get(skip..).unwrap_or_default()),
            SpanInk::Row16(row) => Paint::Row16(row.get(skip..).unwrap_or_default()),
        };
        let overprint = match overprint {
            Some(opm1) => {
                self.drawn.clear();
                if process == 4 {
                    self.drawn.extend((0..4).map(is_drawn));
                } else {
                    let any = (0..4).any(is_drawn);
                    self.drawn.extend((0..process).map(|_| any));
                }
                self.drawn
                    .extend((0..layout.spots).map(|i| is_drawn(4 + i)));
                if !self.drawn.iter().any(|&d| d) {
                    return Ok(());
                }
                // Объект [`Marking`] — шейдинг или изображение (`flat` = false).
                Some(Drawn {
                    channels: &self.drawn,
                    opm1,
                    flat: false,
                })
            }
            None => None,
        };
        let src = Source {
            ink: paint,
            alpha,
            shape,
            mode,
            overprint,
        };
        stack
            .mark(y as u32, a as u32, b as u32, &src, &mut self.work)
            .map_err(blend_error)
    }

    /// Верхний буфер — выбивающая группа (у текста — группа `TK`, §10).
    pub(crate) fn top_knockout(&self) -> bool {
        self.stack.as_ref().is_some_and(Blend::top_knockout)
    }

    /// Начало нового глифа (Type 3 или FreeType): заливки до следующего вызова — один
    /// глиф (учёт перекрытий под маской).
    pub(crate) fn next_glyph(&mut self) {
        self.glyph = self.glyph.wrapping_add(1);
    }

    /// Закрыть группу изображения с `op` под маской по Р1 брифа S1-40
    /// ([`ifpdf_blend::Stack::pop_image_group`]): маска состояния `state` (индекс записи)
    /// или своя `own` (маска отдаётся вызывающим); `co` — набор рисуемых в каналах родителя
    /// и «действует ошибка gs О12».
    fn pop_image(
        &mut self,
        state: Option<usize>,
        own: Option<&Own>,
        (drawn, gs_co): (Vec<bool>, bool),
    ) -> Result<(), Error> {
        self.image_drawn_close = self.image_drawn_close.saturating_add(1);
        let result = match self.stack.as_mut() {
            Some(stack) => {
                let mask = match own {
                    Some(own) => Some(&own.mask),
                    None => state
                        .and_then(|i| self.masks.get(i))
                        .and_then(|built| built.mask.as_ref()),
                };
                let mut through = own.and_then(|o| o.convert.as_ref()).map(|link| Through {
                    link,
                    wide: &mut self.wide,
                    out: &mut self.out,
                    failed: &mut self.convert_failed,
                });
                stack
                    .pop_image_group(
                        mask,
                        own.is_none(),
                        own.and_then(|o| o.matte.as_deref()),
                        through.as_mut(),
                        (&mut Vec::new(), self.eight),
                        (&drawn, gs_co),
                        &mut self.work,
                    )
                    .map_err(blend_error)
            }
            None => Ok(()),
        };
        self.spaces.pop();
        result
    }

    /// Закрыть группу изображения со своей маской и `/Matte` (§8.6); маска отдаётся.
    fn pop_own(
        &mut self,
        mask: Mask,
        matte: Option<&[u16]>,
        convert: Option<&BufferConvert>,
    ) -> Result<(), Error> {
        let result = match self.stack.as_mut() {
            Some(stack) => {
                let mut through = convert.map(|link| Through {
                    link,
                    wide: &mut self.wide,
                    out: &mut self.out,
                    failed: &mut self.convert_failed,
                });
                stack
                    .pop_group(
                        Some(&mask),
                        true,
                        matte,
                        through.as_mut(),
                        (&mut Vec::new(), self.eight),
                        &mut self.work,
                    )
                    .map_err(blend_error)
            }
            None => Ok(()),
        };
        mask.release(&mut self.work);
        self.spaces.pop();
        result
    }

    /// Список закраски (бриф S1-36, Р2): конец фазы А — группы текста закрываются,
    /// составление страницы — последней командой полосам. Дальше [`Compose::finish`] даёт
    /// пустые пластины и работу А.
    pub(crate) fn seal(&mut self) -> Result<(), Error> {
        // Устройство RGB или серого: пустая страница — белое буфера страницы (М17).
        if self.stack.is_none() && self.device.is_some() && self.sink.is_some() {
            self.start(None)?;
        }
        if !matches!(self.stack, Some(Blend::List(_))) {
            return Ok(());
        }
        while !self.texts.is_empty() {
            self.close_text()?;
        }
        let Some(stack) = self.stack.take() else {
            return Ok(());
        };
        self.sealed = true;
        let mut through = self.page_convert.as_ref().map(|link| Through {
            link,
            wide: &mut self.wide,
            out: &mut self.out,
            failed: &mut self.convert_failed,
        });
        stack
            .finish(through.as_mut(), self.device, &mut self.work)
            .map(|_| ())
            .map_err(blend_error)
    }

    /// Пластины разрядности стека: C, M, Y, K, плашки (§11, §19.14).
    pub(crate) fn finish(mut self) -> Result<(Planes, Work), Error> {
        // `BT` без `ET` до конца страницы: группы текста закрываются здесь.
        while !self.texts.is_empty() {
            self.close_text()?;
        }
        // Устройство RGB или серого: пустая страница — белое буфера страницы (М17); после
        // `seal` страницу составляют полосы.
        if self.stack.is_none() && self.device.is_some() && !self.sealed {
            self.start(None)?;
        }
        let Some(stack) = self.stack.take() else {
            let empty = if self.sixteen {
                Planes::U16(Vec::new())
            } else {
                Planes::U8(Vec::new())
            };
            return Ok((empty, self.work));
        };
        let mut through = self.page_convert.as_ref().map(|link| Through {
            link,
            wide: &mut self.wide,
            out: &mut self.out,
            failed: &mut self.convert_failed,
        });
        let planes = stack
            .finish(through.as_mut(), self.device, &mut self.work)
            .map_err(blend_error)?;
        if self.convert_failed {
            return Err(Error::Pdf(ifpdf_model::Error::new(
                ifpdf_model::ErrorKind::Unsupported,
                "compositor: the lcms link of the group buffer failed".to_string(),
            )));
        }
        Ok((planes, self.work))
    }
}

impl Device<'_> {
    /// Компоновщик включён.
    pub(crate) fn composing(&self) -> bool {
        self.compose.is_some()
    }

    /// Вариант закраски в компоновщике ([`variant`]); на странице, где gs компоновщик не
    /// включает ([`Compose::plain`], бриф S1-71, Н1-остаток), — без признака «прозрачная
    /// покраска»: признак — правило компоновщика gs, а без него `op`, `OP` в DeviceCMYK
    /// растр не меняют. На устройстве RGB или серого, где gs компоновщик включает, флаги
    /// `op`, `OP` признака не дают, `ca`, `CA` и режим — дают (замер S1-71 П2а:
    /// `png16m` и `pnggray` растрируют обводку и заливку с `/OP`, `/op` как без них, обводку
    /// с `/CA 0.5` — как `tiffsep`). Правило — для заливки и обводки пути; путь глифа —
    /// [`Device::glyph_variant`].
    pub(crate) fn paint_variant(&self, state: &GState<'_>, op: Op) -> ifpdf_raster::Variant {
        match self.compose.as_ref() {
            Some(compose) if compose.plain() => ifpdf_raster::Variant::Opaque,
            Some(compose) if compose.device.is_some() => variant_of(state, op, false, false),
            _ => variant(state, op),
        }
    }

    /// Вариант закраски пути глифа в компоновщике ([`text_variant`]); на устройстве RGB или
    /// серого флаги `op`, `OP` признака не дают, как у [`Device::paint_variant`]: gs на
    /// `png16m` и `pnggray` растрирует глиф с `/OP true /op true /OPM 1` при режиме Darken
    /// или Lighten (`Tr` 0, 2, 6) так же, как без них, а `tiffsep` — по-другому (замер S1-71
    /// П2б, шаг 1, `docs/FACTS.md` R12).
    pub(crate) fn glyph_variant(&self, state: &GState<'_>, op: Op) -> ifpdf_raster::Variant {
        match self.compose.as_ref() {
            Some(compose) if compose.device.is_some() => variant_of(state, op, true, false),
            _ => text_variant(state, op),
        }
    }

    /// Плоскостей краски цели перевода (значения и маска рисуемых шейдинга и изображения):
    /// пластин или плоскостей устройства, а на устройстве RGB или серого под группой со
    /// своим пространством — не меньше каналов её буфера (группа RGB на сером, CMYK на RGB;
    /// бриф S1-71, Н2).
    pub(crate) fn ink_planes(&self) -> usize {
        let planes = self.target.planes();
        match self.top_target() {
            Target::Process(space) if self.compose.as_ref().is_some_and(|c| c.device.is_some()) => {
                planes.max(space.channels())
            }
            _ => planes,
        }
    }

    /// Цель перевода верхнего буфера.
    fn top_target(&self) -> Target {
        match &self.compose {
            Some(compose) => match compose.spaces.last() {
                Some(None) => Target::MaskGray,
                Some(Some(space)) if !space.is_output() => Target::Process(space.clone()),
                _ => Target::Planes,
            },
            None => Target::Planes,
        }
    }

    fn set_target(&mut self, target: Target) {
        let top = self.compose.as_ref().and_then(|c| c.top_space().cloned());
        if let Some(converter) = self.converter.as_mut() {
            converter.set_near(top.as_ref());
            converter.set_target(target);
            if let Some(compose) = self.compose.as_mut() {
                compose.set_eight(converter.eight());
            }
        }
    }

    /// Пространство вывода: пластины CMYK или устройство RGB или серого (бриф S1-71).
    fn output_space(&self) -> GroupSpace {
        self.converter
            .as_ref()
            .map_or_else(GroupSpace::output, |c| c.output_space())
    }

    /// Вход в область (компоновщик включён).
    pub(crate) fn compose_enter(&mut self, scope: &Scope<'_>) -> Result<bool, Error> {
        // Ц4: намерение на `Do` — только у формы, вызванной этим `Do`.
        let do_intent = self.do_intent.take();
        let do_black_point = self.do_black_point.take();
        if self.compose.is_none() {
            return Ok(true);
        }
        if let Scope::Page { group } = scope {
            self.page_group(*group)?;
            return Ok(true);
        }
        if matches!(
            scope,
            Scope::Form { group: Some(_), .. } | Scope::SoftMask { .. }
        ) && self.glyph_collecting()
        {
            self.unmodeled_kind(GLYPH_GROUP.into());
        }
        if matches!(scope, Scope::SoftMask { .. }) && self.in_glyph() {
            self.unmodeled_kind(GLYPH_MASK.into());
        }
        let Some(compose) = self.compose.as_mut() else {
            return Ok(true);
        };
        compose.level += 1;
        let depth = compose.depth;
        match scope {
            Scope::Form {
                matrix,
                bbox,
                group: Some(group),
                caller,
                ..
            } => {
                let mask = match &caller.soft_mask {
                    Some(holder) => compose.take_mask(holder),
                    None => None,
                };
                let ca = unit(caller.alpha.fill);
                let (opacity, shape) = if caller.alpha.is_shape {
                    (1.0, ca)
                } else {
                    (ca, 1.0)
                };
                let params = Params {
                    // Откат A3 (G2): `/CS` неизолированной группы действует.
                    isolated: group.isolated
                        || (self.rollback.nonisolated_space
                            && (group.space.is_some() || group.color_space.is_some())),
                    knockout: group.knockout,
                    alpha: group_alpha(opacity, shape),
                    mode: mode_of(&caller.blend),
                };
                let frame = device_rect(bbox, &matrix.gs.map(f64::from), self.width, self.height);
                // Ц4 (ISO 32000-2 §11.6.6): буфер группы — в родителя намерением состояния
                // на `Do`; без `Do` (вид аннотации) — начального состояния, Relative.
                let intent = do_intent.unwrap_or(ifpdf_color::Intent::RelativeColorimetric);
                // Landing 8: the buffer takes `/UseBlackPtComp` of the state at `Do`.
                if let Some(converter) = self.converter.as_mut() {
                    converter.set_black_point(do_black_point.unwrap_or_default());
                }
                self.open_group(group, frame, params, mask, depth, intent)?;
                if let Some(compose) = self.compose.as_mut() {
                    compose.depth = depth + 1;
                }
                Ok(true)
            }
            Scope::SoftMask {
                mask,
                matrix,
                bbox,
                clip,
                group,
            } => {
                let built =
                    self.open_mask(mask, matrix.gs.map(f64::from), bbox, clip, *group, depth)?;
                // Маска не строится — область пропускается, но её выход будет: запись-
                // заглушка, иначе выход снимет запись внешней области.
                if !built && let Some(compose) = self.compose.as_mut() {
                    compose.open(Open::Nothing { depth });
                    compose.depth = depth + 1;
                }
                Ok(built)
            }
            _ => {
                compose.open(Open::Nothing { depth });
                compose.depth = depth + 1;
                Ok(true)
            }
        }
    }

    /// Выход из области.
    pub(crate) fn compose_leave(&mut self, scope: &Scope<'_>) -> Result<(), Error> {
        if matches!(scope, Scope::Page { .. }) {
            return Ok(());
        }
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let level = compose.level;
        // `BT` без `ET` до конца области: группа текста закрывается на её выходе.
        while compose.texts.last().is_some_and(|t| t.level >= level) {
            compose.close_text()?;
        }
        compose.level = level.saturating_sub(1);
        let open = match compose.opens.pop() {
            Some((at, open)) if at == level => open,
            other => {
                let at = other.map(|(at, _)| at);
                debug_assert!(false, "compositor: exit of level {level}, entry {at:?}");
                return Err(Error::Pdf(ifpdf_model::Error::new(
                    ifpdf_model::ErrorKind::Unsupported,
                    format!(
                        "compositor: exit from the area of level {level}, entry of level {at:?}"
                    ),
                )));
            }
        };
        match open {
            Open::Nothing { depth } => compose.lower(depth),
            Open::Group {
                depth,
                mask,
                convert,
                target,
            } => {
                compose.pop(mask, convert.as_ref())?;
                compose.lower(depth);
                self.set_target(target);
            }
            Open::Mask {
                depth,
                holder,
                alpha,
                transfer,
                target,
            } => {
                let built =
                    compose.with_stack(|stack, work| stack.pop_mask(alpha, &transfer, work))?;
                compose.spaces.pop();
                compose.purge();
                compose.masks.push(Built {
                    holder,
                    mask: Some(built),
                    set: depth,
                    used: None,
                    lost: false,
                });
                compose.depth = depth;
                self.set_target(target);
            }
        }
        Ok(())
    }

    /// Операторы `q`, `Q` — уровень для правила маски; `BT`, `ET` и операторы показа —
    /// записи текста своего уровня.
    pub(crate) fn compose_operator(&mut self, name: &[u8]) -> Result<(), Error> {
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let level = compose.level;
        match name {
            b"q" => compose.depth += 1,
            b"Q" => {
                let depth = compose.depth.saturating_sub(1);
                compose.lower(depth);
            }
            b"BT" => {
                if compose.text_at(level).is_none() {
                    compose.texts.push(TextLevel {
                        level,
                        group: None,
                        showing: false,
                        show: 0,
                        fresh: true,
                        tk: true,
                        co: false,
                        seen: std::collections::VecDeque::new(),
                        bytes: 0,
                    });
                }
            }
            b"ET" => {
                if compose.text_at(level).is_some() {
                    compose.close_text()?;
                    // Вложенный `ET` (глиф Type 3, форма) группу `TK` внешнего текста не
                    // снимает (§9.3.8: группа — весь внешний текстовый объект); gs её
                    // снимает и жалуется (замер шага 5б, `Т-вложенный-bt`).
                    if compose.texts.iter().any(|t| t.group.is_some()) {
                        compose.standard_note(NESTED_ET);
                    }
                }
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                if let Some(text) = compose.text_at(level) {
                    text.showing = false;
                    text.show = text.show.wrapping_add(1);
                    text.fresh = true;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Рисующий показ текста внутри `BT…ET` своего уровня (§10; ISO 32000-1 §9.3.8).
    /// Первый такой показ при `TK` true и режиме не Normal (Compatible,
    /// CompatibleOverprint), `ca` ≠ 1 (`CA` у обводки) или взятой маске состояния
    /// открывает неизолированную выбивающую группу на рамку родителя с альфой 1 и
    /// Normal; она закрывается на `ET`. Глифы — объекты в ней со своими `ca`, режимом и
    /// маской (§9.3.8: «Transparency parameters shall be applied to the glyphs
    /// individually»); при `TK` false группы нет. gs под маской кладёт показ в свою
    /// группу (`research/27` §7.2) — где выход иной, запись `pdf.by_standard`
    /// (`text_overlap`). `render` — `Tr`.
    pub(crate) fn compose_text_show(
        &mut self,
        state: &GState<'_>,
        render: u8,
    ) -> Result<(), Error> {
        let rollback = self.rollback;
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let level = compose.level;
        if compose.text_at(level).is_none() {
            return Ok(());
        }
        // 3 — невидимый, 7 — только обтравка: показ не рисует.
        let (fill, stroke) = match render {
            0 | 4 => (true, false),
            1 | 5 => (false, true),
            2 | 6 => (true, true),
            _ => return Ok(()),
        };
        let masked = match &state.soft_mask {
            Some(holder) => compose.take_mask(holder).is_some(),
            None => false,
        };
        let tk = state.text_knockout;
        let Some(text) = compose.texts.last_mut().filter(|t| t.level == level) else {
            return Ok(());
        };
        // Показ рисуется частями (глиф Type 3 — своей областью): начало показа — первая
        // часть после события оператора прошлого показа.
        if text.fresh {
            text.fresh = false;
            text.showing = masked;
            text.tk = tk;
            if masked && !tk {
                let freed = text.forget();
                compose.work.free(freed);
            }
        }
        if text.group.is_some() || !tk || rollback.no_text_group {
            return Ok(());
        }
        let mode = mode_of(&state.blend);
        let alpha =
            (fill && unit(state.alpha.fill) != 1.0) || (stroke && unit(state.alpha.stroke) != 1.0);
        if !alpha && !masked && matches!(mode, Mode::Normal | Mode::CompatibleOverprint) {
            return Ok(());
        }
        if self.glyph_collecting() {
            self.unmodeled_kind(GLYPH_GROUP.into());
        }
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let space = compose.top_space().cloned();
        let params = Params {
            isolated: false,
            knockout: true,
            alpha: FULL,
            mode: Mode::Normal,
        };
        let depth = compose.with_stack(|stack, work| {
            let frame = stack.top_frame();
            stack.push_group(frame, params, None, work)?;
            Ok(stack.depth())
        })?;
        compose.spaces.push(space);
        // gs: при `op` на этом показе группа `TK` — в `CompatibleOverprint` (О8,
        // `research/27` §21.2; флаг — `op` заливки при любом `Tr`).
        let co = state.overprint.fill && !compose.overprint_off();
        if let Some(text) = compose.text_at(level) {
            text.group = Some(depth);
            text.co = co;
            let freed = text.forget();
            compose.work.free(freed);
        }
        Ok(())
    }

    /// Группа страницы (§2.2, §6.6, §11; правило gs: любой словарь `/Group`).
    fn page_group(&mut self, group: Option<&Group>) -> Result<(), Error> {
        let Some(group) = group else {
            if let Some(compose) = self.compose.as_mut() {
                compose.start(None)?;
            }
            return Ok(());
        };
        let space = group.space.as_ref().or(group.color_space.as_ref());
        let resolved = match space {
            None => Ok(self.output_space()),
            Some(space) => self.group_space(space)?,
        };
        let space = match resolved {
            Ok(space) => self.group_within(space, None),
            Err(kind) => {
                if let Some(compose) = self.compose.as_mut() {
                    compose.unmodeled.push(format!("page group space: {kind}"));
                    compose.start(None)?;
                }
                return Ok(());
            }
        };
        let convert = if space.is_output() {
            None
        } else {
            // The page group is Relative: the initial value of the intent (ISO 32000-2 §8.4.1,
            // "Device-independent graphics state parameters"); brief S1-50, landing 3. Black
            // point compensation by the option (§11.4.7; landing 8).
            if let Some(converter) = self.converter.as_mut() {
                converter.set_black_point(ifpdf_content::BlackPoint::Default);
            }
            match self.buffer_convert(
                &space,
                &self.output_space(),
                ifpdf_color::Intent::RelativeColorimetric,
            )? {
                Ok(link) => Some(link),
                Err(kind) => {
                    if let Some(compose) = self.compose.as_mut() {
                        compose.unmodeled.push(format!("page group space: {kind}"));
                        compose.start(None)?;
                    }
                    return Ok(());
                }
            }
        };
        if let Some(compose) = self.compose.as_mut() {
            compose.start(Some((group.knockout, &space)))?;
            compose.page_convert = convert;
        }
        let target = self.top_target();
        self.set_target(target);
        Ok(())
    }

    /// Пространство оверпринта gs у изображения под своей `/SMask` (бриф S1-40, Р1; замер
    /// `docs/tasks/S1-40/method/case1_spaces_*`): DeviceGray, DeviceCMYK, Separation,
    /// DeviceN, ICCBased Gray и CMYK с профилем рецепта того же числа компонент (побайтно,
    /// как у групп), Indexed на Separation и DeviceN. Прочие — Р1а.
    fn gs_image_op_space(&mut self, space: &ColorSpace) -> Result<bool, Error> {
        Ok(match space {
            ColorSpace::DeviceGray
            | ColorSpace::DeviceCMYK
            | ColorSpace::Separation { .. }
            | ColorSpace::DeviceN { .. } => true,
            // `gray: KOnly` (S1-54 Ч1б): CalGray is read as DeviceGray.
            ColorSpace::CalGray(_) => self.gray_replaced(space)?,
            ColorSpace::Indexed { base, .. } => matches!(
                **base,
                ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. }
            ),
            ColorSpace::IccBased { n: n @ (1 | 4), .. } => {
                let device = if *n == 1 {
                    ColorSpace::DeviceGray
                } else {
                    ColorSpace::DeviceCMYK
                };
                // Правило gs: ICCBased Gray с байтами профиля серого — DeviceGray и в режиме
                // стандарта (бриф S1-50, Ц1 (3); замер S1-40 `case1_spaces_*`: `own-IG-op`).
                match (self.gs_group_space(space)?, self.gs_group_space(&device)?) {
                    (Ok(file), Ok(recipe)) => file.same(&recipe),
                    _ => false,
                }
            }
            _ => false,
        })
    }

    /// `gray: KOnly` (S1-54 Ч1б): the space is read as DeviceGray
    /// ([`ifpdf_color::Converter::gray_replaced`]); no converter — `false`.
    pub(crate) fn gray_replaced(&mut self, space: &ColorSpace) -> Result<bool, Error> {
        match self.converter.as_mut() {
            Some(converter) => Ok(converter.gray_replaced(space)?),
            None => Ok(false),
        }
    }

    fn gs_group_space(&mut self, space: &ColorSpace) -> Result<Result<GroupSpace, String>, Error> {
        let Some(converter) = self.converter.as_mut() else {
            return Ok(Err("colour conversion is removed".into()));
        };
        Ok(converter.gs_group_space(space)?.map_err(str::to_string))
    }

    /// The group space `space` under `parent` by ISO 32000-2 §11.7.2 (c) (S1-50 C10,
    /// [`ifpdf_color::Converter::group_within`]).
    fn group_within(&mut self, space: GroupSpace, parent: Option<&GroupSpace>) -> GroupSpace {
        match self.converter.as_mut() {
            Some(converter) => converter.group_within(space, parent),
            None => space,
        }
    }

    fn group_space(&mut self, space: &ColorSpace) -> Result<Result<GroupSpace, String>, Error> {
        let Some(converter) = self.converter.as_mut() else {
            return Ok(Err("colour conversion is removed".into()));
        };
        Ok(converter.group_space(space)?.map_err(str::to_string))
    }

    fn buffer_convert(
        &mut self,
        from: &GroupSpace,
        to: &GroupSpace,
        intent: ifpdf_color::Intent,
    ) -> Result<Result<BufferConvert, String>, Error> {
        let Some(converter) = self.converter.as_mut() else {
            return Ok(Err("colour conversion is removed".into()));
        };
        Ok(converter
            .buffer_convert(from, to, intent)?
            .map_err(str::to_string))
    }

    /// Открыть группу формы (§6.1): пространство — `/CS` изолированной группы. В мягкой
    /// маске — служебный профиль маски по числу компонент `/CS`, буфер при закрытии
    /// переводится в пространство родителя (серый маски или служебное пространство
    /// внешней группы; `research/27` §18.3 п. 5). `intent` — намерение перевода буфера в
    /// родителя (Ц4, ISO 32000-2 §11.6.6): состояния на `Do` группы, и в содержимом мягкой
    /// маски тоже (бриф S1-50, Ц4м). Буфер самой маски открывает не эта функция, и он не
    /// переводится: он серый маски (решение 2026-12-01, маска яркости без управления
    /// цветом).
    fn open_group(
        &mut self,
        group: &Group,
        frame: Rect,
        params: Params,
        mask: Option<usize>,
        depth: usize,
        intent: ifpdf_color::Intent,
    ) -> Result<(), Error> {
        let in_mask = self.compose.as_ref().is_some_and(Compose::in_mask);
        let parent = self.compose.as_ref().and_then(|c| c.top_space().cloned());
        let own = group.space.as_ref().or(group.color_space.as_ref());
        let mut space = parent.clone();
        let mut convert = None;
        // Буфер самой маски — серый маски.
        let parent_space = parent
            .clone()
            .or_else(|| in_mask.then(|| GroupSpace::mask(ifpdf_color::link::Model::Gray)));
        if params.isolated
            && let (Some(own), Some(parent)) = (own, parent_space.as_ref())
        {
            // Пространство группы — только при построенной связи буфера: иначе группа
            // остаётся в пространстве родителя, вид — `R10+` (ревью диффа шага 4, п. 5).
            let found = match self.group_space(own)? {
                Ok(found) => Ok(self.group_within(found, Some(parent))),
                Err(kind) => Err(kind),
            };
            match found {
                Ok(found) if found.same(parent) => {
                    if space.is_some() {
                        space = Some(found);
                    }
                }
                Ok(found) => match self.buffer_convert(&found, parent, intent)? {
                    Ok(link) => {
                        convert = Some(link);
                        space = Some(found);
                    }
                    Err(kind) => self.unmodeled_kind(format!("group space: {kind}")),
                },
                Err(kind) => self.unmodeled_kind(format!("group space: {kind}")),
            }
        }
        let target = self.top_target();
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let layout = space
            .as_ref()
            .filter(|_| convert.is_some() || params.isolated)
            .map(|s| Layout {
                process: s.channels() as u8,
                spots: if in_mask { 0 } else { compose.spots },
            });
        compose.with_stack(|stack, work| stack.push_group(frame, params, layout, work))?;
        compose.spaces.push(space);
        compose.open(Open::Group {
            depth,
            mask,
            convert,
            target,
        });
        let target = self.top_target();
        self.set_target(target);
        Ok(())
    }

    pub(crate) fn unmodeled_kind(&mut self, kind: String) {
        if let Some(compose) = self.compose.as_mut()
            && !compose.unmodeled.contains(&kind)
        {
            compose.unmodeled.push(kind);
        }
    }

    /// Построение мягкой маски при `gs` (§8.1, §8.2): `Ok(false)` — содержимое не
    /// исполняется (маска не строится).
    fn open_mask(
        &mut self,
        holder: &Arc<SoftMask>,
        matrix: [f64; 6],
        bbox: &ifpdf_model::Rect,
        clip: &Arc<Clip>,
        group: Option<&Group>,
        depth: usize,
    ) -> Result<bool, Error> {
        let Some(group) = group else {
            // Группа маски без `/Group`: gs маску игнорирует с ошибкой (§8.1) — Г.
            if let Some(compose) = self.compose.as_mut() {
                compose.repairs.push(
                    "soft mask group without /Group: gs ignores the mask (error in transparency XObject)"
                        .into(),
                );
            }
            return Ok(false);
        };
        let space = group.space.as_ref().or(group.color_space.as_ref());
        // Решение Ильи 2026-12-01 (`docs/DECISIONS.md`, «Маска яркости… без управления
        // цветом»; бриф S1-40, Р4): профиль `/CS` группы маски (ICCBased, CalGray, CalRGB,
        // Lab) не применяется, как у gs — маска строится путём «без `/CS`»: серый буфер,
        // цвета содержимого — служебными профилями маски по своей модели, `/BC` — формулой
        // PLRM по числу компонент `/CS` (замеры `docs/tasks/S1-40/method/case3_*`, S1-29 §5).
        // Отступление от §11.5.3 по слову Ильи: записи `pdf.by_standard` и правила режима gs
        // нет. Lab и ICCBased с данными Lab пространством смешения быть не могут (§11.3.4) —
        // читаем как gs с предупреждением (Р5).
        let lab = match (space, self.converter.as_mut()) {
            (Some(space), Some(converter)) => converter.lab_based(space)?,
            _ => false,
        };
        let alpha = holder.subtype.as_bytes() == b"Alpha";
        // `/TR`: 256 узлов у 8-битного стека, 257 — у 16-битного (§19.9).
        let sixteen = self.compose.as_ref().is_some_and(|c| c.sixteen);
        let transfer = match self.converter.as_mut() {
            Some(converter) if sixteen => converter
                .transfer16(holder.transfer.as_ref())?
                .map(|t| Transfer::D16(Box::new(t))),
            Some(converter) => converter
                .transfer(holder.transfer.as_ref())?
                .map(|t| Transfer::D8(Box::new(t))),
            None => None,
        };
        let Some(transfer) = transfer else {
            return Ok(false);
        };
        let backdrop = if alpha {
            None
        } else {
            self.backdrop(holder, space.map(|s| s.components()))
        };
        let area = self.area(clip)?;
        let outer = area.outer();
        let (width, height) = (self.width, self.height);
        let frame = device_rect(bbox, &matrix, width, height);
        let clip_rect = Rect::new(
            outer.x0.clamp(0, width as i32) as u32,
            outer.y0.clamp(0, height as i32) as u32,
            outer.x1.clamp(0, width as i32) as u32,
            outer.y1.clamp(0, height as i32) as u32,
        );
        let frame = frame.intersect(&clip_rect);
        let target = self.top_target();
        let Some(compose) = self.compose.as_mut() else {
            return Ok(false);
        };
        if lab {
            compose.reading_note(MASK_CS_LAB);
        }
        compose.with_stack(|stack, work| stack.push_mask(frame, backdrop, work))?;
        compose.spaces.push(None);
        compose.open(Open::Mask {
            depth,
            holder: Arc::downgrade(holder),
            alpha,
            transfer,
            target,
        });
        compose.depth = depth + 1;
        self.set_target(Target::MaskGray);
        Ok(true)
    }

    /// Серый фон GB из `/BC` (§8.2): только при `/CS` группы маски; компонент — меньшее
    /// из чисел `/BC` и `/CS`.
    fn backdrop(&self, holder: &SoftMask, components: Option<usize>) -> Option<f32> {
        let components = components?;
        let value = holder.backdrop.as_ref()?;
        let resolved = match value.object() {
            Some(Object::Ref(id)) => self.doc.value(*id).ok().flatten()?,
            _ => value.clone(),
        };
        let Some(Object::Array(items)) = resolved.object() else {
            return None;
        };
        let numbers: Vec<f32> = items
            .iter()
            .take(components)
            .map(|item| match item {
                Object::Int(n) => *n as f32,
                Object::Real(r) => r.gs().0,
                _ => 0.0,
            })
            .collect();
        ifpdf_blend::scene::gray_backdrop(&numbers)
    }

    /// Заливка отрезков `runs` текущим цветом `ink`/`mask` устройства в состоянии
    /// `state` (§4, §7.2, §9).
    pub(crate) fn compose_fill(&mut self, runs: &Runs, state: &GState<'_>) -> Result<(), Error> {
        self.compose_look(runs, &Look::of(state))
    }

    /// Заливка `runs` с видом `look` (у глифа Type 3 с кэшем — вид его первой заливки).
    pub(crate) fn compose_look(&mut self, runs: &Runs, look: &Look) -> Result<(), Error> {
        let opm1 = self.converter.as_ref().is_some_and(|c| c.opm1());
        self.compose_look_opm(runs, look, opm1)
    }

    /// Объект `runs` с видом `look` цветом `ink` устройства; `opm1` — действующий OPM 1
    /// его перевода. Временная группа объекта (маска; оверпринт при режиме не Normal,
    /// §9.3) у обводки с `ca` ≠ `CA` — запись [`STROKE_TEMP_CA`].
    fn compose_look_opm(&mut self, runs: &Runs, look: &Look, opm1: bool) -> Result<(), Error> {
        let state = look;
        let rollback = self.rollback;
        let double = std::mem::take(&mut self.double);
        // Режим gs (бриф S1-39, Р4): пиксели заливки, которые задевает больше одного отрезка
        // строки, по разу на лишний отрезок; вне режима gs и у частей `B`, обводки, текста —
        // пусто (там запись [`DOUBLE_PAINT`]).
        let twice = std::mem::take(&mut self.twice);
        // Рисующая операция процедуры глифа Type 3 без кэша (`d0`; ошибка gs О9).
        let glyph_d0 = self.in_glyph() && !self.glyph_collecting();
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        if runs.is_empty() {
            return Ok(());
        }
        if compose.stack.is_none() {
            compose.start(None)?;
        }
        compose.mask_state(state.masked_state);
        let in_mask = compose.in_mask();
        let layout = match compose.stack.as_ref() {
            Some(stack) => stack.top_layout(),
            None => Layout {
                process: 4,
                spots: compose.spots,
            },
        };
        let process = usize::from(layout.process);
        // Цвет — отсчёты буфера (8 бит — cv ≫ 8, 16 бит — cv; бриф S1-30, Р3):
        // процессные каналы цели, затем плашки.
        let spots = if in_mask { 0 } else { layout.spots };
        let values = &self.ink.values;
        let cv = values
            .iter()
            .take(process)
            .copied()
            .chain((0..spots).map(|i| values.get(4 + i).copied().unwrap_or(0)));
        fill_ink(
            (compose.sixteen, compose.eight),
            &mut compose.ink,
            &mut compose.ink16,
            cv,
        );
        let ca = unit(state.alpha);
        let (opacity, shape) = if state.is_shape { (1.0, ca) } else { (ca, 1.0) };
        let mut mode = state.mode;
        // Обводка текста в группе `TK`: gs берёт оверпринт по `op`, а не `OP` (ошибка О10,
        // `research/27` §21.2; ISO 32000-1 табл. 58).
        let mut overprint_flag = state.overprint;
        if state.stroke_ca.is_some() && state.fill_op != state.overprint && compose.in_text_group()
        {
            if compose.rules.gs_text_stroke_op {
                overprint_flag = state.fill_op;
            } else {
                compose.count_gs(9, runs);
            }
        }
        let op = overprint_flag && !compose.overprint_off();
        // Откат A3 (ОП): «любое процессное» пространство с `op` — без оверпринта.
        let op = op && !(rollback.process_no_overprint && !overprint_space(&state.space));
        // `/BM /CompatibleOverprint` без `op` (замер S1-20, правило 4).
        if mode == Mode::CompatibleOverprint && !op {
            if !compose.op_seen {
                return Ok(());
            }
            mode = Mode::Normal;
        }
        if op {
            compose.op_seen = true;
        }
        let plain = op && plain_mode(&state.space, mode);
        let plain = if plain && layout.spots > 0 {
            compose.standard_note(PLAIN_SPOTS);
            false
        } else {
            plain
        };
        let op = op && !plain;
        // Оверпринт (§9; по стандарту — табл. 149 для любого пространства, бриф S1-20,
        // «Стандарт против gs»): рисуемые — `Ink.drawn` S1-15.
        let overprint = if op {
            compose.drawn.clear();
            if process == 4 {
                compose
                    .drawn
                    .extend((0..4).map(|plane| self.ink.is_drawn(plane)));
            } else {
                let any = (0..4).any(|plane| self.ink.is_drawn(plane));
                compose.drawn.extend((0..process).map(|_| any));
            }
            compose
                .drawn
                .extend((0..layout.spots).map(|i| self.ink.is_drawn(4 + i)));
            if !compose.drawn.iter().any(|&d| d) {
                return Ok(());
            }
            Some(process == 4 && opm1)
        } else {
            None
        };
        // Набор рисуемых последнего нанесения (группа `TK` gs на `ET`, О8).
        compose.last_opm1 = overprint == Some(true);
        if overprint.is_some() {
            compose.last_drawn.clone_from(&compose.drawn);
        } else {
            compose.last_drawn.clear();
            compose.last_drawn.resize(process + layout.spots, true);
        }
        let mask = match &state.soft_mask {
            Some(holder) => compose.take_mask(holder),
            None => None,
        };
        if mask.is_some() {
            let work = compose.overlap_work(&[runs]);
            charge_work(&mut self.spent, &self.limits, work)?;
            compose.text_overlap(&[runs])?;
        }
        let inner = if overprint.is_some() {
            Mode::CompatibleOverprint
        } else {
            mode
        };
        let ink = std::mem::take(&mut compose.ink);
        let ink16 = std::mem::take(&mut compose.ink16);
        let drawn = std::mem::take(&mut compose.drawn);
        let ov = overprint.map(|opm1| Drawn {
            channels: &drawn,
            opm1,
            flat: true,
        });
        let sixteen = compose.sixteen;
        let result = if mask.is_some() || (ov.is_some() && mode != Mode::Normal) {
            let mut group = if rollback.mask_object_alpha {
                object_alpha(opacity, shape)
            } else {
                group_alpha(opacity, shape)
            };
            // Обводка во временной группе: по стандарту альфа `CA`, gs берёт `ca` (ошибка
            // О11, `research/27` §21.7; на 8 битах — запись S1-20 [`STROKE_TEMP_CA`]).
            if let Some(fill_alpha) = state.stroke_ca
                && unit(fill_alpha) != ca
            {
                let fill_ca = unit(fill_alpha);
                let gs_group = if state.is_shape {
                    group_alpha(1.0, fill_ca)
                } else {
                    group_alpha(fill_ca, 1.0)
                };
                if !sixteen {
                    compose.standard_note(STROKE_TEMP_CA);
                }
                if compose.rules.gs_stroke_ca {
                    group = gs_group;
                } else if sixteen && gs_group.d16 != group.d16 {
                    compose.count_gs(10, runs);
                }
            }
            let params = Params {
                isolated: mask.is_some() && mode != Mode::Normal,
                knockout: false,
                alpha: group,
                mode,
            };
            let frame = runs_rect(runs);
            let src = Source {
                ink: const_paint(sixteen, &ink, &ink16),
                alpha: FULL,
                shape: FULL,
                mode: inner,
                overprint: ov,
            };
            // Внутри временной группы gs наносит пиксель, задетый растром дважды, тоже
            // дважды (`research/27` §17.3): видно, если повтор меняет итог в группе —
            // режим не Normal (группа невыбивающая; ревью диффа шага 5в, п. 8). Режим gs
            // (бриф S1-39, Р4) наносит его ещё раз до закрытия группы, иначе — запись.
            let repeat = double > 0 && repeat_changes(src.alpha, src.shape, src.mode, sixteen);
            let again: &[(i32, i32)] = if repeat { &twice } else { &[] };
            if repeat && twice.is_empty() {
                compose.standard_note(DOUBLE_PAINT);
            }
            let space = compose.top_space().cloned();
            let pushed =
                compose.with_stack(|stack, work| stack.push_group(frame, params, None, work));
            match pushed {
                Ok(()) => {
                    compose.spaces.push(space);
                    compose
                        .mark_runs(runs, &src)
                        .and_then(|()| compose.mark_again(again, &src))
                        .and_then(|()| compose.pop(mask, None))
                }
                Err(error) => Err(error),
            }
        } else if glyph_d0 && ov.is_some() && compose.rules.gs_glyph_group {
            // О9 в режиме gs (`research/27` §21.2): вложенная группа — неизолированная,
            // невыбивающая, альфа `ca`, режим `CompatibleOverprint`, рамка пути; внутри
            // альфа 1.
            let alpha = group_alpha(opacity, shape);
            let src = Source {
                ink: const_paint(sixteen, &ink, &ink16),
                alpha: FULL,
                shape: FULL,
                mode: inner,
                overprint: ov,
            };
            let frame = runs_rect(runs);
            let space = compose.top_space().cloned();
            compose
                .with_stack(|stack, work| stack.push_glyph_group(frame, alpha, work))
                .and_then(|()| {
                    compose.spaces.push(space);
                    compose.mark_runs(runs, &src)
                })
                .and_then(|()| {
                    let drawn = Drawn {
                        channels: &drawn,
                        opm1: overprint == Some(true),
                        flat: true,
                    };
                    let popped = match compose.stack.as_mut() {
                        Some(stack) => stack
                            .pop_glyph_group(drawn, &mut compose.work)
                            .map_err(blend_error),
                        None => Ok(()),
                    };
                    compose.spaces.pop();
                    popped
                })
        } else {
            if glyph_d0 && ov.is_some() {
                compose.count_gs(8, runs);
            }
            let src = Source {
                ink: const_paint(sixteen, &ink, &ink16),
                alpha: object_alpha(opacity, shape),
                shape: object_alpha(1.0, shape),
                mode: inner,
                overprint: ov,
            };
            // Пиксель, закрашенный растром дважды, gs составляет дважды — там, где это
            // меняет итог (не в выбивающей группе: там второе нанесение — на тот же фон).
            // Режим gs (бриф S1-39, Р4) наносит его ещё раз, иначе — запись.
            let repeat = double > 0
                && repeat_changes(src.alpha, src.shape, src.mode, sixteen)
                && !compose.stack.as_ref().is_some_and(Blend::top_knockout);
            if repeat && twice.is_empty() {
                compose.standard_note(DOUBLE_PAINT);
            }
            let again: &[(i32, i32)] = if repeat { &twice } else { &[] };
            compose
                .mark_runs(runs, &src)
                .and_then(|()| compose.mark_again(again, &src))
        };
        compose.ink = ink;
        compose.ink16 = ink16;
        compose.drawn = drawn;
        result
    }

    /// Объект `part` с видом `look` своим цветом (`part.ink` на время нанесения).
    pub(crate) fn compose_part(&mut self, part: &mut Part, look: &Look) -> Result<(), Error> {
        self.double = part.double;
        std::mem::swap(&mut self.ink, &mut part.ink);
        let result = self.compose_look_opm(&part.runs, look, part.opm1);
        std::mem::swap(&mut self.ink, &mut part.ink);
        result
    }

    /// Режимы 2 и 6: группа оверпринта §11.7.4.4 (`op`, `OP`, `ca` = `CA` ≠ 1, без маски) —
    /// запись [`TEXT_OP_GROUP`].
    pub(crate) fn text_overprint_group(&mut self, state: &GState<'_>) {
        let (ca, sa) = (unit(state.alpha.fill), unit(state.alpha.stroke));
        if state.overprint.fill
            && state.overprint.stroke
            && ca == sa
            && ca != 1.0
            && state.soft_mask.is_none()
            && let Some(compose) = self.compose.as_mut()
            && !compose.overprint_off()
        {
            compose.standard_note(TEXT_OP_GROUP);
        }
    }

    /// Глифы показа в режимах 1, 2, 5, 6 перекрылись, итог по стандарту иной, чем у gs:
    /// запись [`TEXT_GLYPHS`].
    /// Узор-шейдинг рисовал вне рамки группы шейдинга gs (`research/27` §18.5): в группе
    /// шейдинга gs там не рисует — запись [`SHADING_PATTERN_GROUP`], под маской —
    /// [`PATTERN_MASK_CUT`]. В режиме gs отрезки уже обрезаны рамкой (бриф S1-39, Р3) —
    /// записи нет.
    pub(crate) fn compose_shading_cut(&mut self) {
        if let Some(compose) = self.compose.as_mut() {
            if compose.pattern_group {
                compose.standard_note(SHADING_PATTERN_GROUP);
            } else if compose.pattern_mask_cut {
                compose.standard_note(PATTERN_MASK_CUT);
            }
        }
    }

    pub(crate) fn text_glyphs_differ(&mut self) {
        if let Some(compose) = self.compose.as_mut() {
            compose.standard_note(TEXT_GLYPHS);
        }
    }

    /// Запись [`TEXT_GLYPHS`] на странице уже есть: сверять перекрытия глифов дальше не
    /// нужно (ревью диффа шага 5г, п. 1).
    pub(crate) fn text_glyphs_noted(&self) -> bool {
        self.compose
            .as_ref()
            .is_some_and(|c| c.standard.iter().any(|t| t == TEXT_GLYPHS))
    }

    /// Обводка `runs` цветом `ink` устройства (шаг 5в): один объект — объединение кусков
    /// (ISO 32000-1 §11.6.2; замер А1–А10: gs составляет перекрытия один раз), `CA`,
    /// флаг `OP`, режим и маска состояния; `/BM /CompatibleOverprint` — правило 4, как у
    /// заливки (замер К1–К12).
    pub(crate) fn compose_stroke(&mut self, runs: &Runs, state: &GState<'_>) -> Result<(), Error> {
        self.compose_look(runs, &Look::stroke(state))
    }

    /// Заливка и обводка одним оператором (`B`, `B*`, `b`, `b*`; шаг 5в), ISO 32000-1
    /// §11.7.4.4 — как gs (`measurements.md` «Шаг 5в»): при `ca` = `CA` = 1 и Normal —
    /// заливка, затем обводка; при `op` и `OP` и `ca` = `CA` — неизолированная
    /// невыбивающая группа с альфой ⌊65535·ca + ½⌋ ≫ 8 и режимом состояния, внутри альфа 1
    /// (оверпринт — `CompatibleOverprint` §9); иначе неизолированная выбивающая группа с
    /// альфой 1 и Normal, внутри свои альфы и режим. Рамка группы `frame` режет (замер
    /// Д1 против Д15) — её считает вызывающий ([`super::stroke::fill_stroke_frame`]).
    ///
    /// Под мягкой маской gs кладёт обе части во временную группу маски (§7.2) с альфой
    /// `ca`, внутри альфа 1 и тот же режим — правило выше с `ca` = `CA` = 1; рамка —
    /// нарисованное, без обрезки (Д16–Д18, Ж14, Ж28). При `ca` ≠ `CA` — по стандарту:
    /// выбивающая группа с маской, обводка с `CA` (gs берёт `ca`), `pdf.by_standard`.
    pub(crate) fn compose_fill_stroke(
        &mut self,
        fill: Part,
        stroke: Part,
        state: &GState<'_>,
        frame: Rect,
    ) -> Result<(), Error> {
        self.compose_fill_stroke_by(fill, stroke, state, frame, &mut |dev, part, look, _| {
            dev.compose_part(part, look)
        })
    }

    /// [`Device::compose_fill_stroke`] with the painter `paint` of a part (`true` — the
    /// stroke) and its inner look: a pattern part paints its pattern (brief S1-85, R1, R2).
    pub(crate) fn compose_fill_stroke_by<F>(
        &mut self,
        mut fill: Part,
        mut stroke: Part,
        state: &GState<'_>,
        frame: Rect,
        paint: &mut F,
    ) -> Result<(), Error>
    where
        F: FnMut(&mut Self, &mut Part, &Look, bool) -> Result<(), Error>,
    {
        // The paint that opened a group for its tiling stroke paints inside it (brief S1-85,
        // R3): a second object of that paint takes the open group's inner looks.
        if let Some(open) = self.fs_painting() {
            let (fill_look, stroke_look) = (open.fill.clone(), open.stroke.clone());
            paint(self, &mut fill, &fill_look, false)?;
            return paint(self, &mut stroke, &stroke_look, true);
        }
        // Рамка временной группы маски у gs — нарисованное, без обрезки (Д16–Д18).
        let drawn = match &state.soft_mask {
            Some(_) => cover(&runs_rect(&fill.runs), &runs_rect(&stroke.runs)),
            None => frame,
        };
        let mut spec = FsSpec::of(state, frame, drawn);
        spec.fill = fill.look.clone();
        spec.stroke = stroke.look.clone();
        // Text `Tr` 2, 6 whose tiling stroke paints at its cell (brief S1-85, R3): the group
        // also holds the stroke's area; it opens before the fill and stays open for the cell.
        if let Some(want) = self.fs_want.take() {
            let rect = runs_rect(&want);
            spec.frame = cover(&spec.frame, &rect);
            spec.drawn = cover(&spec.drawn, &rect);
            let Some(group) = self.fill_stroke_open(&spec, Some(&[&fill.runs, &want]))? else {
                return Ok(());
            };
            let (fill_look, stroke_look) = (group.fill.clone(), group.stroke.clone());
            self.fs_push(group, false, true);
            paint(self, &mut fill, &fill_look, false)?;
            return paint(self, &mut stroke, &stroke_look, true);
        }
        let Some(group) = self.fill_stroke_open(&spec, Some(&[&fill.runs, &stroke.runs]))? else {
            return Ok(());
        };
        paint(self, &mut fill, &group.fill, false)?;
        paint(self, &mut stroke, &group.stroke, true)?;
        self.fill_stroke_close(group)
    }

    /// Open the implicit group of `B`, `b`, `Tr` 2, 6 by `spec` (the rule of
    /// [`Device::compose_fill_stroke`]); its parts paint with the inner looks of the result,
    /// [`Device::fill_stroke_close`] closes it (brief S1-85, R1, R3). `overlap` — the parts
    /// to check against the glyphs of the show under a mask, `None` — checked later
    /// ([`Device::fill_stroke_overlap`]). `None` — no group and nothing to paint.
    pub(crate) fn fill_stroke_open(
        &mut self,
        spec: &FsSpec,
        overlap: Option<&[&Runs]>,
    ) -> Result<Option<FsGroup>, Error> {
        let rollback = self.rollback;
        let mode = spec.mode;
        if mode == Mode::CompatibleOverprint {
            self.unmodeled_kind(FILL_STROKE_COMPATIBLE.into());
            return Ok(None);
        }
        let (ca, sa) = (spec.ca, spec.sa);
        let Some(compose) = self.compose.as_mut() else {
            return Ok(None);
        };
        if compose.stack.is_none() {
            compose.start(None)?;
        }
        let op = spec.op && !compose.overprint_off();
        let mask = match &spec.mask {
            Some(holder) => compose.take_mask(holder),
            None => None,
        };
        let Some(index) = mask else {
            return self.fill_stroke_group(spec, ca, sa, op, None);
        };
        // Обе части — один объект под маской: с глифами показа сверяется каждая.
        if let Some(parts) = overlap {
            self.fill_stroke_overlap(parts)?;
        }
        if ca != sa {
            // По стандарту: рамку выбивающей группы стандарт не задаёт — нарисованное, как
            // у группы маски gs и у двойника (форма с `/K true` на рамке плитки).
            if let Some(compose) = self.compose.as_mut() {
                compose.standard_note(FILL_STROKE_MASK_CA);
            }
            let params = Params {
                isolated: false,
                knockout: true,
                alpha: FULL,
                mode: Mode::Normal,
            };
            self.object_group(spec.drawn, params)?;
            return Ok(Some(FsGroup {
                fill: spec.fill.inner(f64::from(ca), mode),
                stroke: spec.stroke.inner(f64::from(sa), mode),
                inner: false,
                outer: Some(index),
            }));
        }
        let (opacity, shape) = if spec.is_shape { (1.0, ca) } else { (ca, 1.0) };
        let params = Params {
            isolated: mode != Mode::Normal,
            knockout: false,
            alpha: if rollback.mask_object_alpha {
                object_alpha(opacity, shape)
            } else {
                group_alpha(opacity, shape)
            },
            mode,
        };
        self.object_group(spec.drawn, params)?;
        self.fill_stroke_group(spec, 1.0, 1.0, op, Some(index))
    }

    /// The parts `parts` of one object under a mask against the glyphs of the show
    /// ([`Device::fill_stroke_open`]).
    pub(crate) fn fill_stroke_overlap(&mut self, parts: &[&Runs]) -> Result<(), Error> {
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let work = compose.overlap_work(parts);
        charge_work(&mut self.spent, &self.limits, work)?;
        compose.text_overlap(parts)
    }

    /// Close the group of [`Device::fill_stroke_open`].
    pub(crate) fn fill_stroke_close(&mut self, group: FsGroup) -> Result<(), Error> {
        if group.inner {
            self.object_group_end(None)?;
        }
        match group.outer {
            Some(index) => self.object_group_end(Some(index)),
            None => Ok(()),
        }
    }

    /// Rule §11.7.4.4 without a mask (`compose_fill_stroke`): the alphas `ca`, `sa`, the blend
    /// mode, both overprint flags `op`, the implicit group frame `spec.frame`; `outer` — the
    /// mask of the open temporary group.
    fn fill_stroke_group(
        &mut self,
        spec: &FsSpec,
        ca: f32,
        sa: f32,
        op: bool,
        outer: Option<usize>,
    ) -> Result<Option<FsGroup>, Error> {
        let mode = spec.mode;
        if ca == 1.0 && sa == 1.0 && mode == Mode::Normal {
            // Без группы: состояние «после маски» — как у объекта.
            let direct = |look: &Look| Look {
                masked_state: look.masked_state,
                ..look.inner(1.0, mode)
            };
            return Ok(Some(FsGroup {
                fill: direct(&spec.fill),
                stroke: direct(&spec.stroke),
                inner: false,
                outer,
            }));
        }
        let shape = spec.fill.is_shape;
        let (fill_look, stroke_look, params) = if op && ca == sa {
            let (opacity, shape) = if shape { (1.0, ca) } else { (ca, 1.0) };
            (
                spec.fill.inner(1.0, Mode::Normal),
                spec.stroke.inner(1.0, Mode::Normal),
                Params {
                    isolated: false,
                    knockout: false,
                    alpha: group_alpha(opacity, shape),
                    mode,
                },
            )
        } else {
            (
                spec.fill.inner(f64::from(ca), mode),
                spec.stroke.inner(f64::from(sa), mode),
                Params {
                    isolated: false,
                    knockout: true,
                    alpha: FULL,
                    mode: Mode::Normal,
                },
            )
        };
        self.object_group(spec.frame, params)?;
        Ok(Some(FsGroup {
            fill: fill_look,
            stroke: stroke_look,
            inner: true,
            outer,
        }))
    }

    /// Открыть неявную группу объекта на рамке `frame` (в пространстве верхнего буфера).
    fn object_group(&mut self, frame: Rect, params: Params) -> Result<(), Error> {
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let space = compose.top_space().cloned();
        compose.with_stack(|stack, work| stack.push_group(frame, params, None, work))?;
        compose.spaces.push(space);
        Ok(())
    }

    /// Закрыть неявную группу объекта с маской `mask` (индекс построенной).
    fn object_group_end(&mut self, mask: Option<usize>) -> Result<(), Error> {
        match self.compose.as_mut() {
            Some(compose) => compose.pop(mask, None),
            None => Ok(()),
        }
    }

    /// Верхний буфер — серый маски (изображения там подгоняются к сетке, `research/24`
    /// §2.7).
    pub(crate) fn compose_in_mask(&self) -> bool {
        self.compose.as_ref().is_some_and(Compose::in_mask)
    }

    /// Изображение рисуется под мягкой маской: своей, состояния или группы, в которой
    /// оно лежит (замер шага 5: там gs подгоняет изображения к сетке, `measurements.md`).
    pub(crate) fn compose_masked(&self) -> bool {
        self.compose.as_ref().is_some_and(|c| {
            matches!(
                c.object.as_ref().map(|o| &o.close),
                Some(Close::Own(_) | Close::Group(Some(_)))
            ) || c
                .opens
                .iter()
                .any(|(_, o)| matches!(o, Open::Group { mask: Some(_), .. }))
        })
    }

    /// Рамка изображения: единичный квадрат × CTM (⌊⌋/⌈⌉, с запасом в пиксель) ∩ видимое.
    pub(crate) fn image_frame(&self, ctm: &[f64; 6], visible: PixelRect) -> Rect {
        let unit = ifpdf_model::Rect {
            left: 0.0,
            bottom: 0.0,
            right: 1.0,
            top: 1.0,
        };
        let r = device_rect(&unit, ctm, self.width, self.height);
        let grow = Rect::new(
            r.x0.saturating_sub(1),
            r.y0.saturating_sub(1),
            (r.x1 + 1).min(self.width),
            (r.y1 + 1).min(self.height),
        );
        let u = |v: i32, hi: u32| v.clamp(0, hi as i32) as u32;
        grow.intersect(&Rect::new(
            u(visible.x0, self.width),
            u(visible.y0, self.height),
            u(visible.x1, self.width),
            u(visible.y1, self.height),
        ))
    }

    /// Начать изображение в компоновщике (§7.2, §7.3, §8.6, §9): альфа, режим и
    /// оверпринт — как у заливки (`ca`, `/BM`, `op`); `space` — пространство изображения
    /// (у трафарета — заливки), `opm1` — действующий OPM 1 (у изображения — нет, S1-15).
    /// Под маской состояния — изолированная группа на рамку `frame` (§7.2); со своей
    /// маской `own` — изолированная группа с ней, маска состояния не действует (§8.6).
    /// `false` — рисовать нечего.
    /// `intent` — `/Intent` изображения: им буфер группы изображения с `/Matte` переводится
    /// в родителя (Ц4; бриф S1-50, посадка 3).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compose_image_begin(
        &mut self,
        state: &GState<'_>,
        space: &ColorSpace,
        opm1: bool,
        frame: Rect,
        own: Option<OwnMask>,
        image_mask: bool,
        intent: ifpdf_color::Intent,
    ) -> Result<bool, Error> {
        let rollback = self.rollback;
        // Пространство оверпринта gs у изображения под своей маской (бриф S1-40, Р1).
        let gs_space = own.is_some()
            && state.overprint.fill
            && self.compose.is_some()
            && self.gs_image_op_space(space)?;
        // Трафарет с OPM 1 (`opm1` — только у трафарета): нерисуемые процессные каналы
        // цвета заливки (бриф S1-40, Р2 — без перестройки, только если рисуются все).
        let fill_all = !opm1 || (0..4).all(|plane| self.ink.is_drawn(plane));
        let Some(compose) = self.compose.as_mut() else {
            return Ok(false);
        };
        if compose.stack.is_none() {
            compose.start(None)?;
        }
        // Неявная группа у изображения под маской состояния — по коду gs только на странице
        // с оверпринтом (`research/27` §21.6 п. 1; не замерялось): признак — рисовался `op`.
        compose.mask_state(state.soft_mask.is_some() && compose.op_seen);
        let in_mask = compose.in_mask();
        let layout = match compose.stack.as_ref() {
            Some(stack) => stack.top_layout(),
            None => Layout {
                process: 4,
                spots: compose.spots,
            },
        };
        let ca = unit(state.alpha.fill);
        let (opacity, shape) = if state.alpha.is_shape {
            (1.0, ca)
        } else {
            (ca, 1.0)
        };
        let mut mode = mode_of(&state.blend);
        let op = state.overprint.fill && !compose.overprint_off();
        let op = op && !(rollback.process_no_overprint && !overprint_space(space));
        let release = |compose: &mut Compose, own: Option<OwnMask>| {
            if let Some(own) = own {
                own.mask.release(&mut compose.work);
            }
        };
        if mode == Mode::CompatibleOverprint && !op {
            if !compose.op_seen {
                release(compose, own);
                return Ok(false);
            }
            mode = Mode::Normal;
        }
        if op {
            compose.op_seen = true;
        }
        // Своя маска заменяет маску состояния, та остаётся следующим объектам (ISO 32000-1,
        // табл. 89, `SMask`). gs следующие объекты того же состояния маскирует маской
        // изображения: запись `pdf.by_standard` — когда такой объект возьмёт маску.
        // `/Mask` изображения (потоком или ключом) тоже отменяет маску состояния (ISO
        // 32000-1 §11.6.4.3: «Either form of mask in the image dictionary shall override
        // the current soft mask in the graphics state»); gs её применяет. Маска при этом
        // считается взятой, как у gs (правило `q`/`Q` следующих объектов).
        let mask = match (&own, &state.soft_mask) {
            (None, Some(holder)) => {
                let taken = compose.take_mask(holder);
                if image_mask && taken.is_some() {
                    compose.standard_note(MASK_OVER_STATE);
                    None
                } else {
                    taken
                }
            }
            (Some(_), Some(holder)) => {
                compose.after_own_push(holder);
                None
            }
            _ => None,
        };
        let mut op = op;
        let mut image = None;
        if op && (own.is_some() || mask.is_some()) {
            // Изображение или трафарет с `op` под маской (бриф S1-40) — до `plain_mode`
            // (Ж6): `PLAIN_SPOTS` таким объектам не пишется. По стандарту — элементарный
            // объект с оверпринтом (ISO 32000-1 §11.6.4.3, §11.7.4.3): набор рисуемых по
            // табл. 149, группа закрывается по нему (Р1); режим не Normal — неявная
            // неизолированная группа (Р2). Режим gs — правила замера `method/case1_*`.
            let gs = compose.gs_mode;
            let (mut gs_co, mut state_note) = (false, false);
            if own.is_some() && gs_space {
                // Р1, Р2: пространство оверпринта gs; режим не Normal gs не применяет.
                gs_co = true;
                if !matches!(mode, Mode::Normal | Mode::CompatibleOverprint) {
                    compose.standard_note(IMAGE_SMASK_OP_MODE);
                    if gs && !rollback.image_smask_op_mode_kept {
                        mode = Mode::Normal;
                    }
                }
            } else if own.is_some() {
                // Р1а: вне пространства оверпринта gs `op` у gs теряется.
                if layout.spots > 0 {
                    compose.standard_note(IMAGE_SMASK_OP_SPACE);
                }
                if gs && !rollback.image_smask_op_space_kept {
                    op = false;
                }
            } else {
                // Р3: под маской состояния `op` у gs теряется (запись — по набору рисуемых).
                state_note = true;
                if gs && !rollback.image_state_mask_op_kept {
                    op = false;
                }
            }
            let normal = matches!(mode, Mode::Normal | Mode::CompatibleOverprint);
            // Р2 по стандарту без перестройки, когда рисуются все каналы слоя (процессный
            // объект на странице без плашек): изолированная группа с режимом даёт то же.
            let all = layout.spots == 0 && process_space(space) && fill_all;
            let outer = op && !normal && !all;
            image = Some(ImageOp {
                seen: Vec::new(),
                parent: layout,
                opm1: opm1 && layout.process == 4,
                close: op && (normal || outer),
                gs_co,
                outer,
                state_note,
            });
        } else {
            let plain = op && plain_mode(space, mode);
            let plain = if plain && layout.spots > 0 {
                compose.standard_note(PLAIN_SPOTS);
                false
            } else {
                plain
            };
            op = op && !plain;
        }
        let overprint = op.then_some(opm1 && layout.process == 4);
        let inner = if overprint.is_some() {
            Mode::CompatibleOverprint
        } else {
            mode
        };
        let group_alpha = if rollback.mask_object_alpha {
            object_alpha(opacity, shape)
        } else {
            group_alpha(opacity, shape)
        };
        let outer = image.as_ref().is_some_and(|i| i.outer);
        // `/Matte` в содержимом мягкой маски: буфер — серый маски, а `/Matte` — в
        // пространстве изображения; правила нет (ревью диффа шага 5а, п. 5).
        if in_mask && own.as_ref().is_some_and(|o| o.matte.is_some()) {
            if let Some(compose) = self.compose.as_mut() {
                release(compose, own);
            }
            self.unmodeled_kind(
                "/Matte of the own mask of an image in the content of a soft mask".into(),
            );
            return Ok(false);
        }
        // `/Matte` — в пространстве изображения (замер шага 5, `measurements.md`): группа
        // изображения в его пространстве, перевод в родителя при составлении.
        let parent = self.compose.as_ref().and_then(|c| c.top_space().cloned());
        let mut own_space = None;
        let mut convert = None;
        let mut failed = None;
        if let Some(o) = &own
            && o.matte.is_some()
            && !in_mask
            && let Some(parent) = &parent
        {
            let device = matches!(
                space,
                ColorSpace::DeviceGray
                    | ColorSpace::DeviceRGB
                    | ColorSpace::DeviceCMYK
                    | ColorSpace::IccBased { .. }
            ) || self.gray_replaced(space)?;
            let found = if device {
                let found = match self.group_space(space)? {
                    Ok(found) => Ok(self.group_within(found, Some(parent))),
                    Err(kind) => Err(kind),
                };
                match found {
                    Ok(found) if found.same(parent) => Ok((found, None)),
                    Ok(found) => match self.buffer_convert(&found, parent, intent)? {
                        Ok(link) => Ok((found, Some(link))),
                        Err(kind) => Err(format!("/Matte: conversion of the image group: {kind}")),
                    },
                    Err(kind) => Err(format!("/Matte: image space: {kind}")),
                }
            } else {
                Err(
                    "/Matte of an image not in DeviceGray, DeviceRGB, DeviceCMYK (not measured)"
                        .to_string(),
                )
            };
            match found {
                Ok((found, link)) => {
                    own_space = Some(found);
                    convert = link;
                }
                Err(kind) => failed = Some(kind),
            }
        }
        if let Some(kind) = failed {
            if let Some(compose) = self.compose.as_mut() {
                release(compose, own);
            }
            self.unmodeled_kind(kind);
            return Ok(false);
        }
        let target = self.top_target();
        let Some(compose) = self.compose.as_mut() else {
            return Ok(false);
        };
        let group = |isolated: bool| Params {
            isolated,
            knockout: false,
            alpha: group_alpha,
            mode,
        };
        // Р2 по стандарту (бриф S1-40): внешняя неизолированная невыбивающая группа с режимом
        // и `ca`; внутри — группа изображения с маской, Normal, альфа 1.
        let image_group = Params {
            isolated: true,
            knockout: false,
            alpha: FULL,
            mode: Mode::Normal,
        };
        if outer {
            let space = compose.top_space().cloned();
            let pushed =
                compose.with_stack(|stack, work| stack.push_group(frame, group(false), None, work));
            if let Err(error) = pushed {
                if let Some(own) = own {
                    own.mask.release(&mut compose.work);
                }
                return Err(error);
            }
            compose.spaces.push(space);
        }
        let group = |isolated: bool| if outer { image_group } else { group(isolated) };
        let layout = own_space.as_ref().map(|s| Layout {
            process: s.channels() as u8,
            spots: compose.spots,
        });
        let (params, close) = match (own, mask) {
            (Some(own), _) => (
                Some(group(true)),
                Close::Own(Own {
                    mask: own.mask,
                    matte: own.matte,
                    convert,
                    target: target.clone(),
                }),
            ),
            (None, Some(index)) => (Some(group(true)), Close::Group(Some(index))),
            (None, None) if overprint.is_some() && mode != Mode::Normal => {
                (Some(group(false)), Close::Group(None))
            }
            (None, None) => (None, Close::Nothing),
        };
        let marking = match params {
            Some(params) => {
                let space = own_space.clone().or_else(|| compose.top_space().cloned());
                let pushed =
                    compose.with_stack(|stack, work| stack.push_group(frame, params, layout, work));
                if let Err(error) = pushed {
                    if let Close::Own(own) = close {
                        own.mask.release(&mut compose.work);
                    }
                    return Err(error);
                }
                compose.spaces.push(space);
                Marking {
                    alpha: FULL,
                    shape: FULL,
                    mode: inner,
                    overprint,
                    close,
                    image,
                    cut: None,
                }
            }
            None => Marking {
                alpha: object_alpha(opacity, shape),
                shape: object_alpha(1.0, shape),
                mode: inner,
                overprint,
                close,
                image,
                cut: None,
            },
        };
        compose.object = Some(marking);
        if own_space.is_some() {
            let target = self.top_target();
            self.set_target(target);
        }
        Ok(true)
    }

    /// Отрезок [x0, x1) строки y изображения: значения плоскостей `values` (16 бит) и
    /// рисуемые плоскости `drawn` (у оверпринта — набор §9.2).
    pub(crate) fn compose_image_span(
        &mut self,
        y: i32,
        x0: i32,
        x1: i32,
        values: &[u16],
        drawn: &[bool],
    ) -> Result<(), Error> {
        match self.compose.as_mut() {
            Some(compose) => compose.object_span(y, x0, x1, SpanInk::Planes(values), drawn),
            None => Ok(()),
        }
    }

    /// Закончить изображение: закрыть временную группу или группу своей маски.
    pub(crate) fn compose_image_end(&mut self) -> Result<(), Error> {
        let Some(compose) = self.compose.as_mut() else {
            return Ok(());
        };
        let Some(marking) = compose.object.take() else {
            return Ok(());
        };
        // Бриф S1-40: набор рисуемых не все каналы — запись Р3 и закрытие по Р1.
        let drawn = marking.image.as_ref().and_then(ImageOp::drawn);
        if drawn.is_some() && marking.image.as_ref().is_some_and(|i| i.state_note) {
            compose.standard_note(IMAGE_STATE_MASK_OP);
        }
        let co = match (&marking.image, drawn) {
            (Some(image), Some(drawn)) if image.close => Some((drawn, image.gs_co)),
            _ => None,
        };
        let outer = marking.image.as_ref().is_some_and(|i| i.outer);
        let state_mask = matches!(marking.close, Close::Group(Some(_)));
        let result = match (marking.close, co) {
            (Close::Nothing, _) => Ok(()),
            (Close::Group(mask), Some(co)) => compose.pop_image(mask, None, co),
            (Close::Group(mask), None) => compose.pop(mask, None),
            (Close::Own(own), co) => {
                let result = match co {
                    Some(co) => {
                        let result = compose.pop_image(None, Some(&own), co);
                        own.mask.release(&mut compose.work);
                        result
                    }
                    None => compose.pop_own(own.mask, own.matte.as_deref(), own.convert.as_ref()),
                };
                self.set_target(own.target);
                result
            }
        };
        // Р2 по стандарту: внешняя группа с режимом; после маски состояния её родитель —
        // «после маски», как после [`Compose::pop`] группы с маской.
        match self.compose.as_mut() {
            Some(compose) if outer => result.and_then(|()| {
                compose.pop(None, None)?;
                if state_mask {
                    compose.mask_state(true);
                }
                Ok(())
            }),
            _ => result,
        }
    }

    /// Начать шейдинг в компоновщике (`research/27` §7.2, §7.4, §9.1): альфа `ca`, режим,
    /// оверпринт `op` с OPM 0 (`research/26` §10.3; ISO 32000-1 §8.6.7) по пространству
    /// шейдинга `space`; `any_drawn` — набор рисуемых не пуст. Временная группа на
    /// прямоугольник заливки `r` (`research/26` §3.2):
    /// - под маской состояния — группа маски (изолированная при режиме не Normal, альфа
    ///   `ca` как у группы); внутри — альфа 1, режим, если он идемпотентен для шейдинга,
    ///   иначе Normal в выбивающей группе;
    /// - `op` при режиме не Normal — невыбивающая группа с режимом (§9.1);
    /// - `ca` ≠ 1 или режим не идемпотентен — неизолированная выбивающая группа с `ca` и
    ///   режимом (§7.4): перекрытие полос не копит альфу;
    /// - иначе — прямо, режимом состояния.
    ///
    /// Внутри группы — альфа 1, Normal или CompatibleOverprint (`op`). `pattern` —
    /// заливка узором-шейдингом: в группе шейдинга gs теряет оверпринт (`research/27`
    /// §18.4 п. 2) — запись [`SHADING_PATTERN_GROUP`] сразу; рамку группы `frame_gs`
    /// (§18.5) решает [`Device::compose_shading_cut`]. В режиме gs (бриф S1-39, Р2, Р3)
    /// оверпринт теряется, а рамка режет отрезки. `false` — рисовать нечего.
    ///
    /// `stroke` — узор красит область обводки (пути или текста; бриф S1-73 П2, Т4): тот
    /// же объект с альфой `CA` и флагом `OP` вместо `ca` и `op`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compose_shading_begin(
        &mut self,
        state: &GState<'_>,
        space: &ColorSpace,
        r: PixelRect,
        pattern: bool,
        frame_gs: Option<PixelRect>,
        any_drawn: bool,
        stroke: bool,
    ) -> Result<bool, Error> {
        let rollback = self.rollback;
        let gs = self.gs_mode();
        let u = |v: i32| v.max(0) as u32;
        let frame = Rect::new(u(r.x0), u(r.y0), u(r.x1), u(r.y1));
        let Some(compose) = self.compose.as_mut() else {
            return Ok(false);
        };
        if compose.stack.is_none() {
            compose.start(None)?;
        }
        // `sh` под маской состояния — неявная группа, как у заливки (`research/27` §21.6
        // п. 1, по коду; не замерялось).
        compose.mask_state(state.soft_mask.is_some());
        let layout = match compose.stack.as_ref() {
            Some(stack) => stack.top_layout(),
            None => Layout {
                process: 4,
                spots: compose.spots,
            },
        };
        let (ca, op) = if stroke {
            (unit(state.alpha.stroke), state.overprint.stroke)
        } else {
            (unit(state.alpha.fill), state.overprint.fill)
        };
        let (opacity, shape) = if state.alpha.is_shape {
            (1.0, ca)
        } else {
            (ca, 1.0)
        };
        let blend = mode_of(&state.blend);
        let mut mode = blend;
        let op = op && !compose.overprint_off();
        let op = op && !(rollback.process_no_overprint && !overprint_space(space));
        if mode == Mode::CompatibleOverprint && !op {
            if !compose.op_seen {
                return Ok(false);
            }
            mode = Mode::Normal;
        }
        if op {
            compose.op_seen = true;
        }
        // Режим gs (бриф S1-39, Р2): заливка узором-шейдингом в группе шейдинга без маски
        // (`ca` ≠ 1 или режим, не идемпотентный для шейдинга) теряет `op` — внутри группы
        // Normal, группа составляется режимом состояния по всем каналам (`research/27`
        // §18.4 пп. 1–2). `/BM /CompatibleOverprint` — вне правила (§7.4 против §18.5 —
        // вопрос описателю). Под маской `op` не теряется (замер `method/brief_mask.py`).
        let op = op
            && !(gs
                && !rollback.gs_pattern_keeps_op
                && pattern
                && state.soft_mask.is_none()
                && blend != Mode::CompatibleOverprint
                && (ca != 1.0 || !shading_idempotent(mode)));
        let plain = op && plain_mode(space, mode);
        let plain = if plain && layout.spots > 0 {
            compose.standard_note(PLAIN_SPOTS);
            false
        } else {
            plain
        };
        let op = op && !plain;
        if op && !any_drawn {
            return Ok(false);
        }
        let overprint = op.then_some(false);
        let mask = match &state.soft_mask {
            Some(holder) => compose.take_mask(holder),
            None => None,
        };
        let alpha = if rollback.mask_object_alpha {
            object_alpha(opacity, shape)
        } else {
            group_alpha(opacity, shape)
        };
        let idempotent = shading_idempotent(mode);
        // Группа шейдинга §7.4 (вне маски): у узора — запись «по стандарту».
        let shading_group = mask.is_none() && (ca != 1.0 || !idempotent);
        if pattern && shading_group && overprint.is_some() {
            compose.standard_note(SHADING_PATTERN_GROUP);
        }
        // Рамка группы шейдинга gs у заливки узором (`research/27` §18.5; замеры
        // `method/brief_mask.py`, `brief_mask2.py`): группа шейдинга открывается — без маски
        // она же, под маской (там `ca` = 1, §17.1) — при режиме, не идемпотентном для
        // шейдинга; `/BM /CompatibleOverprint` — вне правила, как в Р2. Режим gs (бриф
        // S1-39, Р3) режет отрезки рамкой; режим стандарта — запись, если шейдинг рисовал
        // вне неё ([`Device::compose_shading_cut`]).
        let pattern_frame = pattern
            && blend != Mode::CompatibleOverprint
            && if mask.is_some() {
                !idempotent
            } else {
                shading_group
            };
        let cut = (gs && !rollback.gs_pattern_uncut && pattern_frame)
            .then_some(frame_gs)
            .flatten();
        compose.pattern_group = pattern && shading_group && cut.is_none();
        compose.pattern_mask_cut = pattern_frame && mask.is_some() && cut.is_none();
        let inner = if overprint.is_some() {
            Mode::CompatibleOverprint
        } else {
            Mode::Normal
        };
        let params = if mask.is_some() {
            Some((
                Params {
                    isolated: mode != Mode::Normal,
                    knockout: !idempotent,
                    alpha,
                    mode,
                },
                if overprint.is_none() && idempotent {
                    mode
                } else {
                    inner
                },
            ))
        } else if overprint.is_some() && mode != Mode::Normal {
            Some((
                Params {
                    isolated: false,
                    knockout: false,
                    alpha,
                    mode,
                },
                inner,
            ))
        } else if shading_group {
            Some((
                Params {
                    isolated: false,
                    knockout: true,
                    alpha,
                    mode,
                },
                inner,
            ))
        } else {
            None
        };
        let marking = match params {
            Some((params, inner)) => {
                let space = compose.top_space().cloned();
                compose.with_stack(|stack, work| stack.push_group(frame, params, None, work))?;
                compose.spaces.push(space);
                Marking {
                    alpha: FULL,
                    shape: FULL,
                    mode: inner,
                    overprint,
                    close: Close::Group(mask),
                    image: None,
                    cut,
                }
            }
            None => Marking {
                alpha: object_alpha(opacity, shape),
                shape: object_alpha(1.0, shape),
                mode: if overprint.is_some() {
                    Mode::CompatibleOverprint
                } else {
                    mode
                },
                overprint,
                close: Close::Nothing,
                image: None,
                cut,
            },
        };
        compose.object = Some(marking);
        Ok(true)
    }

    /// Начать построение своей маски изображения (§8.6): Luminosity с чёрным фоном в
    /// рамке `frame`, содержимое — серым маски (`MaskGray`), альфа 1, Normal, без
    /// оверпринта. Итог — цель до маски (для [`Device::compose_smask_end`]).
    pub(crate) fn compose_smask_begin(&mut self, frame: Rect) -> Result<Target, Error> {
        let target = self.top_target();
        let Some(compose) = self.compose.as_mut() else {
            return Ok(target);
        };
        compose.with_stack(|stack, work| stack.push_mask(frame, None, work))?;
        compose.spaces.push(None);
        compose.object = Some(Marking {
            alpha: FULL,
            shape: FULL,
            mode: Mode::Normal,
            overprint: None,
            close: Close::Nothing,
            image: None,
            cut: None,
        });
        self.set_target(Target::MaskGray);
        Ok(target)
    }

    /// Закончить построение своей маски: готовая маска (тождественный `/TR`).
    pub(crate) fn compose_smask_end(&mut self, target: Target) -> Result<Option<Mask>, Error> {
        self.set_target(target);
        let Some(compose) = self.compose.as_mut() else {
            return Ok(None);
        };
        compose.object = None;
        let mask = compose.with_stack(|stack, work| {
            let identity = stack.identity();
            stack.pop_mask(false, &identity, work)
        })?;
        compose.spaces.pop();
        Ok(Some(mask))
    }

    /// Вид без модели (`R10+`) из рисовальщика.
    pub(crate) fn compose_unmodeled(&mut self, kind: &str) {
        self.unmodeled_kind(kind.to_string());
    }

    /// Открыть группу плиток (бриф S1-49, посадка 3, правило 2): неизолированная
    /// невыбивающая группа с параметрами `paint` в рамке `frame` (пиксели); маска —
    /// маска состояния по правилу `q`/`Q`. Без компоновщика — `None`.
    pub(crate) fn tiles_group_open(
        &mut self,
        frame: &PixelRect,
        paint: &TilesPaint,
    ) -> Result<Option<TilesGroup>, Error> {
        let target = self.top_target();
        let (width, height) = (self.width, self.height);
        let Some(compose) = self.compose.as_mut() else {
            return Ok(None);
        };
        let mask = match &paint.mask {
            Some(holder) => compose.take_mask(holder),
            None => None,
        };
        let rect = Rect::new(
            frame.x0.clamp(0, width as i32) as u32,
            frame.y0.clamp(0, height as i32) as u32,
            frame.x1.clamp(0, width as i32) as u32,
            frame.y1.clamp(0, height as i32) as u32,
        );
        let params = paint.params;
        let space = compose.top_space().cloned();
        compose.with_stack(|stack, work| stack.push_group(rect, params, None, work))?;
        compose.spaces.push(space);
        let inner = self.top_target();
        self.set_target(inner);
        Ok(Some(TilesGroup { mask, target }))
    }

    /// Закрыть группу плиток [`Device::tiles_group_open`].
    pub(crate) fn tiles_group_close(&mut self, group: TilesGroup) -> Result<(), Error> {
        if let Some(compose) = self.compose.as_mut() {
            compose.pop(group.mask, None)?;
        }
        self.set_target(group.target);
        Ok(())
    }
}

/// Как составить плитки одной области рисования узором-плиткой под компоновщиком (бриф
/// S1-49, посадка 3, правило 2 и записи посадки): параметры состояния в момент рисования.
#[derive(Clone)]
pub(crate) struct TilesPaint {
    /// Группа: неизолированная, невыбивающая; альфа — `ca` (заливка) или `CA` (обводка),
    /// режим `/BM`.
    params: Params,
    /// `ca` или `CA` рисования.
    pub(crate) alpha: f32,
    /// `ca`, `CA` состояния (правило режима gs: начальные у ячейки).
    pub(crate) state_alpha: (f64, f64),
    pub(crate) mask: Option<Arc<SoftMask>>,
    pub(crate) normal: bool,
    /// Заливка и обводка одним оператором под прозрачностью — неявная группа §11.7.4.4.
    pub(crate) grouped: bool,
}

impl TilesPaint {
    /// Параметры рисования узором в состоянии `state`: заливка или обводка (`stroke`).
    pub(crate) fn of(state: &GState<'_>, stroke: bool) -> TilesPaint {
        let alpha = unit(if stroke {
            state.alpha.stroke
        } else {
            state.alpha.fill
        });
        let (opacity, shape) = if state.alpha.is_shape {
            (1.0, alpha)
        } else {
            (alpha, 1.0)
        };
        let mode = mode_of(&state.blend);
        TilesPaint {
            params: Params {
                isolated: false,
                knockout: false,
                alpha: group_alpha(opacity, shape),
                mode,
            },
            alpha,
            state_alpha: (state.alpha.fill, state.alpha.stroke),
            mask: state.soft_mask.clone(),
            normal: mode == Mode::Normal,
            grouped: fill_stroke_grouped(state),
        }
    }
}

impl TilesPaint {
    /// Те же параметры в режиме наложения Normal (правило режима gs `tiling_inherit_alpha`
    /// при режиме рисования не Normal; бриф S1-49, посадка 3, шаг 10).
    pub(crate) fn normal_mode(&self) -> TilesPaint {
        let mut paint = self.clone();
        paint.params.mode = Mode::Normal;
        paint.normal = true;
        paint
    }

    /// The tiles of a part (`stroke` — the stroke) inside the implicit group of `B`, `b`,
    /// `Tr` 2, 6 (brief S1-85, R2): the part's inner look `look` — its alpha and blend mode,
    /// no mask, as [`Look::part_state`] gives the state.
    pub(crate) fn inner(&self, look: &Look, stroke: bool) -> TilesPaint {
        let alpha = unit(look.alpha);
        let (opacity, shape) = if look.is_shape {
            (1.0, alpha)
        } else {
            (alpha, 1.0)
        };
        let state_alpha = if stroke {
            (self.state_alpha.0, look.alpha)
        } else {
            (look.alpha, self.state_alpha.1)
        };
        TilesPaint {
            params: Params {
                isolated: false,
                knockout: false,
                alpha: group_alpha(opacity, shape),
                mode: look.mode,
            },
            alpha,
            state_alpha,
            mask: None,
            normal: look.mode == Mode::Normal,
            grouped: false,
        }
    }
}

/// What the implicit group of `B`, `b`, `Tr` 2, 6 takes from the graphics state (brief
/// S1-85, R1): the looks of the parts, the alphas, the blend mode, both overprint flags, the
/// soft mask, the group frame `frame` and the frame of the mask's group `drawn`.
#[derive(Clone)]
pub(crate) struct FsSpec {
    fill: Look,
    stroke: Look,
    ca: f32,
    sa: f32,
    mode: Mode,
    op: bool,
    mask: Option<Arc<SoftMask>>,
    is_shape: bool,
    frame: Rect,
    drawn: Rect,
}

impl FsSpec {
    pub(crate) fn of(state: &GState<'_>, frame: Rect, drawn: Rect) -> FsSpec {
        FsSpec {
            fill: Look::of(state),
            stroke: Look::stroke(state),
            ca: unit(state.alpha.fill),
            sa: unit(state.alpha.stroke),
            mode: mode_of(&state.blend),
            op: state.overprint.fill && state.overprint.stroke,
            mask: state.soft_mask.clone(),
            is_shape: state.alpha.is_shape,
            frame,
            drawn,
        }
    }

    /// The frame of the mask's group also holds `rect`.
    pub(crate) fn with_drawn(mut self, rect: &Rect) -> FsSpec {
        self.drawn = cover(&self.drawn, rect);
        self
    }
}

/// An open implicit group ([`Device::fill_stroke_open`]): the inner looks of the parts, the
/// inner group, the mask of the outer one.
pub(crate) struct FsGroup {
    pub(crate) fill: Look,
    pub(crate) stroke: Look,
    inner: bool,
    outer: Option<usize>,
}

impl FsGroup {
    /// The group lies under a soft mask (its parts are checked against the glyphs of the
    /// show).
    pub(crate) fn masked(&self) -> bool {
        self.outer.is_some()
    }
}

/// A frame `rect` grown by `by` pixels on every side, within the page `width` × `height`.
pub(crate) fn grown(rect: &Rect, by: u32, width: u32, height: u32) -> Rect {
    if rect.is_empty() {
        return *rect;
    }
    Rect::new(
        rect.x0.saturating_sub(by),
        rect.y0.saturating_sub(by),
        rect.x1.saturating_add(by).min(width),
        rect.y1.saturating_add(by).min(height),
    )
}

/// [`runs_rect`] for the callers of the implicit group.
pub(crate) fn rect_of(runs: &Runs) -> Rect {
    runs_rect(runs)
}

/// [`cover`] for the callers of the implicit group.
pub(crate) fn cover_of(a: &Rect, b: &Rect) -> Rect {
    cover(a, b)
}

/// Открытая группа плиток: маска и цель перевода до неё.
pub(crate) struct TilesGroup {
    mask: Option<usize>,
    target: Target,
}
