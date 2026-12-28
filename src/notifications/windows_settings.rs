//! What Windows' own notification settings allow for an app, so what the
//! person turned off there stays off on the island too.

use windows::core::{HSTRING, PCWSTR, w};

use crate::controls::registry::{read_number, read_text};

/// Where Windows keeps them, one key per app under it.
const SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";

/// What one app's notifications may do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Allowed {
    /// Turned off in Windows: not listed, not popped up.
    Nothing,
    /// Banners off: listed in the tab, but no popup.
    ListOnly,
    Banner,
}

/// From Windows' values: notifications for every app, for this one, and
/// its banners. A value that isn't there is on, as Windows takes it.
pub fn allowed(all: Option<u32>, app: Option<u32>, banner: Option<u32>) -> Allowed {
    let off = |v: Option<u32>| v == Some(0);
    if off(all) || off(app) {
        Allowed::Nothing
    } else if off(banner) {
        Allowed::ListOnly
    } else {
        Allowed::Banner
    }
}

/// Whether it pops up on the island: as Windows would, or also with its
/// banners off when the person wants it only here (#24).
pub fn pops(allowed: Allowed, without_banners: bool) -> bool {
    allowed == Allowed::Banner || (without_banners && allowed == Allowed::ListOnly)
}

/// Windows' settings for the app with this id, read now. Only read, never
/// changed; an app id that isn't sound reads as allowed.
pub fn for_app(aumid: &str) -> Allowed {
    let all = number(&HSTRING::from(SETTINGS), w!("NOC_GLOBAL_SETTING_TOASTS_ENABLED"));
    if !crate::taskbar::pins::valid_app_id(aumid) {
        return allowed(all, None, None);
    }
    let key = HSTRING::from(format!(r"{SETTINGS}\{aumid}"));
    allowed(all, number(&key, w!("Enabled")), number(&key, w!("ShowBanner")))
}

/// From Windows' values: sounds for every notification, and the app's own
/// sound file, which is empty when its sound is turned off.
pub fn sounds(all: Option<u32>, file: Option<&str>) -> bool {
    all != Some(0) && file != Some("")
}

/// Whether Windows lets the app with this id make a sound. As above, an app
/// id that isn't sound reads as allowed.
pub fn sounds_for_app(aumid: &str) -> bool {
    let all = number(&HSTRING::from(SETTINGS), w!("NOC_GLOBAL_SETTING_ALLOW_NOTIFICATION_SOUND"));
    if !crate::taskbar::pins::valid_app_id(aumid) {
        return sounds(all, None);
    }
    let key = HSTRING::from(format!(r"{SETTINGS}\{aumid}"));
    sounds(all, read_text(PCWSTR(key.as_ptr()), w!("SoundFile")).as_deref())
}

fn number(key: &HSTRING, name: PCWSTR) -> Option<u32> {
    read_number(PCWSTR(key.as_ptr()), name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_turned_off_in_windows_shows_nothing() {
        assert_eq!(allowed(None, Some(0), None), Allowed::Nothing);
        assert_eq!(allowed(Some(0), Some(1), Some(1)), Allowed::Nothing, "all notifications off");
    }

    #[test]
    fn banners_off_keeps_it_in_the_list_only() {
        assert_eq!(allowed(None, None, Some(0)), Allowed::ListOnly);
    }

    #[test]
    fn with_banners_off_in_windows_it_pops_up_only_when_asked_to() {
        assert!(pops(Allowed::Banner, false));
        assert!(!pops(Allowed::ListOnly, false));
        assert!(pops(Allowed::ListOnly, true));
        assert!(!pops(Allowed::Nothing, true), "turned off in Windows stays off");
    }

    #[test]
    fn a_sound_turned_off_in_windows_stays_off() {
        assert!(sounds(None, None));
        assert!(sounds(Some(1), Some("ms-winsoundevent:Notification.IM")));
        assert!(!sounds(Some(0), None), "off for every app");
        assert!(!sounds(None, Some("")), "off for this one");
    }

    #[test]
    fn values_that_are_not_there_are_on() {
        assert_eq!(allowed(None, None, None), Allowed::Banner);
        assert_eq!(allowed(Some(1), Some(1), Some(1)), Allowed::Banner);
    }
}
