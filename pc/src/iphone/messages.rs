use super::{
    obex::{header, kind, name, Obex},
    store::{self, Entry},
};
use crate::hub::Hub;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use orbit_link::{Contact, Msg, Thread};
use std::{
    collections::HashMap,
    sync::{mpsc, Arc},
    time::Duration,
};
use windows::core::{Result, GUID};

const MAP: GUID = GUID::from_u128(0xbb582b40_420c_11db_b0de_0800200c9a66);
const PBAP: GUID = GUID::from_u128(0x796135f0_f0c5_11d8_0966_0800200c9a66);

pub fn spawn(hub: Arc<Hub>, dev: String) -> mpsc::Sender<Msg> {
    let (tx, rx) = mpsc::channel();
    let tx2 = tx.clone();
    std::thread::spawn(move || {
        let mut w = Worker { dev: dev.clone(), map: None };
        let mut used = false;
        // Keep the copy on this PC current even if nobody opens the window.
        let _ = tx2.send(Msg::GetThreads);
        loop {
            let m = match rx.recv_timeout(Duration::from_secs(90)) {
                Ok(m) => m,
                // Free the phone's message channel when nobody is looking.
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if std::mem::take(&mut used) {
                        w.map = None;
                    }
                    continue;
                }
                Err(_) => break,
            };
            used = true;
            let out = w.run(&m).or_else(|_| {
                w.map = None; // Stale socket: one fresh try.
                // Never repeat a send that may have gone out.
                if matches!(m, Msg::SendText { .. }) { Err(windows::core::Error::empty()) } else { w.run(&m) }
            });
            match out {
                Ok(Some(r)) => hub.message(&dev, r),
                Ok(None) => {}
                Err(_) if matches!(m, Msg::SendText { .. }) => hub.message(&dev, Msg::Error { text: "The iPhone didn't confirm that text. Check Messages on the phone before resending.".into() }),
                Err(_) => hub.message(&dev, Msg::Error { text: "Can't read this from the iPhone. In its Bluetooth settings, tap the i next to this PC and turn on Show Notifications and Sync Contacts.".into() }),
            }
        }
    });
    tx
}

struct Worker {
    dev: String,
    map: Option<Obex>,
}

impl Worker {
    fn map(&mut self) -> Result<&Obex> {
        if self.map.is_none() {
            let o = Obex::open(&self.dev, 0x1132, MAP)?;
            o.enter("telecom")?;
            o.enter("msg")?;
            self.map = Some(o);
        }
        Ok(self.map.as_ref().unwrap())
    }

    fn refresh(&mut self) -> Result<()> {
        let o = self.map()?;
        let mut all = vec![];
        for folder in ["inbox", "sent"] {
            // At most 200 entries, 255 characters of each.
            let x = o.get(&[kind("x-bt/MAP-msg-listing"), name(folder), header(0x4C, &[1, 2, 0, 200, 0x13, 1, 255])]);
            match x {
                Ok(x) => all.extend(listing(&String::from_utf8_lossy(&x), folder == "sent")),
                Err(e) if folder == "inbox" => return Err(e),
                Err(_) => {}
            }
        }
        store::merge(&self.dev, all);
        Ok(())
    }

    fn run(&mut self, m: &Msg) -> Result<Option<Msg>> {
        Ok(Some(match m {
            Msg::GetThreads => {
                self.refresh()?;
                return Ok(store::recall(&self.dev, m));
            }
            Msg::GetTexts { .. } => return Ok(store::recall(&self.dev, m)),
            Msg::SendText { address, body } => {
                // Transparent off, retry on, UTF-8.
                let heads = [kind("x-bt/message"), name("outbox"), header(0x4C, &[0x0B, 1, 0, 0x0C, 1, 1, 0x14, 1, 1])];
                self.map()?.put(&heads, bmessage(address, body).as_bytes())?;
                let time = Local::now().timestamp_millis();
                store::merge(&self.dev, vec![Entry { address: address.clone(), body: body.clone(), time, me: true, local: true, ..Default::default() }]);
                return Ok(store::recall(&self.dev, &Msg::GetTexts { thread: address.clone() }));
            }
            Msg::GetContacts => {
                self.map = None; // Some phones allow one OBEX session at a time.
                let o = Obex::open(&self.dev, 0x112F, PBAP)?;
                // Names and numbers only, vCard 3.0, up to 5000.
                let x = o.get(&[name("telecom/pb.vcf"), kind("x-bt/phonebook"), header(0x4C, &[6, 8, 0, 0, 0, 0, 0, 0, 0, 0x86, 7, 1, 1, 4, 2, 0x13, 0x88])])?;
                Msg::Contacts { items: vcards(&String::from_utf8_lossy(&x)) }
            }
            _ => return Ok(None),
        }))
    }
}

pub fn threads(list: &[Entry]) -> Vec<Thread> {
    let mut by: HashMap<&str, Thread> = HashMap::new();
    for e in list {
        let t = by.entry(&e.address).or_default();
        t.id = e.address.clone();
        t.address = e.address.clone();
        if !e.who.is_empty() && (t.name.is_empty() || t.name == t.address) {
            t.name = e.who.clone();
        }
        t.snippet = e.body.clone();
        t.time = e.time;
        t.unread = e.unread;
    }
    let mut v: Vec<_> = by.into_values().collect();
    v.sort_by_key(|t| -t.time);
    v
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out += &rest[..i];
        rest = &rest[i..];
        let end = rest.find(';').filter(|e| *e < 10);
        let c = end.and_then(|e| match &rest[1..e] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n if n.starts_with("#x") => u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32),
            n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        });
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[end.unwrap() + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

fn attrs(tag: &str) -> HashMap<&str, String> {
    let mut m = HashMap::new();
    let mut rest = tag;
    while let Some(i) = rest.find('=') {
        let key = rest[..i].trim().rsplit(char::is_whitespace).next().unwrap_or_default();
        let after = rest[i + 1..].trim_start();
        let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else { break };
        let Some(end) = after[1..].find(q) else { break };
        m.insert(key, unescape(&after[1..=end]));
        rest = &after[end + 2..];
    }
    m
}

pub fn when(s: &str) -> i64 {
    if let Ok(t) = DateTime::parse_from_str(s, "%Y%m%dT%H%M%S%z") {
        return t.timestamp_millis();
    }
    let n = NaiveDateTime::parse_from_str(s.get(..15).unwrap_or(s), "%Y%m%dT%H%M%S");
    n.ok().and_then(|n| Local.from_local_datetime(&n).earliest()).map(|t| t.timestamp_millis()).unwrap_or(0)
}

fn listing(x: &str, me: bool) -> Vec<Entry> {
    x.split("<msg ")
        .skip(1)
        .filter_map(|s| {
            let mut a = attrs(s);
            a.get("handle")?;
            let side = if me { "recipient" } else { "sender" };
            let address = a.remove(format!("{side}_addressing").as_str()).unwrap_or_default();
            let who = a.remove(format!("{side}_name").as_str()).unwrap_or_default();
            Some(Entry {
                local: false,
                address: if address.is_empty() { who.clone() } else { address },
                who,
                body: a.remove("subject").unwrap_or_default(),
                time: when(&a.remove("datetime").unwrap_or_default()),
                me,
                unread: !me && a.get("read").is_some_and(|r| r == "no"),
            })
        })
        .collect()
}

/// The number as iMessage knows it. Contacts are often saved without their
/// country code, and the iPhone then treats them as plain SMS numbers.
pub fn dialable(to: &str) -> String {
    if to.contains('@') {
        return to.chars().filter(|c| !c.is_control() && !c.is_whitespace()).collect();
    }
    let digits: String = to.chars().filter(char::is_ascii_digit).collect();
    let area = |d: &str| matches!(d.as_bytes().first(), Some(b'2'..=b'9'));
    if to.trim_start().starts_with('+') {
        format!("+{digits}")
    } else if digits.len() == 10 && area(&digits) {
        format!("+1{digits}")
    } else if digits.len() == 11 && digits.starts_with('1') && area(&digits[1..]) {
        format!("+{digits}")
    } else {
        digits
    }
}

/// The phone picks iMessage by itself when the person has it. It needs the
/// blank sender card up front, and Apple IDs under EMAIL.
fn bmessage(to: &str, body: &str) -> String {
    let to = dialable(to);
    let field = if to.contains('@') { "EMAIL" } else { "TEL" };
    let body = body.replace("END:MSG", "/END:MSG");
    let msg = format!("BEGIN:MSG\r\n{body}\r\nEND:MSG\r\n");
    let card = |line: String| format!("BEGIN:VCARD\r\nVERSION:2.1\r\nN:;;;;\r\n{line}\r\nEND:VCARD\r\n");
    format!(
        "BEGIN:BMSG\r\nVERSION:1.0\r\nSTATUS:UNREAD\r\nTYPE:SMS_GSM\r\nFOLDER:telecom/msg/outbox\r\n{}BEGIN:BENV\r\n{}BEGIN:BBODY\r\nCHARSET:UTF-8\r\nLENGTH:{}\r\n{msg}END:BBODY\r\nEND:BENV\r\nEND:BMSG\r\n",
        card("TEL:".into()),
        card(format!("{field}:{to}")),
        msg.len()
    )
}

fn vcards(x: &str) -> Vec<Contact> {
    let mut v = vec![];
    let mut who = String::new();
    for line in x.lines() {
        let Some((k, val)) = line.split_once(':') else { continue };
        let k = k.split(';').next().unwrap_or(k).rsplit('.').next().unwrap_or(k).to_uppercase();
        match k.as_str() {
            "BEGIN" => who.clear(),
            "FN" => who = val.trim().replace("\\,", ",").replace("\\;", ";"),
            "TEL" if !val.trim().is_empty() => v.push(Contact { name: if who.is_empty() { val.trim().into() } else { who.clone() }, number: val.trim().into(), ..Default::default() }),
            _ => {}
        }
    }
    v.sort_by_key(|c| c.name.to_lowercase());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_listing() {
        let x = r#"<MAP-msg-listing version="1.0"><msg handle="0A" subject="a &amp; &#39;b&#39; = &lt;ok&gt;" datetime="20261217T110800" sender_name="Sam" sender_addressing="+1555" read="no" /><msg handle="0B" subject="" sender_addressing="+1666" datetime="bad"/></MAP-msg-listing>"#;
        let l = listing(x, false);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].body, "a & 'b' = <ok>");
        assert!(l[0].unread && l[0].time > 0 && l[0].who == "Sam");
        assert_eq!(threads(&l).len(), 2);
    }

    #[test]
    fn message_length_counts_the_wrapper() {
        let b = bmessage("+1555", "h\u{e9}y");
        assert!(b.contains("LENGTH:26\r\n"), "{b}");
        assert!(!bmessage("1\r\nTEL:2", "x").contains("TEL:1\r\n"));
        assert_eq!(b.matches("BEGIN:VCARD").count(), 2);
        assert!(b.find("TEL:\r\n") < b.find("BEGIN:BENV"));
        assert!(bmessage("a@b.ca", "x").contains("\r\nEMAIL:a@b.ca\r\n"));
    }

    #[test]
    fn numbers_get_their_country_code() {
        for (a, b) in [("(416) 555-0199", "+14165550199"), ("1 416 555 0199", "+14165550199"), ("+44 7700 900123", "+447700900123"), ("72345", "72345"), ("0612345678", "0612345678")] {
            assert_eq!(dialable(a), b);
        }
    }

    #[test]
    fn contacts() {
        let c = vcards("BEGIN:VCARD\r\nFN:Bob\\, Jr\r\nitem1.TEL;TYPE=CELL:+1 555\r\nTEL:2\r\nEND:VCARD\r\n");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].name, "Bob, Jr");
    }
}
