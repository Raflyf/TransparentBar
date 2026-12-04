use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Write,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock,
    },
};
use windows::{
    core::{s, w, Error, Result, HRESULT, PCWSTR},
    Win32::{
        Foundation::*,
        Networking::WinHttp::*,
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
        UI::{
            Controls::{
                TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TASKDIALOG_BUTTON, TDCBF_CANCEL_BUTTON,
                TDF_ALLOW_DIALOG_CANCELLATION, TDF_USE_COMMAND_LINKS, TD_INFORMATION_ICON,
            },
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_URL: PCWSTR = w!("https://github.com/Raflyf/TransparentBar/releases/latest");
const EXPECTED_RELEASE_TAG_PREFIX: &str = "https://github.com/Raflyf/TransparentBar/releases/tag/";
const ALLOWED_DOWNLOAD_HOSTS: [&str; 4] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];
const MIN_MSI_BYTES: u64 = 64 * 1024;
const MAX_MSI_BYTES: u64 = 32 * 1024 * 1024;
const MAX_REDIRECT_HOPS: usize = 4;
const MSI_OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const BTN_DOWNLOAD_DIRECT: i32 = 101;
const BTN_OPEN_GITHUB: i32 = 102;

static CHECKING: AtomicBool = AtomicBool::new(false);
static DOWNLOADING: AtomicBool = AtomicBool::new(false);
static AVAILABLE: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static LAST_DOWNLOAD: OnceLock<Mutex<Option<DownloadOutcome>>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateChoice {
    DownloadDirect,
    OpenGitHub,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadOutcome {
    Ready { tag: String, path: PathBuf },
    Failed { tag: String, reason: String },
}

struct WinHttpHandle(*mut core::ffi::c_void);
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

pub fn available_tag() -> Option<String> {
    AVAILABLE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
}

fn set_available_tag(tag: String) {
    if let Ok(mut guard) = AVAILABLE.get_or_init(|| Mutex::new(None)).lock() {
        *guard = Some(tag);
    }
}

pub fn is_downloading() -> bool {
    DOWNLOADING.load(Ordering::Acquire)
}

fn set_download_outcome(outcome: DownloadOutcome) {
    if let Ok(mut guard) = LAST_DOWNLOAD.get_or_init(|| Mutex::new(None)).lock() {
        *guard = Some(outcome);
    }
}

pub fn take_download_outcome() -> Option<DownloadOutcome> {
    LAST_DOWNLOAD
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()
        .and_then(|mut guard| guard.take())
}

pub fn open_release_page(hwnd: HWND) {
    unsafe {
        let _ = ShellExecuteW(hwnd, w!("open"), RELEASES_URL, None, None, SW_SHOWNORMAL);
    }
}

fn wide_str(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain([0]).collect()
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Shows a native Windows command-link dialog offering direct download & install vs opening GitHub.
/// Dynamically resolves `TaskDialogIndirect` from manifested `comctl32.dll` v6 with `MessageBoxW` fallback.
pub fn prompt_update_choice(_hwnd: HWND, tag: &str) -> UpdateChoice {
    if let Some(choice) = prompt_task_dialog(tag) {
        return choice;
    }
    let body = wide_str(&format!(
        "A new release ({tag}) is available on GitHub.\n\nCurrent version: v{CURRENT_VERSION}\n\nYes: Download and install directly\nNo: View on GitHub\nCancel: Later"
    ));
    let title = wide_str("TransparentBar Update");
    let res = unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNOCANCEL | MB_ICONINFORMATION,
        )
    };
    if res == IDYES {
        UpdateChoice::DownloadDirect
    } else if res == IDNO {
        UpdateChoice::OpenGitHub
    } else {
        UpdateChoice::Cancel
    }
}

fn prompt_task_dialog(tag: &str) -> Option<UpdateChoice> {
    type TaskDialogIndirectFn = unsafe extern "system" fn(
        *const TASKDIALOGCONFIG,
        *mut i32,
        *mut i32,
        *mut BOOL,
    ) -> HRESULT;

    unsafe {
        let module = LoadLibraryW(w!("comctl32.dll")).ok()?;
        let proc = GetProcAddress(module, s!("TaskDialogIndirect"));
        let result = proc.and_then(|addr| {
            let task_dialog: TaskDialogIndirectFn = std::mem::transmute(addr);
            let title = wide_str("TransparentBar Update");
            let instruction = wide_str(&format!("TransparentBar {tag} is available"));
            let content = wide_str(&format!(
                "Current version: v{CURRENT_VERSION}\n\nChoose how you want to update:"
            ));
            let dl_label = wide_str(&format!(
                "Download and install directly\nDownloads TransparentBar-setup-v{}.msi from GitHub and launches setup automatically.",
                tag.trim_start_matches(['v', 'V'])
            ));
            let gh_label = wide_str(
                "View on GitHub\nOpens the GitHub Releases page in your browser.",
            );
            let buttons = [
                TASKDIALOG_BUTTON {
                    nButtonID: BTN_DOWNLOAD_DIRECT,
                    pszButtonText: PCWSTR(dl_label.as_ptr()),
                },
                TASKDIALOG_BUTTON {
                    nButtonID: BTN_OPEN_GITHUB,
                    pszButtonText: PCWSTR(gh_label.as_ptr()),
                },
            ];
            let config = TASKDIALOGCONFIG {
                cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
                hwndParent: HWND::default(),
                dwFlags: TDF_USE_COMMAND_LINKS | TDF_ALLOW_DIALOG_CANCELLATION,
                dwCommonButtons: TDCBF_CANCEL_BUTTON,
                pszWindowTitle: PCWSTR(title.as_ptr()),
                Anonymous1: TASKDIALOGCONFIG_0 {
                    pszMainIcon: TD_INFORMATION_ICON,
                },
                pszMainInstruction: PCWSTR(instruction.as_ptr()),
                pszContent: PCWSTR(content.as_ptr()),
                cButtons: buttons.len() as u32,
                pButtons: buttons.as_ptr(),
                nDefaultButton: BTN_DOWNLOAD_DIRECT,
                ..Default::default()
            };
            let mut pressed = 0i32;
            let hr = task_dialog(
                &config,
                &mut pressed,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if hr.is_err() {
                return None;
            }
            Some(match pressed {
                BTN_DOWNLOAD_DIRECT => UpdateChoice::DownloadDirect,
                BTN_OPEN_GITHUB => UpdateChoice::OpenGitHub,
                _ => UpdateChoice::Cancel,
            })
        });
        let _ = FreeLibrary(module);
        result
    }
}

pub fn check_in_background(hwnd: HWND, manual: bool, notify_message: u32) {
    if CHECKING.swap(true, Ordering::AcqRel) {
        return;
    }
    let hwnd_raw = hwnd.0 as usize;
    let spawn = std::thread::Builder::new()
        .name("update-check".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let outcome = fetch_latest_tag();
            CHECKING.store(false, Ordering::Release);
            let target = HWND(hwnd_raw as *mut core::ffi::c_void);
            match outcome {
                Ok(tag) if is_newer(&tag, CURRENT_VERSION) => {
                    set_available_tag(tag);
                    unsafe {
                        let _ = PostMessageW(
                            target,
                            notify_message,
                            WPARAM(usize::from(manual)),
                            LPARAM(1),
                        );
                    }
                }
                Ok(tag) if manual => {
                    if is_newer(&tag, CURRENT_VERSION) {
                        set_available_tag(tag);
                    }
                    unsafe {
                        let _ = PostMessageW(target, notify_message, WPARAM(1), LPARAM(0));
                    }
                }
                Err(_) if manual => unsafe {
                    let _ = PostMessageW(target, notify_message, WPARAM(1), LPARAM(-1));
                },
                _ => unsafe {
                    // Notify the main loop so cold WinHTTP/Crypt32 pages can be trimmed from the working set.
                    let _ = PostMessageW(target, notify_message, WPARAM(0), LPARAM(2));
                },
            }
        });
    if spawn.is_err() {
        CHECKING.store(false, Ordering::Release);
    }
}

pub fn download_in_background(hwnd: HWND, tag: String, notify_message: u32) -> bool {
    if DOWNLOADING.swap(true, Ordering::AcqRel) {
        return false;
    }
    show_balloon(
        hwnd,
        &format!("Downloading TransparentBar {tag}..."),
        "The installer will start automatically once the download completes.",
    );
    let hwnd_raw = hwnd.0 as usize;
    let spawn = std::thread::Builder::new()
        .name("update-download".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let result = download_release_msi(&tag);
            let ok = result.is_ok();
            match result {
                Ok(path) => set_download_outcome(DownloadOutcome::Ready { tag, path }),
                Err(err) => set_download_outcome(DownloadOutcome::Failed {
                    tag,
                    reason: err.message().to_string(),
                }),
            }
            DOWNLOADING.store(false, Ordering::Release);
            let target = HWND(hwnd_raw as *mut core::ffi::c_void);
            unsafe {
                let _ = PostMessageW(target, notify_message, WPARAM(usize::from(ok)), LPARAM(0));
            }
        });
    if spawn.is_err() {
        DOWNLOADING.store(false, Ordering::Release);
        return false;
    }
    true
}

pub fn launch_installer(hwnd: HWND, path: &Path) -> Result<()> {
    let file = wide_path(path);
    unsafe {
        let mut request = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_FLAG_NO_UI,
            hwnd,
            lpVerb: w!("open"),
            lpFile: PCWSTR(file.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut request)
    }
}

pub fn show_balloon(hwnd: HWND, title: &str, body: &str) {
    unsafe {
        let mut icon = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        copy_wide(&mut icon.szInfoTitle, title);
        copy_wide(&mut icon.szInfo, body);
        let _ = Shell_NotifyIconW(NIM_MODIFY, &icon);
    }
}

fn copy_wide(dest: &mut [u16], text: &str) {
    let limit = dest.len().saturating_sub(1);
    for (slot, ch) in dest.iter_mut().take(limit).zip(text.encode_utf16()) {
        *slot = ch;
    }
}

unsafe fn open_hardened_session_with_timeouts(
    connect_ms: i32,
    receive_ms: i32,
) -> Result<WinHttpHandle> {
    let session = WinHttpHandle(WinHttpOpen(
        w!("TransparentBar"),
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        PCWSTR::null(),
        PCWSTR::null(),
        0,
    ));
    if session.0.is_null() {
        return Err(Error::from_win32());
    }
    WinHttpSetTimeouts(session.0, connect_ms, connect_ms, connect_ms, receive_ms)?;
    let tls_12_13 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
    if WinHttpSetOption(
        Some(session.0),
        WINHTTP_OPTION_SECURE_PROTOCOLS,
        Some(&tls_12_13.to_ne_bytes()),
    )
    .is_err()
    {
        let tls_12 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
        WinHttpSetOption(
            Some(session.0),
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            Some(&tls_12.to_ne_bytes()),
        )?;
    }
    Ok(session)
}

unsafe fn open_hardened_session() -> Result<WinHttpHandle> {
    open_hardened_session_with_timeouts(5000, 5000)
}

unsafe fn harden_request(request: *mut core::ffi::c_void) -> Result<()> {
    let revocation = WINHTTP_ENABLE_SSL_REVOCATION;
    WinHttpSetOption(
        Some(request),
        WINHTTP_OPTION_ENABLE_FEATURE,
        Some(&revocation.to_ne_bytes()),
    )?;
    let autologon = WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH;
    WinHttpSetOption(
        Some(request),
        WINHTTP_OPTION_AUTOLOGON_POLICY,
        Some(&autologon.to_ne_bytes()),
    )?;
    let redirect = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
    WinHttpSetOption(
        Some(request),
        WINHTTP_OPTION_REDIRECT_POLICY,
        Some(&redirect.to_ne_bytes()),
    )?;
    Ok(())
}

unsafe fn query_http_status(request: *mut core::ffi::c_void) -> Result<u32> {
    let mut status_code = 0u32;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    let mut index = 0u32;
    WinHttpQueryHeaders(
        request,
        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
        PCWSTR::null(),
        Some((&mut status_code as *mut u32).cast()),
        &mut bytes,
        &mut index,
    )?;
    Ok(status_code)
}

unsafe fn query_location_header(request: *mut core::ffi::c_void) -> Result<String> {
    let mut buffer = vec![0u16; 4096];
    let mut bytes = (buffer.len() * std::mem::size_of::<u16>()) as u32;
    let mut index = 0u32;
    WinHttpQueryHeaders(
        request,
        WINHTTP_QUERY_LOCATION,
        PCWSTR::null(),
        Some(buffer.as_mut_ptr().cast()),
        &mut bytes,
        &mut index,
    )?;
    let nul = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Ok(String::from_utf16_lossy(&buffer[..nul]))
}

unsafe fn query_content_length(request: *mut core::ffi::c_void) -> Option<u64> {
    let mut buffer = [0u16; 32];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    let mut index = 0u32;
    WinHttpQueryHeaders(
        request,
        WINHTTP_QUERY_CONTENT_LENGTH,
        PCWSTR::null(),
        Some(buffer.as_mut_ptr().cast()),
        &mut bytes,
        &mut index,
    )
    .ok()?;
    let nul = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..nul])
        .trim()
        .parse::<u64>()
        .ok()
}

fn updates_dir() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
        Error::new(
            E_FAIL,
            "Could not resolve %LOCALAPPDATA% for update download.",
        )
    })?;
    let dir = PathBuf::from(local).join("TransparentBar").join("Updates");
    fs::create_dir_all(&dir)
        .map_err(|err| Error::new(E_FAIL, format!("Could not create updates folder: {err}")))?;
    Ok(dir)
}

fn cleanup_old_installers(dir: &Path, keep_name: &str) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let is_installer = name.starts_with("TransparentBar-setup-")
            && (name.ends_with(".msi") || name.ends_with(".msi.part"));
        if is_installer && !name.eq_ignore_ascii_case(keep_name) {
            let _ = fs::remove_file(path);
        }
    }
}

fn download_release_msi(tag: &str) -> Result<PathBuf> {
    let ver = validate_release_tag(tag)
        .ok_or_else(|| Error::new(E_INVALIDARG, "Invalid release tag format."))?;
    let file_name = format!("TransparentBar-setup-v{ver}.msi");
    let mut host = "github.com".to_owned();
    let mut path = format!("/Raflyf/TransparentBar/releases/download/{tag}/{file_name}");

    let dir = updates_dir()?;
    cleanup_old_installers(&dir, &file_name);
    let dest = dir.join(&file_name);
    let part = dir.join(format!("{file_name}.part"));

    unsafe {
        let session = open_hardened_session_with_timeouts(10_000, 30_000)?;
        for _ in 0..=MAX_REDIRECT_HOPS {
            let host_w = wide_str(&host);
            let path_w = wide_str(&path);
            let connect = WinHttpHandle(WinHttpConnect(
                session.0,
                PCWSTR(host_w.as_ptr()),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ));
            if connect.0.is_null() {
                return Err(Error::from_win32());
            }
            let request = WinHttpHandle(WinHttpOpenRequest(
                connect.0,
                w!("GET"),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ));
            if request.0.is_null() {
                return Err(Error::from_win32());
            }
            harden_request(request.0)?;
            WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
            let status = query_http_status(request.0)?;
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let location = query_location_header(request.0)?;
                let (next_host, next_path) =
                    parse_allowed_download_url(&location).ok_or_else(|| {
                        Error::new(
                            E_ACCESSDENIED,
                            "Download redirect pointed to an untrusted host.",
                        )
                    })?;
                host = next_host;
                path = next_path;
                continue;
            }
            if status != 200 {
                return Err(Error::new(
                    E_FAIL,
                    format!("GitHub returned HTTP {status} while downloading the installer."),
                ));
            }
            let expected_len = query_content_length(request.0);
            if let Some(len) = expected_len {
                if !(MIN_MSI_BYTES..=MAX_MSI_BYTES).contains(&len) {
                    return Err(Error::new(
                        E_FAIL,
                        format!("Unexpected installer size ({len} bytes)."),
                    ));
                }
            }

            let write_result = (|| -> Result<()> {
                let mut file = File::create(&part).map_err(|err| {
                    Error::new(E_FAIL, format!("Could not create temporary file: {err}"))
                })?;
                let mut buf = [0u8; 16 * 1024];
                let mut header = [0u8; 8];
                let mut header_len = 0usize;
                let mut total = 0u64;
                loop {
                    let mut read = 0u32;
                    WinHttpReadData(
                        request.0,
                        buf.as_mut_ptr().cast(),
                        buf.len() as u32,
                        &mut read,
                    )?;
                    if read == 0 {
                        break;
                    }
                    let slice = &buf[..read as usize];
                    if header_len < header.len() {
                        let copy = (header.len() - header_len).min(slice.len());
                        header[header_len..header_len + copy].copy_from_slice(&slice[..copy]);
                        header_len += copy;
                    }
                    total = total.saturating_add(slice.len() as u64);
                    if total > MAX_MSI_BYTES {
                        return Err(Error::new(
                            E_FAIL,
                            "Downloaded installer exceeded the maximum allowed size.",
                        ));
                    }
                    file.write_all(slice).map_err(|err| {
                        Error::new(E_FAIL, format!("Failed writing installer file: {err}"))
                    })?;
                }
                file.flush().map_err(|err| {
                    Error::new(E_FAIL, format!("Failed flushing installer file: {err}"))
                })?;
                drop(file);

                if total < MIN_MSI_BYTES {
                    return Err(Error::new(
                        E_FAIL,
                        "Downloaded installer is smaller than expected.",
                    ));
                }
                if let Some(expected) = expected_len {
                    if total != expected {
                        return Err(Error::new(
                            E_FAIL,
                            "Downloaded installer was truncated before completion.",
                        ));
                    }
                }
                if header_len < header.len() || !is_valid_msi_header(&header) {
                    return Err(Error::new(
                        E_FAIL,
                        "Downloaded file is not a valid Windows MSI package.",
                    ));
                }
                let _ = fs::remove_file(&dest);
                fs::rename(&part, &dest).map_err(|err| {
                    Error::new(E_FAIL, format!("Could not finalize installer file: {err}"))
                })?;
                Ok(())
            })();
            if write_result.is_err() {
                let _ = fs::remove_file(&part);
            }
            write_result?;
            return Ok(dest);
        }
    }
    Err(Error::new(
        E_FAIL,
        "Too many redirects while downloading the installer.",
    ))
}

fn fetch_latest_tag() -> Result<String> {
    fetch_tag_from_redirect().or_else(|_| fetch_tag_from_api())
}

fn fetch_tag_from_redirect() -> Result<String> {
    unsafe {
        let session = open_hardened_session()?;
        let connect = WinHttpHandle(WinHttpConnect(
            session.0,
            w!("github.com"),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ));
        if connect.0.is_null() {
            return Err(Error::from_win32());
        }
        let request = WinHttpHandle(WinHttpOpenRequest(
            connect.0,
            w!("HEAD"),
            w!("/Raflyf/TransparentBar/releases/latest"),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err(Error::from_win32());
        }
        harden_request(request.0)?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
        let status = query_http_status(request.0)?;
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Err(Error::new(
                E_FAIL,
                format!("Unexpected redirect status HTTP {status}."),
            ));
        }
        let location = query_location_header(request.0)?;
        extract_tag_from_location(&location)
            .ok_or_else(|| Error::new(E_FAIL, "Release tag was not found in redirect location."))
    }
}

fn fetch_tag_from_api() -> Result<String> {
    unsafe {
        let session = open_hardened_session()?;
        let connect = WinHttpHandle(WinHttpConnect(
            session.0,
            w!("api.github.com"),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ));
        if connect.0.is_null() {
            return Err(Error::from_win32());
        }
        let request = WinHttpHandle(WinHttpOpenRequest(
            connect.0,
            w!("GET"),
            w!("/repos/Raflyf/TransparentBar/releases/latest"),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err(Error::from_win32());
        }
        harden_request(request.0)?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
        let status = query_http_status(request.0)?;
        if status != 200 {
            return Err(Error::new(
                E_FAIL,
                format!("GitHub API returned HTTP {status}."),
            ));
        }
        let mut body = Vec::with_capacity(4096);
        let mut chunk = [0u8; 2048];
        loop {
            let mut read = 0u32;
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut read,
            )?;
            if read == 0 || body.len() > 65536 {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
        }
        let text = String::from_utf8_lossy(&body);
        extract_tag_from_json(&text)
            .ok_or_else(|| Error::new(E_FAIL, "Release tag was not found in API response."))
    }
}

pub(crate) fn validate_release_tag(tag: &str) -> Option<String> {
    let trimmed = tag.trim();
    if trimmed.is_empty()
        || trimmed.len() > 32
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'v' | b'V' | b'.'))
    {
        return None;
    }
    let (maj, min, patch) = parse_semver(trimmed)?;
    Some(format!("{maj}.{min}.{patch}"))
}

pub(crate) fn parse_allowed_download_url(url: &str) -> Option<(String, String)> {
    let trimmed = url.trim_end_matches('\0').trim();
    let rest = trimmed.strip_prefix("https://")?;
    let slash = rest.find('/')?;
    let authority = &rest[..slash];
    let path = &rest[slash..];
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains(':')
        || path.is_empty()
        || path.bytes().any(|b| b.is_ascii_control())
    {
        return None;
    }
    let host_lower = authority.to_ascii_lowercase();
    if !ALLOWED_DOWNLOAD_HOSTS.contains(&host_lower.as_str()) {
        return None;
    }
    Some((host_lower, path.to_owned()))
}

#[inline]
pub(crate) fn is_valid_msi_header(header: &[u8]) -> bool {
    header.len() >= MSI_OLE_MAGIC.len() && header[..MSI_OLE_MAGIC.len()] == MSI_OLE_MAGIC
}

pub(crate) fn extract_tag_from_location(location: &str) -> Option<String> {
    let trimmed = location.trim_end_matches('\0').trim();
    let tail = trimmed.strip_prefix(EXPECTED_RELEASE_TAG_PREFIX)?;
    let tag = tail.split(['?', '#', '/']).next()?.trim();
    if parse_semver(tag).is_some() {
        Some(tag.to_string())
    } else {
        None
    }
}

pub(crate) fn extract_tag_from_json(json: &str) -> Option<String> {
    let (_, rest) = json.split_once("\"tag_name\"")?;
    let (_, after_colon) = rest.split_once(':')?;
    let trimmed = after_colon.trim_start();
    let inner = trimmed.strip_prefix('"')?;
    let (tag, _) = inner.split_once('"')?;
    if parse_semver(tag).is_some() {
        Some(tag.to_string())
    } else {
        None
    }
}

pub(crate) fn parse_semver(version: &str) -> Option<(u32, u32, u32)> {
    let clean = version
        .trim_matches(|c: char| c.is_whitespace() || c == '\0')
        .trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub(crate) fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_semver(candidate), parse_semver(current)) {
        (Some(cand), Some(curr)) => cand > curr,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_tag_validation_rejects_traversal_and_query_injection() {
        assert_eq!(validate_release_tag("v0.2.9"), Some("0.2.9".to_owned()));
        assert_eq!(validate_release_tag("0.2.10"), Some("0.2.10".to_owned()));
        assert_eq!(validate_release_tag("../v0.2.9"), None);
        assert_eq!(validate_release_tag("v0.2.9/evil"), None);
        assert_eq!(validate_release_tag("v0.2.9?x=1"), None);
        assert_eq!(validate_release_tag("v0.2"), None);
    }

    #[test]
    fn allowed_download_url_enforces_https_and_github_hosts_only() {
        assert_eq!(
            parse_allowed_download_url(
                "https://release-assets.githubusercontent.com/github-production-release-asset/123/setup.msi?sig=abc"
            ),
            Some((
                "release-assets.githubusercontent.com".to_owned(),
                "/github-production-release-asset/123/setup.msi?sig=abc".to_owned()
            ))
        );
        assert_eq!(
            parse_allowed_download_url("https://OBJECTS.GITHUBUSERCONTENT.COM/a/b.msi"),
            Some((
                "objects.githubusercontent.com".to_owned(),
                "/a/b.msi".to_owned()
            ))
        );
        assert_eq!(
            parse_allowed_download_url("http://github.com/Raflyf/TransparentBar/file.msi"),
            None
        );
        assert_eq!(
            parse_allowed_download_url("https://github.com.evil.example/file.msi"),
            None
        );
        assert_eq!(
            parse_allowed_download_url("https://user@github.com/file.msi"),
            None
        );
        assert_eq!(
            parse_allowed_download_url("https://github.com:8443/file.msi"),
            None
        );
    }

    #[test]
    fn msi_header_validation_matches_ole_compound_signature() {
        assert!(is_valid_msi_header(&MSI_OLE_MAGIC));
        assert!(!is_valid_msi_header(b"<!DOCTYPE html>"));
        assert!(!is_valid_msi_header(&[0xD0, 0xCF, 0x11]));
    }
}
