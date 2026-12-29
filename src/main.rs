#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::{
    cell::RefCell,
    collections::VecDeque,
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering},
        mpsc, Arc, Mutex, Once,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{s, w, Error, Result, PCSTR, PCWSTR, PWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO,
            MONITOR_DEFAULTTONEAREST,
        },
        Security::{
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            EqualSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        },
        Storage::FileSystem::{
            CreateFileW, GetDriveTypeW, GetFileInformationByHandle, GetFileVersionInfoSizeW,
            GetFileVersionInfoW, GetFinalPathNameByHandleW, VerQueryValueW,
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
            READ_CONTROL, VOLUME_NAME_DOS,
        },
        System::{
            Com::*,
            LibraryLoader::*,
            Memory::{SetProcessWorkingSetSizeEx, SETPROCESSWORKINGSETSIZEEX_FLAGS},
            Registry::*,
            RemoteDesktop::*,
            SystemInformation::GetWindowsDirectoryW,
            SystemServices::*,
            Threading::*,
            WindowsProgramming::DRIVE_REMOTE,
        },
        UI::{
            Accessibility::*,
            Controls::{
                InitCommonControls, SetWindowTheme, TOOLTIPS_CLASSW, TTF_ABSOLUTE, TTF_TRACK,
                TTM_ADDTOOLW, TTM_GETBUBBLESIZE, TTM_SETMAXTIPWIDTH, TTM_TRACKACTIVATE,
                TTM_TRACKPOSITION, TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP, TTS_NOANIMATE, TTS_NOFADE,
                TTS_NOPREFIX, TTTOOLINFOW,
            },
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
};

const NAME: PCWSTR = w!("TransparentBar");
const SUPPORT_URL: PCWSTR = w!("https://yapp.ink/raflyf");
const WINDOW_CLASS: PCWSTR = w!("TransparentBar.Window");
const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const SETTINGS_KEY: PCWSTR = w!(r"Software\TransparentBar");
const CONNECTOR_VALUE: PCWSTR = w!("TaskbarConnector");
const SOLID_MAXIMIZED_VALUE: PCWSTR = w!("SolidOnMaximize");
const PAUSE_VALUE: PCWSTR = w!("PauseTransparency");
const BACKGROUND_MODE_VALUE: PCWSTR = w!("BackgroundEffect");
const BACKGROUND_OPACITY_VALUE: PCWSTR = w!("BackgroundOpacity");
const AUTO_UPDATE_VALUE: PCWSTR = w!("CheckUpdatesAtStartup");
const DEFAULT_BACKGROUND_OPACITY: u32 = 60;
const BACKGROUND_OPACITY_PRESETS: [u32; 4] = [20, 40, 60, 80];
const TRAY_MESSAGE: u32 = WM_APP + 1;
const MENU_MESSAGE: u32 = WM_APP + 4;
const UPDATE_MESSAGE: u32 = WM_APP + 6;
const POWER_PAUSE_MESSAGE: u32 = WM_APP + 7;
const POWER_RESUME_MESSAGE: u32 = WM_APP + 8;
const IPC_COMMAND_MESSAGE: u32 = WM_APP + 9;
const UPDATE_DOWNLOAD_MESSAGE: u32 = WM_APP + 10;
const CONNECTOR_FAST_MS: u32 = 16;
const CONNECTOR_SETTLED_MS: u32 = 64;
const CONNECTOR_QUIESCENT_MS: u32 = 250;
const STARTUP: usize = 1;
const ABOUT: usize = 2;
const EXIT: usize = 3;
const CONNECTOR: usize = 4;
const UPDATE: usize = 5;
const SUPPORT: usize = 8;
const AUTO_UPDATE: usize = 10;
const SOLID_MAXIMIZED: usize = 11;
const PAUSE_TRANSPARENCY: usize = 12;
const BACKGROUND_TRANSPARENT: usize = 13;
const BACKGROUND_BLUR: usize = 14;
const BACKGROUND_ACRYLIC: usize = 15;
const BACKGROUND_OPACITY: usize = 16;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const REFRESH_TIMER_ID: usize = 1;
const CONNECTOR_TIMER_ID: usize = 2;
const CONNECTOR_IDLE_MS: u32 = 1000;
const RECONNECT_COOLDOWN: Duration = Duration::from_secs(3);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static MAIN_HWND: AtomicUsize = AtomicUsize::new(0);
static CONNECTOR_ENABLED: AtomicBool = AtomicBool::new(false);
static SOLID_MAXIMIZED_ENABLED: AtomicBool = AtomicBool::new(false);
static SOLID_ACTIVE: AtomicBool = AtomicBool::new(false);
static CONNECTOR_VISIBLE: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
static SETTINGS_DIRTY: AtomicBool = AtomicBool::new(false);
static DISPLAY_REFRESH_STEPS: AtomicU8 = AtomicU8::new(0);
static NEEDS_LEGACY_REFRESH: AtomicBool = AtomicBool::new(true);
static CONNECTOR_TIMER_MS: AtomicU32 = AtomicU32::new(0);

mod connector;
mod icon;
mod menu_ipc;
mod protocol;
mod updater;
use protocol::{
    event_name, format_init_data, generate_session_token, BackgroundMode, InitializeXaml,
    OwnerSecurityAttributes, SolidState, StatusChannel, BRIDGE_CLSID, BRIDGE_FILE,
    MAX_SOLID_MONITORS,
};
static RESTART: AtomicBool = AtomicBool::new(false);

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct OwnedSd(PSECURITY_DESCRIPTOR);
impl Drop for OwnedSd {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(self.0 .0));
            }
        }
    }
}

fn harden_process() {
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
        let _ = SetDllDirectoryW(w!(""));

        let mut ext_policy = PROCESS_MITIGATION_EXTENSION_POINT_DISABLE_POLICY::default();
        // Bit 0: DisableExtensionPoints = 1
        ext_policy.Anonymous.Flags = 1;
        let _ = SetProcessMitigationPolicy(
            ProcessExtensionPointDisablePolicy,
            (&ext_policy as *const PROCESS_MITIGATION_EXTENSION_POINT_DISABLE_POLICY).cast(),
            std::mem::size_of::<PROCESS_MITIGATION_EXTENSION_POINT_DISABLE_POLICY>(),
        );

        let mut img_policy = PROCESS_MITIGATION_IMAGE_LOAD_POLICY::default();
        // Bit 0: NoRemoteImages = 1, Bit 1: NoLowMandatoryLabelImages = 1
        img_policy.Anonymous.Flags = 0b11;
        let _ = SetProcessMitigationPolicy(
            ProcessImageLoadPolicy,
            (&img_policy as *const PROCESS_MITIGATION_IMAGE_LOAD_POLICY).cast(),
            std::mem::size_of::<PROCESS_MITIGATION_IMAGE_LOAD_POLICY>(),
        );
    }
}

fn normalize_win32_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('\0');
    let stripped = trimmed
        .strip_prefix(r"\\?\")
        .unwrap_or(trimmed)
        .replace('/', "\\");
    stripped.to_lowercase()
}

fn strip_extended_prefix(path: &str) -> PathBuf {
    PathBuf::from(path.strip_prefix(r"\\?\").unwrap_or(path))
}

fn is_expected_explorer_path(actual: &str, windows_dir: &str) -> bool {
    let base = normalize_win32_path(windows_dir);
    let base = base.trim_end_matches('\\');
    if base.is_empty() {
        return false;
    }
    let expected = format!(r"{base}\explorer.exe");
    normalize_win32_path(actual) == expected
}

fn verify_explorer_process(pid: u32) -> Result<()> {
    if pid == 0 {
        return Err(Error::from(E_ACCESSDENIED));
    }
    unsafe {
        let process = OwnedHandle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?);
        let mut image_buf = vec![0u16; 1024];
        let mut image_len = image_buf.len() as u32;
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_FORMAT(0),
            PWSTR(image_buf.as_mut_ptr()),
            &mut image_len,
        )?;
        let actual = String::from_utf16_lossy(&image_buf[..image_len as usize]);

        let mut win_buf = [0u16; 512];
        let win_len = GetWindowsDirectoryW(Some(&mut win_buf)) as usize;
        if win_len == 0 || win_len >= win_buf.len() {
            return Err(Error::from_win32());
        }
        let windows_dir = String::from_utf16_lossy(&win_buf[..win_len]);
        if !is_expected_explorer_path(&actual, &windows_dir) {
            return Err(Error::new(
                E_ACCESSDENIED,
                "Target taskbar window does not belong to Windows Explorer.",
            ));
        }
    }
    Ok(())
}

fn final_path_by_handle(handle: HANDLE) -> Result<String> {
    unsafe {
        let mut buf = vec![0u16; 1024];
        let len = GetFinalPathNameByHandleW(handle, &mut buf, VOLUME_NAME_DOS) as usize;
        if len == 0 {
            return Err(Error::from_win32());
        }
        if len >= buf.len() {
            buf.resize(len + 1, 0);
            let len = GetFinalPathNameByHandleW(handle, &mut buf, VOLUME_NAME_DOS) as usize;
            if len == 0 || len >= buf.len() {
                return Err(Error::from_win32());
            }
            return Ok(String::from_utf16_lossy(&buf[..len]));
        }
        Ok(String::from_utf16_lossy(&buf[..len]))
    }
}

fn reject_remote_or_unc_path(canonical_path: &str) -> Result<()> {
    let stripped = canonical_path
        .strip_prefix(r"\\?\")
        .unwrap_or(canonical_path);
    if stripped.starts_with(r"\\") || stripped.to_ascii_uppercase().starts_with(r"UNC\") {
        return Err(Error::new(
            E_ACCESSDENIED,
            "Bridge DLL cannot be loaded from a network or UNC location.",
        ));
    }
    let bytes = stripped.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\' {
        return Err(Error::new(
            E_ACCESSDENIED,
            "Bridge DLL must reside on a local drive.",
        ));
    }
    let root: Vec<u16> = format!("{}:\\", bytes[0] as char)
        .encode_utf16()
        .chain([0])
        .collect();
    let drive_type = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    if drive_type == DRIVE_REMOTE || drive_type <= 1 {
        return Err(Error::new(
            E_ACCESSDENIED,
            "Bridge DLL cannot be loaded from a remote drive.",
        ));
    }
    Ok(())
}

fn file_owner_sid(handle: HANDLE) -> Result<(OwnedSd, PSID)> {
    unsafe {
        let mut owner = PSID::default();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let err = GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut sd),
        );
        if err != ERROR_SUCCESS {
            return Err(Error::from(err.to_hresult()));
        }
        let sd = OwnedSd(sd);
        if owner.is_invalid() {
            return Err(Error::from(E_ACCESSDENIED));
        }
        Ok((sd, owner))
    }
}

#[cfg(target_env = "msvc")]
fn query_version_string(block: &[u8], sub_block: PCWSTR) -> Option<String> {
    unsafe {
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        if !VerQueryValueW(block.as_ptr().cast(), sub_block, &mut ptr, &mut len).as_bool()
            || ptr.is_null()
            || len == 0
        {
            return None;
        }
        let slice = std::slice::from_raw_parts(ptr.cast::<u16>(), len as usize);
        let nul = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        Some(String::from_utf16_lossy(&slice[..nul]))
    }
}

#[cfg(target_env = "msvc")]
fn verify_bridge_version_resource(path: &Path) -> Result<()> {
    let path_wide = wide(path.as_os_str());
    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(PCWSTR(path_wide.as_ptr()), Some(&mut handle));
        if size == 0 {
            return Err(Error::new(
                E_ACCESSDENIED,
                "Bridge DLL is missing required PE version metadata.",
            ));
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(
            PCWSTR(path_wide.as_ptr()),
            handle,
            size,
            block.as_mut_ptr().cast(),
        )?;
        let product = query_version_string(&block, w!(r"\StringFileInfo\040904b0\ProductName"));
        let internal = query_version_string(&block, w!(r"\StringFileInfo\040904b0\InternalName"));
        let version = query_version_string(&block, w!(r"\StringFileInfo\040904b0\FileVersion"));
        if product.as_deref() != Some("TransparentBar")
            || internal.as_deref() != Some("transparentbar_bridge")
            || version.as_deref() != Some(env!("CARGO_PKG_VERSION"))
        {
            return Err(Error::new(
                E_ACCESSDENIED,
                "Bridge DLL version stamp does not match this TransparentBar build.",
            ));
        }
    }
    Ok(())
}

fn verify_bridge_dll() -> Result<(PathBuf, OwnedHandle)> {
    let exe_path = std::env::current_exe()?;
    let exe_dir = exe_path
        .parent()
        .ok_or_else(|| Error::new(E_FAIL, "Could not resolve application directory."))?;
    let exe_dir_wide = wide(exe_dir.as_os_str());
    let dir_handle = OwnedHandle(unsafe {
        CreateFileW(
            PCWSTR(exe_dir_wide.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )?
    });
    let mut dir_info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe {
        GetFileInformationByHandle(dir_handle.0, &mut dir_info)?;
    }
    if (dir_info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
        || (dir_info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) == 0
    {
        return Err(Error::new(
            E_ACCESSDENIED,
            "Application directory cannot be a symlink or reparse point.",
        ));
    }
    let canonical_dir = final_path_by_handle(dir_handle.0)?;
    reject_remote_or_unc_path(&canonical_dir)?;

    let exe_wide = wide(exe_path.as_os_str());
    let exe_handle = OwnedHandle(unsafe {
        CreateFileW(
            PCWSTR(exe_wide.as_ptr()),
            READ_CONTROL.0,
            FILE_SHARE_READ | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )?
    });
    let (_exe_sd, exe_owner) = file_owner_sid(exe_handle.0)?;

    let bridge_candidate = exe_dir.join(BRIDGE_FILE);
    let bridge_wide = wide(bridge_candidate.as_os_str());
    // Hold FILE_SHARE_READ only (no write/delete share) across verification and injection to eliminate TOCTOU.
    let bridge_handle = OwnedHandle(unsafe {
        CreateFileW(
            PCWSTR(bridge_wide.as_ptr()),
            FILE_READ_DATA.0 | FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0,
            FILE_SHARE_READ,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
        .map_err(|err| {
            protocol::trace(&format!(
                "Host.BridgeOpenFailed path={} err={err}",
                bridge_candidate.display()
            ));
            Error::new(
                E_FAIL,
                format!("{BRIDGE_FILE} must be in the application folder."),
            )
        })?
    });

    let mut bridge_info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe {
        GetFileInformationByHandle(bridge_handle.0, &mut bridge_info)?;
    }
    if (bridge_info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
        || (bridge_info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
        || (bridge_info.nFileSizeHigh == 0 && bridge_info.nFileSizeLow == 0)
    {
        return Err(Error::new(
            E_ACCESSDENIED,
            "Bridge DLL is invalid or uses a disallowed reparse point.",
        ));
    }

    let canonical_bridge = final_path_by_handle(bridge_handle.0)?;
    reject_remote_or_unc_path(&canonical_bridge)?;
    let bridge_clean = strip_extended_prefix(&canonical_bridge);
    let dir_clean = strip_extended_prefix(&canonical_dir);
    let same_dir = bridge_clean.parent().is_some_and(|parent| {
        normalize_win32_path(&parent.to_string_lossy())
            == normalize_win32_path(&dir_clean.to_string_lossy())
    });
    let same_name = bridge_clean
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(BRIDGE_FILE));
    if !same_dir || !same_name {
        return Err(Error::new(
            E_ACCESSDENIED,
            "Bridge DLL resolved outside the application folder.",
        ));
    }

    let (_bridge_sd, bridge_owner) = file_owner_sid(bridge_handle.0)?;
    let token_buf = protocol::current_user_token_buffer()?;
    let current_sid = protocol::token_user_sid(&token_buf)?;
    let owner_ok = unsafe {
        EqualSid(bridge_owner, current_sid).is_ok() || EqualSid(bridge_owner, exe_owner).is_ok()
    };
    if !owner_ok {
        return Err(Error::new(
            E_ACCESSDENIED,
            "Bridge DLL owner does not match the current user or application binary.",
        ));
    }

    #[cfg(target_env = "msvc")]
    verify_bridge_version_resource(&bridge_clean)?;

    Ok((bridge_clean, bridge_handle))
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct AccentPolicy {
    state: i32,
    flags: i32,
    color: u32,
    animation: i32,
}
#[repr(C)]
struct CompositionData {
    attribute: i32,
    data: *mut c_void,
    size: usize,
}
type Composition = unsafe extern "system" fn(HWND, *mut CompositionData) -> BOOL;

struct XamlSession {
    ready: HANDLE,
    failed: HANDLE,
    stop: HANDLE,
    done: HANDLE,
    policy: HANDLE,
    status: StatusChannel,
}
impl XamlSession {
    fn connect(generation: u32, initial_policy: SolidState) -> Result<Self> {
        unsafe {
            let hwnd = FindWindowW(w!("Shell_TrayWnd"), None)?;
            let mut shell = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut shell));
            if shell == 0 {
                return Err(Error::from(E_FAIL));
            }
            verify_explorer_process(shell)?;

            let host = GetCurrentProcessId();
            let inspect = std::env::args().any(|arg| arg == "--diagnose");
            let token = generate_session_token()?;
            let security = OwnerSecurityAttributes::current_user()?;
            let create = |kind: &str, manual: bool| -> Result<HANDLE> {
                let name = event_name(&token, kind);
                CreateEventW(
                    Some(security.as_ptr()),
                    manual,
                    false,
                    PCWSTR(name.as_ptr()),
                )
            };
            let mut session = Self {
                ready: HANDLE::default(),
                failed: HANDLE::default(),
                stop: HANDLE::default(),
                done: HANDLE::default(),
                policy: HANDLE::default(),
                status: StatusChannel::create(host, shell, generation, inspect, &token)?,
            };
            session.status.set_policy(initial_policy);
            session.ready = create("Ready", true)?;
            session.failed = create("Failed", true)?;
            session.stop = create("Stop", true)?;
            session.done = create("Done", true)?;
            // Auto-reset wake signal so host state changes wake Explorer's watcher without race.
            session.policy = create("Policy", false)?;

            let (bridge_path, _bridge_lock) = verify_bridge_dll()?;
            let module = LoadLibraryExW(
                w!("Windows.UI.Xaml.dll"),
                None,
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )?;
            let result = (|| -> Result<()> {
                let address = GetProcAddress(module, s!("InitializeXamlDiagnosticsEx"))
                    .ok_or_else(Error::from_win32)?;
                let initialize: InitializeXaml = std::mem::transmute(address);
                let bridge = wide(bridge_path.as_os_str());
                let init_str = format_init_data(host, shell, generation, inspect, &token)?;
                let init = wide(std::ffi::OsStr::new(&init_str));
                let seed = u32::from_str_radix(&token[..4], 16).unwrap_or(generation);
                let mut last_hr = E_FAIL;
                for attempt in 0..16u32 {
                    let slot = if attempt == 0 {
                        generation
                    } else {
                        seed.wrapping_add(attempt).max(1)
                    };
                    let endpoint =
                        wide(std::ffi::OsStr::new(&format!("VisualDiagConnection{slot}")));
                    let hr = initialize(
                        PCWSTR(endpoint.as_ptr()),
                        shell,
                        PCWSTR::null(),
                        PCWSTR(bridge.as_ptr()),
                        BRIDGE_CLSID,
                        PCWSTR(init.as_ptr()),
                    );
                    if hr.is_ok() {
                        protocol::trace("Host.Initialize S_OK");
                        return Ok(());
                    }
                    last_hr = hr;
                    if hr != ERROR_ALREADY_EXISTS.to_hresult() {
                        break;
                    }
                }
                last_hr.ok()
            })();
            let _ = FreeLibrary(module);
            result?;
            Ok(session)
        }
    }
    fn ready(&self) -> Result<bool> {
        unsafe {
            let code = self.status.data().error.load(Ordering::Acquire);
            if code < 0 || WaitForSingleObject(self.failed, 0) == WAIT_OBJECT_0 {
                let code = if code < 0 {
                    windows::core::HRESULT(code)
                } else {
                    E_FAIL
                };
                return Err(Error::new(
                    code,
                    format!("Bridge failed: {}", self.status.describe()),
                ));
            }
            Ok(WaitForSingleObject(self.ready, 0) == WAIT_OBJECT_0)
        }
    }
    fn set_policy(&self, policy: SolidState, force: bool) -> Result<()> {
        if !force && self.status.policy() == policy {
            return Ok(());
        }
        self.status.set_policy(policy);
        protocol::trace(&format!(
            "Host.Policy mode={:?} opacity={} tint=0x{:06X} solid_all={} monitors={}",
            policy.mode, policy.opacity, policy.tint, policy.solid_all, policy.count
        ));
        unsafe { SetEvent(self.policy) }
    }
    fn restore(&self) -> Result<()> {
        unsafe {
            SetEvent(self.stop)?;
            if WaitForSingleObject(self.done, 3000) != WAIT_OBJECT_0 {
                return Err(Error::new(
                    E_FAIL,
                    "Taskbar restoration was not confirmed. Explorer may have stopped responding.",
                ));
            }
        }
        Ok(())
    }
}
impl Drop for XamlSession {
    fn drop(&mut self) {
        unsafe {
            if !self.stop.is_invalid() {
                let _ = SetEvent(self.stop);
            }
            for handle in [self.ready, self.failed, self.stop, self.done, self.policy] {
                if !handle.is_invalid() {
                    let _ = CloseHandle(handle);
                }
            }
        }
    }
}

struct TaskbarService {
    xaml: Option<XamlSession>,
    saved: Vec<(HWND, AccentPolicy)>,
    policy: SolidState,
}

fn legacy_accent_color(opacity: u8, tint: u32) -> u32 {
    let alpha = (u32::from(opacity.min(100)) * 255 / 100).max(1);
    let r = (tint >> 16) & 0xff;
    let g = (tint >> 8) & 0xff;
    let b = tint & 0xff;
    (alpha << 24) | (b << 16) | (g << 8) | r
}

fn legacy_accent_policy(policy: SolidState) -> AccentPolicy {
    match policy.mode {
        BackgroundMode::Transparent => AccentPolicy {
            state: 2,
            flags: 0,
            color: 0,
            animation: 0,
        },
        BackgroundMode::Blur => AccentPolicy {
            state: 3,
            flags: 2,
            color: 0,
            animation: 0,
        },
        BackgroundMode::Acrylic => AccentPolicy {
            state: 4,
            flags: 0,
            color: legacy_accent_color(policy.opacity, policy.tint),
            animation: 0,
        },
    }
}
impl TaskbarService {
    fn connect(generation: u32, initial_policy: SolidState) -> Result<Self> {
        let hwnd = unsafe { FindWindowW(w!("Shell_TrayWnd"), None)? };
        let xaml = unsafe {
            FindWindowExW(
                hwnd,
                None,
                w!("Windows.UI.Composition.DesktopWindowContentBridge"),
                None,
            )
            .is_ok()
        };
        Ok(Self {
            xaml: if xaml {
                Some(XamlSession::connect(generation, initial_policy)?)
            } else {
                None
            },
            saved: Vec::new(),
            policy: initial_policy,
        })
    }
    fn apply(&mut self) -> Result<bool> {
        if let Some(session) = &self.xaml {
            return session.ready();
        }
        self.apply_legacy()
    }
    fn apply_legacy(&mut self) -> Result<bool> {
        unsafe {
            self.saved.retain(|(saved, _)| IsWindow(*saved).as_bool());
            let user32 = GetModuleHandleW(w!("user32.dll"))?;
            let address = GetProcAddress(user32, s!("SetWindowCompositionAttribute"))
                .ok_or_else(Error::from_win32)?;
            let set: Composition = std::mem::transmute(address);
            let get = GetProcAddress(user32, s!("GetWindowCompositionAttribute")).map(|address| {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Composition>(address)
            });
            for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
                let mut previous = HWND::default();
                while let Ok(hwnd) = FindWindowExW(None, previous, class, None) {
                    if IsWindowVisible(hwnd).as_bool() {
                        let existing_original = self
                            .saved
                            .iter()
                            .find(|(saved, _)| *saved == hwnd)
                            .map(|(_, original)| *original);
                        let original = if let Some(original) = existing_original {
                            original
                        } else {
                            let mut original = AccentPolicy::default();
                            if let Some(get) = get {
                                let mut data = CompositionData {
                                    attribute: 19,
                                    data: (&mut original as *mut AccentPolicy).cast(),
                                    size: std::mem::size_of::<AccentPolicy>(),
                                };
                                let _ = get(hwnd, &mut data);
                            }
                            self.saved.push((hwnd, original));
                            original
                        };
                        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                        let make_solid = self.policy.solid_all
                            || (!mon.is_invalid()
                                && self.policy.contains_monitor(mon.0 as usize as u64));
                        let mut desired = if make_solid {
                            original
                        } else {
                            legacy_accent_policy(self.policy)
                        };
                        let mut data = CompositionData {
                            attribute: 19,
                            data: (&mut desired as *mut AccentPolicy).cast(),
                            size: std::mem::size_of::<AccentPolicy>(),
                        };
                        if !set(hwnd, &mut data).as_bool() {
                            return Err(Error::new(
                                E_FAIL,
                                if make_solid {
                                    "Windows rejected legacy taskbar restoration."
                                } else {
                                    "Windows rejected legacy taskbar transparency."
                                },
                            ));
                        }
                    }
                    previous = hwnd;
                }
            }
        }
        Ok(true)
    }
    fn set_policy(&mut self, policy: SolidState, force: bool) -> Result<()> {
        if !force && self.policy == policy {
            return Ok(());
        }
        self.policy = policy;
        if let Some(session) = &self.xaml {
            return session.set_policy(policy, force);
        }
        self.apply_legacy().map(|_| ())
    }
    fn restore(&self) -> Result<()> {
        if let Some(session) = &self.xaml {
            return session.restore();
        }
        unsafe {
            let user32 = GetModuleHandleW(w!("user32.dll"))?;
            let address = GetProcAddress(user32, s!("SetWindowCompositionAttribute"))
                .ok_or_else(Error::from_win32)?;
            let set: Composition = std::mem::transmute(address);
            for (hwnd, original) in &self.saved {
                if !IsWindow(*hwnd).as_bool() {
                    continue;
                }
                let mut original = *original;
                let mut data = CompositionData {
                    attribute: 19,
                    data: (&mut original as *mut AccentPolicy).cast(),
                    size: std::mem::size_of::<AccentPolicy>(),
                };
                if !set(*hwnd, &mut data).as_bool() {
                    return Err(Error::new(
                        E_FAIL,
                        "Windows rejected legacy taskbar restoration.",
                    ));
                }
            }
        }
        Ok(())
    }
}

fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

fn startup_command(path: &Path) -> Vec<u16> {
    std::iter::once(b'"' as u16)
        .chain(path.as_os_str().encode_wide())
        .chain([b'"' as u16, 0])
        .collect()
}

fn startup_enabled() -> Result<bool> {
    let mut data = [0u16; 1024];
    let mut bytes = std::mem::size_of_val(&data) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            NAME,
            RRF_RT_REG_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    status.ok()?;
    Ok(bytes > 2 && data[0] != 0)
}

fn set_startup(enabled: bool) -> Result<()> {
    unsafe {
        let command = if enabled {
            startup_command(&std::env::current_exe()?)
        } else {
            Vec::new()
        };
        if command.len() > 261 {
            return Err(Error::new(
                E_INVALIDARG,
                "The application path is too long for Windows startup. Move the folder to a shorter path.",
            ));
        }
        let mut key = HKEY::default();
        if enabled {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                0,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
            .ok()?;
        } else {
            let status = RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_SET_VALUE, &mut key);
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            status.ok()?;
        }
        let result = if enabled {
            let bytes =
                std::slice::from_raw_parts(command.as_ptr().cast::<u8>(), command.len() * 2);
            RegSetValueExW(key, NAME, 0, REG_SZ, Some(bytes))
        } else {
            RegDeleteValueW(key, NAME)
        };
        let _ = RegCloseKey(key);
        if !enabled && result == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        result.ok()
    }
}

fn settings_u32(value: PCWSTR, fallback: u32) -> Result<u32> {
    let mut data: u32 = 0;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            SETTINGS_KEY,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut bytes),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(fallback);
    }
    status.ok()?;
    Ok(data)
}

fn set_settings_u32(value: PCWSTR, word: u32) -> Result<()> {
    unsafe {
        let mut key = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            SETTINGS_KEY,
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
        .ok()?;
        let bytes = std::slice::from_raw_parts((&word as *const u32).cast::<u8>(), 4);
        let result = RegSetValueExW(key, value, 0, REG_DWORD, Some(bytes));
        let _ = RegCloseKey(key);
        result.ok()
    }
}

fn settings_flag(value: PCWSTR, fallback: bool) -> Result<bool> {
    Ok(settings_u32(value, u32::from(fallback))? != 0)
}

fn set_settings_flag(value: PCWSTR, enabled: bool) -> Result<()> {
    set_settings_u32(value, u32::from(enabled))
}

fn system_uses_light_theme() -> bool {
    let mut data = 1u32;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut bytes),
        )
    };
    status.is_err() || data != 0
}

fn background_tint() -> u32 {
    if system_uses_light_theme() {
        0xf2f2f2
    } else {
        0x202020
    }
}

fn read_background_opacity() -> Result<u8> {
    Ok(settings_u32(BACKGROUND_OPACITY_VALUE, DEFAULT_BACKGROUND_OPACITY)?.min(100) as u8)
}

fn next_background_opacity(current: u8) -> u8 {
    BACKGROUND_OPACITY_PRESETS
        .iter()
        .copied()
        .find(|&preset| preset > u32::from(current))
        .unwrap_or(BACKGROUND_OPACITY_PRESETS[0]) as u8
}

fn apply_menu_theme() {
    let dark = !system_uses_light_theme();
    unsafe {
        if let Ok(uxtheme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) {
            if let Some(set_mode) = GetProcAddress(uxtheme, PCSTR(135usize as *const u8)) {
                let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
                let _ = set_mode(if dark { 2 } else { 3 });
            }
            if let Some(flush) = GetProcAddress(uxtheme, PCSTR(136usize as *const u8)) {
                let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
                flush();
            }
            let _ = FreeLibrary(uxtheme);
        }
    }
}

#[cold]
#[inline(never)]
fn show_error(error: &Error) {
    eprintln!("{error}");
    let text = wide(std::ffi::OsStr::new(&format!(
        "{error}

Share this error message when reporting an issue. Startup log: %LOCALAPPDATA%\\TransparentBar\\startup.log"
    )));
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), NAME, MB_OK | MB_ICONERROR);
    }
}

/// Hint Windows to release cold one-time startup/WinHTTP pages from the active working set.
#[cold]
#[inline(never)]
fn trim_working_set() {
    // SAFETY: Passing (usize::MAX, usize::MAX, 0) to SetProcessWorkingSetSizeEx is the documented
    // Win32 call to trim unused pages from the current process working set.
    unsafe {
        let _ = SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        );
    }
}

fn add_tray(hwnd: HWND, application_icon: HICON) -> Result<()> {
    unsafe {
        let mut icon = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: TRAY_MESSAGE,
            hIcon: application_icon,
            ..Default::default()
        };
        let tip = wide(std::ffi::OsStr::new(concat!(
            "TransparentBar v",
            env!("CARGO_PKG_VERSION")
        )));
        icon.szTip[..tip.len()].copy_from_slice(&tip);
        if !Shell_NotifyIconW(NIM_ADD, &icon).as_bool() {
            return Err(Error::new(E_FAIL, "Explorer has not accepted the tray icon yet. Wait until the taskbar is ready, then reopen the application."));
        }
        icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // Unsupported v4 keeps legacy notifications; GetLastError is not part of this API contract.
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &icon);
    }
    Ok(())
}

fn is_valid_menu_command(id: usize) -> bool {
    matches!(
        id,
        STARTUP
            | ABOUT
            | EXIT
            | CONNECTOR
            | UPDATE
            | SUPPORT
            | AUTO_UPDATE
            | SOLID_MAXIMIZED
            | PAUSE_TRANSPARENCY
            | BACKGROUND_TRANSPARENT
            | BACKGROUND_BLUR
            | BACKGROUND_ACRYLIC
            | BACKGROUND_OPACITY
    )
}

fn is_dynamic_menu_command(id: usize) -> bool {
    matches!(
        id,
        CONNECTOR
            | SOLID_MAXIMIZED
            | PAUSE_TRANSPARENCY
            | BACKGROUND_TRANSPARENT
            | BACKGROUND_BLUR
            | BACKGROUND_ACRYLIC
            | BACKGROUND_OPACITY
    )
}

fn build_menu_items() -> Result<Vec<menu_ipc::MenuItemSpec>> {
    let enabled = startup_enabled()?;
    let connector = settings_flag(CONNECTOR_VALUE, true)?;
    let solid_maximized = settings_flag(SOLID_MAXIMIZED_VALUE, false)?;
    let pause_transparency = settings_flag(PAUSE_VALUE, false)?;
    let background_mode = BackgroundMode::from_raw(settings_u32(BACKGROUND_MODE_VALUE, 0)?);
    let background_opacity = read_background_opacity()?;
    let auto_update = settings_flag(AUTO_UPDATE_VALUE, true)?;
    let downloading = updater::is_downloading();
    let update_label = if downloading {
        match updater::available_tag() {
            Some(tag) => format!("&Downloading update ({tag})..."),
            None => "&Downloading update...".to_owned(),
        }
    } else {
        match updater::available_tag() {
            Some(tag) => format!("&Update available ({tag})"),
            None => "&Check for updates".to_owned(),
        }
    };
    let update_description = if downloading {
        "The update download is in progress. You will choose whether to run the installer when it finishes."
    } else if updater::available_tag().is_some() {
        "Download and launch the installer, or open the release on GitHub."
    } else {
        "Check GitHub Releases for a newer version of TransparentBar."
    };
    Ok(vec![
        menu_ipc::MenuItemSpec {
            id: PAUSE_TRANSPARENCY,
            label: "Paus&e transparency".to_owned(),
            description: "Temporarily restore the solid Windows taskbar and stop connector updates."
                .to_owned(),
            checked: pause_transparency,
            separator_before: false,
        },
        menu_ipc::MenuItemSpec {
            id: SOLID_MAXIMIZED,
            label: "Solid on &maximized window".to_owned(),
            description: "Use the solid Windows taskbar only on monitors that show a maximized window."
                .to_owned(),
            checked: solid_maximized,
            separator_before: false,
        },
        menu_ipc::MenuItemSpec {
            id: CONNECTOR,
            label: "&Taskbar connector".to_owned(),
            description: "Show the soft gradient strip behind supported maximized windows."
                .to_owned(),
            checked: connector,
            separator_before: false,
        },
        menu_ipc::MenuItemSpec {
            id: BACKGROUND_TRANSPARENT,
            label: "&Transparent background".to_owned(),
            description: "Make the taskbar fully transparent with no blur or tint.".to_owned(),
            checked: background_mode == BackgroundMode::Transparent,
            separator_before: true,
        },
        menu_ipc::MenuItemSpec {
            id: BACKGROUND_BLUR,
            label: "&Blur background".to_owned(),
            description: "Use pure untinted blur on the taskbar background. Requires Transparency effects enabled in Settings > Personalization > Colors."
                .to_owned(),
            checked: background_mode == BackgroundMode::Blur,
            separator_before: false,
        },
        menu_ipc::MenuItemSpec {
            id: BACKGROUND_ACRYLIC,
            label: "Acrylic bac&kground".to_owned(),
            description: "Use theme-tinted acrylic glass at the selected Acrylic opacity. Requires Transparency effects enabled in Settings > Personalization > Colors."
                .to_owned(),
            checked: background_mode == BackgroundMode::Acrylic,
            separator_before: false,
        },
        menu_ipc::MenuItemSpec {
            id: BACKGROUND_OPACITY,
            label: format!("Acrylic &opacity: {background_opacity}%"),
            description: "Cycle the Acrylic tint opacity through 20%, 40%, 60%, and 80%. Transparent and Blur are not affected.".to_owned(),
            checked: false,
            separator_before: false,
        },
        menu_ipc::MenuItemSpec {
            id: STARTUP,
            label: "Run at &sign-in".to_owned(),
            description: "Start TransparentBar automatically when you sign in to Windows.".to_owned(),
            checked: enabled,
            separator_before: true,
        },
        menu_ipc::MenuItemSpec {
            id: AUTO_UPDATE,
            label: "Check updates at &launch".to_owned(),
            description: "Check GitHub Releases for updates when TransparentBar starts.".to_owned(),
            checked: auto_update,
            separator_before: false,
        },
        menu_ipc::MenuItemSpec {
            id: UPDATE,
            label: update_label,
            description: update_description.to_owned(),
            checked: false,
            separator_before: true,
        },
        menu_ipc::MenuItemSpec {
            id: ABOUT,
            label: "&About / license".to_owned(),
            description: "Show version, license, and project links.".to_owned(),
            checked: false,
            separator_before: false,
        },
        menu_ipc::MenuItemSpec {
            id: SUPPORT,
            label: "&Buy me a coffee".to_owned(),
            description: "Open the optional support page in your default browser.".to_owned(),
            checked: false,
            separator_before: false,
        },
        menu_ipc::MenuItemSpec {
            id: EXIT,
            label: "E&xit".to_owned(),
            description: "Restore the saved taskbar appearance and close TransparentBar.".to_owned(),
            checked: false,
            separator_before: false,
        },
    ])
}

const MENU_HELP_MAX_WIDTH: i32 = 360;
const MENU_HELP_GAP: i32 = 8;

struct MenuHelpEntry {
    id: usize,
    position: u32,
    description: String,
}

struct MenuHelpState {
    owner: HWND,
    tooltip: HWND,
    entries: Vec<MenuHelpEntry>,
    active_id: Option<usize>,
}

thread_local! {
    static MENU_HELP: RefCell<Option<MenuHelpState>> = const { RefCell::new(None) };
}

struct MenuHelpGuard;

impl MenuHelpGuard {
    fn install(owner: HWND, items: &[menu_ipc::MenuItemSpec]) -> Option<Self> {
        let state = unsafe { MenuHelpState::create(owner, items) }?;
        MENU_HELP.with(|cell| *cell.borrow_mut() = Some(state));
        Some(Self)
    }
}

impl Drop for MenuHelpGuard {
    fn drop(&mut self) {
        MENU_HELP.with(|cell| {
            if let Some(mut state) = cell.borrow_mut().take() {
                unsafe {
                    state.hide();
                    let _ = DestroyWindow(state.tooltip);
                }
            }
        });
    }
}

fn menu_tool_info(owner: HWND) -> TTTOOLINFOW {
    TTTOOLINFOW {
        cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
        uFlags: TTF_TRACK | TTF_ABSOLUTE,
        hwnd: owner,
        uId: 1,
        ..Default::default()
    }
}

fn menu_help_point(x: i32, y: i32) -> LPARAM {
    LPARAM((((y as u32 & 0xffff) << 16) | (x as u32 & 0xffff)) as isize)
}

fn menu_help_position_in(anchor: RECT, width: i32, height: i32, work: RECT) -> (i32, i32) {
    let anchor_height = (anchor.bottom - anchor.top).max(0);
    let anchor_center = anchor.top + anchor_height / 2;
    let mut x = anchor.right.saturating_add(MENU_HELP_GAP);
    let mut y = anchor_center.saturating_sub(height / 2);
    if work.right > work.left && work.bottom > work.top {
        if x.saturating_add(width) > work.right - MENU_HELP_GAP {
            x = anchor.left.saturating_sub(width + MENU_HELP_GAP);
        }
        let min_x = work.left + MENU_HELP_GAP;
        let max_x = (work.right - width - MENU_HELP_GAP).max(min_x);
        let min_y = work.top + MENU_HELP_GAP;
        let max_y = (work.bottom - height - MENU_HELP_GAP).max(min_y);
        x = x.clamp(min_x, max_x);
        y = y.clamp(min_y, max_y);
    }
    (x, y)
}

unsafe fn menu_help_position(anchor: RECT, width: i32, height: i32) -> (i32, i32) {
    let mut work = RECT::default();
    let monitor = MonitorFromPoint(
        POINT {
            x: anchor.left,
            y: anchor.top,
        },
        MONITOR_DEFAULTTONEAREST,
    );
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(monitor, &mut info).as_bool() {
        work = info.rcWork;
    }
    menu_help_position_in(anchor, width, height, work)
}

impl MenuHelpState {
    unsafe fn create(owner: HWND, items: &[menu_ipc::MenuItemSpec]) -> Option<Self> {
        static COMMON_CONTROLS: Once = Once::new();
        COMMON_CONTROLS.call_once(|| unsafe {
            InitCommonControls();
        });
        let mut entries = Vec::new();
        let mut position = 0u32;
        for item in items {
            if item.separator_before {
                position += 1;
            }
            if item.id != 0 && !item.description.trim().is_empty() {
                entries.push(MenuHelpEntry {
                    id: item.id,
                    position,
                    description: item.description.clone(),
                });
            }
            position += 1;
        }
        if entries.is_empty() {
            return None;
        }
        let instance = HINSTANCE(GetModuleHandleW(None).ok()?.0);
        let tooltip = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            TOOLTIPS_CLASSW,
            PCWSTR::null(),
            WINDOW_STYLE(WS_POPUP.0 | TTS_NOPREFIX | TTS_ALWAYSTIP | TTS_NOANIMATE | TTS_NOFADE),
            0,
            0,
            0,
            0,
            None,
            None,
            instance,
            None,
        )
        .ok()?;
        let mut tool_info = menu_tool_info(owner);
        if SendMessageW(
            tooltip,
            TTM_ADDTOOLW,
            WPARAM(0),
            LPARAM(&mut tool_info as *mut _ as isize),
        )
        .0 == 0
        {
            let _ = DestroyWindow(tooltip);
            return None;
        }
        SendMessageW(
            tooltip,
            TTM_SETMAXTIPWIDTH,
            WPARAM(0),
            LPARAM(MENU_HELP_MAX_WIDTH as isize),
        );
        if !system_uses_light_theme() {
            let _ = SetWindowTheme(tooltip, w!("DarkMode_Explorer"), PCWSTR::null());
        }
        Some(Self {
            owner,
            tooltip,
            entries,
            active_id: None,
        })
    }

    unsafe fn show(&mut self, menu: HMENU, index: usize) {
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        if self.active_id == Some(entry.id) {
            return;
        }
        let id = entry.id;
        let position = entry.position;
        let mut text = wide(std::ffi::OsStr::new(&entry.description));
        let mut tool_info = menu_tool_info(self.owner);
        tool_info.lpszText = PWSTR(text.as_mut_ptr());
        SendMessageW(
            self.tooltip,
            TTM_UPDATETIPTEXTW,
            WPARAM(0),
            LPARAM(&mut tool_info as *mut _ as isize),
        );
        let mut anchor = RECT::default();
        let mut located = GetMenuItemRect(self.owner, menu, position, &mut anchor).is_ok()
            && anchor.right > anchor.left;
        if !located {
            if let Ok(menu_window) = FindWindowW(w!("#32768"), None) {
                located = GetMenuItemRect(menu_window, menu, position, &mut anchor).is_ok()
                    && anchor.right > anchor.left;
            }
        }
        if !located {
            let mut cursor = POINT::default();
            if GetCursorPos(&mut cursor).is_ok() {
                anchor = RECT {
                    left: cursor.x + 12,
                    top: cursor.y,
                    right: cursor.x + 12,
                    bottom: cursor.y,
                };
            }
        }
        // Tooltips only lay out their wrapped text after activation, so TTM_GETBUBBLESIZE
        // returns stale small metrics before TTM_TRACKACTIVATE. Activate first, then measure
        // the real window rect and move it inside the monitor work area.
        SendMessageW(
            self.tooltip,
            TTM_TRACKPOSITION,
            WPARAM(0),
            menu_help_point(anchor.right.saturating_add(MENU_HELP_GAP), anchor.top),
        );
        SendMessageW(
            self.tooltip,
            TTM_TRACKACTIVATE,
            WPARAM(1),
            LPARAM(&mut tool_info as *mut _ as isize),
        );
        let mut actual = RECT::default();
        let (width, height) = if GetWindowRect(self.tooltip, &mut actual).is_ok()
            && actual.right > actual.left
            && actual.bottom > actual.top
        {
            (actual.right - actual.left, actual.bottom - actual.top)
        } else {
            let size = SendMessageW(
                self.tooltip,
                TTM_GETBUBBLESIZE,
                WPARAM(0),
                LPARAM(&mut tool_info as *mut _ as isize),
            )
            .0;
            (
                ((size & 0xffff) as i32).max(1),
                (((size >> 16) & 0xffff) as i32).max(1),
            )
        };
        let (x, y) = menu_help_position(anchor, width, height);
        SendMessageW(
            self.tooltip,
            TTM_TRACKPOSITION,
            WPARAM(0),
            menu_help_point(x, y),
        );
        self.active_id = Some(id);
    }

    unsafe fn hide(&mut self) {
        if self.active_id.take().is_some() {
            let mut tool_info = menu_tool_info(self.owner);
            SendMessageW(
                self.tooltip,
                TTM_TRACKACTIVATE,
                WPARAM(0),
                LPARAM(&mut tool_info as *mut _ as isize),
            );
        }
    }
}

unsafe fn handle_menu_select(wp: WPARAM, lp: LPARAM) {
    let raw = wp.0 as u32;
    let item = (raw & 0xffff) as usize;
    let flags = raw >> 16;
    let menu = HMENU(lp.0 as *mut c_void);
    MENU_HELP.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(state) = guard.as_mut() else {
            return;
        };
        if menu.0.is_null()
            || item == 0xffff
            || flags == 0xffff
            || (flags & MF_POPUP.0) != 0
            || (flags & MF_SEPARATOR.0) != 0
        {
            state.hide();
            return;
        }
        if let Some(index) = state.entries.iter().position(|entry| entry.id == item) {
            state.show(menu, index);
        } else {
            state.hide();
        }
    });
}

fn menu(hwnd: HWND, point: POINT) -> Result<usize> {
    apply_menu_theme();
    let items = build_menu_items()?;
    unsafe {
        let popup = CreatePopupMenu()?;
        let result = {
            let _menu_help = MenuHelpGuard::install(hwnd, &items);
            (|| {
                let check = |on| MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED };
                for item in &items {
                    if item.separator_before {
                        AppendMenuW(popup, MF_SEPARATOR, 0, None)?;
                    }
                    let label = wide(std::ffi::OsStr::new(&item.label));
                    let flags = if matches!(
                        item.id,
                        PAUSE_TRANSPARENCY
                            | SOLID_MAXIMIZED
                            | CONNECTOR
                            | BACKGROUND_TRANSPARENT
                            | BACKGROUND_BLUR
                            | BACKGROUND_ACRYLIC
                            | STARTUP
                            | AUTO_UPDATE
                    ) {
                        check(item.checked)
                    } else {
                        MF_STRING
                    };
                    AppendMenuW(popup, flags, item.id, PCWSTR(label.as_ptr()))?;
                }
                let _ = SetForegroundWindow(hwnd);
                // TPM_RETURNCMD returns the clicked ID directly without dispatching spoofable WM_COMMAND messages.
                let selected = TrackPopupMenu(
                    popup,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                    point.x,
                    point.y,
                    0,
                    hwnd,
                    None,
                )
                .0;
                let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                Ok(selected as usize)
            })()
        };
        DestroyMenu(popup)?;
        result
    }
}

fn is_tray_menu(notification: u32) -> bool {
    matches!(
        notification,
        WM_CONTEXTMENU | WM_LBUTTONUP | WM_RBUTTONUP | NIN_SELECT | NIN_KEYSELECT
    )
}

fn is_window_timer(hwnd: HWND, message: &MSG, id: usize) -> bool {
    message.message == WM_TIMER
        && message.hwnd == hwnd
        && message.wParam.0 == id
        && message.lParam.0 == 0
}

fn connector_interval(enabled: bool, state: connector::ConnectorState) -> Option<u32> {
    if !enabled {
        return None;
    }
    match state {
        connector::ConnectorState::Active => Some(CONNECTOR_FAST_MS),
        connector::ConnectorState::Settled => Some(CONNECTOR_SETTLED_MS),
        connector::ConnectorState::Quiescent => Some(CONNECTOR_QUIESCENT_MS),
        connector::ConnectorState::Hidden => Some(CONNECTOR_IDLE_MS),
    }
}

fn sync_connector_timer(hwnd: HWND, next: Option<u32>, timer_ms: &AtomicU32) -> bool {
    let desired = next.unwrap_or(0);
    if timer_ms.load(Ordering::Relaxed) == desired {
        return true;
    }
    unsafe {
        let _ = KillTimer(hwnd, CONNECTOR_TIMER_ID);
        if desired == 0 {
            timer_ms.store(0, Ordering::Relaxed);
            return true;
        }
        if SetTimer(hwnd, CONNECTOR_TIMER_ID, desired, None) != 0 {
            timer_ms.store(desired, Ordering::Relaxed);
            true
        } else {
            timer_ms.store(0, Ordering::Relaxed);
            false
        }
    }
}

fn taskbar_timer_interval(
    connector_enabled: bool,
    solid_active: bool,
    state: connector::ConnectorState,
) -> Option<u32> {
    let connector_ms = connector_interval(connector_enabled, state);
    let solid_ms = solid_active.then_some(CONNECTOR_IDLE_MS);
    match (connector_ms, solid_ms) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

#[derive(Clone, Copy)]
struct DynamicPolicy {
    connector_enabled: bool,
    solid_maximized: bool,
    pause_transparency: bool,
    paused: bool,
    background_mode: BackgroundMode,
    background_opacity: u8,
    background_tint: u32,
}

impl DynamicPolicy {
    fn any_pause(self) -> bool {
        self.paused || self.pause_transparency
    }

    fn background_active(self) -> bool {
        self.background_mode != BackgroundMode::Transparent
    }

    fn connector_effective(self) -> bool {
        self.connector_enabled && !self.background_active()
    }
}

fn load_dynamic_policy() -> Result<DynamicPolicy> {
    Ok(DynamicPolicy {
        connector_enabled: settings_flag(CONNECTOR_VALUE, true)?,
        solid_maximized: settings_flag(SOLID_MAXIMIZED_VALUE, false)?,
        pause_transparency: settings_flag(PAUSE_VALUE, false)?,
        paused: false,
        background_mode: BackgroundMode::from_raw(settings_u32(BACKGROUND_MODE_VALUE, 0)?),
        background_opacity: read_background_opacity()?,
        background_tint: background_tint(),
    })
}

fn reload_dynamic_policy(policy: &mut DynamicPolicy) {
    if let Ok(value) = settings_flag(CONNECTOR_VALUE, true) {
        policy.connector_enabled = value;
    }
    if let Ok(value) = settings_flag(SOLID_MAXIMIZED_VALUE, false) {
        policy.solid_maximized = value;
    }
    if let Ok(value) = settings_flag(PAUSE_VALUE, false) {
        policy.pause_transparency = value;
    }
    if let Ok(value) = settings_u32(BACKGROUND_MODE_VALUE, 0) {
        policy.background_mode = BackgroundMode::from_raw(value);
    }
    if let Ok(value) = read_background_opacity() {
        policy.background_opacity = value;
    }
    policy.background_tint = background_tint();
}

fn resolve_solid_state(policy: DynamicPolicy, scan: &connector::TaskbarScan) -> SolidState {
    if policy.pause_transparency {
        return SolidState::SOLID_ALL;
    }
    let state = if policy.solid_maximized && !policy.paused {
        let mut monitors = [0isize; MAX_SOLID_MONITORS];
        let count = scan.maximized_monitors(&mut monitors);
        SolidState::from_monitors(false, &monitors[..count])
    } else {
        SolidState::TRANSPARENT_ALL
    };
    state.with_glass(
        policy.background_mode,
        policy.background_opacity,
        policy.background_tint,
    )
}

fn update_dynamic_taskbar(
    hwnd: HWND,
    service: Option<&mut TaskbarService>,
    connectors: &mut connector::ConnectorManager,
    last_topology: &mut Option<connector::TaskbarTopology>,
    policy: DynamicPolicy,
    force_policy: bool,
) {
    let was_visible = CONNECTOR_VISIBLE.load(Ordering::Relaxed);
    if policy.any_pause() {
        if policy.pause_transparency {
            SOLID_ACTIVE.store(false, Ordering::Relaxed);
            if let Some(svc) = service {
                let _ = svc.set_policy(SolidState::SOLID_ALL, force_policy);
            }
        }
        if policy.connector_enabled {
            connectors.hide_all();
        } else {
            connectors.clear();
        }
        CONNECTOR_VISIBLE.store(false, Ordering::Relaxed);
        let _ = sync_connector_timer(hwnd, None, &CONNECTOR_TIMER_MS);
        trim_working_set();
        return;
    }

    let scan = connector::scan_taskbar_monitors();
    let topology = scan.topology();
    let topology_changed = last_topology.is_some_and(|prev| prev != topology);
    *last_topology = Some(topology);
    let force = force_policy || topology_changed;

    let solid_state = resolve_solid_state(policy, &scan);
    let any_solid = solid_state.any_solid();
    SOLID_ACTIVE.store(any_solid, Ordering::Relaxed);
    if let Some(svc) = service {
        let _ = svc.set_policy(solid_state, force);
    }

    let connector_enabled = policy.connector_effective();
    let state = connectors.update(connector_enabled, solid_state, &scan);
    let now_visible = state != connector::ConnectorState::Hidden;
    CONNECTOR_VISIBLE.store(now_visible, Ordering::Relaxed);
    let next = taskbar_timer_interval(connector_enabled, any_solid, state);
    if !sync_connector_timer(hwnd, next, &CONNECTOR_TIMER_MS) {
        connectors.hide_all();
        CONNECTOR_VISIBLE.store(false, Ordering::Relaxed);
        protocol::trace("Connector timer could not be created; strip hidden.");
    }
    if was_visible && !now_visible {
        trim_working_set();
    }
}

fn schedule(hwnd: HWND, delay_ms: u32) -> Result<()> {
    if unsafe { SetTimer(hwnd, REFRESH_TIMER_ID, delay_ms, None) } == 0 {
        Err(Error::from_win32())
    } else {
        Ok(())
    }
}

fn reconnect_wait_ms(last_connect: Option<Instant>, now: Instant) -> Option<u32> {
    let elapsed = now.saturating_duration_since(last_connect?);
    if elapsed >= RECONNECT_COOLDOWN {
        None
    } else {
        let remaining = RECONNECT_COOLDOWN - elapsed;
        Some(remaining.as_millis().clamp(100, u32::MAX as u128) as u32)
    }
}

unsafe fn open_url(hwnd: HWND, url: PCWSTR) -> Result<()> {
    let mut request = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        hwnd,
        lpVerb: w!("open"),
        lpFile: url,
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    ShellExecuteExW(&mut request)
}

fn handle_update_action(hwnd: HWND, tag: &str) {
    if updater::is_downloading() {
        updater::show_balloon(
            hwnd,
            &format!("Downloading {tag}"),
            "Update download is already in progress.",
        );
        return;
    }
    match updater::prompt_update_choice(hwnd, tag) {
        updater::UpdateChoice::DownloadDirect => {
            let _ = updater::download_in_background(hwnd, tag.to_owned(), UPDATE_DOWNLOAD_MESSAGE);
        }
        updater::UpdateChoice::OpenGitHub => updater::open_release_page(hwnd),
        updater::UpdateChoice::Cancel => (),
    }
}

fn command(hwnd: HWND, id: usize) -> Result<bool> {
    match id {
        CONNECTOR => set_settings_flag(CONNECTOR_VALUE, !settings_flag(CONNECTOR_VALUE, true)?)?,
        SOLID_MAXIMIZED => set_settings_flag(
            SOLID_MAXIMIZED_VALUE,
            !settings_flag(SOLID_MAXIMIZED_VALUE, false)?,
        )?,
        PAUSE_TRANSPARENCY => set_settings_flag(PAUSE_VALUE, !settings_flag(PAUSE_VALUE, false)?)?,
        BACKGROUND_TRANSPARENT => {
            set_settings_u32(BACKGROUND_MODE_VALUE, BackgroundMode::Transparent.as_u32())?
        }
        BACKGROUND_BLUR => set_settings_u32(BACKGROUND_MODE_VALUE, BackgroundMode::Blur.as_u32())?,
        BACKGROUND_ACRYLIC => {
            set_settings_u32(BACKGROUND_MODE_VALUE, BackgroundMode::Acrylic.as_u32())?
        }
        BACKGROUND_OPACITY => {
            let next = next_background_opacity(read_background_opacity()?);
            set_settings_u32(BACKGROUND_OPACITY_VALUE, u32::from(next))?;
        }
        AUTO_UPDATE => {
            set_settings_flag(AUTO_UPDATE_VALUE, !settings_flag(AUTO_UPDATE_VALUE, true)?)?
        }
        STARTUP => set_startup(!startup_enabled()?)?,
        UPDATE => {
            if let Some(tag) = updater::available_tag() {
                handle_update_action(hwnd, &tag);
            } else {
                updater::check_in_background(hwnd, true, UPDATE_MESSAGE);
            }
        }
        SUPPORT => unsafe { open_url(hwnd, SUPPORT_URL)? },
        ABOUT => unsafe {
            MessageBoxW(
                None,
                w!("TransparentBar 0.3.0
Native Rust, Windows 10 and 11 x64.
Blur/Acrylic require Transparency effects enabled in Settings > Personalization > Colors.
Copyright 2026 Rafly Firmansyah.
MIT License; may be redistributed under license terms. No warranty.
Source: github.com/Raflyf/TransparentBar
Support (optional): https://yapp.ink/raflyf

Startup settings apply to the current Windows user account only."),
                NAME,
                MB_OK,
            );
        },
        EXIT => return Ok(true),
        _ => (),
    }
    Ok(false)
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if message == TASKBAR_CREATED.load(Ordering::Relaxed) && message != 0 {
        RESTART.store(true, Ordering::Release);
        SetTimer(hwnd, REFRESH_TIMER_ID, 1000, None);
        return LRESULT(0);
    }
    match message {
        TRAY_MESSAGE if ((lp.0 as u32) & 0xffff) == NIN_BALLOONUSERCLICK => {
            let _ = PostMessageW(hwnd, TRAY_MESSAGE, wp, lp);
            LRESULT(0)
        }
        TRAY_MESSAGE if is_tray_menu((lp.0 as u32) & 0xffff) => {
            let _ = PostMessageW(hwnd, MENU_MESSAGE, wp, lp);
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            let event = wp.0 as u32;
            if event == PBT_APMSUSPEND {
                let _ = PostMessageW(hwnd, POWER_PAUSE_MESSAGE, WPARAM(0), LPARAM(0));
            } else if event == PBT_APMRESUMEAUTOMATIC || event == PBT_APMRESUMESUSPEND {
                let _ = PostMessageW(hwnd, POWER_RESUME_MESSAGE, WPARAM(0), LPARAM(0));
            }
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            let event = wp.0 as u32;
            if event == WTS_SESSION_LOCK {
                let _ = PostMessageW(hwnd, POWER_PAUSE_MESSAGE, WPARAM(0), LPARAM(0));
            } else if event == WTS_SESSION_UNLOCK {
                let _ = PostMessageW(hwnd, POWER_RESUME_MESSAGE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_THEMECHANGED => {
            if message == WM_SETTINGCHANGE || message == WM_THEMECHANGED {
                SETTINGS_DIRTY.store(true, Ordering::Release);
            }
            if message == WM_DISPLAYCHANGE {
                // Re-sync twice (500 ms + 1000 ms) so Explorer finishes repositioning secondary taskbars
                // and reassigning HMONITOR handles across Extend / Duplicate / Single display switches.
                DISPLAY_REFRESH_STEPS.store(2, Ordering::Release);
            } else {
                let _ = DISPLAY_REFRESH_STEPS.fetch_max(1, Ordering::AcqRel);
            }
            SetTimer(hwnd, REFRESH_TIMER_ID, 500, None);
            LRESULT(0)
        }
        WM_MENUSELECT => {
            handle_menu_select(wp, lp);
            LRESULT(0)
        }
        WM_CLOSE => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION if wp.0 != 0 => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wp, lp),
    }
}

unsafe extern "system" fn foreground_changed(
    _: HWINEVENTHOOK,
    event: u32,
    target: HWND,
    id_object: i32,
    id_child: i32,
    _: u32,
    _: u32,
) {
    if PAUSED.load(Ordering::Relaxed) {
        return;
    }
    if matches!(
        event,
        EVENT_OBJECT_LOCATIONCHANGE | EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED
    ) && (id_object != OBJID_WINDOW.0 || id_child != 0)
    {
        return;
    }
    let raw = MAIN_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut c_void);
    if NEEDS_LEGACY_REFRESH.load(Ordering::Relaxed) {
        SetTimer(hwnd, REFRESH_TIMER_ID, 100, None);
    }
    let connector_on = CONNECTOR_ENABLED.load(Ordering::Relaxed);
    let solid_on = SOLID_MAXIMIZED_ENABLED.load(Ordering::Relaxed);
    if connector_on || solid_on {
        let wake = event != EVENT_OBJECT_LOCATIONCHANGE
            || CONNECTOR_VISIBLE.load(Ordering::Relaxed)
            || SOLID_ACTIVE.load(Ordering::Relaxed)
            || IsZoomed(target).as_bool();
        if wake && CONNECTOR_TIMER_MS.load(Ordering::Relaxed) != CONNECTOR_FAST_MS {
            // Record the real OS timer period so update_dynamic_taskbar relaxes back to idle/settled on the next tick.
            if SetTimer(hwnd, CONNECTOR_TIMER_ID, CONNECTOR_FAST_MS, None) != 0 {
                CONNECTOR_TIMER_MS.store(CONNECTOR_FAST_MS, Ordering::Relaxed);
            }
        }
    }
}

fn sync_event_hook(hook: &mut HWINEVENTHOOK, event_min: u32, event_max: u32, enabled: bool) {
    unsafe {
        if enabled {
            if hook.is_invalid() {
                *hook = SetWinEventHook(
                    event_min,
                    event_max,
                    None,
                    Some(foreground_changed),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
            }
        } else if !hook.is_invalid() {
            let _ = UnhookWinEvent(*hook);
            *hook = HWINEVENTHOOK::default();
        }
    }
}

fn cleanup_stale_bridges_in(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        let is_bridge_artifact = (lower.starts_with("transparentbar_bridge-")
            && (lower.ends_with(".dll") || lower.ends_with(".dll.old")))
            || lower == "transparentbar_bridge.dll"
            || lower == "transparentbar_bridge.dll.old";
        if is_bridge_artifact && !name.eq_ignore_ascii_case(BRIDGE_FILE) {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn cleanup_stale_bridges() {
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
    {
        cleanup_stale_bridges_in(&dir);
    }
}

type IpcCommandQueue = Arc<Mutex<VecDeque<(usize, mpsc::SyncSender<menu_ipc::IpcExecResult>)>>>;

fn start_menu_ipc_server(hwnd: HWND, queue: IpcCommandQueue) -> Option<menu_ipc::MenuPipeServer> {
    let ipc_hwnd = hwnd.0 as usize;
    menu_ipc::MenuPipeServer::start(
        menu_ipc::MENU_PIPE_NAME,
        Arc::new(move |req| match req {
            menu_ipc::IpcRequest::List => match build_menu_items() {
                Ok(items) => menu_ipc::format_menu_response(&items),
                Err(err) => menu_ipc::IpcExecResult::Err(err.to_string()).encode(),
            },
            menu_ipc::IpcRequest::Exec(id) => {
                if !is_valid_menu_command(id) {
                    return menu_ipc::IpcExecResult::Err("Unknown command".into()).encode();
                }
                let (tx, rx) = mpsc::sync_channel(1);
                {
                    let mut pending = queue
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if pending.len() >= 16 {
                        return menu_ipc::IpcExecResult::Err("Busy".into()).encode();
                    }
                    pending.push_back((id, tx));
                }
                // SAFETY: `ipc_hwnd` stays alive until `MenuPipeServer` is dropped on loop exit.
                let posted = unsafe {
                    PostMessageW(
                        HWND(ipc_hwnd as *mut c_void),
                        IPC_COMMAND_MESSAGE,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
                if posted.is_err() {
                    return menu_ipc::IpcExecResult::Err("Window unavailable".into()).encode();
                }
                match rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(res) => res.encode(),
                    Err(_) => menu_ipc::IpcExecResult::Err("Timed out".into()).encode(),
                }
            }
        }),
    )
    .ok()
}

fn run() -> Result<()> {
    unsafe {
        let security = OwnerSecurityAttributes::current_user()?;
        let mutex = CreateMutexW(
            Some(security.as_ptr()),
            false,
            w!(r"Local\TransparentBar.SingleInstance"),
        )?;
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let result = (|| {
            if exists {
                if let Ok(hwnd) = FindWindowW(WINDOW_CLASS, None) {
                    PostMessageW(hwnd, MENU_MESSAGE, WPARAM(0), LPARAM(0))?;
                }
                return Ok(());
            }
            cleanup_stale_bridges();
            let application_icon = icon::AppIcon::load()?;
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                hIcon: application_icon.0,
                lpszClassName: WINDOW_CLASS,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(Error::from_win32());
            }
            TASKBAR_CREATED.store(
                RegisterWindowMessageW(w!("TaskbarCreated")),
                Ordering::Relaxed,
            );
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                WINDOW_CLASS,
                NAME,
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                instance,
                None,
            )?;
            MAIN_HWND.store(hwnd.0 as usize, Ordering::Release);
            let foreground_hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_MINIMIZEEND,
                None,
                Some(foreground_changed),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            let mut location_hook = HWINEVENTHOOK::default();
            let mut cloak_hook = HWINEVENTHOOK::default();
            let mut service: Option<TaskbarService> = None;
            let mut connectors = connector::ConnectorManager::default();
            let mut last_topology: Option<connector::TaskbarTopology> = None;
            let session_registered =
                WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION).is_ok();
            let mut policy = load_dynamic_policy()?;
            SETTINGS_DIRTY.store(false, Ordering::Relaxed);
            DISPLAY_REFRESH_STEPS.store(0, Ordering::Relaxed);
            SOLID_ACTIVE.store(false, Ordering::Relaxed);
            NEEDS_LEGACY_REFRESH.store(true, Ordering::Relaxed);
            CONNECTOR_VISIBLE.store(false, Ordering::Relaxed);
            CONNECTOR_TIMER_MS.store(0, Ordering::Relaxed);
            let result = (|| {
                let sync_hooks =
                    |loc: &mut HWINEVENTHOOK, cloak: &mut HWINEVENTHOOK, policy: DynamicPolicy| {
                        let active = !policy.pause_transparency;
                        let connector = policy.connector_effective();
                        PAUSED.store(policy.any_pause(), Ordering::Relaxed);
                        CONNECTOR_ENABLED.store(active && connector, Ordering::Relaxed);
                        SOLID_MAXIMIZED_ENABLED
                            .store(active && policy.solid_maximized, Ordering::Relaxed);
                        sync_event_hook(
                            loc,
                            EVENT_OBJECT_LOCATIONCHANGE,
                            EVENT_OBJECT_LOCATIONCHANGE,
                            active && (connector || policy.solid_maximized),
                        );
                        sync_event_hook(
                            cloak,
                            EVENT_OBJECT_CLOAKED,
                            EVENT_OBJECT_UNCLOAKED,
                            active && (policy.solid_maximized || connector),
                        );
                    };
                sync_hooks(&mut location_hook, &mut cloak_hook, policy);
                let ipc_queue: IpcCommandQueue = Arc::new(Mutex::new(VecDeque::new()));
                let menu_pipe = start_menu_ipc_server(hwnd, Arc::clone(&ipc_queue));
                let mut tray_ready = false;
                let mut update_checked = false;
                let mut trimmed_after_startup = false;
                let mut initial_sync_done = false;
                let mut retries = 3u8;
                let mut generation = 1u32;
                let mut readiness = 20u8;
                let mut last_connect: Option<Instant> = None;
                schedule(hwnd, 500)?;
                trim_working_set();
                loop {
                    let mut msg = MSG::default();
                    let status = GetMessageW(&mut msg, None, 0, 0).0;
                    if status == -1 {
                        return Err(Error::from_win32());
                    }
                    if status == 0 {
                        break;
                    }
                    match msg.message {
                        POWER_PAUSE_MESSAGE => {
                            policy.paused = true;
                            PAUSED.store(policy.any_pause(), Ordering::Relaxed);
                            update_dynamic_taskbar(
                                hwnd,
                                service.as_mut(),
                                &mut connectors,
                                &mut last_topology,
                                policy,
                                false,
                            );
                        }
                        POWER_RESUME_MESSAGE => {
                            policy.paused = false;
                            PAUSED.store(policy.any_pause(), Ordering::Relaxed);
                            update_dynamic_taskbar(
                                hwnd,
                                service.as_mut(),
                                &mut connectors,
                                &mut last_topology,
                                policy,
                                true,
                            );
                            if !policy.any_pause() {
                                schedule(hwnd, 500)?;
                            }
                        }
                        WM_TIMER if is_window_timer(hwnd, &msg, CONNECTOR_TIMER_ID) => {
                            if CONNECTOR_TIMER_MS.load(Ordering::Relaxed) != 0 {
                                update_dynamic_taskbar(
                                    hwnd,
                                    service.as_mut(),
                                    &mut connectors,
                                    &mut last_topology,
                                    policy,
                                    false,
                                );
                            }
                        }
                        WM_TIMER if is_window_timer(hwnd, &msg, REFRESH_TIMER_ID) => {
                            // KillTimer leaves queued ticks behind; an already-removed timer is harmless.
                            let _ = KillTimer(hwnd, REFRESH_TIMER_ID);
                            let display_steps = DISPLAY_REFRESH_STEPS.load(Ordering::Acquire);
                            if display_steps > 0 {
                                DISPLAY_REFRESH_STEPS.store(display_steps - 1, Ordering::Release);
                            }
                            let force_display = display_steps > 0;
                            if SETTINGS_DIRTY.swap(false, Ordering::AcqRel) {
                                reload_dynamic_policy(&mut policy);
                                sync_hooks(&mut location_hook, &mut cloak_hook, policy);
                            }
                            if RESTART.swap(false, Ordering::AcqRel) {
                                service = None;
                                connectors.hide_all();
                                CONNECTOR_VISIBLE.store(false, Ordering::Relaxed);
                                generation = generation.wrapping_add(1).max(1);
                                readiness = 20;
                                tray_ready = false;
                                trimmed_after_startup = false;
                                initial_sync_done = false;
                                last_topology = None;
                                NEEDS_LEGACY_REFRESH.store(true, Ordering::Relaxed);
                                retries = 3;
                            }
                            if policy.any_pause() || !policy.connector_effective() {
                                if !policy.connector_effective() {
                                    connectors.clear();
                                } else {
                                    connectors.hide_all();
                                }
                                CONNECTOR_VISIBLE.store(false, Ordering::Relaxed);
                            }
                            if !tray_ready {
                                match add_tray(hwnd, application_icon.0) {
                                    Ok(()) => {
                                        tray_ready = true;
                                        if !update_checked {
                                            update_checked = true;
                                            if settings_flag(AUTO_UPDATE_VALUE, true)
                                                .unwrap_or(true)
                                            {
                                                updater::check_in_background(
                                                    hwnd,
                                                    false,
                                                    UPDATE_MESSAGE,
                                                );
                                            }
                                        }
                                    }
                                    Err(_) if retries > 0 => {
                                        retries -= 1;
                                        schedule(hwnd, 2000)?;
                                        continue;
                                    }
                                    Err(error) => return Err(error),
                                }
                            }
                            if service.is_none() {
                                let now = Instant::now();
                                if let Some(wait_ms) = reconnect_wait_ms(last_connect, now) {
                                    schedule(hwnd, wait_ms)?;
                                    continue;
                                }
                                last_connect = Some(now);
                                let initial_scan = connector::scan_taskbar_monitors();
                                let initial_policy = resolve_solid_state(policy, &initial_scan);
                                match TaskbarService::connect(generation, initial_policy) {
                                    Ok(connected) => {
                                        service = Some(connected);
                                        schedule(hwnd, 750)?;
                                    }
                                    Err(error) if retries > 0 && error.code() != E_NOTIMPL => {
                                        retries -= 1;
                                        schedule(hwnd, 2000)?;
                                        continue;
                                    }
                                    Err(error) => return Err(error),
                                }
                            }
                            if let Some(svc) = &mut service {
                                if !svc.apply()? {
                                    if readiness == 0 {
                                        let detail = svc
                                            .xaml
                                            .as_ref()
                                            .map(|session| session.status.describe())
                                            .unwrap_or_default();
                                        return Err(Error::new(E_FAIL, format!("Taskbar is not ready yet: {detail}. Log: %LOCALAPPDATA%\\TransparentBar\\startup.log")));
                                    }
                                    readiness -= 1;
                                    schedule(hwnd, 500)?;
                                } else {
                                    // XAML bridge stays active via Explorer callbacks; only legacy Win10 needs foreground refreshes.
                                    NEEDS_LEGACY_REFRESH
                                        .store(svc.xaml.is_none(), Ordering::Relaxed);
                                    let force_initial = !initial_sync_done;
                                    initial_sync_done = true;
                                    update_dynamic_taskbar(
                                        hwnd,
                                        Some(svc),
                                        &mut connectors,
                                        &mut last_topology,
                                        policy,
                                        force_initial || force_display,
                                    );
                                    if display_steps > 1 {
                                        schedule(hwnd, 1000)?;
                                    }
                                    if !trimmed_after_startup {
                                        trimmed_after_startup = true;
                                        trim_working_set();
                                    }
                                }
                            }
                        }
                        TRAY_MESSAGE | MENU_MESSAGE => {
                            let notification = (msg.lParam.0 as u32) & 0xffff;
                            if msg.message == TRAY_MESSAGE && notification == NIN_BALLOONUSERCLICK {
                                if let Some(tag) = updater::available_tag() {
                                    handle_update_action(hwnd, &tag);
                                }
                            } else if msg.message == MENU_MESSAGE || is_tray_menu(notification) {
                                let mut point = POINT::default();
                                GetCursorPos(&mut point)?;
                                match menu(hwnd, point) {
                                    Ok(selected) => match command(hwnd, selected) {
                                        Ok(true) => PostQuitMessage(0),
                                        Ok(false) => match selected {
                                            id if is_dynamic_menu_command(id) => {
                                                reload_dynamic_policy(&mut policy);
                                                sync_hooks(
                                                    &mut location_hook,
                                                    &mut cloak_hook,
                                                    policy,
                                                );
                                                update_dynamic_taskbar(
                                                    hwnd,
                                                    service.as_mut(),
                                                    &mut connectors,
                                                    &mut last_topology,
                                                    policy,
                                                    true,
                                                );
                                            }
                                            _ => (),
                                        },
                                        Err(error) => show_error(&error),
                                    },
                                    Err(error) => show_error(&error),
                                }
                            }
                        }
                        IPC_COMMAND_MESSAGE => {
                            let mut pending = Vec::new();
                            {
                                let mut queue = ipc_queue
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                pending.extend(queue.drain(..));
                            }
                            for (selected, reply) in pending {
                                if !is_valid_menu_command(selected) {
                                    let _ = reply.send(menu_ipc::IpcExecResult::Err(
                                        "Unknown command".into(),
                                    ));
                                    continue;
                                }
                                if selected == EXIT {
                                    let _ = reply.send(menu_ipc::IpcExecResult::Quit);
                                    PostQuitMessage(0);
                                    break;
                                }
                                if selected == ABOUT
                                    || (selected == UPDATE && updater::available_tag().is_some())
                                {
                                    // Acknowledge before blocking on a modal About or update-choice dialog.
                                    let _ = reply.send(menu_ipc::IpcExecResult::Ok);
                                    let _ = command(hwnd, selected);
                                    continue;
                                }
                                match command(hwnd, selected) {
                                    Ok(true) => {
                                        let _ = reply.send(menu_ipc::IpcExecResult::Quit);
                                        PostQuitMessage(0);
                                        break;
                                    }
                                    Ok(false) => {
                                        if is_dynamic_menu_command(selected) {
                                            reload_dynamic_policy(&mut policy);
                                            sync_hooks(&mut location_hook, &mut cloak_hook, policy);
                                            update_dynamic_taskbar(
                                                hwnd,
                                                service.as_mut(),
                                                &mut connectors,
                                                &mut last_topology,
                                                policy,
                                                true,
                                            );
                                        }
                                        let _ = reply.send(menu_ipc::IpcExecResult::Ok);
                                    }
                                    Err(error) => {
                                        let _ = reply
                                            .send(menu_ipc::IpcExecResult::Err(error.to_string()));
                                        show_error(&error);
                                    }
                                }
                            }
                        }
                        UPDATE_MESSAGE => {
                            let manual = msg.wParam.0 != 0;
                            match msg.lParam.0 {
                                1 => {
                                    if let Some(tag) = updater::available_tag() {
                                        if manual {
                                            handle_update_action(hwnd, &tag);
                                        } else {
                                            updater::show_balloon(
                                                hwnd,
                                                &format!("Update available: {tag}"),
                                                "Click this notification or open the tray menu to download directly or view on GitHub.",
                                            );
                                        }
                                    }
                                }
                                0 if manual => {
                                    let text = wide(std::ffi::OsStr::new(&format!(
                                        "You are using the latest version of TransparentBar (v{}).",
                                        updater::CURRENT_VERSION
                                    )));
                                    MessageBoxW(
                                        None,
                                        PCWSTR(text.as_ptr()),
                                        NAME,
                                        MB_OK | MB_ICONINFORMATION,
                                    );
                                }
                                _ if manual => {
                                    MessageBoxW(
                                        None,
                                        w!("Could not check for updates. Check your internet connection and try again."),
                                        NAME,
                                        MB_OK | MB_ICONWARNING,
                                    );
                                }
                                _ => (),
                            }
                            trim_working_set();
                        }
                        UPDATE_DOWNLOAD_MESSAGE => {
                            if let Some(outcome) = updater::take_download_outcome() {
                                match outcome {
                                    updater::DownloadOutcome::Ready { tag, path } => {
                                        if let Err(err) = updater::launch_installer(hwnd, &path) {
                                            let text = wide(std::ffi::OsStr::new(&format!(
                                                "Downloaded TransparentBar {tag}, but could not launch the installer.\n\n{err}\n\nOpen the GitHub release page instead?"
                                            )));
                                            if MessageBoxW(
                                                None,
                                                PCWSTR(text.as_ptr()),
                                                NAME,
                                                MB_YESNO | MB_ICONWARNING,
                                            ) == IDYES
                                            {
                                                updater::open_release_page(hwnd);
                                            }
                                        }
                                    }
                                    updater::DownloadOutcome::Failed { tag, reason } => {
                                        let text = wide(std::ffi::OsStr::new(&format!(
                                            "Could not download TransparentBar {tag} directly.\n\n{reason}\n\nOpen the GitHub release page instead?"
                                        )));
                                        if MessageBoxW(
                                            None,
                                            PCWSTR(text.as_ptr()),
                                            NAME,
                                            MB_YESNO | MB_ICONWARNING,
                                        ) == IDYES
                                        {
                                            updater::open_release_page(hwnd);
                                        }
                                    }
                                }
                            }
                            trim_working_set();
                        }
                        _ => {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }
                drop(menu_pipe);
                Ok(())
            })();
            MAIN_HWND.store(0, Ordering::Release);
            CONNECTOR_ENABLED.store(false, Ordering::Relaxed);
            SOLID_MAXIMIZED_ENABLED.store(false, Ordering::Relaxed);
            SOLID_ACTIVE.store(false, Ordering::Relaxed);
            CONNECTOR_VISIBLE.store(false, Ordering::Relaxed);
            DISPLAY_REFRESH_STEPS.store(0, Ordering::Relaxed);
            CONNECTOR_TIMER_MS.store(0, Ordering::Relaxed);
            let _ = KillTimer(hwnd, CONNECTOR_TIMER_ID);
            let _ = KillTimer(hwnd, REFRESH_TIMER_ID);
            if session_registered {
                let _ = WTSUnRegisterSessionNotification(hwnd);
            }
            connectors.clear();
            let restore = if let Some(service) = service.take() {
                service.restore()
            } else {
                Ok(())
            };
            let _ = Shell_NotifyIconW(
                NIM_DELETE,
                &NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: hwnd,
                    uID: 1,
                    ..Default::default()
                },
            );
            for hook in [foreground_hook, location_hook, cloak_hook] {
                if !hook.is_invalid() {
                    let _ = UnhookWinEvent(hook);
                }
            }
            let _ = DestroyWindow(hwnd);
            result.and(restore)
        })();
        let _ = CloseHandle(mutex);
        result
    }
}

/// Per-monitor DPI awareness keeps window geometry and screen capture in the same device pixels
/// at any scaling. Without it a scaled display samples rows far above the real window edge.
/// SetProcessDpiAwarenessContext needs Windows 10 1607, so it is resolved at runtime.
fn enable_dpi_awareness() -> bool {
    unsafe {
        if let Ok(user32) = GetModuleHandleW(w!("user32.dll")) {
            if let Some(address) = GetProcAddress(user32, s!("SetProcessDpiAwarenessContext")) {
                let set: unsafe extern "system" fn(isize) -> BOOL = std::mem::transmute(address);
                if set(-4).as_bool() {
                    return true; // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2
                }
            }
        }
        SetProcessDPIAware().as_bool()
    }
}

fn diagnose() -> Result<()> {
    protocol::trace("Host.Diagnose start");
    let session = XamlSession::connect(2, SolidState::TRANSPARENT_ALL)?;
    let start = Instant::now();
    let mut ready = false;
    unsafe {
        while start.elapsed() < Duration::from_secs(8) {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if session.ready()? {
                protocol::trace("Host.Diagnose Ready (read-only)");
                ready = true;
                break;
            }
            let _ = MsgWaitForMultipleObjects(None, false, 100, QS_ALLINPUT);
        }
    }
    let detail = session.status.describe();
    protocol::trace(&format!("Host.Diagnose stop: {detail}"));
    let restore = session.restore();
    if !ready {
        return Err(Error::new(E_FAIL, format!("Diagnostic timeout: {detail}")));
    }
    restore
}

fn main() {
    harden_process();
    protocol::trim_log_if_oversized();
    protocol::trace("Host.Main");
    enable_dpi_awareness();
    unsafe {
        if let Err(error) = CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() {
            show_error(&error);
            std::process::exit(1);
        }
        let diagnostic = std::env::args().any(|arg| arg == "--diagnose");
        let result = if diagnostic { diagnose() } else { run() };
        CoUninitialize();
        if let Err(error) = result {
            protocol::trace(&format!("Host.Error {error}"));
            if !diagnostic {
                show_error(&error);
            }
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_timer_does_not_consume_menu_or_callback_timers() {
        let window = HWND(0x100usize as *mut c_void);
        let own = MSG {
            hwnd: window,
            message: WM_TIMER,
            wParam: WPARAM(REFRESH_TIMER_ID),
            ..Default::default()
        };
        assert!(is_window_timer(window, &own, REFRESH_TIMER_ID));
        for foreign in [
            MSG {
                hwnd: HWND::default(),
                ..own
            },
            MSG {
                hwnd: HWND(0x200usize as *mut c_void),
                ..own
            },
            MSG {
                wParam: WPARAM(REFRESH_TIMER_ID + 1),
                ..own
            },
            MSG {
                lParam: LPARAM(1),
                ..own
            },
            MSG {
                message: WM_COMMAND,
                ..own
            },
        ] {
            assert!(
                !is_window_timer(window, &foreign, REFRESH_TIMER_ID),
                "foreign timer was consumed"
            );
        }
    }

    #[test]
    fn process_requests_per_monitor_v2_dpi_awareness() {
        type Current = unsafe extern "system" fn() -> isize;
        type Same = unsafe extern "system" fn(isize, isize) -> BOOL;
        unsafe {
            enable_dpi_awareness();
            let user32 = GetModuleHandleW(w!("user32.dll")).unwrap();
            let current: Current =
                GetProcAddress(user32, s!("GetThreadDpiAwarenessContext")).unwrap();
            let same: Same = std::mem::transmute(
                GetProcAddress(user32, s!("AreDpiAwarenessContextsEqual")).unwrap(),
            );
            assert!(
                same(current(), -4).as_bool(),
                "thread is not per-monitor aware v2"
            );
        }
    }

    #[test]
    fn connector_timer_is_owned_and_stops_when_disabled() {
        let window = HWND(0x100usize as *mut c_void);
        let tick = MSG {
            hwnd: window,
            message: WM_TIMER,
            wParam: WPARAM(CONNECTOR_TIMER_ID),
            ..Default::default()
        };
        assert!(is_window_timer(window, &tick, CONNECTOR_TIMER_ID));
        assert!(!is_window_timer(window, &tick, REFRESH_TIMER_ID));
        for foreign in [
            MSG {
                hwnd: HWND::default(),
                ..tick
            },
            MSG {
                wParam: WPARAM(CONNECTOR_TIMER_ID + 1),
                ..tick
            },
            MSG {
                lParam: LPARAM(1),
                ..tick
            },
        ] {
            assert!(!is_window_timer(window, &foreign, CONNECTOR_TIMER_ID));
        }
        assert_eq!(
            connector_interval(true, connector::ConnectorState::Active),
            Some(16)
        );
        assert_eq!(
            connector_interval(true, connector::ConnectorState::Settled),
            Some(64)
        );
        assert_eq!(
            connector_interval(true, connector::ConnectorState::Quiescent),
            Some(250)
        );
        assert_eq!(
            connector_interval(true, connector::ConnectorState::Hidden),
            Some(1000)
        );
        assert_eq!(
            connector_interval(false, connector::ConnectorState::Active),
            None
        );
        assert_eq!(
            connector_interval(false, connector::ConnectorState::Settled),
            None
        );
        assert_eq!(
            connector_interval(false, connector::ConnectorState::Quiescent),
            None
        );
        assert_eq!(
            connector_interval(false, connector::ConnectorState::Hidden),
            None
        );
    }

    #[test]
    fn connector_scanline_preserves_separate_colors_and_changes_with_content() {
        let row = [[30, 20, 10, 255], [200, 180, 160, 255], [60, 80, 100, 255]].concat();
        let capture = [row.clone(), row.clone()].concat();
        let colors = connector::smooth_scanline(&capture, 3, 2, 0);
        assert_eq!(colors, [(10, 20, 30), (160, 180, 200), (100, 80, 60)]);
        let mut pixels = vec![0; 3 * 4 * 4];
        connector::fill_gradient_columns(&mut pixels, 3, 4, &colors);
        assert_ne!(&pixels[0..4], &pixels[4..8]);
        assert_ne!(&pixels[4..8], &pixels[8..12]);
        assert!(pixels[3 * 3 * 4..].iter().all(|&byte| byte == 0));
        let mut scrolled = capture;
        scrolled[6] = 0;
        assert_ne!(connector::smooth_scanline(&scrolled, 3, 2, 0), colors);
        assert_eq!(
            connector::smooth_scanline(&row, 3, 1, 1),
            [(85, 100, 115), (90, 93, 96), (130, 130, 130)]
        );
        assert!(connector::smooth_scanline(&[], 0, 0, 8).is_empty());
    }

    #[test]
    fn support_destination_is_https_and_consistent() {
        let url = unsafe { SUPPORT_URL.to_string().unwrap() };
        assert_eq!(url, "https://yapp.ink/raflyf");
        let funding = include_str!("../.github/FUNDING.yml");
        assert_eq!(funding.trim(), format!("custom: ['{url}']"));
        assert!(!funding.to_ascii_lowercase().contains("saweria"));
        let readme = include_str!("../README.md");
        assert!(readme.contains(&format!("[buy me a coffee]({url})")));
        assert!(!readme.to_ascii_lowercase().contains("saweria"));
        let commands = [
            STARTUP,
            ABOUT,
            EXIT,
            CONNECTOR,
            UPDATE,
            SUPPORT,
            AUTO_UPDATE,
            SOLID_MAXIMIZED,
            PAUSE_TRANSPARENCY,
            BACKGROUND_TRANSPARENT,
            BACKGROUND_BLUR,
            BACKGROUND_ACRYLIC,
            BACKGROUND_OPACITY,
        ];
        for (index, id) in commands.iter().enumerate() {
            assert!(!commands[..index].contains(id), "duplicate menu command ID");
        }
        assert!(
            !command(HWND::default(), 0).unwrap(),
            "cancel must not exit"
        );
    }

    #[test]
    fn dynamic_policy_tracks_pause_state() {
        let base = DynamicPolicy {
            connector_enabled: true,
            solid_maximized: true,
            pause_transparency: false,
            paused: false,
            background_mode: BackgroundMode::Transparent,
            background_opacity: 60,
            background_tint: 0x202020,
        };
        assert!(!base.any_pause());
        assert!(base.connector_effective());
        let glass = DynamicPolicy {
            background_mode: BackgroundMode::Acrylic,
            ..base
        };
        assert!(glass.background_active());
        assert!(!glass.connector_effective());

        let user_paused = DynamicPolicy {
            pause_transparency: true,
            ..base
        };
        assert!(user_paused.any_pause());

        let power_paused = DynamicPolicy {
            paused: true,
            ..base
        };
        assert!(power_paused.any_pause());
    }

    #[test]
    fn startup_quotes_path_and_preserves_unicode() {
        let command = startup_command(Path::new(r"C:\My Apps\café\transparentbar.exe"));
        assert_eq!(command.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&command[..command.len() - 1]).unwrap(),
            r#""C:\My Apps\café\transparentbar.exe""#
        );
    }

    #[test]
    fn tray_menu_supports_legacy_and_keyboard_events() {
        for notification in [
            WM_CONTEXTMENU,
            WM_LBUTTONUP,
            WM_RBUTTONUP,
            NIN_SELECT,
            NIN_KEYSELECT,
        ] {
            assert!(is_tray_menu(notification));
        }
        assert!(!is_tray_menu(WM_MOUSEMOVE));
        assert!(!is_tray_menu(NIN_POPUPOPEN));
    }

    #[test]
    fn legacy_accent_layout_matches_x64() {
        assert_eq!(std::mem::size_of::<AccentPolicy>(), 16);
        assert_eq!(std::mem::offset_of!(CompositionData, data), 8);
        assert_eq!(std::mem::size_of::<CompositionData>(), 24);
    }

    #[test]
    fn legacy_accent_policy_maps_background_modes() {
        let transparent = legacy_accent_policy(SolidState::TRANSPARENT_ALL.with_glass(
            BackgroundMode::Transparent,
            60,
            0x112233,
        ));
        assert_eq!(
            (transparent.state, transparent.flags, transparent.color),
            (2, 0, 0)
        );

        let blur = legacy_accent_policy(SolidState::TRANSPARENT_ALL.with_glass(
            BackgroundMode::Blur,
            60,
            0x112233,
        ));
        assert_eq!((blur.state, blur.flags, blur.color), (3, 2, 0));

        let acrylic = legacy_accent_policy(SolidState::TRANSPARENT_ALL.with_glass(
            BackgroundMode::Acrylic,
            60,
            0x112233,
        ));
        assert_eq!(acrylic.state, 4);
        assert_eq!(acrylic.flags, 0);
        assert_eq!(acrylic.color, 0x99_33_22_11);
        let clear = legacy_accent_policy(SolidState::TRANSPARENT_ALL.with_glass(
            BackgroundMode::Acrylic,
            0,
            0x112233,
        ));
        assert_eq!(clear.color >> 24, 1, "legacy acrylic rejects zero alpha");
    }

    #[test]
    fn background_opacity_presets_cycle_and_stay_bounded() {
        assert_eq!(next_background_opacity(60), 80);
        assert_eq!(next_background_opacity(80), 20);
        assert_eq!(next_background_opacity(0), 20);
        assert_eq!(next_background_opacity(100), 20);
    }

    #[test]
    fn connector_gradient_fades_and_premultiplies_alpha() {
        let mut pixels = vec![0u8; 4 * 5 * 4];
        connector::fill_gradient_columns(&mut pixels, 4, 5, &[(200, 100, 50); 4]);
        let top_alpha = pixels[3];
        assert!(top_alpha > 150);
        assert_eq!(pixels[0], ((50u32 * u32::from(top_alpha)) / 255) as u8);
        assert_eq!(pixels[1], ((100u32 * u32::from(top_alpha)) / 255) as u8);
        assert_eq!(pixels[2], ((200u32 * u32::from(top_alpha)) / 255) as u8);
        let last = (4 * 4) * 4;
        assert_eq!(&pixels[last..last + 4], &[0, 0, 0, 0]);
        assert!(connector::is_shell_class("Shell_TrayWnd"));
        assert!(!connector::is_shell_class("Chrome_WidgetWin_1"));
        let bar = RECT {
            left: 0,
            top: 1032,
            right: 1920,
            bottom: 1080,
        };
        let maximised = RECT {
            left: -8,
            top: -8,
            right: 1928,
            bottom: 1040,
        };
        let fullscreen = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert!(connector::is_docked_above_taskbar(
            &maximised,
            &bar,
            &connector::metrics(96)
        ));
        assert!(!connector::is_docked_above_taskbar(
            &fullscreen,
            &bar,
            &connector::metrics(96)
        ));
    }

    #[test]
    fn updater_parses_release_tags_and_compares_versions() {
        assert_eq!(
            updater::extract_tag_from_location(
                "https://github.com/Raflyf/TransparentBar/releases/tag/v0.1.6"
            ),
            Some("v0.1.6".to_string())
        );
        assert_eq!(
            updater::extract_tag_from_location("https://evil.example/releases/tag/v9.9.9"),
            None
        );
        assert_eq!(
            updater::extract_tag_from_json(r#"{"tag_name": "v0.2.0", "draft": false}"#),
            Some("v0.2.0".to_string())
        );
        assert_eq!(
            updater::extract_tag_from_location(
                "https://github.com/Raflyf/TransparentBar/releases/tag/v0.1.7\0\0\0"
            ),
            Some("v0.1.7".to_string())
        );
        assert!(updater::is_newer("v0.1.6", "0.1.5"));
        assert!(updater::is_newer("v0.2.0", "0.1.5"));
        assert!(!updater::is_newer("v0.1.5", "0.1.5"));
        assert!(!updater::is_newer("v0.1.4", "0.1.5"));
    }

    #[test]
    fn explorer_path_verification_matches_only_system_root_explorer() {
        assert!(is_expected_explorer_path(
            r"C:\Windows\explorer.exe",
            r"C:\Windows"
        ));
        assert!(is_expected_explorer_path(
            r"\\?\c:\WINDOWS\EXPLORER.EXE",
            r"C:\Windows\"
        ));
        assert!(!is_expected_explorer_path(
            r"C:\Users\Public\explorer.exe",
            r"C:\Windows"
        ));
        assert!(!is_expected_explorer_path(
            r"C:\Windows\System32\explorer.exe",
            r"C:\Windows"
        ));
        assert!(!is_expected_explorer_path(
            r"C:\Windows\notepad.exe",
            r"C:\Windows"
        ));
    }

    #[test]
    fn remote_and_unc_paths_are_rejected_for_bridge_dll() {
        assert!(reject_remote_or_unc_path(r"\\server\share\transparentbar").is_err());
        assert!(reject_remote_or_unc_path(r"\\?\UNC\server\share\transparentbar").is_err());
        assert!(reject_remote_or_unc_path(r"relative\path").is_err());
    }

    #[test]
    fn reconnect_cooldown_rate_limits_reattachment() {
        let base = Instant::now();
        assert_eq!(reconnect_wait_ms(None, base), None);
        assert!(reconnect_wait_ms(Some(base), base + Duration::from_millis(500)).is_some());
        assert_eq!(
            reconnect_wait_ms(Some(base), base + RECONNECT_COOLDOWN),
            None
        );
    }

    #[test]
    fn stale_bridge_cleanup_removes_only_older_bridge_artifacts() {
        let root = std::env::temp_dir().join(format!(
            "transparentbar-bridge-cleanup-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let current = root.join(BRIDGE_FILE);
        let old_dll = root.join("transparentbar_bridge-0.2.4.dll");
        let old_bak = root.join("transparentbar_bridge-0.2.4.dll.old");
        let legacy_dll = root.join("transparentbar_bridge.dll");
        let legacy_bak = root.join("transparentbar_bridge.dll.old");
        let unrelated = root.join("README.md");
        for file in [
            &current,
            &old_dll,
            &old_bak,
            &legacy_dll,
            &legacy_bak,
            &unrelated,
        ] {
            std::fs::write(file, b"x").unwrap();
        }
        cleanup_stale_bridges_in(&root);
        assert!(current.exists());
        assert!(!old_dll.exists());
        assert!(!old_bak.exists());
        assert!(!legacy_dll.exists());
        assert!(!legacy_bak.exists());
        assert!(unrelated.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn connector_timer_sync_reprograms_when_foreground_wake_overrides_period() {
        let tracked = AtomicU32::new(CONNECTOR_IDLE_MS);
        // Simulate foreground_changed accelerating the OS timer to 16 ms.
        tracked.store(CONNECTOR_FAST_MS, Ordering::Relaxed);
        // Next idle tick must observe 16 != 1000 so it reprograms back to 1000 ms (not stuck at 16 ms).
        let desired = connector_interval(true, connector::ConnectorState::Hidden).unwrap();
        assert_ne!(tracked.load(Ordering::Relaxed), desired);
        assert_eq!(desired, CONNECTOR_IDLE_MS);
    }

    #[test]
    fn taskbar_timer_interval_respects_solid_and_connector_states() {
        // When another monitor is solid while a non-solid monitor runs an active connector,
        // keep the faster connector cadence instead of throttling to 1000 ms.
        assert_eq!(
            taskbar_timer_interval(true, true, connector::ConnectorState::Active),
            Some(CONNECTOR_FAST_MS)
        );
        assert_eq!(
            taskbar_timer_interval(true, true, connector::ConnectorState::Hidden),
            Some(CONNECTOR_IDLE_MS)
        );
        assert_eq!(
            taskbar_timer_interval(false, true, connector::ConnectorState::Hidden),
            Some(CONNECTOR_IDLE_MS)
        );
        // When solid-on-maximize is idle (not active) and connector is off, zero polling timers run.
        assert_eq!(
            taskbar_timer_interval(false, false, connector::ConnectorState::Hidden),
            None
        );
        // When solid is not active and connector is enabled, normal connector cadence resumes.
        assert_eq!(
            taskbar_timer_interval(true, false, connector::ConnectorState::Active),
            Some(CONNECTOR_FAST_MS)
        );
    }

    #[test]
    fn menu_help_position_flips_and_clamps_inside_work_area() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let anchor = RECT {
            left: 1500,
            top: 500,
            right: 1800,
            bottom: 530,
        };
        let (x, y) = menu_help_position_in(anchor, 459, 45, work);
        assert!(x + 459 <= work.right - MENU_HELP_GAP, "right overflow: {x}");
        assert!(x >= work.left + MENU_HELP_GAP);
        assert_eq!(x, anchor.left - 459 - MENU_HELP_GAP);
        assert_eq!(y, 500 + 15 - 22);

        let bottom_anchor = RECT {
            left: 200,
            top: 1000,
            right: 500,
            bottom: 1030,
        };
        let (_, y) = menu_help_position_in(bottom_anchor, 300, 60, work);
        assert!(y + 60 <= work.bottom - MENU_HELP_GAP);
        assert!(y >= work.top + MENU_HELP_GAP);

        let off_left_anchor = RECT {
            left: -400,
            top: 100,
            right: -380,
            bottom: 130,
        };
        let (x, _) = menu_help_position_in(off_left_anchor, 400, 40, work);
        assert_eq!(x, work.left + MENU_HELP_GAP);
    }

    #[test]
    fn menu_spec_uses_valid_unique_command_ids() {
        let items = build_menu_items().unwrap();
        assert!(items.len() >= 8);
        let mut seen = Vec::new();
        for item in &items {
            assert!(is_valid_menu_command(item.id), "invalid id {}", item.id);
            assert!(!seen.contains(&item.id), "duplicate id {}", item.id);
            assert!(
                !item.description.trim().is_empty(),
                "missing hover description for {}",
                item.label
            );
            seen.push(item.id);
        }
        for id in [BACKGROUND_BLUR, BACKGROUND_ACRYLIC] {
            let item = items.iter().find(|item| item.id == id).unwrap();
            assert!(
                item.description.contains("Transparency effects"),
                "glass mode help must mention Transparency effects: {}",
                item.description
            );
        }
        assert!(!is_valid_menu_command(0));
        assert!(!is_valid_menu_command(999));
        let wire = menu_ipc::format_menu_response(&items);
        assert!(wire.starts_with("v1\n"));
        assert!(!wire.contains('&'));
    }
}
