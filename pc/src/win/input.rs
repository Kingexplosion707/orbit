use windows::Win32::{
    System::Shutdown::LockWorkStation,
    UI::{
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::{GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN},
    },
};

fn send(v: &[INPUT]) {
    unsafe { SendInput(v, size_of::<INPUT>() as i32) };
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) {
    send(&[INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, ..Default::default() } } }]);
}

fn key(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, ..Default::default() } } }
}

pub fn move_by(dx: i32, dy: i32) {
    mouse(dx.clamp(-4000, 4000), dy.clamp(-4000, 4000), 0, MOUSEEVENTF_MOVE);
}

/// Screen pixels on the whole desktop.
pub fn move_to(x: i32, y: i32) {
    unsafe {
        let (l, t) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (w, h) = (GetSystemMetrics(SM_CXVIRTUALSCREEN).max(2), GetSystemMetrics(SM_CYVIRTUALSCREEN).max(2));
        let n = |v: i32, o: i32, s: i32| (((v - o) as i64 * 65536 + 32768) / s as i64).clamp(0, 65535) as i32;
        mouse(n(x, l, w), n(y, t, h), 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK);
    }
}

pub fn button(right: bool, down: bool) {
    mouse(0, 0, 0, match (right, down) {
        (false, true) => MOUSEEVENTF_LEFTDOWN,
        (false, false) => MOUSEEVENTF_LEFTUP,
        (true, true) => MOUSEEVENTF_RIGHTDOWN,
        (true, false) => MOUSEEVENTF_RIGHTUP,
    });
}

pub fn wheel(dy: i32) {
    mouse(0, 0, dy.clamp(-2400, 2400), MOUSEEVENTF_WHEEL);
}

pub fn text(s: &str) {
    for u in s.encode_utf16().take(2000) {
        send(&[key(0, u, KEYEVENTF_UNICODE), key(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]);
    }
}

pub fn named(name: &str) {
    let vk = match name {
        "enter" => VK_RETURN,
        "back" => VK_BACK,
        "tab" => VK_TAB,
        "esc" => VK_ESCAPE,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "win" => VK_LWIN,
        "play" => VK_MEDIA_PLAY_PAUSE,
        "next" => VK_MEDIA_NEXT_TRACK,
        "prev" => VK_MEDIA_PREV_TRACK,
        "mute" => VK_VOLUME_MUTE,
        "volup" => VK_VOLUME_UP,
        "voldown" => VK_VOLUME_DOWN,
        "lock" => {
            let _ = unsafe { LockWorkStation() };
            return;
        }
        _ => return,
    };
    // Without this flag the arrow keys act as the number pad.
    let ext = if matches!(name, "left" | "right" | "up" | "down" | "win") || vk.0 >= VK_VOLUME_MUTE.0 { KEYEVENTF_EXTENDEDKEY } else { Default::default() };
    send(&[key(vk.0, 0, ext), key(vk.0, 0, ext | KEYEVENTF_KEYUP)]);
}
