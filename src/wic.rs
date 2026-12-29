//! Декодирование из памяти штатным Windows Imaging Component. Декодеру
//! передаётся только содержимое карты из снимка, без пути к исходнику.

use faska::asset::Texture;
use std::ffi::c_void;
use std::ptr::{null, null_mut};

type Ptr = *mut c_void;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

// wincodec.h: CLSID_WICImagingFactory1, IID_IWICImagingFactory, GUID_WICPixelFormat32bppRGBA.
const FACTORY: Guid = Guid(0xcacaf262, 0x9370, 0x4615, [0xa1, 0x3b, 0x9f, 0x55, 0x39, 0xda, 0x4c, 0x0a]);
const IID: Guid = Guid(0xec5ec8a9, 0xc395, 0x4314, [0x9c, 0x77, 0x54, 0xd7, 0xa9, 0x35, 0xff, 0x70]);
const RGBA: Guid = Guid(0xf5c7ad2d, 0x6a8d, 0x43dd, [0xa7, 0xa8, 0xa2, 0x99, 0x35, 0x26, 0x1a, 0xe9]);

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: Ptr, mode: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(clsid: *const Guid, outer: Ptr, context: u32, iid: *const Guid, out: *mut Ptr) -> i32;
}
#[link(name = "shlwapi")]
unsafe extern "system" {
    fn SHCreateMemStream(bytes: *const u8, len: u32) -> Ptr;
}
#[link(name = "windowscodecs")]
unsafe extern "system" {
    fn WICConvertBitmapSource(format: *const Guid, source: Ptr, out: *mut Ptr) -> i32;
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct Com(Ptr);
impl Com {
    fn acquire(create: impl FnOnce(*mut Ptr) -> i32) -> Option<Self> {
        let mut result = null_mut();
        (create(&mut result) >= 0 && !result.is_null()).then(|| Self(result))
    }

    /// Индексы методов в таблицах Windows SDK считаются от IUnknown.
    unsafe fn slot(&self, i: usize) -> Ptr {
        unsafe { *(*self.0.cast::<*const Ptr>()).add(i) }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            let release: unsafe extern "system" fn(Ptr) -> u32 = std::mem::transmute(self.slot(2));
            release(self.0);
        }
    }
}

pub fn rgba(texture: &Texture) -> Option<Vec<u8>> {
    let stride = texture.width.checked_mul(4)?;
    let size = stride.checked_mul(texture.height)?;
    if size == 0 || size > 128 * 1024 * 1024 || texture.data.is_empty() {
        return None;
    }
    // RPC_E_CHANGED_MODE: поток GPUI уже инициализирован в другом режиме.
    let _apartment = match unsafe { CoInitializeEx(null_mut(), 0) } {
        0 | 1 => Some(Apartment),
        hr if hr as u32 == 0x80010106 => None,
        _ => return None,
    };
    unsafe {
        let factory = Com::acquire(|out| CoCreateInstance(&FACTORY, null_mut(), 1, &IID, out))?;
        let stream = SHCreateMemStream(texture.data.as_ptr(), texture.data.len().try_into().ok()?);
        if stream.is_null() {
            return None;
        }
        let stream = Com(stream);
        let from_stream: unsafe extern "system" fn(Ptr, Ptr, *const Guid, u32, *mut Ptr) -> i32 =
            std::mem::transmute(factory.slot(4));
        let decoder = Com::acquire(|out| from_stream(factory.0, stream.0, null(), 0, out))?;
        let get_frame: unsafe extern "system" fn(Ptr, u32, *mut Ptr) -> i32 = std::mem::transmute(decoder.slot(13));
        let frame = Com::acquire(|out| get_frame(decoder.0, 0, out))?;
        let get_size: unsafe extern "system" fn(Ptr, *mut u32, *mut u32) -> i32 = std::mem::transmute(frame.slot(3));
        let (mut width, mut height) = (0, 0);
        if get_size(frame.0, &mut width, &mut height) < 0 || (width, height) != (texture.width, texture.height) {
            return None;
        }
        let source = Com::acquire(|out| WICConvertBitmapSource(&RGBA, frame.0, out))?;
        let copy: unsafe extern "system" fn(Ptr, *const c_void, u32, u32, *mut u8) -> i32 =
            std::mem::transmute(source.slot(7));
        let mut bytes = vec![0; size as usize];
        (copy(source.0, null(), stride, size, bytes.as_mut_ptr()) >= 0).then_some(bytes)
    }
}

#[test]
fn bad_data_and_large_claimed_sizes_do_not_return_pixels() {
    let mut image = Texture { data: vec![0, 1, 2, 3].into(), width: 1, height: 1, ..Default::default() };
    assert!(rgba(&image).is_none());
    image.width = u32::MAX;
    assert!(rgba(&image).is_none());
}
