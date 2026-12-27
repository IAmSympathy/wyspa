//! A stopwatch with laps. Times are in ms on Windows' uptime clock.

/// The most laps there are; more are not taken.
const MOST: usize = 999;

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Stopwatch {
    /// Runs since, and what it had counted before.
    since: Option<u64>,
    before: u64,
    /// The time in all at the end of each lap.
    laps: Vec<u64>,
}

impl Stopwatch {
    pub fn runs(&self) -> bool {
        self.since.is_some()
    }

    pub fn elapsed(&self, now: u64) -> u64 {
        self.before + self.since.map_or(0, |s| now.saturating_sub(s))
    }

    /// Never started, or set back.
    pub fn is_blank(&self) -> bool {
        self.since.is_none() && self.before == 0
    }

    pub fn start_or_stop(&mut self, now: u64) {
        self.before = self.elapsed(now);
        self.since = if self.runs() { None } else { Some(now) };
    }

    /// The end of a lap while it runs, back to nothing while it doesn't.
    pub fn lap_or_reset(&mut self, now: u64) {
        if !self.runs() {
            *self = Stopwatch::default();
        } else if self.laps.len() < MOST {
            self.laps.push(self.elapsed(now));
        }
    }

    /// (number, how long it took, the time in all), the last one first. The
    /// lap being run comes on top once there is one before it.
    pub fn laps(&self, now: u64) -> Vec<(usize, u64, u64)> {
        let open = (!self.laps.is_empty()).then(|| self.elapsed(now));
        let ends: Vec<u64> = self.laps.iter().copied().chain(open).collect();
        let mut out: Vec<_> = ends.iter().enumerate().map(|(i, &end)| (i + 1, end.saturating_sub(if i == 0 { 0 } else { ends[i - 1] }), end)).collect();
        out.reverse();
        out
    }
}

/// "0:09.34", "1:02:03.45"
pub fn text(ms: u64) -> String {
    format!("{}.{:02}", short_text(ms), ms / 10 % 100)
}

/// Without the hundredths: "0:09", "1:02:03".
pub fn short_text(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopping_keeps_the_time_and_going_on_adds_to_it() {
        let mut s = Stopwatch::default();
        assert!(s.is_blank());
        s.start_or_stop(1_000);
        assert_eq!(s.elapsed(3_500), 2_500);
        s.start_or_stop(4_000);
        assert_eq!((s.elapsed(99_000), s.runs(), s.is_blank()), (3_000, false, false));
        s.start_or_stop(100_000);
        assert_eq!(s.elapsed(100_500), 3_500);
        s.start_or_stop(100_500);
        s.lap_or_reset(100_600);
        assert_eq!(s, Stopwatch::default());
    }

    #[test]
    fn laps_say_their_own_time_and_the_time_in_all() {
        let mut s = Stopwatch::default();
        s.start_or_stop(0);
        assert!(s.laps(900).is_empty());
        s.lap_or_reset(1_000);
        s.lap_or_reset(3_000);
        assert_eq!(s.laps(3_400), [(3, 400, 3_400), (2, 2_000, 3_000), (1, 1_000, 1_000)]);
    }

    #[test]
    fn the_time_reads_like_a_stopwatch() {
        assert_eq!((text(0), text(9_349), text(3_723_450)), ("0:00.00".into(), "0:09.34".into(), "1:02:03.45".into()));
        assert_eq!(short_text(59_999), "0:59");
    }
}
