use serde::{Deserialize, Serialize};
use std::{io, path::PathBuf};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub cert: String,
    pub key: String,
    pub devices: Vec<Paired>,
    pub settings: Settings,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Paired {
    pub id: String,
    pub name: String,
    pub model: String,
    /// android, browser, iphone (over Bluetooth), ios (the app)
    pub kind: String,
    /// Only the hash is kept; the device holds the token.
    pub token_hash: String,
    /// May see this PC's screen and move its mouse.
    pub control: bool,
    /// On an iPhone paired over Bluetooth: the id of the Orbit app on it. The
    /// two are one phone to the user.
    pub app: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub clipboard: bool,
    pub toasts: bool,
    pub muted: Vec<String>,
    pub downloads: PathBuf,
    pub scrcpy: PathBuf,
}

impl Default for Settings {
    fn default() -> Self {
        let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default());
        Self { clipboard: true, toasts: true, muted: vec![], downloads: home.join("Downloads").join("Orbit"), scrcpy: PathBuf::new() }
    }
}

pub fn dir() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Orbit")
}

impl Config {
    pub fn load() -> io::Result<Self> {
        std::fs::create_dir_all(dir())?;
        let mut c = match std::fs::read(dir().join("config.json")) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| {
                // Keep a damaged file for rescue instead of overwriting it.
                let _ = std::fs::copy(dir().join("config.json"), dir().join("config.damaged.json"));
                Self::default()
            }),
            Err(_) => Self::default(),
        };
        if c.cert.is_empty() || c.key.is_empty() {
            let k = rcgen::generate_simple_self_signed(vec!["orbit".into()]).map_err(io::Error::other)?;
            c.cert = orbit_link::hex(k.cert.der());
            c.key = orbit_link::hex(&k.key_pair.serialize_der());
            c.save()?;
        }
        Ok(c)
    }

    pub fn save(&self) -> io::Result<()> {
        let (tmp, path) = (dir().join("config.tmp"), dir().join("config.json"));
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }

    pub fn fingerprint(&self) -> String {
        orbit_link::tls::fingerprint(&orbit_link::unhex(&self.cert).unwrap_or_default())
    }
}
