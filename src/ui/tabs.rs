//! The row of panel tabs at the top of the expanded island.

use std::time::{Duration, Instant};

use crate::i18n::tr;
use crate::layout::RectF;
use crate::panels::PanelId;
use crate::ui::hit::{Action, HitRegion};
use crate::config::Rgba;
use crate::ui::painter::{Align, Painter, TextStyle};

pub const TAB_ROW_HEIGHT: f32 = 40.0;
/// Down to here the open island is the tabs' (the hairline included), below it the panel's.
pub const TAB_ROW_END: f32 = TAB_ROW_HEIGHT + 6.0;
const TAB_SIZE: f32 = 32.0;
/// The room between a tab's content and the island's sides and bottom.
const PANEL_INSET: f32 = 16.0;

const UPDATE_W: f32 = 64.0;
const ARROW_W: f32 = 24.0;
const INK: Rgba = Rgba(0x10, 0x10, 0x12, 0xFF);

const GLYPH_SETTINGS: char = '\u{E713}';
/// The settings button's width, at the right end of the row.
const SETTINGS_W: f32 = 30.0;
/// Between the tabs and the buttons right of them.
const BUTTON_GAP: f32 = 8.0;

/// The settings button's place.
fn settings_place(full: RectF) -> RectF {
    RectF { x: full.x + full.w - ROW_INSET - SETTINGS_W, y: full.y + 8.0, w: SETTINGS_W, h: TAB_SIZE - 2.0 }
}

/// Where the tabs have to end: left of the settings button, and of the
/// update button's arrow while there is an update.
fn tabs_end(full: RectF, update: bool) -> f32 {
    settings_place(full).x - BUTTON_GAP - if update { ARROW_W + BUTTON_GAP } else { 0.0 }
}

/// The update button's place between the last tab, which ends at `after`,
/// and the settings button: a word, or only an arrow where there is little
/// room.
fn update_place(full: RectF, after: f32, word_w: f32) -> RectF {
    let end = settings_place(full).x - BUTTON_GAP;
    let wide = word_w.max(UPDATE_W);
    let w = if end - after >= wide + BUTTON_GAP { wide } else { ARROW_W };
    RectF { x: end - w, y: full.y + 11.0, w, h: 24.0 }
}

/// A new version can be put in place.
fn draw_update(p: &mut Painter, full: RectF, after: f32, hits: &mut Vec<HitRegion>) {
    let st = TextStyle { size: 11.5, weight: 700, color: INK, align: Align::Center, ..TextStyle::default() };
    let word = tr("Update");
    let r = update_place(full, after, p.text_width(word, &st).ceil() + 20.0);
    let accent = p.theme.accent;
    p.round_rect(r, TAB_RADIUS, accent);
    if r.w < UPDATE_W {
        p.icon('\u{E896}', r, 11.0, INK);
    } else {
        p.text(word, r, &st);
    }
    hits.push(HitRegion { rect: r, action: Action::Update, drag: false });
}

/// Opens Settings, as the right-click menu does. The line sets it apart from
/// the tabs, one of which has a gear too.
fn draw_settings(p: &mut Painter, full: RectF, line: Rgba, hits: &mut Vec<HitRegion>) {
    let r = settings_place(full);
    let ink = p.theme.subtext;
    p.round_rect(RectF { x: r.x - BUTTON_GAP / 2.0, y: r.y + 7.0, w: 1.0, h: r.h - 14.0 }, 0.0, line);
    p.icon(GLYPH_SETTINGS, r, 15.0, ink);
    hits.push(HitRegion { rect: r, action: Action::OpenSettings, drag: false });
}

/// How quickly the row settles (1/s), and when it is there for good.
const SETTLE_RATE: f32 = 26.0;
const SETTLED: Duration = Duration::from_millis(300);

/// The row on its way from one chosen tab to the next. Every tab is open to
/// some extent: 1 for the chosen one, 0 for the others. Each goes there like
/// a critically damped spring, so a second wheel step before the first one
/// is done carries on from the same place at the same speed.
#[derive(Default)]
pub struct TabSlide {
    slide: Option<Slide>,
}

struct Slide {
    /// How far each tab was open at `start`, and how fast that changed (1/s).
    from: Vec<(f32, f32)>,
    to: usize,
    start: Instant,
}

impl Slide {
    fn at(&self, now: Instant) -> Vec<(f32, f32)> {
        let t = now.saturating_duration_since(self.start).as_secs_f32();
        let fade = (-SETTLE_RATE * t).exp();
        let one = |(i, &(open, speed)): (usize, &(f32, f32))| {
            let to = if i == self.to { 1.0 } else { 0.0 };
            let off = open - to;
            let pull = speed + SETTLE_RATE * off;
            (to + (off + pull * t) * fade, (speed - SETTLE_RATE * pull * t) * fade)
        };
        self.from.iter().enumerate().map(one).collect()
    }
}

impl TabSlide {
    /// From tab `old` to `new` among `count`, or on from wherever the row is.
    pub fn start(&mut self, old: usize, new: usize, count: usize, now: Instant) {
        let from = match &self.slide {
            Some(s) if s.from.len() == count => s.at(now),
            _ => (0..count).map(|i| (if i == old { 1.0 } else { 0.0 }, 0.0)).collect(),
        };
        self.slide = Some(Slide { from, to: new, start: now });
    }

    /// The first frame took a while to draw: the time counts from now.
    pub fn begin(&mut self, now: Instant) {
        if let Some(s) = &mut self.slide {
            s.start = now;
        }
    }

    /// How far each tab is open; `None` once the row is at rest.
    pub fn frame(&mut self, now: Instant) -> Option<Vec<f32>> {
        let s = self.slide.as_ref()?;
        if now.saturating_duration_since(s.start) >= SETTLED {
            self.slide = None;
            return None;
        }
        Some(s.at(now).into_iter().map(|(open, _)| open.clamp(0.0, 1.0)).collect())
    }
}

/// The chosen tab's corner, and the row's room at the island's sides.
const TAB_RADIUS: f32 = 6.0;
const ROW_INSET: f32 = 12.0;

/// Where each tab goes, from the left, as the tabs of a rustyfiles window:
/// each is as much wider as `names` says, for (some of) its name. They go up
/// to `end` at most.
fn places(full: RectF, end: f32, names: &[f32]) -> Vec<RectF> {
    let room = end - full.x - ROW_INSET - names.iter().sum::<f32>();
    let step = (room / names.len().max(1) as f32).min(TAB_SIZE + 2.0);
    let mut x = full.x + ROW_INSET;
    let mut next = |name: &f32| {
        let r = RectF { x, y: full.y + 8.0, w: step + name, h: TAB_SIZE - 2.0 };
        x += r.w;
        r
    };
    names.iter().map(&mut next).collect()
}

/// The raised pill's place: on the open tab, or between those that are partly open.
fn pill(all: &[RectF], open: &[f32]) -> Option<RectF> {
    let sum: f32 = open.iter().sum();
    let mean = |v: fn(&RectF) -> f32| all.iter().zip(open).map(|(r, o)| v(r) * o).sum::<f32>() / sum;
    (sum > 0.0).then(|| RectF { x: mean(|r| r.x), w: mean(|r| r.w), ..all[0] })
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let one = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Rgba(one(a.0, b.0), one(a.1, b.1), one(a.2, b.2), one(a.3, b.3))
}

/// What a badge says.
fn badge_text(n: usize) -> String {
    if n > 9 { "9+".into() } else { n.to_string() }
}

/// A count at the top right of a tab's icon.
fn draw_badge(p: &mut Painter, icon: RectF, n: usize) {
    let words = badge_text(n);
    let w = if words.len() > 1 { 18.0 } else { 13.0 };
    let r = RectF { x: icon.x + icon.w / 2.0 + 2.0, y: icon.y - 1.0, w, h: 13.0 };
    p.round_rect(r, r.h / 2.0, crate::ui::confirm::DANGER);
    let st = TextStyle { size: 9.5, weight: 700, color: INK, align: Align::Center, ..TextStyle::default() };
    p.text(&words, r, &st);
}

/// Draws the tabs from the left, the chosen one with its name on a raised
/// pill, the update button (with `update`) and the settings button at the
/// right, a hairline under them, and returns the remaining area. `open`: how
/// far each tab is open while the row moves (`TabSlide::frame`). A click
/// counts for the place where the tab will be.
pub fn draw_tabs(p: &mut Painter, full: RectF, order: &[PanelId], active: PanelId, open: Option<Vec<f32>>, update: bool, badges: &[(PanelId, usize)], hits: &mut Vec<HitRegion>) -> RectF {
    let theme = p.theme.clone();
    let quiet = |a: u8| Rgba(theme.text.0, theme.text.1, theme.text.2, a);
    let st = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
    let rest: Vec<f32> = order.iter().map(|id| if *id == active { 1.0 } else { 0.0 }).collect();
    let open = open.filter(|o| o.len() == order.len()).unwrap_or_else(|| rest.clone());
    let mut width = |i: usize| if open[i] > 0.0 || rest[i] > 0.0 { p.text_width(tr(order[i].title()), &st).ceil() + 14.0 } else { 0.0 };
    let labels: Vec<f32> = (0..order.len()).map(&mut width).collect();
    let names = |open: &[f32]| labels.iter().zip(open).map(|(l, o)| l * o).collect::<Vec<f32>>();
    let end = tabs_end(full, update);
    let settled = places(full, end, &names(&rest));
    for (&id, &rect) in order.iter().zip(&settled) {
        hits.push(HitRegion { rect, action: Action::SelectTab(id), drag: false });
    }
    let shown = names(&open);
    let all = places(full, end, &shown);
    if let Some(pill) = pill(&all, &open) {
        p.round_rect(pill, TAB_RADIUS, quiet(0x16));
        p.round_rect_stroke(pill, TAB_RADIUS, 1.0, quiet(0x14));
    }
    for (i, (&id, r)) in order.iter().zip(&all).enumerate() {
        let icon = RectF { w: r.w - shown[i], ..*r };
        p.icon(id.glyph(), icon, 15.0, mix(theme.subtext, theme.accent, open[i]));
        if open[i] > 0.0 {
            // The whole name, cut where the tab ends for now.
            let color = Rgba(theme.text.0, theme.text.1, theme.text.2, (theme.text.3 as f32 * open[i]).round() as u8);
            let x = icon.x + icon.w;
            p.push_clip(RectF { x, w: shown[i], ..*r });
            p.text(tr(id.title()), RectF { x, w: labels[i], ..*r }, &TextStyle { color, ..st });
            p.pop_clip();
        }
        if let Some((_, n)) = badges.iter().find(|(tab, n)| *tab == id && *n > 0) {
            draw_badge(p, icon, *n);
        }
    }
    if update {
        draw_update(p, full, settled.last().map_or(full.x, |r| r.x + r.w), hits);
    }
    draw_settings(p, full, quiet(0x24), hits);
    p.round_rect(RectF { x: full.x + ROW_INSET, y: full.y + TAB_ROW_HEIGHT + 3.0, w: full.w - 2.0 * ROW_INSET, h: 1.0 }, 0.0, quiet(0x12));
    // The same room at the sides and below (#22).
    let top = TAB_ROW_HEIGHT + 14.0;
    RectF { x: full.x + PANEL_INSET, y: full.y + top, w: full.w - 2.0 * PANEL_INSET, h: full.h - top - PANEL_INSET }
}

/// One wheel notch (Windows' WHEEL_DELTA).
const NOTCH: i32 = 120;

/// Turns wheel and touchpad steps into tab moves: one tab per notch, so a
/// swipe goes as far as the fingers do.
#[derive(Default)]
pub struct TabWheel {
    acc: i32,
}

impl TabWheel {
    /// Adds `delta` (positive: towards the next tab); returns how many tabs
    /// to move.
    pub fn turn(&mut self, delta: i32) -> i32 {
        // Turning back drops what was left of the other way.
        if delta.signum() == -self.acc.signum() {
            self.acc = 0;
        }
        self.acc += delta;
        let steps = self.acc / NOTCH;
        self.acc -= steps * NOTCH;
        steps
    }
}

/// The tab `step` away from `active` among `count`, stopping at the ends.
pub fn step_tab(active: usize, count: usize, step: i32) -> usize {
    (active as i64 + step as i64).clamp(0, count.saturating_sub(1) as i64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: RectF = RectF { x: 10.0, y: 0.0, w: 560.0, h: 260.0 };

    /// `n` tabs, of which the chosen one has a name.
    fn named(n: usize, active: usize) -> Vec<f32> {
        (0..n).map(|i| if i == active { 90.0 } else { 0.0 }).collect()
    }

    #[test]
    fn the_row_goes_from_one_tab_to_the_next_without_a_jump() {
        let t0 = Instant::now();
        let mut slide = TabSlide::default();
        slide.start(1, 5, 8, t0);
        let mut last = slide.frame(t0).unwrap();
        assert_eq!(last, [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        // At 60 Hz, up to where it rests.
        for k in 1..18 {
            let open = slide.frame(t0 + Duration::from_micros(16_667 * k)).unwrap();
            assert!(open[5] > last[5] && open[1] < last[1] && open[5] - last[5] < 0.2, "frame {k}");
            assert!((open.iter().sum::<f32>() - 1.0).abs() < 0.001);
            last = open;
        }
        assert!(last[5] > 0.99, "nothing left to jump when it rests: {}", last[5]);
        assert_eq!(slide.frame(t0 + SETTLED), None);
        assert_eq!(slide.frame(t0 + SETTLED), None);
    }

    #[test]
    fn another_tab_on_the_way_carries_on_from_there() {
        let (t0, ms) = (Instant::now(), Duration::from_millis);
        for to in [0, 7] {
            let mut slide = TabSlide::default();
            slide.start(0, 4, 8, t0);
            let before = slide.frame(t0 + ms(59)).unwrap();
            let at = slide.frame(t0 + ms(60)).unwrap();
            slide.start(4, to, 8, t0 + ms(60));
            assert_eq!(slide.frame(t0 + ms(60)).unwrap(), at);
            // Still as fast as it was, the way it was going.
            let after = slide.frame(t0 + ms(61)).unwrap();
            let (was, is) = (at[4] - before[4], after[4] - at[4]);
            assert!((was - is).abs() < 0.2 * was, "{was} then {is}");
            assert!(slide.frame(t0 + ms(60 + 299)).unwrap()[to] > 0.98);
        }
    }

    #[test]
    fn a_slow_first_frame_takes_nothing_off_the_way() {
        let t0 = Instant::now();
        let mut slide = TabSlide::default();
        slide.start(0, 1, 2, t0);
        slide.begin(t0 + SETTLED);
        assert_eq!(slide.frame(t0 + SETTLED).unwrap(), [1.0, 0.0]);
    }

    #[test]
    fn the_pill_is_on_the_open_tab_or_between_two() {
        let all = places(FULL, FULL.x + FULL.w, &[0.0, 40.0, 0.0, 40.0]);
        assert_eq!(pill(&all, &[0.0, 1.0, 0.0, 0.0]), Some(all[1]));
        assert_eq!(pill(&all, &[0.0, 0.5, 0.0, 0.5]).unwrap().x, (all[1].x + all[3].x) / 2.0);
        assert_eq!(pill(&[], &[]), None);
    }

    #[test]
    fn the_buttons_at_the_right_stay_clear_of_the_tabs() {
        for (w, n) in [(560.0, 16), (520.0, 16), (800.0, 16), (520.0, 6), (520.0, 1)] {
            let full = RectF { x: 10.0, y: 0.0, w, h: 260.0 };
            let settings = settings_place(full);
            assert!(settings.x + settings.w <= full.x + w - ROW_INSET, "{w} {n}");
            for update in [false, true] {
                let last = *places(full, tabs_end(full, update), &named(n, 0)).last().unwrap();
                assert!(last.x + last.w <= settings.x - BUTTON_GAP + 0.01, "{w} {n} {update}");
                if update {
                    let r = update_place(full, last.x + last.w, UPDATE_W);
                    assert!(r.x >= last.x + last.w && r.x + r.w <= settings.x, "{w} {n}");
                }
            }
        }
    }

    #[test]
    fn the_update_button_has_its_word_where_there_is_room() {
        let full = RectF { x: 0.0, y: 0.0, w: 560.0, h: 260.0 };
        assert_eq!(update_place(full, 300.0, 80.0).w, 80.0);
        assert_eq!(update_place(full, tabs_end(full, true), 80.0).w, ARROW_W);
    }

    #[test]
    fn many_tabs_move_together_and_few_dont_spread() {
        let full = RectF { x: 10.0, y: 0.0, w: 520.0, h: 260.0 };
        let step = |n| places(full, tabs_end(full, false), &named(n, 0))[1].w;
        assert!(step(16) > 16.0 && step(16) < TAB_SIZE);
        assert_eq!(step(4), TAB_SIZE + 2.0);
    }

    #[test]
    fn the_chosen_tab_has_room_for_its_name_and_the_others_make_way() {
        let full = RectF { x: 10.0, y: 0.0, w: 560.0, h: 260.0 };
        for (n, active) in [(10, 3), (16, 0), (16, 15), (1, 0)] {
            let all = places(full, tabs_end(full, false), &named(n, active));
            assert!(all.windows(2).all(|w| (w[0].x + w[0].w - w[1].x).abs() < 0.01), "{n}: side by side");
            let last = all.last().unwrap();
            assert!(all[active].w > 90.0 && last.x + last.w <= full.x + full.w - ROW_INSET + 0.01, "{n}");
        }
    }

    #[test]
    fn one_wheel_notch_moves_one_tab_and_stops_at_the_ends() {
        let mut w = TabWheel::default();
        assert_eq!(w.turn(120), 1);
        assert_eq!(step_tab(0, 5, 1), 1);
        assert_eq!(step_tab(4, 5, 1), 4);
        assert_eq!(step_tab(0, 5, -1), 0);
        assert_eq!(step_tab(3, 5, -1), 2);
    }

    #[test]
    fn a_touchpad_swipe_moves_as_far_as_the_fingers_go() {
        let mut w = TabWheel::default();
        // 750 in small steps: six tabs, as six wheel notches would.
        let moved: i32 = (0..30).map(|_| w.turn(-25)).sum();
        assert_eq!(moved, -6);
        // Turning back starts afresh, without the rest of the last swipe.
        let back: i32 = (0..10).map(|_| w.turn(25)).sum();
        assert_eq!(back, 2);
    }

    #[test]
    fn a_fast_wheel_spin_moves_one_tab_per_notch() {
        let mut w = TabWheel::default();
        let moved: i32 = (0..5).map(|_| w.turn(120)).sum();
        assert_eq!(moved, 5);
        // Windows may join a fast spin's notches into one message.
        assert_eq!(w.turn(360), 3);
        assert_eq!(w.turn(-120), -1);
        // A wheel notch right after a touchpad swipe still counts.
        let mut w = TabWheel::default();
        let _: i32 = (0..8).map(|_| w.turn(25)).sum();
        assert_eq!(w.turn(120), 1);
    }

    #[test]
    fn a_small_nudge_moves_no_tab() {
        let mut w = TabWheel::default();
        assert_eq!(w.turn(40) + w.turn(40), 0);
    }
}
