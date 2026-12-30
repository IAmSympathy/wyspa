//! The notes at the left, the open one at the right, ready to write in.

use std::path::PathBuf;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

use super::{MOST, Note, tidied};
use crate::clipboard::panel::{now_unix_ms, relative_time, tick_ms};
use crate::config::{Rgba, data_dir};
use crate::events::AppEvent;
use crate::i18n::{tr, trf};
use crate::kept;
use crate::ui::motion;
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::confirm::{ASKING_MS, Confirm, question};
use crate::ui::dress::{Format, Kept};
use crate::ui::field::{Field, MAX_TEXT};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, CONTROL_RADIUS, Painter, TextStyle};
use crate::ui::textbox::TextBox;

const LIST_W: f32 = 158.0;
const GAP: f32 = 10.0;
const ROW_H: f32 = 30.0;
const ROW_GAP: f32 = 3.0;
const RADIUS: f32 = 8.0;
const PAD: f32 = 12.0;
const FOOT_H: f32 = 22.0;
const TEXT: f32 = 13.5;
const WHEEL_STEP: f32 = 33.0;
/// What was written is kept this long after at the latest.
const SAVE_MS: u64 = 1000;

/// What Ctrl+A arrives as.
const CTRL_A: char = '\u{1}';

const GLYPH_NEW: char = '\u{E710}';
const GLYPH_DELETE: char = '\u{E74D}';

/// The bar over what is selected.
const BAR_H: f32 = 30.0;
const BAR_PAD: f32 = 3.0;
const BAR_GAP: f32 = 4.0;
const FORMAT_W: f32 = 26.0;
const FORMATS: [(Format, char); 8] = [
    (Format::Bold, '\u{E8DD}'),
    (Format::Italic, '\u{E8DB}'),
    (Format::Underline, '\u{E8DC}'),
    (Format::Strike, '\u{EDE0}'),
    (Format::Code, '\u{E943}'),
    // No icon: a letter.
    (Format::Heading, 'H'),
    (Format::Quote, '\u{E9B2}'),
    (Format::List, '\u{E8FD}'),
];

#[derive(Clone, Debug, PartialEq)]
pub enum NoteAction {
    New,
    Open(usize),
    /// A click on the name of the open one.
    Rename,
    /// What is selected gets this format, or loses it.
    Format(Format),
    /// The open one; only the second click does it.
    Delete,
}

pub struct NotesPanel {
    notes: Vec<Note>,
    open: usize,
    text: TextBox,
    /// The open one's name while it is being changed, and what it was.
    naming: Option<String>,
    name: Field,
    /// Where they are kept, once read.
    file: Option<PathBuf>,
    /// Written in since it was saved.
    dirty: bool,
    saved_at: u64,
    confirm: Confirm<()>,
    scroll: f32,
    /// The list as drawn last, to know what the wheel is over.
    list: RectF,
    over_list: bool,
    /// The same of the bar, while there is one.
    bar: Option<RectF>,
}

impl Default for NotesPanel {
    fn default() -> Self {
        NotesPanel {
            notes: Vec::new(),
            open: 0,
            text: TextBox::rich(),
            naming: None,
            name: Field::default(),
            file: None,
            dirty: false,
            saved_at: 0,
            confirm: Confirm::default(),
            scroll: 0.0,
            list: RectF::default(),
            over_list: false,
            bar: None,
        }
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

impl NotesPanel {
    pub fn new() -> Self {
        Self::default()
    }

    fn load(&mut self, file: PathBuf) {
        self.notes = tidied(&kept::load::<Vec<Note>>(&file));
        self.file = Some(file);
        self.open_note(0);
    }

    /// There always is an open one: a blank one when there are none.
    fn open_note(&mut self, i: usize) {
        if self.notes.is_empty() {
            self.notes.push(Note { at_ms: now_unix_ms(), ..Note::default() });
        }
        self.open = i.min(self.notes.len() - 1);
        let n = &self.notes[self.open];
        self.text.set_dressed(&n.text, n.looks.dress(&n.text));
        // To be read from its first line; one writes on at its end.
        self.text.to_start();
        self.confirm.forget();
    }

    /// Takes what is in the text box over into the open note.
    fn written(&mut self) {
        let Some(n) = self.notes.get_mut(self.open) else { return };
        let looks = Kept::of(self.text.dress());
        if n.text != self.text.text() || n.looks != looks {
            n.text = self.text.text().to_string();
            n.looks = looks;
            n.at_ms = now_unix_ms();
            self.dirty = true;
        }
    }

    /// The open one's name goes into a field, all selected.
    fn rename(&mut self, hwnd: HWND) {
        if self.naming.is_none() {
            let Some(n) = self.notes.get(self.open) else { return };
            let now = if n.name.is_empty() { n.first_words().unwrap_or_default() } else { n.name.clone() };
            let now: String = now.chars().take(MAX_TEXT).collect();
            self.name.set(&now);
            self.name.on_char(CTRL_A, hwnd);
            self.naming = Some(now);
            self.name.swap_keys(&mut self.text.keys);
        }
        self.name.focus(hwnd);
    }

    /// Keeps what is in the name's field, and writing goes on in the text.
    /// Emptied: it is called by its first words again.
    fn named(&mut self) {
        let Some(was) = self.naming.take() else { return };
        self.name.swap_keys(&mut self.text.keys);
        let new = self.name.text().trim();
        if let Some(n) = self.notes.get_mut(self.open).filter(|_| new != was) {
            n.name = new.to_string();
            self.dirty = true;
        }
    }

    fn save(&mut self, at_once: bool) {
        if !self.dirty || (!at_once && tick_ms().saturating_sub(self.saved_at) < SAVE_MS) {
            return;
        }
        let Some(file) = &self.file else { return };
        self.saved_at = tick_ms();
        match kept::save(file, &tidied(&self.notes)) {
            Ok(()) => self.dirty = false,
            Err(e) => log::debug(&format!("keeping the notes failed: {e}")),
        }
    }

    fn new_note(&mut self) {
        if self.notes.iter().filter(|n| !n.is_blank()).count() >= MOST {
            return;
        }
        // An empty one that is there already is the new one: it stays itself,
        // so nothing moves when it is the first.
        let empty = self.notes.iter().position(Note::is_blank).map(|i| self.notes.remove(i));
        self.notes.retain(|n| !n.is_blank());
        self.notes.insert(0, Note { at_ms: now_unix_ms(), ..empty.unwrap_or_default() });
        self.scroll = 0.0;
        self.open_note(0);
    }

    fn delete(&mut self) {
        if !self.confirm.click(()) {
            return;
        }
        self.notes.remove(self.open);
        self.dirty = true;
        self.open_note(self.open);
        self.save(true);
    }

    fn draw_list(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let new = RectF { h: ROW_H, ..r };
        p.button(new);
        p.icon(GLYPH_NEW, RectF { x: new.x + 10.0, w: 16.0, ..new }, 11.0, theme.accent);
        let full = self.notes.iter().filter(|n| !n.is_blank()).count() >= MOST;
        p.text(if full { tr("No more fit") } else { tr("New note") }, RectF { x: new.x + 34.0, w: new.w - 40.0, ..new }, &TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() });
        hits.push(HitRegion { rect: new, action: Action::Note(NoteAction::New), drag: false });

        let list = RectF { y: r.y + ROW_H + 6.0, h: r.h - ROW_H - 6.0, ..r };
        self.list = list;
        let all = self.notes.len() as f32 * (ROW_H + ROW_GAP) - ROW_GAP;
        self.scroll = self.scroll.min(all - list.h).max(0.0);
        p.push_clip(list);
        for (i, n) in self.notes.iter().enumerate() {
            let at = i as f32 * (ROW_H + ROW_GAP);
            let row = motion::place("notes", n.id.0, (0.0, at), RectF { y: list.y + at - self.scroll, h: ROW_H, ..list }, (list.w, 0.0), motion::now());
            if row.y + row.h <= list.y || row.y >= list.y + list.h {
                continue;
            }
            let on = i == self.open;
            if on {
                p.chosen(row);
            }
            let color = if on { theme.text } else { theme.subtext };
            let words = RectF { x: row.x + 12.0, w: row.w - 20.0, ..row };
            if on && self.naming.is_some() {
                p.field(row, true);
                self.name.draw(p, words, "", 12.5);
            } else {
                p.text(&n.title(), words, &TextStyle { size: 12.5, weight: if on { 600 } else { 400 }, color, ..TextStyle::default() });
            }
            let top = row.y.max(list.y);
            let seen = RectF { y: top, h: ((row.y + row.h).min(list.y + list.h) - top).max(0.0), ..row };
            hits.push(HitRegion { rect: seen, action: Action::Note(if on { NoteAction::Rename } else { NoteAction::Open(i) }), drag: false });
        }
        p.pop_clip();
    }

    fn draw_note(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        self.bar = None;
        let theme = p.theme.clone();
        p.card(r, RADIUS);
        if self.text.keys.active() {
            p.round_rect(r, RADIUS, faint(theme.text, 0x0A));
        }
        let foot = RectF { x: r.x + PAD, y: r.y + r.h - FOOT_H - 6.0, w: r.w - 2.0 * PAD, h: FOOT_H };
        let area = RectF { x: r.x + PAD, y: r.y + PAD - 2.0, w: r.w - 2.0 * PAD, h: foot.y - r.y - PAD - 2.0 };
        self.text.draw(p, area, tr("Write something down…"), TEXT);
        let Some(n) = self.notes.get(self.open).filter(|n| !n.is_blank()) else { return };
        let small = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
        let now = now_unix_ms();
        let words = if now - n.at_ms < 60_000 { tr("Saved just now").to_string() } else { trf("Saved {} ago", &[&relative_time(now, n.at_ms)]) };
        p.text(if self.dirty { "…" } else { &words }, RectF { w: foot.w - 110.0, ..foot }, &small);
        let b = RectF { x: foot.x + foot.w - 20.0, w: 24.0, ..foot };
        let bin = if self.confirm.asks(&()) {
            question(p, b, tr("Delete it?"))
        } else {
            p.icon(GLYPH_DELETE, b, 12.0, theme.subtext);
            b
        };
        hits.push(HitRegion { rect: bin, action: Action::Note(NoteAction::Delete), drag: false });
        self.draw_bar(p, r, hits);
    }

    /// The formats, over what is selected; below it where there is no room.
    fn draw_bar(&mut self, p: &mut Painter, card: RectF, hits: &mut Vec<HitRegion>) {
        if !self.text.keys.active() || !self.text.has_selection() {
            return;
        }
        let Some(s) = self.text.selection_on_show() else { return };
        let theme = p.theme.clone();
        let bar = bar_at(card, s);
        self.bar = Some(bar);
        p.round_rect(bar, CONTROL_RADIUS + BAR_PAD, Rgba(theme.tint.0, theme.tint.1, theme.tint.2, 0xFF));
        p.round_rect(bar, CONTROL_RADIUS + BAR_PAD, faint(theme.text, 0x14));
        p.round_rect_stroke(bar, CONTROL_RADIUS + BAR_PAD, 1.0, faint(theme.text, 0x28));
        for (i, (format, glyph)) in FORMATS.into_iter().enumerate() {
            let b = RectF { x: bar.x + BAR_PAD + i as f32 * FORMAT_W, y: bar.y + BAR_PAD, w: FORMAT_W, h: bar.h - 2.0 * BAR_PAD };
            let on = self.text.has(format);
            if on {
                p.chosen(b.inset(1.0));
            }
            let color = if on { theme.accent } else { theme.text };
            if format == Format::Heading {
                p.text("H", b, &TextStyle { size: 13.0, weight: 700, color, align: Align::Center, ..TextStyle::default() });
            } else {
                p.icon(glyph, b, 12.0, color);
            }
            hits.push(HitRegion { rect: b, action: Action::Note(NoteAction::Format(format)), drag: false });
        }
    }
}

/// Where the bar goes for a selection `s`, always inside of the card.
fn bar_at(card: RectF, s: RectF) -> RectF {
    let w = FORMATS.len() as f32 * FORMAT_W + 2.0 * BAR_PAD;
    let x = s.x.min(card.x + card.w - w - BAR_GAP).max(card.x + BAR_GAP);
    let (above, below) = (s.y - BAR_GAP - BAR_H, s.y + s.h + BAR_GAP);
    let lowest = card.y + card.h - BAR_H - BAR_GAP;
    let y = if above >= card.y { above } else { below.min(lowest) };
    RectF { x, y, w, h: BAR_H }
}

impl Panel for NotesPanel {
    fn id(&self) -> PanelId {
        PanelId::Notes
    }

    fn on_open(&mut self, _ctx: &mut Ctx) {
        if self.file.is_none() {
            self.load(data_dir().join("notes.json"));
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.named();
        self.text.keys.release();
        self.written();
        self.save(true);
        // In order again next time, with the same one open.
        let same = self.notes.get(self.open).cloned();
        self.notes = tidied(&self.notes);
        self.open = same.and_then(|s| self.notes.iter().position(|n| *n == s)).unwrap_or(0);
        self.open_note(self.open);
        self.scroll = 0.0;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        self.save(false);
        self.confirm.look();
        self.draw_list(p, RectF { w: LIST_W, ..area }, hits);
        self.draw_note(p, RectF { x: area.x + LIST_W + GAP, w: area.w - LIST_W - GAP, ..area }, hits);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Note(a) = a else { return false };
        self.written();
        if *a != NoteAction::Rename {
            self.named();
        }
        match a {
            NoteAction::New => {
                self.new_note();
                self.text.keys.focus(ctx.hwnd);
            }
            NoteAction::Open(i) => self.open_note(*i),
            NoteAction::Rename => self.rename(ctx.hwnd),
            NoteAction::Format(f) => {
                self.text.format(*f);
                self.written();
            }
            NoteAction::Delete => self.delete(),
        }
        true
    }

    fn removes(&self, a: &Action) -> Vec<(&'static str, u64)> {
        match a {
            Action::Note(NoteAction::Delete) if self.confirm.asks(&()) => self.notes.get(self.open).map(|n| ("notes", n.id.0)).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    fn on_event(&mut self, _e: &AppEvent, _ctx: &mut Ctx) -> bool {
        false
    }

    /// Only until what was written is kept, or the question is gone.
    fn tick_ms(&self) -> Option<u32> {
        (self.dirty || self.confirm.asking()).then_some(ASKING_MS)
    }

    fn field(&mut self) -> Option<&mut Field> {
        self.naming.is_some().then_some(&mut self.name)
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        if self.name.active() {
            match c {
                '\r' => self.named(),
                '\u{1b}' => {
                    self.naming = None;
                    self.name.release();
                }
                c => self.name.on_char(c, ctx.hwnd),
            }
            return true;
        }
        if !self.text.keys.active() {
            return false;
        }
        if c == '\u{1b}' {
            self.text.keys.release();
            return true;
        }
        self.text.on_char(c, ctx.hwnd);
        self.written();
        true
    }

    fn on_key(&mut self, key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        if self.name.active() {
            return self.name.on_key(key);
        }
        let meant = self.text.keys.active() && self.text.on_key(key);
        self.written();
        meant
    }

    fn on_press(&mut self, x: f32, y: f32, ctx: &mut Ctx) -> bool {
        if self.field().is_some_and(|f| f.press(x, y)) {
            return true;
        }
        // Its buttons are clicked, and the text below them isn't.
        if self.bar.is_some_and(|b| b.contains(x, y)) || !self.text.press(x, y) {
            return false;
        }
        self.named();
        self.text.keys.focus(ctx.hwnd);
        true
    }

    fn on_press_move(&mut self, x: f32, y: f32) {
        match self.field() {
            Some(f) => f.drag(x, y),
            None => self.text.drag(x, y),
        }
    }

    fn over_text(&self, x: f32, y: f32) -> bool {
        self.text.contains(x, y) && !self.bar.is_some_and(|b| b.contains(x, y))
    }

    fn on_hover(&mut self, x: f32, y: f32) {
        self.over_list = self.list.contains(x, y);
    }

    fn holds_open(&self) -> bool {
        self.text.keys.has_keyboard() || self.name.has_keyboard()
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        if self.over_list {
            self.scroll -= delta as f32 / 120.0 * WHEEL_STEP;
        } else {
            self.text.on_wheel(delta);
        }
        true
    }
}

impl Drop for NotesPanel {
    fn drop(&mut self) {
        self.named();
        self.written();
        self.save(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(name: &str) -> NotesPanel {
        let mut n = NotesPanel::new();
        n.load(kept::test_file(name));
        n
    }

    fn write(n: &mut NotesPanel, s: &str) {
        s.chars().for_each(|c| n.text.on_char(c, HWND::default()));
        n.written();
    }

    fn titles(n: &NotesPanel) -> Vec<String> {
        n.notes.iter().map(Note::title).collect()
    }

    #[test]
    fn what_is_written_is_there_again_next_time() {
        let mut n = panel("notes-again");
        write(&mut n, "Milk");
        n.new_note();
        write(&mut n, "Call\nthe bank");
        drop(n);
        let n = panel("notes-again");
        assert_eq!(titles(&n).len(), 2);
        assert!(["Call", "Milk"].iter().all(|t| titles(&n).iter().any(|n| n == t)));
        std::fs::remove_file(kept::test_file("notes-again")).unwrap();
    }

    #[test]
    fn new_ones_dont_pile_up_while_blank() {
        let mut n = panel("notes-blank");
        n.new_note();
        n.new_note();
        assert_eq!(n.notes.len(), 1);
        write(&mut n, "a");
        n.new_note();
        assert_eq!((n.notes.len(), n.open), (2, 0));
        n.dirty = false;
    }

    #[test]
    fn deleting_asks_first_and_opens_the_next() {
        let mut n = panel("notes-delete");
        write(&mut n, "a");
        n.new_note();
        write(&mut n, "b");
        n.delete();
        assert_eq!(n.notes.len(), 2);
        n.delete();
        assert_eq!((titles(&n), n.text.text()), (vec!["a".to_string()], "a"));
        n.delete();
        n.delete();
        assert_eq!((n.notes.len(), n.text.text()), (1, ""));
        std::fs::remove_file(kept::test_file("notes-delete")).unwrap();
    }

    fn call(n: &mut NotesPanel, name: &str) {
        n.rename(HWND::default());
        name.chars().for_each(|c| n.name.on_char(c, HWND::default()));
        n.named();
    }

    #[test]
    fn a_name_stays_whatever_is_written_until_it_is_emptied() {
        let mut n = panel("notes-name");
        write(&mut n, "milk");
        call(&mut n, "");
        assert_eq!(n.notes[0].name, "", "left as it was: still by its first words");
        call(&mut n, " Shopping ");
        assert_eq!((titles(&n), n.text.text()), (vec!["Shopping".to_string()], "milk"), "typed over what it was called");
        write(&mut n, " and tea");
        assert_eq!(titles(&n), ["Shopping"]);
        drop(n);
        let mut n = panel("notes-name");
        assert_eq!(titles(&n), ["Shopping"]);
        call(&mut n, "\u{8}");
        assert_eq!(titles(&n), ["milk and tea"]);
        drop(n);
        std::fs::remove_file(kept::test_file("notes-name")).unwrap();
    }

    #[test]
    fn a_note_with_only_a_name_is_kept() {
        let mut n = panel("notes-only-name");
        call(&mut n, "Ideas");
        n.new_note();
        assert_eq!(titles(&n), ["New note", "Ideas"]);
        n.dirty = false;
    }

    #[test]
    fn the_bar_is_over_the_selection_and_stays_in_the_card() {
        let card = RectF { x: 100.0, y: 50.0, w: 400.0, h: 200.0 };
        let at = |x: f32, y: f32, h: f32| bar_at(card, RectF { x, y, w: 30.0, h });
        assert_eq!((at(150.0, 120.0, 18.0).x, at(150.0, 120.0, 18.0).y), (150.0, 86.0));
        assert_eq!(at(150.0, 60.0, 18.0).y, 82.0, "no room above: below");
        let all = at(490.0, 60.0, 180.0);
        assert!(all.x + all.w <= 500.0 && all.y + all.h <= 250.0);
    }

    #[test]
    fn a_button_of_the_bar_formats_and_is_kept() {
        let mut n = panel("notes-format");
        write(&mut n, "milk");
        n.text.on_char(CTRL_A, HWND::default());
        n.text.format(Format::Bold);
        n.written();
        write(&mut n, "\u{1}");
        drop(n);
        let mut n = panel("notes-format");
        assert_eq!(n.notes[0].text, "milk");
        n.text.select(0..4);
        assert!(n.text.has(Format::Bold) && !n.text.has(Format::Italic));
        drop(n);
        std::fs::remove_file(kept::test_file("notes-format")).unwrap();
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_notes_format() {
        let text = "# Trip to the hills\n**Tickets:** coach B, seats *14* and *15*\n- torch, ~~umbrella~~ rain jacket\n  - __charger__\n> Ask Mira about the `Wi-Fi`\n```\nssh cabin\n```";
        let (text, dress) = crate::ui::markdown::read(text);
        let mut n = NotesPanel::new();
        n.notes = vec![Note { looks: Kept::of(&dress), text: text.clone(), at_ms: now_unix_ms(), ..Note::default() }];
        n.open_note(0);
        crate::ui::painter::shot::tab_as("notes-markdown", PanelId::Notes, |p, area, hits| n.draw(p, area, hits));
        n.text.keys = crate::ui::field::Keyboard::used();
        n.text.select(text.find("coach").unwrap()..text.find(", seats").unwrap());
        n.text.format(Format::Bold);
        crate::ui::painter::shot::tab_as("notes-bar", PanelId::Notes, |p, area, hits| n.draw(p, area, hits));
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_notes_name() {
        let mut n = NotesPanel::new();
        n.notes = vec![Note { name: "Groceries".into(), text: "milk\ntea".into(), at_ms: now_unix_ms(), ..Note::default() }];
        n.open_note(0);
        n.text.keys = crate::ui::field::Keyboard::used();
        n.rename(HWND::default());
        crate::ui::painter::shot::tab_as("notes-name", PanelId::Notes, |p, area, hits| n.draw(p, area, hits));
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_notes() {
        let ago = |text: &str, m: i64| Note { text: text.into(), at_ms: now_unix_ms() - m * 60_000, ..Note::default() };
        let mut n = NotesPanel::new();
        n.notes = vec![
            ago("Trip to the hills\n\nTickets: coach B, seats 14 and 15\nTake: torch, rain jacket, charger\n\nAsk Mira about the guest house", 2),
            ago("Shopping", 90),
            ago("Books to read", 60 * 26),
            ago("Wi-Fi at the café is slow before noon", 60 * 50),
        ];
        n.open_note(0);
        crate::ui::painter::shot::tab(PanelId::Notes, |p, area, hits| n.draw(p, area, hits));
    }
}
