//! Ripple (its id, program and folders keep its first name, wyspa): an island at the top of the screen, as an add-on of rustyfiles (https://github.com/gelenmedya/rustyfiles).
//!
//! It began as PixelPerch's island (https://github.com/Rover1218/PixelPerch, MIT, see LICENSE and UPSTREAM.md). Its look, the Music and
//! Files tabs and the tab row are its own; what rustyfiles does for its add-ons (install, update) and what it has itself (the dock) is
//! switched off ([`EMBEDDED`]).
//!
//! `wyspa.exe` runs one island; started again it opens the Settings window of the one that runs. `--settings` does so at the first start,
//! `--quit` ends it, `--uninstall` ends it and takes its start with Windows back (rustyfiles calls it before Remove). Other arguments
//! (`--theme`, `--lang`) are let through: `look.json` says more (`files.rs`).

#![cfg_attr(not(test), windows_subsystem = "windows")]
// As in PixelPerch; the parts that are switched off are not called.
#![allow(dead_code)]

#[macro_use]
mod i18n;
mod downloads;
mod files;
mod health;
mod installed;
mod jobs;
mod recent;
mod transfer;
mod ai;
mod app;
mod autostart;
mod calendar;
mod clipboard;
mod clock;
mod controls;
mod notes;
mod notifications;
mod config;
mod events;
mod kept;
mod layout;
mod log;
mod monitors;
mod music;
mod net;
mod panels;
mod settings;
mod shelf;
mod setup;
mod store;
mod support;
mod taskbar;
mod popups;
mod presence;
mod preview;
mod render;
mod screentime;
mod search;
mod taskmgr;
mod terminal;
mod todo;
mod translate;
mod tools;
mod ui;
mod update;
mod wallpaper;
mod widgets;
mod window;

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcess, PROCESS_SYNCHRONIZE, TerminateProcess, WaitForSingleObject};
use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, FindWindowW, GetMessageW, GetWindowThreadProcessId, MSG, PostMessageW, TranslateMessage};
use windows::System::DispatcherQueueController;
use windows::core::{Result, w};

/// An add-on of rustyfiles, not PixelPerch.
pub(crate) const EMBEDDED: bool = true;

/// Before the process id of the island that restarts, to be waited for.
pub const AFTER_ARG: &str = "--after";

/// What a new user's island is like. Written once; from then on the file is the user's. Left out are the tabs that need a choice
/// first (screen time counts in the background, AI and wallpapers go online), and the preview: rustyfiles has its own.
const FIRST_CONFIG: &str = r#"# Ripple's settings. Empty = all defaults.
theme = "rustyfiles"
panels = ["music", "files", "shelf", "clipboard", "calendar", "notes", "clock", "widgets", "tools", "notifications", "controls"]
panels_version = 4

[general]
follow = "primary"
show_tray_icon = false

[preview]
enabled = false

[island]
shape = "floating"
radius_collapsed = 10.0
radius_expanded = 14.0
"#;

const GLASS_FPS: u32 = 10;

static DATA: OnceLock<PathBuf> = OnceLock::new();

/// Where the island keeps its files; None in the tests.
pub(crate) fn data_folder() -> Option<PathBuf> {
    DATA.get().cloned()
}

#[derive(Debug, PartialEq)]
enum Job {
    Run { settings: bool },
    Quit,
    Uninstall,
}

fn job(args: &[String]) -> Job {
    let has = |a: &str| args.iter().any(|x| x == a);
    if has("--uninstall") {
        Job::Uninstall
    } else if has("--quit") {
        Job::Quit
    } else {
        Job::Run { settings: has("--settings") }
    }
}

fn after(args: &[String]) -> Option<u32> {
    args.get(args.iter().position(|a| a == AFTER_ARG)? + 1)?.parse().ok()
}

fn wait_for(pid: u32) {
    unsafe {
        if let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(p, 10_000);
            let _ = CloseHandle(p);
        }
    }
}

/// Held by the island that runs; None: there is one already.
fn alone() -> Option<HANDLE> {
    unsafe {
        let m = CreateMutexW(None, false, w!("Local\\Wyspa.Island")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(m);
            return None;
        }
        Some(m)
    }
}

fn running_now() -> Option<HWND> {
    unsafe { FindWindowW(window::overlay::CLASS_NAME, None) }.ok()
}

fn process_of(h: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

/// The window of the island that runs, waited for: one just started has none yet.
fn running() -> Option<HWND> {
    for _ in 0..30 {
        if let Some(h) = running_now() {
            return Some(h);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

/// Tells the island that runs, if there is one.
fn tell(msg: u32, wparam: usize) {
    if let Some(m) = alone() {
        let _ = unsafe { CloseHandle(m) };
        return;
    }
    if let Some(h) = running() {
        let _ = unsafe { PostMessageW(Some(h), msg, WPARAM(wparam), LPARAM(0)) };
    }
}

fn main() {
    installed::note_own();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let settings = match job(&args) {
        Job::Run { settings } => settings,
        Job::Quit => return tell(events::WM_APP_QUIT, 0),
        Job::Uninstall => {
            // rustyfiles deletes the program next: it has to have ended, not only said so
            let island = running_now().map(process_of);
            tell(events::WM_APP_QUIT, 0);
            if let Some(pid) = island {
                wait_for(pid);
            }
            if autostart::remove().is_err() {
                std::process::exit(1);
            }
            return;
        }
    };
    if let Some(pid) = after(&args) {
        wait_for(pid);
    }
    let Some(mutex) = alone() else { return tell(events::WM_APP_SHOW, 1) };
    let Some(data) = std::env::var_os("WYSPA_DATA").or_else(|| std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("Wyspa").into())) else { std::process::exit(1) };
    if let Err(e) = run(data.into(), mutex, settings) {
        log::debug(&format!("the island ended: {e}"));
        std::process::exit(1);
    }
}

/// What windows with glass need on their thread. Keep it while they are there.
pub fn ui_thread() -> Result<DispatcherQueueController> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        // Drag-out of clipboard items needs OLE on the UI thread.
        windows::Win32::System::Ole::OleInitialize(None)?;
        // The compositor needs a DispatcherQueue on this (UI) thread.
        CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })
    }
}

/// Runs the island on this thread until it is told to end. `data`: the folder for its settings and what it keeps.
fn run(data: PathBuf, mutex: HANDLE, settings: bool) -> std::result::Result<(), String> {
    std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    let config = data.join("config.toml");
    if !config.exists() {
        std::fs::write(&config, FIRST_CONFIG).map_err(|e| e.to_string())?;
    }
    let _ = DATA.set(data);
    show(mutex, settings).map_err(|e| e.to_string())
}

fn show(mutex: HANDLE, settings: bool) -> Result<()> {
    // (the manifest says it too; then this fails)
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // first the look, so that the island does not start in other colours or words
    // The closed island is a small thing: behind it the picture need not follow a film at every frame. (Open, under the pointer, it does.)
    rf_glass::set_behind_fps(GLASS_FPS);
    files::read_look();
    let (cfg, cfg_err) = app::load_startup_config();
    i18n::apply(&cfg.general.language);
    let _queue = ui_thread()?;
    let hwnd = window::overlay::create()?;
    let (tx, rx) = events::EventSender::new(hwnd);
    files::watch(tx.clone());
    if let Some(e) = cfg_err {
        log::debug(&e.to_string());
    }
    let app = app::App::new(cfg, tx, rx, mutex)?;
    window::overlay::attach(hwnd, Box::new(app));
    if settings {
        let _ = unsafe { PostMessageW(Some(hwnd), events::WM_APP_SHOW, WPARAM(1), LPARAM(0)) };
    }
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // The process ends next. Ended in the middle of the glass's work on the graphics card, one stayed behind, stuck in the kernel.
    std::thread::sleep(render::hyper::LET_GO);
    // Without the libraries' own clean-up: with a glass thread still on the card, DirectX has ended the program with an error there
    // (0x87A, twice on 2026-12-26/27). All there is to keep is written by now.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_config_is_read_and_has_music_and_the_calendar() {
        let c = config::parse(FIRST_CONFIG).unwrap();
        let tabs = panels::panel_order(&c.panels);
        assert_eq!(tabs[..2], [panels::PanelId::Music, panels::PanelId::Files]);
        assert_eq!(tabs.len(), c.panels.len(), "no unknown tab, none added by itself");
        assert!(!c.preview.enabled && !c.general.show_tray_icon);
    }

    #[test]
    fn the_dock_stays_off_whatever_the_file_says() {
        let mut holder = config::ConfigHolder { current: config::Config::default() };
        holder.reload("[taskbar]\nenabled = true\npreview = true\n").unwrap();
        assert!(!taskbar::takes_over(&holder.current.taskbar) && !holder.current.taskbar.preview);
    }

    #[test]
    fn settings_offer_nothing_that_is_rustyfiles_job() {
        use settings::model::{Control, shown_pages};
        let pages = shown_pages();
        assert!(pages.iter().all(|p| p.title != "Taskbar" && !p.rows.is_empty()));
        assert!(!pages.iter().flat_map(|p| &p.rows).any(|r| matches!(r.control, Control::Updates)));
    }

    #[test]
    fn the_arguments_say_what_to_do_and_unknown_ones_are_let_through() {
        let of = |a: &[&str]| job(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(of(&["--theme", "dark", "--lang", "pl"]), Job::Run { settings: false });
        assert_eq!(of(&["--theme", "dark", "--something-new"]), Job::Run { settings: false });
        assert_eq!(of(&["--settings"]), Job::Run { settings: true });
        assert_eq!(of(&["--quit"]), Job::Quit);
        assert_eq!(of(&["--uninstall"]), Job::Uninstall);
        assert_eq!(after(&["--after".into(), "12".into()]), Some(12));
        assert_eq!(after(&["--after".into()]), None);
    }

    #[test]
    fn it_starts_with_windows_only_when_the_user_says_so() {
        assert!(!config::parse(FIRST_CONFIG).unwrap().general.start_with_windows);
        assert!(!config::Config::default().general.start_with_windows);
    }
}
