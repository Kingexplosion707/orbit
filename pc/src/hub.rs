//! The background process's state, and what happens on every message.
use crate::{
    config::{Config, Paired},
    ipc::{self, Device, Snapshot, Transfer, UiCmd, UiEvent},
    files, iphone, mirror, video, win,
};
use base64::Engine;
use orbit_link::{link::CAMERA, random_hex, sha256_hex, Event, Link, Media, Msg, Notif};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::mpsc::UnboundedSender};

/// Where messages for a device go.
#[derive(Clone)]
pub enum Out {
    Link(Link),
    Iphone(UnboundedSender<Msg>),
    Browser(UnboundedSender<String>),
}

struct Conn {
    out: Out,
    serial: u64,
}

#[derive(Default, Clone)]
struct Live {
    battery: Option<i32>,
    charging: bool,
    media: Option<Media>,
    call: Option<(String, String)>,
    problem: String,
    /// Camera and screen.
    video: [bool; 2],
}

impl Live {
    /// Starts over, but keeps what the phone's app told us if it is still there.
    fn reset(&mut self, app: bool) {
        let old = std::mem::take(self);
        if app {
            *self = Self { battery: old.battery, charging: old.charging, video: old.video, ..Default::default() };
        } else {
            self.video[1] = old.video[1]; // Its own connection reports that.
        }
    }
}

#[derive(Clone)]
pub struct Shared {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub path: PathBuf,
}

#[derive(Default)]
struct State {
    conns: HashMap<String, Conn>,
    serial: u64,
    live: HashMap<String, Live>,
    notifs: VecDeque<(String, Notif)>,
    transfers: VecDeque<Transfer>,
    /// Hash of the one pairing code that is valid now.
    pair: Option<(String, Instant)>,
    uis: Vec<UnboundedSender<Vec<u8>>>,
    toasted: VecDeque<(Instant, String, String)>,
    shares: HashMap<String, Vec<Shared>>,
    iphones: HashMap<String, Arc<tokio::sync::Notify>>,
    /// Pictures the window has been given and not drawn yet.
    drawing: u32,
    webcam: Option<(String, std::sync::mpsc::SyncSender<(u8, Arc<Vec<u8>>)>)>,
}

pub struct Hub {
    pub cfg: Mutex<Config>,
    st: Mutex<State>,
    pub rt: Handle,
    pub pc: String,
}

const PAIR_FOR: Duration = Duration::from_secs(300);

impl Hub {
    pub fn new(cfg: Config, rt: Handle) -> Arc<Self> {
        Arc::new(Self { cfg: Mutex::new(cfg), st: Default::default(), rt, pc: std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into()) })
    }

    // Devices and pairing

    pub fn device(&self, id: &str) -> Option<Paired> {
        self.cfg.lock().unwrap().devices.iter().find(|d| d.id == id).cloned()
    }

    /// Tokens are 256 random bits, so comparing hashes gives timing nothing to work with.
    pub fn check(&self, id: &str, token: &str) -> Option<Paired> {
        let h = sha256_hex(token.as_bytes());
        self.device(id).filter(|d| !d.token_hash.is_empty() && d.token_hash == h)
    }

    /// Spends the pairing code and returns the device's new token.
    pub fn pair(&self, code: &str, id: &str, name: &str, model: &str, kind: &str) -> Option<String> {
        {
            let mut st = self.st.lock().unwrap();
            let (h, at) = st.pair.as_ref()?;
            if at.elapsed() > PAIR_FOR || *h != sha256_hex(code.as_bytes()) {
                return None;
            }
            st.pair = None;
        }
        let clean = |s: &str| s.chars().filter(|c| !c.is_control()).take(60).collect::<String>();
        let token = random_hex(32);
        let mut c = self.cfg.lock().unwrap();
        c.devices.retain(|d| d.id != id);
        c.devices.push(Paired {
            id: id.chars().take(80).collect(),
            name: clean(name),
            model: clean(model),
            kind: kind.into(),
            token_hash: sha256_hex(token.as_bytes()),
            control: true,
            app: String::new(),
        });
        join(&mut c.devices);
        let _ = c.save();
        drop(c);
        self.note(format!("{} is paired", clean(name)), false);
        self.push();
        Some(token)
    }

    /// The device the user sees for `dev`: an iPhone's app and its Bluetooth
    /// side show as one phone.
    fn face(&self, dev: &str) -> String {
        self.cfg.lock().unwrap().devices.iter().find(|d| d.app == dev).map_or(dev, |d| &d.id).into()
    }

    /// The app on the phone `dev`, when it is connected.
    fn app(&self, dev: &str) -> Option<Out> {
        self.device(dev).filter(|d| !d.app.is_empty()).and_then(|d| self.out(&d.app))
    }

    pub fn attach(&self, dev: &str, out: Out) -> u64 {
        let app = self.app(dev).is_some();
        let mut st = self.st.lock().unwrap();
        st.serial += 1;
        let serial = st.serial;
        st.conns.insert(dev.into(), Conn { out, serial });
        st.live.entry(dev.into()).or_default().reset(app);
        // The phone resends what it is showing now.
        st.notifs.retain(|(d, _)| d != dev);
        drop(st);
        self.push();
        serial
    }

    /// Does nothing if a newer connection already took over.
    pub fn detach(&self, dev: &str, serial: u64) {
        let (app, face) = (self.app(dev).is_some(), self.face(dev));
        let mut st = self.st.lock().unwrap();
        if st.conns.get(dev).is_some_and(|c| c.serial == serial) {
            st.conns.remove(dev);
            st.live.entry(dev.into()).or_default().reset(app);
            if face != dev {
                let l = st.live.entry(face.clone()).or_default();
                (l.battery, l.video[CAMERA as usize]) = (None, false);
            }
            // Dropping it frees the virtual camera.
            st.webcam = st.webcam.take().filter(|w| w.0 != face);
        }
        drop(st);
        self.push();
    }

    pub fn is_current(&self, dev: &str, serial: u64) -> bool {
        self.st.lock().unwrap().conns.get(dev).is_some_and(|c| c.serial == serial)
    }

    pub fn problem(&self, dev: &str, text: &str) {
        let mut st = self.st.lock().unwrap();
        let l = st.live.entry(dev.into()).or_default();
        if l.problem == text {
            return;
        }
        l.problem = text.into();
        drop(st);
        self.push();
    }

    fn out(&self, dev: &str) -> Option<Out> {
        self.st.lock().unwrap().conns.get(dev).map(|c| c.out.clone())
    }

    pub fn send(&self, dev: &str, m: Msg) -> bool {
        // Bluetooth has the messages, notifications and calls; the app has
        // the rest. Each stands in for the other where it can.
        let (bluetooth, app) = (self.out(dev), self.app(dev));
        let to = match m {
            Msg::GetThreads | Msg::GetTexts { .. } | Msg::SendText { .. } | Msg::Act { .. } | Msg::Dismiss { .. } | Msg::Answer | Msg::Hangup | Msg::MediaCmd { .. } => bluetooth.or(app),
            _ => app.or(bluetooth),
        };
        match to {
            Some(Out::Link(l)) => l.send(&m),
            Some(Out::Iphone(t)) => return t.send(m).is_ok(),
            Some(Out::Browser(t)) => {
                if let Msg::Clip { text } = m {
                    let _ = t.send(serde_json::json!({"clip": text}).to_string());
                }
            }
            None => return false,
        }
        true
    }

    // Window

    pub fn add_ui(&self, tx: UnboundedSender<Vec<u8>>) {
        self.st.lock().unwrap().uis.push(tx);
        self.push();
    }

    pub fn tell(&self, e: &UiEvent) {
        let mut st = self.st.lock().unwrap();
        if !st.uis.is_empty() {
            let b = ipc::pack(e);
            st.uis.retain(|u| u.send(b.clone()).is_ok());
        }
    }

    pub fn note(&self, text: impl Into<String>, bad: bool) {
        self.tell(&UiEvent::Note { text: text.into(), bad });
    }

    pub fn push(&self) {
        if self.st.lock().unwrap().uis.is_empty() {
            return;
        }
        let (paired, settings) = {
            let c = self.cfg.lock().unwrap();
            (c.devices.clone(), c.settings.clone())
        };
        let scrcpy = mirror::find(&settings).is_some();
        let apps: Vec<_> = paired.iter().filter(|d| !d.app.is_empty()).map(|d| d.app.clone()).collect();
        let st = self.st.lock().unwrap();
        let devices = paired
            .into_iter()
            .filter(|d| !apps.contains(&d.id))
            .map(|d| {
                let l = st.live.get(&d.id).cloned().unwrap_or_default();
                let app = d.kind == "ios" && st.conns.contains_key(&d.id) || st.conns.contains_key(&d.app);
                Device {
                    online: app || st.conns.contains_key(&d.id),
                    app,
                    video: l.video,
                    id: d.id,
                    name: d.name,
                    model: d.model,
                    kind: d.kind,
                    control: d.control,
                    battery: l.battery,
                    charging: l.charging,
                    media: l.media,
                    call: l.call,
                    problem: l.problem,
                }
            })
            .collect();
        let mut notifs: Vec<_> = st.notifs.iter().cloned().collect();
        notifs.sort_by_key(|(_, n)| -n.time);
        let s = Snapshot {
            pc: self.pc.clone(),
            devices,
            notifs,
            transfers: st.transfers.iter().cloned().collect(),
            settings,
            autostart: win::autostart(),
            scrcpy,
        };
        drop(st);
        self.tell(&UiEvent::State(Box::new(s)));
    }

    pub fn command(self: &Arc<Self>, c: UiCmd) {
        match c {
            UiCmd::To { dev, msg } => {
                // With Bluetooth out of reach, this PC's own copy answers.
                let iphone = self.device(&dev).is_some_and(|d| matches!(d.kind.as_str(), "iphone" | "ios"));
                let away = !matches!(self.out(&dev), Some(Out::Iphone(_)));
                if iphone && away && !(matches!(msg, Msg::GetContacts) && self.app(&dev).or_else(|| self.out(&dev)).is_some()) {
                    if let Some(m) = iphone::recall(&dev, &msg) {
                        return self.tell(&UiEvent::From { dev, msg: m });
                    }
                }
                if !self.send(&dev, msg) {
                    self.note("That phone is not connected", true);
                }
            }
            UiCmd::Files { dev, paths } => self.send_files(&dev, paths),
            UiCmd::Pair => self.start_pairing(),
            UiCmd::FindIphones => {
                let h = self.clone();
                std::thread::spawn(move || h.tell(&UiEvent::Iphones(iphone::paired().unwrap_or_default())));
            }
            UiCmd::AddIphone { id, name } => {
                let mut c = self.cfg.lock().unwrap();
                if !c.devices.iter().any(|d| d.id == id) {
                    c.devices.push(Paired { id: id.clone(), name, model: "iPhone".into(), kind: "iphone".into(), ..Default::default() });
                    join(&mut c.devices);
                    let _ = c.save();
                }
                drop(c);
                self.start_iphone(&id);
                self.push();
            }
            UiCmd::Unpair { dev } => {
                let app = self.device(&dev).map(|d| d.app).unwrap_or_default();
                let mut c = self.cfg.lock().unwrap();
                c.devices.retain(|d| d.id != dev && (app.is_empty() || d.id != app));
                let _ = c.save();
                drop(c);
                iphone::forget(&dev);
                let mut st = self.st.lock().unwrap();
                st.conns.remove(&app);
                st.conns.remove(&dev);
                st.live.remove(&dev);
                st.shares.remove(&dev);
                st.notifs.retain(|(d, _)| *d != dev);
                if let Some(stop) = st.iphones.remove(&dev) {
                    stop.notify_one();
                }
                drop(st);
                self.push();
            }
            UiCmd::Control { dev, on } => {
                let mut c = self.cfg.lock().unwrap();
                let app = c.devices.iter().find(|d| d.id == dev).map(|d| d.app.clone()).unwrap_or_default();
                c.devices.iter_mut().filter(|d| d.id == dev || d.id == app).for_each(|d| d.control = on);
                let _ = c.save();
                drop(c);
                self.push();
            }
            UiCmd::Dismiss { dev, key } => {
                self.forget(&dev, &key);
                self.send(&dev, Msg::Dismiss { key });
                self.push();
            }
            UiCmd::ClearNotifs => {
                let all = std::mem::take(&mut self.st.lock().unwrap().notifs);
                for (dev, n) in all {
                    win::toast::remove(&tag(&dev, &n.key));
                    self.send(&dev, Msg::Dismiss { key: n.key });
                }
                self.push();
            }
            UiCmd::Settings(s) => {
                let mut c = self.cfg.lock().unwrap();
                c.settings = s;
                let _ = c.save();
                drop(c);
                self.push();
            }
            UiCmd::Autostart(on) => {
                win::set_autostart(on);
                self.push();
            }
            UiCmd::Mirror { dev, mode } => {
                let h = self.clone();
                std::thread::spawn(move || {
                    let Some(d) = h.device(&dev) else { return };
                    let s = h.cfg.lock().unwrap().settings.clone();
                    match mirror::start(&s, &d, &mode) {
                        Ok(t) => h.note(t, false),
                        Err(e) => h.note(e, true),
                    }
                });
            }
            UiCmd::Seen => {
                let mut st = self.st.lock().unwrap();
                st.drawing = st.drawing.saturating_sub(1);
            }
            UiCmd::Quit => win::quit(),
        }
    }

    fn start_pairing(&self) {
        let code = random_hex(16);
        self.st.lock().unwrap().pair = Some((sha256_hex(code.as_bytes()), Instant::now()));
        let ips = win::addresses();
        let fp = self.cfg.lock().unwrap().fingerprint();
        let port = orbit_link::PORT;
        let host = ips.first().cloned().unwrap_or_else(|| "127.0.0.1".into());
        self.tell(&UiEvent::Pair {
            android: format!("orbit://pair?h={}&p={port}&f={fp}&c={code}", ips.join(",")),
            // After '#', so the code never leaves the browser in a URL.
            browser: format!("https://{host}:{port}/#{code}"),
        });
    }

    pub fn start_iphones(self: &Arc<Self>) {
        let ids: Vec<_> = self.cfg.lock().unwrap().devices.iter().filter(|d| d.kind == "iphone").map(|d| d.id.clone()).collect();
        ids.iter().for_each(|i| self.start_iphone(i));
    }

    fn start_iphone(self: &Arc<Self>, id: &str) {
        let stop = Arc::new(tokio::sync::Notify::new());
        if let Some(old) = self.st.lock().unwrap().iphones.insert(id.into(), stop.clone()) {
            old.notify_one();
        }
        iphone::spawn(self.clone(), id.into(), stop);
    }

    // Files

    pub fn send_files(self: &Arc<Self>, dev: &str, paths: Vec<PathBuf>) {
        match self.app(dev).or_else(|| self.out(dev)) {
            Some(Out::Link(l)) => {
                self.rt.spawn(async move {
                    for p in paths {
                        let Ok(f) = tokio::fs::File::open(&p).await else { continue };
                        let Ok(m) = f.metadata().await else { continue };
                        if m.is_file() {
                            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                            l.send_file(name, m.len(), f).await;
                        }
                    }
                });
            }
            Some(Out::Iphone(_)) => self.note("Bluetooth can't carry files. Open the Orbit app on the iPhone.", true),
            _ if self.device(dev).is_some_and(|d| d.kind == "browser") => {
                let mut st = self.st.lock().unwrap();
                let list = st.shares.entry(dev.into()).or_default();
                for path in paths.into_iter().filter(|p| p.is_file()) {
                    let size = path.metadata().map(|m| m.len()).unwrap_or(0);
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    list.insert(0, Shared { id: random_hex(8), name, size, path });
                }
                list.truncate(100);
                if let Some(Conn { out: Out::Browser(t), .. }) = st.conns.get(dev) {
                    let _ = t.send(r#"{"files":true}"#.into());
                }
                drop(st);
                self.note("Ready to download on the phone's Orbit page", false);
            }
            _ => self.note("That phone is not connected", true),
        }
    }

    pub fn shared(&self, dev: &str) -> Vec<Shared> {
        self.st.lock().unwrap().shares.get(dev).cloned().unwrap_or_default()
    }

    pub fn transfer(&self, t: Transfer) {
        let mut st = self.st.lock().unwrap();
        match st.transfers.iter_mut().find(|x| x.dev == t.dev && x.id == t.id && x.incoming == t.incoming && x.state == "running") {
            Some(x) => *x = t,
            None => st.transfers.push_front(t),
        }
        st.transfers.truncate(40);
        drop(st);
        self.push();
    }

    pub fn received(&self, dev: &str, name: &str, path: &std::path::Path) {
        let from = self.device(dev).map(|d| d.name).unwrap_or_default();
        let path = path.to_path_buf();
        win::toast::show(
            win::toast::Toast { tag: random_hex(8), title: name.into(), body: format!("Received from {from}"), actions: vec![("open".into(), "Show in folder".into(), false)], ..Default::default() },
            move |_, _| win::reveal(&path),
        );
    }

    // Messages from devices

    pub fn event(self: &Arc<Self>, dev: &str, e: Event) {
        // The asker's own rights, not those of the phone it is shown as.
        if let Event::Msg(m @ (Msg::Ls { .. } | Msg::Fetch { .. })) = e {
            return self.browse(dev, m);
        }
        if let Event::Frame { stream, turn, jpg } = e {
            return self.frame(dev, stream, turn, jpg);
        }
        let dev = &*self.face(dev);
        let t = |id, incoming, name: String, done, size, state: &str, path| Transfer { dev: dev.into(), id, incoming, name, done, size, state: state.into(), path };
        match e {
            Event::Frame { .. } => {}
            Event::Msg(Msg::Video { stream, on }) => self.video(dev, stream, on),
            Event::Msg(m) => self.message(dev, m),
            Event::Progress { id, incoming, name, done, size } => self.transfer(t(id, incoming, name, done, size, "running", None)),
            Event::Received { id, name, path } => {
                let size = path.metadata().map(|m| m.len()).unwrap_or(0);
                self.received(dev, &name, &path);
                self.transfer(t(id, true, name, size, size, "done", Some(path)));
            }
            Event::Sent { id, name } => self.transfer(t(id, false, name, 1, 1, "done", None)),
            Event::Failed { id, incoming, name } => self.transfer(t(id, incoming, name, 0, 1, "failed", None)),
        }
    }

    /// Runs beside the link: a slow disk must not hold up the phone.
    fn browse(self: &Arc<Self>, dev: &str, m: Msg) {
        if !self.device(dev).is_some_and(|d| d.control) {
            self.send(dev, Msg::Error { text: "This PC doesn't let this phone look at its files. Turn that on in Orbit on the PC.".into() });
            return;
        }
        let (h, dev) = (self.clone(), dev.to_string());
        self.rt.spawn_blocking(move || match m {
            Msg::Ls { path } => {
                let m = match files::list(&path) {
                    Ok(items) => Msg::Dir { path, items },
                    Err(_) => Msg::Error { text: "That folder can't be opened".into() },
                };
                h.send(&dev, m);
            }
            Msg::Fetch { path } if files::local(path.as_ref()) => h.send_files(&dev, vec![path.into()]),
            _ => {}
        });
    }

    // Camera and screen

    pub fn video(self: &Arc<Self>, dev: &str, stream: u8, on: bool) {
        let dev = self.face(dev);
        self.live(&dev, |l| {
            if let Some(v) = l.video.get_mut(stream as usize) {
                *v = on;
            }
        });
        if stream != CAMERA {
            return;
        }
        if !on {
            self.st.lock().unwrap().webcam = None;
            return;
        }
        // Holds one picture: while the last is being prepared, newer ones wait
        // or are dropped, so the webcam never falls behind.
        let (tx, rx) = std::sync::mpsc::sync_channel::<(u8, Arc<Vec<u8>>)>(1);
        self.st.lock().unwrap().webcam = Some((dev, tx));
        let h = self.clone();
        std::thread::spawn(move || {
            let mut cam = match video::Webcam::open() {
                Ok(c) => c,
                Err(e) => return h.note(e, true),
            };
            h.note("This phone is now a webcam. Pick OBS Virtual Camera in your app.", false);
            while let Ok((turn, jpg)) = rx.recv() {
                if let Some(f) = video::nv12(&jpg, turn) {
                    cam.show(&f);
                }
            }
        });
    }

    pub fn frame(&self, dev: &str, stream: u8, turn: u8, jpg: Vec<u8>) {
        let dev = self.face(dev);
        let jpg = Arc::new(jpg);
        let mut st = self.st.lock().unwrap();
        if stream == CAMERA {
            if let Some((_, w)) = st.webcam.as_ref().filter(|w| w.0 == dev) {
                let _ = w.try_send((turn, jpg.clone()));
            }
        }
        if st.uis.is_empty() {
            st.drawing = 0;
        }
        let show = !st.uis.is_empty() && st.drawing < 3;
        st.drawing += show as u32;
        drop(st);
        if show {
            self.tell(&UiEvent::Frame { dev, stream, turn, jpg: base64::engine::general_purpose::STANDARD.encode(&*jpg) });
        }
    }

    fn live(&self, dev: &str, f: impl FnOnce(&mut Live)) {
        f(self.st.lock().unwrap().live.entry(dev.into()).or_default());
        self.push();
    }

    pub fn message(self: &Arc<Self>, dev: &str, m: Msg) {
        match m {
            Msg::Notif(n) => self.notif(dev, n),
            Msg::NotifGone { key } => {
                self.forget(dev, &key);
                self.push();
            }
            Msg::Status { battery, charging } => self.live(dev, |l| {
                l.battery = Some(battery);
                l.charging = charging;
            }),
            Msg::Media { now } => self.live(dev, |l| l.media = now),
            Msg::Call { state, number, name } => self.call(dev, state, if name.is_empty() { number } else { name }),
            Msg::Clip { text } => {
                if self.cfg.lock().unwrap().settings.clipboard {
                    win::clipboard::set(&text);
                    self.note("Clipboard received", false);
                }
            }
            Msg::TextIn { from, body, time } => {
                iphone::arrived(dev, &from, &body, time);
                self.tell(&UiEvent::From { dev: dev.into(), msg: Msg::TextsChanged });
            }
            Msg::Contacts { items } => {
                if self.device(dev).is_some_and(|d| matches!(d.kind.as_str(), "iphone" | "ios")) {
                    iphone::contacts(dev, &items);
                }
                self.tell(&UiEvent::From { dev: dev.into(), msg: Msg::Contacts { items } });
            }
            m => self.tell(&UiEvent::From { dev: dev.into(), msg: m }),
        }
    }

    fn forget(&self, dev: &str, key: &str) {
        self.st.lock().unwrap().notifs.retain(|(d, n)| !(d == dev && n.key == key));
        win::toast::remove(&tag(dev, key));
    }

    fn notif(self: &Arc<Self>, dev: &str, n: Notif) {
        let s = self.cfg.lock().unwrap().settings.clone();
        if s.muted.contains(&n.app) {
            return;
        }
        let mut st = self.st.lock().unwrap();
        // The same words again within a minute are an echo: another phone with
        // the same chat, or a tool that copies PC toasts back to a phone.
        st.toasted.retain(|(t, _, _)| t.elapsed() < Duration::from_secs(60));
        let (words, source) = (format!("{}\n{}", n.title, n.text), format!("{dev}\n{}", n.key));
        if st.toasted.iter().any(|(_, w, from)| *w == words && *from != source) {
            return;
        }
        let again = st.toasted.iter().any(|(_, w, _)| *w == words);
        st.notifs.retain(|(d, o)| !(d == dev && o.key == n.key));
        st.notifs.push_front((dev.into(), n.clone()));
        // Per phone, so a busy one cannot push out another's.
        let mut mine = 0;
        st.notifs.retain(|(d, _)| {
            mine += (d == dev) as usize;
            d != dev || mine <= 150
        });
        let pop = s.toasts && !n.silent && !again;
        if pop {
            st.toasted.push_back((Instant::now(), words, source));
        }
        drop(st);
        self.push();
        if !pop {
            return;
        }
        let from = self.device(dev).map(|d| d.name).unwrap_or_default();
        let actions = n.actions.iter().take(4).enumerate().map(|(i, a)| (i.to_string(), a.title.clone(), a.reply)).collect();
        let (h, d, key) = (self.clone(), dev.to_string(), n.key.clone());
        win::toast::show(
            win::toast::Toast { tag: tag(dev, &n.key), title: n.title, body: n.text, source: format!("{} \u{b7} {from}", n.app), actions, call: false },
            move |arg, reply| match arg.parse() {
                Ok(index) => {
                    h.send(&d, Msg::Act { key: key.clone(), index, reply });
                }
                Err(_) => win::open_window(),
            },
        );
    }

    fn call(self: &Arc<Self>, dev: &str, state: String, who: String) {
        let who = if who.is_empty() { "Unknown number".into() } else { who };
        let before = self.st.lock().unwrap().live.get(dev).and_then(|l| l.call.clone());
        let now = (state != "idle").then(|| (state.clone(), who.clone()));
        if before == now {
            return;
        }
        self.live(dev, |l| l.call = now);
        let t = tag(dev, "call");
        if state != "ringing" {
            win::toast::remove(&t);
            return;
        }
        let from = self.device(dev).map(|d| d.name).unwrap_or_default();
        let (h, d) = (self.clone(), dev.to_string());
        win::toast::show(
            win::toast::Toast {
                tag: t,
                title: who,
                body: "Incoming call".into(),
                source: from,
                actions: vec![("answer".into(), "Answer on phone".into(), false), ("decline".into(), "Decline".into(), false)],
                call: true,
            },
            move |arg, _| {
                match arg.as_str() {
                    "answer" => h.send(&d, Msg::Answer),
                    "decline" => h.send(&d, Msg::Hangup),
                    _ => true,
                };
            },
        );
    }

    /// Copied on this PC: offer it to every connected phone.
    pub fn copied(&self, text: String) {
        if !self.cfg.lock().unwrap().settings.clipboard {
            return;
        }
        let ids: Vec<_> = self.st.lock().unwrap().conns.keys().cloned().collect();
        let mut ids: Vec<_> = ids.iter().map(|d| self.face(d)).collect();
        ids.sort();
        ids.dedup();
        ids.iter().for_each(|d| {
            self.send(d, Msg::Clip { text: text.clone() });
        });
    }
}

/// Ties an iPhone's app to its Bluetooth side when there is one of each, so
/// there is no doubt which belongs to which.
fn join(devices: &mut [Paired]) {
    let one = |kind: &str| {
        let mut v = devices.iter().filter(|d| d.kind == kind);
        v.next().filter(|_| v.next().is_none()).map(|d| d.id.clone())
    };
    let (Some(phone), Some(app)) = (one("iphone"), one("ios")) else { return };
    devices.iter_mut().filter(|d| d.id == phone).for_each(|d| d.app = app.clone());
}

fn tag(dev: &str, key: &str) -> String {
    sha256_hex(format!("{dev}\n{key}").as_bytes())[..32].into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_joins_the_only_iphone() {
        let d = |id: &str, kind: &str| Paired { id: id.into(), kind: kind.into(), ..Default::default() };
        let mut v = vec![d("a", "android"), d("b", "iphone"), d("c", "ios")];
        join(&mut v);
        assert_eq!(v[1].app, "c");
        let mut v = vec![d("b", "iphone"), d("b2", "iphone"), d("c", "ios")];
        join(&mut v);
        assert!(v.iter().all(|d| d.app.is_empty()), "two iPhones: can't tell which");
    }
}
