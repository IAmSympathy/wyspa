//! Short popups (volume, mic, lock keys, brightness, Bluetooth, errors,
//! notifications), one at a time: levels and single words in a small pill,
//! the rest at `SizeClass::Popup`.

pub mod lock_keys;
pub mod osd;
pub mod sources;
pub mod volume_keys;

use std::collections::VecDeque;
use std::mem::discriminant;

use crate::health::Kind as Health;
use crate::i18n::{tr, trf};
use crate::config::{PopupsCfg, Rgba};
use crate::notifications::controls;
use crate::notifications::toast::Toast;
use crate::ui::hit::HitRegion;
use crate::layout::{RectF, SizeClass};
use crate::ui::painter::{Align, Painter, TextStyle};

#[derive(Clone, Debug, PartialEq)]
pub enum PopupKind {
    Volume { level: f32, muted: bool },
    Mic(bool),
    Caps(bool),
    Num(bool),
    Scroll(bool),
    Insert(bool),
    Brightness(u8),
    Bluetooth { name: String, battery: Option<u8> },
    Error(String),
    /// The Widgets tab's timer ran out.
    Timer { minutes: u32 },
    /// The Clock tab's alarm or timer. It rings until stopped there, or
    /// only says what was missed.
    Alarm { title: String, detail: String, rings: bool },
    /// A reminder from the Calendar tab.
    Reminder { what: String, when: String },
    /// A reminder for one's health.
    Health(Health),
    /// `aumid`: the app it came from, opened by a click (empty: unknown).
    Notification { app: String, title: String, body: String, aumid: String, id: u32, toast: Toast },
    /// Something the Tools tab has done (or couldn't do).
    Note { glyph: char, title: String, detail: String },
    /// A copy or a download is over; a click shows `path`.
    Done { title: String, detail: String, path: std::path::PathBuf },
}

impl PopupKind {
    /// Tells one popup from another in its place; a level that moves is the
    /// same one.
    pub fn which(&self) -> u64 {
        match self {
            PopupKind::Notification { id, .. } => 1 << 32 | u64::from(*id),
            _ => {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                std::hash::Hash::hash(&discriminant(self), &mut h);
                std::hash::Hasher::finish(&h) >> 32
            }
        }
    }

    /// How long this kind shows (ms); a health reminder has its own setting.
    pub fn duration(&self, times: &PopupsCfg) -> u64 {
        let seconds = match self {
            PopupKind::Alarm { rings: true, .. } => return crate::clock::ring::LONGEST_MS,
            PopupKind::Error(_) => times.error_s,
            PopupKind::Timer { .. } => times.timer_s,
            PopupKind::Reminder { .. } | PopupKind::Alarm { .. } => times.reminder_s,
            PopupKind::Notification { toast, .. } if toast.has_controls() => times.buttons_s,
            PopupKind::Notification { .. } => times.notification_s,
            PopupKind::Bluetooth { .. } | PopupKind::Note { .. } => times.note_s,
            PopupKind::Done { .. } => times.done_s,
            _ => return times.duration_ms.into(),
        };
        u64::from(seconds.max(1)) * 1000
    }

    /// The island's size for it.
    pub fn size(&self) -> SizeClass {
        match self {
            PopupKind::Notification { toast, .. } if toast.has_controls() => SizeClass::Choices,
            PopupKind::Volume { .. } | PopupKind::Brightness(_) | PopupKind::Mic(_) => SizeClass::Level,
            PopupKind::Caps(_) | PopupKind::Num(_) | PopupKind::Scroll(_) | PopupKind::Insert(_) => SizeClass::Level,
            PopupKind::Bluetooth { .. } | PopupKind::Error(_) | PopupKind::Timer { .. } | PopupKind::Alarm { .. } | PopupKind::Reminder { .. } | PopupKind::Health(_) | PopupKind::Notification { .. } | PopupKind::Note { .. } | PopupKind::Done { .. } => {
                SizeClass::Popup
            },
        }
    }

    /// Windows has a popup of its own for it.
    pub fn doubles_windows(&self) -> bool {
        matches!(self, PopupKind::Volume { .. } | PopupKind::Brightness(_))
    }

    /// Waits until it can be seen, when the island is hidden or open.
    pub fn can_wait(&self) -> bool {
        matches!(self, PopupKind::Timer { .. } | PopupKind::Reminder { .. } | PopupKind::Alarm { .. } | PopupKind::Health(_))
    }

    /// Not lost to the island being opened: shown once it has closed.
    pub fn outlasts_opening(&self) -> bool {
        self.can_wait() || matches!(self, PopupKind::Notification { .. })
    }

    /// `other` takes its place; two reminders, or two notifications, both show.
    fn same_variant(&self, other: &PopupKind) -> bool {
        match (self, other) {
            (PopupKind::Notification { id: a, .. }, PopupKind::Notification { id: b, .. }) => a == b,
            _ => discriminant(self) == discriminant(other) && (!self.can_wait() || self == other),
        }
    }
}

/// Of several health reminders that have waited, only the most important is
/// left; everything else stays.
pub fn one_health(waiting: Vec<PopupKind>) -> Vec<PopupKind> {
    let health = |k: &PopupKind| if let PopupKind::Health(h) = k { Some(*h) } else { None };
    let mut top = waiting.iter().filter_map(health).max();
    waiting.into_iter().filter(|k| health(k).is_none_or(|h| top.take_if(|t| *t == h).is_some())).collect()
}

/// One popup at a time. A popup of the same kind replaces the showing one
/// (or a waiting one) and restarts its timer; other kinds wait in order. A
/// waiting popup's time starts when the one before it ends.
#[derive(Default)]
pub struct PopupQueue {
    showing: Option<(PopupKind, u64)>,
    waiting: VecDeque<(PopupKind, u64)>,
}

impl PopupQueue {
    /// Shows `k` for `dur` ms, now or once it is its turn.
    pub fn push(&mut self, k: PopupKind, now_ms: u64, dur: u64) {
        if let Some((cur, deadline)) = &mut self.showing {
            if cur.same_variant(&k) {
                *cur = k;
                *deadline = now_ms + dur;
                return;
            }
        } else {
            self.showing = Some((k, now_ms + dur));
            return;
        }
        if let Some(slot) = self.waiting.iter_mut().find(|(w, _)| w.same_variant(&k)) {
            *slot = (k, dur);
        } else {
            self.waiting.push_back((k, dur));
        }
    }

    /// The popup to show at `now_ms`, advancing past expired ones.
    pub fn current(&mut self, now_ms: u64) -> Option<&PopupKind> {
        while let Some((_, deadline)) = self.showing {
            if now_ms < deadline {
                break;
            }
            self.showing = self.waiting.pop_front().map(|(k, d)| (k, deadline + d));
        }
        self.showing.as_ref().map(|(k, _)| k)
    }

    /// When the showing popup ends (for arming a one-shot timer).
    pub fn deadline(&self) -> Option<u64> {
        self.showing.as_ref().map(|(_, d)| *d)
    }

    /// Keeps the showing one for at least `ms` more: it is being used.
    pub fn hold(&mut self, now_ms: u64, ms: u64) {
        if let Some((_, deadline)) = &mut self.showing {
            *deadline = (*deadline).max(now_ms + ms);
        }
    }

    /// Done with the showing one: the next one comes now.
    pub fn done(&mut self, now_ms: u64) {
        self.showing = self.waiting.pop_front().map(|(k, d)| (k, now_ms + d));
    }

    /// Empties it; those that hadn't shown yet and must be seen come back.
    pub fn clear(&mut self) -> Vec<PopupKind> {
        self.showing = None;
        self.waiting.drain(..).map(|(k, _)| k).filter(PopupKind::outlasts_opening).collect()
    }
}

/// What a popup shows: an icon, a title, a detail line and optionally a level bar.
#[derive(Clone, Debug, PartialEq)]
pub struct PopupContent {
    pub glyph: char,
    pub title: String,
    pub detail: String,
    /// 0..=1 for level popups (volume, brightness).
    pub level: Option<f32>,
    /// Muted: its level bar is dimmed.
    pub muted: bool,
}

fn on_off(b: bool) -> String {
    if b { tr("On").into() } else { tr("Off").into() }
}

/// A notification's two lines: its title and what it says, on one line. The
/// app's name only fills in for what is missing; its picture is beside them.
fn notification_text(app: &str, title: &str, body: &str) -> (String, String) {
    let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
    match (title.is_empty(), body.is_empty()) {
        (true, _) => (app.into(), body),
        (false, true) => (title.into(), app.into()),
        (false, false) => (title.into(), body),
    }
}

pub fn popup_content(k: &PopupKind) -> PopupContent {
    let (glyph, title, detail, level) = match k {
        PopupKind::Volume { level, muted } => {
            let glyph = match (*muted, *level) {
                (true, _) => '\u{E74F}',
                (_, l) if l < 0.01 => '\u{E992}',
                (_, l) if l < 0.34 => '\u{E993}',
                (_, l) if l < 0.67 => '\u{E994}',
                _ => '\u{E995}',
            };
            let detail = if *muted { tr("Muted").into() } else { format!("{}%", (level * 100.0).round() as u32) };
            (glyph, tr("Volume").into(), detail, Some(*level))
        }
        PopupKind::Mic(muted) => {
            let glyph = if *muted { '\u{EC54}' } else { '\u{E720}' };
            (glyph, tr("Microphone").into(), if *muted { tr("Muted").into() } else { tr("On").into() }, None)
        }
        PopupKind::Caps(on) => ('\u{E765}', tr("Caps Lock").into(), on_off(*on), None),
        PopupKind::Num(on) => ('\u{E765}', tr("Num Lock").into(), on_off(*on), None),
        PopupKind::Scroll(on) => ('\u{E765}', tr("Scroll Lock").into(), on_off(*on), None),
        PopupKind::Insert(on) => ('\u{E765}', tr("Insert").into(), on_off(*on), None),
        PopupKind::Brightness(b) => ('\u{E706}', tr("Brightness").into(), format!("{b}%"), Some(*b as f32 / 100.0)),
        PopupKind::Bluetooth { name, battery } => {
            let detail = match battery {
                Some(b) => format!("{} · {b}%", tr("Connected")),
                None => tr("Connected").into(),
            };
            ('\u{E702}', name.clone(), detail, None)
        }
        PopupKind::Error(msg) => ('\u{E783}', tr("Settings error").into(), msg.clone(), None),
        PopupKind::Timer { minutes } => ('\u{E916}', tr("Time's up").into(), trf("Your {} minute timer", &[minutes]), None),
        PopupKind::Alarm { title, detail, .. } => ('\u{EA8F}', title.clone(), detail.clone(), None),
        PopupKind::Reminder { what, when } => ('\u{E787}', what.clone(), when.clone(), None),
        PopupKind::Health(h) => {
            let (glyph, title, detail) = match h {
                Health::Water => ('\u{EB42}', tr("Time for some water"), tr("Drink a little before you go on")),
                Health::Eyes => ('\u{E7B3}', tr("Rest your eyes"), tr("Look far away for 20 seconds")),
                Health::Break => ('\u{E805}', tr("Take a break"), tr("Get up and stretch a little")),
                Health::Bedtime => ('\u{E708}', tr("Time for bed"), tr("Get some rest for tomorrow")),
            };
            (glyph, title.into(), detail.into(), None)
        }
        PopupKind::Notification { app, title, body, .. } => {
            let (title, detail) = notification_text(app, title, body);
            ('\u{EA8F}', title, detail, None)
        }
        PopupKind::Note { glyph, title, detail } => (*glyph, title.clone(), detail.clone(), None),
        PopupKind::Done { title, detail, .. } => ('\u{E73E}', title.clone(), detail.clone(), None),
    };
    let muted = matches!(k, PopupKind::Volume { muted: true, .. });
    PopupContent { glyph, title, detail, level, muted }
}

/// The small pill: an icon, then a bar and its number, or a name and a word.
fn draw_small(p: &mut Painter, r: RectF, c: &PopupContent) {
    let theme = p.theme.clone();
    let icon = RectF { x: r.x + 12.0, y: r.y, w: 20.0, h: r.h };
    p.icon(c.glyph, icon, 15.0, theme.text);
    let word = TextStyle { size: 12.5, weight: 600, color: theme.text, align: Align::Right, ..TextStyle::default() };
    let (left, right) = (icon.x + icon.w + 10.0, r.x + r.w - 16.0);
    // Room for the word, however long it is in this language.
    let word_w = (p.text_width(&c.detail, &word).ceil() + 2.0).clamp(46.0, (right - left) / 2.0);
    p.text(&c.detail, RectF { x: right - word_w, y: r.y, w: word_w, h: r.h }, &word);
    let rest = RectF { x: left, y: r.y, w: right - word_w - 8.0 - left, h: r.h };
    match c.level {
        Some(level) => {
            let color = if c.muted { theme.subtext } else { theme.accent };
            p.level(RectF { y: r.y + (r.h - 5.0) / 2.0, h: 5.0, ..rest }, level, color, c.muted);
        }
        None => p.text(&c.title, rest, &TextStyle { align: Align::Left, ..word }),
    }
}

/// Draws a popup filling `r` (the island at the popup's size).
pub fn draw(p: &mut Painter, r: RectF, k: &PopupKind, hits: &mut Vec<HitRegion>) {
    // One whose button was pressed slides away.
    let leaving = match k {
        PopupKind::Notification { id, .. } => controls::leaving(*id, crate::clipboard::panel::tick_ms()),
        _ => None,
    };
    match leaving {
        Some(l) if l.gone > 0.0 => {
            p.push_fade(1.0 - l.gone);
            draw_whole(p, RectF { x: r.x + l.gone * r.w * 0.25, ..r }, k, hits);
            p.pop_fade();
        }
        _ => draw_whole(p, r, k, hits),
    }
}

fn draw_whole(p: &mut Painter, r: RectF, k: &PopupKind, hits: &mut Vec<HitRegion>) {
    let c = popup_content(k);
    if k.size() == SizeClass::Level {
        return draw_small(p, r, &c);
    }
    let theme = p.theme.clone();
    let accent = if matches!(k, PopupKind::Error(_)) { crate::ui::confirm::DANGER } else { theme.accent };
    // Buttons go under the two lines, which keep the popup's own height.
    let head = r.h.min(60.0);
    let tile = RectF { x: r.x + 12.0, y: r.y + (head - 40.0) / 2.0, w: 40.0, h: 40.0 };
    // A notification shows its app's own picture once it is ready (#24).
    let app = match k {
        PopupKind::Notification { aumid, .. } => crate::ui::app_icons::get(aumid),
        _ => None,
    };
    let sender = match k {
        PopupKind::Notification { aumid, toast, .. } => toast.picture.as_ref().is_some_and(|pic| controls::draw_sender(p, tile, aumid, pic)),
        _ => false,
    };
    match app {
        _ if sender => {}
        Some(bmp) => p.scaled_image(&bmp, RectF { x: tile.x + 4.0, y: tile.y + 4.0, w: 32.0, h: 32.0 }),
        None => {
            p.round_rect(tile, 12.0, Rgba(accent.0, accent.1, accent.2, 0x2E));
            p.icon(c.glyph, tile, 18.0, accent);
        }
    }
    if let PopupKind::Notification { id, toast, .. } = k {
        if toast.has_controls() {
            controls::draw(p, RectF { x: r.x + 12.0, y: r.y + head, w: r.w - 24.0, h: controls::ROW_H }, *id, toast, hits);
        }
    }

    let text_x = tile.x + tile.w + 12.0;
    let text_w = r.x + r.w - 16.0 - text_x;
    let title = TextStyle { size: 13.0, weight: 600, color: theme.text, ..TextStyle::default() };
    let sub = TextStyle { size: 12.0, weight: 400, color: theme.subtext, ..TextStyle::default() };
    p.text(&c.title, RectF { x: text_x, y: r.y + 10.0, w: text_w, h: 20.0 }, &title);
    p.text(&c.detail, RectF { x: text_x, y: r.y + 30.0, w: text_w, h: 18.0 }, &sub);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the settings are at first, but for the short ones' time.
    fn push(q: &mut PopupQueue, k: PopupKind, now_ms: u64, duration_ms: u32) {
        let dur = k.duration(&PopupsCfg { duration_ms, ..PopupsCfg::default() });
        q.push(k, now_ms, dur);
    }

    #[test]
    fn every_kind_stays_as_long_as_its_setting_says() {
        let t = PopupsCfg { duration_ms: 900, notification_s: 1, buttons_s: 2, note_s: 3, done_s: 4, reminder_s: 5, timer_s: 6, error_s: 0, ..PopupsCfg::default() };
        let alarm = |rings| PopupKind::Alarm { title: String::new(), detail: String::new(), rings };
        let toast = |toast| PopupKind::Notification { app: String::new(), title: String::new(), body: String::new(), aumid: String::new(), id: 1, toast };
        let reminder = PopupKind::Reminder { what: String::new(), when: String::new() };
        let done = PopupKind::Done { title: String::new(), detail: String::new(), path: "D:/".into() };
        let all = [PopupKind::Caps(true), toast(Toast::default()), PopupKind::Bluetooth { name: String::new(), battery: None }, done, reminder, alarm(false), PopupKind::Timer { minutes: 1 }];
        assert_eq!(all.map(|k| k.duration(&t)), [900, 1000, 3000, 4000, 5000, 5000, 6000]);
        assert_eq!(PopupKind::Error(String::new()).duration(&t), 1000, "never nothing");
        assert_eq!(alarm(true).duration(&t), crate::clock::ring::LONGEST_MS, "it rings until it is stopped");
    }

    #[test]
    fn volume_content_shows_percent_and_mute_glyph() {
        let c = popup_content(&PopupKind::Volume { level: 0.42, muted: false });
        assert_eq!((c.title.as_str(), c.detail.as_str(), c.level), ("Volume", "42%", Some(0.42)));
        let m = popup_content(&PopupKind::Volume { level: 0.42, muted: true });
        assert_eq!((m.glyph, m.detail.as_str()), ('\u{E74F}', "Muted"));
    }

    #[test]
    fn bluetooth_content_shows_battery_when_known() {
        let c = popup_content(&PopupKind::Bluetooth { name: "Buds".into(), battery: Some(80) });
        assert_eq!((c.title.as_str(), c.detail.as_str(), c.level), ("Buds", "Connected · 80%", None));
        let n = popup_content(&PopupKind::Bluetooth { name: "Mouse".into(), battery: None });
        assert_eq!(n.detail, "Connected");
    }

    #[test]
    fn caps_and_mic_content() {
        assert_eq!(popup_content(&PopupKind::Caps(true)).detail, "On");
        assert_eq!(popup_content(&PopupKind::Mic(true)).glyph, '\u{EC54}');
        assert_eq!(popup_content(&PopupKind::Brightness(70)).level, Some(0.7));
    }

    #[test]
    fn a_notification_shows_its_title_and_what_it_says() {
        let shown = |title: &str, body: &str| {
            let c = popup_content(&PopupKind::Notification { app: "Chat".into(), title: title.into(), body: body.into(), aumid: String::new(), id: 1, toast: Toast::default() });
            (c.title, c.detail)
        };
        assert_eq!(shown("Anna", "Lunch?"), ("Anna".into(), "Lunch?".into()));
        assert_eq!(shown("Anna", "Lunch?\r\nAt 1"), ("Anna".into(), "Lunch? At 1".into()), "one line");
        assert_eq!(shown("Anna", ""), ("Anna".into(), "Chat".into()));
        assert_eq!(shown("", ""), ("Chat".into(), String::new()));
    }

    #[test]
    fn each_lock_key_has_its_name_and_state_in_the_small_pill() {
        for (k, name, state) in [
            (PopupKind::Num(true), "Num Lock", "On"),
            (PopupKind::Scroll(false), "Scroll Lock", "Off"),
            (PopupKind::Insert(true), "Insert", "On"),
        ] {
            let c = popup_content(&k);
            assert_eq!((c.title.as_str(), c.detail.as_str(), c.level), (name, state, None));
            assert_eq!(k.size(), SizeClass::Level);
        }
    }

    /// Run alone with NP_SHOTS set: it changes the app's language.
    #[test]
    #[ignore = "pictures to look at"]
    fn picture_health() {
        use crate::i18n::{Lang, set};
        let (w, h) = crate::layout::island_size_dip(&crate::config::IslandCfg::default(), SizeClass::Popup);
        for (lang, name) in [(Lang::En, "en"), (Lang::Fr, "fr"), (Lang::De, "de"), (Lang::Ru, "ru"), (Lang::Hi, "hi")] {
            set(lang);
            for kind in [Health::Water, Health::Eyes, Health::Break, Health::Bedtime] {
                let full = RectF { x: 0.0, y: 0.0, w, h };
                crate::ui::painter::shot::take(&format!("health-{name}-{kind:?}"), w as u32, h as u32, |p| draw(p, full, &PopupKind::Health(kind), &mut Vec::new()));
            }
        }
        set(Lang::En);
    }

    #[test]
    fn same_kind_replaces_and_extends() {
        let mut q = PopupQueue::default();
        push(&mut q, PopupKind::Volume { level: 0.2, muted: false }, 0, 1500);
        push(&mut q, PopupKind::Volume { level: 0.4, muted: false }, 1000, 1500);
        assert_eq!(q.current(2400), Some(&PopupKind::Volume { level: 0.4, muted: false }));
        assert_eq!(q.current(2600), None);
    }

    #[test]
    fn a_timer_that_ran_out_is_not_lost_to_a_game() {
        assert!(PopupKind::Timer { minutes: 5 }.can_wait() && PopupKind::Timer { minutes: 5 }.outlasts_opening());
        assert!(!PopupKind::Caps(true).outlasts_opening());
    }

    #[test]
    fn different_kind_queues_fifo() {
        let mut q = PopupQueue::default();
        push(&mut q, PopupKind::Caps(true), 0, 1500);
        push(&mut q, PopupKind::Mic(true), 100, 1500);
        assert_eq!(q.current(200), Some(&PopupKind::Caps(true)));
        assert_eq!(q.current(1600), Some(&PopupKind::Mic(true)));
        assert_eq!(q.current(3200), None);
    }

    #[test]
    fn two_reminders_for_the_same_time_both_show() {
        let r = |what: &str| PopupKind::Reminder { what: what.into(), when: "Today, 18:00".into() };
        let mut q = PopupQueue::default();
        push(&mut q, r("a"), 0, 1000);
        push(&mut q, r("b"), 0, 1000);
        push(&mut q, r("c"), 0, 1000);
        assert_eq!(q.current(12_000 - 1), Some(&r("a")));
        assert_eq!(q.current(12_000 + 1), Some(&r("b")));
        assert_eq!(q.current(2 * 12_000 + 1), Some(&r("c")));
    }

    #[test]
    fn of_the_health_reminders_that_waited_one_shows() {
        let r = PopupKind::Reminder { what: "a".into(), when: "Today, 18:00".into() };
        let h = PopupKind::Health;
        let waited = vec![h(Health::Eyes), h(Health::Water), r.clone(), h(Health::Eyes), h(Health::Water)];
        assert_eq!(one_health(waited), [h(Health::Water), r.clone()]);
        assert_eq!(one_health(vec![r.clone()]), [r]);
        assert!(h(Health::Water).can_wait() && h(Health::Water).size() == SizeClass::Popup);
    }

    #[test]
    fn opening_the_island_keeps_the_reminders_not_shown_yet() {
        let r = |what: &str| PopupKind::Reminder { what: what.into(), when: "Today, 18:00".into() };
        let mut q = PopupQueue::default();
        push(&mut q, r("seen"), 0, 1000);
        push(&mut q, PopupKind::Caps(true), 0, 1000);
        push(&mut q, r("next"), 0, 1000);
        assert_eq!(q.clear(), [r("next")]);
        assert_eq!(q.current(0), None);
    }

    #[test]
    fn notifications_that_come_together_all_show() {
        let n = |id, title: &str| PopupKind::Notification { app: "Chat".into(), title: title.into(), body: String::new(), aumid: String::new(), id, toast: Toast::default() };
        let mut q = PopupQueue::default();
        push(&mut q, n(1, "a"), 0, 1000);
        push(&mut q, n(2, "b"), 0, 1000);
        push(&mut q, n(2, "b, changed"), 0, 1000);
        push(&mut q, n(3, "c"), 0, 1000);
        assert_eq!(q.current(1), Some(&n(1, "a")));
        assert_eq!(q.current(3000 + 1), Some(&n(2, "b, changed")));
        assert_eq!(q.clear(), [n(3, "c")]);
    }

    #[test]
    fn a_popup_in_use_stays_and_a_done_one_makes_way() {
        let mut q = PopupQueue::default();
        push(&mut q, PopupKind::Caps(true), 0, 1000);
        push(&mut q, PopupKind::Mic(true), 0, 1000);
        q.hold(900, 2000);
        assert_eq!(q.current(2000), Some(&PopupKind::Caps(true)));
        q.done(2000);
        assert_eq!(q.current(2500), Some(&PopupKind::Mic(true)));
        assert_eq!(q.current(3100), None);
    }

    #[test]
    fn expired_popup_advances() {
        let mut q = PopupQueue::default();
        push(&mut q, PopupKind::Brightness(50), 0, 1000);
        push(&mut q, PopupKind::Caps(false), 0, 1000);
        assert_eq!(q.current(1001), Some(&PopupKind::Caps(false)));
        assert!(q.deadline().is_some());
    }

    #[test]
    fn error_uses_5000ms() {
        let mut q = PopupQueue::default();
        push(&mut q, PopupKind::Error("bad".into()), 0, 1500);
        assert!(q.current(4999).is_some());
        assert!(q.current(5001).is_none());
    }

    #[test]
    fn bluetooth_and_notification_use_3000ms() {
        let mut q = PopupQueue::default();
        push(&mut q, PopupKind::Bluetooth { name: "Buds".into(), battery: Some(80) }, 0, 1500);
        assert!(q.current(2999).is_some());
        assert!(q.current(3001).is_none());
    }

    #[test]
    fn same_kind_waiting_in_queue_is_updated_in_place() {
        let mut q = PopupQueue::default();
        push(&mut q, PopupKind::Caps(true), 0, 1000);
        push(&mut q, PopupKind::Volume { level: 0.1, muted: false }, 0, 1000);
        push(&mut q, PopupKind::Volume { level: 0.9, muted: false }, 10, 1000);
        assert_eq!(q.current(1001), Some(&PopupKind::Volume { level: 0.9, muted: false }));
    }
}
