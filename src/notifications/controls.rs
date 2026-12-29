//! A notification's picture, buttons and lists, drawn the same in the tab's
//! rows and in the popup, and what has been chosen in the lists.

use std::cell::RefCell;
use std::collections::HashMap;

use super::panel::NotifAction;
use super::toast::{Picture, Toast};
use crate::layout::RectF;
use crate::ui::app_icons::{self, PICTURE};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

/// The height of the row of buttons (DIP).
pub const ROW_H: f32 = 26.0;
const SPACE: f32 = 6.0;
const GLYPH_DOWN: char = '\u{E70D}';
/// The app's own picture, in the corner of the sender's.
const BADGE: f32 = 16.0;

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
    PICKS.with_borrow_mut(|p| p.retain(|id, _| still(*id)));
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
    // (words, what it does, whether it is a list, whether it is the choice made)
    let items: Vec<(String, Ctl, bool, bool)> = match state.open.filter(|n| *n < toast.choices.len()) {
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
    let wanted: Vec<f32> = items.iter().map(|(words, _, list, _)| p.text_width(words, &st).ceil() + if *list { 34.0 } else { 22.0 }).collect();
    let mut x = r.x;
    for ((words, ctl, list, on), w) in items.iter().zip(widths(&wanted, r.w)) {
        let b = RectF { x, w, ..r };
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
        x += w + SPACE;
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
