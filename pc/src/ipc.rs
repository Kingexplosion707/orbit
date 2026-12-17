//! What the window and the background process say to each other. The window is
//! its own process, so closing it gives all of its memory back.
use crate::config::{dir, Settings};
use orbit_link::{Media, Msg, Notif};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{io, path::PathBuf};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub model: String,
    pub kind: String,
    pub online: bool,
    /// The Orbit app on it is connected, not only Bluetooth.
    pub app: bool,
    /// Its camera or screen is being sent here.
    pub video: [bool; 2],
    pub control: bool,
    pub battery: Option<i32>,
    pub charging: bool,
    pub media: Option<Media>,
    /// (state, who)
    pub call: Option<(String, String)>,
    pub problem: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Transfer {
    pub dev: String,
    pub id: u32,
    pub incoming: bool,
    pub name: String,
    pub done: u64,
    pub size: u64,
    /// running, done, failed
    pub state: String,
    pub path: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub pc: String,
    pub devices: Vec<Device>,
    pub notifs: Vec<(String, Notif)>,
    pub transfers: Vec<Transfer>,
    pub settings: Settings,
    pub autostart: bool,
    pub scrcpy: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum UiEvent {
    State(Box<Snapshot>),
    From { dev: String, msg: Msg },
    Pair { android: String, browser: String },
    /// One picture, as base64 JPEG. Answer with `UiCmd::Seen`.
    Frame { dev: String, stream: u8, turn: u8, jpg: String },
    Iphones(Vec<(String, String)>),
    Note { text: String, bad: bool },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum UiCmd {
    To { dev: String, msg: Msg },
    Files { dev: String, paths: Vec<PathBuf> },
    Pair,
    FindIphones,
    AddIphone { id: String, name: String },
    Unpair { dev: String },
    Control { dev: String, on: bool },
    Dismiss { dev: String, key: String },
    ClearNotifs,
    Settings(Settings),
    Autostart(bool),
    Mirror { dev: String, mode: String },
    Seen,
    Quit,
}

pub fn file() -> PathBuf {
    dir().join("ipc")
}

/// Port and secret of the running background process. The file sits in the
/// user's own profile folder, so other accounts cannot read it.
pub fn address() -> Option<(u16, String)> {
    let s = std::fs::read_to_string(file()).ok()?;
    let (p, t) = s.trim().split_once(' ')?;
    Some((p.parse().ok()?, t.into()))
}

pub fn pack<T: Serialize>(v: &T) -> Vec<u8> {
    let b = serde_json::to_vec(v).unwrap_or_default();
    let mut out = (b.len() as u32).to_be_bytes().to_vec();
    out.extend(b);
    out
}

pub fn read<T: DeserializeOwned>(r: &mut impl io::Read) -> io::Result<T> {
    let mut n = [0; 4];
    r.read_exact(&mut n)?;
    let mut b = vec![0; (u32::from_be_bytes(n) as usize).min(32 << 20)];
    r.read_exact(&mut b)?;
    Ok(serde_json::from_slice(&b)?)
}
