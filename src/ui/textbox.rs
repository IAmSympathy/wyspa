//! A place for text, of several lines or of one: the mouse, the keys, the clipboard and
//! how it looks. What the text is lives in `edit`.

use std::ops::Range;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageTime, GetSystemMetrics, SM_CXDOUBLECLK};

use super::dress::{Dress, Format};
use super::edit::{Text, Unit};
use super::field::Keyboard;
use super::lines::{Lines, height_of};
use crate::clipboard::watch::{self, Payload};
use crate::config::Rgba;
use crate::layout::RectF;
use crate::log;
use crate::ui::painter::{Painter, TextStyle};

const WHEEL_STEP: f32 = 48.0;
const CARET_W: f32 = 1.5;
/// How wide the text of one line may get: it is never broken.
const ONE_LINE_W: f32 = 100_000.0;
/// The caret and what is selected in one line are this high.
const ONE_LINE_CARET_H: f32 = 14.0;
const ONE_LINE_MARK_H: f32 = 18.0;

/// What Ctrl and a letter arrive as.
const CTRL_A: char = '\u{1}';
const CTRL_B: char = '\u{2}';
const CTRL_C: char = '\u{3}';
const CTRL_U: char = '\u{15}';
const CTRL_V: char = '\u{16}';
const CTRL_X: char = '\u{18}';
const CTRL_Z: char = '\u{1a}';
const CTRL_BACKSPACE: char = '\u{7f}';

/// Clicks in the same place soon after one another.
#[derive(Default)]
struct Clicks {
    /// The last one: when (ms) and where.
    last: Option<(u32, f32, f32)>,
    count: u8,
}

impl Clicks {
    /// What one more selects: the second in a row a word, the third a line.
    /// `within`: how soon (ms) and how near it must be.
    fn press(&mut self, x: f32, y: f32, at: u32, within: (u32, f32)) -> Unit {
        let again = self.last.is_some_and(|(t, lx, ly)| at.wrapping_sub(t) <= within.0 && (x - lx).abs() <= within.1 && (y - ly).abs() <= within.1);
        self.last = Some((at, x, y));
        self.count = if again { self.count % 3 + 1 } else { 1 };
        match self.count {
            2 => Unit::Word,
            3 => Unit::Line,
            _ => Unit::Char,
        }
    }
}

/// How soon and how near Windows wants the second click of a double click.
fn double_click() -> (u32, f32) {
    unsafe { (GetDoubleClickTime(), GetSystemMetrics(SM_CXDOUBLECLK) as f32 / 2.0) }
}

#[derive(Default)]
pub struct TextBox {
    text: Text,
    pub keys: Keyboard,
    /// In a font whose characters are all as wide.
    mono: bool,
    /// Only to select and copy from: no caret, nothing typed.
    read_only: bool,
    /// With formats: see `dress`.
    rich: bool,
    /// What was copied last, with its looks, for when it is pasted here.
    copied: Option<(String, Dress)>,
    /// All in one line, which moves sideways when it is too long.
    one_line: bool,
    /// As drawn last: where, and the lines.
    area: RectF,
    lines: Option<Lines>,
    origin: (f32, f32),
    scroll: f32,
    /// The caret has moved since: bring it into view.
    follow: bool,
    /// Where up and down keep to.
    column: Option<f32>,
    clicks: Clicks,
    /// What the button that is down selects by, and the first one it took.
    unit: Unit,
    first: Range<usize>,
}

fn held(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0.into()) < 0 }
}

/// How far to scroll so that `top..bottom` shows in a view `h` high.
fn into_view(scroll: f32, top: f32, bottom: f32, h: f32) -> f32 {
    scroll.max(bottom - h).min(top).max(0.0)
}

impl TextBox {
    /// For code and commands.
    pub fn mono() -> TextBox {
        TextBox { mono: true, ..TextBox::default() }
    }

    /// For text with formats.
    pub fn rich() -> TextBox {
        TextBox { rich: true, ..TextBox::default() }
    }

    /// For a few words, drawn with `draw_line`.
    pub fn one_line() -> TextBox {
        TextBox { one_line: true, ..TextBox::default() }
    }

    /// Words to read and select, not to write in.
    pub fn reading() -> TextBox {
        TextBox { read_only: true, ..TextBox::default() }
    }

    /// For what a program wrote.
    pub fn output() -> TextBox {
        TextBox { read_only: true, ..TextBox::mono() }
    }

    pub fn text(&self) -> &str {
        self.text.as_str()
    }

    /// Another text, with the caret at its end.
    pub fn set(&mut self, text: &str) {
        self.set_dressed(text, Dress::plain(text));
    }

    pub fn dress(&self) -> &Dress {
        self.text.dress()
    }

    pub fn set_dressed(&mut self, text: &str, dress: Dress) {
        self.text = Text::dressed(text, dress);
        (self.unit, self.first) = (Unit::Char, 0..0);
        self.lines = None;
        self.scroll = 0.0;
        self.moved();
    }

    /// The text has gone on: what is on show stays, or the end when that was.
    pub fn follow_text(&mut self, text: &str) {
        if self.text() == text {
            return;
        }
        let (scroll, end) = (self.scroll, self.at_end());
        self.set(text);
        if !end {
            self.scroll = scroll;
            self.follow = false;
        }
    }

    /// Shows the start, wherever the caret is, until it moves.
    pub fn to_start(&mut self) {
        self.scroll = 0.0;
        self.follow = false;
    }

    /// Shows the end from the next drawing on.
    pub fn to_end(&mut self) {
        self.scroll = f32::MAX;
        self.follow = false;
    }

    fn at_end(&self) -> bool {
        self.scroll + self.area.h + 1.0 >= self.height().unwrap_or(0.0)
    }

    pub fn has_selection(&self) -> bool {
        !self.text.selection().is_empty()
    }

    pub fn selected(&self) -> &str {
        self.text.selected()
    }

    /// Nothing is selected any more.
    pub fn deselect(&mut self) {
        self.text.go_to(self.text.caret(), false);
    }

    /// Puts `s` in place of what is selected, as pasting does.
    pub fn insert(&mut self, s: &str) {
        self.text.insert(s);
        self.moved();
    }

    /// Whether all that is selected is in this format.
    pub fn has(&self, f: Format) -> bool {
        self.text.has(f)
    }

    /// Puts what is selected in this format, or takes it off.
    pub fn format(&mut self, f: Format) {
        self.text.format(f);
        self.follow = true;
    }

    #[cfg(test)]
    pub fn select(&mut self, r: Range<usize>) {
        self.text.go_to(r.start, false);
        self.text.go_to(r.end, true);
        self.moved();
    }

    /// Where the selection is on show, from the top of its first line to the
    /// bottom of its last.
    pub fn selection_on_show(&self) -> Option<RectF> {
        let (top, bottom) = (self.area.y, self.area.y + self.area.h);
        let lines = self.selected_lines();
        let mut seen = lines.iter().filter(|r| r.y + r.h > top && r.y < bottom);
        let first = *seen.next()?;
        let last = seen.next_back().unwrap_or(&first);
        let y = first.y.max(top);
        Some(RectF { y, h: (last.y + last.h).min(bottom) - y, ..first })
    }

    fn style(&self, p: &Painter, size: f32) -> TextStyle {
        TextStyle { size, color: p.theme.text, mono: self.mono, ..TextStyle::default() }
    }

    /// How high the text is in lines `w` wide.
    pub fn measure(&self, p: &Painter, w: f32, size: f32) -> f32 {
        p.lines(self.text(), w, &self.style(p, size)).map_or(0.0, |l| height_of(&l))
    }

    fn moved(&mut self) {
        self.follow = true;
        self.column = None;
    }

    /// The caret's place in the lines (x, top, height).
    fn caret(&self) -> Option<(f32, f32, f32)> {
        self.lines.as_ref()?.caret(self.text.caret())
    }

    /// The place in the text nearest to a point in the lines.
    fn at(&self, x: f32, y: f32) -> Option<usize> {
        self.hit(x, y).map(|(_, nearest)| nearest)
    }

    /// The character at a point in the lines, and the nearest of its sides.
    fn hit(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        self.lines.as_ref()?.hit(x, y)
    }

    /// Whether a point of the island is in here.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.area.contains(x, y)
    }

    /// The button went down at a point of the island; whether it was in here.
    pub fn press(&mut self, x: f32, y: f32) -> bool {
        self.press_at(x, y, unsafe { GetMessageTime() } as u32)
    }

    /// The same with when it was (ms).
    fn press_at(&mut self, x: f32, y: f32, at: u32) -> bool {
        if !self.contains(x, y) {
            return false;
        }
        let select = held(VK_SHIFT) && self.keys.has_keyboard();
        let unit = self.clicks.press(x, y, at, double_click());
        self.unit = if select { Unit::Char } else { unit };
        if let Some((on, _)) = self.under(x, y) {
            self.first = self.text.unit_at(on, self.unit);
        }
        self.point(x, y, select);
        true
    }

    /// It is still down and has moved: select up to there.
    pub fn drag(&mut self, x: f32, y: f32) {
        self.point(x, y, true);
    }

    fn point(&mut self, x: f32, y: f32, select: bool) {
        let Some((on, nearest)) = self.under(x, y) else { return };
        match self.unit {
            Unit::Char => self.text.go_to(nearest, select),
            unit => self.text.select(self.first.clone(), self.text.unit_at(on, unit)),
        }
        self.moved();
    }

    /// `hit` for a point of the island.
    fn under(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        self.hit(x - self.origin.0, y - self.origin.1)
    }

    /// Up or down by lines.
    fn step(&mut self, down: bool, select: bool) {
        let Some((x, y, h)) = self.caret() else { return };
        let column = self.column.unwrap_or(x);
        let to = if down { y + h * 1.5 } else { y - h * 0.5 };
        let edge = if down { self.text().len() } else { 0 };
        let at = if to < 0.0 { Some(edge) } else { self.at(column, to) };
        // On the last line there is nothing below it: to its end.
        let last = down && self.height().is_some_and(|all| to > all);
        self.text.go_to(if last { edge } else { at.unwrap_or(edge) }, select);
        self.follow = true;
        self.column = Some(column);
    }

    fn height(&self) -> Option<f32> {
        self.lines.as_ref().map(Lines::height)
    }

    /// The start or the end of the line the caret is in, as it is drawn.
    fn line_end(&mut self, end: bool, select: bool) {
        if self.one_line {
            self.text.go_to(if end { self.text().len() } else { 0 }, select);
            self.moved();
            return;
        }
        let Some((_, y, h)) = self.caret() else { return };
        if let Some(at) = self.at(if end { self.area.w * 4.0 } else { -1.0 }, y + h / 2.0) {
            self.text.go_to(at, select);
            self.moved();
        }
    }

    /// Whether the key meant something here.
    pub fn on_key(&mut self, key: VIRTUAL_KEY) -> bool {
        let (word, select) = (held(VK_CONTROL), held(VK_SHIFT));
        match key {
            VK_LEFT => self.text.left(word, select),
            VK_RIGHT => self.text.right(word, select),
            VK_DELETE => self.text.delete(word),
            VK_HOME if word => self.text.go_to(0, select),
            VK_END if word => self.text.go_to(self.text().len(), select),
            VK_UP | VK_DOWN if self.one_line => return false,
            VK_UP | VK_DOWN => {
                self.step(key == VK_DOWN, select);
                return true;
            }
            VK_HOME | VK_END => {
                self.line_end(key == VK_END, select);
                return true;
            }
            _ => return false,
        }
        self.moved();
        true
    }

    /// A typed character, or Ctrl and a letter.
    pub fn on_char(&mut self, c: char, hwnd: HWND) {
        if self.read_only && !matches!(c, CTRL_A | CTRL_C) {
            return;
        }
        if self.rich && self.on_rich_char(c, hwnd) {
            self.moved();
            return;
        }
        match c {
            '\r' | '\n' => self.text.type_char('\n'),
            '\u{8}' => self.text.backspace(false),
            CTRL_BACKSPACE => self.text.backspace(true),
            CTRL_A => self.text.select_all(),
            CTRL_C => self.copy(hwnd),
            CTRL_X => {
                self.copy(hwnd);
                if !self.text.selection().is_empty() {
                    self.text.backspace(false);
                }
            }
            CTRL_V => {
                if let Some(t) = watch::read_text(hwnd) {
                    self.text.insert(&t);
                }
            }
            CTRL_Z => {
                self.text.undo();
            }
            '\t' => self.text.type_char('\t'),
            c if c.is_control() => return,
            c => self.text.type_char(c),
        }
        self.moved();
    }

    /// What is different with formats; false for all the rest.
    fn on_rich_char(&mut self, c: char, hwnd: HWND) -> bool {
        match c {
            '\r' | '\n' => self.text.type_rich('\n'),
            '\u{8}' => self.text.backspace_rich(false),
            CTRL_BACKSPACE => self.text.backspace_rich(true),
            CTRL_B => self.text.format(Format::Bold),
            CTRL_U => self.text.format(Format::Underline),
            // Ctrl+I arrives as a tab does.
            '\t' if held(VK_CONTROL) => self.text.format(Format::Italic),
            '\t' => return self.text.move_points(held(VK_SHIFT)),
            CTRL_C | CTRL_X if self.has_selection() => {
                self.copied = Some(self.text.taken());
                return false;
            }
            CTRL_V => {
                let Some(t) = watch::read_text(hwnd) else { return true };
                match &self.copied {
                    Some((s, dress)) if *s == t.replace("\r\n", "\n") => self.text.insert_dressed(s, dress),
                    _ => self.text.insert_markdown(&t),
                }
            }
            c if c.is_control() => return false,
            c => self.text.type_rich(c),
        }
        true
    }

    fn copy(&self, hwnd: HWND) {
        if self.text.selection().is_empty() {
            return;
        }
        if let Err(e) = watch::write(hwnd, Payload::Text(&self.text.selected().replace('\n', "\r\n"))) {
            log::debug(&format!("copying from a note failed: {e}"));
        }
    }

    pub fn on_wheel(&mut self, delta: i32) {
        self.scroll -= delta as f32 / 120.0 * WHEEL_STEP;
    }

    pub fn draw(&mut self, p: &mut Painter, r: RectF, hint: &str, size: f32) {
        let theme = p.theme.clone();
        let st = self.style(p, size);
        self.area = r;
        let old = self.lines.take();
        self.lines = if self.rich { Lines::dressed(p, self.text(), self.dress(), r.w, &st, old) } else { Lines::plain(p, self.text(), r.w, &st) };
        if self.lines.is_none() {
            return;
        }
        let caret = self.caret();
        if let Some((_, y, h)) = caret.filter(|_| std::mem::take(&mut self.follow)) {
            self.scroll = into_view(self.scroll, y, y + h, r.h);
        }
        self.scroll = self.scroll.min(self.height().unwrap_or(0.0) - r.h).max(0.0);
        p.push_clip(r);
        let origin = (r.x, r.y - self.scroll);
        self.origin = origin;
        if let Some(l) = &self.lines {
            l.draw_behind(p, origin, r);
        }
        if self.keys.active() || self.read_only {
            for s in self.selected_lines() {
                p.round_rect(s, 2.0, Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0x55));
            }
        }
        if let Some(l) = &self.lines {
            l.draw(p, origin, r);
        }
        if let Some((x, y, h)) = caret.filter(|_| self.keys.active()) {
            let x = (origin.0 + x).min(r.x + r.w - CARET_W);
            p.round_rect(RectF { x, y: origin.1 + y, w: CARET_W, h }, CARET_W / 2.0, theme.text);
        }
        p.pop_clip();
        if self.text().is_empty() && self.dress().is_plain() && !self.keys.active() {
            p.text(hint, RectF { h: size * 1.4, ..r }, &TextStyle { color: theme.subtext, ..st });
        }
    }

    /// `draw` for text of one line, in the middle of `r`'s height.
    pub fn draw_line(&mut self, p: &mut Painter, r: RectF, hint: &str, size: f32) {
        let theme = p.theme.clone();
        let st = self.style(p, size);
        let active = self.keys.active();
        self.area = r;
        self.lines = Lines::plain(p, self.text(), ONE_LINE_W, &st);
        let Some(height) = self.height() else { return };
        let caret_x = self.caret().map_or(0.0, |(x, ..)| x);
        if !active {
            // From its start; where the caret is matters once it is used.
            (self.scroll, self.follow) = (0.0, true);
        } else if std::mem::take(&mut self.follow) {
            self.scroll = into_view(self.scroll, caret_x, caret_x + 2.0 * CARET_W, r.w);
        }
        let width = p.text_width(self.text(), &st);
        self.scroll = self.scroll.min(width + 2.0 * CARET_W - r.w).max(0.0);
        self.origin = (r.x - self.scroll, r.y + (r.h - height) / 2.0);
        if !active {
            let (text, color) = if self.text().is_empty() { (hint, theme.subtext) } else { (self.text(), theme.text) };
            p.text(text, r, &TextStyle { color, ..st });
            return;
        }
        let middle = |h: f32| RectF { y: r.y + (r.h - h) / 2.0, h, ..r };
        p.push_clip(r);
        for s in self.selected_lines() {
            p.round_rect(RectF { x: s.x, w: s.w, ..middle(ONE_LINE_MARK_H) }, 3.0, Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0x70));
        }
        if let Some(l) = &self.lines {
            l.draw(p, self.origin, r);
        }
        // A drawn caret, centred in the box (a typed "|" sits low).
        let x = (self.origin.0 + caret_x + 1.0).min(r.x + r.w - CARET_W);
        p.round_rect(RectF { x, w: CARET_W, ..middle(ONE_LINE_CARET_H) }, CARET_W / 2.0, theme.text);
        p.pop_clip();
    }

    fn selected_lines(&self) -> Vec<RectF> {
        self.lines.as_ref().map_or_else(Vec::new, |l| l.places(self.text.selection(), self.origin))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    const AREA: RectF = RectF { x: 10.0, y: 10.0, w: 120.0, h: 60.0 };

    fn drawn(b: &mut TextBox) {
        shot::drawn(&shot::device(), (200, 100), 1.0, (0, 0), Rgba(0, 0, 0, 0), |p| b.draw(p, AREA, "", 13.0));
    }

    fn with(text: &str) -> TextBox {
        let mut b = TextBox::default();
        b.set(text);
        drawn(&mut b);
        b
    }

    #[test]
    fn scrolling_shows_the_caret_and_no_more_than_needed() {
        assert_eq!(into_view(0.0, 10.0, 26.0, 60.0), 0.0);
        assert_eq!(into_view(0.0, 80.0, 96.0, 60.0), 36.0);
        assert_eq!(into_view(50.0, 10.0, 26.0, 60.0), 10.0);
    }

    #[test]
    fn a_click_puts_the_caret_there_and_dragging_selects() {
        let mut b = with("one\ntwo\nthree");
        assert!(!b.press(5.0, 5.0));
        assert!(b.press(11.0, 12.0));
        assert_eq!(b.text.caret(), 0);
        b.drag(129.0, 30.0 + 2.0);
        assert_eq!(b.text.selected(), "one\ntwo");
        b.press(129.0, 69.0);
        assert_eq!(b.text.caret(), b.text().len());
    }

    #[test]
    fn clicks_count_only_when_soon_and_near() {
        let mut c = Clicks::default();
        let within = (500, 2.0);
        let units = [(10.0, 0), (11.0, 200), (11.0, 700), (11.0, 800), (11.0, 900), (11.0, 1401), (30.0, 1500)].map(|(x, at)| c.press(x, 5.0, at, within));
        assert_eq!(units, [Unit::Char, Unit::Word, Unit::Line, Unit::Char, Unit::Word, Unit::Char, Unit::Char]);
        // The time starts over after 49 days.
        c.press(0.0, 0.0, u32::MAX - 10, within);
        assert_eq!(c.press(0.0, 0.0, 10, within), Unit::Word);
    }

    /// Presses `n` times at a point.
    fn click(b: &mut TextBox, n: u32, x: f32, y: f32) {
        b.clicks = Clicks::default();
        (0..n).for_each(|i| assert!(b.press_at(x, y, 1000 + i)));
    }

    #[test]
    fn a_double_click_selects_the_word_and_a_triple_click_the_line() {
        let mut b = with("one two\nthree");
        click(&mut b, 1, 12.0, 12.0);
        assert!(!b.has_selection());
        click(&mut b, 2, 12.0, 12.0);
        assert_eq!(b.text.selected(), "one");
        // The mouse moves on with the button down: whole words.
        b.drag(129.0, 12.0);
        assert_eq!(b.text.selected(), "one two");
        click(&mut b, 2, 129.0, 12.0);
        assert_eq!(b.text.selected(), "two", "right of the line");
        click(&mut b, 3, 12.0, 12.0);
        assert_eq!(b.text.selected(), "one two");
        b.drag(12.0, 32.0);
        assert_eq!(b.text.selected(), "one two\nthree");
        click(&mut b, 1, 12.0, 12.0);
        assert!(!b.has_selection());
    }

    #[test]
    fn a_line_too_long_shows_where_one_writes_and_is_clicked_there() {
        let mut b = TextBox::one_line();
        b.keys = Keyboard::used();
        b.set("alpha beta gamma delta epsilon zeta");
        let draw = |b: &mut TextBox| {
            shot::drawn(&shot::device(), (200, 100), 1.0, (0, 0), Rgba(0, 0, 0, 0), |p| b.draw_line(p, AREA, "", 13.0));
        };
        draw(&mut b);
        assert!(b.scroll > 0.0);
        click(&mut b, 2, 125.0, 40.0);
        assert_eq!(b.text.selected(), "zeta");
        click(&mut b, 3, 125.0, 40.0);
        assert_eq!(b.text.selected(), b.text());
        assert!(!b.on_key(VK_UP), "there is no line above");
        assert!(b.on_key(VK_HOME));
        draw(&mut b);
        assert_eq!((b.scroll, b.text.caret()), (0.0, 0));
        click(&mut b, 2, 12.0, 40.0);
        assert_eq!(b.text.selected(), "alpha");
    }

    #[test]
    fn formats_are_drawn_and_clicked_where_they_are() {
        let rich = |text: &str| {
            let mut b = TextBox::rich();
            b.keys = Keyboard::used();
            text.chars().for_each(|c| b.on_char(c, HWND::default()));
            drawn(&mut b);
            b
        };
        assert!(rich("# a").height().unwrap() > rich("a").height().unwrap() * 1.2);
        let mut b = rich("- 👍 **one**\ntwo");
        assert_eq!(b.text(), "👍 one\ntwo");
        // A click on the dot goes to the start of its line, right of it.
        assert!(b.press(11.0, 12.0));
        assert_eq!(b.text.caret(), 0);
        drawn(&mut b);
        assert!(b.caret().unwrap().0 > 5.0);
        b.drag(129.0, 12.0);
        assert_eq!(b.text.selected(), "👍 one");
        assert_eq!(b.selection_on_show().unwrap().y, 10.0);
        b.step(true, false);
        assert_eq!(b.text.caret(), b.text().len());
        b.on_key(VK_HOME);
        assert_eq!(b.text.caret(), "👍 one\n".len());
        b.on_char('\u{8}', HWND::default());
        assert_eq!(b.text(), "👍 one\ntwo", "first it is no point any more");
        // Signs mean nothing in other boxes.
        let mut other = TextBox::default();
        "**a**".chars().for_each(|c| other.on_char(c, HWND::default()));
        other.on_char(CTRL_B, HWND::default());
        assert_eq!(other.text(), "**a**");
    }

    #[test]
    fn up_and_down_keep_to_their_column() {
        let mut b = with("long line\nx\nlong line");
        let end = b.text.caret();
        b.step(false, false);
        assert_eq!(b.text.caret(), "long line\nx".len());
        b.step(false, false);
        assert_eq!(b.text.caret(), "long line".len());
        b.step(true, false);
        b.step(true, false);
        assert_eq!(b.text.caret(), end);
        b.step(true, false);
        assert_eq!(b.text.caret(), end);
        b.text.go_to(2, false);
        b.step(false, false);
        assert_eq!(b.text.caret(), 0);
    }

    #[test]
    fn an_empty_last_line_has_the_caret() {
        let mut b = with("one\n");
        let (x, y, h) = b.caret().unwrap();
        assert!(x < 1.0 && y >= h * 0.9, "{x} {y} {h}");
        b.on_char('\r', HWND::default());
        drawn(&mut b);
        assert!(b.caret().unwrap().1 > y);
    }

    #[test]
    fn home_and_end_go_by_the_lines_on_show() {
        let mut b = with("a sentence that needs several lines here");
        b.line_end(false, false);
        let start = b.text.caret();
        assert!(start > 0);
        b.step(false, false);
        b.line_end(true, false);
        assert!(b.text.caret() <= start && b.text.caret() > 0);
    }

    #[test]
    fn long_texts_scroll_to_where_one_writes() {
        let b = with(&"line\n".repeat(40));
        assert!(b.scroll > 400.0);
    }

    #[test]
    fn a_text_to_read_shows_its_start_until_one_writes() {
        let mut b = TextBox::default();
        b.set(&"line\n".repeat(40));
        b.to_start();
        drawn(&mut b);
        drawn(&mut b);
        assert_eq!(b.scroll, 0.0);
        b.on_char('x', HWND::default());
        drawn(&mut b);
        assert!(b.text().ends_with("line\nx") && b.scroll > 400.0);
    }

    #[test]
    fn text_that_goes_on_moves_only_who_looks_at_its_end() {
        let mut b = TextBox::output();
        b.set(&"line\n".repeat(40));
        drawn(&mut b);
        let end = b.scroll;
        b.follow_text(&"line\n".repeat(50));
        drawn(&mut b);
        assert!(b.scroll > end, "at the end: it follows");
        b.on_wheel(1200);
        drawn(&mut b);
        let up = b.scroll;
        b.follow_text(&"line\n".repeat(60));
        drawn(&mut b);
        assert_eq!(b.scroll, up);
        b.on_char('x', HWND::default());
        assert!(!b.text().contains('x'), "only to read");
        b.to_end();
        drawn(&mut b);
        assert!(b.scroll > up);
    }
}
