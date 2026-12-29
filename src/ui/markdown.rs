//! Markdown as it is typed or pasted (pure): what its signs mean, so that the
//! format can take their place.

use std::ops::Range;

use super::dress::{BOLD, CODE, Dress, ITALIC, Kind, MOST_IN, STRIKE, UNDERLINE};

/// Elements inside one another are looked for this deep.
const DEEPEST: usize = 8;
const FENCE: &str = "```";

/// Words between two signs.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub bit: u8,
    /// With its signs, and without.
    pub all: Range<usize>,
    pub inner: Range<usize>,
}

/// What the signs at the start of a line make of it, and how long they are.
pub fn lead(line: &str) -> Option<(Kind, usize)> {
    if line.starts_with("> ") {
        return Some((Kind::Quote, 2));
    }
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if (1..=3).contains(&hashes) && line[hashes..].starts_with(' ') {
        return Some((Kind::Heading(hashes as u8), hashes + 1));
    }
    let blanks = line.bytes().take_while(|b| matches!(b, b' ' | b'\t')).count();
    let rest = &line[blanks..];
    if !(rest.starts_with("- ") || rest.starts_with("* ")) {
        return None;
    }
    let deep = line[..blanks].bytes().map(|b| if b == b'\t' { 2 } else { 1 }).sum::<usize>() / 2;
    Some((Kind::Point((deep as u8).min(MOST_IN)), blanks + 2))
}

/// How often the byte at `i` comes in a row.
fn run(b: &[u8], i: usize, end: usize) -> usize {
    b[i..end].iter().take_while(|c| **c == b[i]).count()
}

fn letter_before(text: &str, i: usize) -> bool {
    text[..i].chars().next_back().is_some_and(char::is_alphanumeric)
}

fn letter_after(text: &str, i: usize) -> bool {
    text[i..].chars().next().is_some_and(char::is_alphanumeric)
}

fn blank_after(text: &str, i: usize) -> bool {
    text[i..].chars().next().is_none_or(char::is_whitespace)
}

fn blank_before(text: &str, i: usize) -> bool {
    text[..i].chars().next_back().is_none_or(char::is_whitespace)
}

/// Skips `\*` and code, in which nothing else counts.
fn past_verbatim(text: &str, i: usize, end: usize) -> Option<usize> {
    let b = text.as_bytes();
    match b[i] {
        b'\\' if i + 1 < end && b[i + 1].is_ascii_punctuation() => Some(i + 2),
        b'`' => code(text, i, end).map(|e| e.all.end),
        _ => None,
    }
}

fn code(text: &str, i: usize, end: usize) -> Option<Element> {
    let b = text.as_bytes();
    let n = run(b, i, end);
    let mut j = i + n;
    while j < end {
        let m = if b[j] == b'`' { run(b, j, end) } else { 0 };
        if m == n {
            return Some(Element { bit: CODE, all: i..j + n, inner: i + n..j });
        }
        j += m.max(1);
    }
    None
}

/// Whether `n` signs `c` in a row can be `len` of them that end something.
fn closes(c: u8, n: usize, len: usize) -> bool {
    match (c, len) {
        (b'*' | b'_', 1) => n != 2,
        _ => n >= len,
    }
}

/// Whether `len` signs at `i` can begin something: words follow at once.
fn may_begin(text: &str, i: usize, len: usize, end: usize) -> bool {
    let from = i + len;
    from < end && !blank_after(text, from) && !(len == 1 && letter_before(text, i))
}

/// The element that `len` signs at `i` begin.
fn between(text: &str, i: usize, len: usize, bit: u8, end: usize) -> Option<Element> {
    let b = text.as_bytes();
    let (c, from) = (b[i], i + len);
    let single = c == b'_' && len == 1;
    let mut j = from;
    while j < end {
        if let Some(to) = past_verbatim(text, j, end) {
            j = to;
            continue;
        }
        if b[j] != c {
            j += 1;
            continue;
        }
        let n = run(b, j, end);
        let close = j + n - len.min(n);
        if j > from && closes(c, n, len) && !blank_before(text, j) && !(single && letter_after(text, j + n)) {
            return Some(Element { bit, all: i..close + len, inner: from..close });
        }
        j += n;
    }
    None
}

/// `endless`: the signs found to have no end further on, so that a line full
/// of them isn't read again for each.
fn element_at(text: &str, i: usize, end: usize, endless: &mut Vec<(u8, usize)>) -> Option<Element> {
    let b = text.as_bytes();
    let n = run(b, i, end);
    let mut between = |len: usize, bit: u8| {
        if endless.contains(&(b[i], len)) || !may_begin(text, i, len, end) {
            return None;
        }
        let found = between(text, i, len, bit, end);
        if found.is_none() {
            endless.push((b[i], len));
        }
        found
    };
    match b[i] {
        b'`' => code(text, i, end),
        b'~' if n >= 2 => between(2, STRIKE),
        c @ (b'*' | b'_') => {
            let two = (n >= 2).then(|| between(2, if c == b'*' { BOLD } else { UNDERLINE })).flatten();
            let one = (n != 2).then(|| between(1, ITALIC)).flatten();
            // Three of them: the one that ends last is around the other.
            match (two, one) {
                (Some(t), Some(o)) => Some(if o.all.end > t.all.end { o } else { t }),
                (t, o) => t.or(o),
            }
        }
        _ => None,
    }
}

/// The elements in `part`, those around others first.
fn elements(text: &str, part: Range<usize>, deep: usize, out: &mut Vec<Element>, escapes: &mut Vec<usize>) {
    let b = text.as_bytes();
    let (mut i, mut endless) = (part.start, Vec::new());
    while i < part.end {
        if b[i] == b'\\' && past_verbatim(text, i, part.end).is_some() {
            escapes.push(i);
            i += 2;
        } else if !matches!(b[i], b'*' | b'_' | b'~' | b'`') {
            i += 1;
        } else if let Some(e) = element_at(text, i, part.end, &mut endless) {
            let (inner, end) = (e.inner.clone(), e.all.end);
            let verbatim = e.bit == CODE;
            out.push(e);
            if !verbatim && deep < DEEPEST {
                elements(text, inner, deep + 1, out, escapes);
            }
            i = end;
        } else {
            i += run(b, i, part.end);
        }
    }
}

/// The element whose last sign ends `line`: it was just typed.
pub fn closed(line: &str) -> Option<Element> {
    let mut found = Vec::new();
    elements(line, 0..line.len(), 0, &mut found, &mut Vec::new());
    found.into_iter().find(|e| e.all.end == line.len())
}

/// The lines in a block of code, and the lines around it that say so.
fn fenced(lines: &[&str]) -> Vec<Option<bool>> {
    let mut out = vec![None; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        // A block is one only once it is closed.
        let opens = lines[i].trim_end().strip_prefix(FENCE).is_some_and(|rest| !rest.contains('`'));
        let end = (i + 1..lines.len()).find(|j| opens && lines[*j].trim_end() == FENCE);
        if let Some(end) = end {
            out[i..=end].fill(Some(false));
            (out[i], out[end]) = (Some(true), Some(true));
            i = end;
        }
        i += 1;
    }
    out
}

/// A text with its signs taken for what they mean.
pub fn read(text: &str) -> (String, Dress) {
    let lines: Vec<&str> = text.split('\n').collect();
    let (mut out, mut bits, mut kinds) = (String::new(), Vec::new(), Vec::new());
    for (line, fence) in lines.iter().zip(fenced(&lines)) {
        if fence == Some(true) {
            continue;
        }
        if !kinds.is_empty() {
            out.push('\n');
            bits.push(0);
        }
        if fence == Some(false) {
            out.push_str(line);
            bits.resize(out.len(), 0);
            kinds.push(Kind::Code);
            continue;
        }
        let (kind, from) = lead(line).unwrap_or((Kind::Plain, 0));
        kinds.push(kind);
        let words = &line[from..];
        let (mut found, mut escapes) = (Vec::new(), Vec::new());
        elements(words, 0..words.len(), 0, &mut found, &mut escapes);
        let (mut look, mut gone) = (vec![0u8; words.len()], vec![false; words.len()]);
        for e in &found {
            look[e.inner.clone()].iter_mut().for_each(|b| *b |= e.bit);
            gone[e.all.start..e.inner.start].fill(true);
            gone[e.inner.end..e.all.end].fill(true);
        }
        escapes.into_iter().for_each(|i| gone[i] = true);
        for (i, c) in words.char_indices().filter(|(i, _)| !gone[*i]) {
            out.push(c);
            bits.resize(out.len(), look[i]);
        }
    }
    if kinds.is_empty() {
        kinds.push(Kind::Plain);
    }
    (out, Dress::new(bits, kinds))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words with this look, and the text without signs.
    fn looks(text: &str, bit: u8) -> (String, Vec<String>) {
        let (t, d) = read(text);
        let found = d.runs(0..t.len()).into_iter().filter(|(_, b)| b & bit != 0).map(|(r, _)| t[r].to_string()).collect();
        (t, found)
    }

    #[test]
    fn signs_become_the_look_of_the_words_between_them() {
        let s = "**bold** *one* _two_ __under__ ~~gone~~ `co*d*e`";
        assert_eq!(looks(s, BOLD), ("bold one two under gone co*d*e".into(), vec!["bold".into()]));
        assert_eq!(looks(s, ITALIC).1, ["one", "two"]);
        assert_eq!(looks(s, UNDERLINE).1, ["under"]);
        assert_eq!(looks(s, STRIKE).1, ["gone"]);
        assert_eq!(looks(s, CODE).1, ["co*d*e"]);
    }

    #[test]
    fn elements_can_be_in_one_another() {
        for (s, bold, italic) in [("***a***", "a", "a"), ("***a** b*", "a", "a b"), ("***a* b**", "a b", "a"), ("*a **b***", "b", "a b")] {
            assert_eq!(looks(s, BOLD).1.concat(), bold, "{s}");
            assert_eq!(looks(s, ITALIC).1.concat(), italic, "{s}");
        }
    }

    #[test]
    fn what_only_looks_like_a_sign_stays_as_it_is() {
        for s in ["2 * 3 * 4", "2*3*4", "snake_case_name", "a ** b", "**", "****", "*open", "#tag", "-5", "~a~", "5 > 4", "`", "", "é*", "```\nopen"] {
            let (t, d) = read(s);
            assert_eq!((t.as_str(), d.is_plain()), (s, true), "{s}");
        }
        assert_eq!(looks("\\*no\\*", ITALIC), ("*no*".into(), vec![]));
    }

    #[test]
    fn lines_get_what_they_begin_with() {
        let (t, d) = read("# Big\n### Small\n#### none\n> said\n- one\n  * two\n```rs\n**a**\n\n```\nend");
        assert_eq!(t, "Big\nSmall\n#### none\nsaid\none\ntwo\n**a**\n\nend");
        use Kind::*;
        assert_eq!(d.kinds(), [Heading(1), Heading(3), Plain, Quote, Point(0), Point(1), Code, Code, Plain]);
    }

    #[test]
    fn the_last_sign_typed_closes_its_element() {
        let e = closed("a **b c**").unwrap();
        assert_eq!((e.bit, e.all, e.inner), (BOLD, 2..9, 4..7));
        assert!(closed("a **b c*").is_none());
        assert!(closed("*a* b").is_none());
        assert_eq!(closed("`x`").unwrap().bit, CODE);
    }

    /// Any mix of signs: nothing breaks, and no word is lost.
    #[test]
    fn whatever_is_pasted_keeps_its_words() {
        let pieces = ["a", "é", " ", "*", "**", "_", "__", "~~", "`", "\n", "- ", "# ", "> ", "```", "\\", "b c", "👍"];
        let mut seed = 7u64;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        let letters = |t: &str| t.chars().filter(|c| c.is_alphanumeric() || *c == '👍').collect::<String>();
        for _ in 0..20_000 {
            let text: String = (0..next(12) + 1).map(|_| pieces[next(pieces.len())]).collect();
            let (t, d) = read(&text);
            assert!(d.fits(&t), "{text:?}");
            if !text.contains("```") {
                assert_eq!(letters(&t), letters(&text), "{text:?}");
            }
        }
    }

    #[test]
    fn a_long_line_of_signs_is_read_quickly() {
        let at = std::time::Instant::now();
        for s in ["*a ", "_a ", "**a", "`a``", "***"] {
            read(&s.repeat(20_000 / s.len()));
        }
        assert!(at.elapsed().as_millis() < 3000, "{:?}", at.elapsed());
    }
}
