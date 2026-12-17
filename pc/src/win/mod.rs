//! Windows glue: tray icon, clipboard watch, startup entry.
pub mod clipboard;
pub mod input;
pub mod screen;
pub mod toast;

use crate::hub::Hub;
use std::{
    net::{IpAddr, ToSocketAddrs, UdpSocket},
    os::windows::process::CommandExt,
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicIsize, Ordering},
        Arc, OnceLock,
    },
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::{
            DataExchange::AddClipboardFormatListener,
            LibraryLoader::GetModuleHandleW,
            Registry::*,
            Threading::{CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize},
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const TRAY: u32 = WM_APP + 1;
static HUB: OnceLock<Arc<Hub>> = OnceLock::new();
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

/// True if this is the only background process.
pub fn claim() -> bool {
    unsafe { CreateMutexW(None, false, w!(r"Local\OrbitPhoneLink")).is_ok() && GetLastError() != ERROR_ALREADY_EXISTS }
}

pub fn exe() -> std::path::PathBuf {
    std::env::current_exe().unwrap_or_default()
}

pub fn open_window() {
    let _ = Command::new(exe()).spawn();
}

pub fn reveal(path: &Path) {
    // Explorer wants its own quoting. File names cannot contain a quote.
    let _ = Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

pub fn open(target: &str) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL) };
}

pub fn quit() {
    let h = HWND(WINDOW.load(Ordering::Relaxed) as _);
    unsafe {
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// Hands idle pages back to Windows after a burst of work.
pub fn trim() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// This PC's LAN addresses, the one with internet access first.
pub fn addresses() -> Vec<String> {
    let mut v = vec![];
    if let Ok(s) = UdpSocket::bind("0.0.0.0:0") {
        if s.connect("1.1.1.1:53").is_ok() {
            v.extend(s.local_addr().map(|a| a.ip().to_string()));
        }
    }
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    for a in (name.as_str(), 0).to_socket_addrs().into_iter().flatten() {
        if let IpAddr::V4(ip) = a.ip() {
            if !ip.is_loopback() && !ip.is_link_local() && !v.contains(&ip.to_string()) {
                v.push(ip.to_string());
            }
        }
    }
    v.truncate(4);
    v
}

pub fn reg_set(key: PCWSTR, name: PCWSTR, value: &str) {
    let v: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_SZ.0, Some(v.as_ptr() as _), (v.len() * 2) as u32);
    }
}

pub fn autostart() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, w!("Orbit"), RRF_RT_REG_SZ, None, None, None).is_ok() }
}

pub fn set_autostart(on: bool) {
    if on {
        reg_set(RUN, w!("Orbit"), &format!("\"{}\" --background", exe().display()));
    } else {
        unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("Orbit"));
        }
    }
}

fn tray(h: HWND, op: NOTIFY_ICON_MESSAGE) {
    unsafe {
        let icon = GetModuleHandleW(None).ok().and_then(|m| {
            LoadImageW(Some(m.into()), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_SHARED).ok()
        });
        let mut d = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: h,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: icon.map(|i| HICON(i.0)).unwrap_or_default(),
            ..Default::default()
        };
        for (a, b) in d.szTip.iter_mut().zip("Orbit".encode_utf16()) {
            *a = b;
        }
        let _ = Shell_NotifyIconW(op, &d);
    }
}

extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            TRAY => match l.0 as u32 {
                WM_LBUTTONUP => open_window(),
                WM_RBUTTONUP => {
                    let Ok(menu) = CreatePopupMenu() else { return LRESULT(0) };
                    let _ = AppendMenuW(menu, MF_STRING, 1, w!("Open Orbit"));
                    let _ = AppendMenuW(menu, MF_STRING, 2, w!("Open received files"));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                    let _ = AppendMenuW(menu, MF_STRING, 3, w!("Quit"));
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let _ = SetForegroundWindow(h);
                    let pick = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, h, None);
                    let _ = DestroyMenu(menu);
                    match pick.0 {
                        1 => open_window(),
                        2 => {
                            if let Some(hub) = HUB.get() {
                                let d = hub.cfg.lock().unwrap().settings.downloads.clone();
                                let _ = std::fs::create_dir_all(&d);
                                open(&d.to_string_lossy());
                            }
                        }
                        3 => {
                            let _ = DestroyWindow(h);
                        }
                        _ => {}
                    }
                }
                _ => {}
            },
            WM_CLIPBOARDUPDATE => {
                if let (Some(hub), Some(t)) = (HUB.get(), clipboard::changed(h)) {
                    hub.copied(t);
                }
            }
            WM_DESTROY => {
                tray(h, NIM_DELETE);
                PostQuitMessage(0);
            }
            m if Some(&m) == TASKBAR_CREATED.get() => tray(h, NIM_ADD),
            _ => return DefWindowProcW(h, m, w, l),
        }
        LRESULT(0)
    }
}

/// Tray icon and clipboard watch. Returns when the user quits.
pub fn run(hub: Arc<Hub>) -> windows::core::Result<()> {
    let _ = HUB.set(hub);
    unsafe {
        let inst = GetModuleHandleW(None)?;
        let class = w!("OrbitTray");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: class, ..Default::default() });
        // A normal hidden window, since message-only ones miss TaskbarCreated.
        let h = CreateWindowExW(WS_EX_TOOLWINDOW, class, w!("Orbit"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst.into()), None)?;
        WINDOW.store(h.0 as isize, Ordering::Relaxed);
        let _ = TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        tray(h, NIM_ADD);
        let _ = AddClipboardFormatListener(h);
        trim();
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            DispatchMessageW(&m);
        }
    }
    Ok(())
}
