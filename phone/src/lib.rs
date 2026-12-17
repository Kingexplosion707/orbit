//! The phone's side of the link: find the PC, prove who we are, stay
//! connected, move files. Android and iOS both wrap this.
use orbit_link::{link, tls, Event, Link, Msg};
use serde::Deserialize;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::{TcpStream, UdpSocket},
    sync::{mpsc, Notify},
    time::timeout,
};
use tokio_rustls::{rustls::pki_types::ServerName, TlsConnector};

#[derive(Clone, Deserialize)]
pub struct Config {
    hosts: Vec<String>,
    port: u16,
    fingerprint: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    pair: String,
    id: String,
    name: String,
    model: String,
    #[serde(default)]
    role: String,
    dir: PathBuf,
}

struct Session {
    stop: Arc<Notify>,
    link: Arc<Mutex<Option<Link>>>,
    files: mpsc::UnboundedSender<(std::fs::File, String, u64)>,
    wake: Arc<Notify>,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

pub type Emit = Arc<dyn Fn(serde_json::Value) + Send + Sync>;

/// Connects to the first address that answers with the pinned certificate.
async fn dial(c: &Config, host: &str) -> Result<(tokio_rustls::client::TlsStream<TcpStream>, String, String), String> {
    let err = |e: std::io::Error| e.to_string();
    let tcp = timeout(Duration::from_secs(5), TcpStream::connect((host, c.port)))
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(err)?;
    let _ = tcp.set_nodelay(true);
    let cfg = tls::client(&c.fingerprint).map_err(|e| e.to_string())?;
    let mut s = timeout(Duration::from_secs(8), TlsConnector::from(cfg).connect(ServerName::try_from("orbit").unwrap(), tcp))
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(err)?;
    let hello = Msg::Hello { id: c.id.clone(), name: c.name.clone(), model: c.model.clone(), token: c.token.clone(), pair: c.pair.clone(), role: c.role.clone() };
    link::send_one(&mut s, &hello).await.map_err(err)?;
    match link::recv_one(&mut s).await.map_err(err)? {
        Msg::Welcome { pc, token } => Ok((s, pc, token)),
        Msg::Denied { reason } => Err(format!("denied:{reason}")),
        _ => Err("unexpected reply".into()),
    }
}

/// Asks the local network where the paired PC is now, for when its address
/// changed. A wrong answer is harmless: the certificate is still checked.
async fn find(c: &Config) -> Option<String> {
    let s = UdpSocket::bind("0.0.0.0:0").await.ok()?;
    s.set_broadcast(true).ok()?;
    let ask = format!("orbit?{}", &c.fingerprint[..16]);
    let _ = s.send_to(ask.as_bytes(), ("255.255.255.255", c.port)).await;
    // iOS only lets special apps broadcast, so ask each neighbour as well.
    if let Some([a, b, d, me]) = own_ip().await {
        for n in (1..255).filter(|n| *n != me) {
            let _ = s.send_to(ask.as_bytes(), (std::net::Ipv4Addr::new(a, b, d, n), c.port)).await;
        }
    }
    let mut buf = [0; 64];
    let (n, from) = timeout(Duration::from_secs(2), s.recv_from(&mut buf)).await.ok()?.ok()?;
    (&buf[..n] == b"orbit!").then(|| from.ip().to_string())
}

/// Our address on the local network. Nothing is sent to find it.
async fn own_ip() -> Option<[u8; 4]> {
    let s = UdpSocket::bind("0.0.0.0:0").await.ok()?;
    s.connect("192.0.2.1:9").await.ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if ip.is_private() => Some(ip.octets()),
        _ => None,
    }
}

async fn session(mut c: Config, emit: Emit, current: Arc<Mutex<Option<Link>>>, mut files: mpsc::UnboundedReceiver<(std::fs::File, String, u64)>, wake: Arc<Notify>) {
    let mut wait = 2;
    loop {
        let mut hosts = c.hosts.clone();
        let mut up = None;
        let mut last = String::new();
        let mut searched = false;
        while !hosts.is_empty() || !searched {
            if hosts.is_empty() {
                searched = true;
                hosts.extend(find(&c).await);
                continue;
            }
            let h = hosts.remove(0);
            match dial(&c, &h).await {
                Ok(x) => {
                    up = Some((x, h));
                    break;
                }
                Err(e) => {
                    let denied = e.starts_with("denied:");
                    last = e;
                    if denied {
                        emit(serde_json::json!({"ev":"denied","reason":&last[7..]}));
                        return;
                    }
                }
            }
        }
        if let Some(((stream, pc, token), host)) = up {
            wait = 2;
            c.hosts.retain(|h| *h != host);
            c.hosts.insert(0, host.clone());
            c.hosts.truncate(6);
            c.token = token.clone();
            c.pair.clear();
            let (tx, mut events) = mpsc::unbounded_channel();
            let (l, running) = link::new(tx);
            *current.lock().unwrap() = Some(l.clone());
            emit(serde_json::json!({"ev":"up","pc":pc,"token":token,"host":host,"hosts":c.hosts}));
            let mut conn = tokio::spawn(link::run(stream, running, c.dir.clone()));
            loop {
                tokio::select! {
                    _ = &mut conn => break,
                    Some((f, name, size)) = files.recv() => {
                        let l = l.clone();
                        tokio::spawn(async move { l.send_file(name, size, tokio::fs::File::from_std(f)).await });
                    }
                    Some(e) = events.recv() => emit(event_json(e)),
                }
            }
            while let Ok(e) = events.try_recv() {
                emit(event_json(e));
            }
            *current.lock().unwrap() = None;
            emit(serde_json::json!({"ev":"down","why":"disconnected"}));
        } else {
            emit(serde_json::json!({"ev":"down","why":last}));
        }
        // Back off to spare the battery; a network change wakes us early.
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
            _ = wake.notified() => wait = 1,
        }
        wait = (wait * 2).min(120);
    }
}

fn event_json(e: Event) -> serde_json::Value {
    use serde_json::json;
    match e {
        Event::Msg(m) => json!({"ev":"msg","msg":m}),
        Event::Frame { .. } => json!({"ev":"none"}),
        Event::Progress { id, incoming, name, done, size } => json!({"ev":"progress","id":id,"in":incoming,"name":name,"done":done,"size":size}),
        Event::Received { name, path, .. } => json!({"ev":"file","name":name,"path":path}),
        Event::Sent { name, .. } => json!({"ev":"sent","name":name}),
        Event::Failed { name, incoming, .. } => json!({"ev":"failed","name":name,"in":incoming}),
    }
}

pub fn stop() {
    if let Some(s) = SESSION.lock().unwrap().take() {
        s.stop.notify_one();
    }
}

pub fn start(c: Config, emit: Emit) {
    stop();
    let (ftx, frx) = mpsc::unbounded_channel();
    let s = Session { stop: Default::default(), link: Default::default(), files: ftx, wake: Default::default() };
    let (st, l, w) = (s.stop.clone(), s.link.clone(), s.wake.clone());
    *SESSION.lock().unwrap() = Some(s);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            tokio::select! { _ = session(c, emit, l, frx, w) => {}, _ = st.notified() => {} }
        });
    });
}

pub fn wake() {
    if let Some(s) = &*SESSION.lock().unwrap() {
        s.wake.notify_one();
    }
}

fn with_link<T>(f: impl FnOnce(&Link) -> T) -> Option<T> {
    let s = SESSION.lock().unwrap();
    let l = s.as_ref()?.link.lock().unwrap().clone()?;
    Some(f(&l))
}

/// False when there is no connection or the message makes no sense.
pub fn send(json: &str) -> bool {
    serde_json::from_str::<Msg>(json).is_ok_and(|m| with_link(|l| l.send(&m)).is_some())
}

/// Files queue up until the PC is reachable.
pub fn send_file(f: std::fs::File, name: String, size: u64) -> bool {
    SESSION.lock().unwrap().as_ref().is_some_and(|s| s.files.send((f, name, size)).is_ok())
}

pub fn send_frame(stream: u8, turn: u8, jpg: &[u8]) -> bool {
    with_link(|l| l.send_frame(stream, turn, jpg)).unwrap_or(false)
}
