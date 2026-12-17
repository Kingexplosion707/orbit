//! iPhone over plain Bluetooth, nothing installed on the phone.
//! Notifications use ANCS (what smartwatches use); texts use MAP and contacts
//! PBAP (what cars use).
mod ancs;
mod messages;
mod obex;
mod store;

pub use store::{arrived, contacts, forget, recall};

use crate::hub::{Hub, Out};
use orbit_link::Msg;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{Interface, Result, GUID, HSTRING},
    Devices::{
        Bluetooth::{BluetoothCacheMode, BluetoothConnectionStatus, BluetoothDevice},
        Enumeration::DeviceInformation,
    },
    Win32::Foundation::E_ABORT,
};
use windows_future::{AsyncStatus, IAsyncInfo};

/// Waits for a WinRT operation, but not forever: Bluetooth calls can hang.
pub(crate) fn pending(op: &impl Interface, secs: u64) -> Result<()> {
    let info: IAsyncInfo = op.cast()?;
    let end = Instant::now() + Duration::from_secs(secs);
    while info.Status()? == AsyncStatus::Started {
        if Instant::now() > end {
            let _ = info.Cancel();
            return Err(E_ABORT.into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

macro_rules! wait {
    ($op:expr, $secs:expr) => {{
        let op = $op?;
        crate::iphone::pending(&op, $secs)?;
        op.GetResults()
    }};
}
pub(crate) use wait;

/// Apple's accessory service; only iPhones and iPads offer it.
const APPLE: GUID = GUID::from_u128(0x00000000_deca_fade_deca_deafdecacafe);

/// Paired iPhones as (id, name).
pub fn paired() -> Result<Vec<(String, String)>> {
    let sel = BluetoothDevice::GetDeviceSelectorFromPairingState(true)?;
    let mut v = vec![];
    for d in wait!(DeviceInformation::FindAllAsyncAqsFilter(&sel), 15)? {
        let id = d.Id()?;
        let apple = || -> Result<bool> {
            let b = wait!(BluetoothDevice::FromIdAsync(&id), 10)?;
            let s = wait!(b.GetRfcommServicesWithCacheModeAsync(BluetoothCacheMode::Cached), 10)?;
            Ok(s.Services()?.into_iter().any(|s| s.ServiceId().and_then(|i| i.Uuid()).is_ok_and(|u| u == APPLE)))
        };
        if apple().unwrap_or(false) {
            v.push((id.to_string(), d.Name()?.to_string()));
        }
    }
    Ok(v)
}

fn connected(id: &str) -> bool {
    let go = || -> Result<bool> { Ok(wait!(BluetoothDevice::FromIdAsync(&HSTRING::from(id)), 10)?.ConnectionStatus()? == BluetoothConnectionStatus::Connected) };
    go().unwrap_or(false)
}

/// Keeps one iPhone linked until `stop` fires.
pub fn spawn(hub: Arc<Hub>, id: String, stop: Arc<tokio::sync::Notify>) {
    let over = Arc::new(AtomicBool::new(false));
    let o = over.clone();
    hub.rt.spawn(async move {
        stop.notified().await;
        o.store(true, Ordering::Relaxed);
    });
    let over = move || over.load(Ordering::Relaxed);
    std::thread::spawn(move || {
        while !over() {
            // ANCS needs the low-energy half of the pairing; the rest works without it.
            let (tx, rx) = mpsc::channel();
            let notices = ancs::Ancs::open(tx.clone());
            if notices.is_err() && !connected(&id) {
                std::thread::sleep(Duration::from_secs(10));
                continue;
            }
            let (out, mut cmds) = tokio::sync::mpsc::unbounded_channel::<Msg>();
            let serial = hub.attach(&id, Out::Iphone(out));
            if notices.is_err() {
                hub.problem(&id, "No notifications yet. On the iPhone: Settings, Bluetooth, the i next to this PC, then turn on Share System Notifications.");
            }
            let texts = messages::spawn(hub.clone(), id.clone());
            hub.rt.spawn(async move {
                while let Some(m) = cmds.recv().await {
                    let ok = match m {
                        Msg::GetThreads | Msg::GetTexts { .. } | Msg::SendText { .. } | Msg::GetContacts => texts.send(m).is_ok(),
                        m => tx.send(ancs::Ev::Do(m)).is_ok(),
                    };
                    if !ok {
                        break;
                    }
                }
            });
            let mut quiet = 0;
            let mut session = ancs::Session::new(hub.clone(), id.clone(), notices.ok());
            let mut seen = Instant::now();
            while !over() && hub.is_current(&id, serial) {
                match rx.recv_timeout(Duration::from_secs(1)) {
                    Ok(e) => session.handle(e),
                    Err(mpsc::RecvTimeoutError::Timeout) => session.tick(),
                    Err(_) => break,
                }
                if seen.elapsed() > Duration::from_secs(10) {
                    seen = Instant::now();
                    quiet = if session.alive() || connected(&id) { 0 } else { quiet + 1 };
                    // Look again for notifications, in case they were just allowed.
                    if quiet >= 2 || (!session.has_notices() && ancs::available()) {
                        break;
                    }
                }
            }
            drop(session);
            hub.detach(&id, serial);
        }
    });
}
