//! Lets a trusted phone look through this PC's folders.
use orbit_link::Item;
use std::{os::windows::fs::MetadataExt, path::{Path, PathBuf}};

const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
const MOST: usize = 2000;

/// The places to start from.
fn places() -> Vec<Item> {
    let dir = |name: String, path: PathBuf| Item { name, path: path.to_string_lossy().into_owned(), dir: true, size: 0 };
    let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default());
    let mut v: Vec<_> = ["Desktop", "Documents", "Downloads", "Pictures", "Videos", "Music"]
        .into_iter()
        .map(|n| {
            // OneDrive may have moved these.
            let cloud = home.join("OneDrive").join(n);
            dir(n.into(), if cloud.is_dir() { cloud } else { home.join(n) })
        })
        .filter(|i| Path::new(&i.path).is_dir())
        .collect();
    v.extend((b'A'..=b'Z').map(|l| format!("{}:\\", l as char)).filter(|d| Path::new(d).is_dir()).map(|d| dir(format!("Drive {}", &d[..2]), d.into())));
    v
}

pub fn list(path: &str) -> std::io::Result<Vec<Item>> {
    if path.is_empty() {
        return Ok(places());
    }
    let path = Path::new(path);
    // No network shares: opening one would hand this PC's login to its server.
    if !local(path) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let mut v: Vec<Item> = std::fs::read_dir(path)?
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            (m.file_attributes() & HIDDEN_OR_SYSTEM == 0).then(|| Item {
                name: e.file_name().to_string_lossy().into_owned(),
                path: e.path().to_string_lossy().into_owned(),
                dir: m.is_dir(),
                size: if m.is_dir() { 0 } else { m.len() },
            })
        })
        .take(MOST)
        .collect();
    v.sort_by_key(|i| (!i.dir, i.name.to_lowercase()));
    Ok(v)
}

/// A full path on one of this PC's own drives.
pub fn local(p: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut c = p.components();
    matches!(c.next(), Some(Component::Prefix(x)) if matches!(x.kind(), Prefix::Disk(_))) && matches!(c.next(), Some(Component::RootDir))
}
