//! Numbers side by side to set a time with (hours, minutes, seconds): by
//! their arrows, the wheel, the arrow keys or by typing.

use crate::config::Rgba;
use crate::ui::motion;
use crate::layout::RectF;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

use super::panel::ClockAction;

pub const COLUMN_W: f32 = 56.0;
const COLON_W: f32 = 12.0;
const ARROW_H: f32 = 18.0;
const DIGITS_H: f32 = 40.0;
pub const HEIGHT: f32 = DIGITS_H + 2.0 * ARROW_H;

const GLYPH_UP: char = '\u{E70E}';
const GLYPH_DOWN: char = '\u{E70D}';

/// One number: 0 up to `limit`, without it.
#[derive(Clone, Debug, PartialEq)]
struct Column {
    value: u32,
    limit: u32,
    /// Hours shown as 12, 1 .. 11, with "PM" elsewhere.
    half_day: bool,
}

impl Column {
    fn shown(&self) -> u32 {
        if self.half_day { (self.value + 11) % 12 + 1 } else { self.value }
    }

    /// The largest number that can be typed.
    fn largest(&self) -> u32 {
        if self.half_day { 12 } else { self.limit - 1 }
    }

    fn put(&mut self, shown: u32) {
        self.value = if self.half_day { shown % 12 + self.value / 12 * 12 } else { shown };
    }
}

#[derive(Clone, Default, Debug)]
pub struct Numbers {
    columns: Vec<Column>,
    /// The one the keys go to, and what was typed there so far.
    pub picked: usize,
    typed: Option<u32>,
    /// As drawn last, for the wheel.
    areas: Vec<RectF>,
}

impl Numbers {
    /// A time of day (minutes from midnight), with hours up to 12 or 24.
    pub fn time(minute: u16, half_day: bool) -> Numbers {
        let hour = Column { value: u32::from(minute / 60), limit: 24, half_day };
        Numbers { columns: vec![hour, Column { value: u32::from(minute % 60), limit: 60, half_day: false }], ..Numbers::default() }
    }

    /// Hours, minutes and seconds.
    pub fn length(seconds: u32) -> Numbers {
        let c = |value, limit| Column { value, limit, half_day: false };
        Numbers { columns: vec![c(seconds / 3600, 100), c(seconds / 60 % 60, 60), c(seconds % 60, 60)], picked: 1, ..Numbers::default() }
    }

    /// The minutes of a `time`, the seconds of a `length`.
    pub fn total(&self) -> u32 {
        self.columns.iter().fold(0, |t, c| t * 60 + c.value)
    }

    pub fn pick(&mut self, i: usize) {
        self.picked = i.min(self.columns.len().saturating_sub(1));
        self.typed = None;
    }

    /// To the next column (or the one before), round from the last to the first.
    pub fn turn(&mut self, by: isize) {
        let n = self.columns.len().max(1) as isize;
        self.pick((self.picked as isize + by).rem_euclid(n) as usize);
    }

    pub fn step(&mut self, i: usize, by: i32) {
        self.typed = None;
        if let Some(c) = self.columns.get_mut(i) {
            c.value = (c.value as i32 + by).rem_euclid(c.limit as i32) as u32;
        }
    }

    /// Morning to afternoon and back.
    pub fn other_half(&mut self) {
        self.step(0, 12);
    }

    /// A typed digit; once no other fits, the next one goes to the next column.
    pub fn digit(&mut self, d: u32) {
        let last = self.picked + 1 >= self.columns.len();
        let Some(c) = self.columns.get_mut(self.picked) else { return };
        let n = self.typed.map_or(d, |t| t * 10 + d);
        let n = if n > c.largest() { d } else { n };
        c.put(n);
        if self.typed.is_some() || n * 10 > c.largest() {
            self.typed = None;
            if !last {
                self.picked += 1;
            }
        } else {
            self.typed = Some(n);
        }
    }

    /// The column at a point.
    pub fn at(&self, x: f32, y: f32) -> Option<usize> {
        self.areas.iter().position(|r| r.contains(x, y))
    }

    pub fn width(&self) -> f32 {
        let n = self.columns.len() as f32;
        n * COLUMN_W + (n - 1.0).max(0.0) * COLON_W
    }

    /// From (`x`, `y`), `width` by `HEIGHT`; the picked one marked while `keys` go there.
    pub fn draw(&mut self, p: &mut Painter, x: f32, y: f32, keys: bool, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let big = TextStyle { size: 30.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
        self.areas.clear();
        for (i, c) in self.columns.iter().enumerate() {
            let col = RectF { x: x + i as f32 * (COLUMN_W + COLON_W), y, w: COLUMN_W, h: HEIGHT };
            self.areas.push(col);
            let digits = RectF { y: y + ARROW_H, h: DIGITS_H, ..col };
            if keys && i == self.picked {
                p.round_rect(digits, 6.0, Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0x40));
            }
            // The next number rolls in from below, the one before from above.
            let name = ["number-0", "number-1", "number-2"][i.min(2)];
            let value = i64::from(c.shown());
            // (from the last one round to the first is still onwards)
            let round = motion::shown(name).is_some_and(|was| (value - was).abs() * 2 > i64::from(c.limit));
            let (new, old) = motion::film(name, value, digits, (0.0, if round { -DIGITS_H } else { DIGITS_H }), motion::now());
            p.push_clip(digits);
            if let Some((was, at)) = old {
                p.text(&format!("{was:02}"), at, &big);
            }
            p.text(&format!("{value:02}"), new, &big);
            p.pop_clip();
            hits.push(HitRegion { rect: digits, action: Action::Clock(ClockAction::Pick(i)), drag: false });
            for (glyph, top, by) in [(GLYPH_UP, y, 1), (GLYPH_DOWN, y + ARROW_H + DIGITS_H, -1)] {
                let r = RectF { y: top, h: ARROW_H, ..col };
                p.icon(glyph, r, 10.0, theme.subtext);
                hits.push(HitRegion { rect: r, action: Action::Clock(ClockAction::Step(i, by)), drag: false });
            }
            if i > 0 {
                p.text(":", RectF { x: col.x - COLON_W, w: COLON_W, ..digits }, &TextStyle { size: 26.0, color: theme.subtext, ..big });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_fill_one_number_after_the_other() {
        let mut n = Numbers::time(0, false);
        for d in [0, 7, 4, 5] {
            n.digit(d);
        }
        assert_eq!((n.total(), n.picked), (7 * 60 + 45, 1));
        n.pick(0);
        // No hour starts with 9: the minutes come next.
        for d in [9, 3, 0] {
            n.digit(d);
        }
        assert_eq!(n.total(), 9 * 60 + 30);
        n.pick(0);
        n.digit(2);
        n.digit(7);
        assert_eq!(n.total(), 7 * 60 + 30, "there is no 27: a 7 then");
    }

    #[test]
    fn with_a_12_hour_clock_the_half_of_the_day_stays() {
        let mut n = Numbers::time(13 * 60 + 5, true);
        assert_eq!(n.columns[0].shown(), 1);
        n.digit(1);
        n.digit(2);
        assert_eq!(n.total(), 12 * 60 + 5, "12 PM is noon");
        n.other_half();
        assert_eq!((n.total(), n.columns[0].shown()), (5, 12));
        n.pick(0);
        n.digit(7);
        assert_eq!(n.total(), 7 * 60 + 5);
    }

    #[test]
    fn steps_go_round() {
        let mut n = Numbers::length(3_661);
        assert_eq!(n.total(), 3_661);
        n.step(2, -2);
        assert_eq!(n.total(), 3_600 + 60 + 59);
        n.step(0, -2);
        assert_eq!(n.total(), 99 * 3_600 + 60 + 59);
        n.turn(2);
        assert_eq!(n.picked, 0);
        n.turn(-1);
        assert_eq!(n.picked, 2);
    }
}
