//! Nothing is taken away by a single click: the first one turns the button
//! into a question in red, and only a second one on it soon after does it.

use crate::clipboard::panel::{clear_confirmed, tick_ms};
use crate::config::Rgba;
use crate::ui::motion;
use crate::layout::RectF;
use crate::ui::painter::{Align, CONTROL_RADIUS, Painter, TextStyle};

/// What takes something away, and what went wrong.
pub const DANGER: Rgba = Rgba(0xFF, 0x6B, 0x62, 0xFF);
/// How often a tab that asks looks whether the question is over.
pub const ASKING_MS: u32 = 500;

const TEXT: f32 = 11.5;
const MOST_H: f32 = 24.0;

/// What was clicked once and waits for the second click.
#[derive(Debug)]
pub struct Confirm<T> {
    asked: Option<(T, u64)>,
}

impl<T> Default for Confirm<T> {
    fn default() -> Self {
        Confirm { asked: None }
    }
}

impl<T: PartialEq> Confirm<T> {
    /// A click on what takes `what` away; true for the second one, which does it.
    pub fn click(&mut self, what: T) -> bool {
        self.click_at(what, tick_ms())
    }

    fn click_at(&mut self, what: T, now: u64) -> bool {
        let sure = self.asks_at(&what, now);
        self.asked = (!sure).then_some((what, now));
        sure
    }

    /// Whether the question is about `what`.
    pub fn asks(&self, what: &T) -> bool {
        self.asks_at(what, tick_ms())
    }

    fn asks_at(&self, what: &T, now: u64) -> bool {
        self.asked.as_ref().is_some_and(|(of, at)| of == what && clear_confirmed(Some(*at), now))
    }

    /// Whether there is a question on show.
    pub fn asking(&self) -> bool {
        self.asked.is_some()
    }

    /// Takes the question back.
    pub fn forget(&mut self) {
        self.asked = None;
    }

    /// Takes it back once it has stood long enough.
    pub fn look(&mut self) {
        if !self.asked.as_ref().is_some_and(|(_, at)| clear_confirmed(Some(*at), tick_ms())) {
            self.forget();
        }
    }
}

/// How wide `question` draws `words` in the place of `button`.
pub fn question_w(p: &Painter, button: RectF, words: &str) -> f32 {
    let st = TextStyle { size: TEXT, weight: 600, ..TextStyle::default() };
    (p.text_width(words, &st).ceil() + 20.0).max(button.w)
}

/// The question in the place of `button`, over it and to its left; returns
/// where it is, for the second click.
pub fn question(p: &mut Painter, button: RectF, words: &str) -> RectF {
    let w = question_w(p, button, words);
    let h = button.h.min(MOST_H);
    // It grows out of the button it takes the place of.
    let k = motion::appear(motion::key(words), motion::now());
    let w = button.w.min(w) + (w - button.w.min(w)) * k;
    let r = RectF { x: button.x + button.w - w, y: button.y + (button.h - h) / 2.0, w, h };
    alert(p, r, words);
    r
}

/// A button that takes something away or ends it, filling `r`.
pub fn alert(p: &mut Painter, r: RectF, words: &str) {
    p.round_rect(r, CONTROL_RADIUS, Rgba(DANGER.0, DANGER.1, DANGER.2, 0x26));
    p.round_rect_stroke(r, CONTROL_RADIUS, 1.0, Rgba(DANGER.0, DANGER.1, DANGER.2, 0x66));
    p.text(words, r, &TextStyle { size: TEXT, weight: 600, color: DANGER, align: Align::Center, ..TextStyle::default() });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_second_click_on_the_same_thing_soon_after_does_it() {
        let mut c = Confirm::default();
        assert!(!c.click_at(1, 5_000) && c.asks_at(&1, 5_100) && !c.asks_at(&2, 5_100));
        assert!(c.click_at(1, 6_000), "the second click");
        assert!(!c.asking() && !c.click_at(1, 6_100), "and it asks again the next time");
        assert!(!c.click_at(2, 6_200), "another one is asked about by itself");
        assert!(!c.click_at(1, 6_300));
        assert!(!c.click_at(1, 60_000), "too late: it asks again");
    }

    #[test]
    fn a_question_can_be_taken_back() {
        let mut c = Confirm::default();
        c.click(());
        c.look();
        assert!(c.asks(&()));
        c.forget();
        assert!(!c.click(()));
    }
}
