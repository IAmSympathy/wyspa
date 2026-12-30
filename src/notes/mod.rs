//! The Notes tab: short notes, kept in `data\notes.json` by themselves.

pub mod panel;

use serde::{Deserialize, Serialize};

use crate::ui::dress::Kept;

/// The most notes there are.
pub const MOST: usize = 100;

/// A number no other note has had.
#[derive(Clone, Copy, Debug)]
pub struct Id(pub u64);

/// Two notes that say the same are equal, whichever they are.
impl Eq for Id {}

impl PartialEq for Id {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Default for Id {
    fn default() -> Self {
        next_id()
    }
}

fn next_id() -> Id {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    Id(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// The name it was given; empty: called by its first words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub text: String,
    /// Its formats, beside the text.
    #[serde(default, skip_serializing_if = "Kept::is_empty")]
    pub looks: Kept,
    /// When it was last written in (ms since 1970).
    pub at_ms: i64,
    /// Tells it from the others while the app runs; not kept.
    #[serde(skip, default = "next_id")]
    pub id: Id,
}

impl Note {
    pub fn is_blank(&self) -> bool {
        self.name.is_empty() && self.text.trim().is_empty()
    }

    /// The name it was given, or its first line with something in it.
    pub fn title(&self) -> String {
        if self.name.is_empty() { self.first_words().unwrap_or_else(|| crate::i18n::tr("New note").into()) } else { self.name.clone() }
    }

    pub fn first_words(&self) -> Option<String> {
        self.text.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string)
    }
}

/// Without the blank ones, the last written in first.
pub fn tidied(notes: &[Note]) -> Vec<Note> {
    let mut out: Vec<Note> = notes.iter().filter(|n| !n.is_blank()).cloned().collect();
    out.sort_by_key(|n| std::cmp::Reverse(n.at_ms));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str, at_ms: i64) -> Note {
        Note { text: text.into(), at_ms, ..Note::default() }
    }

    #[test]
    fn a_note_is_called_by_its_first_words() {
        assert_eq!(note("\n  Shopping \nmilk", 0).title(), "Shopping");
        assert_eq!(note(" \n", 0).title(), "New note");
        let named = Note { name: "Groceries".into(), ..note("milk", 0) };
        assert_eq!(named.title(), "Groceries");
        assert!(!Note { text: String::new(), ..named }.is_blank());
    }

    #[test]
    fn notes_from_before_names_are_still_read() {
        let old = r#"[{"text":"milk","at_ms":5}]"#;
        let n: Vec<Note> = serde_json::from_str(old).unwrap();
        assert_eq!(n, [note("milk", 5)]);
        assert_eq!(serde_json::to_string(&n).unwrap(), old);
    }

    #[test]
    fn the_last_written_comes_first_and_blank_ones_go() {
        let n = tidied(&[note("old", 1), note("  ", 9), note("new", 5)]);
        assert_eq!(n, [note("new", 5), note("old", 1)]);
    }
}
