//! One port for everything. Phones running the app speak Orbit's protocol,
//! browsers speak HTTPS; TLS tells us which before a byte is parsed.
use crate::{
    hub::{Hub, Out},
    ipc::{self, UiCmd},
    web, win,
};
use orbit_link::{link, random_hex, tls, unhex, Msg, ALPN, PORT};
use std::{io, net::Ipv4Addr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{mpsc, Semaphore},
    time::timeout,
};
use tokio_rustls::{server::TlsStream, TlsAcceptor};

pub async fn serve(hub: Arc<Hub>) -> io::Result<()> {
    let (cert, key, fp) = {
        let c = hub.cfg.lock().unwrap();
        (unhex(&c.cert).unwrap_or_default(), unhex(&c.key).unwrap_or_default(), c.fingerprint())
    };
    let tls = TlsAcceptor::from(tls::server(cert, key).map_err(io::Error::other)?);
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT)).await?;
    tokio::spawn(answer_searches(fp));
    let router = web::router(hub.clone());
    let slots = Arc::new(Semaphore::new(64));
    loop {
        let Ok((tcp, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
        let (hub, tls, router) = (hub.clone(), tls.clone(), router.clone());
        tokio::spawn(async move {
            let _slot = slot;
            let _ = tcp.set_nodelay(true);
            let Ok(Ok(s)) = timeout(Duration::from_secs(8), tls.accept(tcp)).await else { return };
            if s.get_ref().1.alpn_protocol() == Some(ALPN) {
                let _ = phone(hub, s).await;
            } else {
                web::serve(s, router).await;
            }
        });
    }
}

/// Tells a paired phone our address when it asks for us by name.
async fn answer_searches(fingerprint: String) {
    let Ok(s) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)).await else { return };
    let ask = format!("orbit?{}", &fingerprint[..16]);
    let mut b = [0; 64];
    loop {
        match s.recv_from(&mut b).await {
            Ok((n, from)) if &b[..n] == ask.as_bytes() => {
                let _ = s.send_to(b"orbit!", from).await;
            }
            Ok(_) => {}
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}

async fn phone(hub: Arc<Hub>, mut s: TlsStream<TcpStream>) -> io::Result<()> {
    let Msg::Hello { id, name, model, token, pair, role } = link::recv_one(&mut s).await? else { return Ok(()) };
    let kind = ["android", "ios"].into_iter().find(|k| id.strip_prefix(k).is_some_and(|r| r.starts_with('-')));
    let token = if let (false, Some(kind)) = (pair.is_empty(), kind) {
        hub.pair(&pair, &id, &name, &model, kind)
    } else {
        hub.check(&id, &token).map(|_| token)
    };
    let Some(token) = token else {
        let reason = if pair.is_empty() { "This phone is no longer paired" } else { "That pairing code has expired" };
        return link::send_one(&mut s, &Msg::Denied { reason: reason.into() }).await;
    };
    link::send_one(&mut s, &Msg::Welcome { pc: hub.pc.clone(), token }).await?;

    let (tx, mut events) = mpsc::unbounded_channel();
    let (l, running) = link::new(tx);
    if !role.is_empty() {
        return helper(hub, id, role == "screen", s, running, events).await;
    }
    let serial = hub.attach(&id, Out::Link(l));
    let dir = hub.cfg.lock().unwrap().settings.downloads.clone();
    let conn = link::run(s, running, dir);
    tokio::pin!(conn);
    let mut check = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = &mut conn => break,
            Some(e) = events.recv() => hub.event(&id, e),
            // Unpaired, or replaced by a newer connection.
            _ = check.tick() => if !hub.is_current(&id, serial) { break },
        }
    }
    while let Ok(e) = events.try_recv() {
        hub.event(&id, e);
    }
    hub.detach(&id, serial);
    Ok(())
}

/// iOS runs an app's screen sender and share sheet as processes of their own.
/// They connect beside the app and may only send.
async fn helper(hub: Arc<Hub>, id: String, screen: bool, s: TlsStream<TcpStream>, running: link::Running, mut events: mpsc::UnboundedReceiver<link::Event>) -> io::Result<()> {
    let dir = hub.cfg.lock().unwrap().settings.downloads.clone();
    let conn = link::run(s, running, dir);
    tokio::pin!(conn);
    let mut check = tokio::time::interval(Duration::from_secs(1));
    if screen {
        hub.video(&id, link::SCREEN, true);
    }
    let out = loop {
        tokio::select! {
            x = &mut conn => break x,
            Some(e) = events.recv() => match e {
                link::Event::Frame { stream: link::SCREEN, turn, jpg } if screen => hub.frame(&id, link::SCREEN, turn, jpg),
                link::Event::Msg(Msg::Clip { .. }) | link::Event::Progress { .. } | link::Event::Received { .. } | link::Event::Failed { .. } => hub.event(&id, e),
                _ => {}
            },
            _ = check.tick() => if hub.device(&id).is_none() { break Ok(()) },
        }
    };
    while let Ok(e) = events.try_recv() {
        if matches!(e, link::Event::Received { .. }) {
            hub.event(&id, e);
        }
    }
    if screen {
        hub.video(&id, link::SCREEN, false);
    }
    out
}

/// Local door for Orbit's own window.
pub async fn serve_ui(hub: Arc<Hub>) -> io::Result<()> {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let secret = random_hex(32);
    std::fs::write(ipc::file(), format!("{} {secret}", l.local_addr()?.port()))?;
    loop {
        let Ok((s, _)) = l.accept().await else { continue };
        let (hub, secret) = (hub.clone(), secret.clone());
        tokio::spawn(async move {
            let (mut r, mut w) = s.into_split();
            let mut got = vec![0; secret.len()];
            match timeout(Duration::from_secs(3), r.read_exact(&mut got)).await {
                Ok(Ok(_)) if got == secret.as_bytes() => {}
                _ => return,
            }
            let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
            hub.add_ui(tx);
            let write = async {
                while let Some(b) = rx.recv().await {
                    if w.write_all(&b).await.is_err() {
                        break;
                    }
                }
            };
            let read = async {
                while let Ok(n) = r.read_u32().await {
                    let mut b = vec![0; (n as usize).min(8 << 20)];
                    if r.read_exact(&mut b).await.is_err() {
                        break;
                    }
                    if let Ok(c) = serde_json::from_slice::<UiCmd>(&b) {
                        hub.command(c);
                    }
                }
            };
            tokio::select! { _ = write => {}, _ = read => {} }
            win::trim();
        });
    }
}
