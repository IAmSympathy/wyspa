//! A one-line text field in the island: what is typed, and the keyboard,
//! which it takes when clicked and hands back when done.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

use crate::clipboard::watch;
use crate::layout::RectF;
use crate::ui::painter::Painter;
use crate::ui::textbox::TextBox;

pub const MAX_TEXT: usize = 64;
/// What Windows types for Ctrl+V.
const CTRL_V: char = '\u{16}';

/// The keyboard while something in the island is typed into.
#[derive(Default)]
pub struct Keyboard {
    active: bool,
    /// The window that had the keyboard before, and the island's own.
    prev: Option<isize>,
    own: isize,
}

impl Keyboard {
    /// In use, for tests and pictures: without a window.
    #[cfg(test)]
    pub fn used() -> Keyboard {
        Keyboard { active: true, ..Keyboard::default() }
    }

    pub fn active(&self) -> bool {
        self.active
    }

    /// Takes the keyboard for the island's window.
    pub fn focus(&mut self, hwnd: HWND) {
        if self.has_keyboard() {
            return;
        }
        self.active = true;
        self.own = hwnd.0 as isize;
        let prev = unsafe { GetForegroundWindow() };
        if prev != hwnd {
            self.prev = Some(prev.0 as isize);
        }
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }

    /// The window that gets the keyboard back, when it isn't the one that had it.
    pub fn give_back_to(&mut self, hwnd: HWND) {
        self.prev = Some(hwnd.0 as isize);
    }

    /// Whether what is typed comes here: the user may have clicked into
    /// another window since.
    pub fn has_keyboard(&self) -> bool {
        self.active && unsafe { GetForegroundWindow() }.0 as isize == self.own
    }

    /// Done, with the keyboard about to go elsewhere by itself.
    pub fn let_go(&mut self) {
        self.active = false;
        self.prev = None;
    }

    /// Gives the keyboard back to the window that had it, unless the user
    /// has already moved on to another.
    pub fn release(&mut self) {
        let ours = self.has_keyboard();
        self.active = false;
        if let Some(h) = self.prev.take().filter(|_| ours) {
            unsafe {
                let _ = SetForegroundWindow(HWND(h as *mut _));
            }
        }
    }

}

pub struct Field {
    line: TextBox,
}

impl Default for Field {
    fn default() -> Field {
        Field { line: TextBox::one_line() }
    }
}

impl Field {
    /// Being typed into, for a picture: without a window.
    #[cfg(test)]
    pub fn typed(text: &str) -> Field {
        let mut f = Field::default();
        f.line.keys = Keyboard::used();
        f.set(text);
        f
    }

    pub fn text(&self) -> &str {
        self.line.text()
    }

    /// Another text, with the caret at its end.
    pub fn set(&mut self, text: &str) {
        self.line.set(text);
    }

    pub fn clear(&mut self) {
        self.set("");
    }

    pub fn active(&self) -> bool {
        self.line.keys.active()
    }

    pub fn focus(&mut self, hwnd: HWND) {
        self.line.keys.focus(hwnd);
    }

    pub fn has_keyboard(&self) -> bool {
        self.line.keys.has_keyboard()
    }

    pub fn let_go(&mut self) {
        self.line.keys.let_go();
    }

    pub fn release(&mut self) {
        self.line.keys.release();
    }

    /// The keyboard goes from here to `other`, or from there to here,
    /// without another window having it in between.
    pub fn swap_keys(&mut self, other: &mut Keyboard) {
        std::mem::swap(&mut self.line.keys, other);
    }

    /// A typed character, or Ctrl and a letter.
    pub fn on_char(&mut self, c: char, hwnd: HWND) {
        match c {
            '\u{1b}' => self.clear(),
            '\r' | '\n' | '\t' => {}
            CTRL_V => {
                if let Some(t) = watch::read_text(hwnd) {
                    self.line.insert(&in_one_line(&t, self.room()));
                }
            }
            c if !c.is_control() && self.room() == 0 => {}
            c => self.line.on_char(c, hwnd),
        }
    }

    /// How many characters still fit, in place of what is selected.
    fn room(&self) -> usize {
        MAX_TEXT.saturating_sub(self.text().chars().count() - self.line.selected().chars().count())
    }

    /// Whether the key meant something here.
    pub fn on_key(&mut self, key: VIRTUAL_KEY) -> bool {
        self.active() && self.line.on_key(key)
    }

    /// The button went down at a point of the island. True: in here, and it
    /// may select. Before it has the keyboard, only the caret goes there.
    pub fn press(&mut self, x: f32, y: f32) -> bool {
        self.line.press(x, y) && self.has_keyboard()
    }

    /// It is still down and has moved: select up to there.
    pub fn drag(&mut self, x: f32, y: f32) {
        self.line.drag(x, y);
    }

    /// The text (or `hint` while empty and unused) in `r`, with a caret.
    pub fn draw(&mut self, p: &mut Painter, r: RectF, hint: &str, size: f32) {
        self.line.draw_line(p, r, hint, size);
    }
}

/// Pasted text as a field takes it: at most `room` characters.
fn in_one_line(s: &str, room: usize) -> String {
    s.trim().replace("\r\n", " ").replace(['\r', '\n', '\t'], " ").chars().filter(|c| !c.is_control()).take(room).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_in(f: &mut Field, s: &str) {
        s.chars().for_each(|c| f.on_char(c, HWND::default()));
    }

    #[test]
    fn typing_edits_the_text() {
        let mut f = Field::typed("ab");
        type_in(&mut f, "c");
        assert_eq!(f.text(), "abc");
        type_in(&mut f, "\u{8}\r\n\té");
        assert_eq!(f.text(), "abé");
        type_in(&mut f, "\u{1b}\u{8}");
        assert_eq!(f.text(), "");
    }

    #[test]
    fn a_full_field_takes_a_character_only_for_another() {
        let long = "x".repeat(MAX_TEXT);
        let mut f = Field::typed(&long);
        type_in(&mut f, "y");
        assert_eq!(f.text(), long);
        type_in(&mut f, "\u{1}y");
        assert_eq!(f.text(), "y");
    }

    #[test]
    fn ctrl_a_selects_everything_and_the_next_key_replaces_it() {
        let mut f = Field::typed("chrome");
        type_in(&mut f, "\u{1}");
        assert_eq!((f.line.selected(), f.text()), ("chrome", "chrome"));
        type_in(&mut f, "x");
        assert_eq!((f.line.selected(), f.text()), ("", "x"));
        type_in(&mut f, "\u{1}\u{8}");
        assert_eq!(f.text(), "", "Backspace clears what is selected");
    }

    #[test]
    fn pasted_lines_become_one_that_fits() {
        assert_eq!(in_one_line("  milk\r\nand\ttea\n", 64), "milk and tea");
        assert_eq!(in_one_line("été 2026", 3), "été");
    }
}
