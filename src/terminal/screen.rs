//! What a shell has said, as text (pure): escape sequences taken out, lines
//! written over, and the prompts, which only tell that it is done.

use std::collections::VecDeque;

/// Bytes kept; the oldest lines go first.
const MOST: usize = 40_000;
const TAB: usize = 8;
/// An escape sequence longer than this isn't one.
const LONGEST_OSC: usize = 2048;
/// What a shell writes before the next line of an unfinished command
/// (">> ", "More? ", in Windows' language) is no longer than this.
const LONGEST_MORE: usize = 12;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Esc {
    #[default]
    None,
    /// After ESC.
    Start,
    Csi,
    Osc,
    /// ESC within an OSC: its end, with a `\`.
    OscEnd,
}

#[derive(Default)]
pub struct Screen {
    /// Whole lines, each with its line end.
    text: String,
    /// The line being written.
    line: String,
    /// A carriage return came: what follows writes over the line.
    over: bool,
    esc: Esc,
    seq: String,
    /// Where the shell is, from its last prompt.
    pub folder: Option<String>,
    /// The shell has shown its first prompt.
    pub greeted: bool,
    /// The shell waits for a command.
    pub ready: bool,
    /// Commands sent that the shell will repeat: they are shown already.
    echoes: VecDeque<String>,
    /// The line being written began with a prompt.
    after_prompt: bool,
}

impl Screen {
    /// All there is to show.
    pub fn shown(&self) -> String {
        let line = if self.after_prompt { "" } else { self.line.as_str() };
        let all = format!("{}{line}", self.text);
        all.strip_suffix('\n').map(String::from).unwrap_or(all)
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.line.clear();
        self.over = false;
    }

    /// Another shell starts on the same screen.
    pub fn restarted(&mut self) {
        self.end_line_if_any();
        *self = Screen { text: std::mem::take(&mut self.text), folder: self.folder.take(), ..Screen::default() };
    }

    /// A line of our own.
    pub fn say(&mut self, line: &str) {
        self.end_line_if_any();
        self.push_line(line);
    }

    /// A command goes to the shell from `folder`.
    pub fn command(&mut self, folder: &str, command: &str) {
        self.say(&format!("{folder}> {command}"));
        self.ready = false;
        self.echoes.extend(command.split('\n').map(|l| l.trim().to_string()));
    }

    /// An answer goes to the program that runs; it doesn't show it itself.
    pub fn answer(&mut self, answer: &str) {
        self.line.push_str(answer);
        self.new_line();
    }

    pub fn write(&mut self, s: &str) {
        for c in s.chars() {
            self.put(c);
        }
        if self.text.len() > MOST + MOST / 4 {
            let from = self.text.len() - MOST;
            let cut = self.text.as_bytes()[from..].iter().position(|b| *b == b'\n').map_or(self.text.len(), |i| from + i + 1);
            self.text.drain(..cut);
        }
    }

    fn put(&mut self, c: char) {
        match self.esc {
            Esc::None => {}
            Esc::Start => {
                self.seq.clear();
                self.esc = match c {
                    '[' => Esc::Csi,
                    ']' => Esc::Osc,
                    _ => Esc::None,
                };
                return;
            }
            Esc::Csi => {
                if ('@'..='~').contains(&c) {
                    self.esc = Esc::None;
                    if c == 'J' && matches!(self.seq.as_str(), "2" | "3") {
                        self.clear();
                    }
                } else {
                    self.seq.push(c);
                }
                return;
            }
            Esc::Osc | Esc::OscEnd => {
                if c == '\u{7}' || self.esc == Esc::OscEnd {
                    self.esc = Esc::None;
                    self.told();
                } else if c == '\u{1b}' {
                    self.esc = Esc::OscEnd;
                } else if self.seq.len() < LONGEST_OSC {
                    self.seq.push(c);
                } else {
                    self.esc = Esc::None;
                }
                return;
            }
        }
        match c {
            '\u{1b}' => self.esc = Esc::Start,
            '\n' => self.new_line(),
            '\r' => self.over = true,
            '\u{8}' => {
                self.line.pop();
            }
            '\u{c}' => self.clear(),
            '\t' => {
                self.write_over();
                let n = TAB - self.line.chars().count() % TAB;
                self.line.extend(std::iter::repeat_n(' ', n));
            }
            '\u{feff}' => {}
            c if c.is_control() => {}
            c => {
                self.write_over();
                self.line.push(c);
                // A program that never ends its line.
                if self.line.len() > MOST {
                    self.new_line();
                }
            }
        }
    }

    fn write_over(&mut self) {
        if std::mem::take(&mut self.over) {
            self.line.clear();
        }
    }

    /// The end of an OSC: the prompt, when it is ours.
    fn told(&mut self) {
        let Some(folder) = self.seq.strip_prefix("9;9;") else { return };
        self.folder = Some(folder.trim_matches('"').to_string());
        // Not a line since the prompt before: a command that said nothing, in
        // a shell that doesn't repeat them.
        if self.after_prompt {
            self.echoes.pop_front();
        }
        self.end_line_if_any();
        // cmd leaves a line free after each command.
        self.text.truncate(self.text.trim_end_matches('\n').len());
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        // More lines were sent: it goes on with the next one.
        self.ready = self.echoes.is_empty();
        self.after_prompt = true;
        self.greeted = true;
    }

    fn end_line_if_any(&mut self) {
        if !self.line.is_empty() {
            self.new_line();
        }
    }

    fn new_line(&mut self) {
        self.over = false;
        let line = std::mem::take(&mut self.line);
        if !self.repeats(&line) {
            self.push_line(&line);
        }
    }

    /// Whether the shell only repeats a command it was sent.
    fn repeats(&mut self, line: &str) -> bool {
        let Some(next) = self.echoes.front() else { return std::mem::take(&mut self.after_prompt) && line.trim().is_empty() };
        if self.after_prompt {
            // cmd's free line before the next prompt, if it doesn't repeat them.
            if line.trim().is_empty() && !next.is_empty() {
                return true;
            }
            self.after_prompt = false;
            // Something else there: this shell doesn't repeat them.
            return self.echoes.pop_front().is_some_and(|e| line.trim() == e);
        }
        let more = line.trim_end().strip_suffix(next.as_str()).map_or("", str::trim_end);
        let is = more.ends_with(['>', '?']) && more.chars().count() <= LONGEST_MORE;
        if is {
            self.echoes.pop_front();
        }
        is
    }

    fn push_line(&mut self, line: &str) {
        self.text.push_str(line.trim_end());
        self.text.push('\n');
    }
}

/// The text in `bytes`, which keeps what is only the start of a character.
/// Programs that don't write UTF-8 use the console's old code page: from such
/// a byte to the end of its line, `old` reads it.
pub fn decode(bytes: &mut Vec<u8>, old: impl Fn(&[u8]) -> String) -> String {
    let mut out = String::new();
    let mut at = 0;
    while at < bytes.len() {
        match std::str::from_utf8(&bytes[at..]) {
            Ok(s) => {
                out.push_str(s);
                at = bytes.len();
            }
            Err(e) => {
                let good = at + e.valid_up_to();
                out.push_str(&String::from_utf8_lossy(&bytes[at..good]));
                at = good;
                if e.error_len().is_none() {
                    break;
                }
                let end = bytes[at..].iter().position(|b| matches!(b, b'\r' | b'\n')).map_or(bytes.len(), |i| at + i);
                out.push_str(&old(&bytes[at..end]));
                at = end;
            }
        }
    }
    bytes.drain(..at);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROMPT: &str = "\u{1b}]9;9;C:\\here\u{1b}\\";

    fn started() -> Screen {
        let mut s = Screen::default();
        s.write(PROMPT);
        s
    }

    #[test]
    fn a_command_shows_once_with_what_it_says() {
        let mut s = started();
        assert!(s.ready && s.folder.as_deref() == Some("C:\\here"));
        s.command("C:\\here", "echo hi");
        assert!(!s.ready);
        s.write("echo hi\r\nhi\r\n\r\n");
        s.write(PROMPT);
        assert_eq!(s.shown(), "C:\\here> echo hi\nhi");
        assert!(s.ready);
    }

    #[test]
    fn a_shell_that_does_not_repeat_commands_loses_nothing() {
        let mut s = started();
        s.command("C:", "echo hi");
        s.write(&format!("hi\r\n{PROMPT}"));
        assert_eq!(s.shown(), "C:> echo hi\nhi");
        assert!(s.ready);
        s.command("C:", "set A=1");
        s.write(PROMPT);
        assert!(s.ready);
        s.command("C:", "set B=1");
        s.write(&format!("\r\n{PROMPT}"));
        assert!(s.ready);
    }

    #[test]
    fn several_lines_are_done_after_the_last_one() {
        let mut s = Screen::default();
        s.command("C:", "echo a\n\necho b");
        s.write(&format!("{PROMPT}echo a\r\na\r\n{PROMPT}\r\n{PROMPT}"));
        assert!(!s.ready);
        s.write(&format!("echo b\r\nb\r\n{PROMPT}"));
        assert!(s.ready);
        assert_eq!(s.shown(), "C:> echo a\n\necho b\na\nb");
    }

    #[test]
    fn the_rest_of_an_unfinished_command_is_not_repeated() {
        let mut s = started();
        s.command("C:", "foreach ($i in 1) {\n    $i\n}\n");
        s.write(&format!("foreach ($i in 1) {{\r\n>>     $i\r\n>> }}\r\n>> \r\n1\r\n{PROMPT}"));
        assert_eq!(s.shown(), "C:> foreach ($i in 1) {\n    $i\n}\n1");
        assert!(s.ready);
    }

    #[test]
    fn an_answer_goes_after_the_question() {
        let mut s = started();
        s.command("C:", "ask");
        s.write("ask\r\nName? ");
        assert_eq!(s.shown(), "C:> ask\nName? ");
        s.answer("Mira");
        s.write(&format!("Hello Mira\r\n{PROMPT}"));
        assert_eq!(s.shown(), "C:> ask\nName? Mira\nHello Mira");
    }

    #[test]
    fn colours_go_and_progress_writes_over_its_line() {
        let mut s = Screen::default();
        s.write("\u{1b}[31;1mred\u{1b}[0m\r\n 10%\r 50%\r100%\r\na\tb\u{1b}]0;title\u{7}!");
        assert_eq!(s.shown(), "red\n100%\na       b!");
        s.write("\u{c}new");
        assert_eq!(s.shown(), "new");
    }

    #[test]
    fn sequences_may_come_in_pieces() {
        let mut s = Screen::default();
        for c in format!("a\r\n{PROMPT}").chars() {
            s.write(&c.to_string());
        }
        assert!(s.ready);
        assert_eq!(s.shown(), "a");
    }

    #[test]
    fn only_the_last_lines_are_kept() {
        let mut s = Screen::default();
        for i in 0..20_000 {
            s.write(&format!("é line {i}\r\n"));
        }
        let shown = s.shown();
        assert!(shown.len() <= MOST + MOST / 4 + 20 && shown.starts_with("é line ") && shown.ends_with(" 19999"));
        s.write(&"x".repeat(MOST * 3));
        assert!(s.shown().len() <= MOST * 3);
    }

    #[test]
    fn another_shell_goes_on_below() {
        let mut s = started();
        s.command("C:", "wait");
        s.write("wait\r\nhalf");
        s.restarted();
        assert!(!s.ready && !s.greeted && s.folder.is_some());
        s.command("C:", "echo a");
        s.write(&format!("{PROMPT}echo a\r\na\r\n{PROMPT}"));
        assert_eq!(s.shown(), "C:> wait\nhalf\nC:> echo a\na");
        assert!(s.ready);
    }

    #[test]
    fn half_a_character_waits_and_old_code_pages_are_read() {
        let old = |b: &[u8]| b.iter().map(|b| if *b == 0x82 { 'é' } else { *b as char }).collect::<String>();
        let mut b = b"caf\xC3".to_vec();
        assert_eq!(decode(&mut b, old), "caf");
        b.push(0xA9);
        assert_eq!(decode(&mut b, old), "é");
        assert!(b.is_empty());
        let mut b = b"r\x82seau\r\n\xC3\xA9t\xC3\xA9".to_vec();
        assert_eq!(decode(&mut b, old), "réseau\r\nété");
    }
}
