//! Alarms: when each one rings next. Times are in minutes of local time, as
//! in the calendar's reminders. The app has to run for them to ring; one
//! that comes due while the PC sleeps or is off is said to be missed.

use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::News;
use crate::calendar::dates::{Day, week_start};
use crate::calendar::remind;
use crate::calendar::words::DAY_MIN;
use crate::events::{AppEvent, EventSender};
use crate::i18n::tr;

/// The most alarms there are.
pub const MOST: usize = 50;
pub const SNOOZE_MIN: i64 = 5;
/// Later than this it doesn't ring any more, it was missed.
const LATE_MIN: i64 = 10;

/// Days of the week as bits, Monday the lowest.
pub const EVERY_DAY: u8 = 0b111_1111;
const WEEKDAYS: u8 = 0b001_1111;
const WEEKEND: u8 = 0b110_0000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alarm {
    pub id: u64,
    /// Minutes from midnight.
    pub minute: u16,
    /// None: it rings once.
    pub days: u8,
    pub name: String,
    pub on: bool,
    /// When it rings next, while it is on.
    pub next: i64,
    /// Rings again then, also when it is off by now.
    #[serde(default)]
    pub snoozed: Option<i64>,
}

/// The first time after `now` that is `minute` on one of `days`.
fn next_after(minute: u16, days: u8, now: i64) -> i64 {
    let today = now.div_euclid(DAY_MIN);
    let rings = |d: &i64| days & EVERY_DAY == 0 || days & (1 << Day::from_number(*d).weekday()) != 0;
    // Today's may be over: in a week it is the same day again.
    (today..=today + 7).filter(rings).map(|d| d * DAY_MIN + i64::from(minute)).find(|at| *at > now).unwrap_or(now + DAY_MIN)
}

impl Alarm {
    /// When it is heard next.
    pub fn due(&self) -> Option<i64> {
        [self.on.then_some(self.next), self.snoozed].into_iter().flatten().min()
    }

    fn turn(&mut self, on: bool, now: i64) {
        self.on = on;
        self.snoozed = None;
        self.next = next_after(self.minute, self.days, now);
    }
}

/// An alarm whose time has come.
#[derive(Clone, Debug, PartialEq)]
pub struct Due {
    pub alarm: Alarm,
    pub at: i64,
    pub missed: bool,
}

static WAIT: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub struct Alarms {
    /// In the order of the day.
    pub list: Vec<Alarm>,
    /// None: nothing waits for them (the tests).
    tx: Option<EventSender>,
}

impl Alarms {
    pub fn new(list: Vec<Alarm>, tx: Option<EventSender>) -> Alarms {
        let a = Alarms { list, tx };
        a.wait();
        a
    }

    /// The one that rings next.
    pub fn next(&self) -> Option<i64> {
        self.list.iter().filter_map(Alarm::due).min()
    }

    pub fn get(&self, id: u64) -> Option<&Alarm> {
        self.list.iter().find(|a| a.id == id)
    }

    /// Changes the alarm `id`, or makes one; it is on then. False when there
    /// are too many already.
    pub fn set(&mut self, id: Option<u64>, minute: u16, days: u8, name: &str, now: i64) -> bool {
        let old = id.and_then(|id| self.list.iter().position(|a| a.id == id));
        if old.is_none() && self.list.len() >= MOST {
            return false;
        }
        let id = match old {
            Some(i) => self.list.remove(i).id,
            None => self.list.iter().map(|a| a.id + 1).max().unwrap_or(1),
        };
        let mut a = Alarm { id, minute, days: days & EVERY_DAY, name: name.trim().into(), on: true, next: 0, snoozed: None };
        a.turn(true, now);
        let place = self.list.partition_point(|b| (b.minute, b.id) < (a.minute, a.id));
        self.list.insert(place, a);
        self.wait();
        true
    }

    pub fn switch(&mut self, id: u64, now: i64) {
        if let Some(a) = self.list.iter_mut().find(|a| a.id == id) {
            // One that rang once and snoozes is off by now: this ends it.
            let on = a.due().is_none();
            a.turn(on, now);
            self.wait();
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.list.retain(|a| a.id != id);
        self.wait();
    }

    pub fn snooze(&mut self, id: u64, now: i64) {
        if let Some(a) = self.list.iter_mut().find(|a| a.id == id) {
            a.snoozed = Some(now + SNOOZE_MIN);
            self.wait();
        }
    }

    /// Those whose time has come, each only once; those that ring once are
    /// off afterwards.
    pub fn take_due(&mut self, now: i64) -> Vec<Due> {
        let mut out = Vec::new();
        for a in &mut self.list {
            let Some(at) = a.due().filter(|at| *at <= now) else { continue };
            a.snoozed = a.snoozed.filter(|s| *s > now);
            if a.on && a.next <= now {
                a.on = a.days != 0;
                a.next = next_after(a.minute, a.days, now);
            }
            out.push(Due { alarm: a.clone(), at, missed: now - at > LATE_MIN });
        }
        self.wait();
        out
    }

    fn wait(&self) {
        // (the tests must not end a wait of others)
        if self.tx.is_some() {
            remind::wait_until(self.next(), &WAIT, self.tx.clone(), AppEvent::Clock(News::AlarmDue));
        }
    }
}

impl Drop for Alarms {
    fn drop(&mut self) {
        if self.tx.is_some() {
            WAIT.fetch_add(1, Ordering::Relaxed);
            // The tab was turned off in Settings, maybe while one rang.
            super::ring::stop();
        }
    }
}

/// The days of a week (0 = Monday) in the order the user's calendar has them.
pub fn week() -> [u8; 7] {
    let first = week_start();
    std::array::from_fn(|i| (first + i as u8) % 7)
}

/// A weekday's name by a Windows date picture (`ddd`).
pub fn day_name(weekday: u8, picture: &str) -> String {
    // Day 4 was a Monday, 5 January 1970.
    Day::from_number(4 + i64::from(weekday)).text(picture)
}

/// "Weekdays", "Mon, Thu"
pub fn days_text(days: u8) -> String {
    match days & EVERY_DAY {
        0 => tr("Once").into(),
        EVERY_DAY => tr("Every day").into(),
        WEEKDAYS => tr("Weekdays").into(),
        WEEKEND => tr("Weekends").into(),
        d => week().into_iter().filter(|w| d & (1 << w) != 0).map(|w| day_name(w, "ddd")).collect::<Vec<_>>().join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Monday (7 December 2026).
    const MONDAY: i64 = 20_794 * DAY_MIN;
    const SEVEN: u16 = 7 * 60;

    fn at(day: i64, hour: i64, min: i64) -> i64 {
        MONDAY + day * DAY_MIN + hour * 60 + min
    }

    #[test]
    fn without_days_it_rings_at_the_next_such_time() {
        assert_eq!(next_after(SEVEN, 0, at(0, 6, 59)), at(0, 7, 0));
        assert_eq!(next_after(SEVEN, 0, at(0, 7, 0)), at(1, 7, 0));
    }

    #[test]
    fn with_days_it_rings_only_on_those() {
        assert_eq!(next_after(SEVEN, WEEKDAYS, at(4, 8, 0)), at(7, 7, 0), "after Friday comes Monday");
        assert_eq!(next_after(SEVEN, WEEKEND, at(0, 0, 0)), at(5, 7, 0));
        assert_eq!(next_after(SEVEN, 1, at(0, 7, 0)), at(7, 7, 0), "only Mondays, and today's is over");
        assert_eq!(next_after(SEVEN, 1, at(0, 6, 0)), at(0, 7, 0));
    }

    #[test]
    fn one_that_rings_once_is_off_afterwards_the_others_go_on() {
        let mut a = Alarms::default();
        a.set(None, SEVEN, 0, "once", at(0, 6, 0));
        a.set(None, SEVEN, EVERY_DAY, "daily", at(0, 6, 0));
        assert!(a.take_due(at(0, 6, 59)).is_empty());
        let due = a.take_due(at(0, 7, 0));
        assert_eq!(due.iter().map(|d| (d.alarm.name.as_str(), d.at, d.missed)).collect::<Vec<_>>(), [("once", at(0, 7, 0), false), ("daily", at(0, 7, 0), false)]);
        assert!(a.take_due(at(0, 7, 0)).is_empty());
        assert_eq!(a.list.iter().map(|a| a.on).collect::<Vec<_>>(), [false, true]);
        assert_eq!(a.next(), Some(at(1, 7, 0)));
    }

    #[test]
    fn a_snoozed_one_rings_again_even_when_it_is_off() {
        let mut a = Alarms::default();
        a.set(None, SEVEN, 0, "", at(0, 6, 0));
        let id = a.take_due(at(0, 7, 0))[0].alarm.id;
        a.snooze(id, at(0, 7, 1));
        assert_eq!(a.next(), Some(at(0, 7, 6)));
        assert_eq!(a.take_due(at(0, 7, 6)).len(), 1);
        assert_eq!(a.next(), None);
        // Switched while it snoozes, it stays silent.
        a.snooze(id, at(0, 7, 6));
        a.switch(id, at(0, 7, 7));
        assert_eq!(a.next(), None);
        a.switch(id, at(0, 7, 8));
        assert_eq!(a.next(), Some(at(1, 7, 0)));
    }

    #[test]
    fn one_from_while_the_pc_was_off_was_missed_and_does_not_ring_tomorrow_instead() {
        let mut a = Alarms::default();
        a.set(None, SEVEN, 0, "", at(0, 6, 0));
        let due = a.take_due(at(2, 9, 0));
        assert!(due[0].missed && due[0].at == at(0, 7, 0));
        assert_eq!(a.next(), None);
        a.set(None, SEVEN, 0, "", at(3, 6, 0));
        assert!(!a.take_due(at(3, 7, LATE_MIN))[0].missed, "a little late still rings");
    }

    #[test]
    fn changing_one_keeps_it_the_same_and_the_list_in_order() {
        let mut a = Alarms::default();
        a.set(None, 600, 0, "ten", at(0, 0, 0));
        a.set(None, SEVEN, 0, "seven", at(0, 0, 0));
        let id = a.list[1].id;
        a.switch(id, at(0, 0, 0));
        assert!(a.set(Some(id), 360, EVERY_DAY, " six ", at(0, 0, 0)));
        assert_eq!(a.list.iter().map(|a| (a.name.as_str(), a.on)).collect::<Vec<_>>(), [("six", true), ("seven", true)]);
        assert_eq!(a.list[0].id, id);
        a.remove(id);
        assert_eq!(a.list.len(), 1);
        for _ in 0..MOST {
            a.set(None, 0, 0, "", 0);
        }
        assert_eq!(a.list.len(), MOST);
        assert!(!a.set(None, 0, 0, "", 0) && a.set(Some(a.list[0].id), 5, 0, "", 0));
    }

    #[test]
    fn days_are_named_together_where_they_can_be() {
        assert_eq!((days_text(0), days_text(EVERY_DAY)), ("Once".into(), "Every day".into()));
        assert_eq!((days_text(WEEKDAYS), days_text(WEEKEND)), ("Weekdays".into(), "Weekends".into()));
        assert_eq!(days_text(0b1001).split(", ").count(), 2);
    }
}
