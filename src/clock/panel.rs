//! The Clock tab: its four pages on the left, the one chosen beside them.
//! While an alarm or the timer rings, that takes the page's place.

use std::path::PathBuf;

use chrono::Utc;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_LEFT, VK_RIGHT, VK_UP};

use super::alarms::{self, Alarms, SNOOZE_MIN, day_name, days_text};
use super::numbers::{self, Numbers};
use super::stopwatch::{self, Stopwatch};
use super::world::{self, City, Outside};
use super::{Kept, News, ring};
use crate::calendar::remind::{self, when_text};
use crate::calendar::words::DAY_MIN;
use crate::clipboard::panel::{clear_confirmed, tick_ms};
use crate::config::{Rgba, TempUnit, data_dir};
use crate::events::{AppEvent, EventSender};
use crate::i18n::{tr, trf};
use crate::ui::motion;
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId, StripIndicator};
use crate::popups::PopupKind;
use crate::settings::edit::{save_key, toml_string};
use crate::taskbar::clock::{day_text, time_of};
use crate::ui::field::Field;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::widgets::panel::{arc, stale};
use crate::widgets::sky;
use crate::widgets::timer::{self, State, Timer, left_text, now_ms};
use crate::widgets::weather::{Trouble, degrees_unit, fahrenheit};
use crate::{kept, log};

const RAIL_W: f32 = 124.0;
const GAP: f32 = 10.0;
const RAIL_GAP: f32 = 6.0;
/// On an island pulled tall the pages' buttons get no higher than this.
const RAIL_H_MAX: f32 = 56.0;
const RADIUS: f32 = 8.0;
/// The corners of buttons, fields and the page chosen; a card's are `RADIUS`.
const CORNER: f32 = 6.0;
const PAD: f32 = 12.0;
const HEAD_H: f32 = 30.0;
const ROW_H: f32 = 44.0;
const ROW_GAP: f32 = 6.0;
const WHEEL_STEP: f32 = 30.0;
const BUTTON_H: f32 = 28.0;
const RING: f32 = 132.0;
const RING_W: f32 = 6.0;
const LAPS_W: f32 = 170.0;
const LAP_H: f32 = 22.0;
const TICK_MS: u32 = 1000;
const STOPWATCH_MS: u32 = 50;
/// Lengths to pick for the timer, in minutes.
const PRESETS: [u32; 5] = [1, 5, 10, 15, 30];
const DANGER: Rgba = Rgba(0xFF, 0x6B, 0x62, 0xFF);

const GLYPH_ALARM: char = '\u{EA8F}';
const GLYPH_ADD: char = '\u{E710}';
const GLYPH_REMOVE: char = '\u{E711}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_PLAY: char = '\u{E768}';

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Page {
    #[default]
    Alarms,
    World,
    Stopwatch,
    Timer,
}

const PAGES: [(Page, char, &str); 4] =
    [(Page::Alarms, GLYPH_ALARM, k!("Alarm")), (Page::World, '\u{E774}', k!("World clock")), (Page::Stopwatch, '\u{E916}', k!("Stopwatch")), (Page::Timer, '\u{E917}', k!("Timer"))];

#[derive(Clone, Debug, PartialEq)]
pub enum ClockAction {
    Show(Page),
    /// Alarms: a new one, change one, turn it on or off.
    New,
    Edit(u64),
    Switch(u64),
    /// In an alarm's settings.
    Day(u8),
    OtherHalf,
    Name,
    Save,
    Cancel,
    Delete,
    /// The numbers of an alarm's time or the timer's length.
    Pick(usize),
    Step(usize, i32),
    /// Cities.
    Find,
    AddCity(usize),
    RemoveCity(usize),
    /// °C or °F, starting from what a city shows.
    Unit(bool),
    StartOrStop,
    LapOrReset,
    /// The timer's length, in minutes.
    Length(u32),
    StartTimer,
    PauseOrGoOn,
    StopTimer,
    /// What rings.
    Silence,
    Snooze,
}

/// An alarm being made or changed.
#[derive(Clone)]
struct Draft {
    id: Option<u64>,
    time: Numbers,
    days: u8,
    name: String,
}

/// Where the keys go.
#[derive(Clone, Copy, PartialEq, Default)]
enum Typing {
    #[default]
    Nothing,
    Numbers,
    Name,
    City,
}

/// Something that rings.
#[derive(Clone, Debug, PartialEq)]
struct Ringing {
    /// None: the timer.
    alarm: Option<u64>,
    title: String,
    detail: String,
}

#[derive(Default)]
pub struct ClockPanel {
    page: Page,
    file: Option<PathBuf>,
    /// None only in the tests: nothing rings or goes online then.
    tx: Option<EventSender>,
    alarms: Alarms,
    draft: Option<Draft>,
    /// The last one on view, to show on its way out.
    past_draft: Option<Draft>,
    past_timer: Timer,
    ringing: Vec<Ringing>,
    cities: Vec<City>,
    outside: Vec<(City, Outside)>,
    units: TempUnit,
    /// When the weather was last asked for, and whether that failed.
    asked: Option<u64>,
    failed: bool,
    /// The name being looked for, and the cities found by the last one.
    looking: Option<String>,
    found: Vec<City>,
    trouble: Option<Trouble>,
    stopwatch: Stopwatch,
    timer: Timer,
    length: Numbers,
    field: Field,
    typing: Typing,
    scroll: f32,
    /// As drawn last: the list, and where the pointer is.
    list: RectF,
    pointer: (f32, f32),
    popups: Vec<PopupKind>,
    /// What was clicked once, to be taken away by a second click soon after.
    asked_sure: Option<(ClockAction, u64)>,
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn style(size: f32, weight: u16, color: Rgba) -> TextStyle {
    TextStyle { size, weight, color, ..TextStyle::default() }
}

fn centred(st: TextStyle) -> TextStyle {
    TextStyle { align: Align::Center, ..st }
}

fn hit(hits: &mut Vec<HitRegion>, rect: RectF, a: ClockAction) {
    hits.push(HitRegion { rect, action: Action::Clock(a), drag: false });
}

/// Dark on a light colour, white on a dark one: what reads on `c`.
fn ink_on(c: Rgba) -> Rgba {
    let lum = 0.299 * f32::from(c.0) + 0.587 * f32::from(c.1) + 0.114 * f32::from(c.2);
    if lum >= 140.0 { Rgba(0x10, 0x10, 0x12, 0xFF) } else { Rgba(0xFF, 0xFF, 0xFF, 0xFF) }
}

/// `c` filled at `fill`, with a hairline at `line` around it.
fn control(p: &mut Painter, r: RectF, c: Rgba, fill: u8, line: u8) {
    p.round_rect(r, CORNER, faint(c, fill));
    p.round_rect_stroke(r, CORNER, 1.0, faint(c, line));
}

fn quiet_button(p: &mut Painter, r: RectF) {
    let c = p.theme.text;
    control(p, r, c, 0x0F, 0x14);
}

/// A box to write in, brighter while it is written in.
fn field_box(p: &mut Painter, r: RectF, active: bool) {
    let c = p.theme.text;
    if active { control(p, r, c, 0x1C, 0x40) } else { quiet_button(p, r) }
}

/// A red button: it takes something away, or asks whether to.
fn danger_button(p: &mut Painter, r: RectF, word: &str) {
    control(p, r, DANGER, 0x26, 0x66);
    p.text(word, RectF { x: r.x + 6.0, w: r.w - 12.0, ..r }, &centred(style(12.0, 600, DANGER)));
}

/// A button with a word; `strong` in the accent colour.
fn word_button(p: &mut Painter, r: RectF, word: &str, strong: bool, a: ClockAction, hits: &mut Vec<HitRegion>) {
    let ink = if strong { ink_on(p.theme.accent) } else { p.theme.text };
    if strong {
        let accent = p.theme.accent;
        p.round_rect(r, CORNER, accent);
    } else {
        quiet_button(p, r);
    }
    p.text(word, RectF { x: r.x + 6.0, w: r.w - 12.0, ..r }, &centred(style(12.0, 600, ink)));
    hit(hits, r, a);
}

/// As wide as its word needs, up to `most`.
fn word_width(p: &Painter, word: &str, most: f32) -> f32 {
    (p.text_width(word, &style(12.0, 600, p.theme.text)).ceil() + 28.0).clamp(64.0, most.max(64.0))
}

/// A button with an icon.
fn icon_button(p: &mut Painter, (cx, cy): (f32, f32), glyph: char, a: ClockAction, hits: &mut Vec<HitRegion>) {
    let r = RectF { x: cx - 18.0, y: cy - 18.0, w: 36.0, h: 36.0 };
    let ink = p.theme.text;
    quiet_button(p, r);
    p.icon(glyph, r, 14.0, ink);
    hit(hits, r, a);
}

/// Whether the user's clock goes to 12 twice a day.
fn half_days() -> bool {
    !time_of(13 * 60).contains("13")
}

/// The part of `row` inside `list`, if any.
fn seen(row: RectF, list: RectF) -> Option<RectF> {
    let (top, end) = (row.y.max(list.y), (row.y + row.h).min(list.y + list.h));
    (end > top).then_some(RectF { y: top, h: end - top, ..row })
}

/// Tells a city's row from the others, wherever it stands.
fn city_key(c: &City) -> u64 {
    motion::key((&c.name, &c.region, &c.zone))
}

impl ClockPanel {
    /// The alarms are waited for from the start, opened or not.
    pub fn new(tx: &EventSender) -> Self {
        Self::load(data_dir().join("clock.json"), Some(tx.clone()))
    }

    fn load(file: PathBuf, tx: Option<EventSender>) -> Self {
        let kept: Kept = kept::load(&file);
        ClockPanel { alarms: Alarms::new(kept.alarms, tx.clone()), cities: kept.cities, file: Some(file), tx, length: Numbers::length(5 * 60), ..Self::default() }
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let kept = Kept { alarms: self.alarms.list.clone(), cities: self.cities.clone() };
        if let Err(e) = kept::save(file, &kept) {
            log::debug(&format!("keeping the alarms failed: {e}"));
        }
    }

    /// Whether the button of `a` shows its question.
    fn asks(&self, a: &ClockAction) -> bool {
        self.asked_sure.as_ref().is_some_and(|(of, at)| of == a && clear_confirmed(Some(*at), tick_ms()))
    }

    fn show(&mut self, page: Page) {
        self.asked_sure = None;
        self.stop_typing();
        self.page = page;
        self.scroll = 0.0;
        self.forget_search();
    }

    fn forget_search(&mut self) {
        self.found.clear();
        self.looking = None;
        self.trouble = None;
    }

    /// Hands the keyboard back; a typed name is kept in the alarm's settings.
    fn stop_typing(&mut self) {
        self.keep_name();
        self.typing = Typing::Nothing;
        self.field.clear();
        self.field.release();
    }

    fn keep_name(&mut self) {
        if let (Typing::Name, Some(d)) = (self.typing, &mut self.draft) {
            d.name = self.field.text().to_string();
        }
    }

    fn type_into(&mut self, what: Typing, ctx: &Ctx) {
        if self.typing != what {
            self.keep_name();
            self.field.set(match (what, &self.draft) {
                (Typing::Name, Some(d)) => &d.name,
                _ => "",
            });
            self.typing = what;
        }
        self.field.focus(ctx.hwnd);
    }

    /// The numbers on show: an alarm's time or the timer's length.
    fn numbers(&mut self) -> Option<&mut Numbers> {
        match (self.page, &mut self.draft) {
            _ if !self.ringing.is_empty() => None,
            (Page::Alarms, Some(d)) => Some(&mut d.time),
            (Page::Timer, _) if self.timer.left(0).is_none() => Some(&mut self.length),
            _ => None,
        }
    }

    // --- alarms and what rings

    fn edit(&mut self, id: Option<u64>, now: i64) {
        let old = id.and_then(|id| self.alarms.get(id));
        // A new one starts at the next full hour.
        let minute = old.map_or_else(|| ((now.div_euclid(60) + 1) * 60).rem_euclid(DAY_MIN) as u16, |a| a.minute);
        let (days, name) = old.map_or((0, String::new()), |a| (a.days, a.name.clone()));
        self.draft = Some(Draft { id: old.map(|a| a.id), time: Numbers::time(minute, half_days()), days, name });
    }

    fn save_draft(&mut self, now: i64) {
        self.stop_typing();
        if let Some(d) = self.draft.take() {
            self.alarms.set(d.id, d.time.total() as u16, d.days, &d.name, now);
            self.save();
        }
    }

    /// Alarms whose time has come ring, or are said to be missed.
    fn say_due(&mut self, now: i64) -> bool {
        let due = self.alarms.take_due(now);
        if due.is_empty() {
            return false;
        }
        self.save();
        for d in due {
            let name = if d.alarm.name.is_empty() { tr("Alarm") } else { &d.alarm.name };
            if d.missed {
                self.popups.push(PopupKind::Alarm { title: tr("Missed alarm").into(), detail: format!("{name} · {}", when_text(d.at, now)), rings: false });
            } else {
                self.ring(Ringing { alarm: Some(d.alarm.id), title: name.into(), detail: time_of(d.alarm.minute) });
            }
        }
        true
    }

    fn ring(&mut self, r: Ringing) {
        self.show(if r.alarm.is_some() { Page::Alarms } else { Page::Timer });
        self.popups.push(PopupKind::Alarm { title: r.title.clone(), detail: r.detail.clone(), rings: true });
        if let Some(tx) = &self.tx {
            ring::start(r.alarm.is_none(), tx);
        }
        self.ringing.retain(|other| other.alarm != r.alarm);
        self.ringing.push(r);
    }

    /// Ends what rings and is on show; one behind it goes on.
    fn silence(&mut self) -> Option<Ringing> {
        let r = self.ringing.pop()?;
        if r.alarm.is_none() {
            self.timer = self.timer.stop();
        }
        if self.ringing.is_empty() && self.tx.is_some() {
            ring::stop();
        }
        Some(r)
    }

    // --- cities

    fn ask_weather(&mut self, ctx: &Ctx) {
        if self.page != Page::World || self.cities.is_empty() || !stale(self.asked, self.failed, now_ms()) {
            return;
        }
        self.asked = Some(now_ms());
        world::look_outside(self.cities.clone(), ctx.tx.clone());
    }

    fn add_city(&mut self, c: City) {
        self.forget_search();
        if !self.cities.contains(&c) && self.cities.len() < world::MOST {
            self.cities.push(c);
            self.save();
            self.asked = None;
        }
    }

    fn on_news(&mut self, n: &News, ctx: &Ctx) -> bool {
        match n {
            News::AlarmDue => self.say_due(remind::now()),
            News::TimerEnded(run) => {
                let Some(t) = self.timer.ended(*run) else { return false };
                self.timer = t;
                self.ring(Ringing { alarm: None, title: tr("Time's up").into(), detail: format!("{} · {}", tr("Timer"), left_text(t.total)) });
                true
            }
            News::RingOver(run) => {
                // It stays on show until the user has seen it.
                if ring::is_now(*run) {
                    ring::stop();
                }
                false
            }
            News::Found { asked, answer } => {
                if self.looking.as_ref() != Some(asked) {
                    return false;
                }
                self.forget_search();
                match answer {
                    // The only one there is must be meant.
                    Ok(cities) if cities.len() == 1 => {
                        self.add_city(cities[0].clone());
                        self.ask_weather(ctx);
                    }
                    Ok(cities) => self.found = cities.clone(),
                    Err(t) => self.trouble = Some(*t),
                }
                self.scroll = 0.0;
                true
            }
            News::Weather(answer) => {
                self.failed = answer.is_none();
                if let Some(all) = answer {
                    self.outside = all.clone();
                }
                true
            }
        }
    }

    // --- drawing

    fn draw_page(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        if let Some(what) = self.ringing.last() {
            self.draw_ringing(p, r, what, hits);
            return;
        }
        match self.page {
            Page::Alarms if self.draft.is_some() => self.draw_draft(p, r, hits),
            Page::Alarms => self.draw_alarms(p, r, hits),
            Page::World => self.draw_world(p, r, hits),
            Page::Stopwatch => self.draw_stopwatch(p, r, now_ms(), hits),
            Page::Timer => self.draw_timer(p, r, now_ms(), hits),
        }
    }

    fn draw_rail(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let n = PAGES.len() as f32;
        let h = ((r.h - (n - 1.0) * RAIL_GAP) / n).min(RAIL_H_MAX);
        for (i, (page, glyph, name)) in PAGES.into_iter().enumerate() {
            let b = RectF { y: r.y + i as f32 * (h + RAIL_GAP), h, ..r };
            let chosen = page == self.page;
            if chosen {
                let at = motion::place("clock-rail", 0, (0.0, i as f32 * (h + RAIL_GAP)), b, (0.0, 0.0), motion::now());
                control(p, at, theme.text, 0x16, 0x14);
            }
            p.icon(glyph, RectF { x: b.x + 8.0, w: 20.0, ..b }, 14.0, if chosen { theme.accent } else { theme.subtext });
            p.text(tr(name), RectF { x: b.x + 34.0, w: b.w - 38.0, ..b }, &style(12.0, if chosen { 600 } else { 400 }, if chosen { theme.text } else { theme.subtext }));
            hit(hits, b, ClockAction::Show(page));
        }
    }

    /// The rows of a list that are on view, each with its place in the list;
    /// remembers the list for the wheel.
    fn rows(&mut self, list: RectF, name: &'static str, keys: Vec<u64>) -> Vec<(usize, RectF, RectF)> {
        let n = keys.len();
        motion::show(name);
        let now = tick_ms();
        let all = n as f32 * (ROW_H + ROW_GAP) - ROW_GAP;
        self.list = list;
        self.scroll = self.scroll.min(all - list.h).max(0.0);
        (0..n)
            .map(|i| {
                let at = i as f32 * (ROW_H + ROW_GAP);
                (i, motion::place(name, keys[i], (0.0, at), RectF { y: list.y + at - self.scroll, h: ROW_H, ..list }, (list.w, 0.0), now))
            })
            .filter_map(|(i, row)| Some((i, row, seen(row, list)?)))
            .collect()
    }

    fn draw_alarms(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let now = remind::now();
        let note = match self.alarms.next() {
            Some(at) => trf("Next alarm: {}", &[&when_text(at, now)]),
            None if self.alarms.list.is_empty() => tr("No alarms yet").into(),
            None => tr("All alarms are off").into(),
        };
        let word = tr("Add alarm");
        let w = word_width(p, word, r.w / 2.0);
        p.text(&note, RectF { x: r.x + 2.0, w: r.w - w - 10.0, h: HEAD_H, ..r }, &style(12.5, 400, theme.subtext));
        if self.alarms.list.len() < alarms::MOST {
            word_button(p, RectF { x: r.x + r.w - w, w, h: BUTTON_H, ..r }, word, false, ClockAction::New, hits);
        }
        let list = RectF { y: r.y + HEAD_H + 6.0, h: r.h - HEAD_H - 6.0, ..r };
        let rows = self.rows(list, "alarms", self.alarms.list.iter().map(|a| a.id).collect());
        p.push_clip(list);
        for (i, row, seen) in rows {
            let a = &self.alarms.list[i];
            p.card(row, RADIUS);
            let on = a.due().is_some();
            let ink = if on { theme.text } else { theme.subtext };
            let time_w = 96.0;
            p.text(&time_of(a.minute), RectF { x: row.x + PAD, w: time_w, ..row }, &style(18.0, 600, ink));
            let words = RectF { x: row.x + PAD + time_w + 4.0, w: row.w - time_w - 2.0 * PAD - 52.0, ..row };
            let when = match a.snoozed {
                Some(at) => trf("Snoozed until {}", &[&time_of(at.rem_euclid(DAY_MIN) as u16)]),
                None => days_text(a.days),
            };
            if a.name.is_empty() {
                p.text(&when, words, &style(12.0, 400, theme.subtext));
            } else {
                p.text(&a.name, RectF { y: row.y + 5.0, h: 18.0, ..words }, &style(12.5, 600, ink));
                p.text(&when, RectF { y: row.y + 22.0, h: 16.0, ..words }, &style(11.5, 400, theme.subtext));
            }
            hit(hits, seen, ClockAction::Edit(a.id));
            let sw = RectF { x: row.x + row.w - PAD - 36.0, y: row.y + (row.h - 20.0) / 2.0, w: 36.0, h: 20.0 };
            p.round_rect(sw, 10.0, if on { theme.accent } else { faint(theme.text, 0x30) });
            let over = motion::value("knobs", a.id, f32::from(u8::from(on)), motion::now());
            p.circle(sw.x + 10.0 + 16.0 * over, sw.y + 10.0, 7.0, if on { ink_on(theme.accent) } else { theme.text });
            hit(hits, RectF { x: sw.x - 8.0, w: sw.w + 8.0 + PAD, ..seen }, ClockAction::Switch(a.id));
        }
        p.pop_clip();
    }

    fn draw_draft(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let (keys, naming) = (self.typing == Typing::Numbers && self.field.active(), self.typing == Typing::Name && self.field.active());
        let sure = self.asks(&ClockAction::Delete);
        let Some(d) = &mut self.draft else { return };
        p.card(r, RADIUS);
        let r = r.inset(PAD);
        d.time.draw(p, r.x, r.y - 4.0, keys, hits);
        let mut x = r.x + d.time.width() + 6.0;
        if half_days() {
            let b = RectF { x, y: r.y - 4.0 + (numbers::HEIGHT - 26.0) / 2.0, w: 38.0, h: 26.0 };
            quiet_button(p, b);
            p.text(if d.time.total() >= 12 * 60 { "PM" } else { "AM" }, b, &centred(style(12.0, 600, theme.text)));
            hit(hits, b, ClockAction::OtherHalf);
            x += b.w + 6.0;
        }
        x += 8.0;
        let step = ((r.x + r.w - x) / 7.0).min(31.0);
        let size = (step - 3.0).min(26.0);
        let left = r.x + r.w - 7.0 * step;
        for (i, w) in alarms::week().into_iter().enumerate() {
            let (cx, cy) = (left + (i as f32 + 0.5) * step, r.y + 22.0);
            let chosen = d.days & (1 << w) != 0;
            p.circle(cx, cy, size / 2.0, faint(theme.text, 0x1C));
            let full = motion::value("days", w.into(), f32::from(u8::from(chosen)), motion::now());
            if full > 0.01 {
                p.circle(cx, cy, size / 2.0 * full, theme.accent);
            }
            // The first letter, or both of a name that has two ("Mo").
            let name: String = day_name(w, "ddd").chars().take(2).collect();
            let cell = RectF { x: cx - step / 2.0, y: cy - 13.0, w: step, h: 26.0 };
            p.text(&name, cell, &centred(style(10.5, 600, if chosen { ink_on(theme.accent) } else { theme.text })));
            hit(hits, cell, ClockAction::Day(w));
        }
        p.text(&days_text(d.days), RectF { x: left, y: r.y + 42.0, w: 7.0 * step, h: 18.0 }, &centred(style(11.5, 400, theme.subtext)));

        let f = RectF { y: r.y + 82.0, h: BUTTON_H, ..r };
        field_box(p, f, naming);
        let inner = RectF { x: f.x + 14.0, w: f.w - 28.0, ..f };
        if naming {
            self.field.draw(p, inner, "", 12.5);
        } else if d.name.is_empty() {
            p.text(tr("Alarm name"), inner, &style(12.5, 400, theme.subtext));
        } else {
            p.text(&d.name, inner, &style(12.5, 400, theme.text));
        }
        hit(hits, f, ClockAction::Name);

        let y = r.y + r.h - BUTTON_H;
        let third = (r.w - 16.0) / 3.0;
        let mut right = r.x + r.w;
        for (word, strong, a) in [(tr("Save"), true, ClockAction::Save), (tr("Cancel"), false, ClockAction::Cancel)] {
            let w = word_width(p, word, third);
            word_button(p, RectF { x: right - w, y, w, h: BUTTON_H }, word, strong, a, hits);
            right -= w + 8.0;
        }
        if d.id.is_some() {
            let word = if sure { tr("Delete it?") } else { tr("Delete") };
            let b = RectF { x: r.x, y, w: word_width(p, word, third), h: BUTTON_H };
            if sure {
                danger_button(p, b, word);
            } else {
                quiet_button(p, b);
                p.text(word, RectF { x: b.x + 6.0, w: b.w - 12.0, ..b }, &centred(style(12.0, 600, DANGER)));
            }
            hit(hits, b, ClockAction::Delete);
        }
    }

    fn draw_ringing(&self, p: &mut Painter, r: RectF, what: &Ringing, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.card(r, RADIUS);
        let r = r.inset(PAD);
        p.circle(r.x + r.w / 2.0, r.y + 26.0, 24.0, faint(theme.accent, 0x2E));
        p.icon(GLYPH_ALARM, RectF { y: r.y + 2.0, h: 48.0, ..r }, 22.0, theme.accent);
        p.text(&what.title, RectF { y: r.y + 56.0, h: 26.0, ..r }, &centred(style(18.0, 600, theme.text)));
        p.text(&what.detail, RectF { y: r.y + 82.0, h: 20.0, ..r }, &centred(style(13.0, 400, theme.subtext)));
        let snooze = what.alarm.map(|_| (trf("Snooze {} min", &[&SNOOZE_MIN]), false, ClockAction::Snooze));
        let buttons: Vec<_> = snooze.into_iter().chain([(tr("Stop").to_string(), true, ClockAction::Silence)]).collect();
        let n = buttons.len() as f32;
        let w = buttons.iter().map(|(word, ..)| word_width(p, word, (r.w - 10.0) / 2.0)).fold(110.0, f32::max);
        let mut x = r.x + (r.w - n * w - (n - 1.0) * 10.0) / 2.0;
        for (word, strong, a) in buttons {
            word_button(p, RectF { x, y: r.y + r.h - 40.0, w, h: 36.0 }, &word, strong, a, hits);
            x += w + 10.0;
        }
    }

    fn draw_world(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let now = Utc::now();
        let here = world::offset_here(now);
        let minute = (now.timestamp().div_euclid(60) + i64::from(here)).rem_euclid(DAY_MIN) as u16;
        let (time, big) = (time_of(minute), style(22.0, 600, theme.text));
        let time_w = p.text_width(&time, &big).ceil() + 2.0;
        p.text(&time, RectF { x: r.x + 2.0, w: time_w, h: HEAD_H, ..r }, &big);
        let field_w = (r.w * 0.5).min(200.0);
        p.text(&day_text(), RectF { x: r.x + time_w + 12.0, y: r.y + 3.0, w: r.w - time_w - field_w - 20.0, h: HEAD_H - 3.0 }, &style(12.0, 400, theme.subtext));
        let f = RectF { x: r.x + r.w - field_w, w: field_w, h: BUTTON_H, ..r };
        let typing = self.typing == Typing::City && self.field.active();
        field_box(p, f, typing);
        p.icon(GLYPH_ADD, RectF { x: f.x + 10.0, w: 14.0, ..f }, 10.0, theme.accent);
        let inner = RectF { x: f.x + 30.0, w: f.w - 42.0, ..f };
        if typing {
            self.field.draw(p, inner, "", 12.5);
        } else {
            p.text(tr("Add a city"), inner, &style(12.5, 400, theme.subtext));
        }
        hit(hits, f, ClockAction::Find);

        let list = RectF { y: r.y + HEAD_H + 6.0, h: r.h - HEAD_H - 6.0, ..r };
        let note = match self.trouble {
            _ if self.looking.is_some() => Some(tr("Looking for it…")),
            Some(Trouble::NoSuchPlace) => Some(tr("No place by that name")),
            Some(Trouble::Offline) => Some(tr("The weather service didn't answer")),
            None if typing && self.found.is_empty() => Some(tr("Press Enter to look for it")),
            None if self.found.is_empty() && self.cities.is_empty() => Some(tr("The time and temperature in other cities show here")),
            None => None,
        };
        let which = if note.is_some() { 2 } else { i64::from(!self.found.is_empty()) };
        let strip = list;
        let list = motion::turn("world-list", which, list, motion::now()).0;
        p.push_clip(strip);
        self.draw_places(p, list, note, now, here, hits);
        p.pop_clip();
    }

    fn draw_places(&mut self, p: &mut Painter, list: RectF, note: Option<&str>, now: chrono::DateTime<Utc>, here: i32, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        if let Some(note) = note {
            self.list = RectF::default();
            p.text(note, RectF { h: ROW_H, ..list }, &centred(style(12.5, 400, theme.subtext)));
            return;
        }
        if !self.found.is_empty() {
            let rows = self.rows(list, "found", self.found.iter().map(city_key).collect());
            p.push_clip(list);
            for (i, row, seen) in rows {
                let c = &self.found[i];
                p.card(row, RADIUS);
                let words = RectF { x: row.x + PAD, w: row.w - 110.0, ..row };
                p.text(&c.name, RectF { y: row.y + 5.0, h: 18.0, ..words }, &style(12.5, 600, theme.text));
                p.text(&c.region, RectF { y: row.y + 22.0, h: 16.0, ..words }, &style(11.5, 400, theme.subtext));
                if let Some((t, _)) = world::time_in(&c.zone, now) {
                    let st = TextStyle { align: Align::Right, ..style(14.0, 600, theme.text) };
                    p.text(&time_of(world::minute_of_day(t)), RectF { x: row.x + row.w - 90.0, w: 90.0 - PAD, ..row }, &st);
                }
                hit(hits, seen, ClockAction::AddCity(i));
            }
            p.pop_clip();
            return;
        }
        let rows = self.rows(list, "cities", self.cities.iter().map(city_key).collect());
        p.push_clip(list);
        for (i, row, seen) in rows {
            let c = &self.cities[i];
            p.card(row, RADIUS);
            let remove = RectF { x: row.x + row.w - 28.0, w: 24.0, ..row };
            let sure = self.asks(&ClockAction::RemoveCity(i));
            // The question takes the place of the time.
            let b = if sure {
                let word = tr("Delete it?");
                let w = word_width(p, word, 108.0);
                let w = remove.w + (w - remove.w) * motion::appear(motion::key(("city", city_key(c))), motion::now());
                let b = RectF { x: row.x + row.w - 8.0 - w, y: row.y + (row.h - BUTTON_H) / 2.0, w, h: BUTTON_H };
                danger_button(p, b, word);
                b
            } else {
                p.icon(GLYPH_REMOVE, remove, 9.0, theme.subtext);
                remove
            };
            hit(hits, RectF { y: seen.y, h: seen.h, ..b }, ClockAction::RemoveCity(i));
            let time = RectF { x: remove.x - 86.0, w: 84.0, ..row };
            let there = world::time_in(&c.zone, now);
            if let Some((t, _)) = there.filter(|_| !sure) {
                p.text(&time_of(world::minute_of_day(t)), time, &TextStyle { align: Align::Right, ..style(15.5, 600, theme.text) });
            }
            let temp = RectF { x: time.x - 46.0, w: 46.0, ..row };
            if let Some((_, o)) = self.outside.iter().find(|(of, _)| of == c) {
                let f = fahrenheit(self.units, &c.country);
                sky::draw(p, RectF { x: temp.x - 30.0, y: row.y + 9.0, w: 26.0, h: 26.0 }, o.sky, o.is_day);
                p.text(&degrees_unit(o.temp, f), temp, &style(13.0, 600, theme.text));
                hit(hits, RectF { y: seen.y, h: seen.h, ..temp }, ClockAction::Unit(!f));
            }
            let words = RectF { x: row.x + PAD, w: temp.x - 36.0 - row.x - PAD, ..row };
            p.text(&c.name, RectF { y: row.y + 5.0, h: 18.0, ..words }, &style(12.5, 600, theme.text));
            if let Some((_, offset)) = there {
                p.text(&world::compared(offset, here, now), RectF { y: row.y + 22.0, h: 16.0, ..words }, &style(11.0, 400, theme.subtext));
            }
        }
        p.pop_clip();
    }

    fn draw_stopwatch(&mut self, p: &mut Painter, r: RectF, now: u64, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.card(r, RADIUS);
        let r = r.inset(PAD);
        let laps = self.stopwatch.laps(now);
        let left = if laps.is_empty() { r } else { RectF { w: r.w - LAPS_W - 10.0, ..r } };
        let elapsed = self.stopwatch.elapsed(now);
        let size = if elapsed >= 3_600_000 { 26.0 } else { 32.0 };
        // The time moves over when the laps come beside it.
        let face = motion::place("sw-face", 0, (left.w / 2.0, 0.0), left, (0.0, 0.0), motion::now());
        p.text(&stopwatch::text(elapsed), RectF { y: r.y + 26.0, h: 48.0, ..face }, &TextStyle { mono: true, ..centred(style(size, 600, theme.text)) });
        let (cx, cy) = (left.x + left.w / 2.0, r.y + 112.0);
        let run = if self.stopwatch.runs() { GLYPH_PAUSE } else { GLYPH_PLAY };
        // The buttons move apart, and the second one comes in beside the first.
        let slid = |key: u64, r_: RectF, from: (f32, f32)| motion::place("sw-buttons", key, (r_.x - r.x, 0.0), r_, from, motion::now());
        let round = |x: f32| RectF { x: x - 18.0, y: cy - 18.0, w: 36.0, h: 36.0 };
        if self.stopwatch.is_blank() {
            let at = slid(0, round(cx), (0.0, 0.0));
            icon_button(p, (at.x + 18.0, cy), run, ClockAction::StartOrStop, hits);
            return;
        }
        let word = if self.stopwatch.runs() { tr("Lap") } else { tr("Reset") };
        let w = word_width(p, word, left.w - 46.0);
        let x = cx - (36.0 + 10.0 + w) / 2.0;
        let at = slid(0, round(x + 18.0), (0.0, 0.0));
        icon_button(p, (at.x + 18.0, cy), run, ClockAction::StartOrStop, hits);
        let second = slid(1, RectF { x: x + 46.0, y: cy - 18.0, w, h: 36.0 }, (w + 24.0, 0.0));
        word_button(p, second, word, false, ClockAction::LapOrReset, hits);
        motion::show("laps");
        if laps.is_empty() {
            return;
        }
        let list = RectF { x: r.x + r.w - LAPS_W, w: LAPS_W, ..r };
        self.list = list;
        self.scroll = self.scroll.min(laps.len() as f32 * LAP_H - list.h).max(0.0);
        p.push_clip(list);
        for (i, (n, took, all)) in laps.iter().enumerate() {
            let at = i as f32 * LAP_H;
            let row = motion::place("laps", *n as u64, (0.0, at), RectF { y: list.y + at - self.scroll, h: LAP_H, ..list }, (list.w, 0.0), motion::now());
            if seen(row, list).is_none() {
                continue;
            }
            let mono = |c| TextStyle { mono: true, align: Align::Right, ..style(11.5, 400, c) };
            p.text(&n.to_string(), RectF { w: 26.0, ..row }, &style(11.5, 600, theme.accent));
            p.text(&stopwatch::text(*took), RectF { x: row.x + 26.0, w: 68.0, ..row }, &mono(theme.text));
            p.text(&stopwatch::text(*all), RectF { x: row.x + 96.0, w: row.w - 98.0, ..row }, &mono(theme.subtext));
        }
        p.pop_clip();
    }

    fn draw_timer(&mut self, p: &mut Painter, r: RectF, now: u64, hits: &mut Vec<HitRegion>) {
        p.card(r, RADIUS);
        let r = r.inset(PAD);
        let counting = self.timer.left(now).is_some();
        let (new, old) = motion::turn("timer-face", i64::from(counting), r, motion::now());
        p.push_clip(r);
        if let Some((was, at)) = old {
            let shown = self.timer;
            self.timer = if was == 1 { self.past_timer } else { Default::default() };
            self.draw_countdown(p, at, now, &mut Vec::new());
            self.timer = shown;
        }
        self.draw_countdown(p, new, now, hits);
        p.pop_clip();
        if counting {
            self.past_timer = self.timer;
        }
    }

    /// The length to choose, or what is left of the one that counts.
    fn draw_countdown(&mut self, p: &mut Painter, r: RectF, now: u64, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let Some(left) = self.timer.left(now) else {
            let keys = self.typing == Typing::Numbers && self.field.active();
            let w = self.length.width();
            let x = r.x + (r.w - w) / 2.0;
            let label = centred(style(10.5, 400, theme.subtext));
            for (i, word) in [tr("Hours"), tr("Minutes"), tr("Seconds")].into_iter().enumerate() {
                let cw = w / 3.0;
                p.text(word, RectF { x: x + i as f32 * cw, y: r.y - 4.0, w: cw, h: 14.0 }, &label);
            }
            self.length.draw(p, x, r.y + 10.0, keys, hits);
            let (n, gap) = (PRESETS.len() as f32, 6.0);
            let pw = ((r.w - 56.0 - (n - 1.0) * gap) / n).min(58.0);
            let y = r.y + r.h - 34.0;
            let mut x = r.x + (r.w - 56.0 - n * pw - (n - 1.0) * gap) / 2.0;
            for m in PRESETS {
                let word = trf("{} min", &[&m]);
                let b = RectF { x, y, w: pw, h: BUTTON_H };
                quiet_button(p, b);
                p.text(&word, b, &centred(style(11.5, 600, theme.text)));
                hit(hits, b, ClockAction::Length(m));
                x += pw + gap;
            }
            icon_button(p, (r.x + r.w - 22.0, y + BUTTON_H / 2.0), GLYPH_PLAY, ClockAction::StartTimer, hits);
            return;
        };
        let (cx, cy) = (r.x + r.w / 2.0 - 50.0, r.y + r.h / 2.0);
        let radius = (RING - RING_W) / 2.0;
        p.stroke(&arc(cx, cy, radius, 1.0), RING_W, faint(theme.accent, 0x30));
        if self.timer.fraction(now) > 0.0 {
            p.stroke(&arc(cx, cy, radius, self.timer.fraction(now)), RING_W, theme.accent);
        }
        let face = RectF { x: cx - RING / 2.0, y: cy - 18.0, w: RING, h: 36.0 };
        p.text(&left_text(left), face, &TextStyle { mono: true, ..centred(style(if left > 3_600_000 { 19.0 } else { 25.0 }, 600, theme.text)) });
        let running = matches!(self.timer.state, State::Running { .. });
        let bx = cx + RING / 2.0 + 46.0;
        icon_button(p, (bx, cy - 24.0), if running { GLYPH_PAUSE } else { GLYPH_PLAY }, ClockAction::PauseOrGoOn, hits);
        icon_button(p, (bx, cy + 24.0), GLYPH_REMOVE, ClockAction::StopTimer, hits);
    }

    // --- what is done

    fn start_timer(&mut self) {
        self.stop_typing();
        let total = u64::from(self.length.total()) * 1000;
        if total > 0 {
            self.timer = self.timer.start(total, now_ms());
            self.wait_timer();
        }
    }

    fn wait_timer(&self) {
        if let Some(tx) = &self.tx {
            timer::wait(self.timer, tx.clone(), AppEvent::Clock(News::TimerEnded(self.timer.run)));
        }
    }

    /// The parts that need no window; false for the others.
    fn act(&mut self, a: &ClockAction, now: i64) -> bool {
        // Nothing is taken away by a single click.
        let sure = self.asks(a);
        self.asked_sure = None;
        if matches!(a, ClockAction::Delete | ClockAction::RemoveCity(_)) && !sure {
            self.asked_sure = Some((a.clone(), tick_ms()));
            return true;
        }
        match a {
            ClockAction::Show(page) => self.show(*page),
            ClockAction::New => self.edit(None, now),
            ClockAction::Edit(id) => self.edit(Some(*id), now),
            ClockAction::Switch(id) => {
                self.alarms.switch(*id, now);
                self.save();
            }
            ClockAction::Day(w) => {
                if let Some(d) = &mut self.draft {
                    d.days ^= 1 << w;
                }
            }
            ClockAction::OtherHalf => {
                if let Some(d) = &mut self.draft {
                    d.time.other_half();
                }
            }
            ClockAction::Save => self.save_draft(now),
            ClockAction::Cancel => {
                self.stop_typing();
                self.draft = None;
            }
            ClockAction::Delete => {
                self.stop_typing();
                if let Some(id) = self.draft.take().and_then(|d| d.id) {
                    self.alarms.remove(id);
                    self.save();
                }
            }
            ClockAction::Step(i, by) => {
                if let Some(n) = self.numbers() {
                    n.step(*i, *by);
                }
            }
            ClockAction::RemoveCity(i) => {
                if *i < self.cities.len() {
                    self.cities.remove(*i);
                    self.save();
                }
            }
            ClockAction::StartOrStop => self.stopwatch.start_or_stop(now_ms()),
            ClockAction::LapOrReset => {
                self.stopwatch.lap_or_reset(now_ms());
                self.scroll = 0.0;
            }
            ClockAction::Length(m) => {
                self.stop_typing();
                self.length = Numbers::length(m * 60);
            }
            ClockAction::StartTimer => self.start_timer(),
            ClockAction::PauseOrGoOn => {
                self.timer = self.timer.pause_or_go_on(now_ms());
                self.wait_timer();
            }
            ClockAction::StopTimer => self.timer = self.timer.stop(),
            ClockAction::Silence => {
                self.silence();
            }
            ClockAction::Snooze => {
                if let Some(id) = self.silence().and_then(|r| r.alarm) {
                    self.alarms.snooze(id, now);
                    self.save();
                }
            }
            ClockAction::Name | ClockAction::Pick(_) | ClockAction::Find | ClockAction::AddCity(_) | ClockAction::Unit(_) => return false,
        }
        true
    }
}

impl Panel for ClockPanel {
    fn id(&self) -> PanelId {
        PanelId::Clock
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.units = ctx.cfg.widgets.units;
        self.ask_weather(ctx);
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.stop_typing();
        self.forget_search();
        self.asked_sure = None;
        self.scroll = 0.0;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        self.draw_rail(p, RectF { w: RAIL_W, ..area }, hits);
        let r = RectF { x: area.x + RAIL_W + GAP, w: area.w - RAIL_W - GAP, ..area };
        self.list = RectF::default();
        // What changes beside the buttons pushes what was there up or down, as
        // its button is.
        let page = PAGES.iter().position(|(page, ..)| *page == self.page).unwrap_or(0) as i64;
        let which = if self.ringing.is_empty() { page * 2 + i64::from(self.page == Page::Alarms && self.draft.is_some()) } else { 100 };
        let (new, old) = motion::film("clock", which, r, (0.0, r.h), motion::now());
        p.push_clip(r);
        if let Some((was, at)) = old.filter(|(was, _)| *was < 100) {
            let shown = (self.page, self.draft.take(), self.scroll);
            self.page = PAGES[was as usize / 2].0;
            self.draft = if was % 2 == 1 { self.past_draft.clone() } else { None };
            self.draw_page(p, at, &mut Vec::new());
            (self.page, self.draft, self.scroll) = shown;
            self.list = RectF::default();
        }
        self.draw_page(p, new, hits);
        p.pop_clip();
        if self.draft.is_some() {
            self.past_draft = self.draft.clone();
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Clock(a) = a else { return false };
        if self.act(a, remind::now()) {
            self.ask_weather(ctx);
            return true;
        }
        match a {
            ClockAction::Name => self.type_into(Typing::Name, ctx),
            ClockAction::Find => {
                self.forget_search();
                self.type_into(Typing::City, ctx);
            }
            ClockAction::Pick(i) => {
                if let Some(n) = self.numbers() {
                    n.pick(*i);
                    self.type_into(Typing::Numbers, ctx);
                }
            }
            ClockAction::AddCity(i) => {
                if let Some(c) = self.found.get(*i).cloned() {
                    self.stop_typing();
                    self.add_city(c);
                    self.ask_weather(ctx);
                }
            }
            ClockAction::Unit(f) => {
                let to = if *f { TempUnit::Fahrenheit } else { TempUnit::Celsius };
                match save_key("widgets", "units", &toml_string(to.name())) {
                    Ok(_) => self.units = to,
                    Err(e) => log::debug(&e),
                }
            }
            _ => {}
        }
        true
    }

    fn removes(&self, a: &Action) -> Vec<(&'static str, u64)> {
        match a {
            // Reset: the laps and their button leave first.
            Action::Clock(ClockAction::LapOrReset) if !self.stopwatch.runs() && !self.stopwatch.is_blank() => {
                let laps = self.stopwatch.laps(now_ms());
                laps.iter().map(|(n, ..)| ("laps", *n as u64)).chain([("sw-buttons", 1)]).collect()
            }
            Action::Clock(a @ ClockAction::RemoveCity(i)) if self.asks(a) => self.cities.get(*i).map(|c| ("cities", city_key(c))).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::Clock(n) => self.on_news(n, ctx),
            _ => false,
        }
    }

    fn strip_indicator(&self) -> Option<StripIndicator> {
        (!self.ringing.is_empty()).then_some(StripIndicator { glyph: GLYPH_ALARM, color: DANGER })
    }

    fn tick_ms(&self) -> Option<u32> {
        Some(if self.page == Page::Stopwatch && self.stopwatch.runs() { STOPWATCH_MS } else { TICK_MS })
    }

    fn field(&mut self) -> Option<&mut Field> {
        matches!(self.typing, Typing::Name | Typing::City).then_some(&mut self.field)
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        if !self.field.active() {
            return false;
        }
        match (self.typing, c) {
            (Typing::City, '\r') => {
                let asked = self.field.text().trim().to_string();
                self.stop_typing();
                self.forget_search();
                if !asked.is_empty() {
                    self.looking = Some(asked.clone());
                    world::find(asked, ctx.tx.clone());
                }
            }
            (_, '\r') if self.page == Page::Timer => self.start_timer(),
            (_, '\r') => self.save_draft(remind::now()),
            (_, '\u{1b}') => self.stop_typing(),
            (Typing::Numbers, c) => {
                let Some(n) = self.numbers() else { return false };
                match c.to_digit(10) {
                    Some(d) => n.digit(d),
                    None if matches!(c, '\t' | ':') => n.turn(1),
                    None => return false,
                }
            }
            (_, c) => self.field.on_char(c, ctx.hwnd),
        }
        true
    }

    fn on_key(&mut self, key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        if self.typing != Typing::Numbers {
            return self.field().is_some_and(|f| f.on_key(key));
        }
        if !self.field.active() {
            return false;
        }
        let Some(n) = self.numbers() else { return false };
        match key {
            VK_UP => n.step(n.picked, 1),
            VK_DOWN => n.step(n.picked, -1),
            VK_LEFT => n.turn(-1),
            VK_RIGHT => n.turn(1),
            _ => return false,
        }
        true
    }

    fn on_hover(&mut self, x: f32, y: f32) {
        self.pointer = (x, y);
    }

    fn holds_open(&self) -> bool {
        self.field.has_keyboard()
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        let (x, y) = self.pointer;
        if let Some(n) = self.numbers() {
            let Some(i) = n.at(x, y) else { return false };
            n.step(i, delta.signum());
            return true;
        }
        if !self.list.contains(x, y) {
            return false;
        }
        self.scroll = (self.scroll - delta as f32 / 120.0 * WHEEL_STEP).max(0.0);
        true
    }

    fn take_popups(&mut self) -> Vec<PopupKind> {
        std::mem::take(&mut self.popups)
    }

    fn countdown(&self) -> Option<String> {
        let now = now_ms();
        match self.timer.state {
            State::Running { .. } => self.timer.left(now).map(left_text),
            _ => self.stopwatch.runs().then(|| stopwatch::short_text(self.stopwatch.elapsed(now))),
        }
    }

    fn progress(&self) -> Option<f32> {
        matches!(self.timer.state, State::Running { .. }).then(|| self.timer.fraction(now_ms()))
    }

    fn ringing(&self) -> bool {
        !self.ringing.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::timer::MINUTE_MS;

    /// A Monday, 06:30.
    const NOW: i64 = 20_794 * DAY_MIN + 6 * 60 + 30;

    fn city(name: &str, country: &str, zone: &str) -> City {
        City { name: name.into(), region: String::new(), country: country.into(), zone: zone.into(), at: (1.0, 2.0) }
    }

    #[test]
    fn alarms_and_cities_are_there_next_time() {
        let file = kept::test_file("clock-again");
        let mut c = ClockPanel::load(file.clone(), None);
        c.act(&ClockAction::New, NOW);
        c.act(&ClockAction::Day(0), NOW);
        c.draft.as_mut().unwrap().name = "Work".into();
        c.act(&ClockAction::Save, NOW);
        c.add_city(city("Tokyo", "JP", "Asia/Tokyo"));
        c.add_city(city("Tokyo", "JP", "Asia/Tokyo"));
        drop(c);
        let c = ClockPanel::load(file.clone(), None);
        assert_eq!(c.alarms.list.iter().map(|a| (a.name.as_str(), a.minute, a.days)).collect::<Vec<_>>(), [("Work", 7 * 60, 1)]);
        assert_eq!(c.cities, [city("Tokyo", "JP", "Asia/Tokyo")]);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn an_alarm_rings_until_stopped_and_snoozing_brings_it_back() {
        let mut c = ClockPanel::default();
        c.alarms.set(None, 7 * 60, 0, "Work", NOW);
        assert!(!c.say_due(NOW));
        assert!(c.say_due(NOW + 30) && c.ringing() && c.strip_indicator().is_some());
        assert!(matches!(&c.take_popups()[..], [PopupKind::Alarm { title, rings: true, .. }] if title == "Work"));
        c.act(&ClockAction::Snooze, NOW + 31);
        assert!(!c.ringing() && !c.say_due(NOW + 35));
        assert!(c.say_due(NOW + 31 + SNOOZE_MIN) && c.ringing());
        c.act(&ClockAction::Silence, NOW + 40);
        assert!(!c.ringing() && c.alarms.next().is_none());
    }

    #[test]
    fn a_missed_alarm_is_said_but_does_not_ring() {
        let mut c = ClockPanel::default();
        c.alarms.set(None, 7 * 60, 0, "", NOW);
        assert!(c.say_due(NOW + 300) && !c.ringing());
        assert!(matches!(&c.take_popups()[..], [PopupKind::Alarm { title, rings: false, .. }] if title == "Missed alarm"));
    }

    #[test]
    fn two_that_ring_are_stopped_one_after_the_other() {
        let mut c = ClockPanel { length: Numbers::length(60), ..ClockPanel::default() };
        c.act(&ClockAction::StartTimer, NOW);
        assert!(c.countdown().is_some());
        c.timer = c.timer.ended(c.timer.run).unwrap();
        c.ring(Ringing { alarm: None, title: "Time's up".into(), detail: String::new() });
        c.alarms.set(None, 7 * 60, 0, "", NOW);
        c.say_due(NOW + 30);
        assert_eq!(c.silence().map(|r| r.alarm.is_some()), Some(true));
        assert!(c.ringing());
        c.silence();
        assert!(!c.ringing() && c.timer.state == State::Idle);
    }

    #[test]
    fn nothing_is_taken_away_by_a_single_click() {
        let mut c = ClockPanel { cities: vec![city("Paris", "FR", "Europe/Paris"), city("Tokyo", "JP", "Asia/Tokyo")], ..ClockPanel::default() };
        c.act(&ClockAction::RemoveCity(0), NOW);
        assert!(c.cities.len() == 2 && c.asks(&ClockAction::RemoveCity(0)) && !c.asks(&ClockAction::RemoveCity(1)));
        c.act(&ClockAction::RemoveCity(1), NOW);
        assert_eq!(c.cities.len(), 2, "another one is asked about by itself");
        c.act(&ClockAction::RemoveCity(1), NOW);
        assert_eq!(c.cities.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Paris"]);
        c.act(&ClockAction::RemoveCity(0), NOW);
        c.asked_sure.as_mut().unwrap().1 = tick_ms().saturating_sub(60_000);
        assert!(!c.asks(&ClockAction::RemoveCity(0)), "too late");

        c.alarms.set(None, 7 * 60, 0, "", NOW);
        c.act(&ClockAction::Edit(c.alarms.list[0].id), NOW);
        c.act(&ClockAction::Delete, NOW);
        c.act(&ClockAction::Day(0), NOW);
        c.act(&ClockAction::Delete, NOW);
        assert_eq!(c.alarms.list.len(), 1, "anything else takes the question back");
        c.act(&ClockAction::Delete, NOW);
        assert!(c.alarms.list.is_empty() && c.draft.is_none());
    }

    #[test]
    fn an_empty_timer_does_not_start() {
        let mut c = ClockPanel { length: Numbers::length(0), ..ClockPanel::default() };
        c.act(&ClockAction::StartTimer, NOW);
        assert_eq!(c.timer.state, State::Idle);
        c.act(&ClockAction::Length(5), NOW);
        c.act(&ClockAction::StartTimer, NOW);
        assert_eq!(c.timer.total, 5 * MINUTE_MS);
        assert!(c.numbers().is_none(), "nothing to set while it runs");
    }

    #[test]
    #[ignore = "pictures of a change on its way"]
    fn picture_slides_clock() {
        let mut c = ClockPanel { length: Numbers::length(5 * 60), ..ClockPanel::default() };
        c.alarms.set(None, 7 * 60, 0b1_1111, "Work", remind::now());
        crate::ui::motion::reset();
        let shot = |name: &str, c: &mut ClockPanel| {
            crate::ui::motion::frame();
            crate::ui::painter::shot::tab_as(name, PanelId::Clock, |p, area, hits| c.draw(p, area, hits));
        };
        shot("slide-clock-0", &mut c);
        c.page = Page::Timer;
        shot("slide-clock-1", &mut c);
        std::thread::sleep(std::time::Duration::from_millis(70));
        shot("slide-clock-2", &mut c);
    }

    #[test]
    #[ignore = "pictures of a change on its way"]
    fn picture_slides_timer() {
        let mut c = ClockPanel { length: Numbers::length(5 * 60), page: Page::Timer, ..ClockPanel::default() };
        crate::ui::motion::reset();
        let shot = |name: &str, c: &mut ClockPanel| {
            crate::ui::motion::frame();
            crate::ui::painter::shot::tab_as(name, PanelId::Clock, |p, area, hits| c.draw(p, area, hits));
        };
        shot("slide-timer-0", &mut c);
        c.start_timer();
        shot("slide-timer-1", &mut c);
        std::thread::sleep(std::time::Duration::from_millis(70));
        shot("slide-timer-2", &mut c);
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_clock() {
        use crate::widgets::sky::Sky;
        let shot = |name: &str, c: &mut ClockPanel| crate::ui::painter::shot::tab_as(name, PanelId::Clock, |p, area, hits| c.draw(p, area, hits));
        let now = remind::now();
        let mut c = ClockPanel { length: Numbers::length(5 * 60), ..ClockPanel::default() };
        c.alarms.set(None, 7 * 60, 0b1_1111, "Work", now);
        c.alarms.set(None, 9 * 60 + 30, 0b110_0000, "", now);
        c.alarms.set(None, 22 * 60, alarms::EVERY_DAY, "Water the plants", now);
        let off = c.alarms.list[1].id;
        c.alarms.switch(off, now);
        shot("tab-clock", &mut c);
        c.edit(Some(c.alarms.list[0].id), now);
        shot("tab-clock-edit", &mut c);
        c.act(&ClockAction::Delete, now);
        shot("tab-clock-edit-sure", &mut c);
        c.draft = None;
        c.page = Page::World;
        c.cities = vec![city("Paris", "FR", "Europe/Paris"), city("New York", "US", "America/New_York"), city("Tokyo", "JP", "Asia/Tokyo")];
        c.units = TempUnit::Celsius;
        let outside = |temp, sky, is_day| Outside { temp, sky, is_day };
        c.outside = c.cities.iter().cloned().zip([outside(7.0, Sky::Rain, false), outside(-3.0, Sky::Snow, true), outside(11.0, Sky::Clear, true)]).collect();
        shot("tab-clock-world", &mut c);
        c.act(&ClockAction::RemoveCity(1), now);
        shot("tab-clock-world-sure", &mut c);
        c.page = Page::Stopwatch;
        let t = now_ms().saturating_sub(100_000);
        c.stopwatch.start_or_stop(t);
        c.stopwatch.lap_or_reset(t + 31_420);
        c.stopwatch.lap_or_reset(t + 64_980);
        shot("tab-clock-stopwatch", &mut c);
        c.page = Page::Timer;
        shot("tab-clock-timer", &mut c);
        c.act(&ClockAction::StartTimer, now);
        shot("tab-clock-timer-runs", &mut c);
        c.ring(Ringing { alarm: Some(1), title: "Work".into(), detail: time_of(7 * 60) });
        shot("tab-clock-rings", &mut c);
    }
}
