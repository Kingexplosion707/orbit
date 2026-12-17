//! Swift's door to the phone core. Every string is UTF-8 and ends in a zero.
use std::{
    ffi::{c_char, CStr, CString},
    sync::Arc,
};

type Sink = extern "C" fn(*const c_char);

/// # Safety
/// `p` is null or a zero-terminated string that lives through the call.
unsafe fn text(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    CStr::from_ptr(p).to_string_lossy().into_owned()
}

/// # Safety
/// `config` as for `text`. `sink` may be called from any thread.
#[no_mangle]
pub unsafe extern "C" fn orbit_start(config: *const c_char, sink: Sink) -> bool {
    let Ok(c) = serde_json::from_str(&text(config)) else { return false };
    orbit_phone::start(
        c,
        Arc::new(move |v| {
            if let Ok(s) = CString::new(v.to_string()) {
                sink(s.as_ptr());
            }
        }),
    );
    true
}

#[no_mangle]
pub extern "C" fn orbit_stop() {
    orbit_phone::stop();
}

#[no_mangle]
pub extern "C" fn orbit_wake() {
    orbit_phone::wake();
}

/// # Safety
/// `msg` as for `text`.
#[no_mangle]
pub unsafe extern "C" fn orbit_send(msg: *const c_char) -> bool {
    orbit_phone::send(&text(msg))
}

/// # Safety
/// Both as for `text`. The file is opened here, so it may be deleted after.
#[no_mangle]
pub unsafe extern "C" fn orbit_send_file(path: *const c_char, name: *const c_char) -> bool {
    let Ok(f) = std::fs::File::open(text(path)) else { return false };
    let Ok(m) = f.metadata() else { return false };
    orbit_phone::send_file(f, text(name), m.len())
}

/// # Safety
/// `jpg` points to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn orbit_send_frame(stream: u8, turn: u8, jpg: *const u8, len: usize) -> bool {
    !jpg.is_null() && orbit_phone::send_frame(stream, turn, std::slice::from_raw_parts(jpg, len))
}
