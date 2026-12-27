//! The sound of a new notification: the one chosen in Windows' Sound
//! settings. Do not disturb is the only way to turn off every Windows
//! banner at once, and it silences them too, so the island can play it.

use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT, SND_SYSTEM};
use windows::core::w;

use crate::log;

/// Plays Windows' notification sound without waiting for it; nothing when
/// it is set to none there. It has the volume of the system sounds.
pub fn play() {
    if !unsafe { PlaySoundW(w!("Notification.Default"), None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT | SND_SYSTEM) }.as_bool() {
        log::debug("the notification sound couldn't be played");
    }
}
