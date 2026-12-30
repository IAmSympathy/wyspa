//! Looks now and then whether someone is at the PC, on a thread of its own
//! that only runs while a reminder is switched on.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use windows::Win32::System::SystemInformation::GetTickCount64;

use super::Timers;
use crate::calendar::remind::now;
use crate::config::HealthCfg;
use crate::events::{AppEvent, EventSender};
use crate::net;
use crate::screentime::watch::someone_here;

const EVERY: Duration = Duration::from_secs(5);
/// A longer gap was sleep, not use.
const MOST_MS: u64 = 30_000;

#[derive(Default)]
pub struct Watch {
    running: Option<Running>,
}

struct Running {
    timers: Arc<Mutex<Timers>>,
    off: Arc<AtomicBool>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.off.store(true, Ordering::Relaxed);
    }
}

fn locked(t: &Mutex<Timers>) -> MutexGuard<'_, Timers> {
    t.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Watch {
    /// Follows the settings; `AppEvent::Health` comes when it is time.
    pub fn sync(&mut self, cfg: &HealthCfg, tx: &EventSender) {
        if !cfg.any() {
            self.running = None;
        } else if let Some(r) = &self.running {
            locked(&r.timers).set(cfg, now());
        } else {
            let r = Running { timers: Arc::new(Mutex::new(Timers::new(cfg))), off: Arc::default() };
            let (timers, off, tx) = (r.timers.clone(), r.off.clone(), tx.clone());
            net::spawn("health", move || run(&timers, &off, &tx));
            self.running = Some(r);
        }
    }
}

fn run(timers: &Mutex<Timers>, off: &AtomicBool, tx: &EventSender) {
    let mut last = unsafe { GetTickCount64() };
    loop {
        std::thread::sleep(EVERY);
        if off.load(Ordering::Relaxed) {
            return;
        }
        let tick = unsafe { GetTickCount64() };
        let ms = tick - std::mem::replace(&mut last, tick);
        let due = locked(timers).pass(ms, ms <= MOST_MS && someone_here(), now());
        if let Some(kind) = due {
            tx.send(AppEvent::Health(kind));
        }
    }
}
