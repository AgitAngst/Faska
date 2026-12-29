//! Публикуем только готовый PNG или JSON. Для Windows заранее готовим оба представления снимка,
//! чтобы не занимать буфер во время кодирования или выделения памяти.

use crate::f3d::Frame;
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Changed,
    Capture,
    Exists,
    File,
    Clipboard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    File(PathBuf),
    Clipboard,
}

impl Target {
    pub fn write(&self, owner: isize, frame: &Frame, png: &[u8]) -> Result<(), Error> {
        if !png.starts_with(b"\x89PNG\r\n\x1a\n") || !frame.valid() || frame.channels != 4 {
            return Err(Error::Capture);
        }
        match self {
            Self::File(path) => write_new(path, |file| file.write_all(png)),
            Self::Clipboard => clipboard(owner, frame, png),
        }
    }
}

/// Имя без расширения дополняем, чужое расширение сохраняем как часть имени.
pub fn png_path(mut path: PathBuf) -> PathBuf {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
        path.as_mut_os_string().push(".png");
    }
    path
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn write_new(target: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> Result<(), Error> {
    publish(target, "png", write)
}

pub fn write_json(mut path: PathBuf, bytes: &[u8]) -> Result<(), Error> {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
        path.as_mut_os_string().push(".json");
    }
    publish(&path, "json", |f| f.write_all(bytes))
}

fn publish(target: &Path, extension: &str, write: impl FnOnce(&mut File) -> io::Result<()>) -> Result<(), Error> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if !faska::resources::local_path(target) || !target.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension)) {
        return Err(Error::File);
    }
    let dir = target.parent().ok_or(Error::File)?;
    let mut writer = Some(write);
    for _ in 0..16 {
        let temp = dir.join(format!(".faska-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let mut file = match File::create_new(&temp) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(Error::File),
        };
        let written = writer.take().unwrap()(&mut file).and_then(|()| file.sync_all());
        drop(file);
        let result = written.and_then(|()| {
            // MoveFileW в том же каталоге отказывает, даже если цель появилась
            // между выбором имени и публикацией. rename() может заменить её.
            if unsafe { MoveFileW(wide(&temp).as_ptr(), wide(target).as_ptr()) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
        if let Err(e) = result {
            let _ = fs::remove_file(&temp);
            return Err(if e.kind() == io::ErrorKind::AlreadyExists { Error::Exists } else { Error::File });
        }
        return Ok(());
    }
    Err(Error::File)
}

type Handle = *mut c_void;
const CF_DIBV5: u32 = 17;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn MoveFileW(source: *const u16, target: *const u16) -> i32;
    fn GlobalAlloc(flags: u32, length: usize) -> Handle;
    fn GlobalLock(block: Handle) -> *mut u8;
    fn GlobalUnlock(block: Handle) -> i32;
    fn GlobalFree(block: Handle) -> Handle;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
    fn OpenClipboard(owner: Handle) -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, data: Handle) -> Handle;
    fn CloseClipboard() -> i32;
}

struct Block(Handle);

impl Block {
    fn new(bytes: &[u8]) -> Result<Self, Error> {
        let block = Self(unsafe { GlobalAlloc(2, bytes.len()) }); // GMEM_MOVEABLE
        if block.0.is_null() {
            return Err(Error::Clipboard);
        }
        unsafe {
            let p = GlobalLock(block.0);
            if p.is_null() {
                return Err(Error::Clipboard);
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            GlobalUnlock(block.0);
        }
        Ok(block)
    }

    fn submit(self, format: u32) -> bool {
        if unsafe { SetClipboardData(format, self.0) }.is_null() {
            return false;
        }
        std::mem::forget(self); // С этого момента памятью владеет система.
        true
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GlobalFree(self.0) };
        }
    }
}

fn dib(frame: &Frame) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(124 + frame.data.len()).map_err(|_| Error::Capture)?;
    // BITMAPV5HEADER: ширина, положительная высота, один слой, BGRA, BI_BITFIELDS.
    for word in [
        124,
        frame.size.0 as u32,
        frame.size.1 as u32,
        1 | (32 << 16),
        3,
        frame.data.len() as u32,
        0,
        0,
        0,
        0,
        0x00ff0000,
        0x0000ff00,
        0x000000ff,
        0xff000000,
        0x73524742,
    ] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.resize(124, 0);
    out[108] = 4; // LCS_GM_IMAGES
    for &[r, g, b, a] in frame.data.as_chunks::<4>().0 {
        out.extend_from_slice(&[b, g, r, a]);
    }
    Ok(out)
}

fn clipboard(owner: isize, frame: &Frame, png: &[u8]) -> Result<(), Error> {
    let name = [80u16, 78, 71, 0];
    let format = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    if format == 0 || owner == 0 {
        return Err(Error::Clipboard);
    }
    let lossless = Block::new(png)?;
    let bitmap = Block::new(&dib(frame)?)?;
    if unsafe { OpenClipboard(owner as Handle) } == 0 {
        return Err(Error::Clipboard);
    }
    let mut ok = unsafe { EmptyClipboard() } != 0 && lossless.submit(format);
    if ok && !bitmap.submit(CF_DIBV5) {
        // Оба формата обещаны вместе. Не оставляем только первый при отказе второго.
        unsafe { EmptyClipboard() };
        ok = false;
    }
    if unsafe { CloseClipboard() } != 0 && ok { Ok(()) } else { Err(Error::Clipboard) }
}

pub fn copy_text(owner: isize, text: &str) -> Result<(), Error> {
    const CF_UNICODETEXT: u32 = 13;
    if owner == 0 || text.is_empty() || text.contains('\0') {
        return Err(Error::Clipboard);
    }
    let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let block = Block::new(&bytes)?;
    if unsafe { OpenClipboard(owner as Handle) } == 0 {
        return Err(Error::Clipboard);
    }
    let ok = unsafe { EmptyClipboard() } != 0 && block.submit(CF_UNICODETEXT);
    if unsafe { CloseClipboard() } != 0 && ok { Ok(()) } else { Err(Error::Clipboard) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_overwrite_or_expose_partial_output() {
        let dir = std::env::temp_dir().join(format!("faska-save-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = png_path(dir.join("Крышка 02"));
        assert_eq!(
            write_new(&path, |f| {
                f.write_all(b"incomplete")?;
                Err(io::Error::other("test write interrupted"))
            }),
            Err(Error::File)
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        assert_eq!(
            write_new(&path, |f| {
                fs::write(&path, b"original texture")?;
                f.write_all(b"snapshot")
            }),
            Err(Error::Exists)
        );
        assert_eq!(fs::read(&path).unwrap(), b"original texture");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let other = png_path(dir.join("Кадр 02.PNG"));
        write_new(&other, |f| f.write_all(b"test")).unwrap();
        assert_eq!(fs::read(other).unwrap(), b"test");
        assert_eq!(write_new(&dir.join("file.glb:stream.png"), |_| Ok(())), Err(Error::File));
        let report = dir.join("Проверка 2.JSON");
        fs::write(&report, b"old").unwrap();
        assert_eq!(write_json(report.clone(), b"{}"), Err(Error::Exists));
        assert_eq!(fs::read(report).unwrap(), b"old");
        assert_eq!(write_json(dir.join("box.glb:data.json"), b"{}"), Err(Error::File));
        write_json(dir.join("Проверка"), br#"{"version":1}"#).unwrap();
        assert_eq!(fs::read(dir.join("Проверка.json")).unwrap(), br#"{"version":1}"#);
        assert_eq!(copy_text(0, "example"), Err(Error::Clipboard));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bottom_up_bgra_with_explicit_alpha_mask() {
        let frame = Frame { size: (1, 2), channels: 4, data: vec![1, 2, 3, 0, 4, 5, 6, 255] };
        let bytes = dib(&frame).unwrap();
        assert_eq!(&bytes[52..56], &0xff000000u32.to_le_bytes());
        assert_eq!(&bytes[124..], &[3, 2, 1, 0, 6, 5, 4, 255]);
        assert_eq!(clipboard(0, &frame, b"test"), Err(Error::Clipboard));
    }

    /// На ПК тест не обращается к буферу пользователя. Для настоящей передачи
    /// между приложениями используем только одноразовую машину Windows в CI.
    #[test]
    fn paste_on_disposable_windows_runner() {
        use faska::asset::{Finding, Status};
        use faska::review::selected_text;
        use std::env::var;
        if var("GITHUB_ACTIONS").as_deref() != Ok("true") || var("FASKA_TEST_RUNNER").as_deref() != Ok("github-hosted")
        {
            return;
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn CreateWindowExW(
                style_ex: u32,
                class: *const u16,
                title: *const u16,
                style: u32,
                x: i32,
                y: i32,
                w: i32,
                h: i32,
                parent: Handle,
                menu: Handle,
                module: Handle,
                arg: Handle,
            ) -> Handle;
            fn DestroyWindow(hwnd: Handle) -> i32;
        }
        use std::ptr::{null, null_mut};
        let class = "STATIC\0".encode_utf16().collect::<Vec<_>>();
        let window = unsafe {
            CreateWindowExW(0, class.as_ptr(), null(), 0, 0, 0, 1, 1, null_mut(), null_mut(), null_mut(), null_mut())
        };
        assert!(!window.is_null());
        let png = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 2, 8, 6, 0, 0, 0, 153,
            129, 182, 39, 0, 0, 0, 18, 73, 68, 65, 84, 120, 156, 99, 96, 97, 101, 251, 207, 192, 200, 196, 204, 0, 0,
            6, 138, 1, 21, 79, 92, 54, 118, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ];
        let frame = Frame { size: (1, 2), channels: 4, data: vec![1, 2, 3, 0, 4, 5, 6, 255] };
        let owner = window as isize;
        assert_ne!(unsafe { OpenClipboard(null_mut()) }, 0);
        let write = || Target::Clipboard.write(owner, &frame, &png);
        let refused = std::thread::scope(|s| s.spawn(write).join().unwrap());
        let text_refused = std::thread::scope(|s| s.spawn(|| copy_text(owner, "β")).join().unwrap());
        assert_ne!(unsafe { CloseClipboard() }, 0);
        assert_eq!(refused, Err(Error::Clipboard));
        assert_eq!(text_refused, Err(Error::Clipboard));
        std::thread::scope(|s| s.spawn(write).join().unwrap()).unwrap();
        let paste = |kind: &str| {
            std::process::Command::new("python").args(["-B", "scripts/check_clipboard.py", kind]).status().unwrap()
        };
        let status = paste("image");
        let rows = [
            Finding::new(Status::Warning, "budget.triangles", "scene", "Превышен лимит.", "Over budget.")
                .with_value(1001, "triangles"),
            Finding::new(Status::Passed, "clip.range", "clip[1]", "Поза β", "Pose β").with_value("1.25", "s"),
        ];
        copy_text(owner, &selected_text(&rows, true)).unwrap();
        let text = paste("report");
        unsafe { DestroyWindow(window) };
        assert!(status.success() && text.success());
    }
}
