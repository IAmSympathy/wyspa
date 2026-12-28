//! rustyfiles updates its add-ons, so this program never looks for a new version. What is here keeps PixelPerch's callers as they were.

use crate::events::EventSender;

/// The program's own page; it says whose island this began as.
pub const PAGE: &str = "https://github.com/DrQwerciaks/wyspa";
/// Where to support this program's author; no button while there is no such page.
pub const SUPPORT: Option<&str> = Some("https://buymeacoffee.com/drqwerciak");
/// The same for the author of PixelPerch, whose island this began as.
pub const SUPPORT_FIRST: &str = "https://github.com/sponsors/Rover1218";
/// Whose ideas and testing most of 0.3.0 comes from.
pub const HELPER: &str = "https://github.com/IAmSympathy";

#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub version: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Unknown,
    Looking,
    Latest,
    Trouble,
    Ready(Offer),
}

pub fn sync(_by_itself: bool, _tx: &EventSender) {}

pub fn status() -> Status {
    Status::Unknown
}

pub fn check_now() {}

pub fn ask_install() {}

pub fn note(_now: Status) -> bool {
    false
}

pub fn install() -> Result<(), String> {
    Err(crate::i18n::tr("There is no update").into())
}
