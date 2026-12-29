//! The shells to choose from, what the chosen one has said, and a line to
//! write commands in.

use std::path::Path;

use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_NEXT, VK_PRIOR, VK_UP};

use super::Shell;
use super::screen::Screen;
use super::session::{Session, home};
use crate::clipboard::panel::{clear_confirmed, tick_ms};
use crate::config::Rgba;
use crate::events::{AppEvent, EventSender};
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::settings::edit::{save_key, toml_string};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::ui::textbox::TextBox;

const TOP_H: f32 = 24.0;
const GAP: f32 = 8.0;
const RADIUS: f32 = 8.0;
/// The corners of what is chosen or asked, as the chosen tab's.
const SMALL_RADIUS: f32 = 6.0;
const PAD: f32 = 10.0;
const TEXT: f32 = 12.0;
/// The line to write in: its room above and below, and the most of a long
/// command on show.
const INPUT_PAD: f32 = 7.0;
const INPUT_LINES: f32 = 3.0;
const INPUT_X: f32 = 18.0;
/// Commands that can be brought back.
const MOST_KEPT: usize = 100;
/// While something runs: has the shell ended?
const LOOK_MS: u32 = 500;
/// Stop pressed again this soon ends the shell too.
const STOP_AGAIN_MS: u64 = 3000;
const CTRL_C: char = '\u{3}';

const GLYPH_STOP: char = '\u{E71A}';
const GLYPH_CLEAR: char = '\u{E74D}';
const DANGER: Rgba = Rgba(0xFF, 0x6B, 0x62, 0xFF);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TermAction {
    Pick(Shell),
    Stop,
    /// The screen; only the second click does it.
    Clear,
}

/// One shell's screen, and the shell once it was needed.
#[derive(Default)]
struct Side {
    screen: Screen,
    session: Option<Session>,
    stopped_at: Option<u64>,
}

impl Side {
    fn folder(&self) -> String {
        self.screen.folder.clone().unwrap_or_else(|| home().display().to_string())
    }

    /// Whether a command runs: what is typed now is for it.
    fn busy(&self) -> bool {
        self.session.is_some() && self.screen.greeted && !self.screen.ready
    }

    /// Takes over what the shell has said; whether that is anything new.
    fn look(&mut self) -> bool {
        let Some(s) = &mut self.session else { return false };
        let new = s.take();
        let ended = s.ended();
        self.screen.write(&new);
        if ended {
            self.session = None;
            self.screen.restarted();
            self.screen.folder = None;
        }
        ended || !new.is_empty()
    }

    fn start(&mut self, shell: Shell, tx: &EventSender) {
        if self.session.is_some() {
            return;
        }
        // Not a folder: it may be in the registry, or gone.
        let at = self.screen.folder.take().filter(|f| Path::new(f).is_dir());
        self.screen.restarted();
        match Session::start(shell, &at.map_or_else(home, Into::into), tx) {
            Ok(s) => self.session = Some(s),
            Err(e) => self.screen.say(&trf("Couldn't start {}: {}", &[&shell.name(), &e])),
        }
    }

    fn stop(&mut self, shell: Shell, tx: &EventSender) {
        let Some(s) = &self.session else { return };
        let again = self.stopped_at.is_some_and(|t| tick_ms().saturating_sub(t) < STOP_AGAIN_MS);
        self.stopped_at = Some(tick_ms());
        // The shell goes on after a program of its own. What it does itself
        // only ends with it: another one goes on in the same folder.
        if again || !s.stop_programs() {
            self.session = None;
            let folder = self.screen.folder.clone();
            self.screen.say(tr("Stopped"));
            self.start(shell, tx);
            self.screen.folder = folder;
        }
    }
}

pub struct TerminalPanel {
    shell: Shell,
    sides: [Side; 2],
    input: TextBox,
    output: TextBox,
    /// What the output box shows is not the screen any more.
    stale: bool,
    /// Commands sent, the latest last, and the one brought back.
    sent: Vec<String>,
    recalled: Option<usize>,
    /// The mouse went down in the output, not where one writes.
    in_output: bool,
    /// When the bin was clicked first.
    clear_armed: Option<u64>,
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

impl TerminalPanel {
    pub fn new() -> Self {
        Self {
            shell: Shell::default(),
            sides: Default::default(),
            input: TextBox::mono(),
            output: TextBox::output(),
            stale: true,
            sent: Vec::new(),
            recalled: None,
            in_output: false,
            clear_armed: None,
        }
    }

    fn side(&mut self) -> &mut Side {
        &mut self.sides[self.shell as usize]
    }

    fn enter(&mut self, tx: &EventSender) {
        let text = self.input.text().to_string();
        let shell = self.shell;
        let side = &mut self.sides[shell as usize];
        self.stale |= side.look();
        if side.busy() {
            side.screen.answer(&text);
            if let Some(s) = &side.session {
                s.send(&text);
            }
        } else if text.trim().is_empty() {
            return;
        } else {
            if shell.clears(&text) {
                side.screen.clear();
            } else {
                side.start(shell, tx);
                if let Some(s) = &side.session {
                    let folder = side.folder();
                    side.screen.command(&folder, &text);
                    s.send(&text);
                }
            }
            self.sent.retain(|c| *c != text);
            self.sent.push(text);
            if self.sent.len() > MOST_KEPT {
                self.sent.remove(0);
            }
        }
        self.recalled = None;
        self.input.set("");
        self.output.to_end();
        self.stale = true;
    }

    /// The command before or after the one brought back last.
    fn recall(&mut self, back: bool) {
        let at = match (self.recalled, back) {
            (None, true) => self.sent.len().checked_sub(1),
            (None, false) => return,
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) => Some(i + 1).filter(|i| *i < self.sent.len()),
        };
        self.recalled = at;
        let text = at.and_then(|i| self.sent.get(i)).cloned().unwrap_or_default();
        self.input.set(&text);
    }

    fn asks_to_clear(&self) -> bool {
        clear_confirmed(self.clear_armed, tick_ms())
    }

    /// The bin: asks first.
    fn clear(&mut self) {
        if !self.asks_to_clear() {
            self.clear_armed = Some(tick_ms());
            return;
        }
        self.clear_armed = None;
        self.side().screen.clear();
        self.stale = true;
    }

    fn stop(&mut self, tx: &EventSender) {
        let shell = self.shell;
        self.side().stop(shell, tx);
        self.stale = true;
    }

    /// The shells at the left, the folder, and the buttons at the right.
    fn draw_top(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let mut x = r.x;
        for s in Shell::ALL {
            let on = s == self.shell;
            let st = TextStyle { size: 12.0, weight: 600, color: if on { theme.text } else { theme.subtext }, align: Align::Center, ..TextStyle::default() };
            let chip = RectF { x, w: p.text_width(s.name(), &st).ceil() + 22.0, ..r };
            if on {
                p.round_rect(chip, SMALL_RADIUS, faint(theme.text, 0x16));
                p.round_rect_stroke(chip, SMALL_RADIUS, 1.0, faint(theme.text, 0x14));
            }
            p.text(s.name(), chip, &st);
            hits.push(HitRegion { rect: chip, action: Action::Term(TermAction::Pick(s)), drag: false });
            x += chip.w + 4.0;
        }
        let busy = self.side().busy();
        let mut right = r.x + r.w;
        for (glyph, action, shows) in [(GLYPH_CLEAR, TermAction::Clear, !self.output.text().is_empty()), (GLYPH_STOP, TermAction::Stop, busy)] {
            if shows && action == TermAction::Clear && self.asks_to_clear() {
                let st = TextStyle { size: 11.5, weight: 600, color: DANGER, align: Align::Center, ..TextStyle::default() };
                let word = tr("Clear?");
                let w = p.text_width(word, &st).ceil() + 20.0;
                right -= w;
                let b = RectF { x: right, w, ..r };
                p.round_rect(b, SMALL_RADIUS, faint(DANGER, 0x26));
                p.round_rect_stroke(b, SMALL_RADIUS, 1.0, faint(DANGER, 0x66));
                p.text(word, b, &st);
                hits.push(HitRegion { rect: b, action: Action::Term(action), drag: false });
                right -= 4.0;
            } else if shows {
                right -= r.h;
                let b = RectF { x: right, w: r.h, ..r };
                p.icon(glyph, b, 12.0, if action == TermAction::Stop { theme.accent } else { theme.subtext });
                hits.push(HitRegion { rect: b, action: Action::Term(action), drag: false });
                right -= 4.0;
            }
        }
        let folder = self.side().folder();
        let at = RectF { x: x + 8.0, w: (right - x - 16.0).max(0.0), ..r };
        p.text(&folder, at, &TextStyle { size: 11.0, color: theme.subtext, align: Align::Right, ..TextStyle::default() });
    }
}

impl Panel for TerminalPanel {
    fn id(&self) -> PanelId {
        PanelId::Terminal
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.shell = ctx.cfg.terminal.shell;
        self.stale = true;
    }

    /// What runs goes on.
    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.input.keys.release();
        self.clear_armed = None;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        self.clear_armed = self.clear_armed.filter(|t| clear_confirmed(Some(*t), tick_ms()));
        let changed = self.side().look();
        if std::mem::take(&mut self.stale) || changed {
            let shown = self.side().screen.shown();
            self.output.follow_text(&shown);
        }
        self.draw_top(p, RectF { h: TOP_H, ..area }, hits);

        let theme = p.theme.clone();
        let card = RectF { y: area.y + TOP_H + GAP, h: area.h - TOP_H - GAP, ..area };
        p.card(card, RADIUS);
        if self.input.keys.active() {
            p.round_rect(card, RADIUS, faint(theme.text, 0x0A));
        }
        let w = card.w - 2.0 * PAD - INPUT_X;
        let one = p.lines("x", w, &TextStyle { size: TEXT, mono: true, ..TextStyle::default() }).map_or(TEXT * 1.2, |l| crate::ui::lines::height_of(&l));
        let input_h = self.input.measure(p, w, TEXT).clamp(one, one * INPUT_LINES);
        let input = RectF { x: card.x + PAD + INPUT_X, y: card.y + card.h - INPUT_PAD - input_h, w, h: input_h };
        let line = input.y - INPUT_PAD;
        self.output.draw(p, RectF { x: card.x + PAD, y: card.y + PAD - 3.0, w: card.w - 2.0 * PAD, h: line - card.y - PAD }, "", TEXT);
        p.round_rect(RectF { x: card.x + PAD, y: line, w: card.w - 2.0 * PAD, h: 1.0 }, 0.0, faint(theme.text, 0x14));
        let busy = self.side().busy();
        let mark = TextStyle { size: TEXT, weight: 700, color: if busy { theme.subtext } else { theme.accent }, mono: true, ..TextStyle::default() };
        p.text(if busy { "…" } else { ">" }, RectF { x: card.x + PAD, w: INPUT_X, h: one, ..input }, &mark);
        self.input.draw(p, input, if busy { tr("Answer what is running…") } else { tr("Type a command…") }, TEXT);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Term(a) = a else { return false };
        if *a != TermAction::Clear {
            self.clear_armed = None;
        }
        match a {
            TermAction::Pick(s) => {
                if *s != self.shell {
                    self.shell = *s;
                    self.stale = true;
                    self.output.set("");
                    if let Err(e) = save_key("terminal", "shell", &toml_string(s.config_name())) {
                        log::debug(&format!("terminal: {e}"));
                    }
                }
                self.input.keys.focus(ctx.hwnd);
            }
            TermAction::Stop => self.stop(ctx.tx),
            TermAction::Clear => self.clear(),
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, _ctx: &mut Ctx) -> bool {
        if !matches!(e, AppEvent::Terminal) {
            return false;
        }
        let shown = self.shell as usize;
        let mut new = false;
        for (i, side) in self.sides.iter_mut().enumerate() {
            new |= side.look() && i == shown;
        }
        self.stale |= new;
        new
    }

    fn tick_ms(&self) -> Option<u32> {
        (self.clear_armed.is_some() || self.sides[self.shell as usize].busy()).then_some(LOOK_MS)
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        if !self.input.keys.active() {
            return false;
        }
        self.clear_armed = None;
        match c {
            '\u{1b}' => self.input.keys.release(),
            '\r' | '\n' => self.enter(ctx.tx),
            '\t' => return false,
            // As in a console: copies what is selected, else stops.
            CTRL_C if self.input.has_selection() => self.input.on_char(c, ctx.hwnd),
            CTRL_C if self.output.has_selection() => self.output.on_char(c, ctx.hwnd),
            CTRL_C if self.side().busy() => self.stop(ctx.tx),
            c => self.input.on_char(c, ctx.hwnd),
        }
        true
    }

    fn on_key(&mut self, key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        if !self.input.keys.active() {
            return false;
        }
        match key {
            VK_UP | VK_DOWN if !self.input.text().contains('\n') => self.recall(key == VK_UP),
            VK_PRIOR => self.output.on_wheel(240),
            VK_NEXT => self.output.on_wheel(-240),
            _ => return self.input.on_key(key),
        }
        true
    }

    fn on_press(&mut self, x: f32, y: f32, ctx: &mut Ctx) -> bool {
        self.in_output = self.output.press(x, y);
        if !self.in_output && !self.input.press(x, y) {
            return false;
        }
        // What is selected is in one place only, so Ctrl+C is clear.
        if self.in_output { self.input.deselect() } else { self.output.deselect() }
        self.clear_armed = None;
        self.input.keys.focus(ctx.hwnd);
        true
    }

    fn on_press_move(&mut self, x: f32, y: f32) {
        if self.in_output { self.output.drag(x, y) } else { self.input.drag(x, y) }
    }

    fn holds_open(&self) -> bool {
        self.input.keys.has_keyboard()
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.output.on_wheel(delta);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(sent: &[&str]) -> TerminalPanel {
        TerminalPanel { sent: sent.iter().map(|s| s.to_string()).collect(), ..TerminalPanel::new() }
    }

    #[test]
    fn earlier_commands_come_back() {
        let mut t = with(&["dir", "cd \\"]);
        t.recall(false);
        assert_eq!(t.input.text(), "");
        t.recall(true);
        assert_eq!(t.input.text(), "cd \\");
        t.recall(true);
        t.recall(true);
        assert_eq!(t.input.text(), "dir");
        t.recall(false);
        assert_eq!(t.input.text(), "cd \\");
        t.recall(false);
        assert_eq!(t.input.text(), "");
        with(&[]).recall(true);
    }

    #[test]
    fn nothing_runs_until_a_command_is_sent() {
        let t = TerminalPanel::new();
        assert!(t.sides.iter().all(|s| s.session.is_none() && !s.busy()));
        assert_eq!(t.tick_ms(), None);
    }

    #[test]
    fn the_bin_asks_before_it_clears() {
        let mut t = TerminalPanel::new();
        t.side().screen.write("words\r\n");
        t.clear();
        assert_eq!(t.side().screen.shown(), "words");
        assert_eq!(t.tick_ms(), Some(LOOK_MS), "the question goes away by itself");
        t.clear();
        assert_eq!(t.side().screen.shown(), "");
        assert_eq!(t.tick_ms(), None);
        // Asked long ago: it asks again.
        t.side().screen.write("words");
        t.clear_armed = Some(tick_ms().saturating_sub(60_000));
        t.clear();
        assert_eq!(t.side().screen.shown(), "words");
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_terminal() {
        let mut t = TerminalPanel::new();
        let s = &mut t.side().screen;
        s.folder = Some("C:\\Users\\Mira\\Projects\\garden".into());
        s.command("C:\\Users\\Mira\\Projects\\garden", "git status --short");
        s.write(" M src/beds.rs\r\n?? notes.txt\r\n");
        s.command("C:\\Users\\Mira\\Projects\\garden", "cargo test");
        s.write("running 12 tests\r\ntest result: ok. 12 passed; 0 failed\r\n");
        crate::ui::painter::shot::tab(PanelId::Terminal, |p, area, hits| t.draw(p, area, hits));
        t.clear();
        crate::ui::painter::shot::tab_as("tab-terminal-clear", PanelId::Terminal, |p, area, hits| t.draw(p, area, hits));
    }
}
