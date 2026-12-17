use std::{collections::VecDeque, sync::Mutex};
use windows::{
    core::{h, w, IInspectable, Interface, Result, HSTRING},
    Data::Xml::Dom::XmlDocument,
    Foundation::{IPropertyValue, TypedEventHandler},
    UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager},
};

const APP: &HSTRING = h!("Orbit.PhoneLink");

#[derive(Default)]
pub struct Toast {
    pub tag: String,
    pub title: String,
    pub body: String,
    pub source: String,
    /// (argument, label, takes typed text)
    pub actions: Vec<(String, String, bool)>,
    pub call: bool,
}

/// Button clicks only arrive while the toast object is alive.
static ALIVE: Mutex<VecDeque<(String, ToastNotification)>> = Mutex::new(VecDeque::new());

/// Gives toasts our name and icon without an installer package.
pub fn register() {
    let icon = crate::config::dir().join("orbit.png");
    let _ = std::fs::write(&icon, include_bytes!("../../assets/orbit.png"));
    let key = w!(r"Software\Classes\AppUserModelId\Orbit.PhoneLink");
    super::reg_set(key, w!("DisplayName"), "Orbit");
    super::reg_set(key, w!("IconUri"), &icon.to_string_lossy());
}

fn esc(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(1000)
        .map(|c| match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            '\'' => "&apos;".into(),
            c => c.to_string(),
        })
        .collect()
}

fn xml(t: &Toast) -> String {
    let mut inputs = String::new();
    let mut buttons = String::new();
    for (arg, label, reply) in &t.actions {
        let (arg, label) = (esc(arg), esc(label));
        if *reply {
            inputs += &format!(r#"<input id="r{arg}" type="text" placeHolderContent="{label}"/>"#);
            buttons += &format!(r#"<action content="{label}" arguments="{arg}" hint-inputId="r{arg}"/>"#);
        } else {
            buttons += &format!(r#"<action content="{label}" arguments="{arg}"/>"#);
        }
    }
    let source = if t.source.is_empty() { String::new() } else { format!(r#"<text placement="attribution">{}</text>"#, esc(&t.source)) };
    format!(
        r#"<toast launch="open"{}><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text>{source}</binding></visual><actions>{inputs}{buttons}</actions></toast>"#,
        if t.call { r#" scenario="incomingCall""# } else { "" },
        esc(&t.title),
        esc(&t.body),
    )
}

/// `on` gets the button's argument ("open" for the body) and any typed text.
pub fn show(t: Toast, on: impl Fn(String, String) + Send + 'static) {
    let go = || -> Result<()> {
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml(&t)))?;
        let n = ToastNotification::CreateToastNotification(&doc)?;
        n.SetTag(&HSTRING::from(&t.tag))?;
        n.SetGroup(h!("orbit"))?;
        let tag = t.tag.clone();
        n.Activated(&TypedEventHandler::new(move |_, e: windows::core::Ref<'_, IInspectable>| {
            let a: ToastActivatedEventArgs = e.ok()?.cast()?;
            let arg = a.Arguments()?.to_string();
            let reply = a
                .UserInput()
                .and_then(|m| m.Lookup(&HSTRING::from(format!("r{arg}"))))
                .and_then(|v| v.cast::<IPropertyValue>())
                .and_then(|v| v.GetString())
                .map(|s| s.to_string())
                .unwrap_or_default();
            on(arg, reply);
            Ok(())
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(APP)?.Show(&n)?;
        let mut alive = ALIVE.lock().unwrap();
        alive.retain(|(x, _)| *x != tag);
        alive.push_back((tag, n));
        while alive.len() > 60 {
            alive.pop_front();
        }
        Ok(())
    };
    let _ = go();
}

pub fn remove(tag: &str) {
    let before = {
        let mut alive = ALIVE.lock().unwrap();
        let n = alive.len();
        alive.retain(|(x, _)| x != tag);
        n != alive.len()
    };
    if before {
        let _ = ToastNotificationManager::History().and_then(|x| x.RemoveGroupedTagWithId(&HSTRING::from(tag), h!("orbit"), APP));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_text_cannot_break_out_of_the_xml() {
        let x = xml(&Toast { title: "</text><action arguments=\"x\"/>".into(), actions: vec![("0".into(), "A\"b".into(), true)], ..Default::default() });
        assert!(x.contains("&lt;/text&gt;") && x.contains("A&quot;b"));
        assert_eq!(x.matches("<action ").count(), 1);
    }
}
