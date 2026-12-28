//! HyperGlass behind the notch: the same glass as the dock's islands (`rf-glass`), in place of Windows' own blur, which is a flat colour
//! while "Transparency effects" are off.
//!
//! The engine draws the glass as a rectangle inside the notch's window, beneath the compositor's visuals. Those move by themselves
//! (`island.rs`), so a thread here moves the rectangle along the same spring, once per screen refresh while it moves, and is idle
//! otherwise but for a look at the engine's state every two seconds.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rf_glass::{GlassOptions, GlassState};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::events::WM_APP_GLASS;
use crate::render::island::Feel;

/// Left, top, width, height, corner radius (px, in the window).
pub type Shape = [f32; 5];

enum Cmd {
    /// How it gets there; None: at once.
    Go(Shape, Option<Feel>),
    /// Light words on it, so the dark tint.
    Dark(bool),
    /// Whether the glass is wanted: not for a solid theme.
    On(bool),
}

/// Dropping it takes the glass off.
pub struct Hyper {
    /// None only while it is dropped: the thread ends as this goes.
    tx: Option<Sender<Cmd>>,
    thread: Option<JoinHandle<()>>,
}

/// What the engine needs to let go of a window's swap chain and of the screen's capture after it was told to. It doesn't say when it
/// has; it takes a few milliseconds.
pub const LET_GO: Duration = Duration::from_millis(150);

impl Drop for Hyper {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// How often the engine is asked whether the glass is there: soon after a start, seldom later.
const LOOK_SOON: Duration = Duration::from_millis(50);
const LOOK: Duration = Duration::from_secs(2);
/// A failed glass is tried again after this, and this often.
const AGAIN: Duration = Duration::from_secs(10);
const TRIES: u32 = 6;
/// (s)
const LONGEST_STEP: f32 = 0.25;

impl Hyper {
    pub fn new(hwnd: isize) -> Hyper {
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new().name("notch-glass".into()).spawn(move || {
            // A late frame of the glass shows as a stutter; there is little to do for each.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
            }
            Mover::new(hwnd).run(&rx);
        });
        let thread = spawned.inspect_err(|e| crate::log::debug(&format!("glass thread failed: {e}"))).ok();
        Hyper { tx: Some(tx), thread }
    }

    fn send(&self, c: Cmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(c);
        }
    }

    pub fn go(&self, to: Shape, feel: Option<Feel>) {
        self.send(Cmd::Go(to, feel));
    }

    pub fn dark(&self, dark: bool) {
        self.send(Cmd::Dark(dark));
    }

    pub fn on(&self, on: bool) {
        self.send(Cmd::On(on));
    }
}

/// One value on its way along a damped spring, as Windows' own spring animations go.
#[derive(Clone, Copy, Default)]
pub(super) struct Spring {
    pub at: f32,
    pub speed: f32,
    pub to: f32,
}

impl Spring {
    pub fn step(&mut self, dt: f32, damping: f32, omega: f32) {
        // Small steps: one per refresh would be too coarse for a spring this quick.
        const SUB: f32 = 0.001;
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(SUB);
            self.speed += (omega * omega * (self.to - self.at) - 2.0 * damping * omega * self.speed) * h;
            self.at += self.speed * h;
            left -= h;
        }
        if (self.to - self.at).abs() < 0.2 && self.speed.abs() < 20.0 {
            (self.at, self.speed) = (self.to, 0.0);
        }
    }

    fn rests(&self) -> bool {
        self.at == self.to && self.speed == 0.0
    }
}

struct Mover {
    hwnd: isize,
    damping: f32,
    omega: f32,
    springs: [Spring; 5],
    last: Option<Instant>,
    dark: bool,
    on: bool,
    attached: bool,
    /// What the window was last told: the glass is there.
    told: bool,
    failed: Option<Instant>,
    tries: u32,
}

impl Mover {
    fn new(hwnd: isize) -> Mover {
        Mover { hwnd, damping: 1.0, omega: 1.0, last: None, springs: Default::default(), dark: true, on: false, attached: false, told: false, failed: None, tries: 0 }
    }

    fn run(mut self, rx: &Receiver<Cmd>) {
        loop {
            let cmd = if self.moves() {
                // Waits for the next refresh.
                let _ = unsafe { DwmFlush() };
                rx.try_recv().map_err(|e| match e {
                    std::sync::mpsc::TryRecvError::Empty => RecvTimeoutError::Timeout,
                    std::sync::mpsc::TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                })
            } else {
                rx.recv_timeout(if self.on && self.attached && !self.told { LOOK_SOON } else { LOOK })
            };
            match cmd {
                Ok(c) => {
                    self.take(c);
                    while let Ok(c) = rx.try_recv() {
                        self.take(c);
                    }
                    self.send();
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if self.moves() {
                self.glide();
            }
            self.look();
        }
        rf_glass::detach(self.hwnd);
    }

    fn moves(&self) -> bool {
        self.on && self.attached && !self.springs.iter().all(Spring::rests)
    }

    fn take(&mut self, c: Cmd) {
        match c {
            Cmd::Go(to, feel) => {
                // From a rest its time starts now. One put somewhere on its way never came to its end, and would jump ahead by the wait.
                if self.springs.iter().all(Spring::rests) {
                    self.last = None;
                }
                if let Some(f) = feel {
                    (self.damping, self.omega) = (f.damping, f.omega());
                }
                for (s, to) in self.springs.iter_mut().zip(to) {
                    s.to = to;
                    // Unseen glass has nowhere to come from.
                    if feel.is_none() || !self.attached {
                        (s.at, s.speed) = (to, 0.0);
                    }
                }
            }
            Cmd::Dark(d) => self.dark = d,
            Cmd::On(on) => {
                self.on = on;
                self.tries = 0;
                self.failed = None;
            }
        }
    }

    fn glide(&mut self) {
        // One refresh at 60 to 240 Hz. After a late frame it is where it would have been: the compositor's part of the island did not
        // wait either.
        let now = Instant::now();
        let dt = self.last.replace(now).map_or(1.0 / 60.0, |l| now.duration_since(l).as_secs_f32()).min(LONGEST_STEP);
        for s in &mut self.springs {
            s.step(dt, self.damping, self.omega);
        }
        self.send();
        if self.springs.iter().all(Spring::rests) {
            self.last = None;
        }
    }

    fn options(&self) -> GlassOptions {
        let [x, y, w, h, r] = self.springs.map(|s| s.at);
        // A thin line is too low for its radius.
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        GlassOptions { dark: self.dark, radius_px: Some(r), cut_corners: true, shape: Some([x, y, w.max(0.0), h.max(0.0)]), shadow: None, notch_ear: None }
    }

    fn send(&mut self) {
        if !self.on {
            if self.attached {
                rf_glass::detach(self.hwnd);
                self.attached = false;
            }
        } else if self.attached {
            rf_glass::set_options(self.hwnd, self.options());
        } else if self.failed.is_none() && self.springs[2].to > 0.0 {
            self.attached = rf_glass::attach_with(self.hwnd, self.options());
            if !self.attached {
                self.give_up();
            }
        }
    }

    fn give_up(&mut self) {
        rf_glass::detach(self.hwnd);
        self.attached = false;
        self.failed = Some(Instant::now());
        self.tries += 1;
    }

    /// Tells the window when the glass came or went, and tries a failed one again.
    fn look(&mut self) {
        if self.attached && matches!(rf_glass::state(self.hwnd), GlassState::Failed(_)) {
            self.give_up();
        }
        if self.failed.is_some_and(|t| t.elapsed() >= AGAIN) && self.tries < TRIES {
            self.failed = None;
            self.send();
        }
        let there = self.on && self.attached && rf_glass::state(self.hwnd) == GlassState::Running;
        if there != self.told {
            self.told = there;
            let _ = unsafe { PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_APP_GLASS, WPARAM(there as usize), LPARAM(0)) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_arrives_and_rests_there() {
        use crate::render::island::{CLOSES, OPENS};
        for (feel, from, to) in [(OPENS, 200.0, 560.0), (CLOSES, 560.0, 200.0)] {
            let mut s = Spring { at: from, speed: 0.0, to };
            let (mut frames, mut moving) = (0, 0);
            while !s.rests() {
                s.step(1.0 / 60.0, feel.damping, feel.omega());
                frames += 1;
                moving += ((s.at - to).abs() > 4.0) as u32;
                assert!(s.at < 570.0 && s.at > 197.0 && frames < 120, "{} after {frames}", s.at);
            }
            assert_eq!(s.at, to);
            assert!((40..=70).contains(&moving), "seen to flow, and not slow: {moving} frames");
        }
    }

    #[test]
    fn a_late_frame_does_not_leave_the_glass_behind() {
        let feel = crate::render::island::OPENS;
        let omega = feel.omega();
        let (mut even, mut late) = (Spring { at: 0.0, speed: 0.0, to: 300.0 }, Spring { at: 0.0, speed: 0.0, to: 300.0 });
        (0..6).for_each(|_| even.step(0.016, feel.damping, omega));
        late.step(0.016, feel.damping, omega);
        late.step(0.080, feel.damping, omega);
        assert!((even.at - late.at).abs() < 1.0, "{} {}", even.at, late.at);
    }

    #[test]
    fn glass_put_down_on_its_way_starts_the_next_move_afresh() {
        let feel = Some(crate::render::island::CLOSES);
        let mut m = Mover::new(0);
        m.attached = true;
        m.take(Cmd::Go([0.0, 0.0, 300.0, 100.0, 9.0], None));
        m.take(Cmd::Go([0.0, 0.0, 500.0, 200.0, 9.0], feel));
        m.last = Some(Instant::now());
        m.take(Cmd::Go([0.0, -40.0, 500.0, 200.0, 9.0], None));
        m.take(Cmd::Go([0.0, 0.0, 100.0, 9.0, 4.0], feel));
        assert!(m.last.is_none());
        m.last = Some(Instant::now());
        m.take(Cmd::Go([0.0, 0.0, 200.0, 9.0, 4.0], feel));
        assert!(m.last.is_some(), "turned around on the way, it goes on without a stop");
    }

    #[test]
    fn the_glass_of_a_thin_line_has_no_larger_radius_than_fits() {
        let mut m = Mover::new(0);
        m.take(Cmd::Go([10.0, -3.0, 120.0, 9.0, 17.0], Some(crate::render::island::OPENS)));
        let o = m.options();
        assert_eq!(o.shape, Some([10.0, -3.0, 120.0, 9.0]), "nothing to glide from before it is seen");
        assert_eq!(o.radius_px, Some(4.5));
    }
}
