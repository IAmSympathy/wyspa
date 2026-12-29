//! Text as it is laid out: all of it at once, or, with formats, line by line,
//! each as far in and as large as what it is.

use std::collections::HashMap;
use std::ops::Range;

use windows::Win32::Graphics::DirectWrite::{DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_WEIGHT, DWRITE_HIT_TEST_METRICS, DWRITE_TEXT_RANGE, IDWriteTextLayout};
use windows::core::{BOOL, HSTRING};

use super::dress::{BOLD, CODE, Dress, ITALIC, Kind, STRIKE, UNDERLINE};
use super::edit::{from_utf16, to_utf16};
use crate::config::Rgba;
use crate::layout::RectF;
use crate::ui::painter::{MONO_FONT, Painter, TextStyle};

/// Selections longer than this many lines are drawn up to there.
const MAX_LINES: usize = 64;
/// How far in points, quotes and code are.
const POINT_IN: f32 = 14.0;
const QUOTE_IN: f32 = 11.0;
const CODE_IN: f32 = 8.0;
/// Above and below code, and above a heading.
const CODE_GAP: f32 = 4.0;
const HEADING_GAP: f32 = 3.0;

/// How high all of `lines` are.
pub fn height_of(lines: &IDWriteTextLayout) -> f32 {
    let mut m = Default::default();
    unsafe { lines.GetMetrics(&mut m) }.map_or(0.0, |_| m.height)
}

struct Part {
    /// Of the text (bytes), without a line end.
    at: Range<usize>,
    text: String,
    bits: Vec<u8>,
    kind: Kind,
    lines: IDWriteTextLayout,
    x: f32,
    y: f32,
    h: f32,
}

pub struct Lines {
    /// At least one.
    parts: Vec<Part>,
    h: f32,
    /// What they were made for: the width and the size.
    made: (f32, f32),
}

fn far_in(k: Kind) -> f32 {
    match k {
        Kind::Point(n) => POINT_IN * (f32::from(n) + 1.0),
        Kind::Quote => QUOTE_IN,
        Kind::Code => CODE_IN,
        _ => 0.0,
    }
}

/// How much higher a line begins for what it and the one before are.
fn gap(before: Option<Kind>, k: Kind) -> f32 {
    let code = if (before == Some(Kind::Code)) != (k == Kind::Code) { CODE_GAP } else { 0.0 };
    code + if before.is_some() && matches!(k, Kind::Heading(_)) { HEADING_GAP } else { 0.0 }
}

fn laid_out(p: &Painter, text: &str, dress: &Dress, at: Range<usize>, kind: Kind, w: f32, st: &TextStyle) -> Option<IDWriteTextLayout> {
    let st = match kind {
        Kind::Heading(n) => TextStyle { size: (st.size * [1.5, 1.27, 1.1][usize::from(n.clamp(1, 3) - 1)]).round(), weight: 700, ..*st },
        Kind::Code => TextStyle { mono: true, ..*st },
        _ => *st,
    };
    let line = &text[at.clone()];
    let lines = p.lines(line, (w - far_in(kind)).max(1.0), &st)?;
    if kind == Kind::Code {
        return Some(lines);
    }
    for (r, look) in dress.runs(at.clone()).into_iter().filter(|(_, look)| *look != 0) {
        let part = units(line, r.start - at.start..r.end - at.start);
        // One that fails only looks plainer.
        unsafe {
            if look & BOLD != 0 {
                let _ = lines.SetFontWeight(DWRITE_FONT_WEIGHT(700), part);
            }
            if look & ITALIC != 0 {
                let _ = lines.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, part);
            }
            if look & UNDERLINE != 0 {
                let _ = lines.SetUnderline(true, part);
            }
            if look & STRIKE != 0 {
                let _ = lines.SetStrikethrough(true, part);
            }
            if look & CODE != 0 {
                let _ = lines.SetFontFamilyName(&HSTRING::from(MONO_FONT), part);
            }
        }
    }
    Some(lines)
}

fn units(text: &str, r: Range<usize>) -> DWRITE_TEXT_RANGE {
    let from = to_utf16(text, r.start);
    DWRITE_TEXT_RANGE { startPosition: from, length: to_utf16(text, r.end) - from }
}

fn places(lines: &IDWriteTextLayout, part: DWRITE_TEXT_RANGE, (x, y): (f32, f32)) -> Vec<RectF> {
    let mut found = vec![DWRITE_HIT_TEST_METRICS::default(); MAX_LINES];
    let mut n = 0;
    // More than fit: the first ones are still filled in.
    let _ = unsafe { lines.HitTestTextRange(part.startPosition, part.length, x, y, Some(&mut found), &mut n) };
    found.iter().take((n as usize).min(MAX_LINES)).map(|m| RectF { x: m.left, y: m.top, w: m.width.max(3.0), h: m.height }).collect()
}

impl Lines {
    pub fn plain(p: &Painter, text: &str, w: f32, st: &TextStyle) -> Option<Lines> {
        let lines = p.lines(text, w, st)?;
        let h = height_of(&lines);
        let part = Part { at: 0..text.len(), text: text.into(), bits: Vec::new(), kind: Kind::Plain, lines, x: 0.0, y: 0.0, h };
        Some(Lines { parts: vec![part], h, made: (w, st.size) })
    }

    /// `old`: what was drawn last; lines that are the same are taken from it.
    pub fn dressed(p: &Painter, text: &str, dress: &Dress, w: f32, st: &TextStyle, old: Option<Lines>) -> Option<Lines> {
        let made = (w, st.size);
        let had: HashMap<(String, Vec<u8>, Kind), IDWriteTextLayout> =
            old.filter(|o| o.made == made).map(|o| o.parts.into_iter().map(|p| ((p.text, p.bits, p.kind), p.lines)).collect()).unwrap_or_default();
        let (mut parts, mut start, mut y, mut before) = (Vec::new(), 0, 0.0, None);
        for (line, kind) in text.split('\n').zip(dress.kinds().iter().copied()) {
            let at = start..start + line.len();
            start = at.end + 1;
            let key = (line.to_string(), dress.bits()[at.clone()].to_vec(), kind);
            let lines = match had.get(&key) {
                Some(l) => l.clone(),
                None => laid_out(p, text, dress, at.clone(), kind, w, st)?,
            };
            y += gap(before, kind);
            let h = height_of(&lines);
            parts.push(Part { at, text: key.0, bits: key.1, kind, lines, x: far_in(kind), y, h });
            y += h;
            before = Some(kind);
        }
        let h = y + gap(before, Kind::Plain);
        Some(Lines { parts, h, made })
    }

    pub fn height(&self) -> f32 {
        self.h
    }

    /// The caret's place at `at` (x, top, height).
    pub fn caret(&self, at: usize) -> Option<(f32, f32, f32)> {
        let part = &self.parts[self.parts.partition_point(|p| p.at.start <= at).saturating_sub(1)];
        let (mut x, mut y, mut m) = (0f32, 0f32, DWRITE_HIT_TEST_METRICS::default());
        unsafe { part.lines.HitTestTextPosition(to_utf16(&part.text, at - part.at.start), false, &mut x, &mut y, &mut m).ok()? };
        Some((part.x + x, part.y + y, m.height))
    }

    /// The character at a point, and the nearest of its sides.
    pub fn hit(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let part = &self.parts[self.parts.partition_point(|p| p.y <= y).saturating_sub(1)];
        let (mut after, mut inside, mut m) = (BOOL(0), BOOL(0), DWRITE_HIT_TEST_METRICS::default());
        unsafe { part.lines.HitTestPoint(x - part.x, y - part.y, &mut after, &mut inside, &mut m).ok()? };
        let side = if after.as_bool() { m.length } else { 0 };
        let at = |unit: u32| part.at.start + from_utf16(&part.text, unit);
        Some((at(m.textPosition), at(m.textPosition + side)))
    }

    /// Where a part of the text is, line by line.
    pub fn places(&self, r: Range<usize>, (x, y): (f32, f32)) -> Vec<RectF> {
        if r.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for p in self.parts.iter().filter(|p| p.at.start < r.end && p.at.end >= r.start) {
            let within = r.start.max(p.at.start) - p.at.start..r.end.min(p.at.end) - p.at.start;
            // Only its line end, except on an empty line, isn't shown.
            if !within.is_empty() || p.at.is_empty() {
                out.extend(places(&p.lines, units(&p.text, within), (x + p.x, y + p.y)));
            }
        }
        out
    }

    /// What is behind the words: the ground of code, the bar of a quote, the
    /// dot of a point. `view`: what is on show.
    pub fn draw_behind(&self, p: &mut Painter, (x, y): (f32, f32), view: RectF) {
        let theme = p.theme.clone();
        let faint = |a: u8| Rgba(theme.text.0, theme.text.1, theme.text.2, a);
        let mut i = 0;
        while i < self.parts.len() {
            let (first, kind) = (&self.parts[i], self.parts[i].kind);
            // Lines of code or of a quote that follow one another are one.
            let n = if matches!(kind, Kind::Code | Kind::Quote) { self.parts[i..].iter().take_while(|p| p.kind == kind).count() } else { 1 };
            let last = &self.parts[i + n - 1];
            i += n;
            let all = RectF { x, y: y + first.y, w: view.w, h: last.y + last.h - first.y };
            if all.y > view.y + view.h || all.y + all.h < view.y {
                continue;
            }
            match kind {
                Kind::Code => p.round_rect(RectF { y: all.y - CODE_GAP / 2.0, h: all.h + CODE_GAP, ..all }, 5.0, faint(0x16)),
                Kind::Quote => p.round_rect(RectF { y: all.y + 1.0, w: 3.0, h: all.h - 2.0, ..all }, 1.5, faint(0x50)),
                Kind::Point(_) => {
                    if let Some((_, top, h)) = self.caret(first.at.start) {
                        p.circle(x + first.x - POINT_IN / 2.0 - 1.0, y + top + h / 2.0 + 0.5, 2.3, theme.accent);
                    }
                }
                _ => {}
            }
        }
        for part in self.parts.iter().filter(|p| p.kind != Kind::Code && on_show(p, y, view)) {
            let mut from = 0;
            for look in part.bits.chunk_by(|a, b| a & CODE == b & CODE) {
                let r = from..from + look.len();
                from = r.end;
                if look[0] & CODE != 0 {
                    places(&part.lines, units(&part.text, r), (x + part.x, y + part.y)).iter().for_each(|c| p.round_rect(*c, 3.0, faint(0x1E)));
                }
            }
        }
    }

    pub fn draw(&self, p: &mut Painter, (x, y): (f32, f32), view: RectF) {
        let (text, soft) = (p.theme.text, p.theme.subtext);
        for part in self.parts.iter().filter(|p| on_show(p, y, view)) {
            p.draw_lines(&part.lines, x + part.x, y + part.y, if part.kind == Kind::Quote { soft } else { text });
        }
    }
}

fn on_show(part: &Part, y: f32, view: RectF) -> bool {
    y + part.y < view.y + view.h && y + part.y + part.h > view.y
}
