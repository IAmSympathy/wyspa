//! What a notification holds besides its texts: its picture, its buttons and
//! its lists to choose from. What Windows lets apps read of a notification
//! doesn't say, so this is read in the notification itself (`silent`).

use windows::Data::Xml::Dom::{XmlDocument, XmlElement};
use windows::core::{HSTRING, Interface};

/// The picture an app put in its notification.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Picture {
    /// A file or an address, as `resolve` leaves it.
    pub src: String,
    /// The app asks for it in a circle (a person's face).
    pub round: bool,
}

/// A list to pick one thing from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Choice {
    pub id: String,
    pub title: String,
    /// (id, what it shows)
    pub options: Vec<(String, String)>,
    pub default: usize,
}

/// What a button does, or a click on the notification itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Does {
    /// Tells the app, through the activator it registered.
    Activate(String),
    /// Opens an address (`https:`, `ms-settings:`, an app's own...).
    Launch(String),
    /// Opens the app: all that can be done for one without an activator.
    #[default]
    Open,
    Dismiss,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Button {
    pub label: String,
    pub does: Does,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Toast {
    /// What a click on it does: the mail or the chat it is about, when the
    /// app said how to get there.
    pub click: Does,
    pub picture: Option<Picture>,
    pub choices: Vec<Choice>,
    pub buttons: Vec<Button>,
}

/// Windows shows no more than five of each.
const MOST: usize = 5;

impl Toast {
    /// Whether it has something to press.
    pub fn has_controls(&self) -> bool {
        !self.buttons.is_empty()
    }
}

/// An address Windows would open for a button: with a scheme of its own (not
/// a drive's letter), and never a file.
pub fn launchable(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once(':') else { return false };
    scheme.len() > 1
        && !rest.is_empty()
        && !scheme.eq_ignore_ascii_case("file")
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
}

/// The elements named `tag` under `doc`, in order.
fn elements(doc: &XmlDocument, tag: &str) -> windows::core::Result<Vec<XmlElement>> {
    let list = doc.GetElementsByTagName(&HSTRING::from(tag))?;
    let mut out = Vec::new();
    for i in 0..list.Length()? {
        if let Ok(e) = list.Item(i)?.cast::<XmlElement>() {
            out.push(e);
        }
    }
    Ok(out)
}

fn attr(e: &XmlElement, name: &str) -> String {
    e.GetAttribute(&HSTRING::from(name)).map(|s| s.to_string_lossy()).unwrap_or_default()
}

/// `activator`: the app can be told which button was pressed.
pub fn parse(xml: &str, activator: bool) -> Toast {
    read(xml, activator).unwrap_or_default()
}

fn read(xml: &str, activator: bool) -> windows::core::Result<Toast> {
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml.trim_start_matches('\u{FEFF}').trim_end_matches('\0')))?;
    let mut toast = Toast::default();

    if let Ok(root) = doc.DocumentElement() {
        let launch = attr(&root, "launch");
        toast.click = if attr(&root, "activationType").eq_ignore_ascii_case("protocol") {
            if launchable(&launch) { Does::Launch(launch) } else { Does::Open }
        } else if activator {
            Does::Activate(launch)
        } else {
            Does::Open
        };
    }

    // The sender's own picture before a picture of what it is about.
    let images = elements(&doc, "image")?;
    let placed = |p: &str| images.iter().find(|i| attr(i, "placement").eq_ignore_ascii_case(p) && !attr(i, "src").is_empty());
    let image = placed("appLogoOverride").or_else(|| placed("")).or_else(|| placed("hero"));
    toast.picture = image.map(|i| Picture { src: attr(i, "src"), round: attr(i, "hint-crop").eq_ignore_ascii_case("circle") });

    let mut written = Vec::new();
    for input in elements(&doc, "input")? {
        let id = attr(&input, "id");
        if !attr(&input, "type").eq_ignore_ascii_case("selection") {
            written.push(id);
            continue;
        }
        let found = input.GetElementsByTagName(&HSTRING::from("selection"))?;
        let mut options = Vec::new();
        for i in 0..found.Length()?.min(MOST as u32) {
            if let Ok(e) = found.Item(i)?.cast::<XmlElement>() {
                options.push((attr(&e, "id"), attr(&e, "content")));
            }
        }
        if !options.is_empty() && toast.choices.len() < MOST {
            let chosen = attr(&input, "defaultInput");
            let default = options.iter().position(|(id, _)| *id == chosen).unwrap_or(0);
            toast.choices.push(Choice { id, title: attr(&input, "title"), options, default });
        }
    }

    for action in elements(&doc, "action")? {
        // A button that sends what was written needs a box to write in.
        if attr(&action, "placement").eq_ignore_ascii_case("contextMenu") || written.contains(&attr(&action, "hint-inputId")) {
            continue;
        }
        let (label, args) = (attr(&action, "content"), attr(&action, "arguments"));
        let kind = attr(&action, "activationType").to_ascii_lowercase();
        let does = match kind.as_str() {
            "protocol" => launchable(&args).then(|| Does::Launch(args.clone())),
            // Snoozing is Windows' own; only it can do that.
            "system" => (args == "dismiss").then_some(Does::Dismiss),
            _ if activator => Some(Does::Activate(args.clone())),
            "background" => None,
            _ => Some(Does::Open),
        };
        // (no words: Windows would put its own, which the × beside says already)
        if let Some(does) = does.filter(|_| !label.is_empty() && toast.buttons.len() < MOST) {
            toast.buttons.push(Button { label, does });
        }
    }
    // A list is only there for a button to send.
    if !toast.buttons.iter().any(|b| matches!(b.does, Does::Activate(_))) {
        toast.choices.clear();
    }
    Ok(toast)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toast(inner: &str, activator: bool) -> Toast {
        parse(&format!("<toast><visual><binding template=\"ToastGeneric\"><text>Hi</text>{inner}"), activator)
    }

    #[test]
    fn the_senders_picture_comes_before_the_others() {
        let t = toast("<image src=\"file:///c:/a.png\"/><image placement=\"appLogoOverride\" hint-crop=\"circle\" src=\"file:///c:/me.png\"/></binding></visual></toast>", false);
        assert_eq!(t.picture, Some(Picture { src: "file:///c:/me.png".into(), round: true }));
        let t = toast("<image placement=\"hero\" src=\"C:\\h.png\"/></binding></visual></toast>", false);
        assert_eq!(t.picture, Some(Picture { src: "C:\\h.png".into(), round: false }));
        assert_eq!(toast("</binding></visual></toast>", false), Toast::default());
    }

    #[test]
    fn buttons_do_what_can_be_done_for_them() {
        let actions = "</binding></visual><actions>\
            <action content=\"Read\" arguments=\"read\" activationType=\"background\"/>\
            <action content=\"Show\" arguments=\"show\"/>\
            <action content=\"Site\" arguments=\"https://example.com/?a=1&amp;b=2\" activationType=\"protocol\"/>\
            <action content=\"Run\" arguments=\"C:\\x.exe\" activationType=\"protocol\"/>\
            <action content=\"\" arguments=\"dismiss\" activationType=\"system\"/>\
            <action content=\"Menu\" arguments=\"m\" placement=\"contextMenu\"/></actions></toast>";
        let does = |activator| toast(actions, activator).buttons.into_iter().map(|b| b.does).collect::<Vec<_>>();
        let site = Does::Launch("https://example.com/?a=1&b=2".into());
        assert_eq!(does(true), [Does::Activate("read".into()), Does::Activate("show".into()), site.clone()]);
        assert_eq!(does(false), [Does::Open, site]);
    }

    #[test]
    fn a_click_goes_where_the_app_said() {
        let click = |root: &str, activator| parse(&format!("<toast {root}><visual/></toast>"), activator).click;
        assert_eq!(click("launch=\"mail=42\"", true), Does::Activate("mail=42".into()));
        assert_eq!(click("launch=\"mail=42\"", false), Does::Open);
        assert_eq!(click("launch=\"https://a.b/42\" activationType=\"protocol\"", false), Does::Launch("https://a.b/42".into()));
        assert_eq!(click("launch=\"C:\\x.exe\" activationType=\"protocol\"", true), Does::Open);
    }

    #[test]
    fn lists_are_read_and_a_reply_box_is_left_out() {
        let t = toast(
            "</binding></visual><actions>\
             <input id=\"when\" type=\"selection\" defaultInput=\"2\"><selection id=\"1\" content=\"5 minutes\"/><selection id=\"2\" content=\"1 hour\"/></input>\
             <input id=\"reply\" type=\"text\"/>\
             <action content=\"Send\" arguments=\"send\" hint-inputId=\"reply\"/>\
             <action content=\"OK\" arguments=\"ok\"/></actions></toast>",
            true,
        );
        assert_eq!(t.buttons.len(), 1);
        assert_eq!((t.choices[0].id.as_str(), t.choices[0].default, t.choices[0].options.len()), ("when", 1, 2));
    }

    #[test]
    fn only_addresses_are_launched() {
        assert!(launchable("https://a.b") && launchable("ms-settings:sound"));
        for no in ["", "C:\\x.exe", "file:///c:/x.exe", "snooze", "1x:y", "a b:c"] {
            assert!(!launchable(no), "{no}");
        }
    }
}
