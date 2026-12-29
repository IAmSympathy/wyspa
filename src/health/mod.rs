//! Reminders for one's health: to drink, to rest the eyes, to take a break
//! and to go to bed. Each only drops down from the island for a moment.
//! The first three count the time at the PC; nothing of it is kept.

pub mod watch;

use crate::calendar::words::DAY_MIN;
use crate::config::HealthCfg;

const MINUTE: u64 = 60_000;
/// Away for this long was a break.
const RESTED_MS: u64 = 5 * MINUTE;
/// Two of them never come closer together than this.
const APART_MS: u64 = 2 * MINUTE;
/// Bedtime is still worth saying this long after it (minutes).
const LATE: i64 = 4 * 60;

/// What to remind of, the least important first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Eyes,
    Water,
    Break,
    Bedtime,
}

/// Counts towards one reminder.
#[derive(Default)]
struct Count {
    /// How often (ms), while it is switched on.
    every: Option<u64>,
    ms: u64,
}

impl Count {
    /// Starts over when its setting has changed.
    fn set(&mut self, on: bool, minutes: u32) {
        let every = on.then(|| u64::from(minutes.max(1)) * MINUTE);
        if every != self.every {
            *self = Count { every, ms: 0 };
        }
    }

    fn due(&self) -> bool {
        self.every.is_some_and(|e| self.ms >= e)
    }
}

#[derive(Default)]
pub struct Timers {
    water: Count,
    eyes: Count,
    breaks: Count,
    /// Minutes after midnight, while it is switched on.
    bedtime: Option<i64>,
    /// The night (its day's number) bedtime was last said for.
    said: Option<i64>,
    /// How long nobody has been at the PC.
    away: u64,
    /// Since the last reminder; None before the first one.
    since: Option<u64>,
}

/// The night that `now` (local minutes) belongs to, once its bedtime has
/// come and until it is long over.
fn night(bedtime: i64, now: i64) -> Option<i64> {
    let past = now - bedtime;
    (past.rem_euclid(DAY_MIN) < LATE).then(|| past.div_euclid(DAY_MIN))
}

impl Timers {
    pub fn new(cfg: &HealthCfg) -> Timers {
        let mut t = Timers { bedtime: bedtime_of(cfg), ..Timers::default() };
        t.set_counts(cfg);
        t
    }

    fn set_counts(&mut self, cfg: &HealthCfg) {
        self.water.set(cfg.water, cfg.water_min);
        self.eyes.set(cfg.eyes, cfg.eyes_min);
        self.breaks.set(cfg.breaks, cfg.breaks_min);
    }

    /// The settings may have changed. A bedtime set to a time just past
    /// waits for the next evening.
    pub fn set(&mut self, cfg: &HealthCfg, now: i64) {
        self.set_counts(cfg);
        let bedtime = bedtime_of(cfg);
        if bedtime != self.bedtime {
            self.bedtime = bedtime;
            self.said = bedtime.and_then(|b| night(b, now));
        }
    }

    /// `ms` more have passed, with someone at the PC or not; `now` in local
    /// minutes. At most one reminder at a time: others that are due follow.
    pub fn pass(&mut self, ms: u64, here: bool, now: i64) -> Option<Kind> {
        if let Some(s) = &mut self.since {
            *s += ms;
        }
        if !here {
            self.away += ms;
            // Whoever is away looks at something else than the screen.
            self.eyes.ms = 0;
            if self.away >= RESTED_MS {
                self.breaks.ms = 0;
            }
            return None;
        }
        self.away = 0;
        for c in [&mut self.water, &mut self.eyes, &mut self.breaks] {
            c.ms += ms;
        }
        if self.since.is_some_and(|s| s < APART_MS) {
            return None;
        }
        let kind = self.due(now)?;
        self.since = Some(0);
        match kind {
            Kind::Bedtime => self.said = self.bedtime.and_then(|b| night(b, now)),
            Kind::Water => self.water.ms = 0,
            Kind::Eyes => self.eyes.ms = 0,
            // The eyes rest too.
            Kind::Break => (self.breaks.ms, self.eyes.ms) = (0, 0),
        }
        Some(kind)
    }

    fn due(&self, now: i64) -> Option<Kind> {
        let tonight = self.bedtime.and_then(|b| night(b, now));
        if tonight.is_some() && tonight != self.said {
            return Some(Kind::Bedtime);
        }
        [(&self.breaks, Kind::Break), (&self.water, Kind::Water), (&self.eyes, Kind::Eyes)].into_iter().find(|(c, _)| c.due()).map(|(_, k)| k)
    }
}

fn bedtime_of(cfg: &HealthCfg) -> Option<i64> {
    cfg.bedtime.then(|| i64::from(cfg.bedtime_at) % DAY_MIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 20_800 * DAY_MIN;
    const NOON: i64 = DAY + 12 * 60;

    fn off() -> HealthCfg {
        HealthCfg::default()
    }

    /// What comes in so many minutes at the PC, and after how many each.
    fn run(t: &mut Timers, minutes: i64) -> Vec<(i64, Kind)> {
        (1..=minutes).filter_map(|m| t.pass(MINUTE, true, NOON).map(|k| (m, k))).collect()
    }

    #[test]
    fn nothing_comes_unless_switched_on() {
        assert_eq!(run(&mut Timers::new(&off()), 24 * 60), []);
        assert_eq!(Timers::new(&off()).pass(MINUTE, true, DAY + 23 * 60), None);
    }

    #[test]
    fn water_comes_every_so_often() {
        let mut t = Timers::new(&HealthCfg { water: true, water_min: 60, ..off() });
        assert_eq!(run(&mut t, 125), [(60, Kind::Water), (120, Kind::Water)]);
    }

    #[test]
    fn those_due_together_come_apart_and_a_break_rests_the_eyes() {
        let mut t = Timers::new(&HealthCfg { water: true, water_min: 60, eyes: true, eyes_min: 20, breaks: true, breaks_min: 60, ..off() });
        assert_eq!(run(&mut t, 82), [(20, Kind::Eyes), (40, Kind::Eyes), (60, Kind::Break), (62, Kind::Water), (80, Kind::Eyes)]);
    }

    #[test]
    fn time_away_does_not_count_and_long_enough_is_a_break() {
        let cfg = HealthCfg { water: true, water_min: 60, eyes: true, eyes_min: 20, breaks: true, breaks_min: 50, ..off() };
        let mut t = Timers::new(&cfg);
        run(&mut t, 19);
        assert_eq!(t.pass(MINUTE, false, NOON), None);
        assert_eq!((t.water.ms, t.eyes.ms, t.breaks.ms), (19 * MINUTE, 0, 19 * MINUTE), "a moment");
        run(&mut t, 1);
        (0..5).for_each(|_| assert_eq!(t.pass(MINUTE, false, NOON), None));
        assert_eq!((t.water.ms, t.breaks.ms), (20 * MINUTE, 0), "a break");
        // Asleep all night: one long look.
        assert_eq!(t.pass(600 * MINUTE, false, NOON), None);
        assert_eq!(t.water.ms, 20 * MINUTE);
    }

    #[test]
    fn bedtime_is_said_once_a_night_also_after_midnight() {
        let cfg = HealthCfg { bedtime: true, bedtime_at: 23 * 60, ..off() };
        let mut t = Timers::new(&cfg);
        assert_eq!(t.pass(MINUTE, true, DAY + 23 * 60 - 1), None);
        assert_eq!(t.pass(MINUTE, false, DAY + 23 * 60), None, "nobody there to hear it");
        assert_eq!(t.pass(MINUTE, true, DAY + 24 * 60 + 10), Some(Kind::Bedtime));
        assert_eq!(t.pass(MINUTE * 5, true, DAY + 24 * 60 + 15), None);
        assert_eq!(t.pass(MINUTE * 5, true, DAY + 47 * 60), Some(Kind::Bedtime), "the next night");
        // Switched on in the morning, it is long over.
        assert_eq!(Timers::new(&cfg).pass(MINUTE, true, DAY + 8 * 60), None);
        // Past midnight, as the settings write it.
        let mut t = Timers::new(&HealthCfg { bedtime: true, bedtime_at: 25 * 60, ..off() });
        assert_eq!(t.pass(MINUTE, true, DAY + 59), None);
        assert_eq!(t.pass(MINUTE, true, DAY + 60), Some(Kind::Bedtime));
    }

    #[test]
    fn a_changed_setting_starts_over_and_says_nothing_at_once() {
        let mut cfg = HealthCfg { water: true, water_min: 60, breaks: true, breaks_min: 50, ..off() };
        let mut t = Timers::new(&cfg);
        run(&mut t, 40);
        (cfg.water_min, cfg.bedtime, cfg.bedtime_at) = (30, true, 23 * 60);
        let late = DAY + 23 * 60 + 30;
        t.set(&cfg, late);
        assert_eq!((t.water.ms, t.breaks.ms), (0, 40 * MINUTE), "only the one that changed");
        assert_eq!(t.pass(MINUTE, true, late), None);
        assert_eq!(t.pass(MINUTE, true, late + DAY_MIN), Some(Kind::Bedtime));
    }

    #[test]
    fn no_interval_is_too_short() {
        let mut t = Timers::new(&HealthCfg { water: true, water_min: 0, ..off() });
        assert_eq!(run(&mut t, 4), [(1, Kind::Water), (3, Kind::Water)]);
    }
}
