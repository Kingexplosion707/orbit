//! The page phones open in a browser: files, clipboard, remote control and a
//! view of this PC's screens. Served over HTTPS with Orbit's own certificate.
use crate::{
    hub::{Hub, Out},
    ipc::Transfer,
    win::{self, input, screen},
};
use axum::{
    body::Body,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        FromRequestParts, Path, Query, State,
    },
    http::{header, request::Parts, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use orbit_link::{random_hex, safe_name, unique_path};
use serde::Deserialize;
use std::{
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    sync::mpsc,
};

pub async fn serve<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(s: S, router: Router) {
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(hyper_util::rt::TokioTimer::new())
        .header_read_timeout(Duration::from_secs(15))
        .serve_connection(TokioIo::new(s), TowerToHyperService::new(router))
        .with_upgrades()
        .await;
}

type H = State<Arc<Hub>>;

pub fn router(hub: Arc<Hub>) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/icon.png", get(|| async { ([(header::CONTENT_TYPE, "image/png")], &include_bytes!("../assets/orbit.png")[..]) }))
        .route("/api/pair", post(pair))
        .route("/api/me", get(me))
        .route("/api/files", get(files))
        .route("/api/files/{id}", get(download))
        .route("/api/upload", post(upload))
        .route("/api/clip", post(clip))
        .route("/api/ws", get(socket))
        .layer(axum::middleware::map_response(harden))
        .with_state(hub)
}

async fn harden(mut r: Response) -> Response {
    let h = r.headers_mut();
    let mut set = |k, v| h.insert(k, HeaderValue::from_static(v));
    set(header::CONTENT_SECURITY_POLICY, "default-src 'self'; img-src 'self' blob:; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'");
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(header::REFERRER_POLICY, "no-referrer");
    set(header::CACHE_CONTROL, "no-store");
    r
}

async fn page() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}

/// The paired device behind a request.
struct Who(crate::config::Paired);

impl FromRequestParts<Arc<Hub>> for Who {
    type Rejection = StatusCode;
    async fn from_request_parts(p: &mut Parts, hub: &Arc<Hub>) -> Result<Self, StatusCode> {
        // Other sites must not be able to act through this browser.
        let h = |k| p.headers.get(k).and_then(|v: &HeaderValue| v.to_str().ok());
        if let Some(o) = h(header::ORIGIN) {
            if o.strip_prefix("https://") != h(header::HOST) {
                return Err(StatusCode::FORBIDDEN);
            }
        }
        let cookies = h(header::COOKIE).unwrap_or_default();
        let c = cookies.split(';').find_map(|c| c.trim().strip_prefix("orbit=")).ok_or(StatusCode::UNAUTHORIZED)?;
        let (id, token) = c.split_once('.').ok_or(StatusCode::UNAUTHORIZED)?;
        hub.check(id, token).map(Who).ok_or(StatusCode::UNAUTHORIZED)
    }
}

#[derive(Deserialize)]
struct PairBody {
    code: String,
    name: String,
}

async fn pair(State(hub): H, Json(b): Json<PairBody>) -> Response {
    let id = format!("browser-{}", random_hex(8));
    match hub.pair(&b.code, &id, &b.name, "Browser", "browser") {
        Some(t) => {
            let c = format!("orbit={id}.{t}; Path=/; Max-Age=34560000; Secure; HttpOnly; SameSite=Strict");
            ([(header::SET_COOKIE, c)], StatusCode::NO_CONTENT).into_response()
        }
        None => StatusCode::FORBIDDEN.into_response(),
    }
}

async fn me(Who(d): Who, State(hub): H) -> Json<serde_json::Value> {
    Json(serde_json::json!({"pc": hub.pc, "name": d.name, "control": d.control}))
}

async fn files(Who(d): Who, State(hub): H) -> Json<serde_json::Value> {
    let v: Vec<_> = hub.shared(&d.id).into_iter().map(|s| serde_json::json!({"id": s.id, "name": s.name, "size": s.size})).collect();
    Json(v.into())
}

async fn download(Who(d): Who, State(hub): H, Path(id): Path<String>) -> Result<Response, StatusCode> {
    let s = hub.shared(&d.id).into_iter().find(|s| s.id == id).ok_or(StatusCode::NOT_FOUND)?;
    let f = tokio::fs::File::open(&s.path).await.map_err(|_| StatusCode::NOT_FOUND)?;
    let len = f.metadata().await.map_err(|_| StatusCode::NOT_FOUND)?.len();
    let enc: String = s.name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    h.insert(header::CONTENT_LENGTH, len.into());
    h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_str(&format!("attachment; filename*=UTF-8''{enc}")).map_err(|_| StatusCode::NOT_FOUND)?);
    Ok((h, Body::from_stream(tokio_util::io::ReaderStream::with_capacity(f, 64 << 10))).into_response())
}

#[derive(Deserialize)]
struct UploadName {
    name: String,
}

async fn upload(Who(d): Who, State(hub): H, Query(q): Query<UploadName>, h: HeaderMap, body: Body) -> Result<StatusCode, StatusCode> {
    static NEXT: AtomicU32 = AtomicU32::new(1 << 30);
    let bad = |_| StatusCode::INTERNAL_SERVER_ERROR;
    let size: u64 = h.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(0);
    let (name, id) = (safe_name(&q.name), NEXT.fetch_add(1, Ordering::Relaxed));
    let dir = hub.cfg.lock().unwrap().settings.downloads.clone();
    tokio::fs::create_dir_all(&dir).await.map_err(bad)?;
    let part = dir.join(format!(".orbit-{}.part", random_hex(8)));
    let mut done = 0u64;
    let t = |done, state: &str, path| Transfer { dev: d.id.clone(), id, incoming: true, name: name.clone(), done, size: size.max(1), state: state.into(), path };
    let save = async {
        let mut f = tokio::fs::File::create(&part).await.map_err(|_| ())?;
        let mut s = body.into_data_stream();
        let mut shown = Instant::now();
        while let Some(b) = s.next().await {
            let b = b.map_err(|_| ())?;
            f.write_all(&b).await.map_err(|_| ())?;
            done += b.len() as u64;
            if shown.elapsed() > Duration::from_millis(250) {
                shown = Instant::now();
                hub.transfer(t(done, "running", None));
            }
        }
        f.flush().await.map_err(|_| ())?;
        drop(f.into_std().await);
        let path = unique_path(&dir, &name);
        tokio::fs::rename(&part, &path).await.map_err(|_| ())?;
        Ok::<_, ()>(path)
    };
    match save.await {
        Ok(p) => {
            hub.received(&d.id, &name, &p);
            hub.transfer(t(size.max(1), "done", Some(p)));
            Ok(StatusCode::NO_CONTENT)
        }
        Err(()) => {
            let _ = tokio::fs::remove_file(&part).await;
            hub.transfer(t(0, "failed", None));
            Err(StatusCode::BAD_REQUEST)
        }
    }
}

async fn clip(Who(_): Who, State(_): H, text: String) -> StatusCode {
    win::clipboard::set(&text);
    StatusCode::NO_CONTENT
}

async fn socket(Who(d): Who, State(hub): H, w: WebSocketUpgrade) -> Response {
    w.max_message_size(64 << 10).on_upgrade(move |s| session(hub, d, s))
}

#[derive(Deserialize)]
#[serde(tag = "m", rename_all = "lowercase")]
enum In {
    Move { x: f32, y: f32 },
    /// Fraction of the monitor being shown.
    To { x: f32, y: f32 },
    Btn { r: bool, d: bool },
    Wheel { y: f32 },
    Text { s: String },
    Key { k: String },
    View { on: bool, #[serde(default)] mon: usize, #[serde(default)] w: i32 },
    Ack,
}

async fn session(hub: Arc<Hub>, d: crate::config::Paired, ws: WebSocket) {
    let (mut tx, mut rx) = ws.split();
    let (note, mut notes) = mpsc::unbounded_channel::<String>();
    // The Android app opens this page too; its main link stays the owner.
    let serial = (d.kind == "browser").then(|| hub.attach(&d.id, Out::Browser(note)));
    let (frames, mut ready) = mpsc::channel::<Vec<u8>>(1);
    let mut view: Option<std::sync::mpsc::Sender<()>> = None;
    let mut area = None;
    let mut ping = tokio::time::interval(Duration::from_secs(20));
    // Buttons held down now, released if the phone drops off mid-drag.
    let mut held = [false; 2];
    let may = |hub: &Hub| hub.device(&d.id).is_some_and(|d| d.control);
    let _ = tx.send(Message::Text(serde_json::json!({"monitors": screen::monitors().len()}).to_string().into())).await;
    loop {
        tokio::select! {
            m = rx.next() => {
                let Some(Ok(m)) = m else { break };
                let Message::Text(t) = m else { continue };
                let Ok(i) = serde_json::from_str::<In>(&t) else { continue };
                if !may(&hub) {
                    view = None;
                    let _ = tx.send(Message::Text(r#"{"denied":true}"#.into())).await;
                    continue;
                }
                match i {
                    In::Move { x, y } => input::move_by(x as i32, y as i32),
                    In::To { x, y } => if let Some::<windows::Win32::Foundation::RECT>(r) = area {
                        let at = |f: f32, a: i32, b: i32| a + ((b - a - 1) as f32 * f.clamp(0.0, 1.0)) as i32;
                        input::move_to(at(x, r.left, r.right), at(y, r.top, r.bottom));
                    },
                    In::Btn { r, d } => { held[r as usize] = d; input::button(r, d) }
                    In::Wheel { y } => input::wheel(y as i32),
                    In::Text { s } => input::text(&s),
                    In::Key { k } => input::named(&k),
                    In::View { on: false, .. } => view = None,
                    In::View { mon, w, .. } => {
                        let m = screen::monitors();
                        area = m.get(mon.min(m.len().saturating_sub(1))).copied();
                        view = area.map(|a| watch(a, w, frames.clone()));
                    }
                    In::Ack => if let Some(v) = &view { let _ = v.send(()); }
                }
            }
            Some(f) = ready.recv() => if view.is_some() && tx.send(Message::Binary(f.into())).await.is_err() { break },
            n = notes.recv(), if serial.is_some() => match n {
                Some(n) => if tx.send(Message::Text(n.into())).await.is_err() { break },
                None => break, // Unpaired or opened elsewhere.
            },
            _ = ping.tick() => if hub.device(&d.id).is_none() || tx.send(Message::Ping(Default::default())).await.is_err() { break },
        }
    }
    for (i, h) in held.into_iter().enumerate() {
        if h {
            input::button(i == 1, false);
        }
    }
    if let Some(s) = serial {
        hub.detach(&d.id, s);
    }
    win::trim();
}

/// Captures until its sender is dropped. The phone asks for each frame by
/// confirming the one before, so a slow network lowers the rate, not the delay.
fn watch(area: windows::Win32::Foundation::RECT, width: i32, out: mpsc::Sender<Vec<u8>>) -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let Some(mut g) = screen::Grabber::new(area, width) else { return };
        let mut credit = 2;
        loop {
            let t = Instant::now();
            if credit == 0 && rx.recv().map(|_| credit += 1).is_err() {
                return;
            }
            loop {
                match rx.try_recv() {
                    Ok(()) => credit = (credit + 1).min(2),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(_) => return,
                }
            }
            if let Some(f) = g.grab(72) {
                if out.blocking_send(f).is_err() {
                    return;
                }
                credit -= 1;
            }
            std::thread::sleep(Duration::from_millis(33).saturating_sub(t.elapsed()));
        }
    });
    tx
}
