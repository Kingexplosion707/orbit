//! Keeps the iPhone's texts and contacts on this PC. Bluetooth only lists the
//! latest messages, so this is what makes older ones last, and what is shown
//! while the phone is away. The files stay in the user's own profile folder.
use super::messages::{dialable, threads};
use crate::config;
use orbit_link::{sha256_hex, Contact, Msg, Text};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{LazyLock, Mutex},
};

const MOST: usize = 30_000;
/// A text told of twice, by Bluetooth and by the app or this PC's own send,
/// carries two times that can be minutes apart.
const SAME: i64 = 10 * 60_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub who: String,
    pub address: String,
    pub body: String,
    pub time: i64,
    pub me: bool,
    pub unread: bool,
    /// Not from the phone's own list: what we sent, or what the app saw.
    pub local: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Book {
    pub texts: Vec<Entry>,
    pub contacts: Vec<Contact>,
}

static BOOKS: LazyLock<Mutex<HashMap<String, Book>>> = LazyLock::new(Default::default);

fn file(dev: &str) -> PathBuf {
    config::dir().join("phones").join(format!("{}.json", &sha256_hex(dev.as_bytes())[..24]))
}

/// Runs `f` on a phone's book and saves it if `f` says it changed.
fn with<T>(dev: &str, f: impl FnOnce(&mut Book) -> (bool, T)) -> T {
    let mut all = BOOKS.lock().unwrap();
    let book = all.entry(dev.into()).or_insert_with(|| std::fs::read(file(dev)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default());
    let (changed, out) = f(book);
    if changed {
        let p = file(dev);
        let tmp = p.with_extension("tmp");
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        if serde_json::to_vec(book).is_ok_and(|b| std::fs::write(&tmp, b).is_ok()) {
            let _ = std::fs::rename(tmp, p);
        }
    }
    out
}

impl Book {
    /// True when something is new.
    pub fn merge(&mut self, new: Vec<Entry>) -> bool {
        let before = self.texts.clone();
        for e in new {
            let same = |o: &Entry| {
                let apart = (o.time - e.time).abs();
                o.me == e.me && o.address == e.address && o.body == e.body && apart <= if o.local != e.local { SAME } else { 0 }
            };
            match self.texts.iter_mut().find(|o| same(o)) {
                // The phone's own record wins over ours.
                Some(o) if o.local || !e.local => *o = e,
                Some(_) => {}
                None => self.texts.push(e),
            }
        }
        self.texts.sort_by_key(|e| e.time);
        let extra = self.texts.len().saturating_sub(MOST);
        self.texts.drain(..extra);
        self.texts != before
    }

    /// The conversation a name or number belongs to.
    fn address(&self, from: &str) -> String {
        let want = dialable(from);
        let hit = |e: &&Entry| e.who.eq_ignore_ascii_case(from) || (want.len() > 4 && dialable(&e.address) == want);
        let known = self.texts.iter().rev().find(hit).map(|e| e.address.clone());
        let listed = || self.contacts.iter().find(|c| c.name.eq_ignore_ascii_case(from)).map(|c| dialable(&c.number));
        known.or_else(listed).unwrap_or_else(|| from.into())
    }

    pub fn answer(&self, m: &Msg) -> Option<Msg> {
        Some(match m {
            Msg::GetThreads => Msg::Threads { items: threads(&self.texts) },
            Msg::GetTexts { thread } => {
                let of = self.texts.iter().filter(|e| e.address == *thread);
                Msg::Texts { thread: thread.clone(), items: of.map(|e| Text { id: e.time.to_string(), me: e.me, body: e.body.clone(), time: e.time }).collect() }
            }
            Msg::GetContacts => Msg::Contacts { items: self.contacts.clone() },
            _ => return None,
        })
    }
}

pub fn merge(dev: &str, new: Vec<Entry>) {
    with(dev, |b| (b.merge(new), ()));
}

pub fn recall(dev: &str, m: &Msg) -> Option<Msg> {
    with(dev, |b| (false, b.answer(m)))
}

pub fn contacts(dev: &str, items: &[Contact]) {
    with(dev, |b| {
        let new = !items.is_empty() && b.contacts != items;
        if new {
            b.contacts = items.to_vec();
        }
        (new, ())
    });
}

/// A text the app saw arrive.
pub fn arrived(dev: &str, from: &str, body: &str, time: i64) {
    with(dev, |b| {
        let address = b.address(from);
        let who = if address == from { String::new() } else { from.into() };
        (b.merge(vec![Entry { who, address, body: body.into(), time, unread: true, local: true, me: false }]), ())
    });
}

pub fn forget(dev: &str) {
    BOOKS.lock().unwrap().remove(dev);
    let _ = std::fs::remove_file(file(dev));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(address: &str, body: &str, time: i64, local: bool) -> Entry {
        Entry { address: address.into(), who: "Sam".into(), body: body.into(), time, local, ..Default::default() }
    }

    #[test]
    fn old_texts_stay_and_none_show_twice() {
        let mut b = Book::default();
        assert!(b.merge(vec![e("+14165550199", "old", 1_000, false), e("+14165550199", "hey", 2_000, false)]));
        assert!(!b.merge(vec![e("+14165550199", "hey", 2_000, false)]), "nothing new");
        assert_eq!(b.texts.len(), 2);
        // Seen by the app first, then listed by the phone a little later.
        b.merge(vec![e("+14165550199", "new", 900_000, true)]);
        b.merge(vec![e("+14165550199", "new", 905_000, false)]);
        assert_eq!(b.texts.len(), 3);
        assert!(!b.texts[2].local);
        // The same word really sent twice.
        b.merge(vec![e("+14165550199", "new", 950_000, false)]);
        assert_eq!(b.texts.len(), 4);
    }

    #[test]
    fn a_name_or_number_finds_its_conversation() {
        let mut b = Book::default();
        b.merge(vec![e("+14165550199", "x", 1, false)]);
        b.contacts = vec![Contact { name: "Kim".into(), number: "(647) 555-0100".into(), ..Default::default() }];
        assert_eq!(b.address("sam"), "+14165550199");
        assert_eq!(b.address("416 555 0199"), "+14165550199");
        assert_eq!(b.address("Kim"), "+16475550100");
        assert_eq!(b.address("a@b.ca"), "a@b.ca");
    }
}
