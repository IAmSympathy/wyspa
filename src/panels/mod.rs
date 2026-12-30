//! Panels shown in the expanded island, and their order from config.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

use crate::config::{Config, Rgba};
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::render::device::RenderDevice;
use crate::ui::field::Field;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::Painter;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PanelId {
    Music,
    Files,
    Ai,
    Calendar,
    Todo,
    Notes,
    Translate,
    Clock,
    Widgets,
    Wallpapers,
    Search,
    Tools,
    Shelf,
    TaskMgr,
    Terminal,
    ScreenTime,
    Clipboard,
    Notifications,
    Controls,
}

impl PanelId {
    pub fn config_name(self) -> &'static str {
        match self {
            PanelId::Music => "music",
            PanelId::Files => "files",
            PanelId::Ai => "ai",
            PanelId::Calendar => "calendar",
            PanelId::Todo => "todo",
            PanelId::Notes => "notes",
            PanelId::Translate => "translate",
            PanelId::Clock => "clock",
            PanelId::Widgets => "widgets",
            PanelId::Wallpapers => "wallpapers",
            PanelId::Search => "search",
            PanelId::Tools => "tools",
            PanelId::Shelf => "shelf",
            PanelId::TaskMgr => "taskmgr",
            PanelId::Terminal => "terminal",
            PanelId::ScreenTime => "screentime",
            PanelId::Clipboard => "clipboard",
            PanelId::Notifications => "notifications",
            PanelId::Controls => "controls",
        }
    }

    pub fn from_config_name(s: &str) -> Option<PanelId> {
        match s.to_ascii_lowercase().as_str() {
            "music" => Some(PanelId::Music),
            "files" => Some(PanelId::Files),
            "ai" => Some(PanelId::Ai),
            "calendar" => Some(PanelId::Calendar),
            "todo" => Some(PanelId::Todo),
            "notes" => Some(PanelId::Notes),
            "translate" => Some(PanelId::Translate),
            "clock" => Some(PanelId::Clock),
            "widgets" => Some(PanelId::Widgets),
            "wallpapers" => Some(PanelId::Wallpapers),
            "search" => Some(PanelId::Search),
            "tools" => Some(PanelId::Tools),
            "shelf" => Some(PanelId::Shelf),
            "taskmgr" => Some(PanelId::TaskMgr),
            "terminal" => Some(PanelId::Terminal),
            "screentime" => Some(PanelId::ScreenTime),
            "clipboard" => Some(PanelId::Clipboard),
            "notifications" => Some(PanelId::Notifications),
            "controls" => Some(PanelId::Controls),
            _ => None,
        }
    }

    /// The tab's name, in English: translate it with `tr` where it is shown.
    pub fn title(self) -> &'static str {
        match self {
            PanelId::Music => k!("Music"),
            PanelId::Files => k!("Files"),
            PanelId::Ai => k!("AI"),
            PanelId::Calendar => k!("Calendar"),
            PanelId::Todo => k!("Todo"),
            PanelId::Notes => k!("Notes"),
            PanelId::Translate => k!("Translator"),
            PanelId::Clock => k!("Clock"),
            PanelId::Widgets => k!("Widgets"),
            PanelId::Wallpapers => k!("Wallpapers"),
            PanelId::Search => k!("Search"),
            PanelId::Tools => k!("Tools"),
            PanelId::Shelf => k!("File shelf"),
            PanelId::TaskMgr => k!("Task Manager"),
            PanelId::Terminal => k!("Terminal"),
            PanelId::ScreenTime => k!("Screen time"),
            PanelId::Clipboard => k!("Clipboard"),
            PanelId::Notifications => k!("Notifications"),
            PanelId::Controls => k!("Quick Controls"),
        }
    }

    /// Segoe Fluent Icons glyph for the tab.
    pub fn glyph(self) -> char {
        match self {
            PanelId::Music => '\u{E8D6}',
            PanelId::Files => '\u{E8B7}',
            PanelId::Ai => '\u{E99A}',
            PanelId::Calendar => '\u{E787}',
            PanelId::Todo => '\u{E73A}',
            PanelId::Notes => '\u{E70B}',
            PanelId::Translate => '\u{F2B7}',
            PanelId::Clock => '\u{E917}',
            PanelId::Widgets => '\u{ECA5}',
            PanelId::Wallpapers => '\u{E91B}',
            PanelId::Search => '\u{E721}',
            PanelId::Tools => '\u{E90F}',
            PanelId::Shelf => '\u{E7B8}',
            PanelId::TaskMgr => '\u{E9D9}',
            PanelId::Terminal => '\u{E756}',
            PanelId::ScreenTime => '\u{F182}',
            PanelId::Clipboard => '\u{E77F}',
            PanelId::Notifications => '\u{EA8F}',
            PanelId::Controls => '\u{E713}',
        }
    }
}

/// Panels in config order; unknown names and duplicates are dropped.
pub fn panel_order(names: &[String]) -> Vec<PanelId> {
    let mut out = Vec::new();
    for id in names.iter().filter_map(|n| PanelId::from_config_name(n)) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// `names` with the tabs in `shown` put in that order; the others (hidden on
/// this PC, unknown) stay where they are.
pub fn reordered(names: &[String], shown: &[PanelId]) -> Vec<String> {
    let mut next = shown.iter().map(|id| id.config_name().to_string());
    let mut out = Vec::new();
    for name in names {
        match PanelId::from_config_name(name) {
            Some(id) if shown.contains(&id) => out.extend(next.next()),
            _ => out.push(name.clone()),
        }
    }
    out.extend(next);
    out
}

/// What a panel may use while handling input or events.
pub struct Ctx<'a> {
    pub cfg: &'a Config,
    pub tx: &'a EventSender,
    pub hwnd: HWND,
    pub dev: &'a RenderDevice,
}

/// A small live indicator shown on the collapsed strip (music playing, unread dot).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripIndicator {
    pub glyph: char,
    pub color: Rgba,
}

/// One tab of the expanded island. Bool returns mean "needs redraw".
pub trait Panel {
    fn id(&self) -> PanelId;
    fn on_open(&mut self, ctx: &mut Ctx);
    fn on_close(&mut self, ctx: &mut Ctx);
    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>);
    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool;
    /// Which of its pages is on view: when a click or a key changes it, the
    /// new one comes in as another tab's panel does.
    fn page(&self) -> i64 {
        0
    }
    /// The rows `a` takes off their list: they slide away before it is done.
    fn removes(&self, _a: &Action) -> Vec<(&'static str, u64)> {
        Vec::new()
    }
    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool;
    fn strip_indicator(&self) -> Option<StripIndicator> {
        None
    }
    /// How many things on its tab weren't seen yet: a number on its icon.
    fn badge(&self) -> usize {
        0
    }
    /// Whether a popup that had to wait is still worth showing.
    fn popup_wanted(&self, _k: &crate::popups::PopupKind) -> bool {
        true
    }
    /// How often the open panel needs redrawing (e.g. a moving seek wave);
    /// `None` when it only changes on events.
    fn tick_ms(&self) -> Option<u32> {
        None
    }
    /// A typed character while the panel has keyboard focus.
    fn on_char(&mut self, _c: char, _ctx: &mut Ctx) -> bool {
        false
    }
    /// The field of one line that is written in now: the mouse and the keys
    /// go to it, unless the panel does something else with them.
    fn field(&mut self) -> Option<&mut Field> {
        None
    }
    /// A key that types nothing (arrows) while the panel has the keyboard.
    fn on_key(&mut self, key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        self.field().is_some_and(|f| f.on_key(key))
    }
    /// The mouse button went down at a point of the island; true: the panel
    /// wants to know where it goes (`on_press_move`) until it is up.
    fn on_press(&mut self, x: f32, y: f32, _ctx: &mut Ctx) -> bool {
        self.field().is_some_and(|f| f.press(x, y))
    }
    fn on_press_move(&mut self, x: f32, y: f32) {
        if let Some(f) = self.field() {
            f.drag(x, y);
        }
    }
    /// Whether a point of the island is in text to write or select (what
    /// `on_press` takes): the mouse shows the text cursor there.
    fn over_text(&self, _x: f32, _y: f32) -> bool {
        false
    }
    /// Where the pointer is (before a wheel turn).
    fn on_hover(&mut self, _x: f32, _y: f32) {}
    /// In use though the pointer is elsewhere: the island stays open.
    fn holds_open(&self) -> bool {
        false
    }
    /// Mouse wheel over the open panel (120 per notch, positive = away).
    fn on_wheel(&mut self, _delta: i32) -> bool {
        false
    }
    /// Whether popups can show now: not while paused, nor hidden for a
    /// fullscreen app unless they show over it.
    fn on_visibility(&mut self, _visible: bool) {}
    /// Popups the panel wants shown (new notifications).
    fn take_popups(&mut self) -> Vec<crate::popups::PopupKind> {
        Vec::new()
    }
    /// A countdown to show on the closed island while nothing plays.
    fn countdown(&self) -> Option<String> {
        None
    }
    /// An alarm or a timer of the panel rings until it is stopped there.
    fn ringing(&self) -> bool {
        false
    }
    /// How far that is, 0 to 1: a line under it.
    fn progress(&self) -> Option<f32> {
        None
    }
    /// The lyrics that flow over the panel as it was last drawn.
    fn lyrics(&self) -> Option<crate::render::verses::Lyrics> {
        None
    }
    /// Something live to show on the closed island (music playing).
    fn live(&self) -> Option<Live> {
        None
    }
}

/// What the closed island shows for a live activity.
pub struct Live {
    pub art: Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1>,
    pub color: crate::config::Rgba,
    pub playing: bool,
    /// The song and who sings it, for the wider closed island.
    pub title: String,
    pub artist: String,
    /// The player, as Windows' media controls call it.
    pub app: String,
    /// Where it is in its lyrics, when they are on and known.
    pub verse: Option<crate::render::verses::Verse>,
    /// How far the song is (0..=1), when its length is known.
    pub part: Option<f32>,
    /// When it looks different again (ms).
    pub next_ms: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_order_keeps_config_order_drops_unknown_and_dupes() {
        let names = ["clipboard", "bogus", "music", "clipboard"].map(String::from);
        assert_eq!(panel_order(&names), [PanelId::Clipboard, PanelId::Music]);
    }

    #[test]
    fn reordering_leaves_tabs_not_shown_in_place() {
        let names = ["music", "controls", "notes"].map(String::from);
        assert_eq!(reordered(&names, &[PanelId::Notes, PanelId::Music]), ["notes", "controls", "music"]);
    }

    #[test]
    fn every_tab_has_an_icon_of_its_own() {
        let order = panel_order(&crate::config::Config::default().panels);
        let icons: std::collections::HashSet<char> = order.iter().map(|id| id.glyph()).collect();
        assert_eq!(icons.len(), order.len());
    }

    #[test]
    fn config_names_round_trip() {
        let names = crate::config::Config::default().panels;
        let order = panel_order(&names);
        assert_eq!(order.len(), names.len());
        assert_eq!(order.iter().map(|id| id.config_name()).collect::<Vec<_>>(), names);
        assert_eq!(PanelId::from_config_name("MUSIC"), Some(PanelId::Music));
    }
}