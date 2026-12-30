//! What the island takes from rustyfiles: its look (`look.json`, see rustyfiles' docs/addons.md: theme, accent, font, text size, language,
//! HyperGlass), the pinned folders, the copies that run ([`crate::jobs`], [`crate::transfer`]) and the downloads ([`crate::downloads`]); and
//! the Files tab that shows them beside the drives and the files opened last ([`crate::recent`]). Not PixelPerch's: this file is our own.
//!
//! A thread looks once a second whether something changed. rustyfiles' own files are only read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;

use crate::config::{self, Backdrop, Rgba, Theme};
use crate::events::{AppEvent, EventSender};
use crate::i18n::{tr, trf};
use crate::ui::motion;
use crate::layout::RectF;
use crate::jobs::{self, Journal};
use crate::clipboard::dragout::{self, DragPayload};
use crate::downloads::{self, Download};
use crate::recent::{self, Recent};
use crate::transfer;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId, StripIndicator};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::confirm::DANGER;
use crate::ui::painter::{self, Align, Painter, TextStyle};
use crate::widgets::drives::{self, Drive};

const GAP: f32 = 6.0;
const HEAD: f32 = 20.0;
/// How much of the width the drives have.
const DRIVES_PART: f32 = 0.56;
const DRIVE_H: f32 = 38.0;
const FOLDER_H: f32 = 28.0;
const OP_H: f32 = 40.0;
/// Rustyfiles' own corner of a card.
const RADIUS: f32 = 8.0;
/// The glass under the island's text is never clearer than this.
const TINT_LEAST: u8 = 0x80;

const GLYPH_FOLDER: char = '\u{E8B7}';
const GLYPH_DRIVE: char = '\u{EDA2}';
const GLYPH_DOWN: char = '\u{E896}';
const GLYPH_COPY: char = '\u{E8C8}';
const GLYPH_PAUSED: char = '\u{E769}';

#[derive(Clone, Debug, Default, PartialEq)]
struct News {
    pins: Vec<Pin>,
    ops: Vec<Op>,
    recent: Vec<Recent>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Pin {
    title: String,
    path: PathBuf,
}

/// A file operation that runs, or one that failed and was not looked at.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Op {
    title: String,
    percent: Option<u32>,
    paused: bool,
    failed: bool,
    /// A download, and how fast it is.
    down: bool,
    detail: String,
}

/// The part of rustyfiles' `look.json` the notch follows.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Look {
    font: String,
    material: String,
    colors: Colors,
    #[serde(default)]
    text_percent: Option<u32>,
    #[serde(default)]
    language: String,
    #[serde(default)]
    glass: Option<Glass>,
}

/// HyperGlass' values, 0 to 100.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Glass {
    frost: f32,
    tint: f32,
    refraction: f32,
    saturation: f32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Colors {
    window: Rgba,
    text: Rgba,
    text_secondary: Rgba,
    accent: Rgba,
}

static NOW: Mutex<News> = Mutex::new(News { pins: Vec::new(), ops: Vec::new(), recent: Vec::new() });
/// The look in use.
static LOOK: Mutex<Option<Look>> = Mutex::new(None);
/// rustyfiles' text size, percent of the usual.
static TEXT: AtomicU32 = AtomicU32::new(100);
static SENDER: OnceLock<Mutex<EventSender>> = OnceLock::new();

/// Where the news goes once the notch has its window.
pub(crate) fn tell(tx: EventSender) {
    let _ = SENDER.set(Mutex::new(tx));
}

fn send(e: AppEvent) {
    if let Some(tx) = SENDER.get() {
        tx.lock().unwrap_or_else(|p| p.into_inner()).send(e);
    }
}

/// The island's colours for that look. Pure.
fn theme_of(l: &Look) -> Theme {
    let solid = l.material == "solid";
    let w = l.colors.window;
    Theme {
        backdrop: if solid { Backdrop::Solid } else { Backdrop::Glass },
        tint: Rgba(w.0, w.1, w.2, if solid { 0xFF } else { w.3.max(TINT_LEAST) }),
        text: l.colors.text,
        subtext: l.colors.text_secondary,
        accent: l.colors.accent,
    }
}

/// The theme of a look file, for the pictures (NP_LOOK).
#[cfg(test)]
pub(crate) fn theme_from(path: &std::ffi::OsStr) -> Theme {
    let look: Look = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    painter::set_font(&look.font);
    theme_of(&look)
}

/// How much larger the island is for rustyfiles' text size.
pub fn text_scale() -> f32 {
    TEXT.load(Ordering::Relaxed) as f32 / 100.0
}

/// Where `look.json` is: rustyfiles says it at the start; else two folders above this program's (`<add-ons>\\wyspa\\<version>`), else at the
/// usual place.
fn look_path() -> Option<PathBuf> {
    let said = std::env::var_os("RUSTYFILES_LOOK").map(PathBuf::from);
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.parent()?.parent()?.join("look.json")));
    let usual = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"rustyfiles-addons\look.json"));
    [said, beside, usual].into_iter().flatten().find(|p| p.is_file())
}

/// The program of another add-on of rustyfiles, when it is installed.
pub fn addon(id: &str) -> Option<PathBuf> {
    let usual = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("rustyfiles-addons"));
    let beside = look_path().and_then(|p| Some(p.parent()?.to_path_buf()));
    [beside, usual].into_iter().flatten().find_map(|d| crate::installed::program(&d.join(id)))
}

/// The program chosen in rustyfiles (Settings, Dock) to open as Task Manager.
pub fn chosen_task_manager() -> Option<PathBuf> {
    let settings = PathBuf::from(std::env::var_os("APPDATA")?).join(r"rustyfiles\settings.toml");
    task_manager_in(&std::fs::read_to_string(settings).ok()?).filter(|p| p.is_file())
}

fn task_manager_in(settings: &str) -> Option<PathBuf> {
    let t = settings.parse::<toml::Table>().ok()?;
    let path = PathBuf::from(t.get("dock_task_manager_program")?.as_str()?.trim());
    path.is_absolute().then_some(path)
}

/// Takes the look from its file; whether it is another one than before. A file that is not there or not understood changes nothing.
pub fn read_look() -> bool {
    let Some(text) = look_path().and_then(|p| std::fs::read_to_string(p).ok()) else { return false };
    let look: Look = match serde_json::from_str(&text) {
        Ok(l) => l,
        Err(e) => {
            log::debug(&format!("look.json not understood: {e}"));
            return false;
        }
    };
    let mut now = LOOK.lock().unwrap_or_else(|p| p.into_inner());
    if now.as_ref() == Some(&look) {
        return false;
    }
    painter::set_font(&look.font);
    config::set_rustyfiles_theme(theme_of(&look));
    TEXT.store(look.text_percent.unwrap_or(100).clamp(80, 150), Ordering::Relaxed);
    crate::i18n::set_rustyfiles_language(&look.language);
    let at = |v: f32| if v.is_finite() { v.clamp(0.0, 100.0) } else { 50.0 };
    rf_glass::set_look(look.glass.as_ref().map_or(rf_glass::LookParams::DEFAULT, |g| rf_glass::LookParams {
        frost: at(g.frost),
        tint: at(g.tint),
        refraction: at(g.refraction),
        saturation: at(g.saturation),
    }));
    *now = Some(look);
    true
}

/// The pinned folders of rustyfiles' settings; the usual ones of Windows when it has none of its own (or they are kept another way).
fn pins(rustyfiles: Option<&Path>) -> Vec<Pin> {
    let own = rustyfiles.and_then(|d| std::fs::read_to_string(d.join("settings.toml")).ok()).map(|t| pinned_in(&t)).unwrap_or_default();
    let paths = if own.is_empty() { usual_folders() } else { own };
    paths.into_iter().map(|path| Pin { title: shown_name(&path), path }).collect()
}

fn pinned_in(settings: &str) -> Vec<PathBuf> {
    let Ok(t) = settings.parse::<toml::Table>() else { return Vec::new() };
    let list = t.get("pinned").and_then(|p| p.as_array()).cloned().unwrap_or_default();
    // (an FTP address is not a folder of Windows)
    list.iter().filter_map(|p| p.as_str()).filter(|p| Path::new(p).is_absolute()).map(PathBuf::from).collect()
}

fn usual_folders() -> Vec<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos};
    [FOLDERID_Desktop, FOLDERID_Downloads, FOLDERID_Documents, FOLDERID_Pictures, FOLDERID_Music, FOLDERID_Videos].iter().filter_map(crate::setup::install::known).collect()
}

/// The name Explorer shows (in Windows' language); the last part of the path when it says none.
fn shown_name(path: &Path) -> String {
    use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_DISPLAYNAME, SHGetFileInfoW};
    let mut info = SHFILEINFOW::default();
    let got = unsafe { SHGetFileInfoW(&windows::core::HSTRING::from(path.as_os_str()), Default::default(), Some(&mut info), size_of::<SHFILEINFOW>() as u32, SHGFI_DISPLAYNAME) };
    let name = info.szDisplayName;
    let name = String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(0)]);
    if got != 0 && !name.is_empty() {
        return name;
    }
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// The last part of a path; a drive has none and is said whole.
fn short(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn copying(moves: bool, dest: &Path, percent: Option<u32>) -> Op {
    let to = short(dest);
    Op { title: if moves { trf("Moving to {}", &[&to]) } else { trf("Copying to {}", &[&to]) }, percent, ..Op::default() }
}

/// "3.4 MB/s"
fn speed_text(bytes: u64) -> String {
    let kb = bytes as f64 / 1024.0;
    if kb >= 1024.0 { format!("{:.1} MB/s", kb / 1024.0) } else { format!("{kb:.0} KB/s") }
}

fn downloading(d: &Download) -> Op {
    let left = d.left().map(|s| crate::widgets::timer::left_text(s * 1000));
    let detail = match left {
        Some(t) => format!("{} · {t}", speed_text(d.speed)),
        None => String::new(),
    };
    Op { title: d.name.clone(), percent: d.percent(), down: true, detail, ..Op::default() }
}

/// The island says that a copy is over; a click opens the folder.
fn copied(moves: bool, dest: PathBuf, what: Option<String>) -> AppEvent {
    let to = short(&dest);
    let title = if moves { trf("Moved to {}", &[&to]) } else { trf("Copied to {}", &[&to]) };
    AppEvent::Done { title, detail: what.unwrap_or_else(|| dest.display().to_string()), path: dest }
}

/// Files dropped on a folder the island shows.
pub(crate) fn drop_into(files: &[String], dest: PathBuf, moves: bool, tx: &EventSender) {
    let tx = tx.clone();
    transfer::start(files, dest, moves, move |e| {
        let what = if let [name] = &e.names[..] { Some(name.clone()) } else { None };
        tx.send(copied(e.moves, e.dest, what));
    });
}

/// Where files dragged over the island can be dropped: the pinned folders, then the drives.
pub(crate) fn places(most: usize) -> Vec<(char, String, PathBuf)> {
    let drives = drives::read();
    let now = NOW.lock().unwrap_or_else(|p| p.into_inner());
    // (some room is left for the drives)
    let folders = most.saturating_sub(drives.len()).max(most / 2);
    let pins = now.pins.iter().take(folders).map(|p| (GLYPH_FOLDER, p.title.clone(), p.path.clone()));
    let drives = drives.iter().map(|d| (GLYPH_DRIVE, format!("{}:", d.letter), PathBuf::from(format!("{}:\\", d.letter))));
    pins.chain(drives).take(most).collect()
}

/// Shows what a finished copy or download left: a folder is opened, a file shown in its folder.
pub(crate) fn show(path: &Path) {
    if path.is_dir() {
        open(path);
    } else if !rustyfiles(&["--select".as_ref(), path.as_os_str()]) {
        crate::search::shell::show_in_folder(&path.to_string_lossy());
    }
}

const LOOK_EVERY: Duration = Duration::from_secs(1);
/// While a copy runs.
const LOOK_BUSY: Duration = Duration::from_millis(400);
const PINS_EVERY: Duration = Duration::from_secs(15);
/// HyperDownload is asked so often while nothing comes down.
const DOWNS_EVERY: Duration = Duration::from_secs(3);

/// Follows rustyfiles from now on, on a thread of its own.
pub fn watch(tx: EventSender) {
    tell(tx);
    crate::net::spawn("rustyfiles", || {
        // (the folders' names come from the shell)
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
        let home = std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("rustyfiles"));
        let changed = |p: Option<PathBuf>| -> Option<SystemTime> { std::fs::metadata(p?).ok()?.modified().ok() };
        let (mut look_at, mut pins_at) = (None, None::<Instant>);
        let mut running: HashMap<PathBuf, Journal> = HashMap::new();
        let (recent_from, mut links) = (recent::folder(), recent::Known::default());
        let (down_from, mut downs, mut downs_at) = (downloads::folder(), downloads::Known::default(), None::<Instant>);
        loop {
            let at = changed(look_path());
            if at != look_at {
                look_at = at;
                if read_look() {
                    send(AppEvent::Look);
                }
            }
            if let Some(h) = &home {
                for j in jobs::look(&h.join("jobs"), &mut running) {
                    send(copied(j.moves, j.dest, None));
                }
            }
            if let Some(d) = &down_from
                && downs_at.is_none_or(|t| t.elapsed() >= if downs.running().next().is_some() { LOOK_EVERY } else { DOWNS_EVERY })
            {
                downs_at = Some(Instant::now());
                for d in downloads::look(d, &mut downs) {
                    send(AppEvent::Done { title: tr("Downloaded").into(), detail: d.name, path: d.path });
                }
            }
            let own = transfer::running();
            let mut ops: Vec<Op> = running.values().filter(|j| j.shows()).map(|j| copying(j.moves, &j.dest, j.percent())).collect();
            ops.extend(own.iter().map(|t| copying(t.moves, &t.dest, t.percent)));
            // (they come from a map, in any order)
            let mut down: Vec<Op> = downs.running().map(downloading).collect();
            down.sort_by(|a, b| b.percent.cmp(&a.percent).then_with(|| a.title.cmp(&b.title)));
            ops.extend(down);
            let busy = !running.is_empty() || !own.is_empty();
            let new_pins = pins_at.is_none_or(|t| t.elapsed() >= PINS_EVERY).then(|| {
                (pins(home.as_deref()), recent_from.as_deref().map(|f| recent::read(f, &mut links)).unwrap_or_default())
            });
            if new_pins.is_some() {
                pins_at = Some(Instant::now());
                if let Some(exe) = crate::installed::newer() {
                    send(AppEvent::Newer(exe));
                }
            }
            let mut now = NOW.lock().unwrap_or_else(|p| p.into_inner());
            let (pins, recent) = new_pins.unwrap_or_else(|| (now.pins.clone(), now.recent.clone()));
            let news = News { pins, ops, recent };
            let other = *now != news;
            *now = news;
            drop(now);
            if other {
                send(AppEvent::Files);
            }
            std::thread::sleep(if busy { LOOK_BUSY } else { LOOK_EVERY });
        }
    });
}

#[derive(Default)]
pub(crate) struct FilesPanel {
    drives: Vec<Drive>,
    pins: Vec<Pin>,
    ops: Vec<Op>,
    recent: Vec<Recent>,
    /// The files opened last instead of the folders.
    show_recent: bool,
    accent: Option<Rgba>,
    scroll: f32,
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn style(size: f32, weight: u16, color: Rgba) -> TextStyle {
    TextStyle { size, weight, color, ..TextStyle::default() }
}

/// Starts rustyfiles with `args`; false: it is not installed here.
fn rustyfiles(args: &[&std::ffi::OsStr]) -> bool {
    let exe = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"rustyfiles\current\rustyfiles.exe")).filter(|p| p.is_file());
    let Some(exe) = exe else { return false };
    std::process::Command::new(exe).args(args).spawn().inspect_err(|e| log::debug(&format!("rustyfiles did not start: {e}"))).is_ok()
}

/// Opens a folder in rustyfiles where it is installed; else with whatever opens folders on this PC.
fn open(path: &Path) {
    if !rustyfiles(&[path.as_os_str()]) {
        crate::controls::system::open(&path.to_string_lossy());
    }
}

impl FilesPanel {
    fn follow(&mut self, ctx: &Ctx) {
        let now = NOW.lock().unwrap_or_else(|p| p.into_inner());
        self.pins.clone_from(&now.pins);
        self.ops.clone_from(&now.ops);
        self.recent.clone_from(&now.recent);
        self.accent = Some(ctx.cfg.active_theme().accent);
    }

    fn running(&self) -> Option<&Op> {
        self.ops.iter().find(|o| !o.failed)
    }

    fn draw_op(&self, p: &mut Painter, r: RectF, o: &Op, more: usize) {
        let theme = p.theme.clone();
        p.card(r, RADIUS);
        let color = if o.failed { DANGER } else { theme.accent };
        p.icon(if o.paused { GLYPH_PAUSED } else if o.down { GLYPH_DOWN } else { GLYPH_COPY }, RectF { x: r.x + 10.0, w: 16.0, h: r.h - 6.0, ..r }, 14.0, color);
        let state = match o.percent {
            _ if o.failed => String::new(),
            _ if o.paused => tr("Paused").to_string(),
            Some(v) => format!("{v}%"),
            None => String::new(),
        };
        let state = if o.detail.is_empty() { state } else { format!("{} · {state}", o.detail) };
        let state = if more > 0 { format!("{state}  +{more}") } else { state };
        let line = RectF { x: r.x + 36.0, y: r.y + 7.0, w: r.w - 48.0, h: 18.0 };
        let right = TextStyle { align: Align::Right, ..style(12.0, 600, theme.text) };
        let sw = p.text_width(&state, &right).ceil() + 8.0;
        p.text(&o.title, RectF { w: line.w - sw, ..line }, &style(12.0, 400, theme.text));
        p.text(&state, line, &right);
        if !o.failed {
            p.progress(RectF { x: line.x, y: r.y + r.h - 10.0, w: line.w, h: 3.0 }, o.percent.unwrap_or(0) as f32 / 100.0, color);
        }
    }

    fn draw_drives(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.text(tr("Drives"), RectF { h: HEAD - 4.0, ..r }, &style(12.0, 600, theme.subtext));
        let body = RectF { y: r.y + HEAD, h: r.h - HEAD, ..r };
        let w = (body.w - GAP) / 2.0;
        let rows = self.drives.len().div_ceil(2).max(1) as f32;
        let h = ((body.h + GAP) / rows - GAP).min(DRIVE_H);
        for (i, d) in self.drives.iter().enumerate() {
            let c = RectF { x: body.x + (i % 2) as f32 * (w + GAP), y: body.y + (i / 2) as f32 * (h + GAP), w, h };
            p.card(c, RADIUS);
            let line = RectF { x: c.x + 10.0, y: c.y + (h - 24.0) / 2.0, w: w - 20.0, h: 16.0 };
            p.text(&format!("{}:", d.letter), line, &style(12.0, 600, theme.text));
            p.text(&trf("{} free", &[&d.free]), line, &TextStyle { align: Align::Right, ..style(11.0, 400, theme.subtext) });
            p.progress(RectF { y: line.y + 20.0, h: 3.0, ..line }, d.value, theme.accent);
            hits.push(HitRegion { rect: c, action: Action::OpenFolder(PathBuf::from(format!("{}:\\", d.letter))), drag: false });
        }
    }

    fn draw_folders(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        // Windows may keep none: then there is nothing to choose.
        let recent = self.show_recent && !self.recent.is_empty();
        let mut x = r.x;
        for (label, on, shows) in [(tr("Folders"), !recent, false), (tr("Recent"), recent, true)] {
            if shows && self.recent.is_empty() {
                break;
            }
            let st = style(12.0, 600, if on && !self.recent.is_empty() { theme.text } else { theme.subtext });
            let w = p.text_width(label, &st).ceil() + 1.0;
            let head = RectF { x, w: w.min(r.x + r.w - x), h: HEAD - 4.0, ..r };
            p.text(label, head, &st);
            if on && !self.recent.is_empty() {
                p.round_rect(RectF { y: head.y + head.h - 1.0, h: 2.0, ..head }, 1.0, theme.accent);
            }
            hits.push(HitRegion { rect: RectF { x: x - 4.0, w: w + 8.0, ..head }, action: Action::ShowRecent(shows), drag: false });
            x += w + 14.0;
        }
        let body = RectF { y: r.y + HEAD, h: r.h - HEAD, ..r };
        let (new, old) = motion::drop_in("files", i64::from(recent), body, motion::now());
        p.push_clip(body);
        if let Some((was, at)) = old {
            self.draw_rows(p, was == 1, body, at, &mut Vec::new());
        }
        self.draw_rows(p, recent, body, new, hits);
        p.pop_clip();
    }

    /// The folders' or the recent files' rows in `at`; `body` is where they are seen.
    fn draw_rows(&mut self, p: &mut Painter, recent: bool, body: RectF, at: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let rows: Vec<(char, String, Action)> = if recent {
            self.recent.iter().map(|f| (recent::glyph(&f.path), f.name.clone(), Action::OpenFile(f.path.clone()))).collect()
        } else {
            self.pins.iter().map(|f| (GLYPH_FOLDER, f.title.clone(), Action::OpenFolder(f.path.clone()))).collect()
        };
        self.scroll = self.scroll.min(rows.len() as f32 * FOLDER_H - body.h).max(0.0);
        for (i, (glyph, title, action)) in rows.into_iter().enumerate() {
            let row = RectF { y: at.y + i as f32 * FOLDER_H - self.scroll, h: FOLDER_H, ..at };
            let (top, low) = (row.y.max(body.y), (row.y + row.h).min(body.y + body.h));
            if low <= top {
                continue;
            }
            p.icon(glyph, RectF { x: row.x + 6.0, w: 18.0, ..row }, 14.0, theme.accent);
            p.text(&title, RectF { x: row.x + 32.0, w: row.w - 36.0, ..row }, &style(12.5, 400, theme.text));
            hits.push(HitRegion { rect: RectF { y: top, h: low - top, ..row }, action, drag: false });
        }
    }
}

impl Panel for FilesPanel {
    fn id(&self) -> PanelId {
        PanelId::Files
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.follow(ctx);
        self.drives = drives::read();
        self.scroll = 0.0;
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {}

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let mut area = area;
        // What runs comes before what failed.
        if let Some(o) = self.running().or_else(|| self.ops.first()) {
            self.draw_op(p, RectF { h: OP_H, ..area }, o, self.ops.len() - 1);
            area = RectF { y: area.y + OP_H + 8.0, h: area.h - OP_H - 8.0, ..area };
        }
        let w = area.w * DRIVES_PART;
        self.draw_drives(p, RectF { w, ..area }, hits);
        self.draw_folders(p, RectF { x: area.x + w + 14.0, w: area.w - w - 14.0, ..area }, hits);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        match a {
            Action::OpenFolder(path) => open(path),
            Action::OpenFile(path) => crate::controls::system::open(&path.to_string_lossy()),
            Action::DragFile(path) => {
                // Always a copy: the file stays where it was.
                if let Err(e) = dragout::drag(DragPayload::Files(&[path.to_string_lossy().into_owned()]), windows::Win32::System::Ole::DROPEFFECT_COPY) {
                    log::debug(&format!("dragging a recent file failed: {}", e.code()));
                }
                return true;
            }
            Action::ShowRecent(on) => {
                self.show_recent = *on;
                self.scroll = 0.0;
                return true;
            }
            _ => return false,
        }
        ctx.tx.send(AppEvent::CloseIsland);
        false
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        if !matches!(e, AppEvent::Files) {
            return false;
        }
        self.follow(ctx);
        true
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.scroll = (self.scroll - delta as f32 / 120.0 * FOLDER_H).max(0.0);
        true
    }

    /// The closed island says how far a copy is.
    fn countdown(&self) -> Option<String> {
        self.running()?.percent.map(|v| format!("{v}%"))
    }

    fn progress(&self) -> Option<f32> {
        self.running()?.percent.map(|v| v as f32 / 100.0)
    }

    fn strip_indicator(&self) -> Option<StripIndicator> {
        self.running()?;
        let glyph = if self.running()?.down { GLYPH_DOWN } else { GLYPH_COPY };
        Some(StripIndicator { glyph, color: self.accent? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOK: &str = r##"{"version":1,"theme":"dark","font":"Segoe UI","material":"glass","glass":null,"colors":{"window":"#20202066","card":"#2C2C2C","text":"#FFFFFFF0","text_secondary":"#FFFFFFB3","accent":"#0067C0"}}"##;

    #[test]
    fn the_island_takes_rustyfiles_colours() {
        let l: Look = serde_json::from_str(LOOK).unwrap();
        let t = theme_of(&l);
        assert_eq!((t.backdrop, t.accent, t.tint), (Backdrop::Glass, Rgba(0, 0x67, 0xC0, 0xFF), Rgba(0x20, 0x20, 0x20, TINT_LEAST)));
        let t = theme_of(&Look { material: "solid".into(), ..l });
        assert_eq!((t.backdrop, t.tint.3), (Backdrop::Solid, 0xFF));
    }

    #[test]
    fn picture_files() {
        let pin = |t: &str| Pin { title: t.into(), path: t.into() };
        let drive = |letter, free: &str, value| Drive { letter, free: free.into(), value };
        let mut panel = FilesPanel {
            drives: vec![drive('C', "120 GB", 0.85), drive('D', "310 GB", 0.7), drive('E', "90 GB", 0.9), drive('F', "1.2 TB", 0.4), drive('G', "800 GB", 0.6), drive('H', "60 GB", 0.3), drive('I', "12 GB", 0.2)],
            pins: ["Desktop", "Downloads", "Documents", "Pictures", "Music", "Videos"].map(pin).to_vec(),
            ..FilesPanel::default()
        };
        let mut hits = 0;
        painter::shot::tab(PanelId::Files, |p, area, h| {
            panel.draw(p, area, h);
            hits = h.len();
        });
        panel.ops = vec![Op { title: "Copying 12 items to Backup".into(), percent: Some(45), ..Op::default() }];
        painter::shot::tab_as("tab-files-copying", PanelId::Files, |p, area, h| panel.draw(p, area, h));
        assert!(hits > 13);
        let down = Download { name: "Ubuntu 26.04 desktop.iso".into(), total: 6 << 30, done: 4 << 30, speed: 38 << 20, ..Download::default() };
        panel.ops = vec![downloading(&down)];
        assert_eq!((panel.countdown().as_deref(), panel.ops[0].detail.as_str()), (Some("66%"), "38.0 MB/s · 0:54"));
        panel.recent = ["Holiday photo.jpg", "Report 2026.docx", "Trip plan.pdf", "Song.mp3", "Clip.mp4", "Backup.zip"].map(|n| Recent { name: n.into(), path: format!("D:\\{n}").into() }).to_vec();
        panel.show_recent = true;
        let mut files = 0;
        painter::shot::tab_as("tab-files-recent", PanelId::Files, |p, area, h| {
            panel.draw(p, area, h);
            files = h.iter().filter(|h| crate::ui::hit::drag_out(&h.action).is_some()).count();
        });
        assert!(files >= 4, "each can be dragged out");
        // Windows keeps none any more: the folders are back.
        panel.recent.clear();
        painter::shot::tab_as("tab-files-none", PanelId::Files, |p, area, h| {
            panel.draw(p, area, h);
            assert!(h.iter().all(|h| !matches!(h.action, Action::OpenFile(_) | Action::ShowRecent(true))));
        });
    }

    #[test]
    fn what_is_done_says_where_and_leads_there() {
        let AppEvent::Done { title, detail, path } = copied(false, "D:\\Backup".into(), None) else { panic!() };
        assert_eq!((title.as_str(), detail.as_str(), path), ("Copied to Backup", "D:\\Backup", PathBuf::from("D:\\Backup")));
        let AppEvent::Done { title, detail, .. } = copied(true, "E:\\".into(), Some("a.txt".into())) else { panic!() };
        assert_eq!((title.as_str(), detail.as_str()), ("Moved to E:\\", "a.txt"));
        assert_eq!((speed_text(2048).as_str(), speed_text(3 << 20).as_str()), ("2 KB/s", "3.0 MB/s"));
    }

    #[test]
    fn pins_come_from_the_settings_and_an_unknown_layout_gives_none() {
        let t = "theme = \"dark\"\npinned = ['C:\\Work', 'ftp://host/x', 'D:\\']\n";
        assert_eq!(pinned_in(t), [PathBuf::from("C:\\Work"), PathBuf::from("D:\\")]);
        for t in ["", "pinned = 3", "pinned = [{ a = 1 }]", "= broken"] {
            assert!(pinned_in(t).is_empty(), "{t}");
        }
        assert!(!usual_folders().is_empty());
    }

    #[test]
    fn the_task_manager_chosen_in_rustyfiles_is_a_full_path_or_none() {
        let of = |v: &str| task_manager_in(&format!("dock_task_manager_program = {v}\n"));
        assert_eq!(of(r"'C:\Tools\procexp64.exe'"), Some(PathBuf::from(r"C:\Tools\procexp64.exe")));
        for v in ["''", "'procexp64.exe'", "3"] {
            assert_eq!(of(v), None, "{v}");
        }
        assert_eq!(task_manager_in("theme = 'dark'"), None);
    }

    #[test]
    fn a_look_may_lack_what_an_older_rustyfiles_does_not_write() {
        let old: Look = serde_json::from_str(LOOK).unwrap();
        assert!(old.text_percent.is_none() && old.language.is_empty() && old.glass.is_none());
        let new = LOOK.replace(r#""glass":null"#, r#""glass":{"frost":10,"tint":20,"refraction":30,"saturation":40,"surface":50},"text_percent":112,"language":"pl-PL","later":1"#);
        let new: Look = serde_json::from_str(&new).unwrap();
        assert_eq!((new.text_percent, new.glass.unwrap().saturation), (Some(112), 40.0));
    }
}
