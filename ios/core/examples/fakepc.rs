//! Plays the PC for a simulator test: pairs, asks for everything, answers the
//! remote screen, and says what came back. Arguments: folder, picture.
use futures_util::{SinkExt, StreamExt};
use orbit_link::{link, tls, Contact, Event, Item, Msg, ALPN, PORT};
use std::{path::PathBuf, time::Duration};
use tokio::{net::TcpStream, sync::mpsc};
use tokio_rustls::{server::TlsStream, TlsAcceptor};
use tokio_tungstenite::tungstenite::Message;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut a = std::env::args().skip(1).map(PathBuf::from);
    let (dir, pic) = (a.next().unwrap(), a.next().unwrap());
    let k = rcgen::generate_simple_self_signed(vec!["orbit".into()]).unwrap();
    let tls = TlsAcceptor::from(tls::server(k.cert.der().to_vec(), k.key_pair.serialize_der()).unwrap());
    let l = tokio::net::TcpListener::bind(("0.0.0.0", PORT)).await.unwrap();
    std::fs::write(dir.join("url"), format!("orbit://pair?h=127.0.0.1&p={PORT}&f={}&c=code", tls::fingerprint(k.cert.der()))).unwrap();
    loop {
        let (s, _) = l.accept().await.unwrap();
        let (tls, dir, pic) = (tls.clone(), dir.clone(), pic.clone());
        tokio::spawn(async move {
            match tls.accept(s).await {
                Ok(s) if s.get_ref().1.alpn_protocol() == Some(ALPN) => phone(s, dir, pic).await,
                Ok(s) => remote(s, pic).await,
                Err(e) => println!("TLS refused: {e}"),
            }
        });
    }
}

async fn phone(mut s: TlsStream<TcpStream>, dir: PathBuf, pic: PathBuf) {
    let Ok(Msg::Hello { name, pair, role, .. }) = link::recv_one(&mut s).await else { return };
    println!("HELLO name={name:?} pair={pair:?} role={role:?}");
    link::send_one(&mut s, &Msg::Welcome { pc: "FAKE-PC".into(), token: "t".into() }).await.unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (pc, run) = link::new(tx);
    tokio::spawn(link::run(s, run, dir));
    pc.send(&Msg::GetPhotos { offset: 0 });
    pc.send(&Msg::SaveContact { contact: Contact { name: "Orbit Test".into(), number: "+14165550199".into(), email: "t@example.com".into(), ..Default::default() } });
    pc.send(&Msg::Clip { text: "from the pc".into() });
    let f = tokio::fs::File::open(&pic).await.unwrap();
    let size = f.metadata().await.unwrap().len();
    let p = pc.clone();
    tokio::spawn(async move { p.send_file("hello.jpg".into(), size, f).await });
    let mut edited = false;
    while let Some(e) = rx.recv().await {
        match e {
            Event::Msg(Msg::Contacts { items }) => {
                let t = items.iter().find(|c| c.name.starts_with("Orbit"));
                println!("CONTACTS {} test={t:?}", items.len());
                if let (Some(t), false) = (t, edited) {
                    edited = true;
                    pc.send(&Msg::SaveContact { contact: Contact { name: "Orbit Edited".into(), number: "+14165550100".into(), ..t.clone() } });
                }
            }
            Event::Msg(Msg::Photos { items, .. }) => {
                println!("PHOTOS {} first={:?}", items.len(), items.first());
                if let Some(i) = items.first() {
                    pc.send(&Msg::GetThumb { id: i.id.clone() });
                    pc.send(&Msg::GetPhoto { id: i.id.clone() });
                }
            }
            Event::Msg(Msg::Thumb { jpg, .. }) => println!("THUMB {} chars", jpg.len()),
            Event::Msg(Msg::Ls { path }) => {
                println!("LS {path:?}");
                pc.send(&Msg::Dir { path, items: vec![Item { name: "Documents".into(), path: "C:\\Documents".into(), dir: true, size: 0 }] });
            }
            Event::Received { name, path, .. } => println!("RECEIVED {name} {} bytes", path.metadata().unwrap().len()),
            Event::Sent { name, .. } => println!("SENT {name}"),
            Event::Progress { .. } => {}
            e => println!("OTHER {}", format!("{e:?}").chars().take(200).collect::<String>()),
        }
    }
    println!("GONE");
}

async fn remote(s: TlsStream<TcpStream>, pic: PathBuf) {
    let Ok(mut w) = tokio_tungstenite::accept_async(s).await else { return println!("NOT A SOCKET") };
    println!("REMOTE open");
    let _ = w.send(Message::Text(r#"{"monitors":2}"#.into())).await;
    let jpg = std::fs::read(pic).unwrap();
    while let Some(Ok(m)) = w.next().await {
        let Message::Text(t) = m else { continue };
        println!("REMOTE {t}");
        if t.contains("view") || t.contains("ack") {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let _ = w.send(Message::Binary(jpg.clone().into())).await;
        }
    }
}
