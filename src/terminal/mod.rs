//! The Terminal tab: commands sent to PowerShell or cmd, and what they say.
//!
//! The shell runs without a window, its input and output in pipes, and stays
//! for the next command, so folders and variables are kept. Its prompt is
//! made to tell, unseen, when it is done and in which folder it is (the
//! `OSC 9;9` sequence Windows Terminal knows too). Programs that draw on the
//! whole console (editors, `more`) need a real one.

pub mod panel;
pub mod screen;
pub mod session;

use serde::Deserialize;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Shell {
    #[default]
    PowerShell,
    Cmd,
}

impl Shell {
    pub const ALL: [Shell; 2] = [Shell::PowerShell, Shell::Cmd];

    /// Its value for `terminal.shell`.
    pub fn config_name(self) -> &'static str {
        match self {
            Shell::PowerShell => "powershell",
            Shell::Cmd => "cmd",
        }
    }

    /// Its own name (never translated).
    pub fn name(self) -> &'static str {
        match self {
            Shell::PowerShell => "PowerShell",
            Shell::Cmd => "cmd",
        }
    }

    /// Whether `command` empties the screen: the island's own is meant.
    pub fn clears(self, command: &str) -> bool {
        let is = |name: &str| command.trim().eq_ignore_ascii_case(name);
        is("cls") || (self == Shell::PowerShell && (is("clear") || is("Clear-Host")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_shell_knows_its_own_words_for_clearing() {
        assert!(Shell::Cmd.clears(" CLS ") && Shell::PowerShell.clears("clear-host"));
        assert!(!Shell::Cmd.clears("clear") && !Shell::PowerShell.clears("cls; dir"));
    }

    #[test]
    fn the_shell_is_read_from_the_config() {
        for s in Shell::ALL {
            let c = crate::config::parse(&format!("[terminal]\nshell = \"{}\"\n", s.config_name())).unwrap();
            assert_eq!(c.terminal.shell, s);
        }
        assert_eq!(crate::config::Config::default().terminal.shell, Shell::PowerShell);
    }
}
