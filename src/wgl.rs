//! Окно поверхности и текущий WGL-контекст принадлежат одному потоку.
//! GPUI рисует через DirectComposition, поэтому вместо скрытого им дочернего
//! окна используем принадлежащее главному окну всплывающее окно без активации.

use crate::worker::{Evt, InputEvent, MouseButton};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, OsString, c_char, c_int, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::mpsc::Sender;

type Handle = *mut c_void;
type WndProc = unsafe extern "system" fn(Handle, u32, usize, isize) -> isize;

#[repr(C)]
struct WndClass {
    style: u32,
    proc: WndProc,
    cls_extra: c_int,
    wnd_extra: c_int,
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu: *const u16,
    name: *const u16,
}

#[repr(C)]
#[derive(Default)]
struct Paint {
    dc: Handle,
    erase: c_int,
    rect: [i32; 4],
    restore: c_int,
    update: c_int,
    reserved: [u8; 32],
}

#[repr(C)]
#[derive(Default)]
struct Msg {
    hwnd: Handle,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt: [i32; 2],
    private: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WndClass) -> u16;
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        owner: Handle,
        menu: Handle,
        instance: Handle,
        param: Handle,
    ) -> Handle;
    fn DefWindowProcW(hwnd: Handle, message: u32, w: usize, l: isize) -> isize;
    fn DestroyWindow(hwnd: Handle) -> c_int;
    fn GetDC(hwnd: Handle) -> Handle;
    fn ReleaseDC(hwnd: Handle, dc: Handle) -> c_int;
    fn ShowWindow(hwnd: Handle, cmd: c_int) -> c_int;
    fn SetWindowPos(hwnd: Handle, after: Handle, x: i32, y: i32, w: i32, h: i32, flags: u32) -> c_int;
    fn SetCapture(hwnd: Handle) -> Handle;
    fn ReleaseCapture() -> c_int;
    fn GetCapture() -> Handle;
    fn ScreenToClient(hwnd: Handle, pt: *mut [i32; 2]) -> c_int;
    fn ClientToScreen(hwnd: Handle, pt: *mut [i32; 2]) -> c_int;
    fn GetWindowRect(hwnd: Handle, rect: *mut [i32; 4]) -> c_int;
    fn IsIconic(hwnd: Handle) -> c_int;
    fn IsWindowVisible(hwnd: Handle) -> c_int;
    fn PeekMessageW(msg: *mut Msg, hwnd: Handle, lo: u32, hi: u32, remove: u32) -> c_int;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn TranslateMessage(msg: *const Msg) -> c_int;
    fn BeginPaint(hwnd: Handle, ps: *mut Paint) -> Handle;
    fn EndPaint(hwnd: Handle, ps: *const Paint) -> c_int;
    fn LoadCursorW(instance: Handle, cursor: *const u16) -> Handle;
    fn SetThreadDpiAwarenessContext(context: Handle) -> Handle;
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn DragAcceptFiles(hwnd: Handle, accept: c_int);
    fn DragQueryFileW(drop: Handle, index: u32, path: *mut u16, capacity: u32) -> u32;
    fn DragFinish(drop: Handle);
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn GetLastError() -> u32;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn ChoosePixelFormat(dc: Handle, pfd: *const u8) -> c_int;
    fn SetPixelFormat(dc: Handle, fmt: c_int, pfd: *const u8) -> c_int;
    fn SwapBuffers(dc: Handle) -> c_int;
}
#[link(name = "opengl32")]
unsafe extern "system" {
    fn wglCreateContext(dc: Handle) -> Handle;
    fn wglMakeCurrent(dc: Handle, ctx: Handle) -> c_int;
    fn wglDeleteContext(ctx: Handle) -> c_int;
    fn wglGetProcAddress(name: *const c_char) -> *const c_void;
    fn glGetString(name: u32) -> *const c_char;
}

thread_local! {
    static EVENTS: RefCell<Option<Sender<Evt>>> = const { RefCell::new(None) };
    static DIRTY: Cell<bool> = const { Cell::new(false) };
}

fn send(event: Evt) {
    EVENTS.with(|tx| {
        if let Some(tx) = tx.borrow().as_ref() {
            let _ = tx.send(event);
        }
    });
}

unsafe extern "system" fn wnd_proc(hwnd: Handle, message: u32, w: usize, l: isize) -> isize {
    let (x, y) = (l as i16 as i32, (l >> 16) as i16 as i32);
    let shift = w & 4 != 0;
    let input = |ev| send(Evt::Input(ev));
    unsafe {
        match message {
            0x0014 => return 1, // WM_ERASEBKGND
            0x000F => {
                let mut paint = Paint::default();
                BeginPaint(hwnd, &mut paint);
                EndPaint(hwnd, &paint);
                DIRTY.set(true);
            }
            0x0005 => DIRTY.set(true), // WM_SIZE
            0x0201 | 0x0207 => {
                SetCapture(hwnd);
                let button = if message == 0x0207 { MouseButton::Middle } else { MouseButton::Left };
                input(InputEvent::Down { button, x, y, shift });
            }
            0x0200 => {
                let (left, middle) = (w & 1 != 0, w & 0x10 != 0);
                if GetCapture() == hwnd {
                    if left || middle {
                        input(InputEvent::Move { x, y, middle, shift });
                    } else {
                        ReleaseCapture();
                    }
                }
            }
            0x0202 | 0x0208 => {
                if GetCapture() == hwnd {
                    ReleaseCapture(); // WM_CAPTURECHANGED завершит жест
                }
            }
            0x0215 => input(InputEvent::Up), // Включая потерю захвата за границами окна.
            0x0203 if !shift => input(InputEvent::DoubleClick { x, y }),
            0x020A => {
                let mut pt = [x, y];
                if ScreenToClient(hwnd, &mut pt) != 0 {
                    input(InputEvent::Wheel { delta: (w >> 16) as i16, x: pt[0], y: pt[1] });
                }
            }
            0x0233 => {
                // WM_DROPFILES получает именно окно под мышью. За областью
                // рендера перетаскивание принимает GPUI через ExternalPaths.
                let drop = w as Handle;
                let len = DragQueryFileW(drop, 0, null_mut(), 0);
                if (1..=32767).contains(&len) {
                    let mut path = vec![0u16; len as usize + 1];
                    if DragQueryFileW(drop, 0, path.as_mut_ptr(), len + 1) == len {
                        send(Evt::Dropped(PathBuf::from(OsString::from_wide(&path[..len as usize]))));
                    }
                }
                DragFinish(drop);
            }
            _ => return DefWindowProcW(hwnd, message, w, l),
        }
    }
    0
}

pub struct GlWindow {
    hwnd: Handle,
    owner: Handle,
    dc: Handle,
    ctx: Handle,
    old_dpi: Handle,
}

impl GlWindow {
    /// При нулевом владельце окно остаётся скрытым для измерений и тестов.
    pub fn new(owner: isize, width: i32, height: i32, events: Option<Sender<Evt>>) -> Result<Self, String> {
        let mut window = Self {
            hwnd: null_mut(),
            owner: owner as Handle,
            dc: null_mut(),
            ctx: null_mut(),
            old_dpi: unsafe { SetThreadDpiAwarenessContext(-4isize as Handle) }, // PER_MONITOR_AWARE_V2
        };
        EVENTS.with(|tx| *tx.borrow_mut() = events);
        unsafe {
            let name: Vec<_> = "FaskaViewport\0".encode_utf16().collect();
            let instance = GetModuleHandleW(null());
            let class = WndClass {
                style: 0x0200 | 0x0008, // CS_OWNDC | CS_DBLCLKS
                proc: wnd_proc,
                cls_extra: 0,
                wnd_extra: 0,
                instance,
                icon: null_mut(),
                cursor: LoadCursorW(null_mut(), 32512usize as *const u16), // IDC_ARROW
                background: null_mut(),
                menu: null(),
                name: name.as_ptr(),
            };
            if RegisterClassW(&class) == 0 && GetLastError() != 1410 {
                return Err(format!("RegisterClassW failed ({})", GetLastError()));
            }
            window.hwnd = CreateWindowExW(
                0x0800_0080, // WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW
                name.as_ptr(),
                null(),
                0x8000_0000, // WS_POPUP
                0,
                0,
                width.max(2),
                height.max(2),
                window.owner,
                null_mut(),
                instance,
                null_mut(),
            );
            if window.hwnd.is_null() {
                return Err(format!("CreateWindowExW failed ({})", GetLastError()));
            }
            if owner != 0 {
                DragAcceptFiles(window.hwnd, 1);
            }
            window.dc = GetDC(window.hwnd);
            if window.dc.is_null() {
                return Err("GetDC failed".into());
            }
            // PIXELFORMATDESCRIPTOR: 40 байт, версия 1, RGBA, два буфера.
            let mut pfd = [0u8; 40];
            pfd[0] = 40;
            pfd[2] = 1;
            pfd[4] = 0x25; // DRAW_TO_WINDOW | SUPPORT_OPENGL | DOUBLEBUFFER
            pfd[9] = 32;
            pfd[16] = 8; // альфа
            pfd[23] = 24; // глубина
            pfd[24] = 8; // трафарет
            let fmt = ChoosePixelFormat(window.dc, pfd.as_ptr());
            if fmt == 0 || SetPixelFormat(window.dc, fmt, pfd.as_ptr()) == 0 {
                return Err("SetPixelFormat failed".into());
            }
            window.ctx = wglCreateContext(window.dc);
            if window.ctx.is_null() || wglMakeCurrent(window.dc, window.ctx) == 0 {
                return Err("WGL context failed".into());
            }
        }
        Ok(window)
    }

    pub fn pump(&self) -> bool {
        unsafe {
            let mut msg = Msg::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, 1) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        DIRTY.replace(false)
    }

    /// Соседние приложения перекрывают окно сцены штатно, в том же порядке,
    /// что и владельца. Перевод фокуса сам по себе не скрывает модель.
    pub fn sync(&self, rect: [i32; 4], show: bool) -> bool {
        let [x, y, w, h] = rect;
        let mut pt = [x, y];
        unsafe {
            let valid = w >= 2 && h >= 2 && IsIconic(self.owner) == 0 && ClientToScreen(self.owner, &mut pt) != 0;
            let visible = show && valid && IsWindowVisible(self.owner) != 0;
            let was_visible = IsWindowVisible(self.hwnd) != 0;
            if !visible && was_visible {
                ShowWindow(self.hwnd, 0);
            }
            if valid {
                let mut current = [0; 4];
                GetWindowRect(self.hwnd, &mut current);
                if current != [pt[0], pt[1], pt[0] + w, pt[1] + h] {
                    SetWindowPos(self.hwnd, null_mut(), pt[0], pt[1], w, h, 0x0014); // NOZORDER | NOACTIVATE
                }
            }
            if visible && !was_visible {
                ShowWindow(self.hwnd, 4); // SW_SHOWNOACTIVATE
            }
            visible
        }
    }

    pub fn present(&self) -> bool {
        unsafe { SwapBuffers(self.dc) != 0 }
    }

    pub fn driver(&self) -> String {
        unsafe {
            let name = glGetString(0x1F01); // GL_RENDERER
            let gpu = if name.is_null() { "unknown".into() } else { CStr::from_ptr(name).to_string_lossy() };
            let func = wglGetProcAddress(c"wglGetSwapIntervalEXT".as_ptr());
            let interval = if (func as usize) > 3 && func as isize != -1 {
                let get: unsafe extern "system" fn() -> i32 = std::mem::transmute(func);
                get().to_string()
            } else {
                "unknown".into()
            };
            format!("gpu=\"{gpu}\" swap_interval={interval}")
        }
    }
}

impl Drop for GlWindow {
    fn drop(&mut self) {
        EVENTS.with(|tx| *tx.borrow_mut() = None);
        unsafe {
            if !self.ctx.is_null() {
                wglMakeCurrent(null_mut(), null_mut());
                wglDeleteContext(self.ctx);
            }
            if !self.dc.is_null() {
                ReleaseDC(self.hwnd, self.dc);
            }
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            if !self.old_dpi.is_null() {
                SetThreadDpiAwarenessContext(self.old_dpi);
            }
        }
    }
}
