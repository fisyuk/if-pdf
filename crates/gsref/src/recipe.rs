//! Рецепт эталона: устройство, разрешение, бокс, аннотации, сглаживание, профили
//! (бриф, Р2), его ключи gs и ключ кеша (Р4).
use std::path::{Path, PathBuf};

use crate::{Bits, Error, hex, sha256};

/// Однопроходный эталон пластин (бриф S1-14, Р13): кадр страницы до 2·10⁹ байт gs
/// держит целым, больше — режет на полосы (решение координатора S1-18, вариант 3,
/// `docs/tasks/S1-18/review.md`). Было 10¹⁵: gs открывает устройство на Letter и держал
/// кадр 64 компонент целым при любом разрешении — psdcmyk16 600 dpi ≈ 4,3 ГБ, 4800 dpi
/// ≈ 275 ГБ на любой странице (`docs/tasks/S1-18/measurements.md`, «Память gs»).
pub const MAX_BITMAP: &str = "-dMaxBitmap=2000000000";

/// Граница из [`MAX_BITMAP`], байт.
pub const MAX_BITMAP_BYTES: u64 = 2_000_000_000;

/// Порог «gs полосами»: 0,95 · [`MAX_BITMAP_BYTES`] = 1,9·10⁹ байт — запас у границы
/// `-dMaxBitmap`, где формула кадра (64 компоненты × байт на отсчёт) не сверена с gs
/// побайтно (короткое повторное ревью S1-18, Н5).
pub const BANDED_BYTES: u64 = MAX_BITMAP_BYTES / 20 * 19;

/// Ключ однопроходного кадра (бриф S1-36, Р8 (а)): `-dMaxBitmap=10¹⁵` — кадр страницы
/// целым при любой площади.
pub const SINGLE_BITMAP: &str = "-dMaxBitmap=1000000000000000";

/// Начальный кадр 1 × 1 pt (бриф S1-36, Р8 (а)): без него на высоком разрешении gs
/// выделяет кадр Letter на 64 компоненты (38,6 ГБ при 2540 dpi, `docs/tasks/S1-36/
/// measurements.md` §4), а рецепт `2·10⁹` при 600 dpi с кадром Letter за порогом меняет
/// цвет групп `/CS` (§5).
pub const ONE_POINT: [&str; 2] = ["-dDEVICEWIDTHPOINTS=1", "-dDEVICEHEIGHTPOINTS=1"];

/// Пик однопроходного gs на пиксель страницы, байт: наибольший замер `tiffsep` — 43 Б
/// (`b3-23`, `b3-71`; `docs/tasks/S1-36/measurements.md` §1, 4–43 Б по содержимому).
/// У `psdcmyk16` — вдвое (2 байта на отсчёт; замер — A12 брифа S1-36).
pub const SINGLE_PEAK_PER_PIXEL: u64 = 43;

/// Пик полос gs: кадр полосы не больше [`MAX_BITMAP_BYTES`] (замер 0,05–1,9 ГБ, §1).
pub const BANDS_PEAK: u64 = MAX_BITMAP_BYTES;

/// Кадр gs эталона (бриф S1-36, Р8 (а)).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Frame {
    /// Прежний рецепт: `-dMaxBitmap=2·10⁹`, начальный кадр Letter (ключи и кеш прежние).
    #[default]
    Recipe,
    /// Однопроходный кадр: `-dMaxBitmap=10¹⁵`, начальный кадр 1 × 1 pt.
    Single,
    /// Полосы gs: `-dMaxBitmap=2·10⁹`, начальный кадр 1 × 1 pt.
    Bands,
}

impl Frame {
    pub fn name(self) -> &'static str {
        match self {
            Self::Recipe => "recipe",
            Self::Single => "single",
            Self::Bands => "bands",
        }
    }

    /// Кадр эталона страницы `size` пикселей (если сторона его знает) при `dpi` — до
    /// запуска gs (ревью Ж11): на 600 dpi и выше или при кадре gs больше порога
    /// [`BANDED_BYTES`] — `single`, иначе прежний рецепт. У `png16m` — всегда прежний.
    pub fn choose(device: Device, dpi: u32, size: Option<(u32, u32)>) -> Self {
        if device == Device::Png16m {
            return Self::Recipe;
        }
        let large = size.is_some_and(|(w, h)| device.banded(w, h));
        if dpi >= 600 || large {
            Self::Single
        } else {
            Self::Recipe
        }
    }
}

/// Компонент кадра gs у рецепта пластин: 4 краски процесса и `-dMaxSpots=60`
/// (`docs/tasks/S1-18/measurements.md`, «Память gs»).
pub const GS_COMPONENTS: u64 = 64;

/// Устройство gs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Device {
    /// 8 бит, пластины по файлу на краску.
    Tiffsep,
    /// 16 бит, сырые плоскости PSD.
    Psdcmyk16,
    /// RGB 8 бит: база Hayro S1-13 и превью движка (сторона `preview`, бриф S1-21, Р13).
    Png16m,
}

impl Device {
    pub fn name(self) -> &'static str {
        match self {
            Self::Tiffsep => "tiffsep",
            Self::Psdcmyk16 => "psdcmyk16",
            Self::Png16m => "png16m",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "tiffsep" => Self::Tiffsep,
            "psdcmyk16" => Self::Psdcmyk16,
            "png16m" => Self::Png16m,
            _ => return None,
        })
    }

    /// Расширение файла выхода.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Tiffsep => "tif",
            Self::Psdcmyk16 => "psd",
            Self::Png16m => "png",
        }
    }

    pub fn bits(self) -> Bits {
        match self {
            Self::Psdcmyk16 => Bits::Sixteen,
            Self::Tiffsep | Self::Png16m => Bits::Eight,
        }
    }

    /// Кадр gs страницы `width × height` пикселей, байт: [`GS_COMPONENTS`] × байт на
    /// отсчёт (ревью диффа S1-18 шага 4, Н5). `None` — у устройства нет `-dMaxBitmap`
    /// (`png16m`).
    pub fn frame(self, width: u32, height: u32) -> Option<u64> {
        let bytes = match self {
            Self::Tiffsep => 1,
            Self::Psdcmyk16 => 2,
            Self::Png16m => return None,
        };
        Some(
            u64::from(width)
                .saturating_mul(u64::from(height))
                .saturating_mul(GS_COMPONENTS)
                .saturating_mul(bytes),
        )
    }

    /// Эталон «gs полосами»: кадр страницы больше [`MAX_BITMAP_BYTES`] — gs режет его на
    /// полосы, каждая полоса — отдельная заливка (`docs/research/21_gs_fill_rules.md`
    /// §1.7), и эталон не однопроходный. Порог — [`BANDED_BYTES`], с запасом. Сверка
    /// таких страниц не проводится (Н5).
    pub fn banded(self, width: u32, height: u32) -> bool {
        self.frame(width, height)
            .is_some_and(|frame| frame > BANDED_BYTES)
    }

    /// Ключи устройства. У пластин — `-dMaxBitmap` (бриф S1-14, Р13): иначе страница
    /// больше 10⁷ байт рисуется полосами, и каждая полоса — отдельная заливка
    /// (`docs/research/21_gs_fill_rules.md` §1.7). [`MAX_BITMAP`] — 2·10⁹: страница с
    /// кадром до 2·10⁹ байт (64 компоненты × байт на отсчёт) — одним проходом, больше —
    /// полосами. `png16m` — без ключа: база Hayro S1-13 остаётся повторимой.
    fn args(self) -> &'static [&'static str] {
        match self {
            Self::Tiffsep => &[
                "-sDEVICE=tiffsep",
                "-dTIFFDateTime=false",
                "-dPrintSpotCMYK=true",
                "-dMaxSpots=60",
            ],
            Self::Psdcmyk16 => &["-sDEVICE=psdcmyk16", "-dMaxSpots=60"],
            Self::Png16m => &["-sDEVICE=png16m"],
        }
    }
}

/// Бокс страницы.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum PageBox {
    Media,
    Crop,
    Trim,
    Bleed,
    Art,
}

impl PageBox {
    pub fn name(self) -> &'static str {
        match self {
            Self::Media => "media",
            Self::Crop => "crop",
            Self::Trim => "trim",
            Self::Bleed => "bleed",
            Self::Art => "art",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "media" => Self::Media,
            "crop" => Self::Crop,
            "trim" => Self::Trim,
            "bleed" => Self::Bleed,
            "art" => Self::Art,
            _ => return None,
        })
    }

    fn arg(self) -> Option<&'static str> {
        match self {
            Self::Media => None,
            Self::Crop => Some("-dUseCropBox"),
            Self::Trim => Some("-dUseTrimBox"),
            Self::Bleed => Some("-dUseBleedBox"),
            Self::Art => Some("-dUseArtBox"),
        }
    }
}

/// Аннотации: печатный режим (умолчание gs при выводе в файл) или без аннотаций.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Annots {
    Print,
    None,
}

impl Annots {
    pub fn name(self) -> &'static str {
        match self {
            Self::Print => "print",
            Self::None => "none",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "print" => Self::Print,
            "none" => Self::None,
            _ => return None,
        })
    }
}

/// Файл профиля и его sha256.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profile {
    pub path: PathBuf,
    pub sha256: [u8; 32],
}

/// Четыре профиля рецепта: `gray`, `rgb`, `cmyk`, `output`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profiles {
    pub gray: Profile,
    pub rgb: Profile,
    pub cmyk: Profile,
    pub output: Profile,
}

impl Profiles {
    /// Файл из четырёх строк `вид путь`; относительный путь — от папки файла.
    pub fn load(list: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(list)
            .map_err(|e| Error::new("args", format!("{}: {e}", list.display())))?;
        let base = list.parent().unwrap_or(Path::new("."));
        let mut slots: [Option<Profile>; 4] = [None, None, None, None];
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let (kind, path) = line
                .trim()
                .split_once(char::is_whitespace)
                .ok_or_else(|| Error::new("args", format!("строка профилей «{line}»")))?;
            let slot = match kind {
                "gray" => 0,
                "rgb" => 1,
                "cmyk" => 2,
                "output" => 3,
                _ => return Err(Error::new("args", format!("вид профиля «{kind}»"))),
            };
            let path = base.join(path.trim());
            let bytes = std::fs::read(&path)
                .map_err(|e| Error::new("args", format!("{}: {e}", path.display())))?;
            let entry = slots
                .get_mut(slot)
                .ok_or_else(|| Error::new("args", "вид профиля"))?;
            if entry.is_some() {
                return Err(Error::new("args", format!("профиль {kind} дважды")));
            }
            *entry = Some(Profile {
                path,
                sha256: sha256(&bytes),
            });
        }
        let [Some(gray), Some(rgb), Some(cmyk), Some(output)] = slots else {
            return Err(Error::new(
                "args",
                "нужны четыре профиля: gray, rgb, cmyk, output",
            ));
        };
        Ok(Self {
            gray,
            rgb,
            cmyk,
            output,
        })
    }

    /// Ключи и профили по видам. Профиль устройства (`-sOutputICCProfile`) у `png16m` —
    /// `rgb` набора (бриф S1-21, Р13): RGB-устройству нужен RGB-профиль; у пластин —
    /// `output`.
    fn named(&self, device: Device) -> [(&'static str, &'static str, &Profile); 4] {
        let output = match device {
            Device::Png16m => &self.rgb,
            Device::Tiffsep | Device::Psdcmyk16 => &self.output,
        };
        [
            ("gray", "-sDefaultGrayProfile=", &self.gray),
            ("rgb", "-sDefaultRGBProfile=", &self.rgb),
            ("cmyk", "-sDefaultCMYKProfile=", &self.cmyk),
            ("output", "-sOutputICCProfile=", output),
        ]
    }
}

/// Рецепт эталона одной страницы при одном разрешении.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Recipe {
    pub device: Device,
    pub dpi: u32,
    pub page_box: PageBox,
    pub annots: Annots,
    /// 1 или 4 (`-dGraphicsAlphaBits=4 -dTextAlphaBits=4`): `png16m` и `tiffsep` (бриф
    /// S1-21, Р13 — класс «край сглаживания» против композита).
    pub aa: u8,
    /// `-dOverprint=/simulate` (только `png16m`, бриф S1-21, Р13; `research/29` §4.2).
    pub simulate: bool,
    /// `None` — профили gs по умолчанию.
    pub profiles: Option<Profiles>,
    /// Карта невстроенных шрифтов движка (`-sFONTMAP`, бриф S1-18, Р13): по умолчанию
    /// у пластин да, у `png16m` нет (база Hayro S1-13 остаётся прежней). В ключе — пары
    /// «имя — SHA-256» ([`crate::fonts::key`]), путь копий подставляет кеш при запуске.
    pub fonts: bool,
    /// Эталон-двойник страницы, которую gs подгоняет под формат своей таблицы
    /// (`docs/research/25_gs_text_rules.md` §24), а сторона рисует по стандарту без
    /// подгонки: запись 0 носителей gs — размер страницы P (`-dDEVICEWIDTHPOINTS`,
    /// `-dDEVICEHEIGHTPOINTS`). Её несоответствие 0 меньше, чем у формата, и gs страницу
    /// не подгоняет (§24.3–24.4; замер S1-18, `measurements.md`, «Шаг 6: эталон-двойник»;
    /// `-dNORANGEPAGESIZE` правила не выключает). `None` — обычный рецепт.
    pub media: Option<Media>,
    /// Эталон-двойник страницы, где сторона подставила невстроенный CID-шрифт своим TTF
    /// (бриф S1-41, Р8): gs подставляет тот же TTF (`-sCIDFSubstFont`, путь копии кеша —
    /// [`crate::fonts::prepare_cid`] при запуске). В ключе — SHA-256 TTF. `None` — обычный
    /// рецепт: ключ и кеш прежние.
    pub cid_font: Option<crate::fonts::CidFont>,
    /// Символьные шрифты карты (бриф S1-74, Р6): строки `/Symbol (путь) ;` на копии
    /// программ Type 1 движка ([`crate::fonts::prepare_with`]); только при [`Self::fonts`].
    /// В ключе — пары «имя — SHA-256» ([`crate::fonts::symbol_key`]). Пустой — прежний
    /// рецепт: ключ, карта и кеш прежние.
    pub symbol_fonts: Vec<crate::fonts::SymbolFont>,
    /// Кадр gs (бриф S1-36, Р8 (а)); по умолчанию — прежний рецепт: ключ и кеш прежние.
    pub frame: Frame,
}

/// Размер страницы P в pt (`f32`) для эталона-двойника ([`Recipe::media`]); хранится
/// битами `f32`, чтобы рецепт оставался `Eq`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Media([u32; 2]);

impl Media {
    /// Размер страницы; неконечный или неположительный — `None`.
    pub fn points(width: f32, height: f32) -> Option<Self> {
        let ok = |v: f32| v.is_finite() && v > 0.0;
        (ok(width) && ok(height)).then_some(Self([width.to_bits(), height.to_bits()]))
    }

    pub fn size(self) -> [f32; 2] {
        self.0.map(f32::from_bits)
    }

    /// Ключи gs: кратчайшая десятичная запись `f32` — gs читает её в то же `f32`.
    fn args(self) -> [String; 2] {
        let [w, h] = self.size();
        [
            format!("-dDEVICEWIDTHPOINTS={w}"),
            format!("-dDEVICEHEIGHTPOINTS={h}"),
        ]
    }
}

/// Формат кеша: входит в ключ рецепта, чтобы разные версии стенда не делили записи.
/// `2` — флаг жалобы по шапке `GPL Ghostscript <версия> (` и `gs.nopage` только по
/// строке `Requested FirstPage…` (ревью диффа): записи `1` разобраны по-старому.
pub const CACHE_FORMAT: &str = "gsref-cache-2";

/// Формат кеша рецепта `tiffsep` (бриф S1-16, Р14): `index.txt` хранит числа
/// `%%SeparationColor`, нужные композиту. Ключи и эталоны прочих устройств прежние и не
/// пересчитываются.
pub const CACHE_FORMAT_TIFFSEP: &str = "gsref-cache-3";

impl Recipe {
    pub fn new(device: Device, dpi: u32) -> Self {
        Self {
            device,
            dpi,
            page_box: PageBox::Media,
            annots: Annots::Print,
            aa: 1,
            simulate: false,
            profiles: None,
            fonts: device != Device::Png16m,
            media: None,
            cid_font: None,
            symbol_fonts: Vec::new(),
            frame: Frame::Recipe,
        }
    }

    /// Тот же рецепт с кадром `frame`.
    pub fn with_frame(&self, frame: Frame) -> Self {
        Self {
            frame,
            ..self.clone()
        }
    }

    /// Оценка пика gs на странице `width × height` пикселей, байт (бриф S1-36, Р8 (в)):
    /// однопроходный — [`SINGLE_PEAK_PER_PIXEL`] на пиксель (у `psdcmyk16` — вдвое), у
    /// двойника ([`Recipe::media`]) — плюс 64 компоненты кадра P (ревью-2 Ж5); полосы и
    /// прежний рецепт — [`BANDS_PEAK`] (у двойника — плюс кадр P до первой полосы, не
    /// больше порога). Растр двойника — P при разрешении рецепта, не меньше страницы по
    /// каждой стороне (ревью диффа посадки 1, мелочи: gs подгоняет и к большему формату).
    pub fn gs_peak(&self, width: u32, height: u32) -> u64 {
        let (width, height) = match self.media {
            Some(media) => {
                let [w, h] = media.size();
                let px = |pt: f32| (f64::from(pt) * f64::from(self.dpi) / 72.0).ceil() as u32;
                (width.max(px(w)), height.max(px(h)))
            }
            None => (width, height),
        };
        let pixels = u64::from(width).saturating_mul(u64::from(height));
        let twin = match self.media {
            Some(_) => self.device.frame(width, height).unwrap_or(0),
            None => 0,
        };
        let per = match self.device {
            Device::Psdcmyk16 => 2 * SINGLE_PEAK_PER_PIXEL,
            Device::Tiffsep | Device::Png16m => SINGLE_PEAK_PER_PIXEL,
        };
        match self.frame {
            Frame::Single => pixels.saturating_mul(per).saturating_add(twin),
            Frame::Bands | Frame::Recipe => BANDS_PEAK.saturating_add(twin.min(BANDS_PEAK)),
        }
    }

    pub fn check(&self) -> Result<(), Error> {
        if !(1..=4800).contains(&self.dpi) {
            return Err(Error::new(
                "args",
                format!("разрешение {} вне 1…4800", self.dpi),
            ));
        }
        if self.simulate && self.device != Device::Png16m {
            return Err(Error::new("args", "--simulate только у png16m"));
        }
        match self.aa {
            1 => Ok(()),
            4 if self.device != Device::Psdcmyk16 => Ok(()),
            4 => Err(Error::new("args", "--aa 4 только у png16m и tiffsep")),
            other => Err(Error::new("args", format!("--aa {other}: нужно 1 или 4"))),
        }?;
        if self.frame != Frame::Recipe && self.device == Device::Png16m {
            return Err(Error::new("args", "кадр single и bands — только у пластин"));
        }
        // Символьные шрифты — строки карты: без карты их некуда записать; имя — один раз.
        if !self.symbol_fonts.is_empty() && !self.fonts {
            return Err(Error::new(
                "args",
                "символьные шрифты — только с картой шрифтов",
            ));
        }
        let mut names: Vec<&str> = self.symbol_fonts.iter().map(|f| f.name()).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        if names.len() != count {
            return Err(Error::new("args", "символьный шрифт назван дважды"));
        }
        Ok(())
    }

    /// Ключи gs без страницы, выхода, входа и путей профилей (строка `argv=`).
    fn key_args(&self) -> Vec<String> {
        let mut args: Vec<String> = ["-dSAFER", "-dBATCH", "-dNOPAUSE", "-dNONATIVEFONTMAP"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        args.push(format!("-r{}", self.dpi));
        args.extend(self.device.args().iter().map(|s| s.to_string()));
        // Кадр (S1-36, Р8 (а)): у двойника начального кадра 1 × 1 pt нет — его начальный
        // кадр уже P (ревью Ж2), иначе в строке два `-dDEVICE…POINTS`.
        if self.device != Device::Png16m {
            args.push(match self.frame {
                Frame::Single => SINGLE_BITMAP.into(),
                Frame::Recipe | Frame::Bands => MAX_BITMAP.into(),
            });
            if self.frame != Frame::Recipe && self.media.is_none() {
                args.extend(ONE_POINT.iter().map(|s| s.to_string()));
            }
        }
        args.extend(self.page_box.arg().map(str::to_string));
        if self.annots == Annots::None {
            args.push("-dShowAnnots=false".into());
        }
        if self.aa == 4 {
            args.push("-dGraphicsAlphaBits=4".into());
            args.push("-dTextAlphaBits=4".into());
        }
        if self.simulate {
            args.push("-dOverprint=/simulate".into());
        }
        // Эталон-двойник (§24): без него ключи и канонический текст прежние.
        if let Some(media) = self.media {
            args.extend(media.args());
        }
        args
    }

    /// Ключи gs рецепта: общая часть, устройство, бокс, аннотации, сглаживание, профили.
    /// Страница, выход, вход, `-sFONTMAP` (путь копий кеша, [`crate::fonts::prepare`]) и
    /// `-sCIDFSubstFont` ([`crate::fonts::prepare_cid`]) добавляются при запуске.
    pub fn gs_args(&self) -> Vec<String> {
        let mut args = self.key_args();
        if let Some(profiles) = &self.profiles {
            for (_, key, profile) in profiles.named(self.device) {
                args.push(format!("{key}{}", profile.path.display()));
            }
        }
        args
    }

    /// Формат кеша этого рецепта: у `tiffsep` — [`CACHE_FORMAT_TIFFSEP`].
    pub fn cache_format(&self) -> &'static str {
        match self.device {
            Device::Tiffsep => CACHE_FORMAT_TIFFSEP,
            Device::Psdcmyk16 | Device::Png16m => CACHE_FORMAT,
        }
    }

    /// Канонический текст рецепта (`recipe.txt`).
    pub fn canonical(&self) -> String {
        let mut text = format!(
            "format={}\ndevice={}\ndpi={}\nbox={}\nannots={}\naa={}\n",
            self.cache_format(),
            self.device.name(),
            self.dpi,
            self.page_box.name(),
            self.annots.name(),
            self.aa
        );
        // Кадр — только не по умолчанию: ключи и кеш прежнего рецепта не меняются (ревью Ж2).
        if self.frame != Frame::Recipe {
            text.push_str(&format!("frame={}\n", self.frame.name()));
        }
        match &self.profiles {
            None => text.push_str("profiles=gs\n"),
            Some(profiles) => {
                for (kind, _, profile) in profiles.named(self.device) {
                    text.push_str(&format!("profile.{kind}={}\n", hex(&profile.sha256)));
                }
            }
        }
        if self.fonts {
            text.push_str(&format!("fontmap={}\n", crate::fonts::key()));
        }
        // Символьные шрифты (бриф S1-74, Р6): строка — только при непустом списке.
        if !self.symbol_fonts.is_empty() {
            let key = crate::fonts::symbol_key(&self.symbol_fonts);
            text.push_str(&format!("symfonts={key}\n"));
        }
        // Двойник с подстановкой CID (бриф S1-41, Р8): без него текст прежний.
        if let Some(font) = &self.cid_font {
            text.push_str(&format!("cidfont={}\n", hex(&font.sha256())));
        }
        text.push_str(&format!("argv={}\n", self.key_args().join(" ")));
        text
    }

    /// Ключ рецепта: 16 шестнадцатеричных знаков sha256 канонического текста.
    ///
    /// `-dMaxBitmap` 2·10⁹ вместо 10¹⁵ (2026-11-29) сменил ключи пластин: полосы вместо
    /// кадра Letter больше 2·10⁹ байт — ради памяти gs; выход побайтно тот же на всех
    /// 4 946 заданиях сверки (`docs/tasks/S1-18/method/recipe_check.py`, `measurements.md`,
    /// «Рецепт gsref: вариант 3 — полная сверка»). Граница: у всех этих заданий кадр
    /// страницы не больше 2·10⁹ байт; страница с большим кадром — эталон «gs полосами»
    /// ([`Device::banded`]), не однопроходный, без сверки (ревью диффа S1-18 шага 4, Н5).
    pub fn key(&self) -> String {
        hex(&sha256(self.canonical().as_bytes()))
            .chars()
            .take(16)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Кадр и «gs полосами» (ревью диффа S1-18 шага 4, Н5): граница — число ключа
    /// `-dMaxBitmap`; кадр ровно на границе — целым, на строку больше — полосами;
    /// `psdcmyk16` — вдвое больше байт на отсчёт; у `png16m` ключа нет.
    #[test]
    fn banded_at_max_bitmap() {
        assert_eq!(MAX_BITMAP, format!("-dMaxBitmap={MAX_BITMAP_BYTES}"));
        // Запас 5 %: 0,95 · 2·10⁹ / 64 = 29 687 500 = 6 250 × 4 750.
        assert_eq!(BANDED_BYTES * 20, MAX_BITMAP_BYTES * 19);
        let (w, h) = (6_250, 4_750);
        assert_eq!(Device::Tiffsep.frame(w, h), Some(BANDED_BYTES));
        assert!(!Device::Tiffsep.banded(w, h));
        assert!(Device::Tiffsep.banded(w, h + 1));
        assert!(Device::Tiffsep.frame(w, h + 1) < Some(MAX_BITMAP_BYTES));
        assert_eq!(Device::Psdcmyk16.frame(w, h / 2), Some(BANDED_BYTES));
        assert!(!Device::Psdcmyk16.banded(w, h / 2));
        assert!(Device::Psdcmyk16.banded(w, h / 2 + 1));
        assert_eq!(Device::Png16m.frame(w, 10 * h), None);
        assert!(!Device::Png16m.banded(u32::MAX, u32::MAX));
    }

    #[test]
    fn args_and_key() {
        let recipe = Recipe::new(Device::Tiffsep, 72);
        assert_eq!(
            recipe.gs_args().join(" "),
            "-dSAFER -dBATCH -dNOPAUSE -dNONATIVEFONTMAP -r72 -sDEVICE=tiffsep \
-dTIFFDateTime=false -dPrintSpotCMYK=true -dMaxSpots=60 -dMaxBitmap=2000000000"
        );
        assert_eq!(
            Recipe::new(Device::Psdcmyk16, 72).gs_args().join(" "),
            "-dSAFER -dBATCH -dNOPAUSE -dNONATIVEFONTMAP -r72 -sDEVICE=psdcmyk16 \
-dMaxSpots=60 -dMaxBitmap=2000000000"
        );
        assert_eq!(recipe.key().len(), 16);

        let mut hayro = Recipe::new(Device::Png16m, 72);
        hayro.page_box = PageBox::Crop;
        hayro.annots = Annots::None;
        assert_eq!(
            hayro.gs_args().join(" "),
            "-dSAFER -dBATCH -dNOPAUSE -dNONATIVEFONTMAP -r72 -sDEVICE=png16m -dUseCropBox \
-dShowAnnots=false"
        );
        let mut aa = hayro.clone();
        aa.aa = 4;
        assert!(aa.check().is_ok());
        assert!(aa.gs_args().ends_with(&[
            "-dGraphicsAlphaBits=4".to_string(),
            "-dTextAlphaBits=4".to_string()
        ]));

        // Каждое поле меняет ключ.
        let keys = [
            recipe.key(),
            Recipe::new(Device::Tiffsep, 300).key(),
            Recipe::new(Device::Psdcmyk16, 72).key(),
            hayro.key(),
            aa.key(),
        ];
        let mut unique = keys.to_vec();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), keys.len());

        let mut bad = Recipe::new(Device::Psdcmyk16, 72);
        bad.aa = 4;
        assert!(bad.check().is_err());
        bad.aa = 2;
        assert!(bad.check().is_err());
        let mut bad = recipe.clone();
        bad.aa = 2;
        assert!(bad.check().is_err());
        bad.aa = 1;
        bad.simulate = true;
        assert!(bad.check().is_err());
    }

    /// Бриф S1-21, Р13: `aa 4` у `tiffsep` и `simulate` у `png16m` — ключи gs и ключ
    /// кеша; без них канонический текст прежний (записи кеша прежних задач годятся).
    #[test]
    fn aa_tiffsep_and_simulate() {
        let mut tiffsep = Recipe::new(Device::Tiffsep, 72);
        tiffsep.fonts = false;
        assert_eq!(
            tiffsep.canonical(),
            "format=gsref-cache-3\ndevice=tiffsep\ndpi=72\nbox=media\nannots=print\naa=1\n\
profiles=gs\nargv=-dSAFER -dBATCH -dNOPAUSE -dNONATIVEFONTMAP -r72 -sDEVICE=tiffsep \
-dTIFFDateTime=false -dPrintSpotCMYK=true -dMaxSpots=60 -dMaxBitmap=2000000000\n"
        );
        let mut png = Recipe::new(Device::Png16m, 72);
        png.aa = 4;
        assert_eq!(
            png.canonical(),
            "format=gsref-cache-2\ndevice=png16m\ndpi=72\nbox=media\nannots=print\naa=4\n\
profiles=gs\nargv=-dSAFER -dBATCH -dNOPAUSE -dNONATIVEFONTMAP -r72 -sDEVICE=png16m \
-dGraphicsAlphaBits=4 -dTextAlphaBits=4\n"
        );

        let mut aa = tiffsep.clone();
        aa.aa = 4;
        assert!(aa.check().is_ok());
        assert!(aa.gs_args().ends_with(&[
            "-dGraphicsAlphaBits=4".to_string(),
            "-dTextAlphaBits=4".to_string()
        ]));
        assert_ne!(aa.key(), tiffsep.key());

        let mut simulate = png.clone();
        simulate.simulate = true;
        assert!(simulate.check().is_ok());
        assert_eq!(
            simulate.gs_args().last().map(String::as_str),
            Some("-dOverprint=/simulate")
        );
        assert_ne!(simulate.key(), png.key());
    }

    /// Р13 брифа S1-18: карта шрифтов — строка `fontmap=` ключа, без пути; рецепт без
    /// карты даёт прежний канонический текст (старые записи кеша годятся).
    #[test]
    fn fontmap_in_key_only() {
        let with = Recipe::new(Device::Tiffsep, 72);
        let mut without = with.clone();
        without.fonts = false;
        assert!(with.fonts);
        assert_eq!(with.gs_args(), without.gs_args());
        assert_ne!(with.key(), without.key());
        let line = format!("fontmap={}\n", crate::fonts::key());
        assert!(with.canonical().contains(&line));
        assert_eq!(with.canonical().replace(&line, ""), without.canonical());
        assert!(!with.canonical().contains("ttf"));
        assert!(!Recipe::new(Device::Png16m, 72).fonts);
        assert!(Recipe::new(Device::Psdcmyk16, 72).fonts);
    }

    /// Эталон-двойник (§24): ключи `-dDEVICEWIDTHPOINTS`/`-dDEVICEHEIGHTPOINTS` с числом
    /// `f32` страницы — в ключах gs и в ключе кеша; без двойника рецепт прежний.
    #[test]
    fn media_twin_in_args_and_key() {
        let plain = Recipe::new(Device::Tiffsep, 300);
        let mut twin = plain.clone();
        twin.media = Media::points(595.02, 841.98);
        assert!(twin.gs_args().ends_with(&[
            "-dDEVICEWIDTHPOINTS=595.02".to_string(),
            "-dDEVICEHEIGHTPOINTS=841.98".to_string()
        ]));
        assert_eq!(twin.gs_args().len(), plain.gs_args().len() + 2);
        assert_ne!(twin.key(), plain.key());
        assert!(!plain.canonical().contains("DEVICEWIDTHPOINTS"));
        assert_eq!(
            Media::points(595.02, 841.98).map(Media::size),
            Some([595.02, 841.98])
        );
        assert_eq!(Media::points(f32::NAN, 1.0), None);
        assert_eq!(Media::points(0.0, 1.0), None);
    }

    /// Двойник с подстановкой CID (бриф S1-41, Р8): SHA-256 TTF — в каноническом тексте и
    /// ключе, путь — нет (его ставит кеш при запуске); без TTF текст прежний; другой TTF —
    /// другой ключ.
    #[test]
    fn cid_font_in_key_only() {
        use std::sync::Arc;
        let plain = Recipe::new(Device::Tiffsep, 72);
        let mut twin = plain.clone();
        let font = crate::fonts::CidFont::new(Arc::from(&b"ttf"[..]));
        twin.cid_font = Some(font.clone());
        assert_eq!(twin.gs_args(), plain.gs_args());
        let line = format!("cidfont={}\n", hex(&font.sha256()));
        assert!(twin.canonical().contains(&line));
        assert_eq!(twin.canonical().replace(&line, ""), plain.canonical());
        assert_ne!(twin.key(), plain.key());
        let mut other = plain.clone();
        other.cid_font = Some(crate::fonts::CidFont::new(Arc::from(&b"ttf2"[..])));
        assert_ne!(other.key(), twin.key());
    }

    /// Символьные шрифты (бриф S1-74, Р6): без них канонический текст прежний — строки
    /// `symfonts=` нет; с ними — она одна, остальное как у прежнего; ключи gs те же;
    /// другие байты или имя — другой ключ; без карты или с повтором имени — отказ.
    #[test]
    fn symbol_fonts_in_key_only() {
        use crate::fonts::{SymbolFont, symbol_key};
        use std::sync::Arc;
        let plain = Recipe::new(Device::Tiffsep, 72);
        assert!(plain.symbol_fonts.is_empty());
        assert!(!plain.canonical().contains("symfonts="));
        let symbol = SymbolFont::new("Symbol", Arc::from(&b"pfa"[..]));
        let mut twin = plain.clone();
        twin.symbol_fonts = vec![symbol.clone()];
        assert_eq!(twin.gs_args(), plain.gs_args());
        let line = format!("symfonts={}\n", symbol_key(&twin.symbol_fonts));
        assert!(twin.canonical().contains(&line));
        assert_eq!(twin.canonical().replace(&line, ""), plain.canonical());
        assert_ne!(twin.key(), plain.key());
        assert!(twin.check().is_ok());
        let mut bytes = plain.clone();
        bytes.symbol_fonts = vec![SymbolFont::new("Symbol", Arc::from(&b"pfa2"[..]))];
        assert_ne!(bytes.key(), twin.key());
        let mut name = plain.clone();
        name.symbol_fonts = vec![SymbolFont::new("ZapfDingbats", Arc::from(&b"pfa"[..]))];
        assert_ne!(name.key(), twin.key());
        let mut no_map = twin.clone();
        no_map.fonts = false;
        assert!(no_map.check().is_err());
        let mut twice = twin.clone();
        twice.symbol_fonts.push(symbol);
        assert!(twice.check().is_err());
    }

    /// Бриф S1-36, Р8 (а): ключи `single` и `bands`; кадр — в ключе только не по
    /// умолчанию; у двойника нет 1 × 1 pt (одна запись `-dDEVICE…POINTS`); выбор кадра до
    /// gs — по dpi и по кадру страницы.
    #[test]
    fn frames_in_args_and_key() {
        let plain = Recipe::new(Device::Tiffsep, 600);
        assert_eq!(plain.frame, Frame::Recipe);
        assert!(!plain.canonical().contains("frame="));
        let single = plain.with_frame(Frame::Single);
        let bands = plain.with_frame(Frame::Bands);
        let tail = |r: &Recipe| r.gs_args()[9..].join(" ");
        assert_eq!(
            tail(&single),
            "-dMaxBitmap=1000000000000000 -dDEVICEWIDTHPOINTS=1 -dDEVICEHEIGHTPOINTS=1"
        );
        assert_eq!(
            tail(&bands),
            "-dMaxBitmap=2000000000 -dDEVICEWIDTHPOINTS=1 -dDEVICEHEIGHTPOINTS=1"
        );
        assert_eq!(tail(&plain), "-dMaxBitmap=2000000000");
        assert!(single.canonical().contains("\nframe=single\n"));
        assert!(bands.canonical().contains("\nframe=bands\n"));
        let keys = [plain.key(), single.key(), bands.key()];
        assert!(keys[0] != keys[1] && keys[1] != keys[2] && keys[0] != keys[2]);
        // Двойник: начальный кадр P, без 1 × 1 pt.
        let mut twin = single.clone();
        twin.media = Media::points(595.0, 842.0);
        let args = twin.gs_args().join(" ");
        assert_eq!(args.matches("-dDEVICEWIDTHPOINTS").count(), 1);
        assert!(args.contains("-dMaxBitmap=1000000000000000"));
        assert!(args.ends_with("-dDEVICEWIDTHPOINTS=595 -dDEVICEHEIGHTPOINTS=842"));
        let mut twin_bands = bands.clone();
        twin_bands.media = twin.media;
        assert_eq!(
            twin_bands.gs_args().join(" ").matches("POINTS=1").count(),
            0
        );
        // png16m — без кадра.
        let png = Recipe::new(Device::Png16m, 72).with_frame(Frame::Single);
        assert!(png.check().is_err());
        // Выбор до gs.
        let choose = Frame::choose;
        assert_eq!(choose(Device::Tiffsep, 600, None), Frame::Single);
        assert_eq!(choose(Device::Tiffsep, 300, None), Frame::Recipe);
        assert_eq!(
            choose(Device::Tiffsep, 300, Some((6_250, 4_750))),
            Frame::Recipe
        );
        assert_eq!(
            choose(Device::Tiffsep, 300, Some((6_250, 4_751))),
            Frame::Single
        );
        assert_eq!(
            choose(Device::Psdcmyk16, 300, Some((6_250, 2_376))),
            Frame::Single
        );
        assert_eq!(choose(Device::Png16m, 1200, None), Frame::Recipe);
        // Оценка пика: однопроходный — 43 Б/пкс, двойник — плюс кадр P; растр двойника —
        // P при 600 dpi (595 × 842 pt — 4959 × 7017 px), не меньше страницы.
        assert_eq!(single.gs_peak(1000, 1000), 43_000_000);
        let p = 4959 * 7017;
        assert_eq!(
            twin.gs_peak(1000, 1000),
            single.gs_peak(4959, 7017) + 64 * p
        );
        assert_eq!(
            twin.gs_peak(10_000, 1000),
            single.gs_peak(10_000, 7017) + 64 * 10_000 * 7017
        );
        assert_eq!(bands.gs_peak(100_000, 100_000), BANDS_PEAK);
    }

    #[test]
    fn only_tiffsep_key_changed_for_composite() {
        // Р14: формат кеша сменился только у tiffsep; записи psdcmyk16 и png16m прежние —
        // их канонический текст по-прежнему начинается с `gsref-cache-2`.
        for dpi in [72, 300] {
            for device in [Device::Psdcmyk16, Device::Png16m] {
                let text = Recipe::new(device, dpi).canonical();
                assert!(text.starts_with("format=gsref-cache-2\n"), "{text}");
            }
            let tiffsep = Recipe::new(Device::Tiffsep, dpi);
            let text = tiffsep.canonical();
            assert!(text.starts_with("format=gsref-cache-3\n"), "{text}");
            // Ключ — хеш канонического текста: прежний текст tiffsep даёт другой ключ.
            let old = text.replacen("gsref-cache-3", "gsref-cache-2", 1);
            let old_key: String = hex(&sha256(old.as_bytes())).chars().take(16).collect();
            assert_ne!(tiffsep.key(), old_key);
        }
    }

    #[test]
    fn profile_paths_stay_out_of_key() {
        let dir = std::env::temp_dir().join(format!("gsref-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        for sub in ["a", "b"] {
            for kind in ["gray", "rgb", "cmyk", "output"] {
                std::fs::write(dir.join(sub).join(format!("{kind}.icc")), kind).unwrap();
            }
            std::fs::write(
                dir.join(sub).join("list"),
                "gray gray.icc\nrgb rgb.icc\ncmyk cmyk.icc\noutput output.icc\n",
            )
            .unwrap();
        }
        let mut a = Recipe::new(Device::Tiffsep, 72);
        a.profiles = Some(Profiles::load(&dir.join("a/list")).unwrap());
        let mut b = a.clone();
        b.profiles = Some(Profiles::load(&dir.join("b/list")).unwrap());
        assert_ne!(a.gs_args(), b.gs_args());
        assert_eq!(a.key(), b.key());
        assert!(a.canonical().contains("profile.cmyk="));
        assert!(!a.canonical().contains("icc"));
        assert_ne!(a.key(), Recipe::new(Device::Tiffsep, 72).key());

        // Бриф S1-21, Р13: профиль устройства `png16m` — `rgb` набора, у пластин —
        // `output`; в ключе — sha256 того профиля, что идёт в `-sOutputICCProfile`.
        let device = |r: &Recipe| {
            r.gs_args()
                .into_iter()
                .find_map(|a| a.strip_prefix("-sOutputICCProfile=").map(str::to_string))
        };
        let a_list = Profiles::load(&dir.join("a/list")).unwrap();
        let mut png = Recipe::new(Device::Png16m, 72);
        png.profiles = Some(a_list.clone());
        assert_eq!(device(&png), Some(a_list.rgb.path.display().to_string()));
        assert_eq!(device(&a), Some(a_list.output.path.display().to_string()));
        let line = |p: &Profile| format!("profile.output={}\n", hex(&p.sha256));
        assert!(png.canonical().contains(&line(&a_list.rgb)));
        assert!(a.canonical().contains(&line(&a_list.output)));

        // Ровно один профиль каждого вида: второй `rgb` — отказ рецепта.
        std::fs::write(
            dir.join("a/twice"),
            "gray gray.icc\nrgb rgb.icc\nrgb output.icc\ncmyk cmyk.icc\noutput output.icc\n",
        )
        .unwrap();
        assert!(Profiles::load(&dir.join("a/twice")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
