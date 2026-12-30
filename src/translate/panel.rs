//! What is written at the top, the languages under it, the translation below.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

use super::{MOST_BYTES, TARGETS, Trouble, fetch, usual_target};
use crate::clipboard::watch::{self, Payload};
use crate::config::data_dir;
use crate::events::AppEvent;
use crate::i18n::{current, tr};
use crate::kept;
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::confirm::DANGER;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::ui::textbox::TextBox;

const GAP: f32 = 6.0;
const BAR_H: f32 = 24.0;
const NOTE_H: f32 = 14.0;
const GO_W: f32 = 96.0;
const RADIUS: f32 = 8.0;
const PAD: f32 = 10.0;
const COPY_W: f32 = 26.0;
const TEXT: f32 = 13.5;

const GLYPH_COPY: char = '\u{E8C8}';
const GLYPH_COPIED: char = '\u{E73E}';

#[derive(Clone, Debug, PartialEq)]
pub enum TranslateAction {
    /// Into the language at this place in `TARGETS`.
    Into(usize),
    Go,
    Copy,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Idle,
    Waiting,
    Done,
    Trouble(Trouble),
}

pub struct TranslatePanel {
    input: TextBox,
    output: TextBox,
    /// The language chosen; `None` until the tab is first opened.
    to: Option<&'static str>,
    state: State,
    /// Which request is waited for: older answers are dropped.
    run: u64,
    copied: bool,
    over_output: bool,
    /// Where the translation was drawn last.
    result: RectF,
}

impl Default for TranslatePanel {
    fn default() -> Self {
        TranslatePanel {
            input: TextBox::default(),
            output: TextBox::reading(),
            to: None,
            state: State::default(),
            run: 0,
            copied: false,
            over_output: false,
            result: RectF::default(),
        }
    }
}

impl TranslatePanel {
    pub fn new() -> Self {
        Self::default()
    }

    fn to(&self) -> &'static str {
        self.to.unwrap_or_else(|| usual_target(current()))
    }

    /// What would be sent; `None` when there is nothing, or too much.
    fn to_send(&self) -> Option<&str> {
        Some(self.input.text().trim()).filter(|t| !t.is_empty() && t.len() <= MOST_BYTES)
    }

    fn go(&mut self, ctx: &mut Ctx) {
        let Some(text) = self.to_send() else { return };
        let text = text.to_string();
        self.run += 1;
        self.state = State::Waiting;
        self.copied = false;
        self.output.set("");
        fetch(self.run, text, self.to(), ctx.tx.clone());
    }

    fn answered(&mut self, run: u64, answer: &Result<String, Trouble>) -> bool {
        if run != self.run {
            return false;
        }
        match answer {
            Ok(text) => {
                self.output.set(text);
                self.output.to_start();
                self.state = State::Done;
            }
            Err(t) => self.state = State::Trouble(*t),
        }
        true
    }

    fn copy(&mut self, hwnd: HWND) {
        if self.state != State::Done {
            return;
        }
        match watch::write(hwnd, Payload::Text(&self.output.text().replace('\n', "\r\n"))) {
            Ok(()) => self.copied = true,
            Err(e) => log::debug(&format!("copying the translation failed: {e}")),
        }
    }

    fn card(p: &mut Painter, r: RectF, active: bool) -> RectF {
        p.card(r, RADIUS);
        if active {
            let t = p.theme.text;
            p.round_rect(r, RADIUS, crate::config::Rgba(t.0, t.1, t.2, 0x0A));
        }
        RectF { x: r.x + PAD, y: r.y + PAD - 3.0, w: r.w - 2.0 * PAD, h: r.h - PAD - 1.0 }
    }

    fn draw_bar(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let w = (r.w - GO_W - GAP) / TARGETS.len() as f32;
        for (i, (code, shown)) in TARGETS.into_iter().enumerate() {
            let b = RectF { x: r.x + i as f32 * w, w, ..r };
            let on = code == self.to();
            if on {
                p.chosen(b.inset(1.0));
            }
            let color = if on { theme.accent } else { theme.subtext };
            p.text(shown, b, &TextStyle { size: 10.5, color, align: Align::Center, ..TextStyle::default() });
            hits.push(HitRegion { rect: b, action: Action::Translate(TranslateAction::Into(i)), drag: false });
        }
        let go = RectF { x: r.x + r.w - GO_W, w: GO_W, ..r };
        p.button(go);
        let color = if self.to_send().is_some() { theme.text } else { theme.subtext };
        p.text(tr("Translate"), go, &TextStyle { size: 12.0, color, align: Align::Center, ..TextStyle::default() });
        hits.push(HitRegion { rect: go, action: Action::Translate(TranslateAction::Go), drag: false });
    }

    fn draw_result(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let mut inner = Self::card(p, r, false);
        self.result = r;
        let faint = TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() };
        let words = match self.state {
            State::Idle => Some((tr("The translation shows here"), theme.subtext)),
            State::Waiting => Some((tr("Translating…"), theme.subtext)),
            State::Trouble(Trouble::Limit) => Some((tr("Today's free limit is used up"), DANGER)),
            State::Trouble(Trouble::Failed) => Some((tr("Couldn't translate"), DANGER)),
            State::Done => None,
        };
        if let Some((words, color)) = words {
            p.text(words, RectF { h: 18.0, ..inner }, &TextStyle { color, ..faint });
            return;
        }
        inner.w -= COPY_W;
        self.output.draw(p, inner, "", TEXT);
        let b = RectF { x: r.x + r.w - COPY_W - 4.0, y: r.y + 4.0, w: COPY_W, h: 22.0 };
        p.icon(if self.copied { GLYPH_COPIED } else { GLYPH_COPY }, b, 12.0, theme.subtext);
        hits.push(HitRegion { rect: b, action: Action::Translate(TranslateAction::Copy), drag: false });
    }
}

impl Panel for TranslatePanel {
    fn id(&self) -> PanelId {
        PanelId::Translate
    }

    fn on_open(&mut self, _ctx: &mut Ctx) {
        if self.to.is_none() {
            let kept = kept::load::<String>(&data_dir().join("translate.json"));
            self.to = TARGETS.iter().map(|t| t.0).find(|c| *c == kept);
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.input.keys.release();
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let h = ((area.h - BAR_H - NOTE_H - 3.0 * GAP) / 2.0).max(0.0);
        let top = RectF { h, ..area };
        let inner = Self::card(p, top, self.input.keys.active());
        self.input.draw(p, inner, tr("Write or paste a short text, then Enter"), TEXT);
        let bar = RectF { y: top.y + h + GAP, h: BAR_H, ..area };
        self.draw_bar(p, bar, hits);
        self.draw_result(p, RectF { y: bar.y + BAR_H + GAP, h, ..area }, hits);
        // Always on show: what is written here leaves this PC.
        let note = RectF { y: area.y + area.h - NOTE_H, h: NOTE_H, ..area };
        let small = TextStyle { size: 10.5, color: theme.subtext, ..TextStyle::default() };
        p.text(tr("Sent to MyMemory, which keeps it: write nothing private"), RectF { w: note.w - 70.0, ..note }, &small);
        let bytes = self.input.text().trim().len();
        if bytes > 0 {
            let color = if bytes > MOST_BYTES { DANGER } else { theme.subtext };
            p.text(&format!("{bytes} / {MOST_BYTES}"), note, &TextStyle { color, align: Align::Right, ..small });
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Translate(a) = a else { return false };
        match a {
            TranslateAction::Into(i) => {
                let Some((code, _)) = TARGETS.get(*i) else { return false };
                self.to = Some(code);
                if let Err(e) = kept::save(&data_dir().join("translate.json"), &code.to_string()) {
                    log::debug(&format!("keeping the language failed: {e}"));
                }
            }
            TranslateAction::Go => self.go(ctx),
            TranslateAction::Copy => self.copy(ctx.hwnd),
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, _ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::Translated { run, answer } => self.answered(*run, answer),
            _ => false,
        }
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        if !self.input.keys.active() {
            return false;
        }
        match c {
            '\u{1b}' => self.input.keys.release(),
            '\r' => self.go(ctx),
            c => self.input.on_char(c, ctx.hwnd),
        }
        true
    }

    fn on_key(&mut self, key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        self.input.keys.active() && self.input.on_key(key)
    }

    fn on_press(&mut self, x: f32, y: f32, ctx: &mut Ctx) -> bool {
        if !self.input.press(x, y) {
            return false;
        }
        self.input.keys.focus(ctx.hwnd);
        true
    }

    fn on_press_move(&mut self, x: f32, y: f32) {
        self.input.drag(x, y);
    }

    fn over_text(&self, x: f32, y: f32) -> bool {
        self.input.contains(x, y)
    }

    fn on_hover(&mut self, x: f32, y: f32) {
        self.over_output = self.result.contains(x, y);
    }

    fn holds_open(&self) -> bool {
        self.input.keys.has_keyboard()
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        if self.over_output {
            self.output.on_wheel(delta);
        } else {
            self.input.on_wheel(delta);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_and_too_much_are_not_sent() {
        let mut t = TranslatePanel::new();
        assert_eq!(t.to_send(), None);
        t.input.set("  hello  ");
        assert_eq!(t.to_send(), Some("hello"));
        t.input.set(&"ż".repeat(MOST_BYTES / 2 + 1));
        assert_eq!(t.to_send(), None);
    }

    #[test]
    fn only_the_last_requests_answer_is_shown() {
        let mut t = TranslatePanel::new();
        t.run = 2;
        assert!(!t.answered(1, &Ok("old".into())));
        assert!(t.answered(2, &Ok("new".into())));
        assert_eq!((t.output.text(), t.state), ("new", State::Done));
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_translate() {
        let mut t = TranslatePanel::new();
        t.to = Some("fr");
        t.input.set("Where is the nearest train station? I will be there in ten minutes.");
        t.run = 1;
        t.answered(1, &Ok("Où se trouve la gare la plus proche ? Je serai là dans dix minutes.".into()));
        crate::ui::painter::shot::tab_as("translate", PanelId::Translate, |p, area, hits| t.draw(p, area, hits));
    }
}
