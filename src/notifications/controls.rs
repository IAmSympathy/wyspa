//! A notification's picture, buttons and lists, drawn the same in the tab's
//! rows and in the popup, and what has been chosen in the lists.

use std::cell::RefCell;
use std::collections::HashMap;

use super::panel::NotifAction;
use super::toast::{Picture, Toast};
use crate::layout::RectF;
use crate::ui::app_icons::{self, PICTURE};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, CONTROL_RADIUS, Painter, TextStyle, ink_on};

/// The height of the row of buttons (DIP).
pub const ROW_H: f32 = 26.0;
const SPACE: f32 = 6.0;
const GLYPH_DOWN: char = '\u{E70D}';
/// The app's own picture, in the corner of the sender's.
const BADGE: f32 = 16.0;

const GLYPH_DONE: char = '\u{E73E}';
/// A pressed button shows that it was, for this long, then its notification
/// goes over this long.
const PRESSED_MS: u64 = 450;
const EXIT_MS: u64 = 300;

/// A notification on its way out: one of its buttons, its × or Clear all.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Leaving {
    /// The button pressed; None when it was only cleared.
    pub button: Option<usize>,
    /// How far it has gone, 0 while the button shows it was pressed, to 1.
    pub gone: f32,
}

/// How far a notification has gone, `ms` after its button was pressed.
fn gone_at(ms: u64) -> f32 {
    let t = ms.saturating_sub(PRESSED_MS) as f32 / EXIT_MS as f32;
    // Slowly at first, then faster.
    t.min(1.0).powi(2)
}

/// What can be pressed in that row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ctl {
    /// Shows a list's choices, in the row's place.
    Choose(u8),
    /// The list, and which of its choices.
    Pick(u8, u8),
    Button(u8),
}

#[derive(Clone, Debug, Default)]
struct Picks {
    /// The choice picked in each list that was changed.
    values: HashMap<usize, usize>,
    /// The list whose choices show.
    open: Option<usize>,
}

thread_local! {
    /// By notification: the button pressed and when.
    static LEAVING: RefCell<HashMap<u32, (Option<usize>, u64)>> = RefCell::new(HashMap::new());
    /// By notification.
    static PICKS: RefCell<HashMap<u32, Picks>> = RefCell::new(HashMap::new());
}

fn picks(id: u32) -> Picks {
    PICKS.with_borrow(|p| p.get(&id).cloned().unwrap_or_default())
}

fn picked(p: &Picks, toast: &Toast, list: usize) -> usize {
    let c = &toast.choices[list];
    p.values.get(&list).copied().filter(|i| *i < c.options.len()).unwrap_or(c.default)
}

/// The button `button` of the notification `id` was pressed at `now`.
pub fn leave(id: u32, button: usize, now: u64) {
    start(id, Some(button), now);
}

/// Between one row and the next when all are cleared, and how many wait.
const STAGGER_MS: u64 = 45;
const STAGGERED: usize = 6;

/// The notification `id` was cleared at `now`: it goes at once, or a moment
/// after the `place` ones above it.
pub fn sweep(id: u32, place: usize, now: u64) {
    let later = place.min(STAGGERED) as u64 * STAGGER_MS;
    start(id, None, (now + later).saturating_sub(PRESSED_MS));
}

fn start(id: u32, button: Option<usize>, at: u64) {
    LEAVING.with_borrow_mut(|l| {
        l.entry(id).or_insert((button, at));
    });
}

pub fn leaving(id: u32, now: u64) -> Option<Leaving> {
    LEAVING.with_borrow(|l| l.get(&id).map(|(button, at)| Leaving { button: *button, gone: gone_at(now.saturating_sub(*at)) }))
}

/// Whether any is on its way out: the island is drawn anew until none is.
pub fn any_leaving() -> bool {
    LEAVING.with_borrow(|l| !l.is_empty())
}

/// Those that have gone by `now`.
pub fn gone(now: u64) -> Vec<u32> {
    LEAVING.with_borrow(|l| l.iter().filter(|(_, (_, at))| now.saturating_sub(*at) >= PRESSED_MS + EXIT_MS).map(|(id, _)| *id).collect())
}

/// It has been taken away.
pub fn forget(id: u32) {
    LEAVING.with_borrow_mut(|l| l.remove(&id));
}

/// A list was opened or a choice made. A button is for the caller.
pub fn press(id: u32, ctl: Ctl) {
    PICKS.with_borrow_mut(|all| {
        let p = all.entry(id).or_default();
        match ctl {
            Ctl::Choose(list) => p.open = Some(list.into()),
            Ctl::Pick(list, option) => {
                p.values.insert(list.into(), option.into());
                p.open = None;
            }
            Ctl::Button(_) => {}
        }
    });
}

/// (list's id, chosen id) for each list: what a button sends.
pub fn chosen(id: u32, toast: &Toast) -> Vec<(String, String)> {
    let p = picks(id);
    toast.choices.iter().enumerate().filter_map(|(n, c)| c.options.get(picked(&p, toast, n)).map(|(v, _)| (c.id.clone(), v.clone()))).collect()
}

/// Drops what was chosen in notifications that are gone.
pub fn keep(still: impl Fn(u32) -> bool) {
    PICKS.with_borrow_mut(|p| p.retain(|id, _| still(*id) || leaving(*id, 0).is_some()));
}

/// What `wanted` become in `room`, spaces between them: cut evenly, the
/// narrow ones kept whole.
fn widths(wanted: &[f32], room: f32) -> Vec<f32> {
    let room = room - SPACE * wanted.len().saturating_sub(1) as f32;
    let mut order: Vec<usize> = (0..wanted.len()).collect();
    order.sort_by(|a, b| wanted[*a].total_cmp(&wanted[*b]));
    let (mut out, mut left) = (vec![0.0; wanted.len()], room.max(0.0));
    for (done, i) in order.into_iter().enumerate() {
        out[i] = wanted[i].min(left / (wanted.len() - done) as f32);
        left -= out[i];
    }
    out
}

/// The lists and buttons of the notification `id`, in the row `r`.
pub fn draw(p: &mut Painter, r: RectF, id: u32, toast: &Toast, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    let st = TextStyle { size: 11.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
    let state = picks(id);
    let pressed = leaving(id, crate::clipboard::panel::tick_ms()).and_then(|l| l.button);
    // (words, what it does, whether it is a list, whether it is the choice made)
    let items: Vec<(String, Ctl, bool, bool)> = match state.open.filter(|n| *n < toast.choices.len() && pressed.is_none()) {
        Some(n) => {
            let now = picked(&state, toast, n);
            toast.choices[n].options.iter().enumerate().map(|(o, (_, words))| (words.clone(), Ctl::Pick(n as u8, o as u8), false, o == now)).collect()
        }
        None => {
            let lists = toast.choices.iter().enumerate().map(|(n, c)| {
                let words = c.options.get(picked(&state, toast, n)).map_or("", |(_, w)| w);
                let words = if c.title.is_empty() { words.to_string() } else { format!("{}: {words}", c.title) };
                (words, Ctl::Choose(n as u8), true, false)
            });
            let buttons = toast.buttons.iter().enumerate().map(|(n, b)| (b.label.clone(), Ctl::Button(n as u8), false, false));
            lists.chain(buttons).collect()
        }
    };
    let wanted: Vec<f32> = items
        .iter()
        .map(|(words, ctl, list, _)| {
            // Room for the check mark of the one pressed.
            let mark = if pressed.is_some_and(|n| *ctl == Ctl::Button(n as u8)) { 18.0 } else { 0.0 };
            p.text_width(words, &st).ceil() + mark + if *list { 34.0 } else { 22.0 }
        })
        .collect();
    let mut x = r.x;
    for ((words, ctl, list, on), w) in items.iter().zip(widths(&wanted, r.w)) {
        let b = RectF { x, w, ..r };
        x += w + SPACE;
        // One was pressed: it says so, and nothing else takes a click.
        if let Some(pressed) = pressed {
            if *ctl == Ctl::Button(pressed as u8) {
                let ink = ink_on(theme.accent);
                p.round_rect(b, CONTROL_RADIUS, theme.accent);
                let room = (b.w - 26.0).max(0.0);
                let tw = (p.text_width(words, &st).ceil() + 2.0).min(room);
                let left = b.x + (b.w - tw - 18.0) / 2.0;
                p.icon(GLYPH_DONE, RectF { x: left, w: 14.0, ..b }, 11.0, ink);
                p.text(words, RectF { x: left + 18.0, w: tw, ..b }, &TextStyle { color: ink, ..st });
            } else {
                p.button(b);
                p.text(words, RectF { x: b.x + 4.0, w: (b.w - 8.0).max(0.0), ..b }, &TextStyle { color: theme.subtext, ..st });
            }
            continue;
        }
        if *on {
            p.chosen(b);
        } else {
            p.button(b);
        }
        let arrow = if *list { 16.0 } else { 0.0 };
        p.text(words, RectF { x: b.x + 4.0, w: (b.w - 8.0 - arrow).max(0.0), ..b }, &st);
        if *list {
            p.icon(GLYPH_DOWN, RectF { x: b.x + b.w - 20.0, w: 16.0, ..b }, 8.0, theme.subtext);
        }
        hits.push(HitRegion { rect: b, action: Action::Notif(NotifAction::Press(id, *ctl)), drag: false });
    }
}

/// The sender's picture filling `tile`, with the app's in its bottom right
/// corner, as Android shows them. False until the picture is ready.
pub fn draw_sender(p: &mut Painter, tile: RectF, aumid: &str, picture: &Picture) -> bool {
    let Some(bmp) = app_icons::get(&format!("{PICTURE}{}", picture.src)) else { return false };
    let radius = if picture.round { tile.w / 2.0 } else { 8.0 };
    p.image(&bmp, tile, radius);
    if let Some(app) = app_icons::get(aumid) {
        let b = RectF { x: tile.x + tile.w - BADGE + 4.0, y: tile.y + tile.h - BADGE + 4.0, w: BADGE, h: BADGE };
        let back = p.theme.tint;
        p.circle(b.x + BADGE / 2.0, b.y + BADGE / 2.0, BADGE / 2.0 + 1.5, crate::config::Rgba(back.0, back.1, back.2, 0xFF));
        p.scaled_image(&app, b);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notifications::toast::Choice;

    #[test]
    fn a_pressed_notification_shows_it_and_then_goes() {
        leave(90_002, 1, 1_000);
        leave(90_002, 0, 1_200);
        assert_eq!(leaving(90_002, 1_300), Some(Leaving { button: Some(1), gone: 0.0 }), "the first press counts");
        assert!(gone(1_000 + PRESSED_MS).is_empty());
        let half = leaving(90_002, 1_000 + PRESSED_MS + EXIT_MS / 2).map(|l| l.gone);
        assert!(half.is_some_and(|g| g > 0.2 && g < 0.3), "{half:?}");
        assert_eq!(gone(1_000 + PRESSED_MS + EXIT_MS), [90_002]);
        forget(90_002);
        assert!(!any_leaving());
    }

    #[test]
    fn a_cleared_one_goes_at_once_and_the_next_one_after_it() {
        sweep(90_003, 0, 10_000);
        sweep(90_004, 2, 10_000);
        let at = |id, ms| leaving(id, ms).map(|l| (l.button, l.gone > 0.0));
        assert_eq!(at(90_003, 10_040), Some((None, true)));
        assert_eq!(at(90_004, 10_040), Some((None, false)));
        assert_eq!(gone(10_000 + EXIT_MS), [90_003]);
        forget(90_003);
        forget(90_004);
    }

    #[test]
    fn narrow_buttons_keep_their_words_when_there_is_no_room() {
        assert_eq!(widths(&[40.0, 60.0], 300.0), [40.0, 60.0]);
        assert_eq!(widths(&[200.0, 40.0, 200.0], 252.0), [100.0, 40.0, 100.0]);
        assert!(widths(&[], 100.0).is_empty());
    }

    #[test]
    fn what_is_picked_is_what_a_button_sends() {
        let options = vec![("5".to_string(), "5 min".to_string()), ("60".into(), "1 h".into())];
        let toast = Toast { choices: vec![Choice { id: "when".into(), title: String::new(), options, default: 0 }], ..Toast::default() };
        assert_eq!(chosen(90_001, &toast), [("when".to_string(), "5".to_string())]);
        press(90_001, Ctl::Choose(0));
        press(90_001, Ctl::Pick(0, 1));
        assert_eq!(chosen(90_001, &toast), [("when".to_string(), "60".to_string())]);
        assert_eq!(picks(90_001).open, None);
        keep(|_| false);
        assert_eq!(chosen(90_001, &toast)[0].1, "5");
    }
}
