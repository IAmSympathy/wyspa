//! Which website a browser's music comes from. Windows' media controls only say "the browser" and a title, so while a browser plays, its
//! tabs are read (their names, and the address of the one in front) through Windows' accessibility interface. Firefox and its kin tell
//! the title and the address of every open page there, also of one whose tab is hidden (Zen's compact mode and its other spaces).
//! Nothing of it is kept on disk or sent anywhere, and what is in the web pages themselves is never read.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement, IUIAutomationTreeWalker, UIA_ClassNamePropertyId, UIA_ComboBoxControlTypeId,
    UIA_ControlTypePropertyId, UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_HasKeyboardFocusPropertyId, UIA_NamePropertyId,
    UIA_SelectionItemIsSelectedPropertyId, UIA_TabItemControlTypeId, UIA_ValueValuePropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};
use windows::core::{BSTR, HSTRING, PCWSTR, Result};

use super::mozilla;
use crate::config::MusicCfg;
use crate::events::{AppEvent, EventSender};
use crate::log;

/// The websites that play music: the name in their tabs' titles, their host (one that ends with a dot stands for every country's), and
/// whether their tabs don't say which song plays.
pub const SITES: [(&str, &str, bool); 16] = [
    ("YouTube Music", "music.youtube.com", false),
    ("YouTube", "youtube.com", false),
    ("Spotify", "open.spotify.com", false),
    ("Apple Music", "music.apple.com", true),
    ("SoundCloud", "soundcloud.com", false),
    ("TIDAL", "tidal.com", false),
    ("Deezer", "deezer.com", false),
    ("Amazon Music", "music.amazon.", true),
    ("Bandcamp", "bandcamp.com", false),
    ("Qobuz", "qobuz.com", true),
    ("Mixcloud", "mixcloud.com", false),
    ("Audiomack", "audiomack.com", false),
    ("Pandora", "pandora.com", true),
    ("Audius", "audius.co", false),
    ("JioSaavn", "jiosaavn.com", false),
    ("TuneIn", "tunein.com", true),
];

/// Websites with films: while one is open, a song that no tab names is not taken for music.
const FILMS: [(&str, &str); 10] = [
    ("Netflix", "netflix.com"),
    ("TikTok", "tiktok.com"),
    ("Twitch", "twitch.tv"),
    ("Prime Video", "primevideo.com"),
    ("Disney+", "disneyplus.com"),
    ("HBO Max", "hbomax.com"),
    ("Max", "max.com"),
    ("Hulu", "hulu.com"),
    ("Instagram", "instagram.com"),
    ("Facebook", "facebook.com"),
];

/// The user's own at most.
pub const MOST: usize = 24;

/// A website looked for in the tabs.
#[derive(Clone, Debug, PartialEq)]
struct Rule {
    name: String,
    host: String,
    /// Its tabs may not name the song.
    quiet: bool,
    on: bool,
}

fn rules(cfg: &MusicCfg) -> Vec<Rule> {
    let own = cfg.sites.iter().map(|h| Rule { name: name_of(h), host: h.clone(), quiet: true, on: true });
    SITES.iter().map(|(name, host, quiet)| Rule { name: (*name).into(), host: (*host).into(), quiet: *quiet, on: is_on(cfg, host) }).chain(own).collect()
}

/// Whether the closed island shows what this built-in website plays.
pub fn is_on(cfg: &MusicCfg, host: &str) -> bool {
    !cfg.sites_off.iter().any(|h| h == host)
}

/// `music.sites_off` after turning a built-in website on or off.
pub fn off_after(cfg: &MusicCfg, host: &str, on: bool) -> Vec<String> {
    let rest = cfg.sites_off.iter().filter(|h| *h != host).cloned();
    if on { rest.collect() } else { rest.chain([host.to_string()]).collect() }
}

/// A short name for one of the user's own: "radio.example.com" is "Example"; an address in numbers stays as it is.
pub fn name_of(host: &str) -> String {
    let bare = host.split(':').next().unwrap_or(host);
    let labels: Vec<&str> = bare.split('.').collect();
    if labels.len() < 2 || bare.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return host.to_string();
    }
    let mut c = labels[labels.len() - 2].chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The host (with its port) of a link, or of what a browser's address bar shows of one. None for words and for a browser's own pages.
pub fn host_of(text: &str) -> Option<String> {
    let t = text.trim();
    let rest = match t.split_once("://") {
        Some((s, rest)) if s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https") => rest,
        Some(_) => return None,
        None => t,
    };
    let host = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let (name, port) = host.split_once(':').map_or((host.as_str(), None), |(n, p)| (n, Some(p)));
    let named = name.contains('.') || name == "localhost" || port.is_some();
    let clean = !name.is_empty() && !name.starts_with('.') && !name.ends_with('.') && name.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '-');
    let port_ok = port.is_none_or(|p| !p.is_empty() && p.parse::<u16>().is_ok());
    (named && clean && port_ok).then_some(host)
}

/// What a pasted link does to the lists.
#[derive(Debug, PartialEq)]
pub enum Paste {
    /// `music.sites` with it.
    Own(Vec<String>),
    /// A built-in one, turned on again: `music.sites_off` without it.
    On(Vec<String>),
    There,
    Full,
    NotALink,
}

pub fn paste(cfg: &MusicCfg, text: &str) -> Paste {
    let Some(host) = host_of(text.trim().trim_matches('"')) else { return Paste::NotALink };
    if let Some((_, h, _)) = SITES.iter().filter(|(_, h, _)| fits(h, &host)).max_by_key(|(_, h, _)| h.len()) {
        return if is_on(cfg, h) { Paste::There } else { Paste::On(off_after(cfg, h, true)) };
    }
    if cfg.sites.iter().any(|s| fits(s, &host)) {
        return Paste::There;
    }
    if cfg.sites.len() >= MOST {
        return Paste::Full;
    }
    Paste::Own(cfg.sites.iter().cloned().chain([host]).collect())
}

/// Whether `host` is the website `rule` or a part of it.
fn fits(rule: &str, host: &str) -> bool {
    if rule.ends_with('.') {
        return host.starts_with(rule);
    }
    let host = if rule.contains(':') { host } else { host.split(':').next().unwrap_or(host) };
    host == rule || host.strip_suffix(rule).is_some_and(|h| h.ends_with('.'))
}

/// A browser's tab, or a window of it without any (a website installed as an app).
#[derive(Clone, Debug, Default, PartialEq)]
struct Tab {
    id: Vec<i32>,
    name: String,
    /// The website in it, when it is or was the one in front.
    host: Option<String>,
}

/// What a tab holds.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Holds<'a> {
    Site(&'a Rule),
    Other,
    Unknown,
}

/// Small letters, single spaces, none of the marks browsers put in between.
fn fold(s: &str) -> String {
    let clean: String = s.chars().filter(|c| !matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')).collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Whether a tab of this name is the one that plays `title`. A very short title has to stand at its beginning.
fn names(tab: &str, title: &str) -> bool {
    let (tab, title) = (fold(tab), fold(title));
    if title.is_empty() {
        return false;
    }
    if title.chars().count() >= 4 {
        return tab.contains(&title);
    }
    // ("(3) " new messages, "▶ " plays)
    let start = tab.trim_start_matches(|c: char| !c.is_alphanumeric() || c.is_ascii_digit() && tab.starts_with('('));
    [tab.as_str(), start].iter().any(|t| t.strip_prefix(title.as_str()).is_some_and(|r| !r.starts_with(char::is_alphanumeric)))
}

fn holds<'a>(tab: &Tab, title: &str, artist: &str, rules: &'a [Rule]) -> Holds<'a> {
    if let Some(host) = &tab.host {
        return rules.iter().filter(|r| fits(&r.host, host)).max_by_key(|r| r.host.len()).map_or(Holds::Other, Holds::Site);
    }
    // Not seen in front yet: websites put their name at the end of their tabs' titles.
    let (name, title, artist) = (fold(&tab.name), fold(title), fold(artist));
    let rest = name.replacen(&title, " ", 1);
    let parts: Vec<&str> = rest.split(" - ").flat_map(|p| p.split(['|', '–', '—', '•', '·'])).map(str::trim).collect();
    let said = |r: &Rule| {
        let n = r.name.to_lowercase();
        parts.iter().any(|p| *p == n || p.strip_suffix(n.as_str()).is_some_and(|before| before.ends_with(' ')))
    };
    if let Some(r) = rules.iter().filter(|r| said(r)).max_by_key(|r| r.name.len()) {
        return Holds::Site(r);
    }
    // (Spotify's say the song and the artist, and nothing else)
    if !artist.is_empty() && name.starts_with(&format!("{title} • {artist}")) {
        return rules.iter().find(|r| r.host == "open.spotify.com").map_or(Holds::Unknown, Holds::Site);
    }
    Holds::Unknown
}

/// Whether what plays is music from one of the websites; None: not known.
fn verdict(title: &str, artist: &str, tabs: &[Tab], rules: &[Rule]) -> Option<bool> {
    let on = |h: &Holds| matches!(h, Holds::Site(r) if r.on);
    let named: Vec<Holds> = tabs.iter().filter(|t| names(&t.name, title)).map(|t| holds(t, title, artist, rules)).collect();
    if named.iter().any(on) {
        return Some(true);
    }
    if named.iter().any(|h| *h != Holds::Unknown) {
        return Some(false);
    }
    // No tab names it. Some websites' don't: one of those being open says enough, if its address was seen.
    let film = |t: &Tab| match (&t.host, holds(t, title, artist, rules)) {
        (_, Holds::Site(_)) => false,
        (Some(host), _) => FILMS.iter().any(|(_, h)| fits(h, host)),
        (None, _) => fold(&t.name).split(['|', '–', '—', '•', '·', '-']).any(|p| FILMS.iter().any(|(n, _)| p.trim() == n.to_lowercase())),
    };
    let quiet = named.is_empty() && !tabs.iter().any(film) && tabs.iter().any(|t| t.host.is_some() && matches!(holds(t, title, artist, rules), Holds::Site(r) if r.on && r.quiet));
    quiet.then_some(true)
}

/// A website installed as an app may have its host as the player's name.
pub fn is_site_app(app_id: &str, cfg: &MusicCfg) -> bool {
    let id = app_id.to_lowercase();
    rules(cfg).iter().filter(|r| id.starts_with(&r.host)).max_by_key(|r| r.host.len()).is_some_and(|r| r.on)
}

/// Browsers beyond the well-known ones; Firefox and its kin give a hash of where they are installed.
pub fn is_browser(app_id: &str) -> bool {
    const MORE: [&str; 9] = ["chromium", "thorium", "librewolf", "waterfox", "floorp", "zen", "arc", "comet", "helium"];
    let id = app_id.to_lowercase();
    super::panel::is_browser(app_id) || mozilla::is_hash(app_id) || id.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| MORE.contains(&t))
}

// --- Reading the tabs ---------------------------------------------------

/// How long a browser may take to answer.
const ANSWER_MS: u32 = 1_000;
/// So many parts of a window are looked at, and so deep: its tabs are near the top.
const MOST_PARTS: usize = 4_000;
const DEEPEST: usize = 20;

struct Reader {
    walker: IUIAutomationTreeWalker,
    cache: IUIAutomationCacheRequest,
    uia: IUIAutomation2,
    /// The websites seen in tabs while they were in front.
    seen: HashMap<Vec<i32>, String>,
}

#[derive(Default)]
struct Window {
    tabs: Vec<(Tab, bool)>,
    /// Firefox's open pages: their titles and websites.
    pages: Vec<Tab>,
    address: Option<String>,
    parts: usize,
}

impl Reader {
    fn new() -> Result<Reader> {
        unsafe {
            let uia: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            uia.SetConnectionTimeout(ANSWER_MS)?;
            uia.SetTransactionTimeout(ANSWER_MS)?;
            let cache = uia.CreateCacheRequest()?;
            for p in [UIA_NamePropertyId, UIA_ControlTypePropertyId, UIA_ClassNamePropertyId, UIA_SelectionItemIsSelectedPropertyId, UIA_ValueValuePropertyId, UIA_HasKeyboardFocusPropertyId] {
                cache.AddProperty(p)?;
            }
            Ok(Reader { walker: uia.ControlViewWalker()?, cache, uia, seen: HashMap::new() })
        }
    }

    fn tabs(&mut self, app_id: &str) -> Vec<Tab> {
        let mut out = Vec::new();
        for (hwnd, title) in windows_of(app_id) {
            let mut w = Window::default();
            if let Ok(root) = unsafe { self.uia.ElementFromHandleBuildCache(hwnd, &self.cache) } {
                self.walk(&root, 0, &mut w);
            }
            out.append(&mut w.pages);
            if w.tabs.is_empty() {
                out.push(Tab { id: Vec::new(), name: title, host: w.address });
                continue;
            }
            for (mut tab, front) in w.tabs {
                if let (true, Some(host)) = (front, &w.address) {
                    self.seen.insert(tab.id.clone(), host.clone());
                }
                tab.host = self.seen.get(&tab.id).cloned();
                out.push(tab);
            }
        }
        self.seen.retain(|id, _| out.iter().any(|t| t.id == *id));
        out
    }

    fn walk(&self, el: &IUIAutomationElement, depth: usize, w: &mut Window) {
        w.parts += 1;
        if w.parts > MOST_PARTS || depth > DEEPEST {
            return;
        }
        unsafe {
            let kind = el.CachedControlType().unwrap_or_default();
            // The web page itself is never read, only what it is called and where it is from.
            if kind == UIA_DocumentControlTypeId && depth > 0 {
                let value = el.GetCachedPropertyValue(UIA_ValueValuePropertyId).ok().and_then(|v| BSTR::try_from(&v).ok());
                w.pages.extend(page(&words(&el.CachedName().unwrap_or_default()), &value.map(|v| words(&v)).unwrap_or_default()));
                return;
            }
            if kind == UIA_DocumentControlTypeId || el.CachedClassName().is_ok_and(|c| words(&c).starts_with("Chrome_RenderWidget")) {
                return;
            }
            if kind == UIA_TabItemControlTypeId {
                let front = el.GetCachedPropertyValue(UIA_SelectionItemIsSelectedPropertyId).is_ok_and(|v| bool::try_from(&v).unwrap_or(false));
                w.tabs.push((Tab { id: self.id(el), name: words(&el.CachedName().unwrap_or_default()), host: None }, front));
                return;
            }
            // (Firefox's address bar is a combo box)
            if kind == UIA_EditControlTypeId || kind == UIA_ComboBoxControlTypeId {
                // The first field that holds an address; not while something is typed into it.
                let typed = el.CachedHasKeyboardFocus().is_ok_and(|b| b.as_bool());
                if w.address.is_none() && !typed {
                    let value = el.GetCachedPropertyValue(UIA_ValueValuePropertyId).ok().and_then(|v| BSTR::try_from(&v).ok());
                    w.address = value.and_then(|v| host_of(&words(&v)));
                }
                return;
            }
            let mut next = self.walker.GetFirstChildElementBuildCache(el, &self.cache).ok();
            while let Some(child) = next {
                self.walk(&child, depth + 1, w);
                if w.parts > MOST_PARTS {
                    return;
                }
                next = self.walker.GetNextSiblingElementBuildCache(&child, &self.cache).ok();
            }
        }
    }

    /// What tells a tab from the others for as long as it is open.
    fn id(&self, el: &IUIAutomationElement) -> Vec<i32> {
        unsafe {
            let Ok(array) = el.GetRuntimeId() else { return Vec::new() };
            let mut at = std::ptr::null_mut();
            let id = match self.uia.IntSafeArrayToNativeArray(array, &mut at) {
                Ok(n) if !at.is_null() => {
                    let id = std::slice::from_raw_parts(at, n.max(0) as usize).to_vec();
                    windows::Win32::System::Com::CoTaskMemFree(Some(at as _));
                    id
                }
                _ => Vec::new(),
            };
            let _ = windows::Win32::System::Ole::SafeArrayDestroy(array);
            id
        }
    }
}

/// A page Firefox tells the title and the address of. (Other browsers' aren't reached: their address bar and tabs are enough.)
fn page(name: &str, address: &str) -> Option<Tab> {
    let host = address.contains("://").then(|| host_of(address)).flatten()?;
    (!name.trim().is_empty()).then(|| Tab { id: Vec::new(), name: name.into(), host: Some(host) })
}

fn words(b: &BSTR) -> String {
    String::from_utf16_lossy(b)
}

/// Edge Dev beside Edge, and the like: they share the program's name, and tell themselves apart in its folder and in the player's name.
fn edition(name: &str) -> &'static str {
    let n = name.to_lowercase();
    let is = |c: &str| ["edge", "chrome", "brave-browser", "brave"].iter().any(|b| n.contains(&format!("{b}{c}")) || n.contains(&format!("{b} {c}")) || n.contains(&format!("{b}-{c}")));
    match () {
        _ if is("dev") => "dev",
        _ if is("beta") => "beta",
        _ if is("sxs") || is("canary") || is("nightly") => "canary",
        _ => "",
    }
}

/// The browser's windows and their titles.
fn windows_of(app_id: &str) -> Vec<(HWND, String)> {
    let mut out = Vec::new();
    let hash = mozilla::is_hash(app_id);
    // Whether a window is of the very browser the hash is of, beside others of Firefox's kin.
    let mut exact = Vec::new();
    for class in ["Chrome_WidgetWin_1", "MozillaWindowClass"] {
        let class_w = HSTRING::from(class);
        let mut last = None;
        while let Ok(h) = unsafe { FindWindowExW(None, last, &class_w, PCWSTR::null()) } {
            if h.is_invalid() || out.len() >= 64 {
                break;
            }
            last = Some(h);
            let mut buf = [0u16; 512];
            let n = unsafe { GetWindowTextW(h, &mut buf) } as usize;
            if n == 0 || !unsafe { IsWindowVisible(h) }.as_bool() {
                continue;
            }
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
            let path = crate::taskmgr::sys::exe_path(pid).unwrap_or_default();
            let exe = path.rsplit(['\\', '/']).next().unwrap_or_default();
            let plays = if hash { class == "MozillaWindowClass" } else { super::ears::plays_as(exe, app_id) && edition(&path) == edition(app_id) };
            if plays {
                out.push((h, String::from_utf16_lossy(&buf[..n])));
                exact.push(hash && mozilla::is_at(&path, app_id));
            }
        }
    }
    if exact.contains(&true) {
        let mut exact = exact.into_iter();
        out.retain(|_| exact.next() == Some(true));
    }
    out
}

// --- Asking for it ------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct Ask {
    app: String,
    title: String,
    artist: String,
    rules: Vec<Rule>,
}

/// A tab's title may change after the song: it is looked at again after these, and then this often while it isn't known.
const AGAIN_MS: [u64; 3] = [250, 700, 1_500];
const LATER_MS: u64 = 15_000;

/// Finds out where a browser's music comes from, on a thread of its own that starts with the first question.
pub struct Sites {
    tx: EventSender,
    ask: Option<Sender<Option<Ask>>>,
    asked: Option<Ask>,
    /// The answer: for which player, and whether it shows. It stays for the next song until that one's is known.
    said: Option<(String, bool)>,
}

impl Sites {
    pub fn new(tx: EventSender) -> Sites {
        Sites { tx, ask: None, asked: None, said: None }
    }

    /// `song`: the player, the title and the artist that play now, when it matters where they come from.
    pub fn follow(&mut self, song: Option<(&str, &str, &str)>, cfg: &MusicCfg) {
        let new = song.map(|(app, title, artist)| Ask { app: app.into(), title: title.into(), artist: artist.into(), rules: rules(cfg) });
        if new == self.asked {
            return;
        }
        // Something else after a pause: the last answer says nothing about it.
        if new.as_ref().is_some_and(|n| self.said.as_ref().is_some_and(|(app, _)| *app != n.app)) {
            self.said = None;
        }
        self.asked = new.clone();
        if self.ask.is_none() {
            if new.is_none() {
                return;
            }
            let (to, asks) = channel();
            let tx = self.tx.clone();
            match std::thread::Builder::new().name("music-sites".into()).spawn(move || look(&asks, &tx)) {
                Ok(_) => self.ask = Some(to),
                Err(e) => return log::debug(&format!("music sites: {e}")),
            }
        }
        if self.ask.as_ref().is_some_and(|a| a.send(new).is_err()) {
            self.ask = None;
        }
    }

    /// Nothing plays any more: what comes next may be from anywhere.
    pub fn forget(&mut self) {
        self.said = None;
    }

    /// Takes an answer; whether it changed something.
    pub fn answer(&mut self, app: &str, title: &str, shows: bool) -> bool {
        if !self.asked.as_ref().is_some_and(|a| a.app == app && a.title == title) {
            return false;
        }
        let new = Some((app.to_string(), shows));
        std::mem::replace(&mut self.said, new.clone()) != new
    }

    pub fn shows(&self, app: &str) -> bool {
        self.said.as_ref().is_some_and(|(a, shows)| a == app && *shows)
    }
}

fn look(asks: &Receiver<Option<Ask>>, tx: &EventSender) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut reader = match Reader::new() {
        Ok(r) => r,
        Err(e) => return log::debug(&format!("music sites: {e}")),
    };
    let (mut now, mut tries): (Option<Ask>, usize) = (None, 0);
    loop {
        let got = match &now {
            None => asks.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(_) => asks.recv_timeout(Duration::from_millis(AGAIN_MS.get(tries - 1).copied().unwrap_or(LATER_MS))),
        };
        match got {
            Ok(a) => {
                now = asks.try_iter().last().unwrap_or(a);
                tries = 0;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let Some(a) = &now else { continue };
        let found = verdict(&a.title, &a.artist, &reader.tabs(&a.app), &a.rules);
        tries += 1;
        if found.is_some() || tries == AGAIN_MS.len() + 1 {
            tx.send(AppEvent::MusicSite { app: a.app.clone(), title: a.title.clone(), shows: found.unwrap_or(false) });
        }
        if found.is_some() {
            now = None;
        }
    }
}

/// For the live test: Zen's window, part by part.
#[cfg(test)]
#[test]
#[ignore = "needs Zen"]
fn live_tree() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let r = Reader::new().unwrap();
    fn show(r: &Reader, el: &IUIAutomationElement, depth: usize, n: &mut usize) {
        *n += 1;
        if *n > 600 {
            return;
        }
        unsafe {
            let kind = el.CachedControlType().unwrap_or_default();
            let front = el.GetCachedPropertyValue(UIA_SelectionItemIsSelectedPropertyId).ok().and_then(|v| bool::try_from(&v).ok());
            let value = el.GetCachedPropertyValue(UIA_ValueValuePropertyId).ok().and_then(|v| BSTR::try_from(&v).ok()).map(|v| words(&v));
            println!("TREE {depth} {}kind {} class {:?} name {:?} value {value:?} front {front:?}", " ".repeat(depth), kind.0, words(&el.CachedClassName().unwrap_or_default()), words(&el.CachedName().unwrap_or_default()));
            if kind == UIA_DocumentControlTypeId && depth > 0 {
                return;
            }
            let mut next = r.walker.GetFirstChildElementBuildCache(el, &r.cache).ok();
            while let Some(child) = next {
                show(r, &child, depth + 1, n);
                next = r.walker.GetNextSiblingElementBuildCache(&child, &r.cache).ok();
            }
        }
    }
    for (h, title) in windows_of("F0DC299D809B9700") {
        println!("TREE window {title:?}");
        if let Ok(root) = unsafe { r.uia.ElementFromHandleBuildCache(h, &r.cache) } {
            show(&r, &root, 0, &mut 0);
        }
    }
}

/// For the live test: what is read of Zen's window, twice, since browsers describe themselves only once asked.
#[cfg(test)]
#[test]
#[ignore = "needs Zen"]
fn live_tabs() {
    let (tx, _rx) = EventSender::new(Default::default());
    let _svc = super::session::MusicService::start(tx);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut r = Reader::new().unwrap();
    let c = MusicCfg::default();
    for _ in 0..3 {
        let start = std::time::Instant::now();
        let tabs = r.tabs("F0DC299D809B9700");
        println!("TABS {} ms {tabs:?}", start.elapsed().as_millis());
        println!("SAYS {:?}", verdict("Rick Astley - Never Gonna Give You Up (Official Video) (4K Remaster)", "Rick Astley", &tabs, &rules(&c)));
        std::thread::sleep(Duration::from_millis(700));
    }
    let m = windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager::RequestAsync().unwrap().join().unwrap();
    for s in m.GetSessions().unwrap() {
        let p = s.TryGetMediaPropertiesAsync().unwrap().join().unwrap();
        println!("SESSION {} title {:?} artist {:?}", s.SourceAppUserModelId().unwrap().to_string_lossy(), p.Title().unwrap().to_string_lossy(), p.Artist().unwrap().to_string_lossy());
    }
    fn fields(r: &Reader, el: &IUIAutomationElement, depth: usize) {
        unsafe {
            let kind = el.CachedControlType().unwrap_or_default();
            if kind == UIA_DocumentControlTypeId {
                return;
            }
            if kind == UIA_EditControlTypeId || kind == UIA_ComboBoxControlTypeId || kind == UIA_TabItemControlTypeId {
                let value = el.GetCachedPropertyValue(UIA_ValueValuePropertyId).ok().and_then(|v| BSTR::try_from(&v).ok()).map(|v| words(&v));
                println!("FIELD {depth} {} {:?} {:?} {value:?} focus {:?}", kind.0, words(&el.CachedClassName().unwrap_or_default()), words(&el.CachedName().unwrap_or_default()), el.CachedHasKeyboardFocus().map(|b| b.as_bool()));
            }
            let mut next = r.walker.GetFirstChildElementBuildCache(el, &r.cache).ok();
            while let Some(child) = next {
                fields(r, &child, depth + 1);
                next = r.walker.GetNextSiblingElementBuildCache(&child, &r.cache).ok();
            }
        }
    }
    // Everything that knows an address or says it is a page, in Windows' three views of the window.
    fn docs(r: &Reader, w: &IUIAutomationTreeWalker, el: &IUIAutomationElement, path: &str, n: &mut usize) {
        unsafe {
            *n += 1;
            let kind = el.CachedControlType().unwrap_or_default();
            let class = words(&el.CachedClassName().unwrap_or_default());
            let value = el.GetCachedPropertyValue(UIA_ValueValuePropertyId).ok().and_then(|v| BSTR::try_from(&v).ok()).map(|v| words(&v)).unwrap_or_default();
            if kind == UIA_DocumentControlTypeId || class.contains("browserSidebarContainer") || class.contains("tabbrowser-tab") {
                println!("DOC {path} {} {class:?} {:?} {value:?}", kind.0, words(&el.CachedName().unwrap_or_default()));
            }
            if kind == UIA_DocumentControlTypeId && !path.is_empty() || *n > 5000 {
                return;
            }
            let mut next = w.GetFirstChildElementBuildCache(el, &r.cache).ok();
            let mut i = 0;
            while let Some(child) = next {
                docs(r, w, &child, &format!("{path}/{i}"), n);
                i += 1;
                next = w.GetNextSiblingElementBuildCache(&child, &r.cache).ok();
            }
        }
    }
    for (h, _) in windows_of("F0DC299D809B9700") {
        let root = unsafe { r.uia.ElementFromHandleBuildCache(h, &r.cache) }.unwrap();
        for (name, w) in [("control", r.walker.clone()), ("raw", unsafe { r.uia.RawViewWalker() }.unwrap())] {
            println!("DOC == {name}");
            docs(&r, &w, &root, "", &mut 0);
        }
    }
    for (h, title) in windows_of("F0DC299D809B9700") {
        println!("WINDOW {title:?}");
        if let Ok(root) = unsafe { r.uia.ElementFromHandleBuildCache(h, &r.cache) } {
            fields(&r, &root, 0);
        }
    }
}

/// For the live test: the tabs and what they say of the song.
#[cfg(test)]
pub fn live_say(app: &str, title: &str, artist: &str) -> String {
    thread_local!(static R: std::cell::RefCell<Option<Reader>> = const { std::cell::RefCell::new(None) });
    R.with_borrow_mut(|r| {
        let r = r.get_or_insert_with(|| Reader::new().unwrap());
        let own = MusicCfg { sites: vec!["127.0.0.1:8000".into()], ..MusicCfg::default() };
        let (tabs, start) = (r.tabs(app), std::time::Instant::now());
        let _ = start;
        format!("built-in sites {:?}, own site {:?}, tabs {tabs:?}", verdict(title, artist, &tabs, &rules(&MusicCfg::default())), verdict(title, artist, &tabs, &rules(&own)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(sites: &[&str], off: &[&str]) -> MusicCfg {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        MusicCfg { sites: list(sites), sites_off: list(off), ..MusicCfg::default() }
    }

    fn tab(name: &str, host: Option<&str>) -> Tab {
        Tab { id: Vec::new(), name: name.into(), host: host.map(Into::into) }
    }

    fn says(title: &str, artist: &str, tabs: &[Tab], c: &MusicCfg) -> Option<bool> {
        verdict(title, artist, tabs, &rules(c))
    }

    #[test]
    fn a_links_host_is_found_and_words_are_none() {
        for (text, host) in [
            ("https://music.youtube.com/watch?v=x", "music.youtube.com"),
            ("youtube.com/watch?v=x", "youtube.com"),
            ("https://WWW.Radio.example/live#a", "radio.example"),
            ("http://radio.example/?p=as Firefox shows it", "radio.example"),
            ("http://localhost:4533/app/", "localhost:4533"),
            ("http://192.168.1.5:4533/", "192.168.1.5:4533"),
            ("https://user:secret@radio.example/", "radio.example"),
        ] {
            assert_eq!(host_of(text).as_deref(), Some(host), "{text}");
        }
        for text in ["", "some words", "song", "and/or", "radio.example is nice", "edge://settings", "file:///C:/x.html", "about:blank", "https://", "a.b:x", "javascript:alert(1)"] {
            assert_eq!(host_of(text), None, "{text}");
        }
    }

    #[test]
    fn the_tab_in_front_is_told_by_its_address() {
        let c = cfg(&["radio.example"], &[]);
        for (host, shows) in [("music.youtube.com", true), ("youtube.com", true), ("m.youtube.com", true), ("music.amazon.de", true), ("radio.example", true), ("netflix.com", false), ("tiktok.com", false), ("notyoutube.com", false)] {
            assert_eq!(says("Evening", "", &[tab("Evening and more", Some(host))], &c), Some(shows), "{host}");
        }
    }

    #[test]
    fn a_tab_in_the_background_is_told_by_its_title() {
        let c = cfg(&[], &[]);
        for name in ["Evening | YouTube Music", "(3) Evening - YouTube", "Evening - YouTube — Memory use — 33 MB", "Evening • The Lanterns", "Stream Evening by The Lanterns | Listen online for free on SoundCloud"] {
            assert_eq!(says("Evening", "The Lanterns", &[tab("Other", None), tab(name, None)], &c), Some(true), "{name}");
        }
        for name in ["Evening | TikTok", "Netflix", "Evening | Netflix", "Evening"] {
            assert_ne!(says("Evening", "The Lanterns", &[tab(name, None)], &c), Some(true), "{name}");
        }
    }

    #[test]
    fn a_page_whose_tab_is_hidden_is_told_by_its_address() {
        let c = cfg(&[], &[]);
        let front = tab("Encyclopedia — Zen Browser", Some("wiki.example"));
        let song = page("Evening - YouTube", "https://www.youtube.com/watch?v=x").unwrap();
        assert_eq!(says("Evening", "", &[front.clone()], &c), None);
        assert_eq!(says("Evening", "", &[song, front.clone()], &c), Some(true));
        let film = page("Evening | Netflix", "https://www.netflix.com/watch/1").unwrap();
        assert_eq!(says("Evening", "", &[film, front], &c), Some(false));
        for (name, address) in [("", "https://youtube.com/"), ("New tab", "about:blank"), ("Browser", "chrome://browser/content/browser.xhtml"), ("Words", "youtube.com")] {
            assert_eq!(page(name, address), None, "{address}");
        }
    }

    #[test]
    fn a_film_beside_an_open_music_page_does_not_show() {
        let c = cfg(&[], &[]);
        let open = tab("Another song - YouTube", Some("youtube.com"));
        assert_eq!(says("Episode 4", "", &[open.clone(), tab("Episode 4", Some("netflix.com"))], &c), Some(false));
        assert_eq!(says("Episode 4", "", &[open, tab("Netflix", None)], &c), None);
    }

    #[test]
    fn a_website_whose_tabs_do_not_name_the_song_shows_too() {
        let c = cfg(&["localhost:4533"], &[]);
        assert_eq!(says("Evening", "", &[tab("Apple Music – Web Player", Some("music.apple.com"))], &c), Some(true));
        assert_eq!(says("Evening", "", &[tab("Navidrome", Some("localhost:4533"))], &c), Some(true));
        assert_eq!(says("Evening", "", &[tab("Navidrome", Some("localhost:80"))], &c), None);
        for film in [tab("Netflix", None), tab("Watching", Some("netflix.com")), tab("Watch | TikTok", None)] {
            assert_eq!(says("Episode", "", &[tab("Navidrome", Some("localhost:4533")), film], &c), None, "it may be the film's");
        }
        assert_eq!(says("Episode", "", &[tab("Now playing - Apple Music", None)], &c), None, "only its name: the film may be in a tab not read yet");
    }

    #[test]
    fn one_turned_off_stays_off_and_leaves_the_others() {
        let c = cfg(&[], &["youtube.com"]);
        assert_eq!(says("Evening", "", &[tab("Evening - YouTube", Some("youtube.com"))], &c), Some(false));
        assert_eq!(says("Evening", "", &[tab("Evening - YouTube", None)], &c), Some(false));
        assert_eq!(says("Evening", "", &[tab("Evening | YouTube Music", Some("music.youtube.com"))], &c), Some(true));
        assert_eq!(says("Evening", "", &[tab("Evening | YouTube Music", None)], &c), Some(true));
    }

    #[test]
    fn a_very_short_title_has_to_begin_the_tabs() {
        assert!(names("Up - YouTube", "Up") && names("(12) Up - YouTube", "Up"));
        assert!(!names("Sign up - YouTube", "Up") && !names("Upper - YouTube", "Up") && !names("Anything", ""));
    }

    #[test]
    fn a_pasted_link_is_added_once_and_turns_a_built_in_one_on() {
        let c = cfg(&["radio.example"], &["youtube.com"]);
        assert_eq!(paste(&c, " https://www.tiktok.com/@x/video/1 "), Paste::Own(vec!["radio.example".into(), "tiktok.com".into()]));
        assert_eq!(paste(&c, "https://live.radio.example/a"), Paste::There);
        assert_eq!(paste(&c, "https://www.youtube.com/watch?v=x"), Paste::On(vec![]));
        assert_eq!(paste(&c, "https://music.youtube.com/"), Paste::There);
        assert_eq!(paste(&c, "not a link"), Paste::NotALink);
        let full: Vec<String> = (0..MOST).map(|i| format!("s{i}.example")).collect();
        assert_eq!(paste(&MusicCfg { sites: full, ..c }, "https://x.example/"), Paste::Full);
    }

    #[test]
    fn own_websites_get_a_short_name() {
        for (host, name) in [("radio.example.com", "Example"), ("tiktok.com", "Tiktok"), ("192.168.1.5:4533", "192.168.1.5:4533"), ("localhost:4533", "localhost:4533")] {
            assert_eq!(name_of(host), name);
        }
    }

    #[test]
    fn an_answer_holds_until_the_next_songs_and_only_for_its_player() {
        let (tx, _rx) = EventSender::new(Default::default());
        let mut s = Sites::new(tx);
        s.asked = Some(Ask { app: "MSEdge".into(), title: "A".into(), artist: String::new(), rules: Vec::new() });
        assert!(!s.answer("MSEdge", "Before", true) && !s.shows("MSEdge"), "too late");
        assert!(s.answer("MSEdge", "A", true) && s.shows("MSEdge") && !s.shows("Chrome"));
        s.forget();
        assert!(!s.shows("MSEdge"));
    }

    #[test]
    fn edge_dev_is_not_edge() {
        for (path, id) in [
            (r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", "MSEdge"),
            (r"C:\Program Files (x86)\Microsoft\Edge Dev\Application\msedge.exe", "MSEdgeDev"),
            (r"C:\Users\x\AppData\Local\Microsoft\Edge SxS\Application\msedge.exe", "MSEdgeCanary"),
            (r"C:\Program Files\Google\Chrome Beta\Application\chrome.exe", "ChromeBeta"),
        ] {
            assert_eq!(edition(path), edition(id), "{id}");
            assert!(super::super::ears::plays_as(path.rsplit('\\').next().unwrap(), id), "{id}");
        }
        assert_ne!(edition("MSEdge"), edition("MSEdgeDev"));
    }

    /// SITES_APP and SITES_TITLE: the browser and what it plays; SITES_OWN: one's own website. Only says what was found, no tab's name.
    #[test]
    #[ignore = "reads a running browser's tabs"]
    fn live_what_a_browser_plays() {
        let var = |n| std::env::var(n).unwrap_or_default();
        let c = cfg(&[&var("SITES_OWN")], &[]);
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut r = Reader::new().unwrap();
        for _ in 0..var("SITES_LOOKS").parse().unwrap_or(1) {
            let start = std::time::Instant::now();
            let tabs = r.tabs(&var("SITES_APP"));
            let known = tabs.iter().filter(|t| t.host.is_some()).count();
            println!("{:?} | {} tabs, {known} with an address, {} ms", says(&var("SITES_TITLE"), "Nobody", &tabs, &c), tabs.len(), start.elapsed().as_millis());
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    #[test]
    fn browsers_and_websites_as_apps_are_known() {
        for id in ["MSEdge", "MSEdgeDev", "Chrome", "308046B0AF4A39CB", "6F940AC27A98DD61", "Zen.exe", "Brave"] {
            assert!(is_browser(id), "{id}");
        }
        for id in ["Spotify.exe", "vlc.exe", "GTA5.exe", ""] {
            assert!(!is_browser(id), "{id}");
        }
        let c = cfg(&[], &["youtube.com"]);
        assert!(is_site_app("music.youtube.com-46F2E6C1_abc!App", &c) && !is_site_app("www.netflix.com-1_abc!App", &c));
    }
}
