//! What slides instead of popping: a row that comes, goes or moves up, and a
//! view that takes another's place. Panels say where each thing belongs as
//! they draw it, and are told where to draw it now.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;
use std::time::Instant;

use windows::Win32::System::SystemInformation::GetTickCount64;

use crate::layout::RectF;

/// How long a slide takes (ms).
pub const SLIDE_MS: u64 = 300;
/// How quickly it settles (1/s): the critically damped spring of the row of
/// tabs, so everything starts and ends as softly as a change of tab.
const RATE: f32 = 26.0;

/// Milliseconds that move at every frame; `GetTickCount64` alone only does
/// every 15.6 ms, which shows as stutter.
pub fn now() -> u64 {
    static FROM: OnceLock<(u64, Instant)> = OnceLock::new();
    let (tick, at) = FROM.get_or_init(|| (unsafe { GetTickCount64() }, Instant::now()));
    tick + at.elapsed().as_millis() as u64
}

/// `t` (0..=1) of the way through, how much of the way is behind: the same
/// soft start and end for what is timed by itself.
pub fn ease(t: f32) -> f32 {
    let k = RATE * SLIDE_MS as f32 / 1000.0;
    let done = |x: f32| 1.0 - (1.0 + x) * (-x).exp();
    done(k * t.clamp(0.0, 1.0)) / done(k)
}

/// Tells one thing from another by what it is.
pub fn key(of: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    of.hash(&mut h);
    h.finish()
}

/// Something on its way to its place: how far from it it set out, how fast
/// (per second), and when.
#[derive(Clone, Copy, Default)]
struct Way {
    off: (f32, f32),
    speed: (f32, f32),
    at: u64,
}

impl Way {
    /// How far from its place it is now, and how fast it moves.
    fn now(&self, now: u64) -> ((f32, f32), (f32, f32)) {
        let ms = now.saturating_sub(self.at);
        if ms >= SLIDE_MS {
            return Default::default();
        }
        let t = ms as f32 / 1000.0;
        let left = (-RATE * t).exp();
        let one = |x: f32, v: f32| {
            let b = v + RATE * x;
            ((x + b * t) * left, (v - RATE * b * t) * left)
        };
        let (x, y) = (one(self.off.0, self.speed.0), one(self.off.1, self.speed.1));
        ((x.0, y.0), (x.1, y.1))
    }
}

#[derive(Default)]
struct Motion {
    /// Counts the drawings: a list slides only if it was in the one before.
    frame: u64,
    /// Each list's last drawing and the one before that.
    lists: HashMap<&'static str, (u64, u64)>,
    rows: HashMap<(&'static str, u64), ((f32, f32), Way)>,
    views: HashMap<&'static str, (i64, Way)>,
    /// What a film showed before, and how far behind the new one it is.
    films: HashMap<&'static str, (i64, (f32, f32))>,
    leaving: HashMap<(&'static str, u64), u64>,
    /// What grows into place: since when, and in which drawing it was last.
    appearing: HashMap<u64, (u64, u64)>,
    /// Something in the last drawing wasn't in its place yet.
    busy: bool,
}

impl Motion {
    /// Whether `list` was also in the drawing before this one.
    fn show(&mut self, list: &'static str) -> bool {
        let frame = self.frame;
        let seen = self.lists.entry(list).or_insert((frame, 0));
        if seen.0 != frame {
            *seen = (frame, seen.0);
        }
        seen.1 > 0 && seen.1 == frame - 1
    }

    #[allow(clippy::too_many_arguments)]
    fn place(&mut self, list: &'static str, key: u64, slot: (f32, f32), r: RectF, from: (f32, f32), to: (f32, f32), now: u64) -> RectF {
        let known = self.show(list);
        let (was, way) = match self.rows.get(&(list, key)) {
            Some(&(was, way)) if known => (was, way),
            // New on a list that was there: it comes in.
            None if known => (slot, Way { off: from, at: now, ..Way::default() }),
            _ => (slot, Way::default()),
        };
        let way = if was == slot {
            way
        } else {
            // From where it is and as fast as it goes, so nothing jerks.
            let (at, speed) = way.now(now);
            Way { off: (was.0 + at.0 - slot.0, was.1 + at.1 - slot.1), speed, at: now }
        };
        self.rows.insert((list, key), (slot, way));
        let (mut x, mut y) = way.now(now).0;
        if let Some(&since) = self.leaving.get(&(list, key)) {
            let t = (now.saturating_sub(since) as f32 / SLIDE_MS as f32).min(1.0);
            x += to.0 * ease(t);
            y += to.1 * ease(t);
            self.busy = true;
        }
        self.busy |= x.abs() > 0.5 || y.abs() > 0.5;
        RectF { x: r.x + x, y: r.y + y, ..r }
    }

    fn film(&mut self, name: &'static str, which: i64, r: RectF, from: (f32, f32), one_way: bool, now: u64) -> (RectF, Option<(i64, RectF)>) {
        let was = self.views.get(name).map(|v| v.0);
        let new = self.view(name, which, r, from, one_way, false, now);
        if let Some(was) = was.filter(|w| *w != which) {
            let side = if one_way || which > was { 1.0 } else { -1.0 };
            self.films.insert(name, (was, (from.0 * side, from.1 * side)));
        }
        let moving = (new.x - r.x).abs() > 0.5 || (new.y - r.y).abs() > 0.5;
        if !moving {
            self.films.remove(name);
        }
        let old = self.films.get(name).map(|&(was, (x, y))| (was, RectF { x: new.x - x, y: new.y - y, ..new }));
        (new, old)
    }

    fn view(&mut self, name: &'static str, which: i64, r: RectF, from: (f32, f32), one_way: bool, first: bool, now: u64) -> RectF {
        let known = self.show(name);
        let way = match self.views.get(name) {
            Some(&(was, way)) if known && was == which => way,
            // A later one comes from where `from` points, an earlier one from the other side.
            Some(&(was, _)) if known => {
                let side = if one_way || which > was { 1.0 } else { -1.0 };
                Way { off: (from.0 * side, from.1 * side), at: now, ..Way::default() }
            }
            // Nothing was there: it is there at once, or comes in all the same.
            _ if first => Way { off: from, at: now, ..Way::default() },
            _ => Way::default(),
        };
        self.views.insert(name, (which, way));
        let (x, y) = way.now(now).0;
        self.busy |= x.abs() > 0.5 || y.abs() > 0.5;
        RectF { x: r.x + x, y: r.y + y, ..r }
    }
}

thread_local! {
    static MOTION: RefCell<Motion> = RefCell::new(Motion::default());
}

/// A drawing begins.
pub fn frame() {
    MOTION.with_borrow_mut(|m| {
        m.frame += 1;
        m.busy = false;
        // What wasn't drawn last time is forgotten.
        let last = m.frame - 1;
        let lists: HashSet<&str> = m.lists.iter().filter(|(_, s)| s.0 >= last).map(|(l, _)| *l).collect();
        m.rows.retain(|(l, _), _| lists.contains(l));
        m.views.retain(|l, _| lists.contains(l));
        m.films.retain(|l, _| lists.contains(l));
    });
}

/// Nothing of it is on view any more: the next drawing is just there.
pub fn reset() {
    MOTION.with_borrow_mut(|m| *m = Motion::default());
}

/// Says that `list` is on view, also while it is empty.
pub fn show(list: &'static str) {
    MOTION.with_borrow_mut(|m| m.show(list));
}

/// Where to draw the row `key` of `list` now, whose place is `r`. `slot` is
/// its place within the list, which scrolling leaves as it is. One that comes
/// comes from `from` away, and one that goes leaves the other way.
pub fn place(list: &'static str, key: u64, slot: (f32, f32), r: RectF, from: (f32, f32), now: u64) -> RectF {
    MOTION.with_borrow_mut(|m| m.place(list, key, slot, r, from, (-from.0, -from.1), now))
}

/// Where to draw the view `name` now, which shows the thing number `which`.
pub fn view(name: &'static str, which: i64, r: RectF, from: (f32, f32), now: u64) -> RectF {
    MOTION.with_borrow_mut(|m| m.view(name, which, r, from, false, false, now))
}

/// As `view`, but what was on view leaves as the new one comes: also says
/// what that was and where to draw it now.
pub fn film(name: &'static str, which: i64, r: RectF, from: (f32, f32), now: u64) -> (RectF, Option<(i64, RectF)>) {
    MOTION.with_borrow_mut(|m| m.film(name, which, r, from, false, now))
}

/// A popup comes down from above and pushes the one there down and out. Also
/// says what that was and where to draw it now.
pub fn drop_in(name: &'static str, which: i64, r: RectF, now: u64) -> (RectF, Option<(i64, RectF)>) {
    MOTION.with_borrow_mut(|m| m.film(name, which, r, (0.0, -r.h), true, now))
}

/// Choice number `which` of a row of them: a later one comes from the right,
/// an earlier one from the left, pushing what was there out the other side.
pub fn turn(name: &'static str, which: i64, r: RectF, now: u64) -> (RectF, Option<(i64, RectF)>) {
    film(name, which, r, (r.w, 0.0), now)
}

/// What is drawn of `list` next is just there: it comes in as a whole.
pub fn forget(list: &'static str) {
    MOTION.with_borrow_mut(|m| {
        m.lists.remove(list);
    });
}

/// Which thing `name` showed when it was last drawn.
pub fn shown(name: &'static str) -> Option<i64> {
    MOTION.with_borrow(|m| m.views.get(name).map(|v| v.0))
}

/// A number on its way to `target`: a knob that moves, a mark that fills.
pub fn value(name: &'static str, key: u64, target: f32, now: u64) -> f32 {
    // A hundred steps to a unit, so that the last one still counts as moving.
    let none = RectF { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
    target + place(name, key, (target * 100.0, 0.0), none, (0.0, 0.0), now).x / 100.0
}

/// How far (0..=1) something has grown into place that wasn't in the drawing
/// before: a question that takes a button's place.
pub fn appear(key: u64, now: u64) -> f32 {
    MOTION.with_borrow_mut(|m| {
        let frame = m.frame;
        if frame == 0 {
            return 1.0;
        }
        let seen = m.appearing.entry(key).or_insert((now, frame));
        if seen.1 + 1 < frame {
            seen.0 = now;
        }
        seen.1 = frame;
        let t = now.saturating_sub(seen.0) as f32 / SLIDE_MS as f32;
        m.busy |= t < 1.0;
        ease(t)
    })
}

/// As `drop_in`, but from `from` whatever `which` is, and also when nothing
/// was there: a notification coming in.
pub fn enter(name: &'static str, which: i64, r: RectF, from: (f32, f32), now: u64) -> (RectF, Option<(i64, RectF)>) {
    MOTION.with_borrow_mut(|m| {
        if !m.views.contains_key(name) {
            let at = m.view(name, which, r, from, true, true, now);
            return (at, None);
        }
        m.film(name, which, r, from, true, now)
    })
}

/// As `place`, for a row that fades where it is when it goes; also says how
/// much of it is left to see (0..=1).
pub fn place_fading(list: &'static str, key: u64, slot: (f32, f32), r: RectF, from: (f32, f32), now: u64) -> (RectF, f32) {
    MOTION.with_borrow_mut(|m| {
        let since = m.leaving.remove(&(list, key));
        let at = m.place(list, key, slot, r, from, (-from.0, -from.1), now);
        let Some(since) = since else { return (at, 1.0) };
        m.leaving.insert((list, key), since);
        m.busy = true;
        (at, 1.0 - ease(now.saturating_sub(since) as f32 / SLIDE_MS as f32))
    })
}

/// As `place`, for a row that doesn't go back the way it came but `to`.
pub fn place_apart(list: &'static str, key: u64, slot: (f32, f32), r: RectF, from: (f32, f32), to: (f32, f32), now: u64) -> RectF {
    MOTION.with_borrow_mut(|m| m.place(list, key, slot, r, from, to, now))
}

/// The row slides away; it is taken off its list once it has.
pub fn leave(list: &'static str, key: u64, now: u64) {
    MOTION.with_borrow_mut(|m| {
        m.leaving.insert((list, key), now);
    });
}

/// What slid away is off its list now.
pub fn left() {
    MOTION.with_borrow_mut(|m| m.leaving.clear());
}

/// Whether another drawing is due.
pub fn busy() -> bool {
    MOTION.with_borrow(|m| m.busy)
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: RectF = RectF { x: 0.0, y: 0.0, w: 100.0, h: 20.0 };
    const FROM: (f32, f32) = (100.0, 0.0);

    fn row(k: u64, slot: f32, now: u64) -> RectF {
        place("t", k, (0.0, slot), RectF { y: slot, ..R }, FROM, now)
    }

    #[test]
    fn a_list_just_opened_is_there_at_once() {
        reset();
        frame();
        assert_eq!(row(1, 0.0, 1_000).x, 0.0);
        assert!(!busy());
    }

    #[test]
    fn a_new_row_comes_in_and_the_others_make_room() {
        reset();
        frame();
        row(1, 0.0, 1_000);
        frame();
        assert_eq!(row(2, 0.0, 2_000).x, 100.0);
        assert_eq!(row(1, 24.0, 2_000).y, 0.0);
        assert!(busy());
        frame();
        assert_eq!(row(2, 0.0, 2_000 + SLIDE_MS).x, 0.0);
        assert_eq!(row(1, 24.0, 2_000 + SLIDE_MS).y, 24.0);
        assert!(!busy());
    }

    #[test]
    fn a_row_that_goes_slides_out() {
        reset();
        frame();
        row(1, 0.0, 1_000);
        leave("t", 1, 2_000);
        frame();
        assert_eq!(row(1, 0.0, 2_000 + SLIDE_MS).x, -100.0);
        left();
    }

    #[test]
    fn a_slide_starts_softly_and_keeps_its_speed_when_redirected() {
        let way = Way { off: (100.0, 0.0), speed: (0.0, 0.0), at: 0 };
        assert!(way.now(16).0.0 > 90.0, "no jump at the start");
        let (at, speed) = way.now(80);
        let on = Way { off: at, speed, at: 80 };
        assert!((on.now(96).0.0 - way.now(96).0.0).abs() < 0.01);
        assert_eq!((ease(0.0), ease(1.0)), (0.0, 1.0));
    }

    #[test]
    fn a_film_pushes_the_old_out_as_the_new_comes_in() {
        reset();
        frame();
        assert_eq!(film("f", 1, R, FROM, 1_000).1, None);
        frame();
        let (new, old) = film("f", 2, R, FROM, 2_000);
        assert_eq!((new.x, old.map(|(was, at)| (was, at.x))), (100.0, Some((1, 0.0))));
        frame();
        let (new, old) = film("f", 2, R, FROM, 2_000 + SLIDE_MS);
        assert_eq!((new.x, old), (0.0, None));
    }

    #[test]
    fn a_value_goes_over_to_the_next_and_a_newcomer_grows() {
        reset();
        frame();
        assert_eq!((value("k", 1, 0.0, 1_000), appear(7, 1_000)), (0.0, 0.0));
        frame();
        assert_eq!(value("k", 1, 1.0, 2_000), 0.0);
        assert!(appear(7, 1_100) < 1.0);
        frame();
        assert_eq!((value("k", 1, 1.0, 2_000 + SLIDE_MS), appear(7, 2_000 + SLIDE_MS)), (1.0, 1.0));
    }

    #[test]
    fn a_fading_row_stays_where_it_is() {
        reset();
        frame();
        row(1, 0.0, 1_000);
        leave("t", 1, 2_000);
        frame();
        let (at, seen) = place_fading("t", 1, (0.0, 0.0), R, FROM, 2_000 + SLIDE_MS);
        assert_eq!((at.x, seen), (0.0, 0.0));
        left();
    }

    #[test]
    fn a_notification_comes_in_also_where_nothing_was() {
        reset();
        frame();
        assert_eq!(enter("n", 1, R, (-100.0, 0.0), 1_000).0.x, -100.0);
        frame();
        assert_eq!(enter("n", 1, R, (-100.0, 0.0), 1_000 + SLIDE_MS).0.x, 0.0);
    }

    #[test]
    fn another_view_comes_from_its_side() {
        reset();
        frame();
        view("v", 1, R, FROM, 1_000);
        frame();
        assert_eq!(view("v", 2, R, FROM, 2_000).x, 100.0);
        frame();
        assert_eq!(view("v", 1, R, FROM, 5_000).x, -100.0);
        // Away for a drawing: there at once.
        frame();
        frame();
        assert_eq!(view("v", 7, R, FROM, 9_000).x, 0.0);
    }
}
