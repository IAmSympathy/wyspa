//! The key that opens and closes the island from any app, Ctrl+Shift+Space
//! at first, or Win+Space by choice. Windows has that one for itself (the
//! next keyboard layout), and a game may switch registered keys off while it
//! is in front, so a low-level keyboard hook takes it before either sees it.
//! Every other key passes straight through, Win+Shift+Space (the layout
//! before) among them.

use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_UP, PostMessageW};

use super::hotkeys::Hotkey;
use super::keyhook::{KeyHook, press_nothing};
use crate::events::WM_APP_OPEN_KEY;

/// A key held down repeats faster than this (ms). Later it is a new press,
/// whose last release was not seen (a window of an administrator's app).
const REPEAT_MS: u32 = 1_200;

/// The window told about a press.
static TARGET: AtomicIsize = AtomicIsize::new(0);
static MODS: AtomicU32 = AtomicU32::new(0);
static KEY: AtomicU32 = AtomicU32::new(0);
/// The key taken and still held (0: none), and when it was last heard.
static HELD: AtomicU32 = AtomicU32::new(0);
static HEARD: AtomicU32 = AtomicU32::new(0);

/// The hook, while there is a key; dropping it gives the key back.
pub struct OpenKey {
    key: Hotkey,
    _hook: KeyHook,
}

impl OpenKey {
    /// Takes `key` in place of the one in `now`; none when it is off.
    pub fn sync(now: &mut Option<OpenKey>, target: HWND, key: Hotkey) -> Result<(), String> {
        let Some((mods, vk)) = key.parts() else {
            *now = None;
            return Ok(());
        };
        if now.as_ref().is_some_and(|o| o.key == key) {
            return Ok(());
        }
        TARGET.store(target.0 as isize, Ordering::Relaxed);
        MODS.store(mods, Ordering::Relaxed);
        KEY.store(u32::from(vk), Ordering::Relaxed);
        match now {
            Some(o) => o.key = key,
            None => *now = Some(OpenKey { key, _hook: KeyHook::start("open-key", hook_proc)? }),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Answer {
    /// Not ours: Windows and the app get it.
    Pass,
    /// Ours, and nobody else's; nothing to do (a repeat, the release).
    Take,
    /// Ours: open or close.
    Press,
}

/// `held`: how long ago (ms) the key we took was last heard, while it is down.
fn answer(up: bool, held: Option<u32>, mods: u32, wanted: u32) -> Answer {
    match held {
        // Its press never arrived anywhere; nor does this.
        Some(_) if up => Answer::Take,
        Some(ms) if ms < REPEAT_MS => Answer::Take,
        _ if !up && mods == wanted => Answer::Press,
        _ => Answer::Pass,
    }
}

fn mods_down() -> u32 {
    let one = |vk: u16, m: u32| if unsafe { GetAsyncKeyState(i32::from(vk)) } < 0 { m } else { 0 };
    one(VK_CONTROL.0, MOD_CONTROL.0) | one(VK_MENU.0, MOD_ALT.0) | one(VK_SHIFT.0, MOD_SHIFT.0) | one(VK_LWIN.0, MOD_WIN.0) | one(VK_RWIN.0, MOD_WIN.0)
}

/// Runs for every key on the system: only looks closer at the one wanted.
unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lParam points to the key's KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let held = HELD.load(Ordering::Relaxed);
        if k.vkCode != 0 && (k.vkCode == KEY.load(Ordering::Relaxed) || k.vkCode == held) {
            let up = k.flags.0 & LLKHF_UP.0 != 0;
            let since = (held == k.vkCode).then(|| k.time.wrapping_sub(HEARD.load(Ordering::Relaxed)));
            let wanted = if k.vkCode == KEY.load(Ordering::Relaxed) { MODS.load(Ordering::Relaxed) } else { u32::MAX };
            let a = answer(up, since, mods_down(), wanted);
            HELD.store(if a == Answer::Pass || up { 0 } else { k.vkCode }, Ordering::Relaxed);
            HEARD.store(k.time, Ordering::Relaxed);
            if a == Answer::Press {
                // Win let go now doesn't open Start. It also makes ours the last program with input, which may take the keyboard.
                press_nothing();
                unsafe {
                    let _ = PostMessageW(Some(HWND(TARGET.load(Ordering::Relaxed) as *mut _)), WM_APP_OPEN_KEY, WPARAM(0), LPARAM(0));
                }
            }
            if a != Answer::Pass {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: u32 = MOD_WIN.0;

    #[test]
    fn only_the_exact_keys_are_taken() {
        assert_eq!(answer(false, None, WIN, WIN), Answer::Press);
        assert_eq!(answer(false, None, 0, WIN), Answer::Pass, "typing a space");
        assert_eq!(answer(false, None, WIN | MOD_SHIFT.0, WIN), Answer::Pass, "Windows' layout before");
        assert_eq!(answer(false, None, WIN | MOD_CONTROL.0, WIN), Answer::Pass);
        assert_eq!(answer(true, None, WIN, WIN), Answer::Pass, "pressed before Win was");
    }

    #[test]
    fn held_down_it_counts_once_and_its_release_goes_nowhere() {
        assert_eq!(answer(false, Some(30), WIN, WIN), Answer::Take);
        assert_eq!(answer(false, Some(30), 0, WIN), Answer::Take, "Win let go first");
        assert_eq!(answer(true, Some(30), 0, WIN), Answer::Take);
        assert_eq!(answer(true, Some(60_000), 0, WIN), Answer::Take);
    }

    #[test]
    fn a_release_that_was_not_seen_does_not_lose_the_next_press() {
        assert_eq!(answer(false, Some(REPEAT_MS), WIN, WIN), Answer::Press);
        assert_eq!(answer(false, Some(REPEAT_MS), 0, WIN), Answer::Pass);
    }
}
