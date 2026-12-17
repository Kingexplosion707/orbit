//! One live connection: JSON messages plus file streams over a single socket.
//!
//! Frame: u32 length (big endian), u8 kind, payload. Messages jump ahead of
//! file data, so a big transfer never delays a notification.
use crate::Msg;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc,
    time::{interval, timeout},
};

const MSG: u8 = 0;
const FILE_START: u8 = 1;
const FILE_DATA: u8 = 2;
const FILE_END: u8 = 3;
const PING: u8 = 4;
const FILE_FAIL: u8 = 5;
const VIDEO: u8 = 6;

pub const CAMERA: u8 = 0;
pub const SCREEN: u8 = 1;

const MAX_FRAME: usize = 8 << 20;
const CHUNK: usize = 128 << 10;
const MAX_OPEN_FILES: usize = 32;

#[derive(Serialize, Deserialize)]
struct FileHead {
    id: u32,
    name: String,
    size: u64,
}

#[derive(Debug)]
pub enum Event {
    Msg(Msg),
    /// One JPEG, and the quarter turns it needs to stand upright.
    Frame { stream: u8, turn: u8, jpg: Vec<u8> },
    /// `incoming` false means we are the sender.
    Progress { id: u32, incoming: bool, name: String, done: u64, size: u64 },
    Received { id: u32, name: String, path: PathBuf },
    Sent { id: u32, name: String },
    Failed { id: u32, incoming: bool, name: String },
}

/// Cheap handle for sending on a connection.
#[derive(Clone)]
pub struct Link {
    control: mpsc::UnboundedSender<Vec<u8>>,
    bulk: mpsc::Sender<Vec<u8>>,
    events: mpsc::UnboundedSender<Event>,
    next: Arc<AtomicU32>,
}

pub struct Running {
    control: mpsc::UnboundedReceiver<Vec<u8>>,
    bulk: mpsc::Receiver<Vec<u8>>,
    events: mpsc::UnboundedSender<Event>,
}

fn frame(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let len: usize = 1 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut v = Vec::with_capacity(4 + len);
    v.extend((len as u32).to_be_bytes());
    v.push(kind);
    parts.iter().for_each(|p| v.extend(*p));
    v
}

async fn read_frame<R: AsyncRead + Unpin>(r: &mut R, max: usize) -> io::Result<(u8, Vec<u8>)> {
    let len = r.read_u32().await? as usize;
    if len == 0 || len > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad frame length"));
    }
    let kind = r.read_u8().await?;
    let mut body = vec![0; len - 1];
    r.read_exact(&mut body).await?;
    Ok((kind, body))
}

/// Handshake helpers: one message each way before the link starts. The small
/// limit keeps strangers from making us allocate.
pub async fn send_one<W: AsyncWrite + Unpin>(w: &mut W, m: &Msg) -> io::Result<()> {
    w.write_all(&frame(MSG, &[&serde_json::to_vec(m)?])).await?;
    w.flush().await
}

pub async fn recv_one<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Msg> {
    let (kind, body) = timeout(Duration::from_secs(10), read_frame(r, 16 << 10)).await??;
    if kind != MSG {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected a message"));
    }
    Ok(serde_json::from_slice(&body)?)
}

pub fn new(events: mpsc::UnboundedSender<Event>) -> (Link, Running) {
    let (control, control_rx) = mpsc::unbounded_channel();
    let (bulk, bulk_rx) = mpsc::channel(4);
    (
        Link { control, bulk, events: events.clone(), next: Arc::new(AtomicU32::new(1)) },
        Running { control: control_rx, bulk: bulk_rx, events },
    )
}

impl Link {
    pub fn send(&self, m: &Msg) {
        if let Ok(b) = serde_json::to_vec(m) {
            let _ = self.control.send(frame(MSG, &[&b]));
        }
    }

    /// Sends one picture, or drops it when the network is behind: late video
    /// is worse than missing video.
    pub fn send_frame(&self, stream: u8, turn: u8, jpg: &[u8]) -> bool {
        self.bulk.capacity() > 2 && self.bulk.try_send(frame(VIDEO, &[&[stream, turn], jpg])).is_ok()
    }

    /// Streams a file; progress and the result arrive as events.
    pub async fn send_file(&self, name: String, size: u64, mut file: File) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let ok = self.stream(id, &name, size, &mut file).await;
        let _ = self.events.send(match ok {
            Ok(()) => Event::Sent { id, name },
            Err(_) => {
                let _ = self.bulk.send(frame(FILE_FAIL, &[&id.to_be_bytes()])).await;
                Event::Failed { id, incoming: false, name }
            }
        });
    }

    async fn stream(&self, id: u32, name: &str, size: u64, file: &mut File) -> io::Result<()> {
        let gone = |_| io::Error::from(io::ErrorKind::BrokenPipe);
        let head = serde_json::to_vec(&FileHead { id, name: name.into(), size })?;
        self.bulk.send(frame(FILE_START, &[&head])).await.map_err(gone)?;
        let mut buf = vec![0; CHUNK];
        let (mut done, mut shown) = (0u64, u64::MAX);
        loop {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            done += n as u64;
            self.bulk.send(frame(FILE_DATA, &[&id.to_be_bytes(), &buf[..n]])).await.map_err(gone)?;
            let pct = done * 50 / size.max(1);
            if pct != shown {
                shown = pct;
                let _ = self.events.send(Event::Progress { id, incoming: false, name: name.into(), done, size });
            }
        }
        if done != size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "file changed while sending"));
        }
        self.bulk.send(frame(FILE_END, &[&id.to_be_bytes()])).await.map_err(gone)
    }
}

struct Incoming {
    file: File,
    part: PathBuf,
    name: String,
    done: u64,
    size: u64,
    shown: u64,
}

/// Runs until the socket closes. Incoming files land in `dir`.
pub async fn run<S: AsyncRead + AsyncWrite>(stream: S, mut rx: Running, dir: PathBuf) -> io::Result<()> {
    let (mut r, mut w) = tokio::io::split(stream);
    let write = async {
        let mut ping = interval(Duration::from_secs(15));
        loop {
            let b = tokio::select! {
                biased;
                b = rx.control.recv() => b,
                _ = ping.tick() => Some(frame(PING, &[])),
                b = rx.bulk.recv() => b,
            };
            let Some(b) = b else { return Ok(()) };
            // A dead peer must not hold the link open through a full buffer.
            timeout(Duration::from_secs(45), async {
                w.write_all(&b).await?;
                w.flush().await
            })
            .await??;
        }
    };
    let events = rx.events.clone();
    let mut files: HashMap<u32, Incoming> = HashMap::new();
    let read = async {
        loop {
            let (kind, body) = timeout(Duration::from_secs(50), read_frame(&mut r, MAX_FRAME)).await??;
            match kind {
                // Unknown messages are skipped so versions can differ.
                MSG => {
                    if let Ok(m) = serde_json::from_slice(&body) {
                        let _ = events.send(Event::Msg(m));
                    }
                }
                PING => {}
                VIDEO if body.len() > 2 => {
                    let _ = events.send(Event::Frame { stream: body[0], turn: body[1] & 3, jpg: body[2..].to_vec() });
                }
                FILE_START if files.len() < MAX_OPEN_FILES => {
                    let h: FileHead = serde_json::from_slice(&body)?;
                    let name = safe_name(&h.name);
                    tokio::fs::create_dir_all(&dir).await?;
                    let part = dir.join(format!(".orbit-{}.part", crate::random_hex(8)));
                    let file = File::create(&part).await?;
                    files.insert(h.id, Incoming { file, part, name, done: 0, size: h.size, shown: 0 });
                }
                FILE_DATA if body.len() >= 4 => {
                    let id = u32::from_be_bytes(body[..4].try_into().unwrap());
                    let Some(f) = files.get_mut(&id) else { continue };
                    f.done += body.len() as u64 - 4;
                    if f.done > f.size || f.file.write_all(&body[4..]).await.is_err() {
                        let f = files.remove(&id).unwrap();
                        fail(&events, id, f).await;
                        continue;
                    }
                    let pct = f.done * 50 / f.size.max(1);
                    if pct != f.shown {
                        f.shown = pct;
                        let _ = events.send(Event::Progress { id, incoming: true, name: f.name.clone(), done: f.done, size: f.size });
                    }
                }
                FILE_END | FILE_FAIL if body.len() == 4 => {
                    let id = u32::from_be_bytes(body[..4].try_into().unwrap());
                    let Some(mut f) = files.remove(&id) else { continue };
                    let whole = kind == FILE_END && f.done == f.size && f.file.flush().await.is_ok();
                    if !whole {
                        fail(&events, id, f).await;
                        continue;
                    }
                    let Incoming { file, part, name, .. } = f;
                    drop(file.into_std().await); // Windows will not rename an open file.
                    let path = unique_path(&dir, &name);
                    let _ = match tokio::fs::rename(&part, &path).await {
                        Ok(()) => events.send(Event::Received { id, name, path }),
                        Err(_) => events.send(Event::Failed { id, incoming: true, name }),
                    };
                }
                _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected frame")),
            }
        }
    };
    let out: io::Result<()> = tokio::select! { x = write => x, x = read => x };
    for (id, f) in files {
        fail(&rx.events, id, f).await;
    }
    out
}

async fn fail(events: &mpsc::UnboundedSender<Event>, id: u32, f: Incoming) {
    drop(f.file.into_std().await);
    let _ = tokio::fs::remove_file(&f.part).await;
    let _ = events.send(Event::Failed { id, incoming: true, name: f.name });
}

/// Reduces a name from the other side to a plain file name Windows accepts.
pub fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut s: String = base
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*\u{202e}\u{202d}".contains(c) { '_' } else { c })
        .take(150)
        .collect();
    s = s.trim().trim_matches('.').trim().to_string();
    let stem = s.split('.').next().unwrap_or_default().trim().to_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")));
    if device {
        s.insert(0, '_');
    }
    if s.is_empty() { "file".into() } else { s }
}

pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (2..).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| !p.exists()).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_escape_the_folder() {
        assert_eq!(safe_name("../../Windows/evil.exe"), "evil.exe");
        assert_eq!(safe_name("..\\..\\a.txt"), "a.txt");
        assert_eq!(safe_name("C:evil"), "C_evil");
        assert_eq!(safe_name(".."), "file");
        assert_eq!(safe_name("con.txt"), "_con.txt");
        assert_eq!(safe_name("photo 1.jpg"), "photo 1.jpg");
    }

    #[tokio::test]
    async fn messages_and_files_cross() {
        let dir = std::env::temp_dir().join(crate::random_hex(6));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.bin");
        let data: Vec<u8> = (0..1_000_000u32).map(|i| (i * 7) as u8).collect();
        std::fs::write(&src, &data).unwrap();
        let (a, b) = tokio::io::duplex(4096);
        let (ea, mut _ra) = mpsc::unbounded_channel();
        let (eb, mut rb) = mpsc::unbounded_channel();
        let (la, xa) = new(ea);
        let (_lb, xb) = new(eb);
        tokio::spawn(run(a, xa, dir.join("a")));
        tokio::spawn(run(b, xb, dir.join("b")));
        let f = File::open(&src).await.unwrap();
        let l2 = la.clone();
        tokio::spawn(async move { l2.send_file("../x.bin".into(), 1_000_000, f).await });
        la.send(&Msg::Clip { text: "hi".into() });
        let (mut clip, mut got, mut seen) = (false, None, false);
        while got.is_none() || !clip || !seen {
            la.send_frame(SCREEN, 1, b"jpeg");
            match rb.recv().await.unwrap() {
                Event::Msg(Msg::Clip { text }) => clip = text == "hi",
                Event::Received { path, .. } => got = Some(path),
                Event::Frame { stream, turn, jpg } => seen = (stream, turn, jpg.as_slice()) == (SCREEN, 1, b"jpeg"),
                _ => {}
            }
        }
        assert_eq!(got.as_deref(), Some(dir.join("b").join("x.bin").as_path()));
        assert_eq!(std::fs::read(got.unwrap()).unwrap(), data);
    }
}
