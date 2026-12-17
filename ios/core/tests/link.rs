//! The calls Swift makes, against a stand-in for the PC.
use orbit_link::{link, tls, Event, Msg};
use std::{
    ffi::{c_char, CStr, CString},
    sync::Mutex,
    time::Duration,
};
use tokio::sync::mpsc;

static SEEN: Mutex<Vec<String>> = Mutex::new(vec![]);

extern "C" fn sink(s: *const c_char) {
    SEEN.lock().unwrap().push(unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned());
}

#[tokio::test]
async fn pairs_then_carries_messages_files_and_pictures() {
    let k = rcgen::generate_simple_self_signed(vec!["orbit".into()]).unwrap();
    let fp = tls::fingerprint(k.cert.der());
    let acceptor = tokio_rustls::TlsAcceptor::from(tls::server(k.cert.der().to_vec(), k.key_pair.serialize_der()).unwrap());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dir = std::env::temp_dir().join(orbit_link::random_hex(6));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.txt");
    std::fs::write(&file, b"hello").unwrap();

    let config = format!(
        r#"{{"hosts":["127.0.0.1"],"port":{},"fingerprint":"{fp}","pair":"code","id":"ios-1","name":"n","model":"m","role":"","dir":{:?}}}"#,
        l.local_addr().unwrap().port(),
        dir.join("in")
    );
    let c = |s: &str| CString::new(s).unwrap();
    assert!(unsafe { orbit_ios::orbit_start(c(&config).as_ptr(), sink) });

    let mut s = acceptor.accept(l.accept().await.unwrap().0).await.unwrap();
    let Msg::Hello { id, pair, role, .. } = link::recv_one(&mut s).await.unwrap() else { panic!() };
    assert_eq!((id.as_str(), pair.as_str(), role.as_str()), ("ios-1", "code", ""));
    link::send_one(&mut s, &Msg::Welcome { pc: "PC".into(), token: "t".into() }).await.unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (pc, run) = link::new(tx);
    tokio::spawn(link::run(s, run, dir.join("pc")));
    pc.send(&Msg::SaveContact { contact: Default::default() });

    let (mut clip, mut got, mut pic) = (false, false, false);
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    let mut sent = false;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !(clip && got && pic) {
            tokio::select! {
                _ = tick.tick() => {
                    if !sent && unsafe { orbit_ios::orbit_send(c(r#"{"t":"Clip","text":"x"}"#).as_ptr()) } {
                        sent = true;
                        assert!(unsafe { orbit_ios::orbit_send_file(c(file.to_str().unwrap()).as_ptr(), c("b.txt").as_ptr()) });
                    }
                    unsafe { orbit_ios::orbit_send_frame(0, 1, b"jpg".as_ptr(), 3) };
                }
                Some(e) = rx.recv() => match e {
                    Event::Msg(Msg::Clip { .. }) => clip = true,
                    Event::Received { path, .. } => got = std::fs::read(path).unwrap() == b"hello",
                    Event::Frame { jpg, .. } => pic = jpg == b"jpg",
                    _ => {}
                }
            }
        }
    })
    .await
    .unwrap();
    assert!(!unsafe { orbit_ios::orbit_send(c("nonsense").as_ptr()) });
    let seen = SEEN.lock().unwrap().join("\n");
    assert!(seen.contains(r#""ev":"up""#) && seen.contains("SaveContact"), "{seen}");
    orbit_ios::orbit_stop();
}
