//! The sound of an alarm or a timer that ran out: Windows' own alarm sounds,
//! over and over. (Also heard while Windows is on "do not disturb".)

use std::sync::Mutex;
use std::time::Duration;

use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_FLAGS, SND_LOOP, SND_NOSTOP};
use windows::core::{PCWSTR, w};

use super::News;
use crate::events::{AppEvent, EventSender};

/// Nobody is there: silent after this long.
pub const LONGEST_MS: u64 = 5 * 60_000;
const LOOK_MS: u64 = 1000;

/// Counts starts and stops: an earlier ringing is over. Held while a sound
/// is started or stopped, so that none starts after its stop.
static RUN: Mutex<u64> = Mutex::new(0);

fn play(timer: bool, how: SND_FLAGS) {
    let sound = if timer { w!("Notification.Looping.Alarm2") } else { w!("Notification.Looping.Alarm") };
    unsafe {
        let _ = PlaySoundW(sound, None, SND_ALIAS | SND_ASYNC | SND_LOOP | how);
    }
}

/// Rings until `stop`, or `LONGEST_MS` later, when `News::RingOver` comes.
pub fn start(timer: bool, tx: &EventSender) {
    let mut now = RUN.lock().unwrap_or_else(|e| e.into_inner());
    *now += 1;
    let run = *now;
    play(timer, SND_FLAGS(0));
    let tx = tx.clone();
    crate::net::spawn("alarm", move || {
        for _ in 0..LONGEST_MS / LOOK_MS {
            std::thread::sleep(Duration::from_millis(LOOK_MS));
            let now = RUN.lock().unwrap_or_else(|e| e.into_inner());
            if *now != run {
                return;
            }
            // Any other sound of the program ends this one: on again after
            // it. While it is still heard this does nothing.
            play(timer, SND_NOSTOP);
        }
        tx.send(AppEvent::Clock(News::RingOver(run)));
    });
}

pub fn stop() {
    *RUN.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    unsafe {
        let _ = PlaySoundW(PCWSTR::null(), None, SND_FLAGS(0));
    }
}

/// Whether `run` is the ringing heard now.
pub fn is_now(run: u64) -> bool {
    *RUN.lock().unwrap_or_else(|e| e.into_inner()) == run
}
