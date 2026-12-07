//! Факты файла для правил П1б: XMP каталога, `/Info`, output intents, аннотации TrapNet.
//! Битый объект — причина в факте (правило даёт `unchecked`, причина `File`), а не отказ
//! проверки (принцип 7).
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;

use ifpdf_conform::{Cause, Limits, Part};
use ifpdf_model::filter::Work;
use ifpdf_model::{Annotation, Dict, Document, ErrorKind, ObjId, Object, Stream, Value};
use ifpdf_xmp::{Packet, Violation};

/// URI пространства `pdfxid` (15930-7 табл. 2).
pub(crate) const PDFXID: &str = "http://www.npes.org/pdfx/ns/id/";
pub(crate) const DC: &str = "http://purl.org/dc/elements/1.1/";
pub(crate) const PDF: &str = "http://ns.adobe.com/pdf/1.3/";
pub(crate) const XMP: &str = "http://ns.adobe.com/xap/1.0/";
pub(crate) const XMP_MM: &str = "http://ns.adobe.com/xap/1.0/mm/";
/// `xmpRights` — предопределённая схема ISO 16684-1 §8.5 (Т10).
pub(crate) const XMP_RIGHTS: &str = "http://ns.adobe.com/xap/1.0/rights/";

/// Потолок распаковки одного профиля намерения. Правилам нужен только заголовок
/// ([`HEADER`]), но распаковка потока по колбэку не останавливается: поток распаковывается
/// целиком, один раз на объект ([`Facts::profile`]), и в счёт общего счётчика прохода.
const PROFILE_BUDGET: usize = 64 << 20;

/// Заголовок профиля ICC — первые 128 байт (ICC.1:2022 §7.2).
const HEADER: usize = 128;

/// Значение по ключу: нет (или `null`, или ссылка на отсутствующий объект — §7.3.10),
/// прямое, косвенное или нечитаемое.
pub(crate) enum Got {
    Missing,
    Direct(Object),
    Indirect(Value),
    Broken(String),
}

impl Got {
    pub(crate) fn object(&self) -> Option<&Object> {
        match self {
            Got::Direct(object) => Some(object),
            Got::Indirect(value) => value.object(),
            _ => None,
        }
    }

    pub(crate) fn dict(&self) -> Option<&Dict> {
        match self {
            Got::Direct(object) => object.as_dict(),
            Got::Indirect(value) => value.dict(),
            _ => None,
        }
    }

    pub(crate) fn stream(&self) -> Option<&Stream> {
        match self {
            Got::Indirect(value) => value.stream(),
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> Option<ObjId> {
        match self {
            Got::Indirect(value) => value.id(),
            _ => None,
        }
    }

    pub(crate) fn missing(&self) -> bool {
        matches!(self, Got::Missing)
    }
}

/// Разыменовать значение ключа (одна ссылка).
pub(crate) fn got(doc: &Document, object: Option<&Object>) -> Got {
    match object {
        None | Some(Object::Null) => Got::Missing,
        Some(Object::Ref(id)) => match doc.value(*id) {
            Ok(Some(value)) if matches!(value.object(), Some(Object::Null)) => Got::Missing,
            Ok(Some(value)) => Got::Indirect(value),
            Ok(None) => Got::Missing,
            Err(error) => Got::Broken(format!("object {} {}: {error}", id.num, id.r#gen)),
        },
        Some(other) => Got::Direct(other.clone()),
    }
}

/// Строка PDF как текст (§7.9.2.2) или имя как текст; иное — `None`.
pub(crate) fn text_of(object: Option<&Object>) -> Option<String> {
    match object? {
        Object::Str(bytes) => Some(ifpdf_info::text(bytes)),
        Object::Name(name) => Some(ifpdf_info::name(name.as_bytes())),
        _ => None,
    }
}

/// Longest name shown whole in a finding text: 127 bytes (PDF Reference 1.6, table C.1).
const NAME_SHOWN: usize = 127;

/// A name in a finding text: cut to [`NAME_SHOWN`] bytes plus `…` (brief П3в–П6, A6 (c)).
pub(crate) fn named(bytes: &[u8]) -> String {
    match bytes.get(..NAME_SHOWN) {
        Some(head) if bytes.len() > NAME_SHOWN => {
            format!("{}…", String::from_utf8_lossy(head))
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Значение ключа `/Info` текстом (строка или имя); нет или иной тип — `None`.
pub(crate) fn info_text(doc: &Document, key: &[u8]) -> Option<String> {
    let found = got(doc, doc.info()?.get(key));
    text_of(found.object())
}

/// Значение `pdfxid:GTS_PDFXVersion` пакета каталога, если оно — простой текст.
pub(crate) fn xmp_version(doc: &Document, limits: &Limits) -> Option<String> {
    match metadata(doc, limits) {
        Xmp::Read(read) => match &read.packet.get(PDFXID, "GTS_PDFXVersion")?.value {
            ifpdf_xmp::Value::Text(text) => Some(text.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Прочитанный пакет XMP каталога.
pub(crate) struct XmpRead {
    pub object: Option<ObjId>,
    pub packet: Packet,
    pub violations: Vec<Violation>,
}

/// XMP каталога (`/Metadata`).
pub(crate) enum Xmp {
    /// Ключа нет (или `null`).
    Absent,
    /// Значение — не поток.
    NotStream(Option<ObjId>),
    /// Не прочитан: ошибка объекта, распаковки, предел или ограничение движка.
    Unread {
        reason: String,
        cause: Cause,
    },
    /// Не XML (ISO 16684-1 §7; XML 1.0) или неверная кодировка.
    Malformed {
        object: Option<ObjId>,
        reason: String,
    },
    Read(Box<XmpRead>),
}

/// Прочитать XMP каталога: распаковка в пределах `ifpdf-xmp` и потолка вызывающего
/// `Limits::ceiling.decoded` (свой счётчик на вызов), разбор с видом RDF.
pub(crate) fn metadata(doc: &Document, limits: &Limits) -> Xmp {
    let ceiling = usize::try_from(limits.ceiling.decoded).unwrap_or(usize::MAX);
    read_metadata(doc, &mut Work::new(ifpdf_xmp::XMP_BUDGET.min(ceiling)))
}

/// [`metadata`] в счёт счётчика распаковки `work`.
fn read_metadata(doc: &Document, work: &mut Work) -> Xmp {
    let found = got(doc, doc.catalog().get(b"Metadata"));
    let object = found.id();
    let stream = match &found {
        Got::Missing => return Xmp::Absent,
        Got::Broken(reason) => {
            return Xmp::Unread {
                reason: reason.clone(),
                cause: Cause::File,
            };
        }
        _ => match found.stream() {
            Some(stream) => stream,
            None => return Xmp::NotStream(object),
        },
    };
    let mut bytes = Vec::new();
    match doc.decode(stream, ifpdf_xmp::XMP_BUDGET, work, |block| {
        bytes.extend_from_slice(block)
    }) {
        Ok(decoded) if decoded.image.is_some() => {
            return Xmp::Unread {
                reason: "XMP: image filter".to_string(),
                cause: Cause::File,
            };
        }
        Ok(_) => {}
        Err(error) => {
            return Xmp::Unread {
                reason: format!("XMP: {error}"),
                cause: Cause::File,
            };
        }
    }
    match ifpdf_xmp::shape(&bytes) {
        Ok(shape) if shape.packet.truncated() => Xmp::Unread {
            reason: "XMP: nesting deeper than the model limit".to_string(),
            cause: Cause::File,
        },
        Ok(shape) => Xmp::Read(Box::new(XmpRead {
            object,
            packet: shape.packet,
            violations: shape.violations,
        })),
        Err(error) => match error.kind {
            ErrorKind::Malformed => Xmp::Malformed {
                object,
                reason: error.message,
            },
            ErrorKind::Unsupported => Xmp::Unread {
                reason: format!("XMP: {}", error.message),
                cause: Cause::Engine,
            },
            _ => Xmp::Unread {
                reason: format!("XMP: {}", error.message),
                cause: Cause::File,
            },
        },
    }
}

/// Словарь output intent.
pub(crate) struct Intent {
    pub object: Option<ObjId>,
    pub dict: Dict,
}

impl Intent {
    pub(crate) fn gts(&self) -> bool {
        self.dict.get(b"S").and_then(Object::as_name) == Some(b"GTS_PDFX".as_slice())
    }
}

/// `/OutputIntents` каталога.
pub(crate) enum Intents {
    Absent,
    Broken(String),
    /// Словари по порядку и причины нечитаемых элементов.
    List(Vec<Intent>, Vec<String>),
}

fn intents(doc: &Document) -> Intents {
    let found = got(doc, doc.catalog().get(b"OutputIntents"));
    let items = match (&found, found.object()) {
        (Got::Missing, _) => return Intents::Absent,
        (Got::Broken(reason), _) => return Intents::Broken(reason.clone()),
        (_, Some(Object::Array(items))) => items.clone(),
        _ => return Intents::Broken("/OutputIntents is not an array".to_string()),
    };
    let mut list = Vec::new();
    let mut broken = Vec::new();
    for item in &items {
        let found = got(doc, Some(item));
        match (&found, found.dict()) {
            (Got::Broken(reason), _) => broken.push(reason.clone()),
            (_, Some(dict)) => list.push(Intent {
                object: found.id(),
                dict: dict.clone(),
            }),
            _ => broken.push("an item of /OutputIntents is not a dictionary".to_string()),
        }
    }
    Intents::List(list, broken)
}

/// Профиль намерения: нет ключа, нечитаем или заголовок — первые до [`HEADER`] байт
/// распакованного потока.
#[derive(Clone)]
pub(crate) enum Profile {
    Missing,
    Broken(String),
    Header(Vec<u8>),
}

/// Аннотации TrapNet всех страниц по порядку (повтор страницы — повтор аннотаций).
fn trapnets(doc: &Document) -> Result<Vec<Annotation>, String> {
    let mut list = Vec::new();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else { break };
        let page = page.map_err(|error| format!("page {number}: {error}"))?;
        let annotations = page
            .annotations()
            .map_err(|error| format!("annotations of page {number}: {error}"))?;
        list.extend(
            annotations
                .value
                .into_iter()
                .filter(|annotation| annotation.subtype.as_bytes() == b"TrapNet"),
        );
    }
    Ok(list)
}

/// Факты файла, общие для правил.
pub struct Facts<'a> {
    pub(crate) doc: &'a Document,
    pub(crate) part: &'static Part,
    pub(crate) xmp: Xmp,
    pub(crate) intents: Intents,
    /// Аннотации TrapNet всех страниц; ошибка чтения аннотаций — причина.
    pub(crate) trapnets: Result<Vec<Annotation>, String>,
    /// Остаток общего счётчика распаковки прохода: потолок `Limits::ceiling.decoded`.
    work: Cell<Work>,
    /// Профили намерений по объекту потока: распаковка — одна на объект, сколько бы
    /// правил, намерений и аннотаций его ни спрашивали.
    profiles: RefCell<BTreeMap<ObjId, Profile>>,
    /// Потолок элементов прочитанных объектов обхода: `Limits::ceiling.items`.
    items: u64,
    /// Обход объектов с классами Т41 ([`Facts::objects`]): один раз за проверку и только
    /// если идёт правило, которому он нужен.
    objects: OnceCell<crate::walk::Objects>,
    /// Leaves of the page tree with their boxes ([`Facts::pages`]).
    pages: OnceCell<Vec<crate::boxes::Page>>,
    /// Census of the content of all pages ([`Facts::content`]): once per check, only if a
    /// `Content` or `Fonts` rule runs (brief П3в–П6, decision B1).
    content: OnceCell<crate::content::Content>,
    /// Operator pass over the streams of the census ([`Facts::ops`]).
    ops: OnceCell<crate::ops::Ops>,
    /// Font program answers per font of the census ([`Facts::programs`]).
    programs: OnceCell<Vec<Option<crate::fonts::Program>>>,
    /// JPX headers by image object ([`Facts::jpx`]): one read per object.
    jpx: RefCell<BTreeMap<ObjId, crate::jpx::Read>>,
}

impl<'a> Facts<'a> {
    pub(crate) fn read(doc: &'a Document, part: &'static Part, limits: &Limits) -> Facts<'a> {
        let mut work = Work::new(usize::try_from(limits.ceiling.decoded).unwrap_or(usize::MAX));
        let xmp = read_metadata(doc, &mut work);
        Facts {
            doc,
            part,
            xmp,
            intents: intents(doc),
            trapnets: trapnets(doc),
            work: Cell::new(work),
            profiles: RefCell::new(BTreeMap::new()),
            items: limits.ceiling.items,
            objects: OnceCell::new(),
            pages: OnceCell::new(),
            content: OnceCell::new(),
            ops: OnceCell::new(),
            programs: OnceCell::new(),
            jpx: RefCell::new(BTreeMap::new()),
        }
    }

    /// `/DestOutputProfile` намерения: поток распаковывается один раз на объект, в счёт
    /// общего счётчика прохода; исчерпан счётчик — `Broken`, и этот ответ тоже один.
    pub(crate) fn profile(&self, intent: &Intent) -> Profile {
        let found = got(self.doc, intent.dict.get(b"DestOutputProfile"));
        let stream = match &found {
            Got::Missing => return Profile::Missing,
            Got::Broken(reason) => return Profile::Broken(reason.clone()),
            _ => match found.stream() {
                Some(stream) => stream,
                None => return Profile::Broken("/DestOutputProfile is not a stream".to_string()),
            },
        };
        let id = found.id();
        if let Some(id) = id
            && let Some(known) = self.profiles.borrow().get(&id)
        {
            return known.clone();
        }
        let profile = self.header(stream);
        if let Some(id) = id {
            self.profiles.borrow_mut().insert(id, profile.clone());
        }
        profile
    }

    /// Header of the profile of an `ICCBased` space (6.4.3.3): once per stream object, in the
    /// pass budget, like [`Facts::profile`].
    pub(crate) fn icc(&self, value: &ifpdf_model::Value) -> Profile {
        let Some(stream) = value.stream() else {
            return Profile::Broken("ICCBased: the profile is not a stream".to_string());
        };
        let id = value.id();
        if let Some(id) = id
            && let Some(known) = self.profiles.borrow().get(&id)
        {
            return known.clone();
        }
        let profile = self.header(stream);
        if let Some(id) = id {
            self.profiles.borrow_mut().insert(id, profile.clone());
        }
        profile
    }

    /// Whole decoded stream in the pass budget (at most `PROFILE_BUDGET` bytes): profiles
    /// compared byte for byte (T6 b).
    pub(crate) fn bytes(&self, stream: &Stream) -> Result<Vec<u8>, String> {
        match self.decode(stream) {
            (_, Ok(decoded)) if decoded.image.is_some() => {
                Err("stream with an image filter".to_string())
            }
            (out, Ok(_)) => Ok(out),
            (_, Err(error)) => Err(format!("stream: {error}")),
        }
    }

    /// Data of a `JPXDecode` image: the stream decoded up to that filter, in the pass budget
    /// (brief П3в–П6, C2). A decode cut by a limit is the engine's (`Cause::Engine`), not a
    /// broken file (diff review П5+П6, D7).
    pub(crate) fn jpx_data(&self, stream: &Stream) -> Result<Vec<u8>, (Cause, String)> {
        match self.decode(stream) {
            (out, Ok(decoded))
                if decoded
                    .image
                    .as_ref()
                    .is_some_and(|filter| filter.name.as_bytes() == b"JPXDecode") =>
            {
                Ok(out)
            }
            (_, Ok(_)) => Err((
                Cause::File,
                "the filter chain does not end in JPXDecode".to_string(),
            )),
            (_, Err(error)) if error.kind == ErrorKind::Limit => Err((
                Cause::Engine,
                format!("JPX data not decoded within the decode limits: {error}"),
            )),
            (_, Err(error)) => Err((Cause::File, format!("stream: {error}"))),
        }
    }

    /// The JPX header of the image object `id`, read once per object (design "П5", step 5).
    pub(crate) fn jpx(&self, id: ObjId) -> crate::jpx::Read {
        if let Some(read) = self.jpx.borrow().get(&id) {
            return read.clone();
        }
        let read = crate::jpx::read(self, id);
        self.jpx.borrow_mut().insert(id, read.clone());
        read
    }

    /// Decoded bytes of `stream` in the pass budget (at most `PROFILE_BUDGET`) and the
    /// outcome. A failed decode is charged as in [`Facts::header`]: `Limit` charges
    /// `PROFILE_BUDGET`, another error the bytes produced.
    fn decode(
        &self,
        stream: &Stream,
    ) -> (Vec<u8>, Result<ifpdf_model::Decoded, ifpdf_model::Error>) {
        let mut out = Vec::new();
        let mut work = self.work.get();
        let decoded = self.doc.decode(stream, PROFILE_BUDGET, &mut work, |block| {
            out.extend_from_slice(block);
        });
        if let Err(error) = &decoded {
            let spent = if error.kind == ErrorKind::Limit {
                PROFILE_BUDGET
            } else {
                out.len()
            };
            work = Work::new(work.left().saturating_sub(spent));
        }
        self.work.set(work);
        (out, decoded)
    }

    /// Object and decoded bytes of the `/DestOutputProfile` of the single `GTS_PDFX` intent.
    pub(crate) fn oi_profile(&self) -> Result<(Option<ObjId>, Vec<u8>), String> {
        let gts = self.gts();
        let [intent] = gts.as_slice() else {
            return Err("no single GTS_PDFX output intent".to_string());
        };
        let found = got(self.doc, intent.dict.get(b"DestOutputProfile"));
        let Some(stream) = found.stream() else {
            return Err("/DestOutputProfile is not a stream".to_string());
        };
        Ok((found.id(), self.bytes(stream)?))
    }

    /// Распаковать поток профиля в счёт общего счётчика; хранится только заголовок.
    ///
    /// `decode` списывает выход звена только при успехе звена: звено, на котором
    /// распаковка оборвалась, списывается здесь. Предел (`Limit`) — звено дошло до
    /// потолка `min(PROFILE_BUDGET, остаток)`; иная ошибка — байты, отданные до обрыва.
    fn header(&self, stream: &Stream) -> Profile {
        let mut header = Vec::with_capacity(HEADER);
        let mut given = 0usize;
        let mut work = self.work.get();
        let decoded = self.doc.decode(stream, PROFILE_BUDGET, &mut work, |block| {
            given = given.saturating_add(block.len());
            let room = HEADER.saturating_sub(header.len());
            header.extend(block.iter().take(room));
        });
        if let Err(error) = &decoded {
            let spent = if error.kind == ErrorKind::Limit {
                PROFILE_BUDGET
            } else {
                given
            };
            work = Work::new(work.left().saturating_sub(spent));
        }
        self.work.set(work);
        match decoded {
            Ok(decoded) if decoded.image.is_some() => {
                Profile::Broken("profile: image filter".to_string())
            }
            Ok(_) => Profile::Header(header),
            Err(error) => Profile::Broken(format!("profile: {error}")),
        }
    }

    /// Обход объектов с классами Т41 (бриф П3а, п. 1–5): строится при первом вызове.
    pub(crate) fn objects(&self) -> &crate::walk::Objects {
        self.objects.get_or_init(|| {
            crate::walk::Objects::read(self.doc, self.part, self.items, self.colorant_space())
        })
    }

    /// Census of the content of all pages (brief П3в–П6, decision B1): run once per check.
    pub(crate) fn content(&self) -> &crate::content::Content {
        self.content
            .get_or_init(|| crate::content::read(self.doc, crate::old(self.part)))
    }

    /// Font program answers, one per font of [`Facts::content`] (decision C1): once per
    /// check.
    pub(crate) fn programs(&self) -> &[Option<crate::fonts::Program>] {
        self.programs.get_or_init(|| crate::fonts::read(self))
    }

    /// Operators, `ri`, inline images and limits over the census streams (decisions B4–B6).
    pub(crate) fn ops(&self) -> &crate::ops::Ops {
        self.ops.get_or_init(|| crate::ops::read(self))
    }

    /// Leaves of the page tree with their boxes (brief П3в–П6, A1): read once per check.
    pub(crate) fn pages(&self) -> &[crate::boxes::Page] {
        self.pages.get_or_init(|| crate::boxes::read(self))
    }

    /// Пространство красок для `/TransferFunction` полутонов (Т12, бриф П3б, п. 2): у X-4p —
    /// строка `/ProfileCS` в `/DestOutputProfileRef` единственного намерения `GTS_PDFX`
    /// (15930-7 прил. A.2; чтение — как `pdfx.x4p.profile_ref`), иначе — заголовок профиля
    /// ([`Facts::condition_space`]). Код вне GRAY, RGB, CMYK — как «нет пространства» (Т43).
    pub(crate) fn colorant_space(&self) -> Result<[u8; 4], String> {
        let space = if *self.part == crate::X4p {
            let gts = self.gts();
            let [intent] = gts.as_slice() else {
                return Err("no single GTS_PDFX intent".to_string());
            };
            let reference = got(self.doc, intent.dict.get(b"DestOutputProfileRef"));
            let Some(dict) = reference.dict() else {
                return Err("DestOutputProfileRef is not a dictionary".to_string());
            };
            match got(self.doc, dict.get(b"ProfileCS")).object() {
                Some(Object::Str(bytes)) => <[u8; 4]>::try_from(bytes.as_slice())
                    .map_err(|_| "ProfileCS is not a code of 4 bytes".to_string())?,
                _ => return Err("ProfileCS is not a string".to_string()),
            }
        } else {
            self.condition_space()?
        };
        match &space {
            b"GRAY" | b"RGB " | b"CMYK" => Ok(space),
            other => Err(format!(
                "space of the condition '{}' is outside GRAY, RGB, CMYK",
                String::from_utf8_lossy(other)
            )),
        }
    }

    /// Намерения `GTS_PDFX` по порядку.
    pub(crate) fn gts(&self) -> Vec<&Intent> {
        match &self.intents {
            Intents::List(list, _) => list.iter().filter(|intent| intent.gts()).collect(),
            _ => Vec::new(),
        }
    }

    /// Пространство условия печати по заголовку профиля единственного намерения `GTS_PDFX`
    /// (ICC.1:2022 §7.2.6: байты 16–19); нет — причина.
    pub(crate) fn condition_space(&self) -> Result<[u8; 4], String> {
        let gts = self.gts();
        let [intent] = gts.as_slice() else {
            return Err("no single GTS_PDFX intent".to_string());
        };
        match self.profile(intent) {
            Profile::Header(bytes) => bytes
                .get(16..20)
                .and_then(|space| <[u8; 4]>::try_from(space).ok())
                .ok_or_else(|| "profile header is shorter than 20 bytes".to_string()),
            Profile::Missing => Err("the GTS_PDFX intent has no profile".to_string()),
            Profile::Broken(reason) => Err(reason),
        }
    }
}
