//! Reads the notifications Windows holds (needs package identity: see
//! setup/identity.rs). Runs on its own thread; the UI gets the
//! full list as `AppEvent::Notifications` whenever it changes.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use super::store::NotifItem;
use super::toast::Toast;
use super::{activate, pictures, silent, toast};
use windows::core::GUID;
use crate::events::{AppEvent, EventSender};
use crate::log;

/// Fallback poll period when Windows won't send change events to this app.
const POLL_MS: u64 = 3000;
/// So many polls take the texts of known notifications as read: asking for them again is what costs, and an app may change one only
/// now and then (a download's percent).
const POLLS_KNOWN: u32 = 10;
/// 100 ns ticks between 1601-01-01 and 1970-01-01.
const EPOCH_DIFF_TICKS: i64 = 116_444_736_000_000_000;

/// Whether this process runs with a package identity (the sparse package).
pub fn has_package_identity() -> bool {
    // rustyfiles' dock reads them without one, by polling; `serve` does that
    // too where Windows sends no change events.
    if crate::EMBEDDED {
        return true;
    }
    let mut len = 0u32;
    unsafe { GetCurrentPackageFullName(&mut len, None) == ERROR_INSUFFICIENT_BUFFER }
}

/// A WinRT `DateTime` (100 ns since 1601) as Unix milliseconds.
pub fn winrt_time_to_unix_ms(universal: i64) -> i64 {
    (universal - EPOCH_DIFF_TICKS) / 10_000
}

/// A toast's text lines as (title, body): the first line, then the rest.
pub fn split_text(lines: &[String]) -> (String, String) {
    let mut it = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty());
    let title = it.next().unwrap_or_default().to_string();
    let body = it.collect::<Vec<_>>().join("\n");
    (title, body)
}

enum Cmd {
    /// Island visible and not paused (poll) or not (sleep).
    Active(bool),
    Refresh,
    Dismiss(u32),
    DismissAll,
    /// The tab was switched off. Windows' change events hold a sender too, so
    /// the channel doesn't end by itself.
    Stop,
}

/// Handle to the listener thread; dropping it stops the thread.
pub struct Listener {
    cmd: Sender<Cmd>,
}

impl Listener {
    pub fn start(tx: EventSender) -> Listener {
        let (cmd, rx) = channel();
        let refresh = cmd.clone();
        let spawned = std::thread::Builder::new().name("notifications".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Err(e) = run(&tx, &rx, refresh) {
                log::debug(&format!("notifications listener stopped: {e}"));
            }
        });
        if let Err(e) = spawned {
            log::debug(&format!("notifications thread failed to start: {e}"));
        }
        Listener { cmd }
    }

    pub fn set_active(&self, on: bool) {
        let _ = self.cmd.send(Cmd::Active(on));
    }

    pub fn dismiss(&self, id: u32) {
        let _ = self.cmd.send(Cmd::Dismiss(id));
    }

    pub fn dismiss_all(&self) {
        let _ = self.cmd.send(Cmd::DismissAll);
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.cmd.send(Cmd::Stop);
    }
}

fn run(tx: &EventSender, rx: &Receiver<Cmd>, refresh: Sender<Cmd>) -> windows::core::Result<()> {
    let l = UserNotificationListener::Current()?;
    let status = l.RequestAccessAsync()?.join()?;
    if status != UserNotificationListenerAccessStatus::Allowed {
        tx.send(AppEvent::NotificationAccess(false));
        return Ok(());
    }
    tx.send(AppEvent::NotificationAccess(true));
    // Change events are the cheap path; many desktop apps don't get them,
    // so fall back to polling while the island is on screen.
    let handler = TypedEventHandler::new(move |_, _| {
        let _ = refresh.send(Cmd::Refresh);
        Ok(())
    });
    let events = l.NotificationChanged(&handler).ok();
    serve(&l, tx, rx, events.is_some());
    if let Some(token) = events {
        let _ = l.RemoveNotificationChanged(token);
    }
    Ok(())
}

/// Keeps the UI's list up to date until the handle is dropped.
fn serve(l: &UserNotificationListener, tx: &EventSender, rx: &Receiver<Cmd>, events: bool) {
    log::debug(&format!("notifications: change events {}", if events { "on" } else { "off, polling" }));
    let mut active = true;
    let mut last = 0u64;
    let mut known = HashMap::new();
    let mut polls = 0;
    let mut extras = Extras::default();
    let mut send = |l: &UserNotificationListener| match read_all(l, &known) {
        Ok(mut items) => {
            extras.fill(&mut items);
            polls += 1;
            known = if events || polls % POLLS_KNOWN == 0 { HashMap::new() } else { items.iter().map(|i| ((i.id, i.at_ms), i.clone())).collect() };
            let h = digest(&items);
            if h != last {
                last = h;
                tx.send(AppEvent::Notifications(items));
            }
        }
        Err(e) => log::debug(&format!("notifications read failed: {e}")),
    };
    send(l);
    while let Some(cmd) = next(rx, (active && !events).then_some(Duration::from_millis(POLL_MS))) {
        match cmd {
            Cmd::Active(on) => {
                active = on;
                if !on {
                    continue;
                }
            }
            Cmd::Dismiss(id) => {
                if let Err(e) = l.RemoveNotification(id) {
                    log::debug(&format!("dismiss failed: {e}"));
                }
            }
            Cmd::DismissAll => clear_all(l),
            Cmd::Refresh | Cmd::Stop => {}
        }
        send(l);
    }
}

/// Empties Windows' notification centre. Each one still there afterwards is
/// taken away by itself: emptying it all at once doesn't always do that.
fn clear_all(l: &UserNotificationListener) {
    if let Err(e) = l.ClearNotifications() {
        log::debug(&format!("dismiss all failed: {e}"));
    }
    let left = l.GetNotificationsAsync(NotificationKinds::Toast).and_then(|r| r.join());
    for id in left.into_iter().flatten().filter_map(|n| n.Id().ok()) {
        if let Err(e) = l.RemoveNotification(id) {
            log::debug(&format!("dismiss failed: {e}"));
        }
    }
}

/// So new, a notification may not be in Windows' database yet.
const STORED_LATE_MS: i64 = 5000;

/// What the database says of each notification besides its texts.
#[derive(Default)]
struct Extras {
    /// By id and time.
    read: HashMap<(u32, i64), Toast>,
    activators: HashMap<String, Option<GUID>>,
}

impl Extras {
    fn fill(&mut self, items: &mut [NotifItem]) {
        let Some(db) = silent::database() else { return };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        for i in items.iter_mut() {
            if let Some(t) = self.read.get(&(i.id, i.at_ms)) {
                i.toast = t.clone();
                continue;
            }
            let mut found = silent::payloads(&db, i.id);
            for _ in 0..3 {
                if !matches!(&found, Ok(f) if f.is_empty()) || now - i.at_ms > STORED_LATE_MS {
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
                found = silent::payloads(&db, i.id);
            }
            let Some(xml) = found.ok().and_then(|f| f.into_iter().next()) else { continue };
            let aumid = &i.aumid;
            let activator = *self.activators.entry(aumid.clone()).or_insert_with(|| activate::activator(aumid));
            let mut t = toast::parse(&String::from_utf8_lossy(&xml), activator.is_some());
            t.picture = t.picture.and_then(|p| pictures::resolve(&p.src, aumid).map(|src| toast::Picture { src, ..p }));
            self.read.insert((i.id, i.at_ms), t.clone());
            i.toast = t;
        }
        self.read.retain(|k, _| items.iter().any(|i| (i.id, i.at_ms) == *k));
    }
}

/// What to do next: look again when `wait` is over, or nothing more.
fn next(rx: &Receiver<Cmd>, wait: Option<Duration>) -> Option<Cmd> {
    let got = match wait {
        Some(w) => rx.recv_timeout(w),
        None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
    };
    match got {
        Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => None,
        Ok(c) => Some(c),
        Err(RecvTimeoutError::Timeout) => Some(Cmd::Refresh),
    }
}

/// Those in `known` (by id and time) are not asked again what they say.
fn read_all(l: &UserNotificationListener, known: &HashMap<(u32, i64), NotifItem>) -> windows::core::Result<Vec<NotifItem>> {
    let list = l.GetNotificationsAsync(NotificationKinds::Toast)?.join()?;
    let mut out = Vec::new();
    for n in list {
        let id = n.Id().and_then(|id| Ok((id, winrt_time_to_unix_ms(n.CreationTime()?.universal_time))));
        if let Some(i) = id.ok().and_then(|id| known.get(&id)) {
            out.push(i.clone());
            continue;
        }
        match to_item(&n) {
            Ok(i) => out.push(i),
            Err(e) => log::debug(&format!("notification skipped: {e}")),
        }
    }
    Ok(out)
}

fn to_item(n: &UserNotification) -> windows::core::Result<NotifItem> {
    let info = n.AppInfo()?;
    let app = info.DisplayInfo().and_then(|d| d.DisplayName()).map(|s| s.to_string_lossy()).unwrap_or_default();
    let aumid = info.AppUserModelId().map(|s| s.to_string_lossy()).unwrap_or_default();
    let lines: Vec<String> = n
        .Notification()?
        .Visual()?
        .GetBinding(&KnownNotificationBindings::ToastGeneric()?)
        .and_then(|b| b.GetTextElements())
        .map(|els| els.into_iter().filter_map(|t| t.Text().ok()).map(|s| s.to_string_lossy()).collect())
        .unwrap_or_default();
    let (title, body) = split_text(&lines);
    let at_ms = winrt_time_to_unix_ms(n.CreationTime()?.universal_time);
    Ok(NotifItem { id: n.Id()?, aumid, app, title, body, at_ms, toast: Toast::default() })
}

fn digest(items: &[NotifItem]) -> u64 {
    let mut h = DefaultHasher::new();
    for i in items {
        (i.id, &i.title, &i.body, &i.toast).hash(&mut h);
    }
    h.finish().max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winrt_time_converts_to_unix_ms() {
        assert_eq!(winrt_time_to_unix_ms(EPOCH_DIFF_TICKS), 0);
        assert_eq!(winrt_time_to_unix_ms(EPOCH_DIFF_TICKS + 15_000), 1);
    }

    #[test]
    fn reading_ends_with_the_handle_although_windows_still_holds_a_sender() {
        let (cmd, rx) = channel();
        let windows = cmd.clone();
        let l = Listener { cmd };
        l.dismiss(7);
        drop(l);
        let soon = Some(Duration::from_millis(1));
        assert!(matches!(next(&rx, soon), Some(Cmd::Dismiss(7))));
        assert!(next(&rx, soon).is_none());
        drop(windows);
    }

    #[test]
    fn first_text_line_is_the_title_rest_is_body() {
        let l = ["  Anna ".to_string(), "".into(), "Lunch?".into(), "At 1".into()];
        assert_eq!(split_text(&l), ("Anna".into(), "Lunch?\nAt 1".into()));
        assert_eq!(split_text(&[]), (String::new(), String::new()));
    }
}
