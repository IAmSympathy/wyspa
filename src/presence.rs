//! Whether the island should be hidden, slim or normal, and hover dwell.
//! Pure logic; the Win32 side lives in `app.rs`.

use crate::config::{Dodge, Idle, IslandCfg};
use crate::layout::{RectI, SizeClass};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Presence {
    /// Not shown at all (fullscreen app, with `hide_in_fullscreen`).
    Hidden,
    /// A thin line at the top edge (a fullscreen window is under the island);
    /// with `always_hide` that line isn't drawn, but still catches the pointer.
    Slim,
    /// A maximised window is under the island: a thin line, but a small island while music plays.
    Tucked,
    Normal,
}

/// Decides how the island shows given what is on its monitor.
pub fn presence(fullscreen: bool, maximized: bool, cfg: &IslandCfg) -> Presence {
    if fullscreen && cfg.hide_in_fullscreen {
        return Presence::Hidden;
    }
    if cfg.always_hide {
        return Presence::Slim;
    }
    if (fullscreen || maximized) && cfg.dodge == Dodge::Slim {
        return if fullscreen { Presence::Slim } else { Presence::Tucked };
    }
    Presence::Normal
}

/// The same while Start or Search is open: they come over a fullscreen app,
/// and the dock with them, so the island is there too, as if it didn't hide.
pub fn presence_beside_start(fullscreen: bool, maximized: bool, cfg: &IslandCfg) -> Presence {
    presence(fullscreen, maximized, &IslandCfg { hide_in_fullscreen: false, ..cfg.clone() })
}

/// Whether the island's window is on the screen. `can_open`: neither paused
/// nor hidden for a fullscreen app. With `always_hide` only the open island
/// and popups are seen.
pub fn seen(can_open: bool, always_hide: bool, size: SizeClass) -> bool {
    can_open && (!always_hide || size == SizeClass::Expanded || size.is_popup())
}

/// The size the island takes while closed; `live` is whether something
/// (music) is going on, and `music_line` keeps the thin line through it.
pub fn rest_size(presence: Presence, live: bool, idle: Idle, music_line: bool, music_title: bool) -> SizeClass {
    match (presence, live, idle) {
        (Presence::Slim, _, _) | (_, false, Idle::Line) => SizeClass::Slim,
        (_, true, _) if music_line => SizeClass::Slim,
        (_, true, _) if music_title => SizeClass::Music,
        (Presence::Tucked, true, _) => SizeClass::Collapsed,
        (Presence::Tucked, false, _) => SizeClass::Slim,
        (_, false, Idle::Clock) => SizeClass::Idle,
        _ => SizeClass::Collapsed,
    }
}

/// Tracks how long the pointer has rested on the closed island.
#[derive(Default)]
pub struct HoverDwell {
    since: Option<u64>,
    fired: bool,
    /// Set after the island closes: the pointer must leave before it can
    /// open again (otherwise a pointer resting on the closed island would
    /// reopen it straight away, over and over).
    blocked: bool,
}

impl HoverDwell {
    /// Feed the pointer state at `now_ms`; returns true once per stay, when
    /// the pointer has been inside for at least `delay_ms`.
    pub fn update(&mut self, inside: bool, now_ms: u64, delay_ms: u32) -> bool {
        if !inside {
            *self = Self::default();
            return false;
        }
        if self.blocked {
            return false;
        }
        let since = *self.since.get_or_insert(now_ms);
        if !self.fired && now_ms - since >= delay_ms as u64 {
            self.fired = true;
            return true;
        }
        false
    }

    pub fn block_until_leave(&mut self) {
        self.blocked = true;
    }

    /// The island has closed. `inside`: the pointer rests on the closed one and has to leave first. One that is already off it may come
    /// back at once, also between two looks at it.
    pub fn closed(&mut self, inside: bool) {
        *self = Self { blocked: inside, ..Self::default() };
    }
}

/// How often the pointer is looked at (ms), 0 for not at all. Hidden for a fullscreen app it is still looked at, less often: the
/// pointer may go to another screen, and not every end of fullscreen is told.
pub fn poll_every(paused: bool, hidden: bool, on_every_screen: bool) -> u32 {
    match (paused, hidden && !on_every_screen) {
        (true, _) => 0,
        (_, true) => HIDDEN_POLL_MS,
        _ => POLL_MS,
    }
}

pub const POLL_MS: u32 = 50;
pub const HIDDEN_POLL_MS: u32 = 500;

/// The area that counts as "on the island" while it is open: its window
/// plus the strip above it up to the monitor's top edge (where the slim line
/// and the screen edge are), so resting there doesn't close it.
pub fn hover_zone(window: RectI, monitor_top: i32) -> RectI {
    RectI { top: monitor_top.min(window.top), ..window }
}

/// The area that counts as "on" the closed island. At the screen's top edge
/// that is the island: the edge stops the pointer on it. Below a bar
/// (`area_top` lower than `monitor_top`) nothing stops it there, and the slim
/// line is a few px tall, so the strip runs from the bar's edge (`clear` px
/// up) to at least `catch` px below the island's top.
pub fn catch_zone(island: RectI, area_top: i32, monitor_top: i32, clear: i32, catch: i32) -> RectI {
    if area_top <= monitor_top {
        return island;
    }
    RectI { top: area_top - clear, bottom: island.bottom.max(area_top + catch), ..island }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_a_bar_the_closed_island_catches_the_pointer_in_a_taller_strip() {
        let line = RectI { left: 900, top: 53, right: 1020, bottom: 57 };
        // At the screen's top edge the edge stops the pointer: the island as it is.
        assert_eq!(catch_zone(line, 0, 0, 5, 35), line);
        // Below a bar: from the bar's edge down to `catch` below it.
        assert_eq!(catch_zone(line, 53, 0, 5, 35), RectI { top: 48, bottom: 88, ..line });
        // An island taller than that keeps its own height.
        let tall = RectI { bottom: 120, ..line };
        assert_eq!(catch_zone(tall, 53, 0, 5, 35), RectI { top: 48, ..tall });
    }

    fn cfg(hide: bool, dodge: Dodge) -> IslandCfg {
        IslandCfg { hide_in_fullscreen: hide, dodge, ..IslandCfg::default() }
    }

    #[test]
    fn fullscreen_hides_when_enabled() {
        assert_eq!(presence(true, false, &cfg(true, Dodge::Slim)), Presence::Hidden);
    }

    #[test]
    fn fullscreen_without_hide_falls_back_to_dodge() {
        assert_eq!(presence(true, false, &cfg(false, Dodge::Slim)), Presence::Slim);
        assert_eq!(presence(true, false, &cfg(false, Dodge::Off)), Presence::Normal);
    }

    #[test]
    fn with_start_open_over_a_game_the_island_can_be_reached() {
        assert_eq!(presence_beside_start(true, false, &cfg(true, Dodge::Slim)), Presence::Slim);
        assert_eq!(presence_beside_start(true, false, &cfg(true, Dodge::Off)), Presence::Normal);
        let always = IslandCfg { always_hide: true, ..cfg(true, Dodge::Off) };
        assert_eq!(presence_beside_start(true, false, &always), Presence::Slim, "unseen, but it opens");
    }

    #[test]
    fn always_hidden_the_closed_island_is_not_seen_but_can_open() {
        let always = IslandCfg { always_hide: true, ..cfg(true, Dodge::Off) };
        assert_eq!(presence(false, false, &always), Presence::Slim, "the thin line's place catches the pointer");
        assert_eq!(presence(true, false, &always), Presence::Hidden, "fullscreen apps still keep it from opening");
        for size in SizeClass::ALL {
            let opened = size == SizeClass::Expanded || size.is_popup();
            assert_eq!(seen(true, true, size), opened, "{size:?}");
            assert!(seen(true, false, size) && !seen(false, true, size) && !seen(false, false, size), "{size:?}");
        }
    }

    #[test]
    fn with_nothing_going_on_the_empty_pill_goes() {
        assert_eq!(rest_size(Presence::Normal, false, Idle::Clock, false, false), SizeClass::Idle);
        assert_eq!(rest_size(Presence::Normal, false, Idle::Line, false, false), SizeClass::Slim);
        assert_eq!(rest_size(Presence::Normal, false, Idle::Pill, false, false), SizeClass::Collapsed);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Line, false, false), SizeClass::Collapsed);
        assert_eq!(rest_size(Presence::Slim, true, Idle::Clock, false, false), SizeClass::Slim);
    }

    #[test]
    fn music_shows_itself_over_a_maximised_window() {
        assert_eq!(rest_size(Presence::Tucked, true, Idle::Clock, false, true), SizeClass::Music);
        assert_eq!(rest_size(Presence::Tucked, true, Idle::Clock, false, false), SizeClass::Collapsed);
        assert_eq!(rest_size(Presence::Tucked, false, Idle::Clock, false, true), SizeClass::Slim);
        assert_eq!(rest_size(Presence::Tucked, true, Idle::Clock, true, true), SizeClass::Slim, "unless a line is wanted");
    }

    #[test]
    fn music_can_keep_the_thin_line() {
        assert_eq!(rest_size(Presence::Normal, true, Idle::Line, true, false), SizeClass::Slim);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Clock, true, false), SizeClass::Slim);
        // Without music the idle choice still decides.
        assert_eq!(rest_size(Presence::Normal, false, Idle::Clock, true, false), SizeClass::Idle);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Line, false, false), SizeClass::Collapsed);
    }

    #[test]
    fn music_can_show_its_title_on_a_wider_closed_island() {
        assert_eq!(rest_size(Presence::Normal, true, Idle::Clock, false, true), SizeClass::Music);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Pill, false, true), SizeClass::Music);
        // The thin line, asked for, still wins; and without music nothing changes.
        assert_eq!(rest_size(Presence::Normal, true, Idle::Clock, true, true), SizeClass::Slim);
        assert_eq!(rest_size(Presence::Normal, false, Idle::Pill, false, true), SizeClass::Collapsed);
        assert_eq!(rest_size(Presence::Slim, true, Idle::Clock, false, true), SizeClass::Slim);
    }

    #[test]
    fn maximized_goes_slim_unless_dodge_off() {
        assert_eq!(presence(false, true, &cfg(true, Dodge::Slim)), Presence::Tucked);
        assert_eq!(presence(true, true, &cfg(false, Dodge::Slim)), Presence::Slim, "a game stays free of it");
        assert_eq!(presence(false, true, &cfg(true, Dodge::Off)), Presence::Normal);
        assert_eq!(presence(false, false, &cfg(true, Dodge::Slim)), Presence::Normal);
    }

    #[test]
    fn a_pointer_back_at_once_opens_it_again() {
        let mut d = HoverDwell::default();
        assert!(d.update(true, 0, 0));
        // Closed with the pointer off it, and back before the next look.
        d.closed(false);
        assert!(d.update(true, 90, 0));
        // Closed under the pointer: it has to leave first.
        d.closed(true);
        assert!(!d.update(true, 200, 0));
        assert!(!d.update(false, 300, 0));
        assert!(d.update(true, 400, 0));
    }

    #[test]
    fn hidden_for_a_fullscreen_app_it_still_looks_where_the_pointer_is() {
        assert_eq!(poll_every(false, false, false), POLL_MS);
        assert_eq!(poll_every(false, true, false), HIDDEN_POLL_MS);
        assert_eq!(poll_every(false, true, true), POLL_MS);
        assert_eq!(poll_every(true, true, true), 0);
    }

    #[test]
    fn dwell_fires_once_after_delay_and_resets_on_leave() {
        let mut d = HoverDwell::default();
        assert!(!d.update(true, 1000, 250));
        assert!(!d.update(true, 1200, 250));
        assert!(d.update(true, 1250, 250));
        assert!(!d.update(true, 1400, 250), "fires once per stay");
        assert!(!d.update(false, 1500, 250));
        assert!(!d.update(true, 1600, 250));
        assert!(d.update(true, 1850, 250));
    }

    #[test]
    fn blocked_dwell_needs_a_leave_before_firing_again() {
        let mut d = HoverDwell::default();
        d.block_until_leave();
        assert!(!d.update(true, 0, 0));
        assert!(!d.update(true, 1000, 250), "still blocked while the pointer never left");
        assert!(!d.update(false, 1100, 250));
        assert!(!d.update(true, 1200, 250));
        assert!(d.update(true, 1450, 250));
    }

    #[test]
    fn hover_zone_reaches_the_monitor_top() {
        let w = RectI { left: 600, top: 10, right: 1300, bottom: 335 };
        let z = hover_zone(w, 0);
        assert_eq!(z, RectI { left: 600, top: 0, right: 1300, bottom: 335 });
        assert!(z.contains(900, 3), "pointer on the slim line counts as inside the open island");
    }

    #[test]
    fn zero_delay_fires_immediately() {
        let mut d = HoverDwell::default();
        assert!(d.update(true, 5, 0));
    }
}
