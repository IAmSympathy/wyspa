//! What the island takes from rustyfiles: its look (`look.json`, see rustyfiles' docs/addons.md: theme, accent, font, text size, language,
//! HyperGlass), the pinned folders and the copies that run ([`crate::jobs`]); and the Files tab that shows them beside the drives. Not
//! PixelPerch's: this file is our own.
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
use crate::layout::RectF;
use crate::jobs::{self, Journal};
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
const GLYPH_COPY: char = '\u{E8C8}';
const GLYPH_PAUSED: char = '\u{E769}';

#[derive(Clone, Debug, Default, PartialEq)]
struct News {
    pins: Vec<Pin>,
    ops: Vec<Op>,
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

static NOW: Mutex<News> = Mutex::new(News { pins: Vec::new(), ops: Vec::new() });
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

fn op_of(j: &Journal) -> Op {
    let to = j.dest.file_name().map_or_else(|| j.dest.display().to_string(), |n| n.to_string_lossy().into_owned());
    Op { title: if j.moves { trf("Moving to {}", &[&to]) } else { trf("Copying to {}", &[&to]) }, percent: j.percent(), ..Op::default() }
}

const LOOK_EVERY: Duration = Duration::from_secs(1);
/// While a copy runs.
const LOOK_BUSY: Duration = Duration::from_millis(400);
const PINS_EVERY: Duration = Duration::from_secs(15);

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
        loop {
            let at = changed(look_path());
            if at != look_at {
                look_at = at;
                if read_look() {
                    send(AppEvent::Look);
                }
            }
            if let Some(h) = &home {
                jobs::look(&h.join("jobs"), &mut running);
            }
            let ops: Vec<Op> = running.values().filter(|j| j.shows()).map(op_of).collect();
            let busy = !running.is_empty();
            let new_pins = pins_at.is_none_or(|t| t.elapsed() >= PINS_EVERY).then(|| pins(home.as_deref()));
            if new_pins.is_some() {
                pins_at = Some(Instant::now());
                if let Some(exe) = crate::installed::newer() {
                    send(AppEvent::Newer(exe));
                }
            }
            let mut now = NOW.lock().unwrap_or_else(|p| p.into_inner());
            let news = News { pins: new_pins.unwrap_or_else(|| now.pins.clone()), ops };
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
    accent: Option<Rgba>,
    scroll: f32,
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn style(size: f32, weight: u16, color: Rgba) -> TextStyle {
    TextStyle { size, weight, color, ..TextStyle::default() }
}

/// Opens `path` in rustyfiles.
/// In rustyfiles where it is installed; else with whatever opens folders on this PC.
fn open(path: &Path) {
    let rustyfiles = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"rustyfiles\current\rustyfiles.exe")).filter(|p| p.is_file());
    if let Some(Err(e)) = rustyfiles.map(|exe| std::process::Command::new(exe).arg(path).spawn().map(drop)).or_else(|| {
        crate::controls::system::open(&path.to_string_lossy());
        None
    }) {
        log::debug(&format!("opening a folder failed: {e}"));
    }
}

impl FilesPanel {
    fn follow(&mut self, ctx: &Ctx) {
        let now = NOW.lock().unwrap_or_else(|p| p.into_inner());
        self.pins.clone_from(&now.pins);
        self.ops.clone_from(&now.ops);
        self.accent = Some(ctx.cfg.active_theme().accent);
    }

    fn running(&self) -> Option<&Op> {
        self.ops.iter().find(|o| !o.failed)
    }

    fn draw_op(&self, p: &mut Painter, r: RectF, o: &Op, more: usize) {
        let theme = p.theme.clone();
        p.card(r, RADIUS);
        let color = if o.failed { DANGER } else { theme.accent };
        p.icon(if o.paused { GLYPH_PAUSED } else { GLYPH_COPY }, RectF { x: r.x + 10.0, w: 16.0, h: r.h - 6.0, ..r }, 14.0, color);
        let state = match o.percent {
            _ if o.failed => String::new(),
            _ if o.paused => tr("Paused").to_string(),
            Some(v) => format!("{v}%"),
            None => String::new(),
        };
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
        p.text(tr("Folders"), RectF { h: HEAD - 4.0, ..r }, &style(12.0, 600, theme.subtext));
        let body = RectF { y: r.y + HEAD, h: r.h - HEAD, ..r };
        self.scroll = self.scroll.min(self.pins.len() as f32 * FOLDER_H - body.h).max(0.0);
        p.push_clip(body);
        for (i, pin) in self.pins.iter().enumerate() {
            let row = RectF { y: body.y + i as f32 * FOLDER_H - self.scroll, h: FOLDER_H, ..body };
            let (top, low) = (row.y.max(body.y), (row.y + row.h).min(body.y + body.h));
            if low <= top {
                continue;
            }
            p.icon(GLYPH_FOLDER, RectF { x: row.x + 6.0, w: 18.0, ..row }, 14.0, theme.accent);
            p.text(&pin.title, RectF { x: row.x + 32.0, w: row.w - 36.0, ..row }, &style(12.5, 400, theme.text));
            hits.push(HitRegion { rect: RectF { y: top, h: low - top, ..row }, action: Action::OpenFolder(pin.path.clone()), drag: false });
        }
        p.pop_clip();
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
        let Action::OpenFolder(path) = a else { return false };
        open(path);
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

    fn strip_indicator(&self) -> Option<StripIndicator> {
        self.running()?;
        Some(StripIndicator { glyph: GLYPH_COPY, color: self.accent? })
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
    fn a_look_may_lack_what_an_older_rustyfiles_does_not_write() {
        let old: Look = serde_json::from_str(LOOK).unwrap();
        assert!(old.text_percent.is_none() && old.language.is_empty() && old.glass.is_none());
        let new = LOOK.replace(r#""glass":null"#, r#""glass":{"frost":10,"tint":20,"refraction":30,"saturation":40,"surface":50},"text_percent":112,"language":"pl-PL","later":1"#);
        let new: Look = serde_json::from_str(&new).unwrap();
        assert_eq!((new.text_percent, new.glass.unwrap().saturation), (Some(112), 40.0));
    }
}
