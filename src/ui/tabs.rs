//! The row of panel tabs at the top of the expanded island.

use crate::i18n::tr;
use crate::layout::RectF;
use crate::panels::PanelId;
use crate::ui::hit::{Action, HitRegion};
use crate::config::Rgba;
use crate::ui::painter::{Align, Painter, TextStyle};

pub const TAB_ROW_HEIGHT: f32 = 40.0;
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
    p.round_rect(r, r.h / 2.0, accent);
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

const SLIDE_MS: u64 = 180;

/// Position in tab slots, so the marker follows the row at any width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    slot: f32,
    stretch: f32,
}

impl Marker {
    fn resting(index: usize) -> Self {
        Self { slot: index as f32, stretch: 0.0 }
    }
}

#[derive(Default)]
pub struct TabSlide {
    slide: Option<(Marker, usize, u64)>,
}

impl TabSlide {
    pub fn start(&mut self, old: usize, new: usize, now: u64) {
        // A second wheel step can arrive before the first one finishes.
        let from = self.frame(now).unwrap_or_else(|| Marker::resting(old));
        self.slide = Some((from, new, now));
    }

    pub fn frame(&mut self, now: u64) -> Option<Marker> {
        let (from, to, start) = self.slide?;
        let elapsed = now.saturating_sub(start);
        if elapsed >= SLIDE_MS {
            self.slide = None;
            return None;
        }
        let t = elapsed as f32 / SLIDE_MS as f32;
        let ease = t * t * (3.0 - 2.0 * t);
        let slot = from.slot + (to as f32 - from.slot) * ease;
        let stretch = (4.0 * t * (1.0 - t)).max(from.stretch * (1.0 - ease));
        Some(Marker { slot, stretch })
    }

    pub fn running(&self) -> bool {
        self.slide.is_some()
    }
}

/// The chosen tab's corner, and the row's room at the island's sides.
const TAB_RADIUS: f32 = 6.0;
const ROW_INSET: f32 = 12.0;

/// Where each tab goes when the chosen one is `label` wider for its name:
/// from the left, as the tabs of a rustyfiles window, up to `end` at most.
fn places(full: RectF, end: f32, tabs: usize, active: usize, label: f32) -> Vec<RectF> {
    let room = end - full.x - ROW_INSET - label;
    let step = (room / tabs.max(1) as f32).min(TAB_SIZE + 2.0);
    let left = full.x + ROW_INSET;
    let after = |i: usize| if i > active { label } else { 0.0 };
    (0..tabs).map(|i| RectF { x: left + i as f32 * step + after(i), y: full.y + 8.0, w: step + if i == active { label } else { 0.0 }, h: TAB_SIZE - 2.0 }).collect()
}

/// Draws the tabs from the left, the chosen one with its name on a raised
/// pill, the update button (with `update`) and the settings button at the
/// right, a hairline under them, and returns the remaining area.
pub fn draw_tabs(p: &mut Painter, full: RectF, order: &[PanelId], active: PanelId, marker: Option<Marker>, update: bool, hits: &mut Vec<HitRegion>) -> RectF {
    let theme = p.theme.clone();
    let quiet = |a: u8| Rgba(theme.text.0, theme.text.1, theme.text.2, a);
    let name = tr(active.title());
    let st = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
    let label = p.text_width(name, &st).ceil() + 14.0;
    let at = order.iter().position(|id| *id == active).unwrap_or(0);
    let all = places(full, tabs_end(full, update), order.len(), at, label);
    if let Some(chosen) = all.get(at) {
        let step = chosen.w - label;
        let m = marker.unwrap_or_else(|| Marker::resting(at));
        let pill = RectF { x: full.x + ROW_INSET + m.slot * step - 3.0 * m.stretch, w: chosen.w + 6.0 * m.stretch, ..*chosen };
        p.round_rect(pill, TAB_RADIUS, quiet(0x16));
        p.round_rect_stroke(pill, TAB_RADIUS, 1.0, quiet(0x14));
        p.text(name, RectF { x: chosen.x + step, w: label, ..*chosen }, &st);
    }
    for (&id, r) in order.iter().zip(&all) {
        let selected = id == active;
        let icon = RectF { w: if selected { r.w - label } else { r.w }, ..*r };
        p.icon(id.glyph(), icon, 15.0, if selected { theme.accent } else { theme.subtext });
        hits.push(HitRegion { rect: *r, action: Action::SelectTab(id), drag: false });
    }
    if update {
        draw_update(p, full, all.last().map_or(full.x, |r| r.x + r.w), hits);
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

    #[test]
    fn the_marker_stretches_then_returns_to_rest() {
        let mut slide = TabSlide::default();
        slide.start(1, 5, 100);
        assert_eq!(slide.frame(100), Some(Marker::resting(1)));
        assert_eq!(slide.frame(100 + SLIDE_MS / 2), Some(Marker { slot: 3.0, stretch: 1.0 }));
        assert_eq!(slide.frame(100 + SLIDE_MS), None);
        assert!(!slide.running());
    }

    #[test]
    fn a_quick_reversal_starts_where_the_marker_is() {
        let mut slide = TabSlide::default();
        slide.start(0, 4, 0);
        let now = SLIDE_MS / 2;
        let before = slide.frame(now);
        slide.start(4, 0, now);
        assert_eq!(slide.frame(now), before);
        assert_eq!(slide.frame(now + SLIDE_MS / 2).unwrap().slot, 1.0);
    }

    #[test]
    fn the_buttons_at_the_right_stay_clear_of_the_tabs() {
        for (w, n) in [(560.0, 16), (520.0, 16), (800.0, 16), (520.0, 6), (520.0, 1)] {
            let full = RectF { x: 10.0, y: 0.0, w, h: 260.0 };
            let settings = settings_place(full);
            assert!(settings.x + settings.w <= full.x + w - ROW_INSET, "{w} {n}");
            for update in [false, true] {
                let last = *places(full, tabs_end(full, update), n, 0, 90.0).last().unwrap();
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
        let step = |n| places(full, tabs_end(full, false), n, 0, 90.0)[1].w;
        assert!(step(16) > 16.0 && step(16) < TAB_SIZE);
        assert_eq!(step(4), TAB_SIZE + 2.0);
    }

    #[test]
    fn the_chosen_tab_has_room_for_its_name_and_the_others_make_way() {
        let full = RectF { x: 10.0, y: 0.0, w: 560.0, h: 260.0 };
        for (n, active) in [(10, 3), (16, 0), (16, 15), (1, 0)] {
            let all = places(full, tabs_end(full, false), n, active, 90.0);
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
