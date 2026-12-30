//! App: owns config, devices, the island visual, panels and the tray; reacts
//! to window messages and `AppEvent`s on the UI thread.
//!
//! The closed island (collapsed pill or slim line) is click-through: a 100 ms
//! poll watches the cursor and opens the island after it rests there for
//! `hover_delay_ms`. The open island takes mouse input normally.

use std::sync::mpsc::Receiver;
use std::time::Instant;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_LWIN};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HWND_TOPMOST, KillTimer, PostMessageW, RegisterWindowMessageW, SW_HIDE, SW_SHOWNOACTIVATE,
    SPI_SETDESKWALLPAPER, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowPos, ShowWindow, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_SETTINGCHANGE, WM_LBUTTONDOWN,
    WM_LBUTTONUP,
    WM_CHAR, WM_CLIPBOARDUPDATE, WM_CLOSE, WM_HOTKEY, WM_KEYDOWN, WM_MOUSEMOVE, WM_SYSCHAR, WM_SYSKEYUP, WM_MOUSEWHEEL, WM_MOUSEHWHEEL, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER,
};
use windows::core::{HSTRING, Result, w};

use crate::i18n::{tr, trf};
use crate::config::{self, Config, ConfigHolder, Dodge, FollowMode};
use crate::events::{
    AppEvent, EventSender, WM_APP_ANIM_DONE, WM_APP_EVENT, WM_APP_FOREGROUND, WM_APP_FRAME, WM_APP_GLASS, WM_APP_LEVELS, WM_APP_OPEN_KEY, WM_APP_PICKER, WM_APP_PREVIEW, WM_APP_PULL, WM_APP_QUIT, WM_APP_SHOW, WM_APP_TRAY, WM_APP_TWINS,
};
use crate::layout::{RectF, RectI, SizeClass, corner_radius, frame_rect, island_rect, island_size_dip, pull_range, pulled};
use crate::log;
use crate::monitors::{self, MonitorInfo};

use crate::music::ears::Ears;
use crate::music::panel::MusicPanel;
use crate::panels::{Ctx, Panel, PanelId, panel_order};
use crate::notifications::activate;
use crate::notifications::controls::{self, Ctl};
use crate::notifications::panel::NotifAction;
use crate::popups::lock_keys::LockKeys;
use crate::popups::sources::{self, AudioWatch, BluetoothWatch};
use crate::popups::volume_keys::{self, VolumeKeys};
use crate::setup::identity::Outcome;
use crate::popups::{self as popup, PopupKind, PopupQueue};
use crate::preview::{Preview, Signal};
use crate::presence::{HoverDwell, Presence, catch_zone, hover_zone, poll_every, presence, rest_size, seen};
use crate::render::device::RenderDevice;
use crate::render::frames::FrameClock;
use crate::render::island::IslandVisual;
use crate::search::panel::SearchAction;
use crate::taskbar::{self, clock};
use crate::tools::{self, News, capture, picker::{self, Picked, Picker}};
use crate::ui::motion;
use crate::ui::field::Keyboard;
use crate::ui::hit::{Action, HitRegion, cursor_of, drag_action, drag_out, hit_test};
use crate::ui::cursor::{self, Cursor};
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on, draw_top};
use crate::ui::tabs::{TAB_ROW_END, TAB_ROW_HEIGHT, TabSlide, TabWheel, draw_tabs, step_tab};
use crate::ui::touch::{self, Lift, TouchDrag};
use crate::update::{self, Status};
use crate::window::tray::{Tray, TrayCommand};
use crate::window::handle::Handle;
use crate::window::twin::Twin;
use crate::window::hotkeys::{Hotkeys, JOBS, Job, Refused};
use crate::window::openkey::OpenKey;
use crate::window::{foreground, overlay};

const TIMER_COLLAPSE: usize = 1;
const TIMER_POLL: usize = 2;
const TIMER_POPUP: usize = 3;
/// Twice a second while the open panel shows something that moves (seek bar, lyrics).
const TIMER_TICK: usize = 4;
/// Waits after a clipboard change before reading it, so the copying app
/// can finish writing (reading at once makes its write fail).
const TIMER_CLIP: usize = 5;
const CLIP_SETTLE_MS: u32 = 150;
/// A popup being used stays this long after.
const IN_USE_MS: u64 = 2500;
/// Where a popup's buttons begin, under its two lines (DIP).
const CHOICES_TOP: f32 = 56.0;
/// Windows' volume popup can come a little after ours.
const OSD_AWAY_MS: u64 = 2500;
/// The idle island's clock moves on.
const TIMER_IDLE: usize = 6;
/// Now and then, with "Change every day" on: is there a new wallpaper?
const TIMER_DAILY: usize = 7;
/// The file preview follows the selection.
const TIMER_PREVIEW: usize = 8;
/// The island closes before a screenshot asked for in it.
const TIMER_SHOT: usize = 9;
const SHOT_WAIT_MS: u32 = 450;
const GLYPH_UPDATE: char = '\u{E896}';
const GLYPH_BELL_OFF: char = '\u{E7ED}';
/// Windows have settled after another one came to the front.
const TIMER_SETTLE: usize = 11;
const SETTLE_MS: u32 = 400;
/// A browser can finish going fullscreen late: look again a few times after
/// each window event, then rest.
const TIMER_RECHECK: usize = 12;
const RECHECK_MS: u32 = 500;
const RECHECK_LOOKS: u32 = 6;
/// Asks again for keys another program had.
const TIMER_KEYS: usize = 10;
/// A second look at the work area: Windows can finish moving it a little later.
const TIMER_AREA: usize = 13;
/// The closed island's content comes as soon as the old one has faded, not when the shape has settled.
const TIMER_BACK: usize = 14;
/// With `always_hide`: the island has closed, as far as one can see.
const TIMER_GONE: usize = 15;
const AREA_AGAIN_MS: u32 = 400;
/// Room between a bar along the top and the island below it (DIP): more
/// than a dock grows under the pointer.
const BAR_CLEAR_DIP: f32 = 6.0;
/// How far below such a bar the closed island catches the pointer (DIP).
const BAR_CATCH_DIP: f32 = 30.0;
const DAILY_MS: u32 = 30 * 60_000;
/// The idle island while a timer runs.
const COUNTDOWN_MS: u32 = 1000;
/// The idle island's text (DIP), and the gap between time and day.
const IDLE_TEXT: f32 = 12.5;
const IDLE_GAP: f32 = 8.0;
/// Room kept at each end of the closed clock.
const IDLE_PAD: f32 = 8.0;
/// The clock gets this much smaller at most before the day is left out.
const IDLE_MIN_SCALE: f32 = 0.82;
/// Pointer travel (DIP) with the button down that turns a click into a drag.
const DRAG_START_DIP: f32 = 6.0;
/// Live activity on the closed island: art at the left, bars at the right (DIP).
const LIVE_ART: f32 = 22.0;
const LIVE_BARS_W: f32 = 25.0;
const LIVE_BARS_H: f32 = 14.0;
const LIVE_PAD: f32 = 7.0;
/// Before the cover: how far the song is, as a ring.
const LIVE_RING: f32 = 18.0;
const RING_GAP: f32 = 7.0;
/// The tab last open.
const TAB_FILE: &str = "tab.json";
/// The lines sung now, where they go, and how wide they are.
use crate::render::verses::Lyrics;
/// Whether it is pushed up behind the screen's edge.
const PUSHED_FILE: &str = "pushed.json";
/// The open island's grip at the bottom (DIP), and the height around it that takes hold.
const GRIP: (f32, f32) = (40.0, 4.0);
const GRIP_H: f32 = 14.0;
/// Pushed up this far (DIP), or to the screen's edge, it goes.
const PUSH_DIP: f32 = 45.0;
/// While the island is open, those on the other screens are drawn this often at most.
const TWINS_REST_MS: u64 = 500;
/// The line of what runs keeps clear of the round corners.
const LINE_PAD: f32 = 14.0;
const WM_INPUT: u32 = 0x00FF;
const WM_POWERBROADCAST: u32 = 0x0218;
/// While hidden for a fullscreen app: looks this often whether it still is one.
const HIDDEN_LOOK_MS: u64 = 1000;
/// From Win32_UI_Controls; defined here to avoid pulling in that whole feature.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// One wheel notch: a finger's swipe turns the tabs by this much.
const WHEEL_NOTCH: i32 = 120;
/// Content fades: out fast when closing, in once the shape has mostly grown.
const FADE_OUT_MS: i64 = 100;
const FADE_IN_MS: i64 = 190;
const FADE_IN_DELAY_MS: i64 = 80;
/// How far to the side a tab's panel comes in from (DIP).
const PAGE_SLIDE: f32 = 28.0;

/// Where on the screen the open island was taken hold of (y), and its height then (DIP) when that was by its grip.
#[derive(Clone, Copy)]
struct Grab {
    from: i32,
    grip: Option<f32>,
}

/// The open island's height for now (DIP), and the height its window has room for: all it could get while it is pulled, so that the
/// window stands still meanwhile.
#[derive(Clone, Copy)]
struct Stretch {
    h: f32,
    room: f32,
}

pub struct App {
    pub cfg: ConfigHolder,
    config_text: String,
    tx: EventSender,
    rx: Receiver<AppEvent>,
    dev: RenderDevice,
    visual: IslandVisual,
    /// The song's colour as last seen on its cover, and when (ms).
    song_colour: Option<(crate::config::Rgba, u64)>,
    /// The music's colour the island is tinted with, while it plays.
    tinted: Option<crate::config::Rgba>,
    /// Whether the island is solid now (see `solid_closed`).
    solid_now: bool,
    text: TextCache,
    monitor: MonitorInfo,
    monitor_count: usize,
    size: SizeClass,
    presence: Presence,
    dwell: HoverDwell,
    /// Where the window currently is (physical px).
    window_rect: RectI,
    /// Where the island is heading (physical px).
    target_rect: RectI,
    /// Where the island may sit: the screen less any bar along its top.
    area: RectI,
    /// The strip Windows keeps free for the island, when it does (#28).
    reserved: Option<RectI>,
    paused: bool,
    /// Whether the window is on the screen now. Nothing is drawn while it isn't.
    shown: bool,
    polling: u32,
    hidden_look: u64,
    tracking_leave: bool,
    collapse_pending: bool,
    panels: Vec<Box<dyn Panel>>,
    active: usize,
    hits: Vec<HitRegion>,
    /// The seek bar being dragged (DIP rect), while the button is down.
    /// A slider or seek bar being dragged: its rect and its action.
    dragging: Option<(RectF, Action)>,
    /// Looks left before the re-check timer stops.
    recheck_looks: u32,
    /// A tab pressed in the top row: which, where, and whether it has moved.
    tab_drag: Option<(PanelId, f32, bool)>,
    /// Something that can be dragged out is pressed (DIP point): moving
    /// 6 DIP does this.
    press: Option<(f32, f32, Action)>,
    /// The wheel over the tabs (or sideways) going from tab to tab.
    tab_wheel: TabWheel,
    tab_slide: TabSlide,
    /// Runs while the row of tabs moves.
    frames: Option<FrameClock>,
    /// Runs while something on the island slides.
    sliding: Option<FrameClock>,
    /// A finger on the open island, from touch-down to lift.
    touch: Option<TouchDrag>,
    /// The active panel follows the pointer until the button is up.
    pressed_in: bool,
    /// The first half of a character that comes in two.
    half_char: Option<u16>,
    popups: PopupQueue,
    /// Which popup was drawn last, and how many there have been in its place:
    /// each new one slides down over the last.
    popup_drawn: (u64, i64),
    /// What is taken off a list once its rows have slid away: the panel, the
    /// action and when.
    going: Option<(usize, Action, u64)>,
    /// Popups that wait until the island can show them.
    waiting: Vec<PopupKind>,
    audio: Option<AudioWatch>,
    bluetooth: Option<BluetoothWatch>,
    /// Holds the volume keys so only the notch shows the volume popup.
    volume_keys: Option<VolumeKeys>,
    /// Opened from the dock: stays open until this tick (ms) or until the
    /// pointer arrives, as it starts far from the island.
    held_until: Option<u64>,
    brightness: Option<windows::Win32::System::Power::HPOWERNOTIFY>,
    /// The first brightness broadcast after registering is the current value.
    brightness_primed: bool,
    lock_keys: Option<LockKeys>,
    /// Counts towards the health reminders.
    health: crate::health::watch::Watch,
    hotkeys: Hotkeys,
    refused: Refused,
    open_key: Option<OpenKey>,
    /// Opened with its key: it stays until it is used, and over a fullscreen app until it has closed again.
    called: bool,
    /// The keyboard while it is open that way.
    keyboard: Keyboard,
    preview: Option<Preview>,
    picker: Option<Picker>,
    /// The screenshot waiting for the island to close is of the whole screen.
    shot_whole: bool,
    /// The wallpaper section a new picture comes from every day.
    daily_from: Option<crate::wallpaper::sources::Section>,
    /// Where to be again after a notification opened its own tab.
    back_to: Option<PanelId>,
    /// The tab last written down.
    kept_tab: Option<PanelId>,
    ears: Option<Ears>,
    /// The closed islands on the other screens, one for each (also for this one, out of sight), and when they were last drawn.
    twins: Vec<Twin>,
    twins_drawn: u64,
    /// Pushed up behind the screen's edge: only a thin line, which the pointer passes over, until it is pulled back.
    pushed: bool,
    handle: Option<Handle>,
    /// The open island is held by the pointer.
    grab: Option<Grab>,
    /// Pulled by its grip to another height than the one set, until it closes.
    stretch: Option<Stretch>,
    /// What the island shows of the lyrics, as it was last drawn.
    lyrics: Option<Lyrics>,
    tray: Tray,
    taskbar_created: u32,
    /// Single-instance mutex; released early on Restart.
    mutex: HANDLE,
}

/// The counts on the tabs' icons.
fn badges(panels: &[Box<dyn Panel>]) -> Vec<(PanelId, usize)> {
    panels.iter().filter(|p| p.badge() > 0).map(|p| (p.id(), p.badge())).collect()
}

/// The row of tabs, with the update button when there is one; returns the panel's area.
fn draw_row(p: &mut Painter, full: RectF, order: &[PanelId], active: PanelId, open: Option<Vec<f32>>, badges: &[(PanelId, usize)], hits: &mut Vec<HitRegion>) -> RectF {
    draw_tabs(p, full, order, active, open, matches!(update::status(), Status::Ready(_)), badges, hits)
}

/// Corner radius (px), whether the top is flush with the screen edge, and
/// shoulder width (px) for a state.
/// Whether an event that changed the panels needs the island redrawn. The slim
/// line only shows the music colour, so it redraws just when that changes.
fn needs_redraw(size: SizeClass, changed: bool, before: Option<crate::config::Rgba>, after: Option<crate::config::Rgba>) -> bool {
    changed && (size != SizeClass::Slim || before != after)
}

fn shape_of(island: &crate::config::IslandCfg, size: SizeClass, scale: f32) -> (f32, Option<crate::render::shoulder::Edge>, f32) {
    let hang = island.shape == crate::config::Shape::Hanging || size == SizeClass::Slim;
    let edge = hang.then_some(crate::render::shoulder::Edge::Top);
    // HyperGlass is a rounded rectangle: without PixelPerch's concave shoulders.
    let shoulder = if crate::EMBEDDED { 0.0 } else { crate::layout::shoulder_dip(island, size) * scale };
    (corner_radius(island, size, scale), edge, shoulder)
}

/// The song's cover, after the ring.
fn live_cover(full: RectF) -> RectF {
    RectF { x: full.x + LIVE_PAD + 2.0 + LIVE_RING + RING_GAP, y: full.y + (full.h - LIVE_ART) / 2.0, w: LIVE_ART, h: LIVE_ART }
}

/// The ring and the cover of what plays.
fn draw_live_song(p: &mut Painter, full: RectF, l: &crate::panels::Live) {
    let (cx, cy, radius) = (full.x + LIVE_PAD + 2.0 + LIVE_RING / 2.0, full.y + full.h / 2.0, LIVE_RING / 2.0 - 1.25);
    let c = l.color;
    p.stroke(&arc(cx, cy, radius, 1.0), 2.5, crate::config::Rgba(c.0, c.1, c.2, 0x40));
    if let Some(part) = l.part.filter(|v| *v > 0.0) {
        p.stroke(&arc(cx, cy, radius, part.min(1.0)), 2.5, c);
    }
    let r = live_cover(full);
    match &l.art {
        Some(bmp) => p.image(bmp, r, 5.0),
        None => p.icon('\u{E8D6}', r, 13.0, l.color),
    }
}

/// From the top clockwise, `part` of the way around.
fn arc(cx: f32, cy: f32, radius: f32, part: f32) -> Vec<Vector2> {
    let steps = (part * 60.0).ceil().max(1.0) as usize;
    let at = |k: usize| std::f32::consts::TAU * part * k as f32 / steps as f32;
    (0..=steps).map(|k| Vector2 { x: cx + radius * at(k).sin(), y: cy - radius * at(k).cos() }).collect()
}

/// Between the cover and the moving bars: where the song's title goes.
fn live_title_area(full: RectF) -> RectF {
    const GAP: f32 = 9.0;
    let x = live_cover(full).x + LIVE_ART + GAP;
    let end = full.x + full.w - LIVE_PAD - 4.0 - LIVE_BARS_W - GAP;
    RectF { x, w: (end - x).max(0.0), ..full }
}

/// The song's title over its artist, each cut short with "…".
/// `count`: how far a copy or a timer is, in the artist's place meanwhile.
fn draw_live_title(p: &mut Painter, area: RectF, l: &crate::panels::Live, theme: &crate::config::Theme, count: Option<&str>) {
    let mid = area.y + area.h / 2.0;
    let title = TextStyle { size: 12.0, weight: 600, color: theme.text, ..TextStyle::default() };
    let (first, second) = (&l.title, &l.artist);
    if second.is_empty() && count.is_none() {
        p.text(first, RectF { y: mid - 8.0, h: 16.0, ..area }, &title);
        return;
    }
    p.text(first, RectF { y: mid - 15.0, h: 15.0, ..area }, &title);
    let artist = TextStyle { size: 11.0, color: if count.is_some() { theme.accent } else { theme.subtext }, ..TextStyle::default() };
    p.text(count.unwrap_or(second), RectF { y: mid, h: 14.0, ..area }, &artist);
}

/// Beside the lyrics the song's name takes no more than this.
const NAME_MOST: f32 = 92.0;
const NAME_GAP: f32 = 12.0;

/// The room for the name when there are lyrics, and for those after it.
fn name_and_lyrics(area: RectF, name: f32) -> (RectF, RectF) {
    let w = name.min(NAME_MOST);
    let x = area.x + w + NAME_GAP;
    (RectF { w, ..area }, RectF { x, w: (area.x + area.w - x).max(0.0), ..area })
}

/// Between the cover and the bars where no title is wanted: the time, or how far a copy or a timer is.
fn draw_live_middle(p: &mut Painter, area: RectF, theme: &crate::config::Theme, count: Option<&str>) {
    let st = TextStyle { size: IDLE_TEXT, weight: 600, color: if count.is_some() { theme.accent } else { theme.text }, align: Align::Center, ..TextStyle::default() };
    let time = clock::clock_text().0;
    p.text(count.unwrap_or(&time), area, &st);
}

/// How far what runs is: a thin line at the bottom of the closed island.
/// Where the bars go (px on the island), how high they are, the scale and their colour.
fn bars_place(island: &crate::config::IslandCfg, size: SizeClass, s: f32, color: crate::config::Rgba) -> (f32, f32, f32, f32, crate::config::Rgba) {
    let (w, h) = island_size_dip(island, size);
    let sh = crate::layout::shoulder_dip(island, size);
    ((w - sh - LIVE_PAD - 4.0 - LIVE_BARS_W) * s, (h - LIVE_BARS_H) / 2.0 * s, LIVE_BARS_H * s, s, color)
}

/// The closed island at `size`; what it shows of the lyrics comes back, for the layer over it.
fn draw_closed(
    p: &mut Painter, full: RectF, size: SizeClass, panels: &[Box<dyn Panel>], theme: &crate::config::Theme, glow: Option<crate::config::Rgba>,
) -> Option<Lyrics> {
    let live = panels.iter().find_map(|p| p.live());
    // The first of the tabs that has something running says how far it is.
    let count = panels.iter().find_map(|p| p.countdown());
    let part = panels.iter().find(|p| p.countdown().is_some()).and_then(|p| p.progress());
    let mut lyrics = None;
    match size {
        SizeClass::Slim => {
            // No room for art here: the line may glow in the music's colour.
            if let Some(c) = glow {
                p.round_rect(full, full.h / 2.0, c);
            }
        }
        SizeClass::Idle => {
            let dot = panels.iter().find_map(|p| p.strip_indicator());
            draw_idle(p, full, theme, dot, count);
            if let Some(v) = part {
                draw_line(p, full, v, theme);
            }
        }
        SizeClass::Collapsed | SizeClass::Music if live.is_some() => {
            if let Some(l) = &live {
                draw_live_song(p, full, l);
                if size == SizeClass::Music {
                    let area = live_title_area(full);
                    let name = l.verse.as_ref().map(|v| {
                        let bold = TextStyle { size: 12.0, weight: 600, ..TextStyle::default() };
                        let soft = TextStyle { size: 11.0, ..TextStyle::default() };
                        let wide = p.text_width(&l.title, &bold).max(p.text_width(count.as_deref().unwrap_or(&l.artist), &soft)).ceil() + 2.0;
                        let (name, room) = name_and_lyrics(area, wide);
                        let st = crate::render::verses::style(crate::render::verses::SMALL);
                        lyrics = Some((v.clone(), room, (p.text_width(&v.now, &st), p.text_width(&v.next, &st)), st.size));
                        name
                    });
                    draw_live_title(p, name.unwrap_or(area), l, theme, count.as_deref());
                } else {
                    draw_live_middle(p, live_title_area(full), theme, count.as_deref());
                }
                if let Some(v) = part {
                    draw_line(p, full, v, theme);
                }
            }
        }
        // A popup on its way out has nothing left to show.
        SizeClass::Level | SizeClass::Popup | SizeClass::Choices => {}
        SizeClass::Collapsed | SizeClass::Music => {
            let indicators: Vec<_> = panels.iter().filter_map(|p| p.strip_indicator()).collect();
            let mut x = full.x + full.w - 14.0 - 16.0 * indicators.len() as f32;
            for ind in indicators {
                p.icon(ind.glyph, RectF { x, y: 0.0, w: 16.0, h: full.h }, 11.0, ind.color);
                x += 16.0;
            }
        }
        SizeClass::Expanded => {}
    }
    lyrics
}

fn draw_line(p: &mut Painter, full: RectF, value: f32, theme: &crate::config::Theme) {
    let r = RectF { x: full.x + LINE_PAD, y: full.y + full.h - 4.5, w: full.w - 2.0 * LINE_PAD, h: 2.0 };
    p.progress(r, value, theme.accent);
}

/// The closed island with nothing going on: the time, the day (or what is
/// left of a running timer), and a dot for unread notifications.
fn draw_idle(p: &mut Painter, area: RectF, theme: &crate::config::Theme, dot: Option<crate::panels::StripIndicator>, countdown: Option<String>) {
    let time = clock::clock_text().0;
    let soft_color = if countdown.is_some() { theme.accent } else { theme.subtext };
    let day = countdown.unwrap_or_else(clock::day_text);
    let bold = TextStyle { size: IDLE_TEXT, weight: 600, color: theme.text, ..TextStyle::default() };
    let soft = TextStyle { size: IDLE_TEXT, color: soft_color, ..TextStyle::default() };
    let mark = if dot.is_some() { 14.0 } else { 0.0 };
    let width = |p: &mut Painter, s: &str, st: &TextStyle| p.text_width(s, st).ceil() + 1.0;
    let (tw, dw) = (width(p, &time, &bold), width(p, &day, &soft));
    // Longer words in some languages: smaller, then without the day (#47).
    let (k, show_day) = idle_fit(area.w, tw, dw, mark);
    let (bold, soft) = (TextStyle { size: IDLE_TEXT * k, ..bold }, TextStyle { size: IDLE_TEXT * k, ..soft });
    let tw = width(p, &time, &bold);
    let (gap, dw) = if show_day { (IDLE_GAP * k, width(p, &day, &soft)) } else { (0.0, 0.0) };
    let x = area.x + ((area.w - tw - gap - dw - mark) / 2.0).max(IDLE_PAD);
    p.text(&time, RectF { x, y: area.y, w: tw, h: area.h }, &bold);
    if show_day {
        p.text(&day, RectF { x: x + tw + gap, y: area.y, w: dw, h: area.h }, &soft);
    }
    if let Some(d) = dot {
        p.icon(d.glyph, RectF { x: x + tw + gap + dw + 2.0, y: area.y, w: 12.0, h: area.h }, 9.0, d.color);
    }
}

/// How the closed clock fits in `w`: the text's scale, and whether the day
/// still shows. `tw` and `dw` are the time's and day's widths at full size.
fn idle_fit(w: f32, tw: f32, dw: f32, mark: f32) -> (f32, bool) {
    let room = w - 2.0 * IDLE_PAD;
    let all = tw + IDLE_GAP + dw + mark;
    if all <= room {
        return (1.0, true);
    }
    let k = room / all;
    if k >= IDLE_MIN_SCALE {
        return (k, true);
    }
    ((room / (tw + mark)).min(1.0), false)
}

fn make_panel(id: PanelId, tx: &EventSender) -> Box<dyn Panel> {
    match id {
        PanelId::Music => Box::new(MusicPanel::new(tx.clone())),
        PanelId::Files => Box::new(crate::files::FilesPanel::default()),
        PanelId::Ai => Box::new(crate::ai::panel::AiPanel::default()),
        PanelId::Calendar => Box::new(crate::calendar::panel::CalendarPanel::new(tx)),
        PanelId::Todo => Box::new(crate::todo::panel::TodoPanel::new()),
        PanelId::Notes => Box::new(crate::notes::panel::NotesPanel::new()),
        PanelId::Translate => Box::new(crate::translate::panel::TranslatePanel::new()),
        PanelId::Shelf => Box::new(crate::shelf::panel::ShelfPanel::new()),
        PanelId::ScreenTime => Box::new(crate::screentime::panel::TimePanel::new()),
        PanelId::Clock => Box::new(crate::clock::panel::ClockPanel::new(tx)),
        PanelId::Widgets => Box::new(crate::widgets::panel::WidgetsPanel::new()),
        PanelId::Wallpapers => Box::new(crate::wallpaper::panel::WallPanel::new()),
        PanelId::Search => Box::new(crate::search::panel::SearchPanel::new()),
        PanelId::Tools => Box::new(tools::panel::ToolsPanel::new()),
        PanelId::TaskMgr => Box::new(crate::taskmgr::panel::TaskPanel::new()),
        PanelId::Terminal => Box::new(crate::terminal::panel::TerminalPanel::new()),
        PanelId::Clipboard => Box::new(crate::clipboard::panel::ClipPanel::new()),
        PanelId::Notifications => Box::new(crate::notifications::panel::NotifPanel::new(tx)),
        PanelId::Controls => Box::new(crate::controls::panel::ControlsPanel::new()),
    }
}

/// Where the tab called `name` is; the first when it is gone.
fn kept_index(name: &str, ids: &[PanelId]) -> usize {
    PanelId::from_config_name(name).and_then(|id| ids.iter().position(|i| *i == id)).unwrap_or(0)
}

/// Whether an island taken hold of at `from` and let go at `at` was pushed away: far enough up, or against the screen's `top`.
fn pushed_away(from: i32, at: i32, top: i32, scale: f32) -> bool {
    let up = from - at;
    up as f32 >= PUSH_DIP * scale || (up as f32 >= 8.0 * scale && at <= top + 1)
}

/// The tab the island opens on: a notification's or an alarm's own while one shows.
fn tab_on_open(popup: Option<&PopupKind>, ids: &[PanelId], active: usize) -> usize {
    match popup {
        Some(PopupKind::Notification { .. }) => ids.iter().position(|i| *i == PanelId::Notifications).unwrap_or(active),
        Some(PopupKind::Alarm { .. }) => ids.iter().position(|i| *i == PanelId::Clock).unwrap_or(active),
        _ => active,
    }
}

/// What a click on `popup` shows: the file or folder of a finished copy or download.
fn path_of_popup(popup: Option<&PopupKind>) -> Option<&std::path::Path> {
    match popup {
        Some(PopupKind::Done { path, .. }) => Some(path),
        _ => None,
    }
}

/// Whether `popup` has buttons of its own.
fn has_controls(popup: Option<&PopupKind>) -> bool {
    matches!(popup, Some(PopupKind::Notification { toast, .. }) if toast.has_controls())
}

/// The app a click on `popup` opens: a notification's, when known.
fn app_of_popup(popup: Option<&PopupKind>) -> Option<&str> {
    match popup {
        Some(PopupKind::Notification { aumid, .. }) if !aumid.is_empty() => Some(aumid),
        _ => None,
    }
}

fn panel_ids(cfg: &Config) -> Vec<PanelId> {
    // The dock's battery opens Windows' quick settings instead.
    let windows_quick = cfg.taskbar.enabled && cfg.taskbar.battery == crate::config::BatteryOpens::Windows;
    let order: Vec<PanelId> = panel_order(&cfg.panels).into_iter().filter(|id| !(windows_quick && *id == PanelId::Controls)).collect();
    if order.is_empty() { vec![PanelId::Music] } else { order }
}

/// Whether the tray icon shows: the setting, or the dock is off. With the
/// dock off there is no other menu, so the icon is the way to Settings,
/// Pause, Restart and Quit. A preview dock counts as on: its menu is there.
/// Without it, a right-click on the island (or the dock) has its menu.
fn tray_visible(cfg: &Config) -> bool {
    cfg.general.show_tray_icon
}

/// Builds panels in config order, reusing existing ones (they keep their
/// state and background services).
fn arrange_panels(ids: &[PanelId], mut old: Vec<Box<dyn Panel>>, tx: &EventSender) -> Vec<Box<dyn Panel>> {
    ids.iter()
        .map(|id| match old.iter().position(|p| p.id() == *id) {
            Some(i) => old.swap_remove(i),
            None => make_panel(*id, tx),
        })
        .collect()
}

fn read_config_text() -> String {
    std::fs::read_to_string(config::config_path()).unwrap_or_default()
}

impl App {
    pub fn new(cfg: Config, tx: EventSender, rx: Receiver<AppEvent>, mutex: HANDLE) -> Result<Self> {
        let hwnd = tx.hwnd();
        let dev = RenderDevice::new()?;
        let mut visual = IslandVisual::new(&dev, hwnd)?;
        visual.content_from_island();
        visual.use_hyper_glass();
        visual.set_theme(cfg.active_theme())?;
        let monitor = choose_monitor(&cfg).unwrap_or(MonitorInfo {
            id: String::new(),
            rect: RectI { left: 0, top: 0, right: 1920, bottom: 1080 },
            scale: 1.0,
            primary: true,
        });
        let tray = Tray::add(hwnd, tray_visible(&cfg));
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        crate::calendar::feeds::set_notes(cfg.calendar.notes);
        crate::music::session::set_player(&cfg.music.player);
        let panels = arrange_panels(&panel_ids(&cfg), Vec::new(), &tx);
        config::watch::spawn(config::data_dir(), tx.clone());
        let ids: Vec<PanelId> = panels.iter().map(|p| p.id()).collect();
        let active = kept_index(&crate::kept::load::<String>(&config::data_dir().join(TAB_FILE)), &ids);
        let kept_tab = ids.get(active).copied();
        let mut app = App {
            cfg: ConfigHolder { current: cfg },
            config_text: read_config_text(),
            tx,
            rx,
            dev,
            visual,
            song_colour: None,
            tinted: None,
            solid_now: false,
            text: TextCache::default(),
            monitor,
            monitor_count: monitors::enumerate().len(),
            size: SizeClass::Collapsed,
            presence: Presence::Normal,
            dwell: HoverDwell::default(),
            window_rect: RectI::default(),
            target_rect: RectI::default(),
            area: RectI::default(),
            reserved: None,
            paused: false,
            shown: false,
            polling: 0,
            hidden_look: 0,
            tracking_leave: false,
            collapse_pending: false,
            panels,
            active,
            hits: Vec::new(),
            dragging: None,
            recheck_looks: 0,
            tab_drag: None,
            press: None,
            tab_wheel: TabWheel::default(),
            tab_slide: TabSlide::default(),
            frames: None,
            sliding: None,
            touch: None,
            pressed_in: false,
            half_char: None,
            popups: PopupQueue::default(),
            popup_drawn: (0, 0),
            going: None,
            waiting: Vec::new(),
            audio: None,
            bluetooth: None,
            volume_keys: None,
            held_until: None,
            brightness: None,
            brightness_primed: false,
            lock_keys: None,
            health: Default::default(),
            hotkeys: Hotkeys::default(),
            refused: Refused::default(),
            open_key: None,
            called: false,
            keyboard: Keyboard::default(),
            preview: None,
            picker: None,
            shot_whole: false,
            daily_from: None,
            back_to: None,
            kept_tab,
            ears: None,
            twins: Vec::new(),
            twins_drawn: 0,
            pushed: crate::kept::load(&config::data_dir().join(PUSHED_FILE)),
            handle: None,
            grab: None,
            stretch: None,
            lyrics: None,
            tray,
            taskbar_created,
            mutex,
        };
        app.resize_content()?;
        overlay::set_click_through(hwnd, true);
        taskbar::sync(&app.cfg.current, &app.dev, &app.tx);
        app.update_foreground_watch();
        app.presence = app.compute_presence();
        app.place(app.rest_size(), false)?;
        app.redraw();
        app.apply_visibility();
        app.update_sources();
        popup::osd::watch();
        app.tell_tabs();
        crate::shelf::drop::accept(hwnd, app.tx.clone());
        if let Err(e) = crate::clipboard::watch::listen(hwnd) {
            log::debug(&format!("clipboard listener failed: {e}"));
        }
        app.apply_autostart();
        app.look_at_wallpaper(false);
        Ok(app)
    }

    /// Starts/stops popup sources to match `popups.*` flags.
    fn update_sources(&mut self) {
        let p = self.cfg.current.popups.clone();
        let hwnd = self.hwnd();
        let t = &self.cfg.current.taskbar;
        if p.volume || p.mic || (t.enabled && t.mic) {
            if self.audio.is_none() {
                self.audio = AudioWatch::new(self.tx.clone())
                    .inspect_err(|e| log::debug(&format!("audio watch failed: {e}")))
                    .ok();
            }
        } else {
            self.audio = None;
        }
        if !LockKeys::wanted(&p) {
            self.lock_keys = None;
        } else if self.lock_keys.is_none() {
            self.lock_keys = LockKeys::new(hwnd, self.tx.clone()).inspect_err(|e| log::debug(&format!("lock keys failed: {e}"))).ok();
        }
        if p.brightness && self.brightness.is_none() {
            self.brightness_primed = false;
            self.brightness = sources::register_brightness(hwnd);
        } else if !p.brightness {
            if let Some(h) = self.brightness.take() {
                sources::unregister_brightness(h);
            }
        }
        if p.bluetooth {
            if self.bluetooth.is_none() {
                self.bluetooth = BluetoothWatch::new(self.tx.clone())
                    .inspect_err(|e| log::debug(&format!("bluetooth watch failed: {e}")))
                    .ok();
            }
        } else {
            self.bluetooth = None;
        }
        if p.volume {
            if self.volume_keys.is_none() {
                self.volume_keys = VolumeKeys::start().inspect_err(|e| log::debug(e)).ok();
            }
        } else {
            self.volume_keys = None;
        }
        self.health.sync(&self.cfg.current.health, &self.tx);
        self.update_volume_keys();
        self.update_daily();
        update::sync(self.cfg.current.general.updates, &self.tx);
        self.update_hotkeys();
        self.update_open_key();
        if !self.cfg.current.preview.enabled {
            self.preview = None;
        } else if self.preview.is_none() {
            self.preview = Some(Preview::start(self.tx.clone(), TIMER_PREVIEW));
        }
    }

    /// Asks Windows for the keys in the settings.
    fn update_hotkeys(&mut self) {
        let hwnd = self.hwnd();
        let mut refused = Vec::new();
        for job in JOBS {
            let has = |id| self.panels.iter().any(|p| p.id() == id);
            let key = match job {
                Job::Search if has(PanelId::Search) => self.cfg.current.search.key,
                Job::Screenshot if has(PanelId::Tools) => self.cfg.current.screenshots.key,
                _ => Default::default(),
            };
            if !self.hotkeys.set(hwnd, job, key) {
                refused.push(key);
            }
        }
        for key in self.refused.note(&refused) {
            self.push_popup(PopupKind::Error(trf("{} is taken by another app. Pick other keys in Settings, Tabs.", &[&key])));
        }
        unsafe {
            match self.refused.wait() {
                Some(ms) => {
                    SetTimer(Some(hwnd), TIMER_KEYS, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(hwnd), TIMER_KEYS);
                }
            }
        }
    }

    /// The island's own key, unless it is paused: then Windows has it.
    fn update_open_key(&mut self) {
        let key = if self.paused { Default::default() } else { self.cfg.current.island.key };
        let hwnd = self.hwnd();
        if let Err(e) = OpenKey::sync(&mut self.open_key, hwnd, key) {
            log::debug(&e);
        }
    }

    /// The island's key: opens it on the screen in use, over a fullscreen app too, or closes it.
    fn toggle_island(&mut self) {
        if self.size == SizeClass::Expanded {
            self.collapse();
            return;
        }
        if self.paused || self.picker.is_some() {
            return;
        }
        self.called = true;
        if choose_monitor(&self.cfg.current).is_some_and(|m| m.id != self.monitor.id) {
            self.refresh_monitor();
        }
        self.on_foreground();
        self.pick_first_tab(Self::now_ms());
        self.expand();
        if self.size != SizeClass::Expanded {
            self.called = false;
            self.on_foreground();
            return;
        }
        self.held_until = Some(u64::MAX);
        // With the keyboard, Esc closes it, and a game that kept the pointer to itself lets it go. One that holds the screen would
        // minimise.
        if !monitors::game_holds_screen() {
            let hwnd = self.hwnd();
            self.keyboard.focus(hwnd);
        }
    }

    /// The search key: opens the Search tab ready to type, or closes it.
    fn toggle_search(&mut self) {
        let Some(idx) = self.panels.iter().position(|p| p.id() == PanelId::Search) else { return };
        if self.size == SizeClass::Expanded && self.active == idx && self.panels[idx].holds_open() {
            self.collapse();
            return;
        }
        if self.show_tab(PanelId::Search) {
            self.panel_action(&Action::Search(SearchAction::Focus));
        }
    }

    /// The screenshot key, or the Tools tab once the island has closed.
    fn take_shot(&mut self, whole: bool) {
        // Pressed again: never mind.
        if self.picker.take().is_some() {
            return;
        }
        let at = if whole { self.monitor.rect } else { capture::whole() };
        let grabbed = capture::grab(at).and_then(|shot| {
            if whole {
                capture::save(shot, self.tx.clone());
            } else {
                self.picker = Some(Picker::open(shot, self.hwnd(), &self.dev, &self.text, self.cfg.current.active_theme())?);
            }
            Ok(())
        });
        if let Err(e) = grabbed {
            log::debug(&format!("screenshot failed: {e}"));
            self.note(tools::panel::GLYPH_TROUBLE, tr("No screenshot"), tr("Windows didn't allow it just now"));
        }
    }

    fn on_picker(&mut self, s: picker::Signal, lparam: LPARAM) {
        let Some(p) = &mut self.picker else { return };
        let Some(end) = p.on_signal(s, lparam, &self.dev, &self.text, self.cfg.current.active_theme()) else { return };
        self.picker = None;
        if let Picked::Part(shot) = end {
            capture::save(shot, self.tx.clone());
        }
    }

    fn note(&mut self, glyph: char, title: &str, detail: &str) {
        self.push_popup(PopupKind::Note { glyph, title: title.into(), detail: detail.into() });
    }

    /// News for the Tools tab: what the island itself does about it.
    fn on_tool(&mut self, n: &News) {
        match n {
            News::DragIn => {
                self.select_tab(PanelId::Tools);
            }
            News::Files(_) => {
                if self.show_tab(PanelId::Tools) {
                    self.held_until = Some(Self::now_ms() + DOCK_HOLD_MS);
                }
            }
            News::Shot(Ok(s)) => {
                use crate::clipboard::watch::{Payload, write};
                let copied = self.cfg.current.screenshots.copy
                    && write(self.hwnd(), Payload::Image { png: &s.png, dib: &s.dib }).inspect_err(|e| log::debug(&format!("screenshot copy failed: {e}"))).is_ok();
                let detail = if copied { tr("Copied, and kept in the Tools tab") } else { tr("Kept in the Tools tab") };
                self.note(tools::panel::GLYPH_SHOT, tr("Screenshot taken"), detail);
            }
            News::Shot(Err(e)) => {
                log::debug(&format!("screenshot not kept: {e}"));
                self.note(tools::panel::GLYPH_TROUBLE, tr("No screenshot"), tr("It couldn't be saved"));
            }
            News::Shots(_) | News::Progress { .. } | News::Converted { .. } => {}
        }
    }

    /// Files dragged over the island: the shelf shows where to drop them.
    fn on_shelf(&mut self, n: &crate::shelf::News) {
        use crate::shelf::News;
        let (News::Over { x, y, .. } | News::Dropped { x, y, .. }) = n else { return };
        if !self.show_tab(PanelId::Shelf) {
            return;
        }
        if matches!(n, News::Dropped { .. }) {
            self.held_until = Some(Self::now_ms() + DOCK_HOLD_MS);
        }
        let s = self.monitor.scale;
        let (x, y) = ((x - self.target_rect.left) as f32 / s, (y - self.target_rect.top) as f32 / s);
        self.with_active(|p, _| p.on_hover(x, y));
    }

    /// Opens the island on a tab; false when it can't open now.
    fn show_tab(&mut self, id: PanelId) -> bool {
        if self.size == SizeClass::Expanded {
            self.select_tab(id);
        } else if let Some(idx) = self.panels.iter().position(|p| p.id() == id) {
            // Straight onto the tab (expanding opens it).
            self.active = idx;
            self.back_to = None;
            self.expand();
        }
        self.size == SizeClass::Expanded && self.panels[self.active].id() == id
    }

    /// Looks for the picture of the day now and then while that is on.
    fn update_daily(&mut self) {
        let from = self.cfg.current.wallpapers.section();
        if from == self.daily_from {
            return;
        }
        self.daily_from = from;
        unsafe {
            if from.is_some() {
                SetTimer(Some(self.hwnd()), TIMER_DAILY, DAILY_MS, None);
                self.tx.send(AppEvent::DailyWallpaper);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_DAILY);
            }
        }
    }

    /// The volume keys are ours exactly while the notch would show their
    /// popup; otherwise Windows handles them and shows its own.
    fn update_volume_keys(&self) {
        let shows = self.cfg.current.popups.volume
            && !self.paused
            && self.presence != Presence::Hidden
            && self.size != SizeClass::Expanded;
        volume_keys::set_taking(shows && self.volume_keys.is_some());
    }

    fn now_ms() -> u64 {
        motion::now()
    }

    /// Queues a popup and shows it unless the island is open, hidden or paused.
    fn push_popup(&mut self, k: PopupKind) {
        let hidden = self.presence == Presence::Hidden && !(k.outlasts_opening() && self.popups_over_fullscreen());
        if self.paused || hidden || self.size == SizeClass::Expanded {
            // A notification that came while it is open shows once it has
            // closed, one behind a game that holds the screen when that ends;
            // while it is hidden otherwise, Windows' own rules hold.
            let over = self.cfg.current.popups.over_fullscreen;
            if k.can_wait() || ((self.size == SizeClass::Expanded || over) && !self.paused && k.outlasts_opening()) {
                self.waiting.push(k);
            }
            return;
        }
        let cfg = &self.cfg.current;
        let dur = match k {
            PopupKind::Health(_) => u64::from(cfg.health.show_s.max(1)) * 1000,
            _ => k.duration(&cfg.popups),
        };
        if k.doubles_windows() {
            popup::osd::keep_away(dur.max(OSD_AWAY_MS));
        }
        // Heard when it shows, not while it waits.
        if matches!(k, PopupKind::Health(_)) && self.cfg.current.health.sound {
            crate::net::spawn("health sound", crate::notifications::sound::play);
        }
        self.popups.push(k, Self::now_ms(), dur);
        self.show_current_popup();
    }

    /// Something for the Notifications tab, also while another one shows.
    fn tell_notifications(&mut self, a: NotifAction) {
        let hwnd = self.tx.hwnd();
        let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
        if let Some(p) = self.panels.iter_mut().find(|p| p.id() == PanelId::Notifications) {
            p.on_action(&Action::Notif(a), &mut ctx);
        }
    }

    /// One of the buttons or lists of a notification's popup.
    fn press_popup(&mut self, a: NotifAction) {
        self.tell_notifications(a);
        let now = Self::now_ms();
        self.popups.hold(now, IN_USE_MS);
        if matches!(a, NotifAction::Press(_, Ctl::Button(_))) {
            // The island doesn't open under the pointer that pressed it.
            self.dwell.block_until_leave();
        }
        self.show_current_popup();
    }

    /// A frame of a notification leaving after its button was pressed: once
    /// it is gone it is taken away, and the next popup comes.
    fn on_leaving(&mut self) {
        let now = Self::now_ms();
        let mut popup_done = false;
        if self.going.as_ref().is_some_and(|g| now >= g.2) {
            self.finish_going();
        }
        for id in controls::gone(now) {
            self.tell_notifications(NotifAction::Gone(id));
            // (also with the tab switched off meanwhile)
            controls::forget(id);
            if matches!(self.popups.current(now), Some(PopupKind::Notification { id: shown, .. }) if *shown == id) {
                self.popups.done(now);
                popup_done = true;
            }
        }
        if !popup_done || !self.size.is_popup() {
            return self.redraw();
        }
        if self.popups.current(now).is_some() {
            return self.show_current_popup();
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
        }
        overlay::set_click_through(self.hwnd(), true);
        self.close_popup();
    }

    /// Whether the point is on the row of buttons of the showing popup, or
    /// where one comes to it from: the island mustn't open then.
    fn over_popup_buttons(&self, pt: POINT) -> bool {
        let below = (CHOICES_TOP * self.monitor.scale).round() as i32;
        self.size == SizeClass::Choices && self.target_rect.contains(pt.x, pt.y) && pt.y >= self.target_rect.top + below
    }

    /// The island can be seen again, closed: what has waited for that.
    fn show_waiting(&mut self) {
        // An alarm stopped in the open island has nothing more to say.
        let ringing = self.panels.iter().any(|p| p.ringing());
        for k in popup::one_health(std::mem::take(&mut self.waiting)) {
            // Not what was seen on its tab meanwhile.
            if (ringing || !matches!(k, PopupKind::Alarm { rings: true, .. })) && self.panels.iter().all(|p| p.popup_wanted(&k)) {
                self.push_popup(k);
            }
        }
    }

    /// Shows the current popup (growing into popup size if needed) or, when
    /// none is left, returns to the closed island (or opens it if hovered).
    fn show_current_popup(&mut self) {
        let now = Self::now_ms();
        let current = self.popups.current(now);
        // A notification can be clicked to open its app; the rest let
        // clicks through to what is under them.
        let clickable = app_of_popup(current).is_some() || path_of_popup(current).is_some() || has_controls(current);
        let showing = current.map(PopupKind::size);
        if self.size != SizeClass::Expanded {
            overlay::set_click_through(self.hwnd(), !clickable);
        }
        let Some(size) = showing else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
            }
            if self.size.is_popup() {
                if self.cursor_inside() && !self.away() && self.presence != Presence::Hidden {
                    self.expand();
                } else {
                    self.close_popup();
                }
            }
            return;
        };
        if self.size != size {
            let _ = self.visual.set_content_opacity(0.0);
            self.hide_bars();
            // A shrink (from the music's wider island) would show the popup at
            // its old place, on the left, until the shape settled.
            self.visual.snap_content_next_shape();
            if let Err(e) = self.place(size, true) {
                log::debug(&format!("popup place failed: {e}"));
                return;
            }
            self.redraw();
            let _ = self.visual.fade_content(1.0, FADE_IN_MS, FADE_IN_DELAY_MS);
        } else {
            self.redraw();
        }
        if let Some(deadline) = self.popups.deadline() {
            let wait = deadline.saturating_sub(now).max(1) as u32;
            unsafe {
                SetTimer(Some(self.hwnd()), TIMER_POPUP, wait, None);
            }
        }
    }

    /// Back to the closed island from a popup.
    fn close_popup(&mut self) {
        let _ = self.visual.fade_content(0.0, FADE_OUT_MS, 0);
        if let Err(e) = self.place(self.rest_size(), true) {
            log::debug(&format!("popup close failed: {e}"));
        }
        self.come_back_soon();
    }

    fn hwnd(&self) -> HWND {
        self.tx.hwnd()
    }

    /// The size the island takes while closed.
    fn rest_size(&self) -> SizeClass {
        self.rest_size_for(self.presence)
    }

    fn rest_size_for(&self, presence: Presence) -> SizeClass {
        if self.away() {
            return SizeClass::Slim;
        }
        let live = self.panels.iter().any(|p| p.live().is_some());
        let island = &self.cfg.current.island;
        rest_size(presence, live, island.idle, island.music_line, island.music_title)
    }

    /// Whether music started or ended while closed, for another size.
    fn rest_changed(&self) -> bool {
        let closed = self.size != SizeClass::Expanded && !self.size.is_popup();
        closed && !self.paused && self.presence != Presence::Hidden && self.size != self.rest_size()
    }

    /// The closed island takes its new size.
    fn refresh_rest(&mut self) {
        if !self.rest_changed() {
            return;
        }
        let _ = self.visual.fade_content(0.0, FADE_OUT_MS, 0);
        self.hide_bars();
        if let Err(e) = self.place(self.rest_size(), true) {
            log::debug(&format!("rest size failed: {e}"));
        }
        self.come_back_soon();
    }

    /// The content surface is always expanded-size; the island clip reveals part of it.
    fn resize_content(&mut self) -> Result<()> {
        let (w, h) = island_size_dip(&self.island_with_room(), SizeClass::Expanded);
        let s = self.monitor.scale;
        self.visual.resize_content(&self.dev, (w * s).ceil(), (h * s).ceil())
    }

    /// The island's settings, at the height it was pulled to.
    fn island(&self) -> crate::config::IslandCfg {
        let set = &self.cfg.current.island;
        crate::config::IslandCfg { expanded_h: self.stretch.map_or(set.expanded_h, |s| s.h), ..set.clone() }
    }

    /// The same at the height its window has room for.
    fn island_with_room(&self) -> crate::config::IslandCfg {
        let set = &self.cfg.current.island;
        crate::config::IslandCfg { expanded_h: self.stretch.map_or(set.expanded_h, |s| s.room), ..set.clone() }
    }

    /// Moves/resizes the island to `size` on the current monitor.
    ///
    /// The window stays where it is (`frame_rect`, room for every size) and
    /// the island springs to its new size and place inside it. The window
    /// moves only for another monitor or island settings, and gets higher or
    /// lower for an island pulled by its grip: that moves nothing inside it.
    pub fn place(&mut self, size: SizeClass, animate: bool) -> Result<()> {
        let island = &self.island();
        let scale = self.monitor.scale;
        let area = self.island_area();
        let target = island_rect(area, scale, island, size);
        let (radius, hang, shoulder) = shape_of(island, size, scale);
        let tsize = Vector2 { x: target.width() as f32, y: target.height() as f32 };
        let frame = frame_rect(area, scale, &self.island_with_room());
        let moved = RectI { bottom: frame.bottom, ..self.window_rect } != frame;
        if self.window_rect != frame {
            self.move_window(frame)?;
        }
        // Before it grows: the shape springs on the screen, not unseen.
        if self.seen_at(size) {
            self.show_window(true);
        }
        let offset = Vector2 { x: (target.left - frame.left) as f32, y: (target.top - frame.top) as f32 };
        // What follows takes a while when a window for the handle is made.
        let held = self.visual.hold_glass();
        self.visual.set_pace(self.cfg.current.island.pace());
        let put = self.visual.set_shape(tsize, offset, radius, hang, shoulder, animate && !moved);
        if let Err(e) = put {
            if held {
                self.visual.release_glass();
            }
            return Err(e);
        }
        self.size = size;
        self.target_rect = target;
        self.area = area;
        self.keep_room();
        self.update_volume_keys();
        self.update_handle();
        if held {
            self.visual.release_glass();
        }
        if self.closing_to_nothing() {
            if animate && !moved {
                // It goes once it has shrunk.
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_GONE, self.visual.closed_ms(), None);
                }
            } else {
                self.show_window(false);
            }
        }
        Ok(())
    }

    /// Over the thin line of a pushed-away island there is something to pull.
    fn update_handle(&mut self) {
        let there = self.away() && self.size == SizeClass::Slim && !self.paused && self.presence != Presence::Hidden;
        if there && self.handle.is_none() {
            self.handle = Handle::new(self.hwnd()).inspect_err(|e| log::debug(&format!("handle failed: {e}"))).ok();
        }
        match &self.handle {
            Some(h) if there => h.put(self.target_rect),
            Some(h) => h.hide(),
            None => {}
        }
    }

    /// Whether it is pushed away. Not with `always_hide`: closed there is no line to pull it back by, and the pointer opens it.
    fn away(&self) -> bool {
        self.pushed && !self.cfg.current.island.always_hide
    }

    fn set_pushed(&mut self, on: bool) {
        self.pushed = on;
        if let Err(e) = crate::kept::save(&config::data_dir().join(PUSHED_FILE), &on) {
            log::debug(&format!("keeping it pushed away failed: {e}"));
        }
    }

    fn take_hold(&mut self, by_grip: bool) {
        let mut at = POINT::default();
        if unsafe { GetCursorPos(&mut at) }.is_ok() {
            self.press = None;
            self.grab = Some(Grab { from: at.y, grip: by_grip.then(|| self.island().expanded_h) });
            unsafe {
                SetCapture(self.hwnd());
            }
        }
    }

    /// How low and how high (DIP) its grip can pull the open island.
    fn pull_range(&self) -> (f32, f32) {
        let screen = self.monitor.rect;
        let bottom = monitors::work_area(screen).unwrap_or(screen).bottom;
        pull_range(self.island_area(), bottom, self.monitor.scale, &self.cfg.current.island)
    }

    /// The pointer that holds the island is at `y` on the screen: the island follows. How far up it was pushed (px) comes back.
    fn follow_hold(&mut self, g: Grab, y: i32) -> i32 {
        let Some(from) = g.grip else {
            let up = (g.from - y).max(0);
            self.lift(up);
            return up;
        };
        let (range, scale) = (self.pull_range(), self.monitor.scale);
        let (h, past) = pulled(from, (y - g.from) as f32 / scale, range);
        let up = (past * scale).round() as i32;
        if self.stretch.map_or(from, |s| s.h) != h {
            let first = self.stretch.is_none_or(|s| s.room != range.1);
            self.stretch = Some(Stretch { h, room: range.1 });
            let sized = if first { self.resize_content() } else { Ok(()) };
            if let Err(e) = sized.and_then(|_| self.place(self.size, false)) {
                log::debug(&format!("pulling failed: {e}"));
            }
            self.redraw();
        }
        self.lift(up);
        up
    }

    /// The window has room for the island as it is, and no more: beside it clicks go to what is there.
    fn trim_window(&mut self) {
        if let Some(s) = &mut self.stretch {
            s.room = s.h;
        }
    }

    /// The height set in Settings counts again. What is drawn is gone: `redraw` has to follow.
    fn end_stretch(&mut self) {
        if self.stretch.take().is_none() {
            return;
        }
        let frame = frame_rect(self.island_area(), self.monitor.scale, &self.cfg.current.island);
        if let Err(e) = self.resize_content().and_then(|_| self.move_window(frame)) {
            log::debug(&format!("going back to the usual height failed: {e}"));
        }
    }

    /// Follows the pointer that pushes the open island up by `up` px.
    fn lift(&mut self, up: i32) {
        let (radius, hang, shoulder) = shape_of(&self.island(), self.size, self.monitor.scale);
        let (t, w) = (self.target_rect, self.window_rect);
        let size = Vector2 { x: t.width() as f32, y: t.height() as f32 };
        let offset = Vector2 { x: (t.left - w.left) as f32, y: (t.top - w.top - up) as f32 };
        if let Err(e) = self.visual.set_shape(size, offset, radius, hang, shoulder, false) {
            log::debug(&format!("lifting failed: {e}"));
        }
    }

    /// Let go of: far enough up it stays away, else it comes down again.
    fn let_go(&mut self, g: Grab) {
        let mut at = POINT::default();
        let _ = unsafe { GetCursorPos(&mut at) };
        let up = self.follow_hold(g, at.y);
        self.trim_window();
        if pushed_away(at.y + up, at.y, self.monitor.rect.top, self.monitor.scale) {
            if !self.cfg.current.island.always_hide {
                self.set_pushed(true);
            }
            self.collapse();
        } else if let Err(e) = self.place(self.size, true) {
            log::debug(&format!("coming down failed: {e}"));
        } else if g.grip.is_some() && !self.cursor_inside() {
            // Pulled as far as it goes, and the pointer further: time to come back to it.
            self.held_until = Some(Self::now_ms() + PULL_HOLD_MS);
        }
    }

    /// Pulled back by its line.
    fn pull_back(&mut self) {
        self.set_pushed(false);
        self.dwell.block_until_leave();
        if self.rest_size() == SizeClass::Slim {
            // It rests as a line anyway: open it, or nothing would be seen to happen.
            self.expand();
        } else if self.size == SizeClass::Slim {
            self.refresh_rest();
        }
        self.update_handle();
    }

    /// The screen less any bar along its top (#18).
    fn island_area(&self) -> RectI {
        let screen = self.monitor.rect;
        let clear = (BAR_CLEAR_DIP * self.monitor.scale).round() as i32;
        crate::layout::island_space(screen, crate::monitors::work_area(screen), clear, self.cfg.current.island.keeps_room())
    }

    /// Has Windows keep the strip above the closed island free, or stop (#28).
    fn keep_room(&mut self) {
        let island = &self.cfg.current.island;
        let want = island.keeps_room().then(|| crate::layout::reserved_strip(self.monitor.rect, self.monitor.scale, island));
        self.reserved = taskbar::appbar::apply(self.hwnd(), taskbar::geometry::Side::Top, self.reserved, want);
        if want.is_some() && self.reserved.is_none() {
            log::debug("island: Windows wouldn't keep room for it");
        }
    }

    /// A bar came, went or moved: the island goes below it, or back up.
    fn follow_work_area(&mut self) {
        let frame = frame_rect(self.island_area(), self.monitor.scale, &self.island_with_room());
        if frame != self.window_rect
            && let Err(e) = self.place(self.size, false)
        {
            log::debug(&format!("place after work area change failed: {e}"));
        }
    }

    fn move_window(&mut self, r: RectI) -> Result<()> {
        unsafe {
            SetWindowPos(self.hwnd(), Some(HWND_TOPMOST), r.left, r.top, r.width(), r.height(), SWP_NOACTIVATE)?;
        }
        self.window_rect = r;
        Ok(())
    }

    /// A shape animation finished: fade the closed island's content back in.
    fn finish_shrink(&mut self) {
        if let Err(e) = self.visual.settle_content() {
            log::debug(&format!("content settle failed: {e}"));
        }
        if !self.seen_at(self.size) {
            self.show_window(false);
            return;
        }
        if self.size != SizeClass::Expanded {
            self.redraw();
            let _ = self.visual.fade_content(1.0, FADE_IN_MS, 0);
        }
        self.update_bars();
    }

    /// Where the island's top-left is in the window (pixels): the window has
    /// room for every size.
    fn island_origin(&self) -> (i32, i32) {
        (self.target_rect.left - self.window_rect.left, self.target_rect.top - self.window_rect.top)
    }

    /// Redraws the content surface for the current state.
    fn redraw(&mut self) {
        let theme = self.cfg.current.active_theme().clone();
        let (cw, ch) = island_size_dip(&self.island(), self.size);
        // Draw inside the body: a hanging notch's shoulders take the outer columns.
        let sh = crate::layout::shoulder_dip(&self.cfg.current.island, self.size);
        let full = RectF { x: sh, y: 0.0, w: cw - 2.0 * sh, h: ch };
        let size = self.size;
        let active = self.active;
        let open = self.tab_slide.frame(Instant::now());
        let order: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
        let popup_kind = self.popups.current(Self::now_ms()).cloned();
        let live = self.panels.iter().find_map(|p| p.live());
        let glow = slim_glow(live.as_ref().map(|l| l.color), self.cfg.current.music.tint);
        // Without a picture there is no colour of its own to take; the next song's comes a moment after its name.
        self.song_colour = song_colour(self.song_colour, live.as_ref().map(|l| l.art.is_some().then_some(l.color)), Self::now_ms());
        self.follow_music_colour(self.song_colour.map(|(c, _)| c));
        // Unseen: `apply_visibility` or whoever opens it draws it again. The other screens' islands may still show.
        if !self.shown {
            motion::reset();
            if !controls::any_leaving() && self.going.is_none() {
                self.sliding = None;
            }
            self.hits.clear();
            self.lyrics = None;
            self.update_tick();
            self.update_twins();
            return;
        }
        // Only the open panel and popups slide.
        match (size, &popup_kind) {
            (SizeClass::Expanded, _) => motion::frame(),
            (SizeClass::Level | SizeClass::Popup | SizeClass::Choices, Some(k)) => {
                motion::frame();
                if self.popup_drawn.0 != k.which() {
                    self.popup_drawn = (k.which(), self.popup_drawn.1 + 1);
                }
            }
            _ => motion::reset(),
        }
        let popup_number = self.popup_drawn.1;
        let badges = badges(&self.panels);
        let panels = &mut self.panels;
        let mut hits = Vec::new();
        let mut lyrics = None;
        let res = draw_on(self.visual.content_surface(), &self.dev.dwrite, &self.text, &theme, self.monitor.scale, |p| {
            match size {
                SizeClass::Expanded => {
                    let area = draw_row(p, full, &order, order[active], open, &badges, &mut hits);
                    panels[active].draw(p, area, &mut hits);
                    lyrics = panels[active].lyrics();
                    let grip = RectF { x: full.x + (full.w - GRIP.0) / 2.0, y: full.y + full.h - GRIP.1 - 5.0, w: GRIP.0, h: GRIP.1 };
                    p.round_rect(grip, GRIP.1 / 2.0, crate::config::Rgba(theme.text.0, theme.text.1, theme.text.2, 0x48));
                }
                SizeClass::Level | SizeClass::Popup | SizeClass::Choices if popup_kind.is_some() => {
                    if let Some(k) = &popup_kind {
                        let r = motion::view("popup", popup_number, full, (0.0, -full.h), Self::now_ms());
                        popup::draw(p, r, k, &mut hits);
                    }
                }
                _ => lyrics = draw_closed(p, full, size, panels, &theme, glow),
            }
        });
        if !(controls::any_leaving() || motion::busy() || self.going.is_some()) {
            self.sliding = None;
        } else if self.sliding.is_none() {
            self.sliding = Some(FrameClock::start(self.hwnd()));
        }
        if let Err(e) = res {
            log::debug(&format!("redraw failed: {e}"));
        }
        self.hits = hits;
        self.lyrics = lyrics;
        self.update_lyrics();
        self.update_tick();
        // An open island is drawn many times a second; the others needn't be.
        if self.size != SizeClass::Expanded || Self::now_ms() >= self.twins_drawn + TWINS_REST_MS {
            self.update_twins();
        }
    }

    fn on_every_screen(&self) -> bool {
        self.cfg.current.general.follow == FollowMode::Every && self.monitor_count > 1
    }

    /// Sets the islands on the other screens to what is shown now.
    fn update_twins(&mut self) {
        self.twins_drawn = Self::now_ms();
        // They only show the closed island.
        if !self.on_every_screen() || self.cfg.current.island.always_hide {
            self.twins.clear();
            return;
        }
        let screens = monitors::enumerate();
        self.twins.retain(|t| screens.contains(&t.monitor));
        let island = self.cfg.current.island.clone();
        let (w, h) = island_size_dip(&island, SizeClass::Expanded);
        for m in screens {
            if m.id != self.monitor.id && !self.twins.iter().any(|t| t.monitor == m) {
                let content = ((w * m.scale).ceil(), (h * m.scale).ceil());
                match Twin::new(&self.dev, self.hwnd(), m, content) {
                    Ok(t) => self.twins.push(t),
                    Err(e) => log::debug(&format!("an island for another screen failed: {e}")),
                }
            }
        }
        let mut twins = std::mem::take(&mut self.twins);
        // The new ones first, so that no screen is without for a moment.
        for t in twins.iter_mut().filter(|t| t.monitor.id != self.monitor.id) {
            if let Err(e) = self.update_twin(t, &island) {
                log::debug(&format!("showing it on another screen failed: {e}"));
            }
        }
        twins.iter_mut().filter(|t| t.monitor.id == self.monitor.id).for_each(Twin::hide);
        self.twins = twins;
    }

    fn update_twin(&self, t: &mut Twin, island: &crate::config::IslandCfg) -> Result<()> {
        let presence = self.presence_on(t.monitor.rect);
        if self.paused || presence == Presence::Hidden {
            t.hide();
            return Ok(());
        }
        let (size, scale) = (self.rest_size_for(presence), t.monitor.scale);
        let live = self.panels.iter().find_map(|p| p.live());
        let base = self.cfg.current.active_theme().clone();
        let tint = music_colour(self.song_colour.map(|(c, _)| c), self.cfg.current.music.tint, size);
        t.dress(dressed(base.clone(), tint, solid_closed(island.solid, size)))?;

        let area = crate::layout::island_space(t.monitor.rect, monitors::work_area(t.monitor.rect), (BAR_CLEAR_DIP * scale).round() as i32, false);
        let (at, frame) = (island_rect(area, scale, island, size), frame_rect(area, scale, island));
        let moved = t.frame != frame;
        t.put(frame)?;
        let (radius, hang, shoulder) = shape_of(island, size, scale);
        let offset = Vector2 { x: (at.left - frame.left) as f32, y: (at.top - frame.top) as f32 };
        t.visual.set_pace(island.pace());
        if moved || t.size != Some(size) {
            t.visual.set_shape(Vector2 { x: at.width() as f32, y: at.height() as f32 }, offset, radius, hang, shoulder, !moved && t.size.is_some())?;
        }

        let (w, h) = island_size_dip(island, size);
        let sh = crate::layout::shoulder_dip(island, size);
        let full = RectF { x: sh, y: 0.0, w: w - 2.0 * sh, h };
        let glow = slim_glow(live.as_ref().map(|l| l.color), self.cfg.current.music.tint);
        let mut lyrics = None;
        draw_on(t.visual.content_surface(), &self.dev.dwrite, &self.text, &base, scale, |p| lyrics = draw_closed(p, full, size, &self.panels, &base, glow))?;
        t.visual.set_bars(live.filter(|_| matches!(size, SizeClass::Collapsed | SizeClass::Music)).map(|l| bars_place(island, size, scale, l.color)))?;
        if t.visual.bars_shown() {
            match &lyrics {
                Some((v, r, widths, text)) => {
                    let pen = crate::render::verses::Pen { dev: &self.dev, cache: &self.text, theme: &base };
                    t.visual.verses.show(v, crate::render::verses::Room { x: r.x, y: r.y, w: r.w, h: r.h, scale, size: *text }, *widths, &pen)?;
                }
                None => t.visual.verses.hide()?,
            }
        } else {
            t.visual.verses.hide()?;
        }
        if t.size.replace(size).is_none() {
            t.show();
        }
        Ok(())
    }

    /// The next frame of the moving row of tabs; the panel below is left alone.
    fn on_frame(&mut self) {
        let Some(clock) = &self.frames else { return };
        clock.taken();
        if self.size != SizeClass::Expanded {
            self.frames = None;
            return;
        }
        let open = self.tab_slide.frame(Instant::now());
        if open.is_none() {
            self.frames = None;
        }
        let island = &self.island();
        let (w, h) = island_size_dip(island, self.size);
        let sh = crate::layout::shoulder_dip(island, self.size);
        let full = RectF { x: sh, y: 0.0, w: w - 2.0 * sh, h };
        let s = self.monitor.scale;
        let top = ((w * s).ceil() as i32, self.row_px() as i32);
        let order: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
        let active = order[self.active];
        let theme = self.cfg.current.active_theme();
        let badges = badges(&self.panels);
        // The places to click are those of the last `redraw`: where the tabs are going.
        let res = draw_top(self.visual.content_surface(), top, &self.dev.dwrite, &self.text, theme, s, |p| {
            draw_row(p, full, &order, active, open, &badges, &mut Vec::new());
        });
        if let Err(e) = res {
            log::debug(&format!("tab frame failed: {e}"));
        }
    }

    /// The height of the row of tabs on the open island (whole pixels).
    fn row_px(&self) -> f32 {
        (TAB_ROW_END * self.monitor.scale).ceil()
    }

    /// The open panel is redrawn as often as it asks for.
    fn update_tick(&self) {
        let want = if self.size == SizeClass::Expanded { self.panels[self.active].tick_ms() } else { None };
        unsafe {
            if let Some(ms) = want {
                SetTimer(Some(self.hwnd()), TIMER_TICK, ms, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_TICK);
            }
            // (beside music the time is there too)
            let resting = matches!(self.size, SizeClass::Idle | SizeClass::Collapsed | SizeClass::Music);
            if resting && self.shown || !self.twins.is_empty() {
                let counting = self.panels.iter().any(|p| p.countdown().is_some());
                let song = self.panels.iter().find_map(|p| p.live()).map(|l| l.next_ms);
                let next = song.into_iter().chain(counting.then_some(COUNTDOWN_MS)).min().unwrap_or_else(clock::delay_now);
                SetTimer(Some(self.hwnd()), TIMER_IDLE, next, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_IDLE);
            }
        }
    }

    fn hide_bars(&mut self) {
        if !self.twins.iter().any(|t| t.visual.bars_shown()) {
            self.ears = None;
        }
        let _ = self.visual.set_bars(None);
        self.lyrics = None;
        let _ = self.visual.verses.hide();
    }

    /// The closed island is on its way: its content comes once the old one is gone.
    fn come_back_soon(&self) {
        unsafe {
            SetTimer(Some(self.hwnd()), TIMER_BACK, self.visual.fade_ms(FADE_OUT_MS) as u32, None);
        }
    }

    /// The closed island's lyrics come and go with the bars.
    fn update_lyrics(&mut self) {
        if !self.visual.bars_shown() && self.size != SizeClass::Expanded {
            let _ = self.visual.verses.hide();
            return;
        }
        let theme = self.cfg.current.active_theme();
        let pen = crate::render::verses::Pen { dev: &self.dev, cache: &self.text, theme };
        let done = match &self.lyrics {
            Some((v, r, widths, text)) => {
                let room = crate::render::verses::Room { x: r.x, y: r.y, w: r.w, h: r.h, scale: self.monitor.scale, size: *text };
                self.visual.verses.show(v, room, *widths, &pen)
            }
            None => self.visual.verses.hide(),
        };
        if let Err(e) = done {
            log::debug(&format!("lyrics failed: {e}"));
        }
    }

    /// Equaliser bars on the closed pill while something plays.
    fn update_bars(&mut self) {
        let live = self.panels.iter().find_map(|p| p.live());
        let show = matches!(self.size, SizeClass::Collapsed | SizeClass::Music) && !self.paused && self.presence != Presence::Hidden;
        let app = live.as_ref().map(|l| l.app.clone());
        let place = match (show, live) {
            (true, Some(l)) => {
                Some(bars_place(&self.cfg.current.island, self.size, self.monitor.scale, l.color))
            }
            _ => None,
        };
        // Listened to only while the bars are seen.
        let seen = place.is_some() || self.twins.iter().any(|t| t.visual.bars_shown());
        let app = app.filter(|_| seen);
        if self.ears.as_ref().map(|e| &e.app) != app.as_ref() {
            self.ears = app.map(|a| Ears::listen(&a, self.hwnd()));
        }
        if let Err(e) = self.visual.set_bars(place) {
            log::debug(&format!("bars failed: {e}"));
        }
        self.update_lyrics();
    }

    /// Gives an event to every panel; redraws if any of them changed.
    fn route_to_panels(&mut self, e: &AppEvent) {
        let hwnd = self.tx.hwnd();
        let before = self.panels.iter().find_map(|p| p.live()).map(|l| l.color);
        let mut changed = false;
        for p in self.panels.iter_mut() {
            let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
            changed |= p.on_event(e, &mut ctx);
        }
        let after = self.panels.iter().find_map(|p| p.live()).map(|l| l.color);
        // About to change size: drawn again once it has.
        if !self.rest_changed() {
            if needs_redraw(self.size, changed, before, after) {
                self.redraw();
            }
            self.update_bars();
        }
        self.refresh_rest();
        let popups: Vec<PopupKind> = self.panels.iter_mut().flat_map(|p| p.take_popups()).collect();
        for k in popups {
            self.push_popup(k);
        }
    }

    fn expand(&mut self) {
        if self.paused || self.presence == Presence::Hidden || self.size == SizeClass::Expanded {
            return;
        }
        self.tab_slide = TabSlide::default();
        // Reminders behind the one showing come once it is closed again.
        self.waiting.extend(self.popups.clear());
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
        }
        overlay::set_click_through(self.hwnd(), false);
        let _ = self.visual.set_content_opacity(0.0);
        self.hide_bars();
        self.end_stretch();
        self.visual.hold_glass();
        if let Err(e) = self.place(SizeClass::Expanded, true) {
            self.visual.release_glass();
            log::debug(&format!("expand failed: {e}"));
            return;
        }
        self.with_active(|p, ctx| p.on_open(ctx));
        self.redraw();
        self.look_at_wallpaper(false);
        let _ = self.visual.fade_content(1.0, FADE_IN_MS, FADE_IN_DELAY_MS);
        self.visual.release_glass();
    }

    fn collapse(&mut self) {
        self.collapse_pending = false;
        self.held_until = None;
        if self.size != SizeClass::Expanded {
            return;
        }
        self.finish_going();
        overlay::set_click_through(self.hwnd(), true);
        self.end_tab_drag();
        self.grab = None;
        self.trim_window();
        self.dragging = None;
        self.press = None;
        self.pressed_in = false;
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_TICK);
        }
        let _ = self.visual.fade_content(0.0, FADE_OUT_MS, 0);
        self.with_active(|p, ctx| p.on_close(ctx));
        self.keyboard.release();
        self.keep_tab();
        if let Err(e) = self.place(self.rest_size(), true) {
            log::debug(&format!("collapse failed: {e}"));
        }
        let inside = self.cursor_inside();
        self.dwell.closed(inside);
        self.come_back_soon();
        if self.called {
            // Over a fullscreen app it goes again once it has shrunk.
            unsafe {
                SetTimer(Some(self.hwnd()), TIMER_GONE, self.visual.closed_ms(), None);
            }
        }
    }

    /// Runs `f` on the active panel with a context.
    fn with_active<R>(&mut self, f: impl FnOnce(&mut dyn Panel, &mut Ctx) -> R) -> R {
        let hwnd = self.tx.hwnd();
        let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
        f(self.panels[self.active].as_mut(), &mut ctx)
    }

    /// The dock's battery was clicked: the notch's Quick Controls, or
    /// Windows' own quick settings when the notch can't show them.
    fn open_controls(&mut self) {
        let tab = self.panels.iter().position(|p| p.id() == PanelId::Controls);
        let can = tab.is_some() && !self.paused && self.presence != Presence::Hidden;
        let open = self.size == SizeClass::Expanded;
        match (controls_action(can), tab) {
            // A second click closes it, like Windows' own quick settings.
            (ControlsAction::Notch, Some(idx)) if open && self.active == idx => self.collapse(),
            (ControlsAction::Notch, Some(_)) if open => self.select_tab(PanelId::Controls),
            (ControlsAction::Notch, Some(idx)) => {
                // Collapsed: open straight onto the tab (expand opens it).
                self.active = idx;
                self.expand();
                if self.size == SizeClass::Expanded {
                    self.held_until = Some(unsafe { GetTickCount64() } + DOCK_HOLD_MS);
                }
            }
            _ => crate::controls::system::send_keys(&[VK_LWIN.0, u16::from(b'A')]),
        }
    }

    /// Opened by the pointer: the tab last used, or a notification's own while one shows.
    fn pick_first_tab(&mut self, now: u64) {
        let ids: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
        let to = tab_on_open(self.popups.current(now), &ids, self.active);
        if to != self.active {
            self.back_to = Some(ids[self.active]);
        }
        self.active = to;
    }

    /// Closed: the tab to open next time, also after a restart.
    fn keep_tab(&mut self) {
        if let Some(i) = self.back_to.take().and_then(|id| self.panels.iter().position(|p| p.id() == id)) {
            self.active = i;
        }
        let id = self.panels[self.active].id();
        if self.kept_tab != Some(id) {
            self.kept_tab = Some(id);
            if let Err(e) = crate::kept::save(&config::data_dir().join(TAB_FILE), &id.config_name()) {
                log::debug(&format!("keeping the tab failed: {e}"));
            }
        }
    }

    /// Wheel steps towards the next tab (`delta` > 0) or the one before.
    fn turn_tabs(&mut self, delta: i32) {
        let step = self.tab_wheel.turn(delta);
        let to = step_tab(self.active, self.panels.len(), step);
        if to != self.active {
            self.select_tab(self.panels[to].id());
        }
    }

    fn select_tab(&mut self, id: PanelId) {
        self.back_to = None;
        let Some(idx) = self.panels.iter().position(|p| p.id() == id) else { return };
        if idx == self.active {
            return;
        }
        self.finish_going();
        self.with_active(|p, ctx| p.on_close(ctx));
        let old = std::mem::replace(&mut self.active, idx);
        self.with_active(|p, ctx| p.on_open(ctx));
        // After `on_open`, which may take a while: nothing moves until the new panel can be drawn.
        if self.size == SizeClass::Expanded {
            if !matches!(self.tab_drag, Some((_, _, true))) {
                self.tab_slide.start(old, idx, self.panels.len(), Instant::now());
            }
            let by = (PAGE_SLIDE * self.monitor.scale).round();
            if let Err(e) = self.visual.turn_page(&self.dev, self.row_px(), if idx > old { by } else { -by }) {
                log::debug(&format!("page turn failed: {e}"));
            }
        }
        self.redraw();
        let now = Instant::now();
        self.tab_slide.begin(now);
        if self.tab_slide.frame(now).is_some() && self.frames.is_none() {
            self.frames = Some(FrameClock::start(self.hwnd()));
        }
    }

    /// Moves the pressed tab to the place under the pointer.
    fn drag_tab(&mut self, x: f32) {
        let Some((id, start, moved)) = self.tab_drag else { return };
        // A shaky click is still a click.
        if !moved && (x - start).abs() < 6.0 {
            return;
        }
        self.tab_drag = Some((id, start, true));
        self.tab_slide = TabSlide::default();
        // The dragged tab is the open one, so the island comes back to it.
        if !moved {
            self.select_tab(id);
        }
        let under = self.hits.iter().find_map(|h| match h.action {
            Action::SelectTab(t) if x >= h.rect.x && x < h.rect.x + h.rect.w => Some(t),
            _ => None,
        });
        let at = |t| self.panels.iter().position(|p| p.id() == t);
        let (Some(from), Some(to)) = (at(id), under.and_then(at)) else { return };
        if from == to {
            return;
        }
        let active = self.panels[self.active].id();
        let panel = self.panels.remove(from);
        self.panels.insert(to, panel);
        self.active = self.panels.iter().position(|p| p.id() == active).unwrap_or(0);
        self.redraw();
    }

    /// Lets go of a tab and saves the new order; whether it had been dragged.
    fn end_tab_drag(&mut self) -> bool {
        let Some((_, _, moved)) = self.tab_drag.take() else { return false };
        if moved {
            let shown: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
            let list = crate::panels::reordered(&self.cfg.current.panels, &shown);
            let toml = crate::settings::edit::toml_array(&list);
            let version = config::PANELS_VERSION.to_string();
            match crate::settings::edit::save_keys("", &[("panels", &toml), ("panels_version", &version)]) {
                Ok(_) => {
                    self.cfg.current.panels = list;
                    crate::settings::window::reread();
                }
                Err(e) => log::debug(&e),
            }
        }
        moved
    }

    /// A mouse message's point, from the island's top-left (pixels).
    fn island_px(&self, lparam: LPARAM) -> (i32, i32) {
        let (ox, oy) = self.island_origin();
        ((lparam.0 & 0xFFFF) as i16 as i32 - ox, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 - oy)
    }

    fn dip_from_lparam(&self, lparam: LPARAM) -> (f32, f32) {
        let (x, y) = self.island_px(lparam);
        (x as f32 / self.monitor.scale, y as f32 / self.monitor.scale)
    }

    /// Whether a point on the open island (DIP) is on its grip.
    fn on_grip(&self, x: f32, y: f32) -> bool {
        let (w, h) = island_size_dip(&self.island(), self.size);
        y > h - GRIP_H && (x - w / 2.0).abs() < GRIP.0
    }

    /// The mouse cursor for a client point (physical px).
    fn cursor_at(&mut self, x: i32, y: i32) -> Cursor {
        if self.size.is_popup() {
            let ((ox, oy), s) = (self.island_origin(), self.monitor.scale);
            if hit_test(&self.hits, (x - ox) as f32 / s, (y - oy) as f32 / s).is_some() {
                return Cursor::Hand;
            }
            let now = self.popups.current(Self::now_ms());
            return Cursor::over(app_of_popup(now).is_some() || path_of_popup(now).is_some());
        }
        if self.size != SizeClass::Expanded {
            return Cursor::Arrow;
        }
        let ((ox, oy), s) = (self.island_origin(), self.monitor.scale);
        let (x, y) = ((x - ox) as f32 / s, (y - oy) as f32 / s);
        if self.on_grip(x, y) {
            return Cursor::UpDown;
        }
        match hit_test(&self.hits, x, y) {
            Some(h) => cursor_of(&h.action),
            None if self.panels[self.active].over_text(x, y) => Cursor::Text,
            None => Cursor::Arrow,
        }
    }

    fn drag_to(&mut self, x: f32, done: bool) {
        let Some((r, base)) = &self.dragging else { return };
        let f = ((x - r.x) / r.w).clamp(0.0, 1.0);
        let a = drag_action(base, f, done);
        self.panel_action(&a);
    }

    /// Does what waited for its rows to slide away; before anything else
    /// touches the panel.
    fn finish_going(&mut self) {
        let Some((panel, a, _)) = self.going.take() else { return };
        motion::left();
        let hwnd = self.tx.hwnd();
        let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
        self.panels[panel].on_action(&a, &mut ctx);
    }

    /// The open panel turned to another of its pages: it comes in from the
    /// side, as another tab's does. The island is to be redrawn right after.
    fn turn_to_page(&mut self, before: i64) {
        let after = self.panels[self.active].page();
        if after == before || self.size != SizeClass::Expanded || !self.shown || self.frames.is_some() {
            return;
        }
        let by = (PAGE_SLIDE * self.monitor.scale).round();
        if let Err(e) = self.visual.turn_page(&self.dev, self.row_px(), if after > before { by } else { -by }) {
            log::debug(&format!("page turn failed: {e}"));
        }
    }

    fn panel_action(&mut self, a: &Action) {
        if self.with_active(|p, ctx| p.on_action(a, ctx)) {
            self.redraw();
        }
    }

    fn on_click(&mut self, x_px: i32, y_px: i32) {
        let s = self.monitor.scale;
        let Some(hit) = hit_test(&self.hits, x_px as f32 / s, y_px as f32 / s).cloned() else { return };
        let before = (self.active, self.panels[self.active].page());
        let redraw = match &hit.action {
            Action::SelectTab(id) => {
                self.select_tab(*id);
                // Clicked to search: type at once.
                *id == PanelId::Search && self.with_active(|p, ctx| p.on_action(&Action::Search(SearchAction::Focus), ctx))
            }
            Action::Update => {
                self.install_update();
                false
            }
            Action::OpenSettings => {
                self.open_settings();
                // Out of the way of the window that just came up.
                self.collapse();
                false
            }
            // One thing at a time: its row is still on its way out.
            _ if self.going.is_some() => false,
            a => {
                let gone = self.panels[self.active].removes(a);
                if gone.is_empty() {
                    self.with_active(|p, ctx| p.on_action(a, ctx))
                } else {
                    let now = Self::now_ms();
                    for (list, key) in gone {
                        motion::leave(list, key, now);
                    }
                    self.going = Some((self.active, a.clone(), now + motion::SLIDE_MS));
                    true
                }
            }
        };
        if redraw {
            if before.0 == self.active {
                self.turn_to_page(before.1);
            }
            self.redraw();
        }
    }

    pub fn on_event(&mut self, e: AppEvent) {
        taskbar::on_event(&e);
        // The Quick Controls tab shows these too.
        if matches!(e, AppEvent::Volume { .. } | AppEvent::MicMuted(_) | AppEvent::Brightness(_)) {
            self.route_to_panels(&e);
        }
        match e {
            AppEvent::ConfigChanged => self.reload_config(),
            AppEvent::WorkArea => {
                self.follow_work_area();
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_AREA, AREA_AGAIN_MS, None);
                }
            }
            AppEvent::Run(cmd) => self.run_tray(cmd),
            AppEvent::OpenControls => self.open_controls(),
            AppEvent::CloseIsland => self.collapse(),
            AppEvent::Tool(n) => {
                self.on_tool(&n);
                self.route_to_panels(&AppEvent::Tool(n));
            }
            AppEvent::Shelf(n) => {
                self.on_shelf(&n);
                self.route_to_panels(&AppEvent::Shelf(n));
            }
            AppEvent::Screenshot { whole } => {
                self.collapse();
                self.shot_whole = whole;
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_SHOT, SHOT_WAIT_MS, None);
                }
            }
            AppEvent::Preview(n) => {
                if let Some(p) = &mut self.preview {
                    p.on_news(n, &self.dev, self.cfg.current.active_theme());
                }
            }
            AppEvent::Files => self.route_to_panels(&AppEvent::Files),
            AppEvent::Done { title, detail, path } => {
                if self.cfg.current.popups.done {
                    self.push_popup(PopupKind::Done { title, detail, path });
                }
            }
            AppEvent::Newer(exe) => self.hand_over(&exe),
            AppEvent::Look => {
                if self.cfg.reload(&self.config_text).is_ok() {
                    self.apply_config();
                }
                // (the text size)
                self.refresh_monitor();
                crate::settings::window::reread();
            }
            AppEvent::WallpaperColours => self.on_wallpaper_colours(),
            AppEvent::AppIcon { aumid, size, pixels } => {
                crate::ui::app_icons::add(&self.dev, aumid, size, &pixels);
                self.redraw();
            }
            AppEvent::Update(s) => self.on_update(s),
            AppEvent::Identity(ref how) => {
                self.on_identity(how);
                self.route_to_panels(&e);
            }
            AppEvent::ShowRequested => self.set_paused(false),
            AppEvent::ConfigError(e) => {
                log::debug(&format!("config.toml: {e}"));
                self.push_popup(PopupKind::Error(e.to_string()));
            }
            AppEvent::AudioDeviceChanged => {
                if let Some(a) = &mut self.audio {
                    a.rebind();
                }
            }
            AppEvent::Volume { level, muted } if self.cfg.current.popups.volume => {
                self.push_popup(PopupKind::Volume { level, muted });
            }
            AppEvent::MicMuted(m) if self.cfg.current.popups.mic => self.push_popup(PopupKind::Mic(m)),
            AppEvent::CapsLock(on) if self.cfg.current.popups.caps_lock => self.push_popup(PopupKind::Caps(on)),
            AppEvent::NumLock(on) if self.cfg.current.popups.num_lock => self.push_popup(PopupKind::Num(on)),
            AppEvent::ScrollLock(on) if self.cfg.current.popups.scroll_lock => self.push_popup(PopupKind::Scroll(on)),
            AppEvent::Insert(on) if self.cfg.current.popups.insert => self.push_popup(PopupKind::Insert(on)),
            AppEvent::Brightness(b) if self.cfg.current.popups.brightness => {
                self.push_popup(PopupKind::Brightness(b));
            }
            AppEvent::BluetoothConnected { name, battery } if self.cfg.current.popups.bluetooth => {
                self.push_popup(PopupKind::Bluetooth { name, battery });
            }
            AppEvent::Health(kind) => self.push_popup(PopupKind::Health(kind)),
            AppEvent::Media(_)
            | AppEvent::MusicSite { .. }
            | AppEvent::Lyrics { .. }
            | AppEvent::Weather { .. }
            | AppEvent::TimerEnded(_)
            | AppEvent::Clock(_)
            | AppEvent::ReminderDue
            | AppEvent::CalendarsChanged
            | AppEvent::EventSoon { .. }
            | AppEvent::Wallpaper(_)
            | AppEvent::DailyWallpaper
            | AppEvent::Search(_)
            | AppEvent::TaskSample(_)
            | AppEvent::Terminal
            | AppEvent::Translated { .. }
            | AppEvent::ClipboardChanged
            | AppEvent::Notifications(_)
            | AppEvent::NotificationAccess(_)
            | AppEvent::Controls(_) => self.route_to_panels(&e),
            AppEvent::Volume { .. }
            | AppEvent::MicMuted(_)
            | AppEvent::CapsLock(_)
            | AppEvent::NumLock(_)
            | AppEvent::ScrollLock(_)
            | AppEvent::Insert(_)
            | AppEvent::Brightness(_)
            | AppEvent::BluetoothConnected { .. }
            | AppEvent::TrayChanged => {}
        }
    }

    /// Re-reads config.toml; on a parse error the last good config stays.
    fn reload_config(&mut self) {
        let text = read_config_text();
        if text == self.config_text {
            return;
        }
        self.config_text = text;
        if let Err(e) = self.cfg.reload(&self.config_text) {
            self.on_event(AppEvent::ConfigError(e));
            return;
        }
        self.apply_config();
        self.apply_autostart();
        self.look_at_wallpaper(false);
    }

    /// The desktop's picture has other colours: the config means them now.
    fn on_wallpaper_colours(&mut self) {
        if self.cfg.reload(&self.config_text).is_ok() && [config::WALLPAPER_THEME, config::RUSTYFILES_THEME].contains(&self.cfg.current.theme.as_str()) {
            self.apply_config();
        }
        crate::settings::window::reread();
    }

    /// Looks whether the island's colours still are the desktop's.
    fn look_at_wallpaper(&self, changed: bool) {
        if self.cfg.current.theme == config::WALLPAPER_THEME {
            crate::wallpaper::colours::look(changed, self.tx.clone());
        }
    }

    fn apply_autostart(&self) {
        if let Err(e) = crate::autostart::apply(self.cfg.current.general.start_with_windows) {
            log::debug(&format!("start with windows failed: {e}"));
        }
    }

    /// The island's theme, its tint leaning towards the music's colour
    /// while it plays (with that option on).
    fn island_theme(&self) -> crate::config::Theme {
        dressed(self.cfg.current.active_theme().clone(), self.tinted, self.solid_now)
    }

    fn set_island_theme(&mut self) {
        if let Err(e) = self.visual.set_theme(&self.island_theme()) {
            log::debug(&format!("theme failed: {e}"));
        }
    }

    /// Tints the island with the playing music's colour, or stops.
    fn follow_music_colour(&mut self, live: Option<crate::config::Rgba>) {
        let want = music_colour(live, self.cfg.current.music.tint, self.size);
        let solid = solid_closed(self.cfg.current.island.solid, self.size);
        if want != self.tinted || solid != self.solid_now {
            self.tinted = want;
            self.solid_now = solid;
            self.set_island_theme();
        }
    }

    fn apply_config(&mut self) {
        // Settings may have switched it already; the words are drawn again below.
        if crate::i18n::apply(&self.cfg.current.general.language) {
            // Changed in the file: an open Settings window follows too.
            crate::settings::window::reread();
        }
        self.set_island_theme();
        crate::calendar::feeds::set_notes(self.cfg.current.calendar.notes);
        crate::music::session::set_player(&self.cfg.current.music.player);
        self.tray.set_visible(tray_visible(&self.cfg.current));
        let cfg = &self.cfg.current;
        taskbar::sync(cfg, &self.dev, &self.tx);
        let new_order = panel_ids(cfg);
        let old_order: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
        if new_order != old_order {
            self.tab_slide = TabSlide::default();
            let active_id = old_order.get(self.active).copied();
            let old = std::mem::take(&mut self.panels);
            self.panels = arrange_panels(&new_order, old, &self.tx);
            self.active = active_id.and_then(|id| self.panels.iter().position(|p| p.id() == id)).unwrap_or(0);
        }
        self.update_foreground_watch();
        self.tell_tabs();
        // What a tab shows on the closed island may depend on them; its size comes next.
        let hwnd = self.tx.hwnd();
        for p in self.panels.iter_mut() {
            p.on_event(&AppEvent::ConfigChanged, &mut Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev });
        }
        self.presence = self.compute_presence();
        if self.size != SizeClass::Expanded {
            self.size = self.rest_size();
        }
        self.refresh_monitor();
        self.apply_visibility();
        self.update_sources();
        self.redraw();
        // (none on an open island or a popup)
        self.update_bars();
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        taskbar::set_paused(paused);
        if paused {
            self.collapse();
        }
        self.update_open_key();
        self.apply_visibility();
        self.refresh_rest();
    }

    /// Shows/hides the window for pause, fullscreen and `always_hide`, and runs
    /// the poll while the island can open here or on another screen.
    fn apply_visibility(&mut self) {
        let can_open = !self.paused && self.presence != Presence::Hidden;
        self.update_volume_keys();
        self.update_handle();
        let was_shown = self.shown;
        self.show_window(self.seen_at(self.size));
        if self.shown && !was_shown {
            self.redraw();
        }
        self.update_twins();
        self.set_polling(poll_every(self.paused, self.presence == Presence::Hidden, self.on_every_screen()));
        // Notifications are still looked for when they show over the app that hides it.
        let wanted = can_open || (!self.paused && self.cfg.current.popups.over_fullscreen);
        for p in self.panels.iter_mut() {
            p.on_visibility(wanted);
        }
    }

    /// Whether notifications and reminders show though the island is hidden
    /// for a fullscreen app. A game that holds the screen would minimise.
    fn popups_over_fullscreen(&self) -> bool {
        self.cfg.current.popups.over_fullscreen && !monitors::window_would_minimise_game()
    }

    /// Whether the island is on the screen at `size`.
    fn seen_at(&self, size: SizeClass) -> bool {
        let there = self.presence != Presence::Hidden || (size.is_popup() && self.popups_over_fullscreen());
        seen(!self.paused && there, self.cfg.current.island.always_hide, size)
    }

    /// Puts the window on the screen or takes it off. Off, it costs no GPU
    /// time: Windows composes nothing for it, the glass engine leaves hidden
    /// windows out and `redraw` does nothing.
    fn show_window(&mut self, show: bool) {
        if show == self.shown {
            return;
        }
        self.shown = show;
        let _ = self.visual.set_visible(show);
        unsafe {
            let _ = ShowWindow(self.hwnd(), if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        if show {
            // Others that stay on top may have come over it since.
            unsafe {
                let _ = SetWindowPos(self.hwnd(), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            // The glass's last picture is from before it was hidden.
            rf_glass::shown(self.hwnd().0 as isize);
        } else {
            // It may have been fading out.
            let _ = self.visual.set_content_opacity(1.0);
            self.update_tick();
        }
    }

    /// Whether the island is still on the screen only to finish closing
    /// (`always_hide`).
    fn closing_to_nothing(&self) -> bool {
        self.shown && !self.seen_at(self.size)
    }

    /// Looks at the pointer every `ms`; 0: not at all.
    fn set_polling(&mut self, ms: u32) {
        if ms == self.polling {
            return;
        }
        self.polling = ms;
        unsafe {
            if ms > 0 {
                SetTimer(Some(self.hwnd()), TIMER_POLL, ms, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_POLL);
            }
        }
    }

    fn refresh_monitor(&mut self) {
        self.monitor_count = monitors::enumerate().len();
        if let Some(m) = choose_monitor(&self.cfg.current) {
            self.monitor = m;
        }
        // There may be less room now.
        let (min, max) = self.pull_range();
        if let Some(s) = &mut self.stretch {
            s.h = s.h.clamp(min, max);
            s.room = s.room.clamp(s.h, max);
        }
        if let Err(e) = self.resize_content().and_then(|_| self.place(self.size, false)) {
            log::debug(&format!("place failed: {e}"));
        }
        self.redraw();
    }

    /// Dragged files go to the tabs there are.
    fn tell_tabs(&self) {
        let has = |id| self.panels.iter().any(|p| p.id() == id);
        crate::shelf::drop::set_tabs(has(PanelId::Shelf), has(PanelId::Tools));
    }

    /// Foreground hooks run only when something depends on them.
    fn update_foreground_watch(&self) {
        let i = &self.cfg.current.island;
        if i.hide_in_fullscreen || i.dodge != Dodge::Off || taskbar::enabled() {
            foreground::start(self.hwnd());
        } else {
            foreground::stop();
        }
    }

    fn compute_presence(&self) -> Presence {
        match self.presence_on(self.monitor.rect) {
            Presence::Hidden if self.called => Presence::Slim,
            p => p,
        }
    }

    fn presence_on(&self, screen: RectI) -> Presence {
        let cfg = &self.cfg.current.island;
        let (fullscreen, maximized) = foreground::screen_state(&foreground::app_windows(screen), screen);
        presence(fullscreen, maximized, cfg)
    }

    fn on_foreground(&mut self) {
        if !self.twins.is_empty() {
            self.update_twins();
        }
        let new = self.compute_presence();
        if new == self.presence {
            return;
        }
        let was_hidden = self.presence == Presence::Hidden;
        self.presence = new;
        if new == Presence::Hidden {
            self.collapse();
        } else if self.size != SizeClass::Expanded {
            let _ = self.visual.fade_content(0.0, FADE_OUT_MS, 0);
            // Coming back from hidden: jump, don't animate from a stale shape.
            if let Err(e) = self.place(self.rest_size(), !was_hidden) {
                log::debug(&format!("presence place failed: {e}"));
            }
            if was_hidden {
                self.redraw();
                let _ = self.visual.set_content_opacity(1.0);
            }
            self.come_back_soon();
        }
        self.hide_bars();
        self.apply_visibility();
    }

    /// Cursor poll: hover dwell opens the island; follows the cursor across
    /// monitors while closed; collapses if the cursor left without a leave event.
    fn on_poll(&mut self) {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return;
        }
        if self.dragging.is_some() || self.tab_drag.is_some() || self.pressed_in || self.grab.is_some() || self.picker.is_some() {
            return;
        }
        let inside = self.hot_zone().contains(pt.x, pt.y);
        let now = unsafe { GetTickCount64() };
        let delay = self.cfg.current.island.hover_delay_ms;
        if self.size == SizeClass::Expanded {
            self.dwell.update(inside, now, delay);
            // Clicked elsewhere: done with it.
            let left = self.keyboard.active() && !self.keyboard.has_keyboard();
            if inside || left {
                self.held_until = None;
            }
            if !inside && !self.collapse_pending && !held_open(self.held_until, now) && !self.panels[self.active].holds_open() {
                self.schedule_collapse();
            }
            return;
        }
        let hidden = self.presence == Presence::Hidden;
        let using = !hidden && self.over_popup_buttons(pt);
        if using {
            self.popups.hold(now, IN_USE_MS);
        }
        if !hidden && !self.away() && self.dwell.update(inside && !using, now, delay) {
            self.pick_first_tab(now);
            self.expand();
            return;
        }
        if !self.called && !self.waiting.is_empty() && (!hidden || self.popups_over_fullscreen()) {
            self.show_waiting();
        }
        let follow = matches!(self.cfg.current.general.follow, FollowMode::Follow | FollowMode::Every);
        // Not while it closes: moving it to the other screen would cut that short.
        if follow && self.monitor_count > 1 && !inside && !self.closing_to_nothing() {
            if let Some(m) = monitors::cursor_monitor() {
                if m.id != self.monitor.id {
                    self.refresh_monitor();
                    self.on_foreground();
                    return;
                }
            }
        }
        // Not every end of fullscreen is told: only the front window's app is listened to.
        if hidden && now >= self.hidden_look + HIDDEN_LOOK_MS {
            self.hidden_look = now;
            self.on_foreground();
        }
    }

    fn schedule_collapse(&mut self) {
        self.collapse_pending = true;
        let delay = self.cfg.current.island.collapse_delay_ms;
        unsafe {
            SetTimer(Some(self.hwnd()), TIMER_COLLAPSE, delay, None);
        }
    }

    fn open_settings(&self) {
        crate::settings::window::open(&self.dev);
        // For the card of the theme made from it.
        crate::wallpaper::colours::look(false, self.tx.clone());
    }

    fn run_tray(&mut self, cmd: TrayCommand) {
        match cmd {
            TrayCommand::OpenSettings => self.open_settings(),
            TrayCommand::TogglePause => self.set_paused(!self.paused),
            TrayCommand::Restart => {
                if let Ok(exe) = std::env::current_exe() {
                    self.hand_over(&exe);
                }
            }
            TrayCommand::Quit => self.quit(),
            TrayCommand::Update => self.install_update(),
            TrayCommand::ShowWindowsTaskbar => match crate::settings::edit::save_key("taskbar", "enabled", "false") {
                // Act at once; the config watcher's reload then finds nothing to change.
                Ok(cfg) => taskbar::sync(&cfg, &self.dev, &self.tx),
                Err(e) => {
                    log::debug(&format!("taskbar off failed: {e}"));
                    self.push_popup(PopupKind::Error(e));
                }
            },
        }
    }

    /// The setup takes over, and starts the new version.
    fn install_update(&mut self) {
        match update::install() {
            Ok(()) => self.quit(),
            Err(e) => self.push_popup(PopupKind::Error(e)),
        }
    }

    fn on_update(&mut self, s: Status) {
        let version = match &s {
            Status::Ready(o) => o.version.clone(),
            _ => String::new(),
        };
        if update::note(s) {
            self.note(GLYPH_UPDATE, tr("Update ready"), &trf("{}: open the island and click Update", &[&version]));
        }
        crate::settings::window::refresh();
        self.redraw();
    }

    /// Notifications were set up, or not.
    fn on_identity(&mut self, how: &Outcome) {
        match how {
            // It counts from the next start on.
            Outcome::Done => self.run_tray(TrayCommand::Restart),
            Outcome::Declined => self.note(GLYPH_BELL_OFF, tr("Not set up"), tr("Permission wasn't given")),
            Outcome::Failed(e) => self.push_popup(PopupKind::Error(trf("Notifications couldn't be set up: {}", &[e]))),
        }
    }

    /// Not at once: destroying the window frees what is running here.
    /// Starts `exe` in place of this process, which it waits for (`AFTER_ARG`); one that does not start changes nothing.
    fn hand_over(&mut self, exe: &std::path::Path) {
        match std::process::Command::new(exe).args([crate::AFTER_ARG, &std::process::id().to_string()]).spawn() {
            Ok(_) => {
                let _ = unsafe { CloseHandle(self.mutex) };
                self.mutex = HANDLE::default();
                self.quit();
            }
            Err(e) => log::debug(&format!("{} did not start: {e}", exe.display())),
        }
    }

    fn quit(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd()), WM_APP_QUIT, WPARAM(0), LPARAM(0));
        }
    }

    /// The tray icon's menu, at the cursor.
    fn show_app_menu(&mut self) {
        if let Some(cmd) = self.tray.show_menu(self.paused, taskbar::enabled(), matches!(update::status(), Status::Ready(_)), crate::window::tray::wants_dark_menu(self.cfg.current.active_theme())) {
            self.run_tray(cmd);
        }
    }

    fn track_leave(&mut self) {
        if self.tracking_leave {
            return;
        }
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd(),
            dwHoverTime: 0,
        };
        self.tracking_leave = unsafe { TrackMouseEvent(&mut tme).is_ok() };
    }

    /// The area that counts as "on the island" right now.
    fn hot_zone(&self) -> RectI {
        if self.size == SizeClass::Expanded {
            hover_zone(self.target_rect, self.area.top)
        } else {
            let px = |d: f32| (d * self.monitor.scale).round() as i32;
            let island = &self.cfg.current.island;
            let unseen = island.always_hide && !self.size.is_popup();
            let at = if unseen { crate::layout::unseen_rect(self.area, self.monitor.scale, island, monitors::one_above(self.monitor.rect)) } else { self.target_rect };
            catch_zone(at, self.area.top, self.monitor.rect.top, px(BAR_CLEAR_DIP), px(BAR_CATCH_DIP))
        }
    }

    fn cursor_inside(&self) -> bool {
        let mut pt = POINT::default();
        unsafe { GetCursorPos(&mut pt).is_ok() && self.hot_zone().contains(pt.x, pt.y) }
    }

    /// Returns `Some` when the message was fully handled.
    pub fn handle_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APP_EVENT => {
                while let Ok(e) = self.rx.try_recv() {
                    self.on_event(e);
                }
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE => {
                // Transparency effects switched on/off: glass or dense tint.
                self.set_island_theme();
                if wparam.0 == SPI_SETDESKWALLPAPER.0 as usize {
                    self.look_at_wallpaper(true);
                }
                // A bar along the top came, went or moved: the island goes below it.
                if wparam.0 == windows::Win32::UI::WindowsAndMessaging::SPI_SETWORKAREA.0 as usize {
                    self.follow_work_area();
                }
                None
            }
            WM_APP_SHOW => {
                self.set_paused(false);
                if wparam.0 == 1 {
                    self.open_settings();
                }
                Some(LRESULT(0))
            }
            WM_APP_TWINS => {
                self.update_twins();
                Some(LRESULT(0))
            }
            WM_APP_PULL => {
                self.pull_back();
                Some(LRESULT(0))
            }
            WM_APP_LEVELS => {
                let levels = self.ears.as_ref().filter(|_| wparam.0 != 0).map(|e| e.levels());
                let all = std::iter::once(&mut self.visual).chain(self.twins.iter_mut().map(|t| &mut t.visual));
                let done = all.map(|v| match levels {
                    Some(l) => v.move_bars(l),
                    None => v.wave_bars(),
                }).collect::<Result<()>>();
                if let Err(e) = done {
                    log::debug(&format!("moving the bars failed: {e}"));
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_BACK => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_BACK);
                }
                // With `always_hide` it has to have closed first (`TIMER_GONE`).
                if self.size != SizeClass::Expanded && !self.size.is_popup() && !self.closing_to_nothing() {
                    self.finish_shrink();
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_GONE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_GONE);
                }
                if self.closing_to_nothing() {
                    self.finish_shrink();
                }
                if self.called && self.size != SizeClass::Expanded {
                    self.called = false;
                    self.on_foreground();
                }
                Some(LRESULT(0))
            }
            WM_APP_GLASS => {
                self.visual.set_glass(wparam.0 != 0);
                self.set_island_theme();
                Some(LRESULT(0))
            }
            WM_APP_FRAME => {
                self.on_frame();
                if let Some(clock) = &self.sliding {
                    clock.taken();
                    self.on_leaving();
                }
                Some(LRESULT(0))
            }
            WM_APP_ANIM_DONE => {
                // Cut short by the closing, the opening is done too: the island
                // isn't hidden before it has closed.
                if self.visual.is_last_shape(wparam.0) && self.size != SizeClass::Expanded {
                    self.end_stretch();
                }
                if self.visual.is_last_shape(wparam.0) || !self.closing_to_nothing() {
                    self.finish_shrink();
                }
                Some(LRESULT(0))
            }
            WM_APP_FOREGROUND => {
                // Once more in a moment: some change after they have said so.
                self.recheck_looks = RECHECK_LOOKS;
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_SETTLE, SETTLE_MS, None);
                    SetTimer(Some(self.hwnd()), TIMER_RECHECK, RECHECK_MS, None);
                }
                self.on_foreground();
                taskbar::on_foreground();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.dip_from_lparam(lparam);
                // A mouse may drag a tab; a finger swipes between them.
                if self.size == SizeClass::Expanded && y < TAB_ROW_HEIGHT && !touch::from_finger() {
                    if let Some(Action::SelectTab(id)) = hit_test(&self.hits, x, y).map(|h| h.action.clone()) {
                        self.tab_drag = Some((id, x, false));
                        self.press = None;
                        self.touch = None;
                        unsafe {
                            SetCapture(self.hwnd());
                        }
                        return Some(LRESULT(0));
                    }
                }
                if self.size == SizeClass::Expanded && !touch::from_finger() && self.on_grip(x, y) {
                    self.take_hold(true);
                    return Some(LRESULT(0));
                }
                if let Some(h) = hit_test(&self.hits, x, y).filter(|h| h.drag).cloned() {
                    unsafe {
                        SetCapture(self.hwnd());
                    }
                    self.dragging = Some((h.rect, h.action.clone()));
                    self.drag_to(x, false);
                }
                self.press = hit_test(&self.hits, x, y).and_then(|h| drag_out(&h.action)).map(|a| (x, y, a));
                if self.dragging.is_none() && self.size == SizeClass::Expanded && self.with_active(|p, ctx| p.on_press(x, y, ctx)) {
                    unsafe {
                        SetCapture(self.hwnd());
                    }
                    self.pressed_in = true;
                    self.redraw();
                }
                // Any free spot of the open island takes hold of it.
                let free = self.dragging.is_none() && !self.pressed_in && hit_test(&self.hits, x, y).is_none();
                if self.size == SizeClass::Expanded && !touch::from_finger() && free {
                    self.take_hold(false);
                    return Some(LRESULT(0));
                }
                self.touch = None;
                // A finger may swipe or scroll: it doesn't drag items out.
                if self.size == SizeClass::Expanded && self.dragging.is_none() && !self.pressed_in && touch::from_finger() {
                    self.press = None;
                    self.touch = Some(TouchDrag::new(x, y, y < TAB_ROW_HEIGHT));
                    unsafe {
                        SetCapture(self.hwnd());
                    }
                }
                Some(LRESULT(0))
            }
            WM_CLIPBOARDUPDATE => {
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_CLIP, CLIP_SETTLE_MS, None);
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_AREA => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_AREA);
                }
                self.follow_work_area();
                None
            }
            WM_TIMER if wparam.0 == TIMER_IDLE => {
                // The next minute (redrawing sets the timer again).
                self.redraw();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_RECHECK => {
                self.recheck_looks = self.recheck_looks.saturating_sub(1);
                if self.recheck_looks == 0 {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd()), TIMER_RECHECK);
                    }
                }
                self.on_foreground();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_SETTLE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_SETTLE);
                }
                self.on_foreground();
                taskbar::on_foreground();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_DAILY => {
                self.route_to_panels(&AppEvent::DailyWallpaper);
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_CLIP => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_CLIP);
                }
                self.route_to_panels(&AppEvent::ClipboardChanged);
                Some(LRESULT(0))
            }
            WM_CHAR if self.size == SizeClass::Expanded => {
                let c = joined(&mut self.half_char, wparam.0 as u16);
                self.finish_going();
                let before = self.panels[self.active].page();
                if c.is_some_and(|c| self.with_active(|p, ctx| p.on_char(c, ctx))) {
                    self.turn_to_page(before);
                    self.redraw();
                } else if c == Some('\u{1b}') && self.keyboard.has_keyboard() {
                    self.collapse();
                }
                Some(LRESULT(0))
            }
            WM_APP_PREVIEW => {
                if let (Some(p), Some(s)) = (&mut self.preview, Signal::from_id(wparam.0)) {
                    p.on_signal(s, lparam, &self.dev, self.cfg.current.active_theme());
                }
                Some(LRESULT(0))
            }
            WM_APP_OPEN_KEY => {
                self.toggle_island();
                Some(LRESULT(0))
            }
            WM_APP_PICKER => {
                if let Some(s) = picker::Signal::from_id(wparam.0) {
                    self.on_picker(s, lparam);
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                // Alt+F4 while typing in the island.
                self.collapse();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_KEYS => {
                self.update_hotkeys();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_SHOT => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_SHOT);
                }
                self.take_shot(self.shot_whole);
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_PREVIEW => {
                if let Some(p) = &mut self.preview {
                    p.on_timer();
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                match Job::from_id(wparam.0) {
                    Some(Job::Search) if self.picker.is_none() => self.toggle_search(),
                    Some(Job::Screenshot) => self.take_shot(false),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN if self.size == SizeClass::Expanded => {
                let key = VIRTUAL_KEY(wparam.0 as u16);
                self.finish_going();
                if self.with_active(|p, ctx| p.on_key(key, ctx)) {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            // Alt let go after Alt+Space: no menu to go into.
            WM_SYSKEYUP | WM_SYSCHAR if self.size == SizeClass::Expanded => Some(LRESULT(0)),
            // Sideways (a tilted wheel, two fingers on a touchpad) goes from tab
            // to tab anywhere on the island: right is the next one.
            WM_MOUSEHWHEEL if self.size == SizeClass::Expanded => {
                self.turn_tabs(((wparam.0 >> 16) & 0xFFFF) as i16 as i32);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL if self.size == SizeClass::Expanded => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                // The wheel tells where on the screen, everything else where in the window.
                let (sx, sy) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                let s = self.monitor.scale;
                let (x, y) = ((sx - self.target_rect.left) as f32 / s, (sy - self.target_rect.top) as f32 / s);
                // Over the tabs it goes from tab to tab: down is the next one.
                if y < TAB_ROW_HEIGHT {
                    self.turn_tabs(-delta);
                    return Some(LRESULT(0));
                }
                self.panels[self.active].on_hover(x, y);
                let before = self.panels[self.active].page();
                if self.panels[self.active].on_wheel(delta) {
                    self.turn_to_page(before);
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            WM_SETCURSOR => cursor::answer(self.hwnd(), lparam, |x, y| self.cursor_at(x, y)),
            WM_MOUSEMOVE if self.grab.is_some() => {
                let mut at = POINT::default();
                if let (Some(g), Ok(())) = (self.grab, unsafe { GetCursorPos(&mut at) }) {
                    self.follow_hold(g, at.y);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.touch.is_some() => {
                // A finger still down keeps the island open.
                self.collapse_pending = false;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_COLLAPSE);
                }
                let (x, y) = self.dip_from_lparam(lparam);
                let notches = self.touch.as_mut().map_or(0, |t| t.move_to(x, y));
                if notches != 0 && y >= TAB_ROW_HEIGHT {
                    self.panels[self.active].on_hover(x, y);
                    if self.panels[self.active].on_wheel(notches) {
                        self.redraw();
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.press.is_some() => {
                let (x, y) = self.dip_from_lparam(lparam);
                if let Some((_, _, a)) = self.press.take_if(|(px, py, _)| (x - *px).hypot(y - *py) >= DRAG_START_DIP) {
                    self.panel_action(&a);
                }
                Some(LRESULT(0))
            }
            // Taken away (another window came up): no button-up follows.
            WM_CAPTURECHANGED => {
                if self.grab.take().is_some() {
                    self.trim_window();
                    let _ = self.place(self.size, true);
                }
                self.end_tab_drag();
                self.pressed_in = false;
                self.dragging = None;
                self.press = None;
                // A finger kept the island open; with it gone, close as a
                // pointer that left would.
                if self.touch.take().is_some() && !self.cursor_inside() {
                    self.schedule_collapse();
                }
                None
            }
            WM_MOUSEMOVE if self.tab_drag.is_some() => {
                let (x, _) = self.dip_from_lparam(lparam);
                self.drag_tab(x);
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.pressed_in => {
                let (x, y) = self.dip_from_lparam(lparam);
                self.panels[self.active].on_press_move(x, y);
                self.redraw();
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.dragging.is_some() => {
                let (x, _) = self.dip_from_lparam(lparam);
                self.drag_to(x, false);
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                self.collapse_pending = false;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_COLLAPSE);
                }
                self.track_leave();
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking_leave = false;
                self.schedule_collapse();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_COLLAPSE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_COLLAPSE);
                }
                self.collapse_pending = false;
                if self.tab_drag.is_none() && self.grab.is_none() && !held_open(self.held_until, Self::now_ms()) && !self.cursor_inside() && !self.panels[self.active].holds_open() {
                    self.collapse();
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_POLL => {
                self.on_poll();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_POPUP => {
                self.show_current_popup();
                Some(LRESULT(0))
            }
            WM_INPUT => {
                let insert = self.cfg.current.popups.insert;
                if let Some(e) = self.lock_keys.as_mut().and_then(|k| k.on_raw_input(lparam, insert)) {
                    self.on_event(e);
                }
                // DefWindowProc must still run for WM_INPUT cleanup.
                None
            }
            WM_POWERBROADCAST => {
                if let Some(b) = sources::brightness_from_broadcast(wparam, lparam) {
                    if self.brightness_primed {
                        self.on_event(AppEvent::Brightness(b));
                    }
                    self.brightness_primed = true;
                }
                Some(LRESULT(1))
            }
            WM_LBUTTONUP if self.size.is_popup() => {
                let (x, y) = self.dip_from_lparam(lparam);
                if let Some(Action::Notif(a)) = hit_test(&self.hits, x, y).map(|h| h.action.clone()) {
                    self.press_popup(a);
                    return Some(LRESULT(0));
                }
                // Nothing more to do with one on its way out.
                if matches!(self.popups.current(Self::now_ms()), Some(PopupKind::Notification { id, .. }) if controls::leaving(*id, 0).is_some()) {
                    return Some(LRESULT(0));
                }
                // A notification goes where its app said, not only to the app.
                let notice = match self.popups.current(Self::now_ms()) {
                    Some(PopupKind::Notification { id, toast, .. }) => Some((*id, toast.clone())),
                    _ => None,
                };
                if let Some((id, _)) = &notice {
                    self.tell_notifications(NotifAction::Seen(*id));
                }
                let now = self.popups.current(Self::now_ms());
                let (app, path) = (app_of_popup(now).map(str::to_owned), path_of_popup(now).map(std::path::Path::to_path_buf));
                if app.is_some() || path.is_some() {
                    // Checked and opened as a shell item, never as a command line.
                    if let Some(aumid) = app {
                        match &notice {
                            Some((id, toast)) => activate::perform(&aumid, &toast.click, controls::chosen(*id, toast)),
                            None => {
                                crate::taskbar::pins::launch_app(&aumid);
                            }
                        }
                    }
                    if let Some(path) = path {
                        crate::files::show(&path);
                    }
                    self.waiting.extend(self.popups.clear());
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
                    }
                    overlay::set_click_through(self.hwnd(), true);
                    // The app is coming: the island doesn't open under the pointer.
                    self.dwell.block_until_leave();
                    self.close_popup();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP if self.grab.is_some() => {
                let held = self.grab.take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                if let Some(g) = held {
                    self.let_go(g);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                if self.tab_drag.is_some() {
                    // Saved before letting go, as with sliders below.
                    let moved = self.end_tab_drag();
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if !moved {
                        let (x, y) = self.island_px(lparam);
                        self.on_click(x, y);
                    } else if !self.cursor_inside() {
                        self.schedule_collapse();
                    }
                    return Some(LRESULT(0));
                }
                if let Some(t) = self.touch.take() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let (x, y) = self.dip_from_lparam(lparam);
                    let lift = t.lift(x, y);
                    match lift {
                        Lift::Tap => {}
                        Lift::NextTab => self.turn_tabs(WHEEL_NOTCH),
                        Lift::PreviousTab => self.turn_tabs(-WHEEL_NOTCH),
                        Lift::Close => self.collapse(),
                        Lift::Nothing => {}
                    }
                    // The finger held the close back; lifted off the island,
                    // it closes as a pointer that left would.
                    if !matches!(lift, Lift::Close) && !self.cursor_inside() {
                        self.schedule_collapse();
                    }
                    if t.moved() {
                        self.press = None;
                        return Some(LRESULT(0));
                    }
                }
                if self.dragging.is_some() {
                    // Finished before letting go: that runs WM_CAPTURECHANGED
                    // at once, which drops the drag.
                    let (x, _) = self.dip_from_lparam(lparam);
                    self.drag_to(x, true);
                    self.dragging = None;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    return Some(LRESULT(0));
                }
                self.press = None;
                if std::mem::take(&mut self.pressed_in) {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    return Some(LRESULT(0));
                }
                let (x, y) = self.island_px(lparam);
                self.on_click(x, y);
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_TICK => {
                if self.size == SizeClass::Expanded {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            // The tray icon's menu, also when that icon is hidden (#22).
            WM_RBUTTONUP => {
                self.show_app_menu();
                Some(LRESULT(0))
            }
            WM_APP_TRAY => {
                let mouse = (lparam.0 as u32) & 0xFFFF;
                if mouse == WM_RBUTTONUP || mouse == WM_LBUTTONUP {
                    self.show_app_menu();
                }
                Some(LRESULT(0))
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                self.picker = None;
                self.refresh_monitor();
                self.on_foreground();
                taskbar::on_displays_changed();
                Some(LRESULT(0))
            }
            m if m == self.taskbar_created && m != 0 => {
                self.tray.readd();
                popup::osd::watch();
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        taskbar::shutdown();
        tools::convert::end();
        foreground::stop();
        popup::osd::stop();
        if let Some(h) = self.brightness.take() {
            sources::unregister_brightness(h);
        }
        if !self.mutex.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.mutex);
            }
        }
    }
}

/// The character a `WM_CHAR` completes: some (emoji) come as two.
fn joined(half: &mut Option<u16>, unit: u16) -> Option<char> {
    let first = half.take();
    if (0xD800..0xDC00).contains(&unit) {
        *half = Some(unit);
        return None;
    }
    char::decode_utf16(first.into_iter().chain([unit])).last()?.ok()
}

fn choose_monitor(cfg: &Config) -> Option<MonitorInfo> {
    let list = monitors::enumerate();
    let cursor = monitors::cursor_monitor().map(|m| m.id);
    monitors::pick_monitor(cfg.general.follow, cfg.general.fixed_monitor.as_deref(), cursor.as_deref(), &list).cloned()
}

/// Opens config.toml in the default editor, creating an empty one if missing.
fn open_settings_file() {
    let path = config::config_path();
    if !path.exists() {
        let _ = std::fs::write(&path, "# Ripple Island's settings. Empty = all defaults.\n");
    }
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_os_str()), None, None, SW_SHOWNORMAL);
    }
}

/// Loads config at startup; on error returns defaults plus the error.
pub fn load_startup_config() -> (Config, Option<config::ConfigError>) {
    match config::parse(&read_config_text()) {
        Ok(c) => (c.without_dock(), None),
        Err(e) => (Config::default(), Some(e)),
    }
}

/// How long the notch, opened from the dock, waits for the pointer.
const DOCK_HOLD_MS: u64 = 5_000;

/// How long it waits for a pointer that pulled its grip further than it goes.
const PULL_HOLD_MS: u64 = 1_500;

/// Whether an island opened from the dock is still waiting for the pointer.
fn held_open(until: Option<u64>, now: u64) -> bool {
    until.is_some_and(|t| now < t)
}

/// What a click on the dock's battery opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ControlsAction {
    /// The notch, on its Quick Controls tab.
    Notch,
    /// Windows' quick settings (Win+A).
    WindowsQuickSettings,
}

/// `notch_can`: the notch has its Quick Controls tab and can open now.
fn controls_action(notch_can: bool) -> ControlsAction {
    if notch_can { ControlsAction::Notch } else { ControlsAction::WindowsQuickSettings }
}

/// The music's colour the island takes (`[music] tint`): closed only, so
/// the open island's text stays easy to read whatever the colour.
/// Whether the island is solid: asked for, and closed (open, it stays glass).
fn dressed(theme: crate::config::Theme, tint: Option<crate::config::Rgba>, solid: bool) -> crate::config::Theme {
    let theme = match tint {
        Some(c) => crate::config::Theme { tint: crate::render::music_tint(theme.tint, c), ..theme },
        None => theme,
    };
    if solid { solid_of(theme) } else { theme }
}

fn solid_closed(on: bool, size: SizeClass) -> bool {
    on && size != SizeClass::Expanded
}

/// `theme` with its tint as one solid colour.
fn solid_of(theme: crate::config::Theme) -> crate::config::Theme {
    let crate::config::Rgba(r, g, b, _) = theme.tint;
    crate::config::Theme { backdrop: crate::config::Backdrop::Solid, tint: crate::config::Rgba(r, g, b, 0xFF), ..theme }
}

/// The thin line's glow: the music's colour, only when the island is asked
/// to take it (Settings, Music); otherwise it keeps its own colour (#7).
fn slim_glow(music: Option<crate::config::Rgba>, on: bool) -> Option<crate::config::Rgba> {
    music.filter(|_| on).map(|c| crate::config::Rgba(c.0, c.1, c.2, 0xCC))
}

/// A song without its cover keeps the colour of the one before this long (ms).
const COVER_LATE_MS: u64 = 3_000;

/// The colour to tint the island with: `live` is the playing song's, `Some(None)` while it has no cover. Pure.
fn song_colour(was: Option<(crate::config::Rgba, u64)>, live: Option<Option<crate::config::Rgba>>, now: u64) -> Option<(crate::config::Rgba, u64)> {
    match live? {
        Some(c) => Some((c, now)),
        None => was.filter(|(_, at)| now.saturating_sub(*at) < COVER_LATE_MS),
    }
}

fn music_colour(live: Option<crate::config::Rgba>, on: bool, size: SizeClass) -> Option<crate::config::Rgba> {
    live.filter(|_| on && size != SizeClass::Expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_colour_waits_for_the_next_songs_cover() {
        let (a, b) = (crate::config::Rgba(1, 2, 3, 255), crate::config::Rgba(9, 9, 9, 255));
        let playing = song_colour(None, Some(Some(a)), 1_000);
        assert_eq!(playing, Some((a, 1_000)));
        assert_eq!(song_colour(playing, Some(None), 2_000), playing, "the cover is on its way");
        assert_eq!(song_colour(playing, Some(Some(b)), 2_100), Some((b, 2_100)));
        assert_eq!(song_colour(playing, Some(None), 1_000 + COVER_LATE_MS), None, "it has none");
        assert_eq!(song_colour(playing, None, 1_100), None, "nothing plays");
    }

    #[test]
    fn the_song_title_goes_between_the_cover_and_the_bars() {
        let full = RectF { x: 12.0, y: 0.0, w: 326.0, h: 34.0 };
        let t = live_title_area(full);
        assert!(t.x >= full.x + LIVE_PAD + LIVE_ART, "after the cover");
        assert!(t.x + t.w <= full.x + full.w - LIVE_PAD - LIVE_BARS_W, "before the bars");
        assert!(t.w > 180.0, "room for a title");
    }

    #[test]
    fn the_lyrics_take_what_the_name_leaves() {
        let area = RectF { x: 60.0, y: 0.0, w: 280.0, h: 34.0 };
        let (name, lyrics) = name_and_lyrics(area, 40.0);
        assert_eq!((name.w, lyrics.x, lyrics.w), (40.0, 112.0, 228.0));
        let (name, lyrics) = name_and_lyrics(area, 300.0);
        assert!(name.w == NAME_MOST && lyrics.w > 170.0, "a long name leaves them room");
    }

    #[test]
    fn a_push_up_puts_it_away_and_a_click_does_not() {
        assert!(!pushed_away(100, 100, 0, 1.0) && !pushed_away(100, 80, 0, 1.0) && !pushed_away(100, 200, 0, 1.0));
        assert!(pushed_away(100, 55, 0, 1.0) && !pushed_away(100, 55, 0, 1.5));
        assert!(pushed_away(20, 0, 0, 1.0), "from its top there is no more room than to the edge");
        assert!(!pushed_away(3, 0, 0, 1.0));
    }

    #[test]
    fn it_opens_where_it_was() {
        let ids = [PanelId::Music, PanelId::Files, PanelId::Notes];
        assert_eq!(kept_index("notes", &ids), 2);
        assert_eq!((kept_index("", &ids), kept_index("tools", &ids)), (0, 0), "none kept, or a tab since removed");
    }

    #[test]
    fn the_ring_starts_at_the_top_and_goes_clockwise() {
        let a = arc(10.0, 10.0, 5.0, 0.25);
        assert!((a[0].x - 10.0).abs() < 0.01 && (a[0].y - 5.0).abs() < 0.01);
        let end = a.last().unwrap();
        assert!((end.x - 15.0).abs() < 0.01 && (end.y - 10.0).abs() < 0.01);
    }

    #[test]
    fn a_click_on_what_is_done_shows_it() {
        let done = PopupKind::Done { title: "Downloaded".into(), detail: "a.zip".into(), path: "D:/a.zip".into() };
        assert_eq!(path_of_popup(Some(&done)), Some(std::path::Path::new("D:/a.zip")));
        assert!(path_of_popup(Some(&PopupKind::Caps(true))).is_none() && path_of_popup(None).is_none());
    }

    /// The closed island: at rest, during a copy, with music, with both.
    #[test]
    fn picture_closed_with_work() {
        use crate::ui::painter::shot;
        let live = |art| crate::panels::Live { art, color: Rgba(0xE0, 0x5A, 0x8A, 0xFF), playing: true, title: "A song".into(), artist: "Someone".into(), app: String::new(), verse: None, part: Some(0.43), next_ms: 1000 };
        for (name, count) in [("closed-rest", None), ("closed-copy", Some(0.45))] {
            let words = count.map(|_| "45%".to_string());
            shot::clear(name, 148, 30, |p| {
                let (theme, full) = (p.theme.clone(), RectF { x: 0.0, y: 0.0, w: 148.0, h: 30.0 });
                draw_idle(p, full, &theme, None, words.clone());
                count.into_iter().for_each(|v| draw_line(p, full, v, &theme));
            });
            shot::clear(&format!("{name}-music"), 200, 34, |p| {
                let (theme, full) = (p.theme.clone(), RectF { x: 0.0, y: 0.0, w: 200.0, h: 34.0 });
                let l = live(Some(shot::landscape(p, 44, 44, 1)));
                draw_live_song(p, full, &l);
                draw_live_middle(p, live_title_area(full), &theme, words.as_deref());
                count.into_iter().for_each(|v| draw_line(p, full, v, &theme));
            });
        }
        shot::clear("closed-title-copy", 350, 34, |p| {
            let (theme, full) = (p.theme.clone(), RectF { x: 0.0, y: 0.0, w: 350.0, h: 34.0 });
            draw_live_title(p, live_title_area(full), &live(None), &theme, Some("45%"));
        });
        shot::clear("popup-done", 380, 60, |p| {
            let done = PopupKind::Done { title: "Copied to Backup".into(), detail: "D:\\Backup".into(), path: "D:/".into() };
            popup::draw(p, RectF { x: 0.0, y: 0.0, w: 380.0, h: 60.0 }, &done, &mut Vec::new());
        });
    }

    #[test]
    fn a_long_clock_shrinks_to_fit_then_lets_the_day_go() {
        // Fits: as it is.
        assert_eq!(idle_fit(150.0, 50.0, 40.0, 14.0), (1.0, true));
        // A little too long (Spanish "06:43 p. m." and "sab. 12 dic.", #47): smaller.
        let (k, day) = idle_fit(150.0, 70.0, 62.0, 14.0);
        assert!(day && k < 1.0 && k >= IDLE_MIN_SCALE);
        assert!((70.0 + IDLE_GAP + 62.0 + 14.0) * k <= 150.0 - 2.0 * IDLE_PAD + 0.01);
        // Far too long: the day goes, the time and dot stay whole.
        assert_eq!(idle_fit(150.0, 70.0, 140.0, 14.0), (1.0, false));
    }
    use crate::config::Rgba;

    #[test]
    fn the_tray_icon_can_be_hidden_with_or_without_the_dock() {
        let mut cfg = Config::default();
        cfg.general.show_tray_icon = false;
        // A right-click on the island has its menu (#22).
        assert!(!tray_visible(&cfg));
        cfg.general.show_tray_icon = true;
        assert!(tray_visible(&cfg));
    }

    #[test]
    fn the_thin_line_takes_the_music_colour_only_when_asked() {
        let song = Rgba(0xE0, 0xE0, 0xE0, 0xFF);
        assert_eq!(slim_glow(Some(song), true), Some(Rgba(0xE0, 0xE0, 0xE0, 0xCC)));
        assert_eq!(slim_glow(Some(song), false), None, "off: the line keeps the island's own colour");
        assert_eq!(slim_glow(None, true), None, "nothing playing");
    }

    fn notice(aumid: &str) -> PopupKind {
        PopupKind::Notification { app: "App".into(), title: "Hi".into(), body: "There".into(), aumid: aumid.into(), id: 1, toast: Default::default() }
    }

    #[test]
    fn a_notification_showing_opens_the_island_on_its_tab() {
        let ids = [PanelId::Music, PanelId::Notifications];
        assert_eq!(tab_on_open(Some(&notice("a.b")), &ids, 0), 1);
        assert_eq!(tab_on_open(Some(&PopupKind::Error("x".into())), &ids, 0), 0, "other popups keep the tab");
        let alarm = PopupKind::Alarm { title: "Work".into(), detail: "7:00".into(), rings: true };
        assert_eq!(tab_on_open(Some(&alarm), &[PanelId::Music, PanelId::Clock], 0), 1, "where it is stopped");
        assert_eq!(tab_on_open(None, &ids, 0), 0);
        assert_eq!(tab_on_open(Some(&notice("a.b")), &[PanelId::Music], 0), 0, "no tab to show it in");
    }

    #[test]
    fn a_click_on_a_notification_opens_the_app_it_came_from() {
        assert_eq!(app_of_popup(Some(&notice("com.squirrel.Discord.Discord"))), Some("com.squirrel.Discord.Discord"));
        assert_eq!(app_of_popup(Some(&notice(""))), None, "nothing known to open");
        assert_eq!(app_of_popup(Some(&PopupKind::Error("x".into()))), None);
        assert_eq!(app_of_popup(None), None);
    }

    #[test]
    fn windows_quick_settings_on_the_battery_takes_the_controls_tab_off_the_island() {
        use crate::config::BatteryOpens;
        let mut cfg = Config::default();
        assert!(panel_ids(&cfg).contains(&PanelId::Controls));
        cfg.taskbar.battery = BatteryOpens::Windows;
        // With the dock off, the battery button isn't there: the tab stays.
        assert!(panel_ids(&cfg).contains(&PanelId::Controls));
        cfg.taskbar.enabled = true;
        let ids = panel_ids(&cfg);
        assert!(!ids.contains(&PanelId::Controls));
        assert_eq!(ids.len(), panel_ids(&Config::default()).len() - 1);
    }

    #[test]
    fn a_solid_closed_island_hides_what_is_behind_but_the_open_one_stays_glass() {
        use crate::config::{Backdrop, Rgba, Theme};
        for size in [SizeClass::Slim, SizeClass::Idle, SizeClass::Collapsed] {
            assert!(solid_closed(true, size));
            assert!(!solid_closed(false, size));
        }
        assert!(!solid_closed(true, SizeClass::Expanded));
        let glass = Theme { tint: Rgba(0x20, 0x30, 0x40, 0x80), ..Theme::default() };
        let s = solid_of(glass.clone());
        assert_eq!((s.backdrop, s.tint), (Backdrop::Solid, Rgba(0x20, 0x30, 0x40, 0xFF)));
        assert_eq!(s.text, glass.text);
    }

    #[test]
    fn the_music_colour_is_on_the_closed_island_only() {
        let c = Some(Rgba(250, 250, 250, 255));
        for size in [SizeClass::Slim, SizeClass::Idle, SizeClass::Collapsed, SizeClass::Level, SizeClass::Popup] {
            assert_eq!(music_colour(c, true, size), c, "{size:?}");
        }
        assert_eq!(music_colour(c, true, SizeClass::Expanded), None, "open, the text must stay easy to read");
        assert_eq!(music_colour(c, false, SizeClass::Collapsed), None, "not chosen");
        assert_eq!(music_colour(None, true, SizeClass::Collapsed), None);
    }

    #[test]
    fn notch_opened_from_the_dock_waits_for_the_pointer() {
        assert!(held_open(Some(6_000), 1_000));
        assert!(!held_open(Some(6_000), 6_000));
        assert!(!held_open(None, 1_000));
    }

    #[test]
    fn battery_opens_the_notch_tab_or_windows_quick_settings() {
        assert_eq!(controls_action(true), ControlsAction::Notch);
        assert_eq!(controls_action(false), ControlsAction::WindowsQuickSettings);
    }

    #[test]
    fn characters_that_come_in_two_are_put_together() {
        let mut half = None;
        assert_eq!(joined(&mut half, u16::from(b'a')), Some('a'));
        assert_eq!(joined(&mut half, 0xD83D), None);
        assert_eq!(joined(&mut half, 0xDC4D), Some('👍'));
        assert_eq!(joined(&mut half, 0xD83D), None);
        assert_eq!(joined(&mut half, u16::from(b'b')), Some('b'));
        assert_eq!(joined(&mut half, 0xDC4D), None);
    }

    #[test]
    fn slim_line_redraws_when_the_music_colour_changes() {
        let (a, b) = (Some(Rgba(1, 2, 3, 255)), Some(Rgba(9, 9, 9, 255)));
        assert!(needs_redraw(SizeClass::Slim, true, a, b));
        assert!(needs_redraw(SizeClass::Slim, true, None, a));
        assert!(!needs_redraw(SizeClass::Slim, true, a, a));
        assert!(needs_redraw(SizeClass::Collapsed, true, a, a));
        assert!(!needs_redraw(SizeClass::Expanded, false, a, b));
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_closed() {
        let theme = crate::config::Theme::default();
        crate::ui::painter::shot::clear("closed", 160, 30, |p| draw_idle(p, RectF { x: 0.0, y: 0.0, w: 160.0, h: 30.0 }, &theme, None, None));
    }
}