//! LittleCMS 2.19.1 Homebrew через `dlopen` — сторона эталона в A4 (бриф
//! S1-23, Р12). Прослойку фасада не использует: своя таблица значений
//! `lcms2.h` 2.19.1 с номерами строк (Р8), иначе откаты испортили бы обе стороны.

use std::ffi::{CStr, c_char, c_int, c_void};

/// Путь эталонной библиотеки.
pub(crate) const DYLIB: &CStr = c"/opt/homebrew/opt/little-cms2/lib/liblcms2.2.dylib";

// lcms2.h: COLORSPACE_SH(s) = s << 16 (стр. 714), CHANNELS_SH(c) = c << 3
// (стр. 721), BYTES_SH(b) = b (стр. 722).
/// `TYPE_GRAY_16` (стр. 778), `PT_GRAY` = 3 (стр. 742).
pub(crate) const TYPE_GRAY_16: u32 = (3 << 16) | (1 << 3) | 2;
/// `TYPE_RGB_16` (стр. 793), `PT_RGB` = 4 (стр. 743).
pub(crate) const TYPE_RGB_16: u32 = (4 << 16) | (3 << 3) | 2;
/// `TYPE_CMYK_16` (стр. 840), `PT_CMYK` = 6 (стр. 745).
pub(crate) const TYPE_CMYK_16: u32 = (6 << 16) | (4 << 3) | 2;
/// `TYPE_Lab_16` (стр. 911), `PT_Lab` = 10 (стр. 749).
pub(crate) const TYPE_LAB_16: u32 = (10 << 16) | (3 << 3) | 2;
/// `cmsFLAGS_HIGHRESPRECALC` (стр. 1756).
pub(crate) const FLAGS_HIGHRESPRECALC: u32 = 0x0400;
/// `cmsFLAGS_BLACKPOINTCOMPENSATION` (стр. 1754).
pub(crate) const FLAGS_BLACKPOINTCOMPENSATION: u32 = 0x2000;

// <dlfcn.h> macOS SDK: RTLD_NOW 0x2, RTLD_LOCAL 0x4.
const RTLD_NOW: c_int = 0x2;
const RTLD_LOCAL: c_int = 0x4;

#[repr(C)]
struct DlInfo {
    dli_fname: *const c_char,
    dli_fbase: *mut c_void,
    dli_sname: *const c_char,
    dli_saddr: *mut c_void,
}

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
}

type OpenProfileFromMem = unsafe extern "C" fn(*const c_void, u32) -> *mut c_void;
type CreateLab4Profile = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type CreateTransform =
    unsafe extern "C" fn(*mut c_void, u32, *mut c_void, u32, u32, u32) -> *mut c_void;
type DoTransform = unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void, u32);
type DeleteTransform = unsafe extern "C" fn(*mut c_void);
type CloseProfile = unsafe extern "C" fn(*mut c_void) -> c_int;
type EncodedVersion = unsafe extern "C" fn() -> c_int;

/// Профиль на стороне эталона.
#[derive(Clone, Copy)]
pub(crate) enum Profile<'a> {
    Bytes(&'a [u8]),
    LabD50,
}

/// Функции LittleCMS из dylib Homebrew.
pub(crate) struct Lcms {
    open_profile_from_mem: OpenProfileFromMem,
    create_lab4_profile: CreateLab4Profile,
    create_transform: CreateTransform,
    do_transform: DoTransform,
    delete_transform: DeleteTransform,
    close_profile: CloseProfile,
}

fn last_dl_error() -> String {
    // SAFETY: `dlerror` возвращает NULL или строку C, живую до следующего вызова dl*.
    let text = unsafe { dlerror() };
    if text.is_null() {
        String::new()
    } else {
        // SAFETY: см. выше; строка завершена нулём.
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    }
}

/// Адрес функции `name` в библиотеке `handle`; проверяет, что она из dylib Homebrew.
fn symbol(handle: *mut c_void, name: &CStr) -> *mut c_void {
    // SAFETY: `handle` получен от `dlopen`, `name` — строка C.
    let ptr = unsafe { dlsym(handle, name.as_ptr()) };
    assert!(!ptr.is_null(), "dlsym {name:?}: {}", last_dl_error());
    let mut info = DlInfo {
        dli_fname: std::ptr::null(),
        dli_fbase: std::ptr::null_mut(),
        dli_sname: std::ptr::null(),
        dli_saddr: std::ptr::null_mut(),
    };
    // SAFETY: `ptr` — адрес из `dlsym`, `info` — своя структура раскладки `Dl_info`.
    let found = unsafe { dladdr(ptr, &mut info) };
    assert!(found != 0 && !info.dli_fname.is_null(), "dladdr {name:?}");
    // SAFETY: `dli_fname` — строка C, живая, пока загружена библиотека.
    let file = unsafe { CStr::from_ptr(info.dli_fname) }
        .to_string_lossy()
        .into_owned();
    assert!(
        file.contains("liblcms2"),
        "{name:?} взят не из dylib Homebrew, а из {file}"
    );
    ptr
}

impl Lcms {
    /// Загружает dylib Homebrew; на macOS без Homebrew — падение теста (A3).
    pub(crate) fn open() -> Lcms {
        // SAFETY: путь — строка C; библиотека загружается и не выгружается.
        let handle = unsafe { dlopen(DYLIB.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
        assert!(!handle.is_null(), "dlopen {DYLIB:?}: {}", last_dl_error());
        // SAFETY: у каждого символа сигнатура из `lcms2.h` 2.19.1; указатель
        // функции того же размера, что `*mut c_void`.
        unsafe {
            let version: EncodedVersion =
                std::mem::transmute(symbol(handle, c"cmsGetEncodedCMMversion"));
            assert_eq!(version(), 2190, "версия LittleCMS в {DYLIB:?}");
            Lcms {
                open_profile_from_mem: std::mem::transmute::<*mut c_void, OpenProfileFromMem>(
                    symbol(handle, c"cmsOpenProfileFromMem"),
                ),
                create_lab4_profile: std::mem::transmute::<*mut c_void, CreateLab4Profile>(symbol(
                    handle,
                    c"cmsCreateLab4Profile",
                )),
                create_transform: std::mem::transmute::<*mut c_void, CreateTransform>(symbol(
                    handle,
                    c"cmsCreateTransform",
                )),
                do_transform: std::mem::transmute::<*mut c_void, DoTransform>(symbol(
                    handle,
                    c"cmsDoTransform",
                )),
                delete_transform: std::mem::transmute::<*mut c_void, DeleteTransform>(symbol(
                    handle,
                    c"cmsDeleteTransform",
                )),
                close_profile: std::mem::transmute::<*mut c_void, CloseProfile>(symbol(
                    handle,
                    c"cmsCloseProfile",
                )),
            }
        }
    }

    fn open_profile(&self, profile: Profile<'_>) -> *mut c_void {
        let ptr = match profile {
            Profile::Bytes(bytes) => {
                let len = u32::try_from(bytes.len()).expect("профиль короче 4 ГиБ");
                // SAFETY: байты живы на время вызова; lcms2 копирует их.
                unsafe { (self.open_profile_from_mem)(bytes.as_ptr().cast(), len) }
            }
            // SAFETY: NULL — белая точка D50 по умолчанию.
            Profile::LabD50 => unsafe { (self.create_lab4_profile)(std::ptr::null()) },
        };
        assert!(!ptr.is_null(), "эталон не открыл профиль");
        ptr
    }

    /// Преобразование эталоном: `cmsCreateTransform` + `cmsDoTransform`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn transform(
        &self,
        src: Profile<'_>,
        src_format: u32,
        dst: Profile<'_>,
        dst_format: u32,
        intent: u32,
        flags: u32,
        input: &[u16],
        in_channels: usize,
        out_channels: usize,
    ) -> Vec<u16> {
        assert_eq!(input.len() % in_channels, 0);
        let pixels = input.len() / in_channels;
        let mut output = vec![0u16; pixels * out_channels];
        let src_profile = self.open_profile(src);
        let dst_profile = self.open_profile(dst);
        // SAFETY: профили открыты этой библиотекой; форматы — из таблицы выше.
        let xform = unsafe {
            (self.create_transform)(
                src_profile,
                src_format,
                dst_profile,
                dst_format,
                intent,
                flags,
            )
        };
        assert!(!xform.is_null(), "эталон не построил преобразование");
        // SAFETY: буферы ровно на `pixels` пикселей своих форматов.
        unsafe {
            (self.do_transform)(
                xform,
                input.as_ptr().cast(),
                output.as_mut_ptr().cast(),
                u32::try_from(pixels).expect("меньше 2³² пикселей"),
            );
            (self.delete_transform)(xform);
            (self.close_profile)(src_profile);
            (self.close_profile)(dst_profile);
        }
        output
    }
}
