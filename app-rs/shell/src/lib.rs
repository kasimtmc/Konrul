//! konrul_shell.dll: Konrul's entries in Windows 11's new right-click menu (which shows only packaged apps'
//! IExplorerCommand handlers; the classic menu keeps the registry's verbs). The C++ app's shell_menu_windows.cpp.
//!   "Konrul ile gönder": on files and folders, runs `konrul.exe --send <paths…>`.
//!   "Konrul'dan yapıştır": on a folder or a folder's empty space, runs `konrul.exe --paste-here <folder>`.
//! Explorer loads it through the sparse package's COM server (app/packaging/windows/shell).

/// A command line's argument, quoted as CommandLineToArgvW reads it back.
pub fn quoted(arg: &[u16]) -> Vec<u16> {
    let (quote, slash) = (b'"' as u16, b'\\' as u16);
    let mut out = vec![quote];
    let mut slashes = 0;
    for &c in arg {
        if c == slash {
            slashes += 1;
            continue;
        }
        let n = if c == quote { slashes * 2 + 1 } else { slashes };
        out.extend(std::iter::repeat_n(slash, n));
        slashes = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n(slash, slashes * 2));
    out.push(quote);
    out
}

#[cfg(windows)]
mod com {
    use super::quoted;
    use core::ffi::c_void;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, CloseHandle, E_FAIL, E_NOTIMPL, E_OUTOFMEMORY, HMODULE, S_FALSE, S_OK};
    use windows::Win32::Globalization::GetUserDefaultUILanguage;
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
    use windows::Win32::System::Com::{CoTaskMemAlloc, CoTaskMemFree, IBindCtx, IClassFactory, IClassFactory_Impl, IServiceProvider};
    use windows::Win32::System::LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW};
    use windows::Win32::System::Ole::{IObjectWithSite, IObjectWithSite_Impl};
    use windows::Win32::System::Threading::{CreateProcessW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW};
    use windows::Win32::UI::Shell::{
        ECF_DEFAULT, ECS_ENABLED, ECS_HIDDEN, IEnumExplorerCommand, IExplorerCommand, IExplorerCommand_Impl, IFolderView, IShellBrowser, IShellItem,
        IShellItemArray, SID_STopLevelBrowser, SIGDN_FILESYSPATH,
    };
    use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR, Ref, Result, implement};

    // {6B1F2D8A-4C3E-4F0B-9A71-3E5D2C8B1A01} and {…02}: the same in AppxManifest.xml.
    const SEND: GUID = GUID::from_u128(0x6b1f2d8a_4c3e_4f0b_9a71_3e5d2c8b1a01);
    const PASTE: GUID = GUID::from_u128(0x6b1f2d8a_4c3e_4f0b_9a71_3e5d2c8b1a02);

    /// Objects alive and LockServer's locks: while any, the DLL stays loaded.
    static OBJECTS: AtomicIsize = AtomicIsize::new(0);
    static LOCKS: AtomicIsize = AtomicIsize::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn nul(mut s: Vec<u16>) -> Vec<u16> {
        s.push(0);
        s
    }

    /// This DLL's folder.
    fn module_dir() -> Vec<u16> {
        let mut module = HMODULE::default();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        let here = module_dir as *const () as *const u16;
        if unsafe { GetModuleHandleExW(flags, PCWSTR(here), &mut module) }.is_err() {
            return Vec::new();
        }
        let mut path = vec![0u16; 32768];
        let n = unsafe { GetModuleFileNameW(Some(module), &mut path) } as usize;
        path.truncate(n);
        parent(&path)
    }

    fn parent(path: &[u16]) -> Vec<u16> {
        match path.iter().rposition(|&c| c == b'\\' as u16) {
            Some(i) => path[..i].to_vec(),
            None => path.to_vec(),
        }
    }

    fn join(dir: &[u16], name: &str) -> Vec<u16> {
        let mut out = dir.to_vec();
        out.push(b'\\' as u16);
        out.extend(wide(name));
        out
    }

    fn attributes(path: &[u16]) -> u32 {
        let path = nul(path.to_vec());
        unsafe { GetFileAttributesW(PCWSTR(path.as_ptr())) }
    }

    /// konrul.exe's folder: the install folder, this DLL's or the one above it (shell\, the package's root).
    fn app_dir() -> Vec<u16> {
        let dir = module_dir();
        if attributes(&join(&dir, "konrul.exe")) == INVALID_FILE_ATTRIBUTES { parent(&dir) } else { dir }
    }

    fn turkish() -> bool {
        let language = unsafe { GetUserDefaultUILanguage() };
        language & 0x3ff == 0x1f // (LANG_TURKISH)
    }

    /// A string Explorer frees (CoTaskMemFree).
    fn co_string(s: &[u16]) -> Result<PWSTR> {
        let out = unsafe { CoTaskMemAlloc((s.len() + 1) * 2) } as *mut u16;
        if out.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        unsafe {
            std::ptr::copy_nonoverlapping(s.as_ptr(), out, s.len());
            *out.add(s.len()) = 0;
        }
        Ok(PWSTR(out))
    }

    fn path_of(item: &IShellItem) -> Option<Vec<u16>> {
        let path = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
        let out = unsafe { path.as_wide() }.to_vec();
        unsafe { CoTaskMemFree(Some(path.0 as *const c_void)) };
        Some(out)
    }

    fn paths_of(items: Option<&IShellItemArray>) -> Vec<Vec<u16>> {
        let Some(items) = items else { return Vec::new() };
        let count = unsafe { items.GetCount() }.unwrap_or(0);
        (0..count).filter_map(|i| unsafe { items.GetItemAt(i) }.ok()).filter_map(|item| path_of(&item)).collect()
    }

    /// Runs konrul.exe with `args`.
    fn run(args: &[u16]) {
        let dir = app_dir();
        let exe = join(&dir, "konrul.exe");
        let mut line = quoted(&exe);
        line.push(b' ' as u16);
        line.extend_from_slice(args);
        let (exe, mut line, dir) = (nul(exe), nul(line), nul(dir));
        let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        let started = unsafe {
            CreateProcessW(
                PCWSTR(exe.as_ptr()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                false,
                PROCESS_CREATION_FLAGS(0),
                None,
                PCWSTR(dir.as_ptr()),
                &si,
                &mut pi,
            )
        };
        if started.is_ok() {
            unsafe {
                let _ = CloseHandle(pi.hThread);
                let _ = CloseHandle(pi.hProcess);
            }
        }
    }

    #[implement(IExplorerCommand, IObjectWithSite)]
    struct Command {
        paste: bool,
        site: Mutex<Option<IUnknown>>,
    }

    impl Command {
        fn new(paste: bool) -> Self {
            OBJECTS.fetch_add(1, Ordering::SeqCst);
            Command { paste, site: Mutex::new(None) }
        }

        /// The paths it acts on: the items; a folder's empty space gives none, the folder is the window's (its
        /// site's view).
        fn targets(&self, items: Option<&IShellItemArray>) -> Vec<Vec<u16>> {
            let paths = paths_of(items);
            if !paths.is_empty() || !self.paste {
                return paths;
            }
            let site = self.site.lock().ok().and_then(|s| s.clone());
            let folder = site.and_then(|site| unsafe {
                let services: IServiceProvider = site.cast().ok()?;
                let browser: IShellBrowser = services.QueryService(&SID_STopLevelBrowser).ok()?;
                let view: IFolderView = browser.QueryActiveShellView().ok()?.cast().ok()?;
                let folder: IShellItem = view.GetFolder().ok()?;
                path_of(&folder)
            });
            folder.into_iter().collect()
        }
    }

    impl Drop for Command {
        fn drop(&mut self) {
            OBJECTS.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl IExplorerCommand_Impl for Command_Impl {
        fn GetTitle(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
            let title = match (self.paste, turkish()) {
                (true, true) => "Konrul'dan yapıştır",
                (true, false) => "Paste from Konrul",
                (false, true) => "Konrul ile gönder",
                (false, false) => "Send with Konrul",
            };
            co_string(&wide(title))
        }

        fn GetIcon(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
            let mut icon = join(&app_dir(), "konrul.exe");
            icon.extend(wide(",0"));
            co_string(&icon)
        }

        fn GetToolTip(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
            Err(E_NOTIMPL.into())
        }

        fn GetCanonicalName(&self) -> Result<GUID> {
            Ok(if self.paste { PASTE } else { SEND })
        }

        fn GetState(&self, items: Ref<IShellItemArray>, _ok_to_be_slow: BOOL) -> Result<u32> {
            let items = items.as_ref();
            // (paste: one folder; send: something that is a file system path)
            let paths = self.targets(items);
            // (a folder's empty space before the menu's site is set: shown, the folder found on Invoke)
            if self.paste && paths.is_empty() && items.is_none() {
                return Ok(ECS_ENABLED.0 as u32);
            }
            let shown = if self.paste {
                let a = paths.first().map(|p| attributes(p)).unwrap_or(INVALID_FILE_ATTRIBUTES);
                paths.len() == 1 && a != INVALID_FILE_ATTRIBUTES && a & FILE_ATTRIBUTE_DIRECTORY.0 != 0
            } else {
                !paths.is_empty()
            };
            Ok(if shown { ECS_ENABLED.0 as u32 } else { ECS_HIDDEN.0 as u32 })
        }

        fn Invoke(&self, items: Ref<IShellItemArray>, _bind: Ref<IBindCtx>) -> Result<()> {
            let paths = self.targets(items.as_ref());
            if paths.is_empty() {
                return Ok(());
            }
            let mut args = wide(if self.paste { "--paste-here" } else { "--send" });
            for p in if self.paste { &paths[..1] } else { &paths[..] } {
                args.push(b' ' as u16);
                args.extend(quoted(p));
            }
            run(&args);
            Ok(())
        }

        fn GetFlags(&self) -> Result<u32> {
            Ok(ECF_DEFAULT.0 as u32)
        }

        fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
            Err(E_NOTIMPL.into())
        }
    }

    impl IObjectWithSite_Impl for Command_Impl {
        fn SetSite(&self, site: Ref<IUnknown>) -> Result<()> {
            if let Ok(mut s) = self.site.lock() {
                *s = site.as_ref().cloned();
            }
            Ok(())
        }

        fn GetSite(&self, riid: *const GUID, out: *mut *mut c_void) -> Result<()> {
            let site = self.site.lock().ok().and_then(|s| s.clone());
            match site {
                Some(site) => unsafe { site.query(riid, out).ok() },
                None => {
                    if !out.is_null() {
                        unsafe { *out = std::ptr::null_mut() };
                    }
                    Err(E_FAIL.into())
                }
            }
        }
    }

    #[implement(IClassFactory)]
    struct Factory {
        paste: bool,
    }

    impl Factory {
        fn new(paste: bool) -> Self {
            OBJECTS.fetch_add(1, Ordering::SeqCst);
            Factory { paste }
        }
    }

    impl Drop for Factory {
        fn drop(&mut self) {
            OBJECTS.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl IClassFactory_Impl for Factory_Impl {
        fn CreateInstance(&self, outer: Ref<IUnknown>, riid: *const GUID, out: *mut *mut c_void) -> Result<()> {
            if out.is_null() {
                return Err(windows::Win32::Foundation::E_POINTER.into());
            }
            unsafe { *out = std::ptr::null_mut() };
            if outer.is_some() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let command: IExplorerCommand = Command::new(self.paste).into();
            unsafe { command.query(riid, out).ok() }
        }

        fn LockServer(&self, lock: BOOL) -> Result<()> {
            LOCKS.fetch_add(if lock.as_bool() { 1 } else { -1 }, Ordering::SeqCst);
            Ok(())
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllGetClassObject(clsid: *const GUID, riid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() || clsid.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        unsafe { *out = std::ptr::null_mut() };
        let clsid = unsafe { *clsid };
        if clsid != SEND && clsid != PASTE {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = Factory::new(clsid == PASTE).into();
        unsafe { factory.query(riid, out) }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn DllCanUnloadNow() -> HRESULT {
        if OBJECTS.load(Ordering::SeqCst) == 0 && LOCKS.load(Ordering::SeqCst) <= 0 { S_OK } else { S_FALSE }
    }
}

#[cfg(test)]
mod tests {
    fn q(s: &str) -> String {
        String::from_utf16(&super::quoted(&s.encode_utf16().collect::<Vec<_>>())).unwrap()
    }

    #[test]
    fn quoting() {
        assert_eq!(q(r"C:\Users\a b\x.txt"), r#""C:\Users\a b\x.txt""#);
        assert_eq!(q(r"C:\dir\"), r#""C:\dir\\""#);
        assert_eq!(q(r#"a"b"#), r#""a\"b""#);
        assert_eq!(q(r#"a\"b"#), r#""a\\\"b""#);
    }
}
