//! Реестр текущего пользователя. В тестах передаётся дескриптор отдельного
//! улья, а корень HKCU доступен только в точке входа `manage`.

use super::registration::store::{self, Registry, Result};
use super::*;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};

type Handle = *mut c_void;
const KEY_READ: u32 = 0x20019;
const SET_VALUE: u32 = 2;
const REG_SZ: u32 = 1;
const MISSING: i32 = 2;
const MORE_DATA: i32 = 234;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(root: Handle, name: *const u16, flags: u32, access: u32, out: *mut Handle) -> i32;
    fn RegCreateKeyExW(
        root: Handle,
        name: *const u16,
        reserved: u32,
        class: *mut u16,
        flags: u32,
        access: u32,
        security: Handle,
        out: *mut Handle,
        disposition: *mut u32,
    ) -> i32;
    fn RegCloseKey(key: Handle) -> i32;
    fn RegDeleteKeyW(root: Handle, name: *const u16) -> i32;
    fn RegQueryInfoKeyW(
        key: Handle,
        class: *mut u16,
        class_size: *mut u32,
        reserved: *mut u32,
        children: *mut u32,
        child_len: *mut u32,
        class_len: *mut u32,
        values: *mut u32,
        name_len: *mut u32,
        data_len: *mut u32,
        security: *mut u32,
        last_write: Handle,
    ) -> i32;
    fn RegQueryValueExW(
        key: Handle,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        size: *mut u32,
    ) -> i32;
    fn RegSetValueExW(key: Handle, name: *const u16, reserved: u32, kind: u32, data: *const u8, size: u32) -> i32;
    fn RegDeleteValueW(key: Handle, name: *const u16) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attributes: Handle, initial_owner: i32, name: *const u16) -> Handle;
    fn WaitForSingleObject(handle: Handle, timeout: u32) -> u32;
    fn ReleaseMutex(handle: Handle) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHChangeNotify(event: u32, flags: u32, item1: *const c_void, item2: *const c_void);
    fn SHParseDisplayName(
        path: *const u16,
        context: Handle,
        result: *mut Handle,
        attrs: u32,
        out_attrs: *mut u32,
    ) -> i32;
    fn SHOpenFolderAndSelectItems(folder: Handle, count: u32, items: *const Handle, flags: u32) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: Handle, mode: u32) -> i32;
    fn CoUninitialize();
    fn CoTaskMemFree(mem: Handle);
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn check(status: i32) -> Result<()> {
    if status == 0 { Ok(()) } else { Err(ShellError::Registry(status as u32)) }
}

struct Key(Handle);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

struct WindowsStore(Handle);

#[cfg(test)]
pub(super) fn isolated_hive(test: impl FnOnce(&mut dyn Registry)) {
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegLoadAppKeyW(path: *const u16, out: *mut Handle, access: u32, options: u32, reserved: u32) -> i32;
    }
    let root = std::env::temp_dir().join(format!("faska-hive-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let path: Vec<_> = root.join("classes.dat").as_os_str().encode_wide().chain([0]).collect();
    let mut handle = null_mut();
    // REG_PROCESS_APPKEY: временный улей открыт только в этом процессе.
    check(unsafe { RegLoadAppKeyW(path.as_ptr(), &mut handle, 0xf003f, 1, 0) }).unwrap();
    let hive = Key(handle);
    let mut store = WindowsStore(hive.0);
    store.create_new(r"Software\Classes").unwrap();
    test(&mut store);
    drop(hive);
    std::fs::remove_dir_all(root).unwrap();
}

impl WindowsStore {
    fn open(&self, key: &str, access: u32) -> Result<Option<Key>> {
        let mut out = null_mut();
        let status = unsafe { RegOpenKeyExW(self.0, wide(key).as_ptr(), 0, access, &mut out) };
        if status == MISSING {
            return Ok(None);
        }
        check(status)?;
        Ok(Some(Key(out)))
    }
}

impl Registry for WindowsStore {
    fn shape(&self, key: &str) -> Result<Option<(u32, u32)>> {
        let Some(handle) = self.open(key, KEY_READ)? else { return Ok(None) };
        let (mut children, mut values) = (0, 0);
        check(unsafe {
            RegQueryInfoKeyW(
                handle.0,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut children,
                null_mut(),
                null_mut(),
                &mut values,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        })?;
        Ok(Some((values, children)))
    }

    fn get(&self, key: &str, name: &str) -> Result<Option<String>> {
        let Some(handle) = self.open(key, KEY_READ)? else { return Ok(None) };
        let name = wide(name);
        let (mut kind, mut bytes) = (0, 0);
        let query = |data, kind: &mut u32, bytes: &mut u32| unsafe {
            RegQueryValueExW(handle.0, name.as_ptr(), null_mut(), kind, data, bytes)
        };
        match query(null_mut(), &mut kind, &mut bytes) {
            MISSING => return Ok(None),
            status => check(status)?,
        }
        if kind != REG_SZ || !(2..=256 * 1024).contains(&bytes) || !bytes.is_multiple_of(2) {
            return Err(ShellError::Changed);
        }
        let mut units = vec![0u16; (bytes / 2) as usize];
        let size = bytes;
        match query(units.as_mut_ptr().cast(), &mut kind, &mut bytes) {
            MISSING | MORE_DATA => return Err(ShellError::Changed),
            status => check(status)?,
        }
        if kind != REG_SZ || bytes != size || units.pop() != Some(0) || units.contains(&0) {
            return Err(ShellError::Changed);
        }
        String::from_utf16(&units).map(Some).map_err(|_| ShellError::Changed)
    }

    fn create_new(&mut self, key: &str) -> Result<()> {
        let mut out = null_mut();
        let mut disposition = 0;
        check(unsafe {
            RegCreateKeyExW(
                self.0,
                wide(key).as_ptr(),
                0,
                null_mut(),
                0,
                KEY_READ,
                null_mut(),
                &mut out,
                &mut disposition,
            )
        })?;
        drop(Key(out));
        if disposition != 1 {
            return Err(ShellError::Changed);
        }
        Ok(())
    }

    fn delete_empty(&mut self, key: &str) -> Result<()> {
        // RegDeleteKeyW сам откажет при наличии дочерних ключей, но не значений.
        if self.shape(key)? != Some((0, 0)) {
            return Err(ShellError::Changed);
        }
        check(unsafe { RegDeleteKeyW(self.0, wide(key).as_ptr()) })
    }

    fn set(&mut self, key: &str, name: &str, value: Option<&str>) -> Result<()> {
        let handle = self.open(key, SET_VALUE)?.ok_or(ShellError::Changed)?;
        let name = wide(name);
        check(if let Some(value) = value {
            let units = wide(value);
            let bytes = u32::try_from(units.len() * 2).map_err(|_| ShellError::InvalidExePath)?;
            unsafe { RegSetValueExW(handle.0, name.as_ptr(), 0, REG_SZ, units.as_ptr().cast(), bytes) }
        } else {
            unsafe { RegDeleteValueW(handle.0, name.as_ptr()) }
        })
    }
}

struct Lock(Handle);
impl Lock {
    fn acquire() -> Result<Self> {
        let mutex = unsafe { CreateMutexW(null_mut(), 0, wide(r"Local\AgitAngst.Faska.Explorer").as_ptr()) };
        if mutex.is_null() {
            return Err(ShellError::Registry(std::io::Error::last_os_error().raw_os_error().unwrap_or(1) as u32));
        }
        match unsafe { WaitForSingleObject(mutex, 3000) } {
            0 | 0x80 => Ok(Self(mutex)),
            code => {
                unsafe { CloseHandle(mutex) };
                Err(ShellError::Registry(code))
            }
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

/// `None` — только чтение. Отключение не загружает F3D и обходит все шесть
/// расширений независимо от текущей установки модулей чтения.
pub fn manage(action: Option<ExplorerAction>, language: LanguageArg, enabled: &[&str]) -> Result<ExplorerState> {
    let exe = std::env::current_exe().map_err(|_| ShellError::InvalidExePath)?;
    let label = match language {
        LanguageArg::Ru => RU_LABEL,
        LanguageArg::En => EN_LABEL,
    };
    let _lock = Lock::acquire()?;
    let current_user = (-2_147_483_647isize) as Handle; // HKEY_CURRENT_USER
    let result = store::run(&mut WindowsStore(current_user), &exe, label, enabled, action);
    if action.is_some() && (result.is_ok() || result == Err(ShellError::RollbackFailed)) {
        unsafe { SHChangeNotify(0x0800_0000, 0, null(), null()) }; // SHCNE_ASSOCCHANGED
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevealError {
    Missing,
    Shell,
}

/// Нулевое число элементов в SHOpenFolderAndSelectItems означает: выделить
/// сам переданный объект в его родительской папке. Путь не входит в командную строку.
pub fn reveal_in_explorer(path: &Path) -> std::result::Result<(), RevealError> {
    if !crate::resources::local_path(path) || !path.is_file() {
        return Err(RevealError::Missing);
    }
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let init = unsafe { CoInitializeEx(null_mut(), 2) };
    if init < 0 && init as u32 != 0x80010106 {
        return Err(RevealError::Shell);
    }
    let mut item = null_mut();
    let ok = unsafe {
        let parsed = SHParseDisplayName(name.as_ptr(), null_mut(), &mut item, 0, null_mut());
        let success = parsed >= 0 && !item.is_null() && SHOpenFolderAndSelectItems(item, 0, null(), 0) >= 0;
        CoTaskMemFree(item);
        if init >= 0 {
            CoUninitialize();
        }
        success
    };
    if ok {
        Ok(())
    } else if !path.is_file() {
        Err(RevealError::Missing)
    } else {
        Err(RevealError::Shell)
    }
}
