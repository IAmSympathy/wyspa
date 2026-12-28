//! Restarting Explorer: Windows' desktop and taskbar are its windows, so it is
//! never just ended.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::calc::{ProcId, is_explorer};
use super::endtask::{any_alive, force_end};
use super::sys::ProcReader;

/// How long Windows has to bring its desktop back before we do.
const SHELL_BACK: Duration = Duration::from_millis(1500);

/// Ends Explorer, as Task Manager's Restart does, and sees that it comes
/// back. It isn't asked to close: its desktop would answer with the box that
/// shuts Windows down.
pub fn restart(procs: &[ProcId]) {
    force_end(procs);
    let old = procs.to_vec();
    let spawned = std::thread::Builder::new().name("explorer-restart".into()).spawn(move || {
        // Windows may start its shell again by itself. A second start would
        // open a folder window, so only when none came.
        let until = Instant::now() + SHELL_BACK;
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
            if new_explorer(&old) {
                return;
            }
        }
        if any_alive(&old) {
            return;
        }
        let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        if let Err(e) = std::process::Command::new(windows.join("explorer.exe")).spawn() {
            crate::log::debug(&format!("Explorer did not start again: {e}"));
        }
    });
    if let Err(e) = spawned {
        crate::log::debug(&format!("nobody looks whether Explorer comes back: {e}"));
    }
}

/// Whether an Explorer runs that is none of `old`.
fn new_explorer(old: &[ProcId]) -> bool {
    ProcReader::default().read().iter().any(|p| is_explorer(&p.image) && !old.contains(&p.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real Explorer goes and comes back once, with its taskbar. It takes
    /// the desktop away for a moment. Run with --ignored.
    #[test]
    #[ignore = "restarts Explorer"]
    fn live_explorer_comes_back() {
        use windows::Win32::UI::WindowsAndMessaging::GetShellWindow;
        let running = || -> Vec<ProcId> { ProcReader::default().read().into_iter().filter(|p| is_explorer(&p.image)).map(|p| p.id).collect() };
        let old = running();
        assert!(!old.is_empty(), "Explorer runs");
        let start = Instant::now();
        restart(&old);
        while !(new_explorer(&old) && !unsafe { GetShellWindow() }.is_invalid()) {
            assert!(start.elapsed() < Duration::from_secs(20), "no desktop came back");
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("the desktop was back after {:?}", start.elapsed());
        std::thread::sleep(Duration::from_secs(4));
        assert!(!any_alive(&old));
        assert_eq!(running().len(), 1, "started once");
    }
}
