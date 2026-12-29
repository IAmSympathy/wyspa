//! What formatted text looks like (pure), kept beside the text itself: the
//! look of each character, and what each line is.

use std::ops::Range;

use serde::{Deserialize, Serialize};

pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;
pub const UNDERLINE: u8 = 4;
pub const STRIKE: u8 = 8;
pub const CODE: u8 = 16;
const ALL: u8 = BOLD | ITALIC | UNDERLINE | STRIKE | CODE;

/// How far points of a list can be moved in.
pub const MOST_IN: u8 = 3;

/// What the bar over a selection offers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    /// Large, medium, small, none: one after the other.
    Heading,
    Quote,
    List,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Plain,
    /// 1 is the largest, 3 the smallest.
    Heading(u8),
    Quote,
    /// Of a list, and how far in.
    Point(u8),
    Code,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dress {
    /// For each byte of the text.
    bits: Vec<u8>,
    /// For each line: one more than there are line ends.
    kinds: Vec<Kind>,
}

impl Default for Dress {
    fn default() -> Dress {
        Dress { bits: Vec::new(), kinds: vec![Kind::Plain] }
    }
}

pub fn line_ends(s: &str) -> usize {
    s.bytes().filter(|b| *b == b'\n').count()
}

impl Dress {
    pub fn new(bits: Vec<u8>, kinds: Vec<Kind>) -> Dress {
        Dress { bits, kinds }
    }

    pub fn plain(text: &str) -> Dress {
        Dress { bits: vec![0; text.len()], kinds: vec![Kind::Plain; line_ends(text) + 1] }
    }

    pub fn is_plain(&self) -> bool {
        self.bits.iter().all(|b| *b == 0) && self.kinds.iter().all(|k| *k == Kind::Plain)
    }

    pub fn fits(&self, text: &str) -> bool {
        self.bits.len() == text.len() && self.kinds.len() == line_ends(text) + 1
    }

    pub fn bits(&self) -> &[u8] {
        &self.bits
    }

    pub fn kinds(&self) -> &[Kind] {
        &self.kinds
    }

    pub fn set_kind(&mut self, line: usize, k: Kind) {
        self.kinds[line] = k;
    }

    pub fn put(&mut self, at: Range<usize>, bit: u8, on: bool) {
        for b in &mut self.bits[at] {
            *b = if on { *b | bit } else { *b & !bit };
        }
    }

    /// The parts of `at` that look the same all through.
    pub fn runs(&self, at: Range<usize>) -> Vec<(Range<usize>, u8)> {
        let mut out: Vec<(Range<usize>, u8)> = Vec::new();
        for i in at {
            match out.last_mut() {
                Some((r, b)) if *b == self.bits[i] => r.end = i + 1,
                _ => out.push((i..i + 1, self.bits[i])),
            }
        }
        out
    }

    /// `gone` of `text` makes room for something that looks like `new`. A line
    /// that was broken in two is the same twice.
    pub fn splice(&mut self, text: &str, gone: Range<usize>, new: &Dress) {
        let line = line_ends(&text[..gone.start]);
        let fewer = line_ends(&text[gone.clone()]);
        let at_start = gone.start == 0 || text.as_bytes()[gone.start - 1] == b'\n';
        // Nothing is left of the first line: what is new, or else what follows,
        // is there as it is.
        if at_start && fewer > 0 {
            self.kinds[line] = if new.bits.is_empty() { self.kinds[line + fewer] } else { new.kinds[0] };
        }
        let own = self.kinds[line];
        if at_start && new.kinds[0] != Kind::Plain && own == Kind::Plain {
            self.kinds[line] = new.kinds[0];
        }
        let formatted = new.kinds.iter().any(|k| *k != Kind::Plain);
        let more = new.kinds[1..].iter().map(|k| if formatted { *k } else { own });
        self.kinds.splice(line + 1..line + 1 + fewer, more);
        self.bits.splice(gone, new.bits.iter().copied());
        if self.bits.is_empty() && new.kinds.len() == 1 && new.bits.is_empty() {
            self.kinds = vec![Kind::Plain];
        }
    }

    /// What `at` of `text` looks like by itself.
    pub fn part(&self, text: &str, at: Range<usize>) -> Dress {
        let line = line_ends(&text[..at.start]);
        let mut kinds = self.kinds[line..=line + line_ends(&text[at.clone()])].to_vec();
        if at.start > 0 && text.as_bytes()[at.start - 1] != b'\n' {
            kinds[0] = Kind::Plain;
        }
        Dress { bits: self.bits[at].to_vec(), kinds }
    }
}

/// A `Dress` as it is kept: only what isn't plain.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// From, to (bytes) and the look.
    #[serde(default)]
    words: Vec<(usize, usize, u8)>,
    /// The number of the line, from 0.
    #[serde(default)]
    lines: Vec<(usize, Kind)>,
}

impl Kept {
    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.lines.is_empty()
    }

    pub fn of(d: &Dress) -> Kept {
        let words = d.runs(0..d.bits.len()).into_iter().filter(|(_, b)| *b != 0).map(|(r, b)| (r.start, r.end, b)).collect();
        let lines = d.kinds.iter().copied().enumerate().filter(|(_, k)| *k != Kind::Plain).collect();
        Kept { words, lines }
    }

    /// For `text`: what doesn't fit it (a file changed by hand) is left out.
    pub fn dress(&self, text: &str) -> Dress {
        let mut d = Dress::plain(text);
        for (from, to, bits) in &self.words {
            if text.get(*from..*to).is_some() {
                d.put(*from..*to, bits & ALL, true);
            }
        }
        for (line, k) in &self.lines {
            let k = match *k {
                Kind::Heading(n) => Kind::Heading(n.clamp(1, 3)),
                Kind::Point(n) => Kind::Point(n.min(MOST_IN)),
                k => k,
            };
            if let Some(l) = d.kinds.get_mut(*line) {
                *l = k;
            }
        }
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_kept_comes_back_and_nonsense_is_left_out() {
        let text = "Été\nmilk";
        let mut d = Dress::plain(text);
        d.put(0..5, BOLD, true);
        d.set_kind(1, Kind::Point(1));
        let json = serde_json::to_string(&Kept::of(&d)).unwrap();
        assert_eq!(json, r#"{"words":[[0,5,1]],"lines":[[1,{"point":1}]]}"#);
        assert_eq!(serde_json::from_str::<Kept>(&json).unwrap().dress(text), d);
        assert!(Kept::of(&Dress::plain(text)).is_empty());
        let odd: Kept = serde_json::from_str(r#"{"words":[[1,5,1],[0,99,2],[6,2,1]],"lines":[[7,"quote"]]}"#).unwrap();
        assert!(odd.dress(text).is_plain());
    }
}
