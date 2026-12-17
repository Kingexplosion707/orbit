use super::wait;
use crate::hub::Hub;
use orbit_link::{Action, Msg, Notif};
use std::{
    collections::{HashMap, VecDeque},
    sync::{mpsc::Sender, Arc},
    time::{Duration, Instant},
};
use windows::{
    core::{Error, Result, GUID},
    Devices::{
        Bluetooth::{
            BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
            GenericAttributeProfile::{
                GattCharacteristic, GattClientCharacteristicConfigurationDescriptorValue as Cccd, GattCommunicationStatus, GattDeviceService, GattOpenStatus, GattSession, GattSharingMode,
                GattValueChangedEventArgs, GattWriteOption,
            },
        },
        Enumeration::DeviceInformation,
    },
    Foundation::TypedEventHandler,
    Storage::Streams::{DataReader, DataWriter},
    Win32::Foundation::E_FAIL,
};

const SERVICE: GUID = GUID::from_u128(0x7905F431_B5CE_4E99_A40F_4B1E122D00D0);
const SOURCE: GUID = GUID::from_u128(0x9FBF120D_6301_42D9_8C58_25E699A21DBD);
const CONTROL: GUID = GUID::from_u128(0x69D1D8F3_45E1_49A8_9821_9BBDFDAAD9D9);
const DATA: GUID = GUID::from_u128(0x22EAC6E9_24D6_4BB5_BE44_B36ACE7C7BFB);

pub enum Ev {
    Source(Vec<u8>),
    Data(Vec<u8>),
    Do(Msg),
}

pub struct Ancs {
    device: BluetoothLEDevice,
    service: GattDeviceService,
    control: GattCharacteristic,
    // Dropping these ends the subscriptions.
    _source: GattCharacteristic,
    _data: GattCharacteristic,
    _session: GattSession,
}

fn service_ids() -> Result<Vec<windows::core::HSTRING>> {
    let sel = GattDeviceService::GetDeviceSelectorFromUuid(SERVICE)?;
    let list = wait!(DeviceInformation::FindAllAsyncAqsFilter(&sel), 10)?;
    list.into_iter().map(|d| d.Id()).collect()
}

pub fn available() -> bool {
    service_ids().is_ok_and(|v| !v.is_empty())
}

impl Ancs {
    pub fn open(tx: Sender<Ev>) -> Result<Self> {
        let mut last = Error::from(E_FAIL);
        for id in service_ids()? {
            let go = || -> Result<Self> {
                let service = wait!(GattDeviceService::FromIdAsync(&id), 15)?;
                let session = service.Session()?;
                let device = wait!(BluetoothLEDevice::FromIdAsync(&session.DeviceId()?.Id()?), 10)?;
                let _ = session.SetMaintainConnection(true);
                let s = wait!(service.OpenAsync(GattSharingMode::SharedReadAndWrite), 15)?;
                if s != GattOpenStatus::Success && s != GattOpenStatus::AlreadyOpened {
                    return Err(Error::new(E_FAIL, format!("open: {}", s.0)));
                }
                let find = |u: GUID| -> Result<GattCharacteristic> {
                    let r = wait!(service.GetCharacteristicsForUuidWithCacheModeAsync(u, BluetoothCacheMode::Uncached), 15)?;
                    if r.Status()? != GattCommunicationStatus::Success {
                        return Err(E_FAIL.into());
                    }
                    r.Characteristics()?.GetAt(0)
                };
                let (source, control, data) = (find(SOURCE)?, find(CONTROL)?, find(DATA)?);
                // Data first: the source starts talking as soon as it is on.
                listen(&data, tx.clone(), Ev::Data)?;
                listen(&source, tx.clone(), Ev::Source)?;
                Ok(Self { device, service, control, _source: source, _data: data, _session: session })
            };
            match go() {
                Ok(a) => return Ok(a),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn write(&self, b: &[u8]) -> Result<()> {
        let w = DataWriter::new()?;
        w.WriteBytes(b)?;
        wait!(self.control.WriteValueWithResultAndOptionAsync(&w.DetachBuffer()?, GattWriteOption::WriteWithResponse), 8).map(|_| ())
    }
}

impl Drop for Ancs {
    fn drop(&mut self) {
        let _ = self.service.Close();
        let _ = self.device.Close();
    }
}

fn listen(c: &GattCharacteristic, tx: Sender<Ev>, wrap: fn(Vec<u8>) -> Ev) -> Result<()> {
    c.ValueChanged(&TypedEventHandler::new(move |_, e: windows::core::Ref<'_, GattValueChangedEventArgs>| {
        let b = e.ok()?.CharacteristicValue()?;
        let mut v = vec![0; b.Length()? as usize];
        DataReader::FromBuffer(&b)?.ReadBytes(&mut v)?;
        let _ = tx.send(wrap(v));
        Ok(())
    }))?;
    // Off first: the phone only lists what it is showing on a fresh subscription,
    // and the last one can outlive the program that made it.
    let _ = wait!(c.WriteClientCharacteristicConfigurationDescriptorAsync(Cccd::None), 15);
    match wait!(c.WriteClientCharacteristicConfigurationDescriptorAsync(Cccd::Notify), 15)? {
        GattCommunicationStatus::Success => Ok(()),
        s => Err(Error::new(E_FAIL, format!("subscribe: {}", s.0))),
    }
}

/// Attributes asked for, in this order: app id, title, subtitle, message,
/// date, positive label, negative label.
const WANT: [(u8, u16); 7] = [(0, 0), (1, 128), (2, 128), (3, 1000), (5, 0), (6, 0), (7, 0)];

enum Ask {
    Notif { uid: u32, flags: u8, category: u8 },
    App(String),
}

impl Ask {
    fn bytes(&self) -> Vec<u8> {
        match self {
            Ask::Notif { uid, .. } => {
                let mut b = vec![0];
                b.extend(uid.to_le_bytes());
                for (id, max) in WANT {
                    b.push(id);
                    if max > 0 {
                        b.extend(max.to_le_bytes());
                    }
                }
                b
            }
            Ask::App(id) => [&[1], id.as_bytes(), &[0, 0]].concat(),
        }
    }
}

/// Reads `n` id/length/text triples; None until all of them have arrived.
fn attributes(mut b: &[u8], n: usize) -> Option<Vec<String>> {
    let mut v = vec![];
    for _ in 0..n {
        let len = u16::from_le_bytes([*b.get(1)?, *b.get(2)?]) as usize;
        v.push(String::from_utf8_lossy(b.get(3..3 + len)?).into_owned());
        b = &b[3 + len..];
    }
    Some(v)
}

pub struct Session {
    hub: Arc<Hub>,
    dev: String,
    ancs: Option<Ancs>,
    queue: VecDeque<Ask>,
    waiting: Option<(Ask, Instant)>,
    buf: Vec<u8>,
    apps: HashMap<String, String>,
    held: Vec<(String, Notif)>,
    call: Option<u32>,
    single: HashMap<String, ()>,
}

impl Session {
    pub fn new(hub: Arc<Hub>, dev: String, ancs: Option<Ancs>) -> Self {
        Self { hub, dev, ancs, queue: VecDeque::new(), waiting: None, buf: vec![], apps: HashMap::new(), held: vec![], call: None, single: HashMap::new() }
    }

    pub fn has_notices(&self) -> bool {
        self.ancs.is_some()
    }

    pub fn alive(&self) -> bool {
        self.ancs.as_ref().is_some_and(|a| a.device.ConnectionStatus().is_ok_and(|s| s == BluetoothConnectionStatus::Connected))
    }

    pub fn tick(&mut self) {
        // The phone never answers for a notification that is already gone.
        if self.waiting.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(4)) {
            self.waiting = None;
        }
        self.next();
    }

    fn next(&mut self) {
        while self.waiting.is_none() {
            let (Some(a), Some(ask)) = (&self.ancs, self.queue.pop_front()) else { return };
            self.buf.clear();
            if a.write(&ask.bytes()).is_ok() {
                self.waiting = Some((ask, Instant::now()));
            }
        }
    }

    pub fn handle(&mut self, e: Ev) {
        match e {
            Ev::Source(b) if b.len() >= 8 => {
                let uid = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
                let (event, flags, category) = (b[0], b[1], b[2]);
                if event == 2 {
                    if self.call == Some(uid) {
                        self.call = None;
                        self.hub.message(&self.dev, Msg::Call { state: "idle".into(), number: String::new(), name: String::new() });
                    }
                    self.hub.message(&self.dev, Msg::NotifGone { key: uid.to_string() });
                } else {
                    self.queue.push_back(Ask::Notif { uid, flags, category });
                }
            }
            Ev::Data(b) => {
                self.buf.extend(b);
                self.parse();
            }
            Ev::Do(m) => self.act(m),
            _ => {}
        }
        self.next();
    }

    fn act(&mut self, m: Msg) {
        let (uid, yes) = match m {
            Msg::Act { key, index, .. } => (key.parse().ok(), index == 0 && !self.only_negative(&key)),
            Msg::Dismiss { key } => (key.parse().ok(), false),
            Msg::Answer => (self.call, true),
            Msg::Hangup => (self.call, false),
            _ => return self.hub.note("The iPhone doesn't allow that over Bluetooth", true),
        };
        if let (Some(a), Some(uid)) = (&self.ancs, uid) {
            let mut b = vec![2];
            b.extend(u32::to_le_bytes(uid));
            b.push(!yes as u8);
            let _ = a.write(&b);
        }
    }

    /// Notifications with a single button only have the negative action.
    fn only_negative(&self, key: &str) -> bool {
        self.single.contains_key(key)
    }

    fn parse(&mut self) {
        let Some((ask, _)) = &self.waiting else { return };
        match ask {
            Ask::Notif { uid, flags, category } => {
                let (uid, flags, category) = (*uid, *flags, *category);
                if self.buf.len() < 5 || self.buf[1..5] != uid.to_le_bytes() {
                    return;
                }
                let Some(v) = attributes(&self.buf[5..], WANT.len()) else { return };
                self.waiting = None;
                let [pkg, title, subtitle, text, date, pos, neg]: [String; 7] = v.try_into().unwrap();
                if category == 1 {
                    self.call = Some(uid);
                    return self.hub.message(&self.dev, Msg::Call { state: "ringing".into(), number: String::new(), name: title });
                }
                // "Clear" is what Dismiss already does.
                let neg = if neg == "Clear" { String::new() } else { neg };
                let labels: Vec<_> = [pos, neg].into_iter().filter(|l| !l.is_empty()).map(|title| Action { title, reply: false }).collect();
                let key = uid.to_string();
                if flags & 16 != 0 && flags & 8 == 0 {
                    self.single.insert(key.clone(), ());
                }
                let n = Notif {
                    key,
                    app: String::new(),
                    pkg: pkg.clone(),
                    title,
                    text: if subtitle.is_empty() { text } else { format!("{subtitle}\n{text}") },
                    time: Some(super::messages::when(&date)).filter(|t| *t > 0).unwrap_or_else(|| chrono::Local::now().timestamp_millis()),
                    actions: labels,
                    silent: flags & 5 != 0, // silent, or there before we connected
                };
                if pkg == "com.apple.MobileSMS" && !n.silent {
                    self.hub.message(&self.dev, Msg::TextsChanged);
                    // Into this PC's copy as well, window or not.
                    self.hub.send(&self.dev, Msg::GetThreads);
                }
                match self.apps.get(&pkg) {
                    Some(app) => {
                        let app = app.clone();
                        self.hub.message(&self.dev, Msg::Notif(Notif { app, ..n }));
                    }
                    None => {
                        self.held.push((pkg.clone(), n));
                        self.queue.push_front(Ask::App(pkg));
                    }
                }
            }
            Ask::App(id) => {
                let id = id.clone();
                let head = 2 + id.len();
                if self.buf.len() < head || self.buf[1..head - 1] != *id.as_bytes() {
                    return;
                }
                let Some(v) = attributes(&self.buf[head..], 1) else { return };
                self.waiting = None;
                let name = if v[0].is_empty() { id.rsplit('.').next().unwrap_or(&id).to_string() } else { v[0].clone() };
                let (now, later) = std::mem::take(&mut self.held).into_iter().partition::<Vec<_>, _>(|(p, _)| *p == id);
                self.held = later;
                for (_, n) in now {
                    self.hub.message(&self.dev, Msg::Notif(Notif { app: name.clone(), ..n }));
                }
                self.apps.insert(id, name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_wait_for_every_fragment() {
        let full = [0u8, 2, 0, b'h', b'i', 1, 3, 0, b'b', b'o', b'b'];
        for n in 0..full.len() {
            assert!(attributes(&full[..n], 2).is_none());
        }
        assert_eq!(attributes(&full, 2).unwrap(), ["hi", "bob"]);
    }

    #[test]
    fn request_bytes() {
        let b = Ask::Notif { uid: 7, flags: 0, category: 0 }.bytes();
        assert_eq!(&b[..9], &[0, 7, 0, 0, 0, 0, 1, 128, 0]);
        assert_eq!(Ask::App("a.b".into()).bytes(), [1, b'a', b'.', b'b', 0, 0]);
    }
}
