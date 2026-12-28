//! Writing with formats: what the bar and the keys do to the selection, and
//! the signs of markdown, which turn into the format they stand for.

use std::ops::Range;

use super::{MAX_TEXT, Text, line_at};
use crate::ui::dress::{BOLD, CODE, Dress, Format, ITALIC, Kind, MOST_IN, STRIKE, UNDERLINE, line_ends};
use crate::ui::markdown;

fn bit(f: Format) -> Option<u8> {
    match f {
        Format::Bold => Some(BOLD),
        Format::Italic => Some(ITALIC),
        Format::Underline => Some(UNDERLINE),
        Format::Strike => Some(STRIKE),
        Format::Code => Some(CODE),
        Format::Heading | Format::Quote | Format::List => None,
    }
}

impl Text {
    pub fn dressed(text: &str, dress: Dress) -> Text {
        let dress = if dress.fits(text) { dress } else { Dress::plain(text) };
        Text { dress, ..Text::new(text) }
    }

    pub fn dress(&self) -> &Dress {
        &self.dress
    }

    fn line_of(&self, at: usize) -> usize {
        line_ends(&self.text[..at])
    }

    fn kind(&self) -> Kind {
        self.dress.kinds()[self.line_of(self.caret)]
    }

    fn set_kind(&mut self, k: Kind) {
        self.dress.set_kind(self.line_of(self.caret), k);
    }

    /// The numbers of the lines that are selected, without a last one of
    /// which only the start is reached.
    fn lines(&self) -> Range<usize> {
        let s = self.selection();
        let (first, last) = (self.line_of(s.start), self.line_of(s.end));
        let only_reached = last > first && self.text.as_bytes()[s.end - 1] == b'\n';
        first..if only_reached { last } else { last + 1 }
    }

    /// What is selected, but for blanks and blocks of code.
    fn words(&self) -> Vec<usize> {
        let s = self.selection();
        let mut line = self.line_of(s.start);
        let mut out = Vec::new();
        for (i, c) in self.text[s.clone()].char_indices() {
            if c == '\n' {
                line += 1;
            } else if !c.is_whitespace() && self.dress.kinds()[line] != Kind::Code {
                out.push(s.start + i);
            }
        }
        out
    }

    /// Whether the code button means whole lines here.
    fn code_is_lines(&self) -> bool {
        self.dress.kinds()[self.lines()].contains(&Kind::Code) || self.selected().trim().contains('\n')
    }

    /// Whether all that is selected is in this format.
    pub fn has(&self, f: Format) -> bool {
        let kinds = &self.dress.kinds()[self.lines()];
        match f {
            Format::Heading => kinds.iter().all(|k| matches!(k, Kind::Heading(_))),
            Format::Quote => kinds.iter().all(|k| *k == Kind::Quote),
            Format::List => kinds.iter().all(|k| matches!(k, Kind::Point(_))),
            Format::Code if self.code_is_lines() => kinds.iter().all(|k| *k == Kind::Code),
            f => {
                let (bit, words) = (bit(f).unwrap_or(0), self.words());
                if self.selection().is_empty() {
                    return self.pen_now() & bit != 0;
                }
                !words.is_empty() && words.iter().all(|i| self.dress.bits()[*i] & bit != 0)
            }
        }
    }

    /// What a character typed now looks like.
    fn pen_now(&self) -> u8 {
        self.pen.unwrap_or_else(|| self.look_at(self.caret))
    }

    /// Puts the selection in this format, or takes it off when all of it has
    /// it. With nothing selected, what is typed next gets it.
    pub fn format(&mut self, f: Format) {
        let on = !self.has(f);
        let lines = match f {
            Format::Heading | Format::Quote | Format::List => true,
            Format::Code => self.code_is_lines(),
            _ => false,
        };
        if lines {
            self.keep_step();
            let of = self.lines();
            // The first line says which size is next, so that all get the same.
            let next = match self.dress.kinds()[of.start] {
                Kind::Heading(3) => Kind::Plain,
                Kind::Heading(n) => Kind::Heading(n + 1),
                _ => Kind::Heading(1),
            };
            for line in of {
                let was = self.dress.kinds()[line];
                let kind = match f {
                    Format::Heading => next,
                    _ if !on => Kind::Plain,
                    Format::Quote => Kind::Quote,
                    Format::Code => Kind::Code,
                    _ if matches!(was, Kind::Point(_)) => was,
                    _ => Kind::Point(0),
                };
                self.dress.set_kind(line, kind);
            }
        } else if let Some(bit) = bit(f) {
            let s = self.selection();
            if s.is_empty() {
                self.pen = (self.kind() != Kind::Code).then_some(self.pen_now() ^ bit);
            } else if let (Some(first), Some(last)) = (self.words().first().copied(), self.words().last().copied()) {
                self.keep_step();
                // From word to word: blanks at the ends stay as they are.
                let end = last + self.text[last..].chars().next().map_or(0, char::len_utf8);
                for r in self.dress.runs(first..end) {
                    self.dress.put(r.0, bit, on);
                }
            }
        }
        self.in_word = false;
    }

    /// A typed character; signs that are complete with it become their format,
    /// as a step of its own, so that undoing brings them back.
    pub fn type_rich(&mut self, c: char) {
        if c == '\n' {
            return self.enter();
        }
        self.type_char(c);
        let line = line_at(&self.text, self.caret);
        let kind = self.kind();
        let whole = &self.text[line.clone()];
        if c == '`' && whole == "```" && matches!(kind, Kind::Plain | Kind::Code) {
            self.keep_step();
            self.cut(line);
            return self.set_kind(if kind == Kind::Code { Kind::Plain } else { Kind::Code });
        }
        let head = &self.text[line.start..self.caret];
        if kind == Kind::Code || self.dress.bits()[self.caret - c.len_utf8()] & CODE != 0 {
            return;
        }
        match c {
            ' ' if kind == Kind::Plain => {
                if let Some((kind, _)) = markdown::lead(head).filter(|(_, n)| *n == head.len()) {
                    self.keep_step();
                    self.cut(line.start..self.caret);
                    self.set_kind(kind);
                }
            }
            '*' | '_' | '~' | '`' => {
                let Some(e) = markdown::closed(head) else { return };
                let at = |r: Range<usize>| line.start + r.start..line.start + r.end;
                let (all, inner) = (at(e.all), at(e.inner));
                if self.dress.bits()[all.start] & CODE != 0 {
                    return;
                }
                let before = self.dress.bits()[all.start] & self.dress.bits()[all.end - 1];
                self.keep_step();
                self.dress.put(inner.clone(), e.bit, true);
                self.cut(inner.end..all.end);
                self.cut(all.start..inner.start);
                self.go_to(all.start + inner.len(), false);
                // Writing goes on as before the signs.
                self.pen = Some(before);
            }
            _ => {}
        }
    }

    /// Takes a part out within the step that has begun.
    fn cut(&mut self, r: Range<usize>) {
        self.dress.splice(&self.text, r.clone(), &Dress::default());
        self.text.replace_range(r.clone(), "");
        self.go_to(r.start, false);
    }

    /// A new line; on an empty one, the list or quote is over instead, and code
    /// on the second empty one at its end.
    fn enter(&mut self) {
        let (n, kind, line) = (self.line_of(self.caret), self.kind(), line_at(&self.text, self.caret));
        let code_ends = n > 0 && self.dress.kinds()[n - 1] == Kind::Code && self.dress.kinds().get(n + 1) != Some(&Kind::Code) && line_at(&self.text, line.start - 1).is_empty();
        if self.selection().is_empty() && line.is_empty() && kind != Kind::Plain && (kind != Kind::Code || code_ends) {
            self.keep_step();
            if kind == Kind::Code {
                self.cut(line.start - 1..line.start);
            }
            self.in_word = false;
            return self.set_kind(Kind::Plain);
        }
        let from = self.selection().start;
        self.type_char('\n');
        let n = self.line_of(from);
        // A heading is one line: the one that keeps its words.
        if matches!(self.dress.kinds()[n], Kind::Heading(_)) && self.caret > from {
            let empty = line_at(&self.text, from).is_empty();
            self.dress.set_kind(if empty { n } else { n + 1 }, Kind::Plain);
        }
    }

    /// At the start of a line, what the line is goes first.
    pub fn backspace_rich(&mut self, word: bool) {
        let at_start = line_at(&self.text, self.caret).start == self.caret;
        if !self.selection().is_empty() || !at_start || self.kind() == Kind::Plain {
            return self.backspace(word);
        }
        self.keep_step();
        self.in_word = false;
        self.set_kind(match self.kind() {
            Kind::Point(n) if n > 0 => Kind::Point(n - 1),
            _ => Kind::Plain,
        });
    }

    /// Tab in a list moves its points in or out; false elsewhere.
    pub fn move_points(&mut self, out: bool) -> bool {
        let lines = self.lines();
        if !self.dress.kinds()[lines.clone()].iter().all(|k| matches!(k, Kind::Point(_))) {
            return false;
        }
        self.keep_step();
        for line in lines {
            if let Kind::Point(n) = self.dress.kinds()[line] {
                self.dress.set_kind(line, Kind::Point(if out { n.saturating_sub(1) } else { (n + 1).min(MOST_IN) }));
            }
        }
        true
    }

    /// What is selected, with its looks, to put in elsewhere.
    pub fn taken(&self) -> (String, Dress) {
        (self.selected().to_string(), self.dress.part(&self.text, self.selection()))
    }

    /// Pasted text with its looks.
    pub fn insert_dressed(&mut self, s: &str, dress: &Dress) {
        let room = MAX_TEXT.saturating_sub(self.text.chars().count() - self.selected().chars().count());
        if s.chars().count() > room || self.kind() == Kind::Code || !dress.fits(s) {
            return self.insert(s);
        }
        if s.is_empty() {
            return;
        }
        self.keep_step();
        self.put_in(s, dress);
    }

    fn put_in(&mut self, s: &str, dress: &Dress) {
        let gone = self.selection();
        self.dress.splice(&self.text, gone.clone(), dress);
        self.text.replace_range(gone.clone(), s);
        self.go_to(gone.start + s.len(), false);
    }

    /// Pasted text from elsewhere, first as it is; then the markdown in it
    /// becomes its format, as a step of its own.
    pub fn insert_markdown(&mut self, s: &str) {
        let (from, steps) = (self.selection().start, self.before.len());
        let was = self.clone();
        self.insert(s);
        let put = from..self.caret;
        let (text, dress) = markdown::read(&self.text[put.clone()]);
        let verbatim = was.kind() == Kind::Code || was.look_at(from) & CODE != 0;
        if verbatim || dress.is_plain() && text == self.text[put.clone()] || self.before.len() == steps && was.text == self.text {
            return;
        }
        self.keep_step();
        // Onto what was there before, so that lines are what they would be.
        (self.text, self.dress, self.caret, self.anchor) = (was.text, was.dress, was.caret, was.anchor);
        self.put_in(&text, &dress);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Format::*;

    fn typed(s: &str) -> Text {
        let mut t = Text::default();
        s.chars().for_each(|c| t.type_rich(c));
        t
    }

    fn select(t: &mut Text, words: &str) {
        let at = t.as_str().find(words).unwrap();
        t.go_to(at, false);
        t.go_to(at + words.len(), true);
    }

    fn with(t: &Text, bit: u8) -> String {
        t.dress.runs(0..t.text.len()).into_iter().filter(|(_, b)| b & bit != 0).map(|(r, _)| &t.text[r]).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn typed_signs_are_gone_once_they_are_complete() {
        let mut t = typed("a **bold** *it* ~~no~~ `x` __u__ end");
        assert_eq!(t.as_str(), "a bold it no x u end");
        assert_eq!([BOLD, ITALIC, STRIKE, CODE, UNDERLINE].map(|b| with(&t, b)), ["bold", "it", "no", "x", "u"]);
        t = typed("***both***.");
        assert_eq!((t.as_str(), with(&t, BOLD), with(&t, ITALIC)), ("both.", "both".into(), "both".into()));
        // Undoing brings the signs back, as typed.
        let mut t = typed("**a**");
        assert_eq!(t.caret(), 1);
        assert!(t.undo());
        assert_eq!((t.as_str(), t.dress.is_plain()), ("**a**", true));
    }

    #[test]
    fn a_line_becomes_what_its_sign_says_and_backspace_takes_it_back() {
        let mut t = typed("# Trip\n- one\ntwo\n\nend");
        assert_eq!(t.as_str(), "Trip\none\ntwo\nend");
        assert_eq!(t.dress.kinds(), [Kind::Heading(1), Kind::Point(0), Kind::Point(0), Kind::Plain]);
        t.go_to(5, false);
        t.backspace_rich(false);
        assert_eq!((t.as_str(), t.dress.kinds()[1]), ("Trip\none\ntwo\nend", Kind::Plain));
        t.backspace_rich(false);
        assert_eq!((t.as_str(), t.dress.kinds()), ("Tripone\ntwo\nend", &[Kind::Heading(1), Kind::Point(0), Kind::Plain][..]));
    }

    #[test]
    fn a_block_of_code_takes_everything_as_it_is() {
        let t = typed("```**a**\n\n- b\n\n\nc");
        assert_eq!(t.as_str(), "**a**\n\n- b\nc", "two empty lines at its end close it");
        assert_eq!(t.dress.kinds(), [Kind::Code, Kind::Code, Kind::Code, Kind::Plain]);
        let t = typed("```a\n```c");
        assert_eq!((t.as_str(), t.dress.kinds()), ("a\nc", &[Kind::Code, Kind::Plain][..]));
    }

    #[test]
    fn a_heading_broken_in_two_stays_with_its_words() {
        let mut t = typed("# Trip");
        t.go_to(0, false);
        t.type_rich('\n');
        assert_eq!(t.dress.kinds(), [Kind::Plain, Kind::Heading(1)]);
        t.go_to(3, false);
        t.type_rich('\n');
        assert_eq!(t.dress.kinds(), [Kind::Plain, Kind::Heading(1), Kind::Plain]);
    }

    #[test]
    fn a_button_puts_a_format_on_and_takes_it_off() {
        let mut t = Text::new("one two three");
        select(&mut t, "two ");
        t.format(Bold);
        assert_eq!((with(&t, BOLD), t.selected(), t.has(Bold)), ("two".into(), "two ", true));
        select(&mut t, "one two");
        assert!(!t.has(Bold), "only a part");
        t.format(Bold);
        assert_eq!(with(&t, BOLD), "one two");
        select(&mut t, "two");
        t.format(Italic);
        t.format(Bold);
        assert_eq!((with(&t, BOLD), with(&t, ITALIC), t.as_str()), ("one ".into(), "two".into(), "one two three"));
        assert!(t.undo() && t.undo() && t.undo() && t.undo() && !t.undo());
        assert!(t.dress.is_plain());
    }

    #[test]
    fn lines_go_through_headings_lists_quotes_and_code() {
        let mut t = Text::new("a\n\nb");
        t.select_all();
        for n in [Kind::Heading(1), Kind::Heading(2), Kind::Heading(3), Kind::Plain] {
            t.format(Heading);
            assert_eq!(t.dress.kinds(), [n; 3]);
        }
        t.format(List);
        assert!(t.has(List) && t.move_points(false));
        assert_eq!(t.dress.kinds(), [Kind::Point(1); 3]);
        t.format(Quote);
        assert!(t.has(Quote) && !t.has(List) && !t.move_points(false));
        t.format(Code);
        assert!(t.has(Code));
        t.format(Bold);
        assert_eq!(with(&t, BOLD), "", "nothing in code");
        t.format(Code);
        assert!(t.dress.is_plain());
        // Up to the start of a line is not in it.
        t.go_to(0, false);
        t.go_to(2, true);
        t.format(List);
        assert_eq!(t.dress.kinds(), [Kind::Point(0), Kind::Plain, Kind::Plain]);
    }

    #[test]
    fn typing_goes_on_in_the_look_before_it_or_the_one_chosen() {
        let mut t = Text::new("ab");
        select(&mut t, "b");
        t.format(Bold);
        t.go_to(2, false);
        t.type_rich('c');
        assert_eq!(with(&t, BOLD), "bc");
        t.format(Bold);
        assert!(!t.has(Bold));
        t.type_rich('d');
        t.type_rich('e');
        assert_eq!(with(&t, BOLD), "bc");
        // Behind code comes no more code.
        let t = typed("`x`y");
        assert_eq!((t.as_str(), with(&t, CODE)), ("xy", "x".into()));
    }

    #[test]
    fn copied_words_keep_their_looks_and_pasted_markdown_gets_them() {
        let mut t = typed("- **a** b\nc");
        t.select_all();
        let (s, d) = t.taken();
        let mut u = Text::new("x\n");
        u.insert_dressed(&s, &d);
        assert_eq!((u.as_str(), with(&u, BOLD)), ("x\na b\nc", "a".into()));
        assert_eq!(u.dress.kinds(), [Kind::Plain, Kind::Point(0), Kind::Point(0)]);
        let mut p = Text::default();
        p.insert_markdown("# T\r\n- **a** 2 * 3");
        assert_eq!((p.as_str(), with(&p, BOLD)), ("T\na 2 * 3", "a".into()));
        assert_eq!(p.dress.kinds(), [Kind::Heading(1), Kind::Point(0)]);
        assert!(p.undo());
        assert_eq!(p.as_str(), "# T\n- **a** 2 * 3");
        // Over several lines, nothing stays of what they were.
        p.insert_markdown("\n# a\nb");
        p.select_all();
        p.insert_markdown("**x** y");
        assert_eq!((p.as_str(), with(&p, BOLD), p.dress.kinds()), ("x y", "x".into(), &[Kind::Plain][..]));
        while p.undo() {}
        assert_eq!(p.as_str(), "");
    }

    /// Any keys and buttons in any order: the looks always fit the text, and
    /// undoing leads back to nothing.
    #[test]
    fn whatever_is_done_the_looks_fit_the_text() {
        let mut seed = 11u64;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        let chars = ['a', 'é', ' ', '*', '_', '~', '`', '\n', '-', '#', '>', '👍', '\\'];
        let formats = [Bold, Italic, Underline, Strike, Code, Heading, Quote, List];
        for _ in 0..1500 {
            let mut t = Text::default();
            for _ in 0..40 {
                match next(16) {
                    0..=8 => t.type_rich(chars[next(chars.len())]),
                    9 => t.backspace_rich(next(3) == 0),
                    10 => t.delete(next(3) == 0),
                    11 | 12 => t.go_to(next(t.text.len() + 2), next(2) == 0),
                    13 => t.format(formats[next(formats.len())]),
                    14 => t.insert_markdown(["**a**\n- b", "x", "```\ny\n```", "# z\n"][next(4)]),
                    _ => {
                        let (s, d) = t.taken();
                        t.insert_dressed(&s, &d);
                        t.move_points(next(2) == 0);
                    }
                }
                assert!(t.dress.fits(&t.text), "{t:?}");
                assert!(t.text.is_char_boundary(t.caret) && t.text.is_char_boundary(t.anchor));
                for (r, _) in t.dress.runs(0..t.text.len()) {
                    assert!(t.text.get(r).is_some(), "{t:?}");
                }
            }
            while t.undo() {}
            assert_eq!((t.as_str(), t.dress.is_plain()), ("", true));
        }
    }
}
