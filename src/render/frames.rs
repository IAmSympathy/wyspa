//! A message to a window at every screen refresh, for the little that the
//! compositor can't move by itself. A `WM_TIMER` comes late and uneven: its
//! clock ticks every 15.6 ms, whatever the screen does.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::events::WM_APP_FRAME;

/// A `DwmFlush` this quick did not wait for a refresh; then this long is waited instead.
const NO_WAIT: Duration = Duration::from_millis(1);
const FALLBACK: Duration = Duration::from_millis(8);

/// Posts `WM_APP_FRAME` once per refresh until it is dropped.
pub struct FrameClock {
    stop: Arc<AtomicBool>,
    /// A frame is on its way: no second one until it was taken.
    posted: Arc<AtomicBool>,
}

impl FrameClock {
    pub fn start(hwnd: HWND) -> FrameClock {
        let clock = FrameClock { stop: Arc::default(), posted: Arc::default() };
        let (stop, posted, hwnd) = (clock.stop.clone(), clock.posted.clone(), hwnd.0 as isize);
        let spawned = std::thread::Builder::new().name("frames".into()).spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let asked = Instant::now();
                let waited = unsafe { DwmFlush() }.is_ok() && asked.elapsed() >= NO_WAIT;
                if !waited {
                    std::thread::sleep(FALLBACK);
                }
                if !posted.swap(true, Ordering::Relaxed) {
                    let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_FRAME, WPARAM(0), LPARAM(0)) };
                }
            }
        });
        if let Err(e) = spawned {
            crate::log::debug(&format!("frame thread failed: {e}"));
        }
        clock
    }

    /// The window got its frame and is ready for the next.
    pub fn taken(&self) {
        self.posted.store(false, Ordering::Relaxed);
    }
}

impl Drop for FrameClock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
