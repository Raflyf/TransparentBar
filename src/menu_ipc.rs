use std::{
    ffi::OsStr,
    os::windows::ffi::OsStrExt,
    sync::Arc,
    thread::{self, JoinHandle},
};
use windows::{
    core::{Error, Result, PCWSTR},
    Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_BROKEN_PIPE, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING,
            ERROR_NO_DATA, ERROR_PIPE_CONNECTED, E_FAIL, HANDLE, INVALID_HANDLE_VALUE,
            WAIT_OBJECT_0,
        },
        Storage::FileSystem::{
            ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
            PIPE_ACCESS_DUPLEX,
        },
        System::{
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
                PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
            },
            Threading::{CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE},
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        },
    },
};

use crate::protocol::OwnerSecurityAttributes;

pub const MENU_PIPE_NAME: &str = r"\\.\pipe\Raflyf.TransparentBar.Menu.v1";
const MAX_REQUEST_BYTES: usize = 256;
const PIPE_BUFFER_BYTES: u32 = 4096;
const IO_TIMEOUT_MS: u32 = 2000;
const DRAIN_TIMEOUT_MS: u32 = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItemSpec {
    pub id: usize,
    pub label: String,
    pub description: String,
    pub checked: bool,
    pub separator_before: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpcRequest {
    List,
    Exec(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IpcExecResult {
    Ok,
    Quit,
    Err(String),
}

impl IpcExecResult {
    pub fn encode(&self) -> String {
        match self {
            Self::Ok => "ok\n".to_owned(),
            Self::Quit => "quit\n".to_owned(),
            Self::Err(msg) => {
                let clean = sanitize_wire_text(msg);
                if clean.is_empty() {
                    "err\tCommand failed\n".to_owned()
                } else {
                    format!("err\t{clean}\n")
                }
            }
        }
    }
}

/// Strips Win32 menu accelerator mnemonics (`&x` -> `x`, `&&` -> `&`).
pub fn strip_win32_mnemonic(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '&' {
            if chars.peek() == Some(&'&') {
                let _ = chars.next();
                out.push('&');
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn sanitize_wire_text(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control() && *c != '\t')
        .collect::<String>()
        .trim()
        .to_owned()
}

pub fn format_menu_response(items: &[MenuItemSpec]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64 + items.len() * 48);
    out.push_str("v1\n");
    for item in items {
        let label = sanitize_wire_text(&strip_win32_mnemonic(&item.label));
        if item.id == 0 || label.is_empty() {
            continue;
        }
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{}",
            item.id,
            u8::from(item.checked),
            u8::from(item.separator_before),
            label
        );
    }
    out.push_str("end\n");
    out
}

pub fn parse_request(raw: &str) -> Option<IpcRequest> {
    let line = raw.trim_end_matches(['\r', '\n']);
    if line == "LIST" {
        return Some(IpcRequest::List);
    }
    if let Some(rest) = line.strip_prefix("EXEC\t") {
        if rest.is_empty() || rest.bytes().any(|b| !b.is_ascii_digit()) {
            return None;
        }
        let id = rest.parse::<usize>().ok()?;
        return (id > 0).then_some(IpcRequest::Exec(id));
    }
    None
}

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `OwnedHandle` exclusively owns this Win32 handle.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct SendHandle(HANDLE);
impl SendHandle {
    #[inline]
    fn get(self) -> HANDLE {
        self.0
    }
}
// SAFETY: Win32 `HANDLE` values are process-scoped kernel object identifiers safe to move
// across threads when synchronized by explicit ownership/stop-event signaling.
unsafe impl Send for SendHandle {}

fn wide_nul(value: &str) -> Vec<u16> {
    OsStr::new(value).encode_wide().chain([0]).collect()
}

enum WaitOutcome {
    Completed,
    Stopped,
    TimedOutOrFailed,
}

fn wait_overlapped(
    pipe: HANDLE,
    io_event: HANDLE,
    stop_event: HANDLE,
    timeout_ms: u32,
) -> WaitOutcome {
    let handles = [io_event, stop_event];
    // SAFETY: `handles` contains two valid event handles owned by the server thread/struct.
    let wait = unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) };
    if wait == WAIT_OBJECT_0 {
        WaitOutcome::Completed
    } else {
        // SAFETY: cancels any pending overlapped I/O on `pipe` before the caller's stack
        // `OVERLAPPED` goes out of scope.
        unsafe {
            let _ = CancelIoEx(pipe, None);
        }
        if wait.0 == WAIT_OBJECT_0.0 + 1 {
            WaitOutcome::Stopped
        } else {
            WaitOutcome::TimedOutOrFailed
        }
    }
}

fn connect_client(pipe: HANDLE, io_event: HANDLE, stop_event: HANDLE) -> Option<bool> {
    // SAFETY: `io_event` is a valid manual-reset event exclusively used by this thread.
    unsafe {
        let _ = ResetEvent(io_event);
    }
    let mut overlapped = OVERLAPPED {
        hEvent: io_event,
        ..Default::default()
    };
    // SAFETY: `pipe` is a valid overlapped named pipe handle; `overlapped` remains pinned on
    // stack until either immediate completion or `wait_overlapped` + `CancelIoEx`/`GetOverlappedResult`.
    let res = unsafe { ConnectNamedPipe(pipe, Some(&mut overlapped)) };
    match res {
        Ok(()) => Some(true),
        Err(err) => {
            let code = err.code();
            if code == ERROR_PIPE_CONNECTED.to_hresult() {
                Some(true)
            } else if code == ERROR_IO_PENDING.to_hresult() {
                match wait_overlapped(pipe, io_event, stop_event, INFINITE) {
                    WaitOutcome::Completed => {
                        let mut transferred = 0u32;
                        // SAFETY: `overlapped` has completed (`io_event` signaled).
                        let ok = unsafe {
                            GetOverlappedResult(pipe, &overlapped, &mut transferred, false).is_ok()
                        };
                        Some(ok)
                    }
                    WaitOutcome::Stopped => {
                        let mut transferred = 0u32;
                        // SAFETY: wait for cancelled I/O completion before dropping stack `overlapped`.
                        let _ = unsafe {
                            GetOverlappedResult(pipe, &overlapped, &mut transferred, true)
                        };
                        None
                    }
                    WaitOutcome::TimedOutOrFailed => {
                        let mut transferred = 0u32;
                        // SAFETY: wait for cancelled I/O completion before dropping stack `overlapped`.
                        let _ = unsafe {
                            GetOverlappedResult(pipe, &overlapped, &mut transferred, true)
                        };
                        Some(false)
                    }
                }
            } else {
                Some(false)
            }
        }
    }
}

fn read_request_line(pipe: HANDLE, io_event: HANDLE, stop_event: HANDLE) -> Option<String> {
    let mut total = Vec::with_capacity(64);
    let mut chunk = [0u8; MAX_REQUEST_BYTES];
    while total.len() < MAX_REQUEST_BYTES {
        let remaining = MAX_REQUEST_BYTES - total.len();
        // SAFETY: `io_event` is owned exclusively by this worker thread.
        unsafe {
            let _ = ResetEvent(io_event);
        }
        let mut overlapped = OVERLAPPED {
            hEvent: io_event,
            ..Default::default()
        };
        let mut read_now = 0u32;
        // SAFETY: `chunk[..remaining]` and `overlapped` stay alive until the I/O finishes or cancels.
        let res = unsafe {
            ReadFile(
                pipe,
                Some(&mut chunk[..remaining]),
                Some(&mut read_now),
                Some(&mut overlapped),
            )
        };
        let got = match res {
            Ok(()) => read_now as usize,
            Err(err) if err.code() == ERROR_IO_PENDING.to_hresult() => {
                match wait_overlapped(pipe, io_event, stop_event, IO_TIMEOUT_MS) {
                    WaitOutcome::Completed => {
                        let mut transferred = 0u32;
                        // SAFETY: I/O signaled complete on `io_event`.
                        if unsafe {
                            GetOverlappedResult(pipe, &overlapped, &mut transferred, false).is_err()
                        } {
                            return None;
                        }
                        transferred as usize
                    }
                    WaitOutcome::Stopped | WaitOutcome::TimedOutOrFailed => {
                        let mut transferred = 0u32;
                        // SAFETY: drain cancelled I/O before dropping `chunk` and `overlapped`.
                        let _ = unsafe {
                            GetOverlappedResult(pipe, &overlapped, &mut transferred, true)
                        };
                        return None;
                    }
                }
            }
            Err(err)
                if err.code() == ERROR_BROKEN_PIPE.to_hresult()
                    || err.code() == ERROR_NO_DATA.to_hresult() =>
            {
                break;
            }
            Err(_) => return None,
        };
        if got == 0 {
            break;
        }
        total.extend_from_slice(&chunk[..got]);
        if total.contains(&b'\n') {
            break;
        }
    }
    if total.is_empty() || total.len() > MAX_REQUEST_BYTES {
        return None;
    }
    std::str::from_utf8(&total).ok().map(str::to_owned)
}

fn write_all_overlapped(pipe: HANDLE, io_event: HANDLE, stop_event: HANDLE, mut data: &[u8]) {
    while !data.is_empty() {
        // SAFETY: `io_event` is owned exclusively by this worker thread.
        unsafe {
            let _ = ResetEvent(io_event);
        }
        let mut overlapped = OVERLAPPED {
            hEvent: io_event,
            ..Default::default()
        };
        let mut written = 0u32;
        // SAFETY: `data` slice and `overlapped` remain valid until completion or cancellation.
        let res = unsafe { WriteFile(pipe, Some(data), Some(&mut written), Some(&mut overlapped)) };
        let n = match res {
            Ok(()) => written as usize,
            Err(err) if err.code() == ERROR_IO_PENDING.to_hresult() => {
                match wait_overlapped(pipe, io_event, stop_event, IO_TIMEOUT_MS) {
                    WaitOutcome::Completed => {
                        let mut transferred = 0u32;
                        // SAFETY: I/O signaled complete on `io_event`.
                        if unsafe {
                            GetOverlappedResult(pipe, &overlapped, &mut transferred, false).is_err()
                        } {
                            return;
                        }
                        transferred as usize
                    }
                    WaitOutcome::Stopped | WaitOutcome::TimedOutOrFailed => {
                        let mut transferred = 0u32;
                        // SAFETY: wait for cancelled write before dropping `overlapped`.
                        let _ = unsafe {
                            GetOverlappedResult(pipe, &overlapped, &mut transferred, true)
                        };
                        return;
                    }
                }
            }
            Err(err) if err.code() == ERROR_IO_INCOMPLETE.to_hresult() => return,
            Err(_) => return,
        };
        if n == 0 || n > data.len() {
            return;
        }
        data = &data[n..];
    }
    // Wait briefly for the client to finish reading and close its handle instead of blocking
    // indefinitely in `FlushFileBuffers` or discarding unread bytes via premature disconnect.
    let mut drain = [0u8; 1];
    // SAFETY: `io_event` is exclusively owned by this worker thread.
    unsafe {
        let _ = ResetEvent(io_event);
    }
    let mut overlapped = OVERLAPPED {
        hEvent: io_event,
        ..Default::default()
    };
    let mut read_now = 0u32;
    // SAFETY: `drain` and `overlapped` live until completion or cancellation below.
    let res = unsafe {
        ReadFile(
            pipe,
            Some(&mut drain),
            Some(&mut read_now),
            Some(&mut overlapped),
        )
    };
    if let Err(err) = res {
        if err.code() == ERROR_IO_PENDING.to_hresult() {
            let _ = wait_overlapped(pipe, io_event, stop_event, DRAIN_TIMEOUT_MS);
            let mut transferred = 0u32;
            // SAFETY: ensures cancelled I/O completes before stack `drain`/`overlapped` drop.
            let _ = unsafe { GetOverlappedResult(pipe, &overlapped, &mut transferred, true) };
        }
    }
}

pub struct MenuPipeServer {
    stop_event: HANDLE,
    thread: Option<JoinHandle<()>>,
}

impl MenuPipeServer {
    pub fn start(
        pipe_name: &str,
        handler: Arc<dyn Fn(IpcRequest) -> String + Send + Sync>,
    ) -> Result<Self> {
        let security = OwnerSecurityAttributes::current_user_ipc()?;
        let wide_name = wide_nul(pipe_name);
        // SAFETY: valid NUL-terminated pipe name and owner-restricted SECURITY_ATTRIBUTES.
        // `FILE_FLAG_FIRST_PIPE_INSTANCE` with max_instances=1 prevents local pipe squatting.
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide_name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BUFFER_BYTES,
                PIPE_BUFFER_BYTES,
                IO_TIMEOUT_MS,
                Some(security.as_ptr()),
            )
        };
        if pipe == INVALID_HANDLE_VALUE || pipe.is_invalid() {
            let err = unsafe { GetLastError() };
            return Err(if err.0 != 0 {
                Error::from(err.to_hresult())
            } else {
                Error::from(E_FAIL)
            });
        }
        let pipe_owned = OwnedHandle(pipe);
        // SAFETY: creates private unnamed manual-reset event for clean thread shutdown.
        let stop_event = unsafe { CreateEventW(None, true, false, None)? };
        // SAFETY: creates private unnamed manual-reset event for overlapped pipe operations.
        let io_event = match unsafe { CreateEventW(None, true, false, None) } {
            Ok(ev) => OwnedHandle(ev),
            Err(err) => {
                // SAFETY: clean up `stop_event` on startup failure.
                unsafe {
                    let _ = CloseHandle(stop_event);
                }
                return Err(err);
            }
        };

        let pipe_raw = SendHandle(pipe_owned.0);
        let io_raw = SendHandle(io_event.0);
        let stop_raw = SendHandle(stop_event);
        let io_handle_for_err = io_event.0;
        std::mem::forget(pipe_owned);
        std::mem::forget(io_event);

        let worker = thread::Builder::new()
            .name("tb-menu-ipc".into())
            .spawn(move || {
                let pipe = OwnedHandle(pipe_raw.get());
                let io = OwnedHandle(io_raw.get());
                let stop = stop_raw.get();
                while let Some(connected) = connect_client(pipe.0, io.0, stop) {
                    if connected {
                        if let Some(raw_req) = read_request_line(pipe.0, io.0, stop) {
                            let response = match parse_request(&raw_req) {
                                Some(req) => handler(req),
                                None => "err\tInvalid request\n".to_owned(),
                            };
                            write_all_overlapped(pipe.0, io.0, stop, response.as_bytes());
                        }
                        // SAFETY: disconnects current client so the single secured pipe instance
                        // can immediately accept the next caller.
                        unsafe {
                            let _ = DisconnectNamedPipe(pipe.0);
                        }
                    }
                }
            })
            .map_err(|_| {
                // SAFETY: thread spawn failed; reclaim handles forgotten above.
                unsafe {
                    let _ = CloseHandle(pipe);
                    let _ = CloseHandle(io_handle_for_err);
                    let _ = CloseHandle(stop_event);
                }
                Error::from(E_FAIL)
            })?;

        Ok(Self {
            stop_event,
            thread: Some(worker),
        })
    }
}

impl Drop for MenuPipeServer {
    fn drop(&mut self) {
        if !self.stop_event.is_invalid() {
            // SAFETY: signals the worker thread to exit `WaitForMultipleObjects` and cancel I/O.
            unsafe {
                let _ = SetEvent(self.stop_event);
            }
        }
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
        if !self.stop_event.is_invalid() {
            // SAFETY: worker thread has exited; safe to close `stop_event`.
            unsafe {
                let _ = CloseHandle(self.stop_event);
            }
            self.stop_event = HANDLE::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn mnemonic_stripping_and_wire_encoding_match_contract() {
        assert_eq!(
            strip_win32_mnemonic("Solid on &maximized window"),
            "Solid on maximized window"
        );
        assert_eq!(
            strip_win32_mnemonic("Paus&e transparency"),
            "Pause transparency"
        );
        assert_eq!(strip_win32_mnemonic("Save && &Exit"), "Save & Exit");
        let items = vec![
            MenuItemSpec {
                id: 12,
                label: "Paus&e transparency".into(),
                description: String::new(),
                checked: true,
                separator_before: false,
            },
            MenuItemSpec {
                id: 11,
                label: "Solid on &maximized window".into(),
                description: String::new(),
                checked: false,
                separator_before: true,
            },
            MenuItemSpec {
                id: 0,
                label: "Ignored zero".into(),
                description: String::new(),
                checked: false,
                separator_before: false,
            },
        ];
        assert_eq!(
            format_menu_response(&items),
            "v1\n12\t1\t0\tPause transparency\n11\t0\t1\tSolid on maximized window\nend\n"
        );
    }

    #[test]
    fn request_parser_accepts_only_bounded_list_and_exec() {
        assert_eq!(parse_request("LIST\n"), Some(IpcRequest::List));
        assert_eq!(parse_request("LIST\r\n"), Some(IpcRequest::List));
        assert_eq!(parse_request("EXEC\t11\n"), Some(IpcRequest::Exec(11)));
        for bad in [
            "",
            "EXEC\t0\n",
            "EXEC\t-1\n",
            "EXEC\tabc\n",
            "EXEC\t11\textra\n",
            "LIST\t1\n",
            "QUIT\n",
        ] {
            assert_eq!(parse_request(bad), None, "accepted {bad:?}");
        }
    }

    #[test]
    fn named_pipe_roundtrips_list_exec_and_shuts_down_cleanly() {
        let pipe_name = format!(
            r"\\.\pipe\Raflyf.TransparentBar.MenuTest.{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let server = MenuPipeServer::start(
            &pipe_name,
            Arc::new(|req| match req {
                IpcRequest::List => format_menu_response(&[MenuItemSpec {
                    id: 11,
                    label: "Solid on &maximized window".into(),
                    description: String::new(),
                    checked: true,
                    separator_before: false,
                }]),
                IpcRequest::Exec(11) => IpcExecResult::Ok.encode(),
                IpcRequest::Exec(_) => IpcExecResult::Err("Unknown command".into()).encode(),
            }),
        )
        .unwrap();

        let call = |payload: &str, multi_line: bool| -> String {
            let mut file = None;
            for _ in 0..40 {
                match std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&pipe_name)
                {
                    Ok(opened) => {
                        file = Some(opened);
                        break;
                    }
                    Err(err) if err.raw_os_error() == Some(231) => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(err) => panic!("pipe open failed: {err}"),
                }
            }
            let mut file = file.expect("pipe should become available");
            file.write_all(payload.as_bytes()).unwrap();
            file.flush().unwrap();
            let mut resp = Vec::new();
            let mut buf = [0u8; 512];
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        resp.extend_from_slice(&buf[..n]);
                        if multi_line {
                            if resp.ends_with(b"\nend\n") || resp == b"end\n" {
                                break;
                            }
                        } else if resp.contains(&b'\n') {
                            break;
                        }
                    }
                    Err(err) if matches!(err.raw_os_error(), Some(109 | 233)) => break,
                    Err(err) => panic!("pipe read failed: {err}"),
                }
            }
            String::from_utf8(resp).unwrap()
        };

        assert_eq!(
            call("LIST\n", true),
            "v1\n11\t1\t0\tSolid on maximized window\nend\n"
        );
        assert_eq!(call("EXEC\t11\n", false), "ok\n");
        assert_eq!(call("EXEC\t999\n", false), "err\tUnknown command\n");
        assert_eq!(call("BOGUS\n", false), "err\tInvalid request\n");

        // Second server instance on the same pipe name must fail (anti-squatting).
        assert!(MenuPipeServer::start(&pipe_name, Arc::new(|_| String::new())).is_err());

        drop(server);
    }
}
