use std::sync::Mutex;
use windows::{
    core::w,
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{DataExchange::*, Memory::*},
    },
};

const TEXT: u32 = 13; // CF_UNICODETEXT
const LIMIT: usize = 200_000;
/// Text that came from a phone, so it is not sent straight back.
static LAST: Mutex<String> = Mutex::new(String::new());

struct Open;
impl Open {
    fn new(h: Option<HWND>) -> Option<Self> {
        for _ in 0..10 {
            if unsafe { OpenClipboard(h) }.is_ok() {
                return Some(Self);
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        None
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

/// New text on the clipboard, unless it is ours or marked private. Password
/// managers set these formats to keep clipboard tools away.
pub fn changed(h: HWND) -> Option<String> {
    let _open = Open::new(Some(h))?;
    unsafe {
        for f in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore")] {
            if IsClipboardFormatAvailable(RegisterClipboardFormatW(f)).is_ok() {
                return None;
            }
        }
        // Present with the value 0 means "do not sync".
        if let Ok(d) = GetClipboardData(RegisterClipboardFormatW(w!("CanUploadToCloudClipboard"))) {
            let p = GlobalLock(HGLOBAL(d.0)) as *const u32;
            let private = !p.is_null() && *p == 0;
            let _ = GlobalUnlock(HGLOBAL(d.0));
            if private {
                return None;
            }
        }
        let g = HGLOBAL(GetClipboardData(TEXT).ok()?.0);
        let p = GlobalLock(g) as *const u16;
        if p.is_null() {
            return None;
        }
        let units = std::slice::from_raw_parts(p, (GlobalSize(g) / 2).min(LIMIT + 1));
        let len = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        let s = String::from_utf16_lossy(&units[..len]);
        let _ = GlobalUnlock(g);
        let mut last = LAST.lock().unwrap();
        if s.is_empty() || len > LIMIT || *last == s {
            return None;
        }
        last.clone_from(&s);
        Some(s)
    }
}

pub fn set(text: &str) {
    *LAST.lock().unwrap() = text.into();
    let Some(_open) = Open::new(None) else { return };
    let v: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let _ = EmptyClipboard();
        let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, v.len() * 2) else { return };
        let p = GlobalLock(g) as *mut u16;
        if p.is_null() {
            return;
        }
        p.copy_from_nonoverlapping(v.as_ptr(), v.len());
        let _ = GlobalUnlock(g);
        // The clipboard owns the memory only if this succeeds.
        if SetClipboardData(TEXT, Some(HANDLE(g.0))).is_err() {
            let _ = GlobalFree(Some(g));
        }
    }
}
