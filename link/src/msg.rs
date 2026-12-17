use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Action {
    pub title: String,
    /// Takes typed text.
    #[serde(default)]
    pub reply: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Notif {
    pub key: String,
    pub app: String,
    pub pkg: String,
    pub title: String,
    pub text: String,
    pub time: i64,
    pub actions: Vec<Action>,
    /// Already on the phone when we connected, or a quiet update: no toast.
    pub silent: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Thread {
    pub id: String,
    pub name: String,
    pub address: String,
    pub snippet: String,
    pub time: i64,
    pub unread: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Text {
    pub id: String,
    pub me: bool,
    pub body: String,
    pub time: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Contact {
    pub name: String,
    pub number: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    /// The phone's own id, when it can be edited from here.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CallEntry {
    pub name: String,
    pub number: String,
    pub time: i64,
    pub secs: i64,
    /// in, out, missed
    pub kind: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Photo {
    pub id: String,
    pub name: String,
    pub time: i64,
    /// Seconds, for a video.
    #[serde(skip_serializing_if = "is_zero")]
    pub secs: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// One entry of a folder on the PC.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Item {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub size: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Media {
    pub title: String,
    pub artist: String,
    pub app: String,
    pub playing: bool,
}

/// Everything that crosses the link, in either direction.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t")]
pub enum Msg {
    // Handshake
    Hello { id: String, name: String, model: String, #[serde(default)] token: String, #[serde(default)] pair: String,
        /// Empty for the app itself, "screen" for its screen sender.
        #[serde(default)] role: String },
    Welcome { pc: String, token: String },
    Denied { reason: String },

    // Phone to PC
    Status { battery: i32, charging: bool },
    Notif(Notif),
    NotifGone { key: String },
    Threads { items: Vec<Thread> },
    Texts { thread: String, items: Vec<Text> },
    TextsChanged,
    Contacts { items: Vec<Contact> },
    /// state: ringing, active, idle
    Call { state: String, #[serde(default)] number: String, #[serde(default)] name: String },
    Calls { items: Vec<CallEntry> },
    Media { now: Option<Media> },
    Photos { items: Vec<Photo>, offset: u32 },
    Thumb { id: String, jpg: String },
    Error { text: String },
    /// A text the phone saw arrive, for when Bluetooth is off.
    TextIn { from: String, body: String, time: i64 },
    /// The phone's camera or screen started or stopped.
    Video { stream: u8, on: bool },
    /// Folders on the PC. An empty path asks for the starting places.
    Ls { path: String },
    Fetch { path: String },

    // PC to phone
    Act { key: String, index: u32, #[serde(default)] reply: String },
    Dismiss { key: String },
    GetThreads,
    GetTexts { thread: String },
    SendText { address: String, body: String },
    GetContacts,
    GetCalls,
    Dial { number: String },
    Answer,
    Hangup,
    /// play, next, prev
    MediaCmd { cmd: String },
    GetPhotos { offset: u32 },
    GetThumb { id: String },
    GetPhoto { id: String },
    Ring { on: bool },
    Dir { path: String, items: Vec<Item> },
    /// An empty id makes a new contact.
    SaveContact { contact: Contact },
    Camera { on: bool, front: bool },

    // Both ways
    Clip { text: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_is_stable_for_the_kotlin_side() {
        let m = Msg::Notif(Notif { key: "k".into(), ..Default::default() });
        let s = serde_json::to_string(&m).unwrap();
        assert!(s.contains("\"t\":\"Notif\"") && s.contains("\"key\":\"k\""), "{s}");
        let m: Msg = serde_json::from_str(r#"{"t":"Notif","key":"a","actions":[{"title":"Reply","reply":true}]}"#).unwrap();
        assert!(matches!(m, Msg::Notif(n) if n.actions[0].reply));
        assert_eq!(serde_json::to_string(&Msg::GetThreads).unwrap(), r#"{"t":"GetThreads"}"#);
    }
}
