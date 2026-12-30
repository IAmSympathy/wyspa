//! The sound of a new notification: the one chosen in Windows' Sound
//! settings. Do not disturb is the only way to turn off every Windows
//! banner at once, and it silences them too, so the island can play it.

use std::time::Duration;

use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_NODEFAULT, SND_SYSTEM};
use windows::core::w;

use super::silent::{self, Told};
use crate::log;

/// Windows may tell of a notification a moment before it has stored it.
const TRIES: u32 = 5;
const AGAIN: Duration = Duration::from_millis(200);

/// Plays the sound once if any of these new notifications may make one: not
/// when their apps sent them silently, nor when that can't be found out.
pub fn play_for(ids: Vec<u32>) {
    crate::net::spawn("notification sound", move || {
        let Some(db) = silent::database() else { return };
        if any_sounds(ids, |id| silent::look(&db, id), || std::thread::sleep(AGAIN)) {
            play();
        }
    });
}

/// Whether one of `ids` may make a sound, asking again for those not found.
fn any_sounds(mut ids: Vec<u32>, look: impl Fn(u32) -> Result<Told, String>, wait: impl Fn()) -> bool {
    let mut trouble = String::from("not in Windows' database");
    for n in 0..TRIES {
        if n > 0 {
            wait();
        }
        let mut missing = Vec::new();
        for id in ids {
            match look(id) {
                Ok(Told::Sound) => return true,
                Ok(Told::Silent) => {}
                Ok(Told::Nothing) => missing.push(id),
                Err(e) => {
                    trouble = e;
                    missing.push(id);
                }
            }
        }
        if missing.is_empty() {
            return false;
        }
        ids = missing;
    }
    log::debug(&format!("no notification sound, as it may be a silent one: {trouble}"));
    false
}

/// Plays Windows' notification sound to its end; nothing when it is set to
/// none there. It has the volume of the system sounds.
pub fn play() {
    if !unsafe { PlaySoundW(w!("Notification.Default"), None, SND_ALIAS | SND_NODEFAULT | SND_SYSTEM) }.as_bool() {
        log::debug("the notification sound couldn't be played");
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn silent_ones_make_no_sound_but_do_not_hush_the_others() {
        let look = |id| Ok(if id == 1 { Told::Silent } else { Told::Sound });
        assert!(!any_sounds(vec![1], look, || panic!("nothing to wait for")));
        assert!(any_sounds(vec![1, 2], look, || panic!("nothing to wait for")));
    }

    #[test]
    fn one_that_is_stored_late_is_waited_for() {
        let waited = Cell::new(0);
        let look = |_| Ok(if waited.get() < 2 { Told::Nothing } else { Told::Sound });
        assert!(any_sounds(vec![1], look, || waited.set(waited.get() + 1)));
        assert_eq!(waited.get(), 2);
    }

    #[test]
    fn no_sound_when_it_cannot_be_found_out() {
        assert!(!any_sounds(vec![1], |_| Ok(Told::Nothing), || {}));
        assert!(!any_sounds(vec![1], |_| Err("locked".into()), || {}));
    }
}
