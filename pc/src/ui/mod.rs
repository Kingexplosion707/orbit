//! Orbit's window.
mod style;

use crate::{
    ipc::{self, Device, Snapshot, UiCmd, UiEvent},
    mirror, win,
};
use base64::Engine;
use eframe::egui::*;
use orbit_link::{CallEntry, Contact, Msg, Photo, Text, Thread};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    net::TcpStream,
    path::PathBuf,
    sync::mpsc,
    time::Instant,
};
use style::*;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Home,
    Texts,
    People,
    Photos,
    Calls,
    Files,
    Mirror,
}

#[derive(Clone, PartialEq)]
enum Page {
    Alerts,
    Device(String),
    Add,
    Settings,
}

/// What we have loaded from one phone.
#[derive(Default)]
struct Data {
    threads: Option<Vec<Thread>>,
    open: String,
    texts: Vec<Text>,
    draft: String,
    contacts: Option<Vec<Contact>>,
    calls: Option<Vec<CallEntry>>,
    dial: String,
    find: String,
    photos: Vec<Photo>,
    photos_asked: Option<u32>,
    photos_end: bool,
    thumbs: HashMap<String, TextureHandle>,
    asked: HashSet<String>,
    error: String,
    ringing: bool,
    /// A contact being written.
    edit: Option<Contact>,
    front: bool,
}

/// A decoded picture: phone, stream, quarter turns.
type Shot = (String, u8, u8, ColorImage);

struct App {
    shots: mpsc::Receiver<Shot>,
    video: HashMap<(String, u8), (TextureHandle, u8)>,
    out: TcpStream,
    rx: mpsc::Receiver<Option<UiEvent>>,
    s: Snapshot,
    ready: bool,
    page: Page,
    tab: Tab,
    data: HashMap<String, Data>,
    note: Option<(String, bool, Instant)>,
    pair: Option<(TextureHandle, TextureHandle)>,
    pair_links: (String, String),
    iphones: Option<Vec<(String, String)>>,
    replies: HashMap<String, String>,
    sending: Vec<PathBuf>,
    forget: Option<String>,
    start: Option<String>,
}

/// `page` opens somewhere else than the notifications: add, settings, or the
/// kind of device and a tab, such as android/Photos.
pub fn run(s: TcpStream, files: Vec<PathBuf>, page: Option<String>) {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/orbit.png")).unwrap_or_default();
    let o = eframe::NativeOptions {
        viewport: ViewportBuilder::default().with_title("Orbit").with_inner_size([1040.0, 700.0]).with_min_inner_size([760.0, 520.0]).with_icon(icon),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Orbit",
        o,
        Box::new(move |cc| {
            style::apply(&cc.egui_ctx);
            let (tx, rx) = mpsc::channel();
            let (shot, shots) = mpsc::channel();
            let (ctx, mut r) = (cc.egui_ctx.clone(), s.try_clone()?);
            std::thread::spawn(move || loop {
                let e = ipc::read(&mut r).ok();
                if let Some(UiEvent::Frame { dev, stream, turn, jpg }) = e {
                    let blank = || ColorImage::new([1, 1], Color32::BLACK);
                    if shot.send((dev, stream, turn, picture(&jpg).unwrap_or_else(blank))).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                    continue;
                }
                let end = e.is_none();
                if tx.send(e).is_err() || end {
                    ctx.request_repaint();
                    break;
                }
                ctx.request_repaint();
            });
            Ok(Box::new(App {
                shots,
                video: HashMap::new(),
                out: s,
                rx,
                s: Snapshot::default(),
                ready: false,
                page: Page::Alerts,
                tab: Tab::Home,
                data: HashMap::new(),
                note: None,
                pair: None,
                pair_links: Default::default(),
                iphones: None,
                replies: HashMap::new(),
                sending: files,
                forget: None,
                start: page,
            }))
        }),
    );
}

fn picture(jpg: &str) -> Option<ColorImage> {
    let b = base64::engine::general_purpose::STANDARD.decode(jpg).ok()?;
    let i = image::load_from_memory(&b).ok()?.into_rgb8();
    Some(ColorImage::from_rgb([i.width() as usize, i.height() as usize], &i))
}

fn iphone(d: &Device) -> bool {
    matches!(d.kind.as_str(), "iphone" | "ios")
}

/// Whether the phone can take files, show photos and so on.
fn full(d: &Device) -> bool {
    !iphone(d) || d.app || d.kind == "ios"
}

fn qr(ctx: &Context, text: &str) -> TextureHandle {
    let c = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::L).expect("short text");
    let n = c.width();
    let mut img = ColorImage::new([n + 4, n + 4], Color32::WHITE);
    for (i, m) in c.to_colors().into_iter().enumerate() {
        if m == qrcode::Color::Dark {
            img[(i % n + 2, i / n + 2)] = Color32::from_rgb(17, 21, 30);
        }
    }
    ctx.load_texture("qr", img, TextureOptions::NEAREST)
}

impl App {
    fn cmd(&mut self, c: UiCmd) {
        let _ = self.out.write_all(&ipc::pack(&c));
    }
    fn to(&mut self, dev: &str, msg: Msg) {
        self.cmd(UiCmd::To { dev: dev.into(), msg });
    }
    fn say(&mut self, t: impl Into<String>, bad: bool) {
        self.note = Some((t.into(), bad, Instant::now()));
    }

    fn drain(&mut self, ctx: &Context) {
        while let Ok((dev, stream, turn, img)) = self.shots.try_recv() {
            self.cmd(UiCmd::Seen);
            let v = self.video.entry((dev, stream));
            let t = v.or_insert_with(|| (ctx.load_texture("video", ColorImage::new([1, 1], Color32::BLACK), TextureOptions::LINEAR), 0));
            t.0.set(img, TextureOptions::LINEAR);
            t.1 = turn;
        }
        while let Ok(e) = self.rx.try_recv() {
            match e {
                None => ctx.send_viewport_cmd(ViewportCommand::Close),
                Some(UiEvent::State(s)) => {
                    // A phone that came back may have changed: load afresh.
                    for d in &s.devices {
                        if d.online && self.s.devices.iter().any(|o| o.id == d.id && !o.online) {
                            self.data.remove(&d.id);
                        }
                    }
                    if self.page == Page::Add && s.devices.len() > self.s.devices.len() && self.ready {
                        self.page = Page::Device(s.devices.last().unwrap().id.clone());
                        self.pair = None;
                    }
                    self.video.retain(|k, _| s.devices.iter().any(|d| d.id == k.0 && d.video[k.1 as usize & 1]));
                    self.s = *s;
                    if !self.ready {
                        self.ready = true;
                        if self.s.devices.is_empty() {
                            self.page = Page::Add;
                        }
                        self.open_at(self.start.clone().unwrap_or_default().as_str());
                    }
                }
                Some(UiEvent::Note { text, bad }) => self.say(text, bad),
                Some(UiEvent::Pair { android, browser }) => {
                    self.pair = Some((qr(ctx, &android), qr(ctx, &browser)));
                    self.pair_links = (android, browser);
                }
                Some(UiEvent::Iphones(v)) => self.iphones = Some(v),
                Some(UiEvent::From { dev, msg }) => self.from(ctx, &dev, msg),
                Some(UiEvent::Frame { .. }) => {}
            }
        }
    }

    fn open_at(&mut self, at: &str) {
        let (page, tab) = at.split_once('/').unwrap_or((at, ""));
        match page {
            "add" => self.page = Page::Add,
            "settings" => self.page = Page::Settings,
            kind => {
                if let Some(d) = self.s.devices.iter().find(|d| d.kind == kind || (kind == "iphone" && iphone(d))) {
                    self.page = Page::Device(d.id.clone());
                    self.tab = match tab {
                        "messages" => Tab::Texts,
                        "contacts" => Tab::People,
                        "photos" => Tab::Photos,
                        "calls" => Tab::Calls,
                        "files" => Tab::Files,
                        "screen" => Tab::Mirror,
                        _ => Tab::Home,
                    };
                }
            }
        }
    }

    fn from(&mut self, ctx: &Context, dev: &str, msg: Msg) {
        let d = self.data.entry(dev.into()).or_default();
        match msg {
            Msg::Threads { items } => {
                d.threads = Some(items);
                d.error.clear();
            }
            Msg::Texts { thread, items } if thread == d.open => d.texts = items,
            Msg::TextsChanged => {
                let open = d.open.clone();
                if d.threads.is_some() {
                    self.to(dev, Msg::GetThreads);
                    if !open.is_empty() {
                        self.to(dev, Msg::GetTexts { thread: open });
                    }
                }
            }
            Msg::Contacts { items } => d.contacts = Some(items),
            Msg::Calls { items } => d.calls = Some(items),
            Msg::Photos { items, offset } => {
                if offset as usize == d.photos.len() {
                    d.photos_end = items.len() < 60;
                    d.photos.extend(items);
                }
                d.photos_asked = None;
            }
            Msg::Thumb { id, jpg } => {
                let img = base64::engine::general_purpose::STANDARD.decode(jpg).ok().and_then(|b| image::load_from_memory(&b).ok());
                if let Some(i) = img {
                    let i = i.to_rgba8();
                    let c = ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i);
                    d.thumbs.insert(id.clone(), ctx.load_texture(id, c, TextureOptions::LINEAR));
                }
            }
            Msg::Error { text } => {
                d.error = text.clone();
                d.threads.get_or_insert_default();
                d.contacts.get_or_insert_default();
                self.say(text, true);
            }
            _ => {}
        }
    }

    fn side(&mut self, ctx: &Context) {
        SidePanel::left("side").exact_width(228.0).resizable(false).show_separator_line(false).frame(Frame::new().fill(SIDE).inner_margin(Margin::same(14))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                orb(ui, 30.0, true);
                ui.label(bold("Orbit").size(19.0));
            });
            ui.add_space(8.0);
            let n = self.s.notifs.len();
            let label = if n > 0 { format!("Notifications ({n})") } else { "Notifications".into() };
            self.nav(ui, Page::Alerts, &label);
            ui.add_space(6.0);
            for d in self.s.devices.clone() {
                let on = self.page == Page::Device(d.id.clone());
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::click());
                resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &d.name));
                if on || resp.hovered() || resp.has_focus() {
                    ui.painter().rect_filled(r, 10, if on { RAISED } else { CARD });
                }
                let mut c = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(10.0, 8.0))).layout(Layout::left_to_right(Align::Center)));
                orb(&mut c, 32.0, d.online);
                c.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.add(Label::new(bold(&d.name)).truncate());
                    ui.label(small(match (d.online, d.battery) {
                        (true, Some(b)) => format!("{b}%{}", if d.charging { ", charging" } else { "" }),
                        (true, None) => "Connected".into(),
                        _ => "Away".into(),
                    }));
                });
                if resp.clicked() {
                    self.page = Page::Device(d.id.clone());
                }
            }
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                self.nav(ui, Page::Settings, "Settings");
                self.nav(ui, Page::Add, "Add a phone");
            });
        });
    }

    fn nav(&mut self, ui: &mut Ui, p: Page, label: &str) {
        let on = self.page == p;
        let b = Button::new(if on { bold(label) } else { dim(label) }).fill(if on { RAISED } else { Color32::TRANSPARENT }).stroke(Stroke::NONE);
        let w = ui.available_width();
        let hit = ui.allocate_ui_with_layout(vec2(w, 36.0), Layout::left_to_right(Align::Center).with_main_justify(true).with_main_align(Align::Min), |ui| ui.add(b).clicked()).inner;
        if hit {
            if p == Page::Add {
                self.pair = None;
                self.iphones = None;
            }
            self.page = p;
        }
    }

    fn alerts(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading("Notifications");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !self.s.notifs.is_empty() && ui.button("Clear all").clicked() {
                    self.cmd(UiCmd::ClearNotifs);
                }
            });
        });
        ui.add_space(6.0);
        if self.s.notifs.is_empty() {
            return empty(ui, "All quiet", "Notifications from your phones show up here and as Windows notifications.");
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (dev, n) in self.s.notifs.clone() {
                let from = self.s.devices.iter().find(|d| d.id == dev).map(|d| d.name.clone()).unwrap_or_default();
                card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(small(format!("{} \u{b7} {from}", n.app)).color(HOT));
                        ui.label(small(ago(n.time)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if slim(ui, "Dismiss").clicked() {
                                self.cmd(UiCmd::Dismiss { dev: dev.clone(), key: n.key.clone() });
                            }
                            if slim(ui, "Mute app").on_hover_text("Undo this in Settings").clicked() {
                                let mut s = self.s.settings.clone();
                                s.muted.push(n.app.clone());
                                self.cmd(UiCmd::Settings(s));
                                self.cmd(UiCmd::Dismiss { dev: dev.clone(), key: n.key.clone() });
                            }
                        });
                    });
                    if !n.title.is_empty() {
                        ui.add(Label::new(bold(&n.title)).wrap().selectable(true));
                    }
                    if !n.text.is_empty() {
                        ui.add(Label::new(&n.text).wrap().selectable(true));
                    }
                    if !n.actions.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            for (i, a) in n.actions.iter().enumerate() {
                                let act = |reply: String| UiCmd::To { dev: dev.clone(), msg: Msg::Act { key: n.key.clone(), index: i as u32, reply } };
                                if !a.reply {
                                    if ui.button(&a.title).clicked() {
                                        self.cmd(act(String::new()));
                                    }
                                    continue;
                                }
                                let t = self.replies.entry(format!("{dev}{}", n.key)).or_default();
                                let r = ui.add(TextEdit::singleline(t).hint_text(&a.title).desired_width(260.0).margin(Margin::symmetric(10, 8)));
                                let go = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                                if (ui.button("Send").clicked() || go) && !t.trim().is_empty() {
                                    let t = std::mem::take(t);
                                    self.cmd(act(t));
                                }
                            }
                        });
                    }
                });
            }
        });
    }

    fn add(&mut self, ui: &mut Ui) {
        ui.heading("Add a phone");
        ui.label(dim("Keep the phone on the same Wi-Fi as this PC. Each code works once, for five minutes."));
        ui.add_space(8.0);
        let Some((a, b)) = self.pair.clone() else {
            if primary(ui, "Show pairing codes").clicked() {
                self.cmd(UiCmd::Pair);
            }
            ui.add_space(10.0);
            return self.add_iphone(ui);
        };
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.columns(2, |c| {
                for (ui, (tex, title, body, link)) in c.iter_mut().zip([
                    (&a, "Orbit app", "On Android, open Orbit, tap Scan, and point it here. On an iPhone with Orbit installed, scan it with the Camera.", self.pair_links.0.clone()),
                    (&b, "Any browser", "Scan with the camera. The browser warns once, because the certificate is this PC's own. Choose to continue.", self.pair_links.1.clone()),
                ]) {
                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(bold(title).size(16.0));
                        ui.add(Image::new((tex.id(), vec2(210.0, 210.0))).corner_radius(8));
                        ui.add(Label::new(dim(body)).wrap());
                        if ui.button("Copy as link").clicked() {
                            ui.ctx().copy_text(link);
                        }
                    });
                }
            });
            ui.label(small("One pairing uses up both codes. For another phone, get new ones."));
            if ui.button("New codes").clicked() {
                self.cmd(UiCmd::Pair);
            }
            ui.add_space(10.0);
            self.add_iphone(ui);
        });
    }

    fn add_iphone(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold("iPhone over Bluetooth").size(16.0));
            ui.add(Label::new(dim("For notifications, texts, contacts and answering calls. Pair the iPhone in Windows Bluetooth settings first. Then on the iPhone, tap the i next to this PC and turn on Show Notifications, Sync Contacts and Share System Notifications.")).wrap());
            ui.horizontal(|ui| {
                if ui.button("Find my iPhone").clicked() {
                    self.iphones = Some(vec![]);
                    self.cmd(UiCmd::FindIphones);
                }
                if ui.button("Windows Bluetooth settings").clicked() {
                    win::open("ms-settings:bluetooth");
                }
            });
            for (id, name) in self.iphones.clone().unwrap_or_default() {
                ui.horizontal(|ui| {
                    ui.label(bold(&name));
                    if self.s.devices.iter().any(|d| d.id == id) {
                        ui.label(dim("Already added"));
                    } else if primary(ui, "Add").clicked() {
                        self.cmd(UiCmd::AddIphone { id, name });
                    }
                });
            }
        });
    }

    fn device(&mut self, ui: &mut Ui, d: &Device) {
        ui.horizontal(|ui| {
            ui.heading(&d.name);
            if d.model != d.name {
                ui.label(dim(&d.model));
            }
        });
        let tabs: &[(Tab, &str)] = match d.kind.as_str() {
            "android" => &[(Tab::Home, "Overview"), (Tab::Texts, "Messages"), (Tab::Photos, "Photos"), (Tab::Calls, "Calls"), (Tab::Files, "Files"), (Tab::Mirror, "Screen")],
            _ if iphone(d) && full(d) => &[(Tab::Home, "Overview"), (Tab::Texts, "Messages"), (Tab::People, "Contacts"), (Tab::Photos, "Photos"), (Tab::Files, "Files"), (Tab::Mirror, "Camera and screen")],
            "iphone" => &[(Tab::Home, "Overview"), (Tab::Texts, "Messages"), (Tab::People, "Contacts"), (Tab::Mirror, "Screen")],
            _ => &[(Tab::Home, "Overview"), (Tab::Files, "Files")],
        };
        if !tabs.iter().any(|t| t.0 == self.tab) {
            self.tab = Tab::Home;
        }
        ui.horizontal(|ui| {
            for (t, name) in tabs {
                let on = self.tab == *t;
                let b = Button::new(if on { bold(*name) } else { dim(*name) }).fill(if on { RAISED } else { Color32::TRANSPARENT }).stroke(Stroke::NONE);
                if ui.add(b).clicked() {
                    self.tab = *t;
                }
            }
        });
        ui.add_space(6.0);
        // An iPhone's texts and contacts are kept here too.
        let kept = iphone(d) && matches!(self.tab, Tab::Texts | Tab::People);
        if !d.online && !kept && !matches!(self.tab, Tab::Home | Tab::Files | Tab::Mirror) {
            return empty(ui, "Not connected", "Orbit reconnects by itself when the phone is nearby.");
        }
        match self.tab {
            Tab::Home => self.home(ui, d),
            Tab::Texts => self.texts(ui, d),
            Tab::People => self.people(ui, d),
            Tab::Photos if iphone(d) && !d.app => empty(ui, "Open Orbit on the iPhone", "Photos come through the app, so it has to be running."),
            Tab::Photos => self.photos(ui, d),
            Tab::Calls => self.calls(ui, d),
            Tab::Files => self.files(ui, d),
            Tab::Mirror => self.mirror(ui, d),
        }
    }

    fn home(&mut self, ui: &mut Ui, d: &Device) {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if !d.problem.is_empty() {
                card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(Label::new(&d.problem).wrap());
                });
            }
            if let Some((state, who)) = &d.call {
                card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(bold(who).size(18.0));
                    ui.label(dim(if state == "ringing" { "Incoming call" } else { "On a call" }));
                    ui.horizontal(|ui| {
                        if state == "ringing" && primary(ui, "Answer on phone").clicked() {
                            self.to(&d.id, Msg::Answer);
                        }
                        if ui.button(if state == "ringing" { "Decline" } else { "Hang up" }).clicked() {
                            self.to(&d.id, Msg::Hangup);
                        }
                    });
                });
            }
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    orb(ui, 64.0, d.online);
                    ui.vertical(|ui| {
                        ui.add_space(8.0);
                        ui.label(bold(if d.online { "Connected" } else { "Away" }).size(17.0));
                        ui.label(dim(match d.battery {
                            Some(b) if d.charging => format!("Battery {b}%, charging"),
                            Some(b) => format!("Battery {b}%"),
                            None if d.online => "Linked".into(),
                            None => "Reconnects by itself when nearby".into(),
                        }));
                    });
                });
            });
            if let Some(m) = &d.media {
                card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(small(format!("Playing in {}", m.app)));
                    ui.add(Label::new(bold(&m.title).size(16.0)).truncate());
                    ui.label(dim(&m.artist));
                    ui.horizontal(|ui| {
                        for (l, c) in [("Previous", "prev"), (if m.playing { "Pause" } else { "Play" }, "play"), ("Next", "next")] {
                            if ui.button(l).clicked() {
                                self.to(&d.id, Msg::MediaCmd { cmd: c.into() });
                            }
                        }
                    });
                });
            }
            ui.horizontal_wrapped(|ui| {
                if full(d) && primary(ui, "Send files").clicked() {
                    self.pick(&d.id);
                }
                if (d.kind == "android" && d.online) || d.app {
                    let on = self.data.get(&d.id).is_some_and(|x| x.ringing);
                    if ui.button(if on { "Stop ringing" } else { "Ring phone" }).clicked() {
                        self.data.entry(d.id.clone()).or_default().ringing = !on;
                        self.to(&d.id, Msg::Ring { on: !on });
                    }
                }
                if self.forget.as_ref() == Some(&d.id) {
                    ui.label(dim("Remove this phone?"));
                    if ui.add(Button::new(RichText::new("Remove").color(BAD))).clicked() {
                        self.cmd(UiCmd::Unpair { dev: d.id.clone() });
                        self.forget = None;
                        self.page = Page::Alerts;
                    }
                    if ui.button("Keep").clicked() {
                        self.forget = None;
                    }
                } else if ui.button("Remove").clicked() {
                    self.forget = Some(d.id.clone());
                }
            });
            if full(d) {
                let mut on = d.control;
                if ui.checkbox(&mut on, "This phone may see this PC's screen and files, and control its mouse and keyboard").changed() {
                    self.cmd(UiCmd::Control { dev: d.id.clone(), on });
                }
            } else {
                card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(bold("Get the rest with the app"));
                    ui.add(Label::new(dim("Install Orbit on the iPhone for files, photos, the clipboard, its camera as a webcam and its screen here. Then scan a code to link it.")).wrap());
                    if ui.button("Show the code").clicked() {
                        self.page = Page::Add;
                        self.cmd(UiCmd::Pair);
                    }
                });
            }
        });
    }

    fn pick(&mut self, dev: &str) {
        if let Some(paths) = rfd::FileDialog::new().set_title("Send to phone").pick_files() {
            self.cmd(UiCmd::Files { dev: dev.into(), paths });
            self.tab = Tab::Files;
        }
    }

    fn texts(&mut self, ui: &mut Ui, d: &Device) {
        let mut x = self.data.remove(&d.id).unwrap_or_default();
        let mut send: Vec<Msg> = vec![];
        if x.threads.is_none() && x.asked.insert("threads".into()) {
            send.push(Msg::GetThreads);
        }
        if x.contacts.is_none() && x.threads.is_some() && x.asked.insert("contacts".into()) {
            send.push(Msg::GetContacts);
        }
        let h = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui(vec2(270.0, h), |ui| {
                ui.vertical(|ui| {
                    ui.add(TextEdit::singleline(&mut x.find).hint_text("Name or number").desired_width(f32::INFINITY).margin(Margin::symmetric(10, 8)));
                    ScrollArea::vertical().id_salt("threads").auto_shrink(false).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let q = x.find.to_lowercase();
                        match &x.threads {
                            None => {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(dim("Loading messages"));
                                });
                            }
                            Some(v) => {
                                for t in v.iter().filter(|t| q.is_empty() || t.name.to_lowercase().contains(&q) || t.address.contains(&q)) {
                                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
                                    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &t.name));
                                    if x.open == t.id || resp.hovered() || resp.has_focus() {
                                        ui.painter().rect_filled(r, 10, if x.open == t.id { RAISED } else { CARD });
                                    }
                                    let mut c = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(10.0, 8.0))));
                                    c.spacing_mut().item_spacing.y = 2.0;
                                    c.horizontal(|ui| {
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.label(small(ago(t.time)));
                                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                let n = if t.name.is_empty() { &t.address } else { &t.name };
                                                ui.add(Label::new(if t.unread { bold(n).color(HOT) } else { bold(n) }).truncate());
                                            });
                                        });
                                    });
                                    c.add(Label::new(small(t.snippet.replace('\n', " "))).truncate());
                                    if resp.clicked() {
                                        x.open = t.id.clone();
                                        x.texts.clear();
                                        send.push(Msg::GetTexts { thread: t.id.clone() });
                                    }
                                }
                                if v.is_empty() {
                                    ui.add(Label::new(dim(if x.error.is_empty() { "No messages yet." } else { x.error.as_str() })).wrap());
                                }
                            }
                        }
                        if !q.is_empty() {
                            ui.add_space(8.0);
                            for c in x.contacts.iter().flatten().filter(|c| c.name.to_lowercase().contains(&q) || c.number.contains(&q)).take(20) {
                                if ui.add(Button::new(format!("{}  {}", c.name, c.number)).truncate()).clicked() {
                                    x.open = c.number.clone();
                                    x.texts.clear();
                                    send.push(Msg::GetTexts { thread: c.number.clone() });
                                }
                            }
                        }
                    });
                });
            });
            ui.vertical(|ui| {
                if x.open.is_empty() {
                    return empty(ui, "Pick a conversation", "Or search for a contact to start a new one.");
                }
                let t = x.threads.iter().flatten().find(|t| t.id == x.open);
                let address = t.map(|t| t.address.clone()).unwrap_or_else(|| x.open.clone());
                ui.label(bold(t.map(|t| t.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| address.clone())).size(16.0));
                let box_h = 44.0;
                ScrollArea::vertical().id_salt("texts").auto_shrink(false).stick_to_bottom(true).max_height(ui.available_height() - box_h - 8.0).show(ui, |ui| {
                    for m in &x.texts {
                        let w = ui.available_width();
                        ui.with_layout(Layout::top_down(if m.me { Align::Max } else { Align::Min }), |ui| {
                            Frame::new().fill(if m.me { HOT } else { CARD }).corner_radius(12).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                                ui.set_max_width(w * 0.72);
                                let body = RichText::new(&m.body).color(if m.me { ON_HOT } else { INK });
                                ui.add(Label::new(body).wrap().selectable(true));
                            });
                            ui.label(small(ago(m.time)));
                        });
                    }
                });
                // Group chats have several numbers, which plain SMS cannot answer as one.
                if address.contains([';', ',']) {
                    ui.label(dim("Reply to group chats on the phone."));
                    return;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let hit = primary(ui, "Send").clicked();
                    let r = ui.add(TextEdit::singleline(&mut x.draft).hint_text("Message").desired_width(f32::INFINITY).margin(Margin::symmetric(12, 10)));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if (hit || enter) && !x.draft.trim().is_empty() {
                        send.push(Msg::SendText { address, body: std::mem::take(&mut x.draft) });
                        r.request_focus();
                    }
                });
            });
        });
        self.data.insert(d.id.clone(), x);
        send.into_iter().for_each(|m| self.to(&d.id, m));
    }

    fn photos(&mut self, ui: &mut Ui, d: &Device) {
        let mut x = self.data.remove(&d.id).unwrap_or_default();
        let mut send = vec![];
        if x.photos.is_empty() && x.photos_asked.is_none() && !x.photos_end {
            x.photos_asked = Some(0);
            send.push(Msg::GetPhotos { offset: 0 });
        }
        if x.photos.is_empty() && x.photos_end {
            empty(ui, "No photos", "Allow photo access for Orbit on the phone if this looks wrong.");
        } else {
            ui.label(dim("Click a photo to save it to this PC."));
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            let cols = (ui.available_width() / 150.0).floor().max(2.0);
            let side = (ui.available_width() - 6.0 * (cols - 1.0)) / cols;
            ui.horizontal_wrapped(|ui| {
                for p in &x.photos {
                    let (r, resp) = ui.allocate_exact_size(vec2(side - 0.5, side), Sense::click());
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &p.name));
                    match x.thumbs.get(&p.id) {
                        Some(t) => {
                            let s = t.size_vec2();
                            let (w, h) = if s.x > s.y { (s.y / s.x, 1.0) } else { (1.0, s.x / s.y) };
                            let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(w, h));
                            Image::new((t.id(), r.size())).uv(uv).corner_radius(8).paint_at(ui, r);
                        }
                        None => {
                            ui.painter().rect_filled(r, 8, CARD);
                            if x.asked.insert(p.id.clone()) {
                                send.push(Msg::GetThumb { id: p.id.clone() });
                            }
                        }
                    }
                    if resp.hovered() || resp.has_focus() {
                        ui.painter().rect_stroke(r, 8, Stroke::new(2.0_f32, HOT), StrokeKind::Inside);
                    }
                    if resp.on_hover_text(&p.name).clicked() {
                        send.push(Msg::GetPhoto { id: p.id.clone() });
                    }
                }
            });
            if !x.photos_end && !x.photos.is_empty() && x.photos_asked.is_none() && ui.button("Show more").clicked() {
                let offset = x.photos.len() as u32;
                x.photos_asked = Some(offset);
                send.push(Msg::GetPhotos { offset });
            }
        });
        if send.iter().any(|m| matches!(m, Msg::GetPhoto { .. })) {
            self.say("Saving the photo to this PC", false);
        }
        self.data.insert(d.id.clone(), x);
        send.into_iter().for_each(|m| self.to(&d.id, m));
    }

    fn people(&mut self, ui: &mut Ui, d: &Device) {
        let mut x = self.data.remove(&d.id).unwrap_or_default();
        let mut send = vec![];
        if x.contacts.is_none() && x.asked.insert("contacts".into()) {
            send.push(Msg::GetContacts);
        }
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut x.find).hint_text("Search").desired_width(300.0).margin(Margin::symmetric(12, 10)));
            if d.app && ui.button("New contact").clicked() {
                x.edit = Some(Contact::default());
            }
            if ui.button("Refresh").clicked() {
                send.push(Msg::GetContacts);
            }
        });
        if let Some(mut c) = x.edit.take() {
            let (mut save, mut keep) = (false, true);
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(bold(if c.id.is_empty() { "New contact" } else { "Edit contact" }));
                for (hint, t) in [("Name", &mut c.name), ("Phone number", &mut c.number), ("Email", &mut c.email)] {
                    ui.add(TextEdit::singleline(t).hint_text(hint).desired_width(320.0).margin(Margin::symmetric(10, 8)));
                }
                ui.horizontal(|ui| {
                    let ok = !c.name.trim().is_empty();
                    save = ui.add_enabled_ui(ok, |ui| primary(ui, "Save on the iPhone").clicked()).inner;
                    keep = !ui.button("Cancel").clicked() && !save;
                });
            });
            if save {
                send.push(Msg::SaveContact { contact: c.clone() });
            }
            x.edit = keep.then_some(c);
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let q = x.find.to_lowercase();
            let list: Vec<_> = x.contacts.iter().flatten().filter(|c| q.is_empty() || c.name.to_lowercase().contains(&q) || c.number.contains(&q) || c.email.to_lowercase().contains(&q)).cloned().collect();
            if x.contacts.is_none() {
                ui.spinner();
            } else if list.is_empty() {
                ui.label(dim(if q.is_empty() { "No contacts yet. Open Orbit on the iPhone and allow contacts." } else { "Nobody by that name." }));
            }
            for c in list.iter().take(600) {
                ui.horizontal(|ui| {
                    ui.set_min_height(44.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(bold(&c.name));
                        ui.add(Label::new(small([c.number.as_str(), c.email.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{b7} "))).selectable(true));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if d.app && !c.id.is_empty() && ui.button("Edit").clicked() {
                            x.edit = Some(c.clone());
                        }
                        if d.app && !c.number.is_empty() && ui.button("Call").on_hover_text("Rings out on the iPhone, after a tap there").clicked() {
                            send.push(Msg::Dial { number: c.number.clone() });
                        }
                        let to = if c.number.is_empty() { &c.email } else { &c.number };
                        if !to.is_empty() && ui.button("Message").clicked() {
                            let hit = |t: &&Thread| t.name.eq_ignore_ascii_case(&c.name) || t.address == *to;
                            x.open = x.threads.iter().flatten().find(hit).map_or(to.clone(), |t| t.id.clone());
                            x.texts.clear();
                            send.push(Msg::GetTexts { thread: x.open.clone() });
                            self.tab = Tab::Texts;
                        }
                    });
                });
            }
        });
        self.data.insert(d.id.clone(), x);
        send.into_iter().for_each(|m| self.to(&d.id, m));
    }

    /// The iPhone's camera and screen, live.
    fn live(&mut self, ui: &mut Ui, d: &Device) {
        let front = self.data.entry(d.id.clone()).or_default().front;
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold("Use the camera as a webcam").size(16.0));
            ui.add(Label::new(dim("Shows up as OBS Virtual Camera in Discord, Zoom and the rest. Keep Orbit open on the iPhone: iOS stops the camera when you leave the app.")).wrap());
            ui.horizontal(|ui| {
                if d.video[0] {
                    if ui.button("Stop").clicked() {
                        self.to(&d.id, Msg::Camera { on: false, front });
                    }
                } else if ui.add_enabled_ui(d.app, |ui| primary(ui, "Start").clicked()).inner {
                    self.to(&d.id, Msg::Camera { on: true, front });
                    self.say("If the iPhone shows a notification, tap it to start the camera", false);
                }
                if ui.button(if front { "Use the back camera" } else { "Use the front camera" }).clicked() {
                    self.data.entry(d.id.clone()).or_default().front = !front;
                    if d.video[0] {
                        self.to(&d.id, Msg::Camera { on: true, front: !front });
                    }
                }
            });
        });
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold("See the iPhone's screen").size(16.0));
            ui.add(Label::new(dim("In Orbit on the iPhone, tap Show my screen on the PC, then Start Broadcast. Apple doesn't let a PC control the iPhone, so this is view only.")).wrap());
        });
        for stream in [1u8, 0] {
            let Some((t, turn)) = self.video.get(&(d.id.clone(), stream)) else { continue };
            let s = t.size_vec2();
            let up = if turn % 2 == 1 { vec2(s.y, s.x) } else { s };
            let k = (ui.available_width() / up.x).min((ui.ctx().screen_rect().height() - 190.0).max(200.0) / up.y);
            let (r, _) = ui.allocate_exact_size(up * k, Sense::hover());
            let angle = *turn as f32 * std::f32::consts::FRAC_PI_2;
            Image::new((t.id(), s * k)).rotate(angle, Vec2::splat(0.5)).paint_at(ui, Rect::from_center_size(r.center(), s * k));
        }
    }

    fn calls(&mut self, ui: &mut Ui, d: &Device) {
        let mut x = self.data.remove(&d.id).unwrap_or_default();
        let mut send = vec![];
        if x.calls.is_none() && x.asked.insert("calls".into()) {
            send.push(Msg::GetCalls);
        }
        if x.contacts.is_none() && x.asked.insert("contacts".into()) {
            send.push(Msg::GetContacts);
        }
        ui.horizontal(|ui| {
            let r = ui.add(TextEdit::singleline(&mut x.dial).hint_text("Name or number").desired_width(300.0).margin(Margin::symmetric(12, 10)));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let ok = x.dial.chars().filter(char::is_ascii_digit).count() >= 3;
            if ui.add_enabled_ui(ok, |ui| primary(ui, "Call").clicked()).inner || (enter && ok) {
                send.push(Msg::Dial { number: x.dial.clone() });
            }
        });
        ui.label(small("The call runs on the phone. Use its speaker or a headset."));
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let q = x.dial.to_lowercase();
            let mut row = |ui: &mut Ui, name: &str, sub: String, number: &str, color: Color32| {
                ui.horizontal(|ui| {
                    ui.set_min_height(44.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(bold(if name.is_empty() { number } else { name }).color(color));
                        ui.label(small(sub));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !number.is_empty() && ui.button("Call").clicked() {
                            send.push(Msg::Dial { number: number.into() });
                        }
                    });
                });
            };
            if !q.is_empty() {
                for c in x.contacts.iter().flatten().filter(|c| c.name.to_lowercase().contains(&q) || c.number.contains(&q)).take(30) {
                    row(ui, &c.name, c.number.clone(), &c.number, INK);
                }
                return;
            }
            for c in x.calls.iter().flatten() {
                let kind = match c.kind.as_str() {
                    "missed" => "Missed".into(),
                    k => format!("{}, {}:{:02}", if k == "out" { "Outgoing" } else { "Incoming" }, c.secs / 60, c.secs % 60),
                };
                row(ui, &c.name, format!("{kind} \u{b7} {}", ago(c.time)), &c.number, if c.kind == "missed" { BAD } else { INK });
            }
        });
        self.data.insert(d.id.clone(), x);
        send.into_iter().for_each(|m| self.to(&d.id, m));
    }

    fn files(&mut self, ui: &mut Ui, d: &Device) {
        ui.horizontal(|ui| {
            if primary(ui, "Send files").clicked() {
                self.pick(&d.id);
            }
            if ui.button("Open received files").clicked() {
                let p = &self.s.settings.downloads;
                let _ = std::fs::create_dir_all(p);
                win::open(&p.to_string_lossy());
            }
        });
        ui.label(dim("You can also drop files anywhere on this window."));
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for t in self.s.transfers.iter().filter(|t| t.dev == d.id) {
                card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let Some(p) = &t.path {
                                if ui.button("Show").clicked() {
                                    win::reveal(p);
                                }
                            }
                            let way = if t.incoming { "Received" } else { "Sent" };
                            match t.state.as_str() {
                                "done" => ui.label(RichText::new(way).color(GOOD)),
                                "failed" => ui.label(RichText::new("Did not finish").color(BAD)),
                                _ => ui.label(dim(format!("{} of {}", bytes(t.done), bytes(t.size)))),
                            };
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(Label::new(&t.name).truncate()));
                        });
                    });
                    if t.state == "running" {
                        ui.add(ProgressBar::new(t.done as f32 / t.size.max(1) as f32).desired_height(5.0).fill(HOT));
                    }
                });
            }
        });
    }

    fn mirror(&mut self, ui: &mut Ui, d: &Device) {
        let go = |mode: &str| UiCmd::Mirror { dev: d.id.clone(), mode: mode.into() };
        if full(d) && iphone(d) {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.live(ui, d));
            return;
        }
        if d.kind == "iphone" {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(bold("See the iPhone's screen").size(16.0));
                ui.add(Label::new(dim("Uses AirPlay through RustPlay, a small free receiver. Apple doesn't let a PC control the iPhone, so this is view only.")).wrap());
                ui.horizontal(|ui| {
                    if primary(ui, "Start").clicked() {
                        self.cmd(go("mirror"));
                    }
                    if ui.button("About RustPlay").clicked() {
                        mirror::rustplay_page();
                    }
                });
            });
            return;
        }
        if !self.s.scrcpy {
            return empty(ui, "Mirroring needs scrcpy", "Download it from github.com/Genymobile/scrcpy and unzip it in Downloads, or pick scrcpy.exe in Settings.");
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (mode, title, body) in [
                ("mirror", "Mirror", "See and control the phone with your mouse and keyboard. Sound plays here on Android 11 and newer."),
                ("dark", "Mirror with the phone's screen off", "The same, while the phone itself stays dark."),
                ("desktop", "Separate phone desktop", "Opens a second, wide phone screen here and leaves the phone free."),
                ("control", "Keyboard and mouse only", "Type and point directly on the phone, without showing it here."),
                ("camera", "Camera", "Shows the phone's front camera in a window. Android 12 or newer."),
                ("wireless", "Go wireless", "With the cable in, press this once. Then everything above works over Wi-Fi."),
            ] {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_min_width(ui.available_width());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let hit = if mode == "mirror" { primary(ui, "Start") } else { ui.button("Start") };
                            if hit.clicked() {
                                self.cmd(go(mode));
                                self.say("Starting", false);
                            }
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                ui.label(bold(title));
                                ui.add(Label::new(small(body)).wrap());
                            });
                        });
                    });
                });
            }
        });
    }

    fn settings(&mut self, ui: &mut Ui) {
        ui.heading("Settings");
        ui.add_space(6.0);
        let (mut s, old) = (self.s.settings.clone(), self.s.settings.clone());
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let mut auto = self.s.autostart;
            if ui.checkbox(&mut auto, "Start with Windows").changed() {
                self.s.autostart = auto;
                self.cmd(UiCmd::Autostart(auto));
            }
            ui.checkbox(&mut s.toasts, "Show phone notifications in Windows");
            ui.checkbox(&mut s.clipboard, "Share the clipboard with connected phones");
            ui.label(small("Text that a password manager marks as private is never shared."));
            ui.add_space(8.0);
            ui.label(bold("Received files"));
            ui.horizontal(|ui| {
                ui.label(dim(s.downloads.to_string_lossy()));
                if ui.button("Change").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        s.downloads = p;
                    }
                }
            });
            ui.label(bold("scrcpy"));
            ui.horizontal(|ui| {
                ui.label(dim(mirror::find(&s).map(|p| p.to_string_lossy().into_owned()).unwrap_or("Not found".into())));
                if ui.button("Pick").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("scrcpy", &["exe"]).pick_file() {
                        s.scrcpy = p;
                    }
                }
            });
            if !s.muted.is_empty() {
                ui.add_space(8.0);
                ui.label(bold("Muted apps"));
                let mut back = None;
                for (i, a) in s.muted.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(a);
                        if ui.button("Unmute").clicked() {
                            back = Some(i);
                        }
                    });
                }
                back.map(|i| s.muted.remove(i));
            }
            ui.add_space(16.0);
            if ui.button("Quit Orbit").on_hover_text("Also stops the background link").clicked() {
                self.cmd(UiCmd::Quit);
            }
        });
        if s != old {
            self.s.settings = s.clone();
            self.cmd(UiCmd::Settings(s));
        }
    }

    fn overlays(&mut self, ctx: &Context) {
        let dropped: Vec<_> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() {
            match &self.page {
                Page::Device(d) => {
                    let dev = d.clone();
                    self.cmd(UiCmd::Files { dev, paths: dropped });
                    self.tab = Tab::Files;
                }
                _ => self.sending = dropped,
            }
        }
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let r = ctx.screen_rect();
            let p = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("drop")));
            p.rect_filled(r, 0, BG.gamma_multiply(0.9));
            p.text(r.center(), Align2::CENTER_CENTER, "Drop to send", FontId::proportional(24.0), INK);
        }
        if !self.sending.is_empty() {
            let n = self.sending.len();
            Window::new("send").title_bar(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
                ui.set_width(300.0);
                ui.label(bold(format!("Send {n} file{} to", if n == 1 { "" } else { "s" })).size(17.0));
                for d in self.s.devices.clone().into_iter().filter(full) {
                    if ui.add_enabled(d.online || d.kind == "browser", Button::new(&d.name).min_size(vec2(300.0, 36.0))).clicked() {
                        let paths = std::mem::take(&mut self.sending);
                        self.cmd(UiCmd::Files { dev: d.id.clone(), paths });
                        self.page = Page::Device(d.id);
                        self.tab = Tab::Files;
                    }
                }
                if ui.button("Cancel").clicked() {
                    self.sending.clear();
                }
            });
        }
        if let Some((t, bad, at)) = &self.note {
            let left = 5.0 - at.elapsed().as_secs_f32();
            if left <= 0.0 {
                self.note = None;
                return;
            }
            Area::new(Id::new("note")).anchor(Align2::CENTER_BOTTOM, vec2(114.0, -20.0)).order(Order::Foreground).interactable(false).show(ctx, |ui| {
                Frame::new().fill(INK).corner_radius(10).inner_margin(Margin::symmetric(16, 10)).show(ui, |ui| {
                    ui.set_max_width(460.0);
                    ui.add(Label::new(RichText::new(t).color(if *bad { Color32::from_rgb(150, 30, 30) } else { SIDE })).wrap());
                });
            });
            ctx.request_repaint_after(std::time::Duration::from_secs_f32(left));
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.drain(ctx);
        self.side(ctx);
        CentralPanel::default().frame(Frame::new().fill(BG).inner_margin(Margin::same(22))).show(ctx, |ui| match self.page.clone() {
            _ if !self.ready => {}
            Page::Alerts => self.alerts(ui),
            Page::Add => self.add(ui),
            Page::Settings => self.settings(ui),
            Page::Device(id) => match self.s.devices.iter().find(|d| d.id == id).cloned() {
                Some(d) => self.device(ui, &d),
                None => self.page = Page::Alerts,
            },
        });
        self.overlays(ctx);
    }
}
