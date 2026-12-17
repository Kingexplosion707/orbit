//! Screen mirroring: scrcpy for Android, RustPlay for iPhone. Both run only
//! while they are in use.
use crate::{
    config::{Paired, Settings},
    win,
};
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

const NO_WINDOW: u32 = 0x0800_0000;

/// The chosen scrcpy, one on PATH, or an unzipped copy in Downloads.
pub fn find(s: &Settings) -> Option<PathBuf> {
    if s.scrcpy.is_file() {
        return Some(s.scrcpy.clone());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    if let Some(p) = std::env::split_paths(&path).map(|d| d.join("scrcpy.exe")).find(|p| p.is_file()) {
        return Some(p);
    }
    let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
    let mut dirs: Vec<_> = std::fs::read_dir(home.join("Downloads"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("scrcpy")))
        .collect();
    dirs.sort();
    dirs.iter().rev().find_map(|d| {
        let inner = std::fs::read_dir(d).ok()?.flatten().map(|e| e.path()).find(|p| p.is_dir()).unwrap_or_default();
        [d.join("scrcpy.exe"), inner.join("scrcpy.exe")].into_iter().find(|p| p.is_file())
    })
}

fn adb(scrcpy: &Path, args: &[&str]) -> String {
    let exe = scrcpy.with_file_name("adb.exe");
    Command::new(if exe.is_file() { exe } else { "adb".into() })
        .args(args)
        .creation_flags(NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// adb serial for a phone model, USB before Wi-Fi.
fn serial(list: &str, model: &str) -> Result<String, String> {
    let want: String = model.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let mut found: Vec<(&str, &str)> = list
        .lines()
        .skip(1)
        .filter(|l| l.split_whitespace().any(|w| w == format!("model:{want}")))
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            Some((w.next()?, w.next()?))
        })
        .collect();
    found.sort_by_key(|(s, state)| (*state != "device", s.contains(':') || s.contains("._")));
    match found.first() {
        Some((s, "device")) => Ok(s.to_string()),
        Some(_) => Err("Unlock the phone and allow USB debugging, then try again".into()),
        None if list.contains("unauthorized") => Err("Unlock the phone and allow USB debugging, then try again".into()),
        None => Err("Plug this phone in by USB with USB debugging on. After that, Go wireless keeps it working without the cable.".into()),
    }
}

pub fn start(s: &Settings, d: &Paired, mode: &str) -> Result<String, String> {
    if d.kind == "iphone" {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default());
        let spots = [local.join(r"Programs\RustPlay\RustPlay.exe"), local.join(r"RustPlay\RustPlay.exe"), PathBuf::from(r"C:\Program Files\RustPlay\RustPlay.exe")];
        let Some(p) = spots.iter().find(|p| p.is_file()) else {
            return Err("iPhone mirroring needs RustPlay, a small free AirPlay receiver. Install it, then press this again.".into());
        };
        Command::new(p).spawn().map_err(|e| e.to_string())?;
        return Ok("On the iPhone, open Control Center, tap Screen Mirroring and pick this PC".into());
    }
    let exe = find(s).ok_or("Mirroring needs scrcpy. Pick scrcpy.exe in Settings.")?;
    let id = serial(&adb(&exe, &["devices", "-l"]), &d.model)?;
    let version = || adb(&exe, &["-s", &id, "shell", "getprop", "ro.build.version.sdk"]).trim().parse().unwrap_or(0);
    if mode == "wireless" {
        let route = adb(&exe, &["-s", &id, "shell", "ip", "-f", "inet", "addr", "show", "wlan0"]);
        let ip = route.split_whitespace().skip_while(|w| *w != "inet").nth(1).and_then(|a| a.split('/').next()).ok_or("The phone is not on Wi-Fi")?.to_string();
        adb(&exe, &["-s", &id, "tcpip", "5555"]);
        std::thread::sleep(std::time::Duration::from_secs(2));
        let said = adb(&exe, &["connect", &format!("{ip}:5555")]);
        return if said.contains("connected") { Ok("Wireless is on until the phone restarts. You can unplug it.".into()) } else { Err("The phone did not answer over Wi-Fi".into()) };
    }
    let title = format!("--window-title={}", d.name);
    let mut a: Vec<&str> = vec!["-s", &id, &title];
    match mode {
        "mirror" => a.extend(["--max-size=1600", "--video-bit-rate=8M"]),
        "dark" => a.extend(["--max-size=1600", "--video-bit-rate=8M", "--turn-screen-off", "--stay-awake"]),
        "desktop" if version() >= 29 => a.extend(["--new-display=1600x900/160", "--video-bit-rate=8M"]),
        "desktop" => return Err("A separate phone desktop needs Android 10 or newer".into()),
        "control" => a.extend(["--no-video", "--no-audio", "--keyboard=uhid", "--mouse=uhid"]),
        "camera" if version() >= 31 => a.extend(["--video-source=camera", "--camera-facing=front", "--camera-size=1920x1080", "--no-audio"]),
        "camera" => return Err("The camera view needs Android 12 or newer".into()),
        _ => return Err("Unknown mode".into()),
    }
    let mut child = Command::new(&exe).args(&a).creation_flags(NO_WINDOW).spawn().map_err(|e| e.to_string())?;
    std::thread::sleep(std::time::Duration::from_secs(4));
    match child.try_wait() {
        Ok(Some(c)) if !c.success() => Err("The phone refused to mirror. Check that it is unlocked.".into()),
        _ if mode == "control" => Ok("Click the small window to type and point on the phone. Alt gives your mouse back.".into()),
        _ => Ok(format!("Showing {}", d.name)),
    }
}

pub fn rustplay_page() {
    win::open("https://www.neowin.net/software/rustplay-free-airplay-screen-mirroring-like-airparrot/");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_right_phone() {
        let l = "List of devices attached\n10.0.0.9:5555 device product:a model:SM_N960W device:x\nabc device product:a model:SM_N960W device:x\nzz unauthorized usb:1\n";
        assert_eq!(serial(l, "SM-N960W").unwrap(), "abc");
        assert!(serial(l, "Pixel 10").is_err());
    }
}
