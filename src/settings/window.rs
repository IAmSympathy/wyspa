//! The Settings window: a normal app window with Windows 11 acrylic glass,
//! a sidebar of pages with coloured icons, and rows of switches, choices
//! and sliders grouped into glass cards. Every change is
//! written straight into config.toml, which the island already watches, so
//! it applies live.

use std::cell::Cell;
use std::ops::Range;
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::Vector2;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionDrawingSurface, CompositionStretch, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMWA_CAPTION_COLOR, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, KillTimer, SetTimer, WM_TIMER, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetSystemMetrics, GetWindowLongPtrW, HICON, IDC_ARROW, IMAGE_ICON, IsIconic, LR_DEFAULTCOLOR, LoadCursorW, LoadIconW, LoadImageW, MINMAXINFO,
    SM_CXSMICON, SM_CYSMICON, RegisterClassExW, SW_RESTORE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WM_ACTIVATE, WM_CAPTURECHANGED,
    WM_CLOSE, WM_DPICHANGED, WM_GETMINMAXINFO, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETCURSOR,
    WM_SIZE, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, Result, w};

use super::apps::{self, AppsHit};
use super::calendars::{self, CalHit, PROVIDERS};
use super::edit::{toml_array, toml_string};
use crate::calendar::feeds::{self, Check};
use crate::music::sites::{self, Paste};
use super::model::{Control, Page, Row, TEMPOS, arrange_tabs, cards, chosen_language, dragged_to, languages, panel_on, shown_pages, slider_text, slider_toml, slider_value, tempo_keys, tempo_of, toggle_panel};
use super::widgets::{self, INSET, Look, Pointer, R_CARD, R_CONTROL, WHITE, faint, lit};
use crate::config::{self, Config, Rgba, Theme};
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::log;
use crate::render::device::RenderDevice;
use crate::update::Status;
use crate::ui::confirm::{ASKING_MS, Confirm};
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};
use crate::ui::cursor::{self, Cursor};
use crate::ui::touch;

const CLASS: PCWSTR = w!("WyspaIslandSettings");
const START_W: f32 = 940.0;
const START_H: f32 = 660.0;
const MIN_W: f32 = 780.0;
const MIN_H: f32 = 520.0;
const SIDEBAR_W: f32 = 236.0;
const PAD: f32 = 32.0;
/// Where the page's title and the line under it sit.
const TITLE_Y: f32 = 26.0;
const SUBTITLE_Y: f32 = 64.0;
/// Where the page's cards start to show (they scroll under the title).
const TOP: f32 = 104.0;
/// Pages get no wider than this, however wide the window.
const CONTENT_MAX_W: f32 = 1400.0;
/// Between two cards.
const CARD_GAP: f32 = 18.0;
/// Room left under the last card when scrolled to the end.
const BOTTOM_ROOM: f32 = 28.0;
const WHEEL_STEP: f32 = 60.0;
/// The sidebar's pages: where the first is, how far apart, how tall.
const NAV_TOP: f32 = 82.0;
const NAV_STEP: f32 = 40.0;
const NAV_H: f32 = 36.0;
/// From the window's side to a sidebar line.
const NAV_X: f32 = 8.0;
/// A sidebar line's icon, and the accent bar of the chosen one.
const NAV_ICON: f32 = 16.0;
const NAV_BAR_W: f32 = 3.0;
const NAV_BAR_H: f32 = 16.0;
/// The island preview at the top of Appearance.
const PREVIEW_H: f32 = 122.0;
/// Windows' message when the pointer leaves the window.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Set in a mouse message's wparam while the left button is down.
const MK_LBUTTON: usize = 0x0001;

thread_local! {
    /// The open window, so the tray brings it forward instead of opening a second.
    static OPEN: Cell<isize> = const { Cell::new(0) };
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Nav(usize),
    Toggle(&'static str, &'static str, bool),
    Choice(&'static str, &'static str, &'static str),
    /// A preset of `TEMPOS`.
    Tempo(usize),
    Language(&'static str),
    Slider(usize, RectF),
    Panel(&'static str, bool),
    /// The grip of a tab that is on: only drags it.
    Grip(&'static str),
    Theme(String),
    Unmute(String),
    /// Keep the clipboard copies of this app again.
    Unskip(String),
    OpenData,
    OpenConfig,
    Project,
    /// A page of our own choosing, in the browser.
    Web(&'static str),
    CheckUpdate,
    InstallUpdate,
    Cal(CalHit),
    Apps(AppsHit),
}

impl Hit {
    /// Takes something off a list: only a second click does it.
    fn removes(&self) -> bool {
        matches!(self, Hit::Unmute(_) | Hit::Unskip(_) | Hit::Cal(CalHit::Remove(_)) | Hit::Apps(AppsHit::Remove(_) | AppsHit::RemoveSite(_)))
    }
}

/// Looks again while a calendar link is being checked.
const TIMER_CHECK: usize = 1;
/// Looks again while the apps on this PC are being read.
const TIMER_APPS: usize = 2;
const CHECK_MS: u32 = 250;
/// Redraws a switch while it slides.
const TIMER_SLIDE: usize = 3;
const SLIDE_FRAME_MS: u32 = 15;
/// Takes back the question the first click on a × asked.
const TIMER_ASKED: usize = 4;
/// Scrolls the page while a tab is dragged near its top or bottom.
const TIMER_TAB: usize = 5;
const TAB_FRAME_MS: u32 = 15;
/// How near, and how far each time.
const TAB_EDGE: f32 = 36.0;
const TAB_SCROLL: f32 = 7.0;
/// How far a pressed tab must move to be dragged.
const TAB_SLACK: f32 = 6.0;

struct Win {
    hwnd: HWND,
    dev: RenderDevice,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    text: TextCache,
    view: View,
    hits: Vec<(RectF, Hit)>,
    /// A finger down: where, its last height, and whether it has dragged.
    finger: Option<((f32, f32), f32, bool)>,
    /// Windows will say when the mouse leaves.
    tracking: bool,
    scale: f32,
}

/// A tab pressed in the list of those that are on, to drag it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TabDrag {
    name: &'static str,
    /// Where it was pressed, and the pointer's height now.
    start: (f32, f32),
    y: f32,
    /// From the row's top to where it was pressed.
    grab: f32,
    /// Dragged, not just pressed.
    moved: bool,
    /// Letting go without dragging flips its switch.
    flips: bool,
}

/// What the window shows, and everything needed to draw it.
struct View {
    pages: Vec<Page>,
    page: usize,
    cfg: Config,
    scroll: f32,
    /// Slider being dragged: (row index, track, value shown).
    drag: Option<(usize, RectF, f32)>,
    /// Tab being put elsewhere in the list.
    tab_drag: Option<TabDrag>,
    /// Whose steps "Your calendars" shows.
    provider: usize,
    /// What the last Paste link found wrong.
    apps_said: Option<&'static str>,
    /// What the first click on a × asks about.
    confirm: Confirm<Hit>,
    /// The mouse, for what lights up under it.
    ptr: Pointer,
    /// The client area in DIPs.
    size: (f32, f32),
    /// The switch flipped last: its table, key, the side it went to, and when.
    flip: Option<(&'static str, &'static str, bool, Instant)>,
}

/// Opens the Settings window, or brings it forward if it is already open.
pub fn open(dev: &RenderDevice) {
    let open = OPEN.with(|o| o.get());
    if open != 0 {
        let h = HWND(open as *mut _);
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            raise(h);
        }
        return;
    }
    if let Err(e) = create(dev) {
        log::debug(&format!("settings window failed: {e}"));
    }
}

/// Something it shows has changed elsewhere.
pub fn refresh() {
    if let Some(w) = state(HWND(OPEN.get() as *mut _)) {
        w.redraw();
    }
}

/// The settings themselves mean something else now.
pub fn reread() {
    if let Some(w) = state(HWND(OPEN.get() as *mut _)) {
        w.view.set_cfg(read_config());
        w.retitle();
        w.redraw();
    }
}

fn create(dev: &RenderDevice) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // The app icon (resource 1) on the title bar and taskbar button.
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hIconSm: LoadImageW(Some(instance.into()), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR)
                .map(|h| HICON(h.0))
                .unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            &HSTRING::from(tr("Ripple Island Settings")),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            START_W as i32,
            START_H as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let _ = SetWindowPos(hwnd, None, 0, 0, (START_W * scale) as i32, (START_H * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
        glass(hwnd);
        let win = Win::new(hwnd, dev.clone(), scale)?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(win)) as isize);
        OPEN.with(|o| o.set(hwnd.0 as isize));
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        raise(hwnd);
        if let Some(w) = state(hwnd) {
            w.layout();
        }
    }
    Ok(())
}

/// Brings the window to the front. Windows may refuse focus to a process
/// the user isn't using, so it is also lifted in the z-order directly.
pub fn raise(h: HWND) {
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetForegroundWindow(h);
    }
}

/// The title bar and its title: Windows' own, so the Mica behind the window
/// runs up through it as in Windows' Settings.
const CAPTION: u32 = 0xFFFF_FFFF;
const CAPTION_TEXT: u32 = 0xFFFF_FFFF;

/// The window's colour where Windows shows no Mica (transparency off).
const SOLID: Rgba = Rgba(0x20, 0x20, 0x20, 0xFF);

/// Dark title bar and Windows 11's Mica behind the whole window.
pub fn glass(hwnd: HWND) {
    unsafe {
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const BOOL).cast(), size_of::<BOOL>() as u32);
        // Older Windows 11 builds ignore these and keep the dark title bar.
        for (attr, color) in [(DWMWA_CAPTION_COLOR, CAPTION), (DWMWA_TEXT_COLOR, CAPTION_TEXT)] {
            let _ = DwmSetWindowAttribute(hwnd, attr, (&color as *const u32).cast(), size_of::<u32>() as u32);
        }
        let kind = DWMSBT_MAINWINDOW;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind as *const _ as *const std::ffi::c_void, size_of_val(&kind) as u32);
        let m = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
    }
}

fn state(hwnd: HWND) -> Option<&'static mut Win> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Win;
    // SAFETY: set from Box::into_raw in `create`, cleared in WM_NCDESTROY; only
    // this window's procedure (one UI thread) touches it.
    unsafe { p.as_mut() }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCDESTROY {
        let p = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut Win;
        if !p.is_null() {
            drop(unsafe { Box::from_raw(p) });
        }
        OPEN.with(|o| o.set(0));
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_GETMINMAXINFO {
        let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
        let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
        info.ptMinTrackSize.x = (MIN_W * scale) as i32;
        info.ptMinTrackSize.y = (MIN_H * scale) as i32;
        return LRESULT(0);
    }
    match state(hwnd) {
        Some(w) => w.handle(msg, wparam, lparam).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }),
        None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

impl Win {
    fn new(hwnd: HWND, dev: RenderDevice, scale: f32) -> Result<Win> {
        let c = &dev.compositor;
        let interop: ICompositorDesktopInterop = c.cast()?;
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
        target.SetRoot(&root)?;
        let content = c.CreateSpriteVisual()?;
        root.Children()?.InsertAtTop(&content)?;
        let surface = dev.create_surface(1.0, 1.0)?;
        let mut view = View { pages: shown_pages(), page: 0, cfg: Config::default(), scroll: 0.0, drag: None, tab_drag: None, provider: 0, apps_said: None, confirm: Confirm::default(), ptr: Pointer::default(), size: (0.0, 0.0), flip: None };
        view.set_cfg(read_config());
        Ok(Win {
            hwnd,
            dev,
            _target: target,
            content,
            surface,
            text: TextCache::default(),
            view,
            hits: Vec::new(),
            finger: None,
            tracking: false,
            scale,
        })
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => self.layout(),
            WM_DPICHANGED => {
                self.scale = (wparam.0 & 0xFFFF) as f32 / 96.0;
                let r = unsafe { &*(lparam.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                self.layout();
            }
            WM_ACTIVATE => {
                // Pick up edits made in the file or the island meanwhile.
                self.view.set_cfg(read_config());
                self.redraw();
                return None;
            }
            WM_LBUTTONDOWN => {
                let at = self.dip(lparam);
                // A finger lost on the way never lifted: start afresh.
                self.finger = None;
                self.view.ptr = Pointer { at: Some(at), down: true };
                // A finger may be scrolling: its tap counts when it lifts.
                if touch::from_finger() && !matches!(self.hit_at(at), Some(Hit::Slider(..) | Hit::Grip(_))) {
                    self.finger = Some((at, at.1, false));
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.redraw();
                } else if let Some(Hit::Panel(name, false)) = self.hit_at(at) {
                    // It flips when let go, unless it is dragged first.
                    self.press_tab(name, at, true);
                } else {
                    self.on_down(at);
                }
            }
            WM_MOUSEMOVE if self.finger.is_some() => {
                let (x, y) = self.dip(lparam);
                if let Some(((sx, sy), last, moved)) = self.finger.as_mut() {
                    *moved = *moved || touch::is_drag(x - *sx, y - *sy);
                    if *moved {
                        // The page follows the finger, and nothing stays pressed.
                        self.view.scroll -= y - *last;
                        *last = y;
                        self.view.ptr = Pointer::default();
                        self.redraw();
                    }
                }
            }
            WM_LBUTTONUP if self.finger.is_some() => {
                // Taken first: letting go of the mouse sends WM_CAPTURECHANGED
                // straight away, and that clears it.
                let finger = self.finger.take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.view.ptr = Pointer::default();
                match finger {
                    Some((at, _, false)) => self.on_down(at),
                    _ => self.redraw(),
                }
            }
            // Taken away (Alt+Tab, a dialog): no button-up follows.
            WM_CAPTURECHANGED => {
                self.finger = None;
                if self.view.drag.is_some() {
                    self.on_drag_end();
                }
                self.drop_tab(false);
            }
            WM_MOUSEMOVE if self.view.tab_drag.is_some() => self.on_tab_drag(self.dip(lparam)),
            WM_LBUTTONUP if self.view.tab_drag.is_some() => self.drop_tab(true),
            WM_MOUSEMOVE if self.view.drag.is_some() => self.on_drag(self.dip(lparam).0),
            WM_LBUTTONUP if self.view.drag.is_some() => self.on_drag_end(),
            WM_MOUSEMOVE => self.on_hover(self.dip(lparam), wparam.0 & MK_LBUTTON != 0),
            WM_LBUTTONUP => {
                if self.view.ptr.down {
                    self.view.ptr.down = false;
                    self.redraw();
                }
            }
            WM_SETCURSOR => {
                let s = self.scale;
                return cursor::answer(self.hwnd, lparam, |x, y| Cursor::over(self.hit_at((x as f32 / s, y as f32 / s)).is_some()));
            }
            WM_MOUSELEAVE => self.on_leave(),
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                self.view.scroll -= delta / 120.0 * WHEEL_STEP;
                // A dragged tab stays under the pointer.
                self.view.move_tab();
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_TAB => {
                if self.view.scroll_for_tab() {
                    self.redraw();
                }
            }
            WM_TIMER if wparam.0 == TIMER_APPS => {
                if !apps::looking() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_APPS);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_ASKED => {
                self.view.confirm.look();
                if !self.view.confirm.asking() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_ASKED);
                    }
                    self.redraw();
                }
            }
            WM_TIMER if wparam.0 == TIMER_SLIDE => {
                let done = self.view.flip.is_none_or(|(.., at)| at.elapsed() >= Duration::from_millis(widgets::SWITCH_MS));
                if done {
                    self.view.flip = None;
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_SLIDE);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_CHECK => {
                if feeds::check() != Check::Checking {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_CHECK);
                    }
                }
                self.redraw();
            }
            WM_CLOSE => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn dip(&self, lparam: LPARAM) -> (f32, f32) {
        let x = (lparam.0 & 0xFFFF) as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        (x / self.scale, y / self.scale)
    }

    /// The mouse moved: redraws only when it is over something else now.
    fn on_hover(&mut self, at: (f32, f32), down: bool) {
        if touch::from_finger() {
            return;
        }
        self.track_leave();
        let was = (under(&self.hits, self.view.ptr.at), self.view.ptr.down);
        self.view.ptr = Pointer { at: Some(at), down };
        if (under(&self.hits, self.view.ptr.at), down) != was {
            self.redraw();
        }
    }

    fn on_leave(&mut self) {
        self.tracking = false;
        let was = under(&self.hits, self.view.ptr.at);
        self.view.ptr = Pointer::default();
        if was.is_some() {
            self.redraw();
        }
    }

    /// Asks Windows for WM_MOUSELEAVE, once each time the mouse comes in.
    fn track_leave(&mut self) {
        if self.tracking {
            return;
        }
        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
        self.tracking = unsafe { TrackMouseEvent(&mut t).is_ok() };
    }

    /// Matches the drawing surface to the client area and redraws.
    fn layout(&mut self) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        let (pw, ph) = ((r.right - r.left).max(1) as f32, (r.bottom - r.top).max(1) as f32);
        if (pw, ph) != (self.view.size.0 * self.scale, self.view.size.1 * self.scale) || self.view.size.0 == 0.0 {
            if let Err(e) = self.resize(pw, ph) {
                log::debug(&format!("settings resize failed: {e}"));
                return;
            }
            self.view.size = (pw / self.scale, ph / self.scale);
        }
        self.redraw();
    }

    fn resize(&mut self, pw: f32, ph: f32) -> Result<()> {
        self.surface = self.dev.create_surface(pw, ph)?;
        let brush = self.dev.compositor.CreateSurfaceBrushWithSurface(&self.surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        self.content.SetBrush(&brush)?;
        self.content.SetSize(Vector2 { x: pw, y: ph })
    }

    /// Slides the switch for `table`.`key` over to `on`.
    fn start_slide(&mut self, table: &'static str, key: &'static str, on: bool) {
        self.view.flip = Some((table, key, on, Instant::now()));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SLIDE, SLIDE_FRAME_MS, None);
        }
    }

    fn redraw(&mut self) {
        let accent = self.view.cfg.active_theme().accent;
        let theme = Theme { text: WHITE, subtext: faint(0x9E), accent: Rgba(accent.0, accent.1, accent.2, 0xFF), ..Theme::default() };
        let mut hits = Vec::new();
        let surface = self.surface.clone();
        let dwrite = self.dev.dwrite.clone();
        self.view.clamp_scroll();
        let blur = crate::render::transparency_enabled();
        let view = &self.view;
        let res = draw_on(&surface, &dwrite, &self.text, &theme, self.scale, |p| view.draw(p, !blur, &mut hits));
        if let Err(e) = res {
            log::debug(&format!("settings draw failed: {e}"));
        }
        self.hits = hits;
    }

    /// What is under (`x`, `y`): the topmost hit.
    fn hit_at(&self, (x, y): (f32, f32)) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h).map(|(_, h)| h.clone())
    }

    fn on_down(&mut self, (x, y): (f32, f32)) {
        let Some(hit) = self.hit_at((x, y)) else {
            return;
        };
        if !hit.removes() {
            self.view.confirm.forget();
        } else if !self.view.confirm.click(hit.clone()) {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_ASKED, ASKING_MS, None);
            }
            self.redraw();
            return;
        }
        match hit {
            Hit::Nav(i) => {
                self.view.page = i;
                self.view.scroll = 0.0;
                self.view.apps_said = None;
                if self.view.pages[i].rows.iter().any(|r| matches!(r.control, Control::AiAdd)) {
                    // What was installed since is found too.
                    apps::look_again();
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_APPS, CHECK_MS, None);
                    }
                }
            }
            Hit::Toggle(t, k, on) => {
                self.start_slide(t, k, on);
                self.write(t, k, &on.to_string());
            }
            Hit::Choice(t, k, v) => self.write(t, k, &toml_string(v)),
            Hit::Tempo(i) => {
                let keys = tempo_keys(i);
                self.write_all("island", &keys.each_ref().map(|(k, v)| (*k, v.as_str())));
            }
            Hit::Panel(name, on) => self.flip_tab(name, on),
            Hit::Grip(name) => {
                self.press_tab(name, (x, y), false);
                return;
            }
            Hit::Theme(name) => self.write("", "theme", &toml_string(&name)),
            Hit::Language(code) => self.write("general", "language", &toml_string(code)),
            Hit::Unmute(app) => {
                let list: Vec<String> = self.view.cfg.notifications.muted_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("notifications", "muted_apps", &toml_array(&list));
            }
            Hit::Unskip(app) => {
                let list: Vec<String> = self.view.cfg.clipboard.skip_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("clipboard", "skip_apps", &toml_array(&list));
            }
            Hit::OpenData => shell_open(&config::data_dir().to_string_lossy()),
            Hit::OpenConfig => shell_open(&config::config_path().to_string_lossy()),
            Hit::Project => shell_open(crate::update::PAGE),
            Hit::Web(page) => shell_open(page),
            Hit::CheckUpdate => crate::update::check_now(),
            Hit::InstallUpdate => crate::update::ask_install(),
            Hit::Slider(i, track) => {
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.view.drag = Some((i, track, 0.0));
                self.on_drag(x);
                return;
            }
            Hit::Cal(h) => self.on_calendar(h),
            Hit::Apps(h) => self.on_apps(h),
        }
        self.redraw();
    }

    /// Switches a tab on or off.
    fn flip_tab(&mut self, name: &'static str, on: bool) {
        let list = toggle_panel(&self.view.cfg.panels, name, on);
        // At least one tab stays.
        if !list.is_empty() {
            self.start_slide("panels", name, on);
            self.write_tabs(&list);
        }
    }

    /// Saves which tabs are on, in their order: the island follows.
    fn write_tabs(&mut self, list: &[String]) {
        self.write_all("", &[("panels", &toml_array(list)), ("panels_version", &config::PANELS_VERSION.to_string())]);
    }

    /// Takes hold of a tab that is on.
    fn press_tab(&mut self, name: &'static str, at: (f32, f32), flips: bool) {
        let Some(r) = self.hits.iter().find_map(|(r, h)| matches!(h, Hit::Panel(n, _) if *n == name).then_some(*r)) else { return };
        unsafe {
            SetCapture(self.hwnd);
        }
        self.view.tab_drag = Some(TabDrag { name, start: at, y: at.1, grab: at.1 - r.y, moved: false, flips });
        self.redraw();
    }

    fn on_tab_drag(&mut self, (x, y): (f32, f32)) {
        let Some(d) = self.view.tab_drag.as_mut() else { return };
        d.y = y;
        if !d.moved {
            // A shaky click is still a click.
            if (x - d.start.0).hypot(y - d.start.1) < TAB_SLACK {
                return;
            }
            d.moved = true;
            // Nothing lights up under it on its way.
            self.view.ptr = Pointer::default();
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_TAB, TAB_FRAME_MS, None);
            }
        }
        self.view.move_tab();
        self.redraw();
    }

    /// Lets go of a tab: saves the new order, or flips it when it was only
    /// pressed and the button came `up`.
    fn drop_tab(&mut self, up: bool) {
        // Taken before letting go, which runs WM_CAPTURECHANGED at once.
        let Some(d) = self.view.tab_drag.take() else { return };
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TAB);
            if up {
                let _ = ReleaseCapture();
            }
        }
        self.view.ptr.down = false;
        if d.moved {
            let list = self.view.cfg.panels.clone();
            self.write_tabs(&list);
        } else if up && d.flips {
            self.flip_tab(d.name, false);
        }
        if touch::from_finger() {
            // A finger leaves nothing under it to light up.
            self.view.ptr = Pointer::default();
        }
        self.redraw();
    }

    fn on_apps(&mut self, h: AppsHit) {
        let cfg = &self.view.cfg;
        let add = |w: &mut Self, new: config::AiApp| match apps::apps_after_adding(&w.view.cfg, new) {
            Some(list) => {
                w.write("ai", "apps", &crate::ai::apps_toml(&list));
                w.view.apps_said = None;
            }
            None => w.view.apps_said = Some(k!("It is in the AI tab already.")),
        };
        match h {
            AppsHit::Show(id, show) => {
                if let Some(list) = apps::hidden_after(cfg, id, show) {
                    self.write("ai", "hidden", &toml_array(&list));
                }
            }
            AppsHit::Remove(i) => {
                let list: Vec<config::AiApp> = cfg.ai.apps.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, a)| a.clone()).collect();
                self.write("ai", "apps", &crate::ai::apps_toml(&list));
            }
            AppsHit::Add(new) => add(self, new),
            AppsHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                match crate::ai::from_paste(&text) {
                    Some(new) => add(self, new),
                    None => self.view.apps_said = Some(k!("The clipboard has no link or program path.")),
                }
            }
            AppsHit::Player(id) => self.write("music", "player", &toml_string(&id)),
            AppsHit::Site(host, on) => {
                let off = sites::off_after(&cfg.music, host, on);
                self.write("music", "sites_off", &toml_array(&off));
            }
            AppsHit::RemoveSite(i) => {
                let list: Vec<String> = cfg.music.sites.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, s)| s.clone()).collect();
                self.write("music", "sites", &toml_array(&list));
            }
            AppsHit::PasteSite => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                self.view.apps_said = None;
                match sites::paste(&self.view.cfg.music, &text) {
                    Paste::Own(list) => self.write("music", "sites", &toml_array(&list)),
                    Paste::On(off) => self.write("music", "sites_off", &toml_array(&off)),
                    Paste::There => self.view.apps_said = Some(k!("It is on the list already.")),
                    Paste::Full => self.view.apps_said = Some(k!("The list is full: take one off first.")),
                    Paste::NotALink => self.view.apps_said = Some(k!("The clipboard has no website link.")),
                }
            }
        }
    }

    fn on_calendar(&mut self, h: CalHit) {
        match h {
            CalHit::Provider(i) => self.view.provider = i,
            CalHit::Open(i) => shell_open(PROVIDERS[i.min(PROVIDERS.len() - 1)].page),
            CalHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                feeds::add(&text);
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_CHECK, CHECK_MS, None);
                }
            }
            CalHit::Remove(i) => feeds::remove(i),
        }
    }

    fn on_drag(&mut self, x: f32) {
        let Some((i, track, _)) = self.view.drag else { return };
        let Some((_, _, min, max, step)) = self.view.slider_of(i) else { return };
        let v = slider_value((x - track.x) / track.w, min, max, step);
        self.view.drag = Some((i, track, v));
        self.redraw();
    }

    fn on_drag_end(&mut self) {
        // Taken before letting go, which runs WM_CAPTURECHANGED at once.
        let drag = self.view.drag.take();
        unsafe {
            let _ = ReleaseCapture();
        }
        // A finger leaves nothing under it to light up.
        self.view.ptr = if touch::from_finger() { Pointer::default() } else { Pointer { down: false, ..self.view.ptr } };
        let Some((i, _, v)) = drag else { return };
        if let Some((t, k, _, _, step)) = self.view.slider_of(i) {
            self.write(t, k, &slider_toml(v, step));
        }
        self.redraw();
    }

    /// Sets one key in config.toml (the island reloads it by itself).
    fn write(&mut self, table: &str, key: &str, value: &str) {
        self.write_all(table, &[(key, value)]);
    }

    /// The title bar, in the current language.
    fn retitle(&self) {
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(tr("Ripple Island Settings")));
        }
    }

    fn write_all(&mut self, table: &str, keys: &[(&str, &str)]) {
        match super::edit::save_keys(table, keys) {
            Ok(c) => {
                // The words change at once; the island follows when it reads the file.
                if crate::i18n::apply(&c.general.language) {
                    self.retitle();
                }
                self.view.set_cfg(c);
            }
            Err(e) => log::debug(&format!("settings: {e}")),
        }
    }
}

impl View {
    /// Shows these settings, with the tabs listed as they have them.
    fn set_cfg(&mut self, cfg: Config) {
        self.cfg = cfg;
        self.arrange();
    }

    fn arrange(&mut self) {
        for page in &mut self.pages {
            arrange_tabs(&mut page.rows, &self.cfg.panels);
        }
    }

    /// The tabs that are on, as rows of the page (they are its first).
    fn tabs_on(&self) -> usize {
        self.pages[self.page].rows.iter().take_while(|r| matches!(r.control, Control::Panel(n) if panel_on(&self.cfg.panels, n))).count()
    }

    /// The top of the dragged tab's row, from the top of the page's first
    /// card, kept within its list.
    fn dragged_top(&self, d: &TabDrag, heights: &[f32], h: f32) -> f32 {
        let end: f32 = heights.iter().sum();
        (d.y - d.grab - (TOP - self.scroll + HEADING_H)).clamp(0.0, (end - h).max(0.0))
    }

    /// Puts the dragged tab where the pointer has it.
    fn move_tab(&mut self) {
        let Some(d) = self.tab_drag.filter(|d| d.moved) else { return };
        self.clamp_scroll();
        let rows = &self.pages[self.page].rows[..self.tabs_on()];
        let Some(from) = rows.iter().position(|r| matches!(r.control, Control::Panel(n) if n == d.name)) else { return };
        let heights: Vec<f32> = rows.iter().map(|r| self.row_height(r)).collect();
        let to = dragged_to(&heights, from, self.dragged_top(&d, &heights, heights[from]));
        if to == from {
            return;
        }
        let mut shown = crate::panels::panel_order(&self.cfg.panels);
        let id = shown.remove(from);
        shown.insert(to, id);
        self.cfg.panels = crate::panels::reordered(&self.cfg.panels, &shown);
        self.arrange();
    }

    /// Scrolls the list of tabs along while one is dragged near the edge of
    /// what shows of it; whether it moved.
    fn scroll_for_tab(&mut self) -> bool {
        let Some(d) = self.tab_drag.filter(|d| d.moved) else { return false };
        let list: f32 = HEADING_H + self.pages[self.page].rows[..self.tabs_on()].iter().map(|r| self.row_height(r)).sum::<f32>();
        let was = self.scroll;
        if d.y < TOP + TAB_EDGE {
            self.scroll -= TAB_SCROLL;
        } else if d.y > self.size.1 - TAB_EDGE {
            // No further than the end of the list.
            self.scroll = (self.scroll + TAB_SCROLL).min((list + BOTTOM_ROOM - (self.size.1 - TOP)).max(was));
        }
        self.clamp_scroll();
        self.move_tab();
        self.scroll != was
    }

    /// The whole window; `backdrop` when Windows paints no glass behind it.
    fn draw(&self, p: &mut Painter, backdrop: bool, hits: &mut Vec<(RectF, Hit)>) {
        let (w, h) = self.size;
        if backdrop {
            p.round_rect(RectF { x: 0.0, y: 0.0, w, h }, 0.0, SOLID);
        }
        self.draw_sidebar(p, hits);
        self.draw_page(p, RectF { x: SIDEBAR_W, y: 0.0, w: w - SIDEBAR_W, h }, hits);
    }

    fn draw_sidebar(&self, p: &mut Painter, hits: &mut Vec<(RectF, Hit)>) {
        draw_brand(p);
        for (i, page) in self.pages.iter().enumerate() {
            let r = RectF { x: NAV_X, y: NAV_TOP + i as f32 * NAV_STEP, w: SIDEBAR_W - 2.0 * NAV_X, h: NAV_H };
            self.draw_nav(p, r, page, i == self.page);
            hits.push((r, Hit::Nav(i)));
        }
    }

    /// One page in the sidebar: its icon in its colour and its name, on a
    /// lighter layer with the accent's bar beside it when chosen.
    fn draw_nav(&self, p: &mut Painter, r: RectF, page: &Page, on: bool) {
        nav_item(p, r, self.ptr.look(r), on, page.colour, page.glyph, tr(page.title));
    }

    fn row_height(&self, r: &Row) -> f32 {
        row_height(r, self.content_w(), &self.cfg)
    }

    /// How wide the page's cards are.
    fn content_w(&self) -> f32 {
        (self.size.0 - SIDEBAR_W - 2.0 * PAD).min(CONTENT_MAX_W)
    }

    /// The preview's height and the gap under it, on the page that has one
    /// (the one with the themes).
    fn preview_room(page: &Page) -> f32 {
        if page.rows.iter().any(|r| matches!(r.control, Control::Themes)) { PREVIEW_H + CARD_GAP } else { 0.0 }
    }

    /// How tall each row of the page is, with the heading over it.
    fn row_heights(&self) -> Vec<f32> {
        self.pages[self.page].rows.iter().map(|r| heading_h(r) + self.row_height(r)).collect()
    }

    /// Keeps the page's scroll within its content.
    fn clamp_scroll(&mut self) {
        let page = &self.pages[self.page];
        let (_, rows) = stack(&self.row_heights(), &cards(&page.rows));
        let total = Self::preview_room(page) + rows;
        let view_h = self.size.1 - TOP;
        self.scroll = self.scroll.clamp(0.0, (total - view_h + BOTTOM_ROOM).max(0.0));
    }

    fn draw_page(&self, p: &mut Painter, area: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let page = &self.pages[self.page];
        let (x, w) = (area.x + PAD, self.content_w());
        draw_head(p, page, x, w);
        let view = RectF { x: area.x, y: TOP, w: area.w, h: area.h - TOP };
        if self.scroll > 0.0 {
            // A fine line where the cards slide under the title.
            widgets::hairline(p, area.x, TOP - 1.0, area.w);
        }
        p.push_clip(view);
        let mut y = TOP - self.scroll;
        if Self::preview_room(page) > 0.0 {
            self.draw_preview(p, RectF { x, y, w, h: PREVIEW_H });
            y += Self::preview_room(page);
        }
        let heights = self.row_heights();
        let groups = cards(&page.rows);
        let (ys, _) = stack(&heights, &groups);
        let shows = |r: RectF| r.y + r.h > view.y && r.y < view.y + view.h;
        let dragged = self.tab_drag.filter(|d| d.moved);
        let mut lifted = None;
        for g in groups {
            let last = g.end - 1;
            for i in g.clone() {
                let r = RectF { x, y: y + ys[i], w, h: heights[i] };
                if !shows(r) {
                    continue;
                }
                let row = &page.rows[i];
                let head = heading_h(row);
                if let Some((title, hint)) = row.heading {
                    draw_heading(p, r, title, hint);
                }
                let r = RectF { y: r.y + head, h: r.h - head, ..r };
                // Each setting on a card of its own, a little apart.
                let c = row_card(r, i == g.start, i == last);
                if matches!((&row.control, &dragged), (Control::Panel(n), Some(d)) if *n == d.name) {
                    // Its place, while the tab itself is under the pointer.
                    p.round_rect(c, R_CARD, faint(0x06));
                    lifted = Some((i, r.h));
                    continue;
                }
                widgets::card(p, c);
                if page.rows[i].control.flips() {
                    widgets::card_lit(p, c, self.ptr.look(r));
                }
                self.draw_row(p, r, i, &page.rows[i], hits);
            }
        }
        if let (Some(d), Some((i, h))) = (dragged, lifted) {
            let on: Vec<f32> = page.rows[..self.tabs_on()].iter().map(|r| self.row_height(r)).collect();
            let r = RectF { x, y: y + HEADING_H + self.dragged_top(&d, &on, h), w, h };
            let c = row_card(r, false, false);
            p.round_rect(c, R_CARD, LIFTED);
            p.round_rect_stroke(c, R_CARD, 1.5, p.theme.accent);
            self.draw_row(p, r, i, &page.rows[i], hits);
        }
        p.pop_clip();
        hits.retain(|(r, h)| matches!(h, Hit::Nav(_)) || shows(*r));
    }

    /// The island as it will look: closed and open, in the current theme.
    fn draw_preview(&self, p: &mut Painter, r: RectF) {
        widgets::card(p, r);
        let theme = self.cfg.active_theme();
        let isl = &self.cfg.island;
        let fill = Rgba(theme.tint.0, theme.tint.1, theme.tint.2, theme.tint.3.max(0xC0));
        // Too wide for its half, it is drawn smaller.
        let cw = crate::layout::closed_width(isl);
        let ck = ((r.w / 2.0 - 40.0) / cw).min(1.0);
        let (cw, ch) = (cw * ck, isl.collapsed_h * ck);
        let closed = RectF { x: r.x + r.w * 0.25 - cw / 2.0, y: r.y + (r.h - ch) / 2.0, w: cw, h: ch };
        p.round_rect(closed, (isl.radius_collapsed * ck).min(closed.h / 2.0), fill);
        p.circle(closed.x + closed.w - 18.0 * ck, closed.y + closed.h / 2.0, 3.5 * ck, theme.accent);
        let k = (r.h - 24.0) / isl.expanded_h;
        let open = RectF { w: isl.expanded_w * k, h: isl.expanded_h * k, x: r.x + r.w * 0.72 - isl.expanded_w * k / 2.0, y: r.y + 12.0 };
        p.round_rect(open, isl.radius_expanded * k, fill);
        let st = TextStyle { size: 11.0, align: Align::Center, ..TextStyle::default() };
        p.text(&format!("{} · {} · {}", tr("Music"), tr("Tasks"), tr("Clipboard")), RectF { y: open.y + 8.0, h: 16.0, ..open }, &TextStyle { color: theme.text, ..st });
        p.progress(RectF { x: open.x + 16.0, y: open.y + open.h - 22.0, w: open.w - 32.0, h: 4.0 }, 0.4, theme.accent);
    }

    /// How wide a row's control is, so its words stop short of it.
    fn control_w(&self, p: &Painter, row: &Row) -> f32 {
        match &row.control {
            Control::Toggle { .. } | Control::Panel(_) => {
                let st = TextStyle { size: 14.0, ..TextStyle::default() };
                let words = p.text_width(tr("On"), &st).max(p.text_width(tr("Off"), &st)).ceil();
                widgets::SWITCH_W + widgets::SWITCH_WORDS_GAP + words
            }
            Control::Choice { options, .. } => widgets::segments_width(p, &labels(options)),
            Control::Tempo => widgets::segments_width(p, &TEMPOS.map(|t| tr(t.0))),
            Control::Slider { .. } => SLIDER_W + VALUE_W,
            _ => 0.0,
        }
    }

    /// How far on the switch for `table`.`key` is drawn, from 0 to 1: `on`,
    /// unless it was just flipped there and is still sliding.
    fn slid(&self, table: &str, key: &str, on: bool) -> f32 {
        let settled = if on { 1.0 } else { 0.0 };
        match self.flip {
            Some((t, k, to, at)) if t == table && k == key && to == on => {
                let s = widgets::slide(at.elapsed().as_millis() as u64);
                if on { s } else { 1.0 - s }
            }
            _ => settled,
        }
    }

    fn draw_row(&self, p: &mut Painter, r: RectF, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        // A switch's whole card is pressed to flip it, so the whole card lights up.
        let look = if row.control.flips() { self.ptr.look(r) } else { Look::Idle };
        self.draw_label(p, r, row);
        let cy = r.y + r.h / 2.0;
        let right = r.x + r.w - INSET;
        match &row.control {
            Control::Toggle { table, key, get } => {
                let on = get(&self.cfg);
                widgets::switch_at(p, right, cy, self.slid(table, key, on), look);
                widgets::switch_words(p, right, cy, tr(if on { "On" } else { "Off" }));
                hits.push((r, Hit::Toggle(table, key, !on)));
            }
            Control::Panel(name) => {
                let on = panel_on(&self.cfg.panels, name);
                widgets::switch_at(p, right, cy, self.slid("panels", name, on), look);
                widgets::switch_words(p, right, cy, tr(if on { "On" } else { "Off" }));
                hits.push((r, Hit::Panel(name, !on)));
                if on {
                    let grip = RectF { w: INSET + GRIP_W, ..r };
                    p.icon('\u{E76F}', RectF { x: r.x + INSET, w: GRIP_ICON, ..r }, GRIP_ICON, faint(if self.ptr.look(grip) == Look::Idle { 0x80 } else { 0xE0 }));
                    hits.push((grip, Hit::Grip(name)));
                }
            }
            Control::Choice { table, key, options, get } => {
                let names = labels(options);
                let cur = get(&self.cfg);
                let chosen = options.iter().position(|(v, _)| *v == cur);
                let x = right - widgets::segments_width(p, &names);
                let segs = widgets::segments(p, &self.ptr, x, cy, &names, chosen);
                hits.extend(segs.into_iter().zip(options.iter()).map(|(s, (v, _))| (s, Hit::Choice(table, key, v))));
            }
            Control::Tempo => {
                let names = TEMPOS.map(|t| tr(t.0));
                let x = right - widgets::segments_width(p, &names);
                let segs = widgets::segments(p, &self.ptr, x, cy, &names, tempo_of(&self.cfg));
                hits.extend(segs.into_iter().enumerate().map(|(i, s)| (s, Hit::Tempo(i))));
            }
            Control::Slider { .. } => self.draw_slider(p, right, cy, i, row, hits),
            Control::Themes => self.draw_themes(p, r, hits),
            Control::Muted => {
                let hint = tr("None. Use the bell-off button on a notification to mute its app.");
                self.draw_chips(p, r, &self.cfg.notifications.muted_apps, hint, Hit::Unmute, hits);
            }
            Control::Skipped => {
                let hint = tr("None. Use the button on a clipboard item to skip its app.");
                self.draw_chips(p, r, &self.cfg.clipboard.skip_apps, hint, Hit::Unskip, hits);
            }
            Control::DataFolder => draw_data(p, &self.ptr, r, hits),
            Control::Updates => draw_updates(p, &self.ptr, r, &crate::update::status(), hits),
            Control::Support => draw_support(p, &self.ptr, r, crate::update::SUPPORT, hits),
            Control::Language => self.draw_languages(p, r, hits),
            Control::Calendars => {
                let mut cal = Vec::new();
                let asked = (0..crate::calendar::feeds::feeds().len()).find(|i| self.confirm.asks(&Hit::Cal(CalHit::Remove(*i))));
                calendars::draw(p, &self.ptr, r, self.provider, asked, &mut cal);
                hits.extend(cal.into_iter().map(|(r, h)| (r, Hit::Cal(h))));
            }
            Control::AiAssistants | Control::AiAdd | Control::Player | Control::Sites => {
                let mut got = Vec::new();
                match row.control {
                    Control::AiAssistants => {
                        let asked = (0..self.cfg.ai.apps.len()).find(|i| self.confirm.asks(&Hit::Apps(AppsHit::Remove(*i))));
                        apps::draw_assistants(p, &self.ptr, r, &self.cfg, asked, &mut got);
                    }
                    Control::AiAdd => apps::draw_add(p, &self.ptr, r, &self.cfg, self.apps_said.map(tr), &mut got),
                    Control::Sites => {
                        let asked = (0..self.cfg.music.sites.len()).find(|i| self.confirm.asks(&Hit::Apps(AppsHit::RemoveSite(*i))));
                        apps::draw_sites(p, &self.ptr, r, &self.cfg, asked, self.apps_said.map(tr), &mut got);
                    }
                    _ => apps::draw_player(p, &self.ptr, r, &self.cfg, &mut got),
                }
                hits.extend(got.into_iter().map(|(r, h)| (r, Hit::Apps(h))));
            }
        }
    }

    /// The row's name, and what it does under it; a block's sit at its top.
    fn draw_label(&self, p: &mut Painter, r: RectF, row: &Row) {
        let room = self.control_w(p, row);
        // A tab that can be dragged has its grip first.
        let grip = if matches!(row.control, Control::Panel(n) if panel_on(&self.cfg.panels, n)) { GRIP_W } else { 0.0 };
        let x = r.x + INSET + grip;
        let w = r.w - 2.0 * INSET - grip - if room > 0.0 { room + 16.0 } else { 0.0 };
        let has_desc = !row.desc.is_empty();
        let top = if row.control.is_block() || has_desc { r.y + 12.0 } else { r.y + (r.h - 20.0) / 2.0 };
        let label = TextStyle { size: 14.0, color: WHITE, ..TextStyle::default() };
        p.text(tr(row.label), RectF { x, y: top, w, h: 20.0 }, &label);
        if has_desc {
            let d = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
            p.text(tr(row.desc), RectF { x, y: top + 21.0, w, h: 18.0 }, &d);
        }
    }

    fn draw_slider(&self, p: &mut Painter, right: f32, cy: f32, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        let Control::Slider { min, max, step, unit, get, .. } = &row.control else { return };
        let dragged = matches!(self.drag, Some((di, _, _)) if di == i);
        let v = match self.drag {
            Some((di, _, dv)) if di == i => dv,
            _ => get(&self.cfg),
        };
        let track = RectF { x: right - SLIDER_W, y: cy - 10.0, w: SLIDER_W, h: 20.0 };
        let hit = RectF { x: track.x - 10.0, y: cy - 14.0, w: track.w + 20.0, h: 28.0 };
        let look = if dragged { Look::Pressed } else { self.ptr.look(hit) };
        widgets::slider(p, track, (v - min) / (max.now(&self.cfg) - min), look);
        let st = TextStyle { size: 12.0, color: faint(0xC8), align: Align::Right, mono: true, ..TextStyle::default() };
        p.text(&slider_text(v, *step, unit), RectF { x: track.x - VALUE_W, y: cy - 9.0, w: VALUE_W - 16.0, h: 18.0 }, &st);
        hits.push((hit, Hit::Slider(i, track)));
    }

    fn draw_themes(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let in_row = themes_in_row(r.w);
        for (i, name) in self.cfg.theme_names().into_iter().enumerate() {
            let Some(t) = self.cfg.themes.get(name) else { continue };
            let x = r.x + INSET + (i % in_row) as f32 * (SWATCH_W + SWATCH_GAP);
            let card = RectF { x, y: r.y + 60.0 + (i / in_row) as f32 * SWATCH_STEP, w: SWATCH_W, h: 62.0 };
            let look = self.ptr.look(card);
            let ring = RectF { x: card.x - 3.5, y: card.y - 3.5, w: card.w + 7.0, h: card.h + 7.0 };
            if *name == self.cfg.theme {
                p.round_rect_stroke(ring, R_CARD + 2.0, 2.0, p.theme.accent);
            } else if look != Look::Idle {
                p.round_rect_stroke(ring, R_CARD + 2.0, 1.5, lit(0x40, look));
            }
            let fill = Rgba(t.tint.0, t.tint.1, t.tint.2, t.tint.3.max(0xD0));
            p.round_rect(card, R_CARD - 1.0, fill);
            p.sheen(card, R_CARD - 1.0, WHITE, 0x14);
            p.round_rect_stroke(card, R_CARD - 1.0, 1.0, faint(0x18));
            p.round_rect(RectF { x: card.x + 14.0, y: card.y + 14.0, w: 44.0, h: 10.0 }, 5.0, Rgba(t.text.0, t.text.1, t.text.2, 0xE0));
            p.circle(card.x + card.w - 18.0, card.y + 19.0, 5.0, t.accent);
            let st = TextStyle { size: 12.0, weight: 600, color: t.text, ..TextStyle::default() };
            p.text(&theme_name(name), RectF { x: card.x + 14.0, y: card.y + 34.0, w: card.w - 20.0, h: 18.0 }, &st);
            if look == Look::Pressed {
                p.round_rect(card, R_CARD - 1.0, Rgba(0, 0, 0, 0x30));
            }
            hits.push((card, Hit::Theme(name.to_string())));
        }
    }

    /// Every language as a chip; "Same as Windows" says which one that is.
    fn draw_languages(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let in_row = languages_in_row(r.w);
        // The chips share the card's width.
        let w = (r.w - 2.0 * INSET - (in_row - 1) as f32 * LANG_GAP) / in_row as f32;
        let chosen = chosen_language(&self.cfg.general.language);
        for (i, (code, name)) in languages().into_iter().enumerate() {
            let x = r.x + INSET + (i % in_row) as f32 * (w + LANG_GAP);
            let chip = RectF { x, y: r.y + LANG_TOP + (i / in_row) as f32 * LANG_STEP, w, h: LANG_H };
            let system = code == crate::i18n::SYSTEM;
            let sub = system.then(|| crate::i18n::windows_lang().native_name());
            widgets::chip(p, &self.ptr, chip, if system { tr(name) } else { name }, sub, code == chosen);
            hits.push((chip, Hit::Language(code)));
        }
    }

    /// A list of apps as chips, each with × to take it off; `hint` when empty.
    fn draw_chips(&self, p: &mut Painter, r: RectF, list: &[String], hint: &str, off: fn(String) -> Hit, hits: &mut Vec<(RectF, Hit)>) {
        let y = r.y + 58.0;
        if list.is_empty() {
            let st = TextStyle { size: 12.0, color: faint(0x80), ..TextStyle::default() };
            p.text(hint, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: 20.0 }, &st);
            return;
        }
        let st = TextStyle { size: 12.0, color: WHITE, ..TextStyle::default() };
        let mut x = r.x + INSET;
        for app in list {
            let w = p.text_width(app, &st).ceil().max(p.text_width(tr("Remove?"), &TextStyle { weight: 600, ..st }).ceil()) + 40.0;
            let chip = RectF { x, y, w, h: 28.0 };
            let x_btn = RectF { x: chip.x + chip.w - 26.0, w: 24.0, ..chip };
            if self.confirm.asks(&off(app.clone())) {
                widgets::asked_chip(p, chip, 12.0);
                widgets::cross(p, &self.ptr, x_btn, 9.0);
                hits.push((chip, off(app.clone())));
                x += w + 8.0;
                continue;
            }
            p.round_rect(chip, R_CONTROL, faint(0x14));
            p.round_rect_stroke(chip, R_CONTROL, 1.0, faint(0x14));
            p.text(app, RectF { x: chip.x + 12.0, w: chip.w - 34.0, ..chip }, &st);
            widgets::cross(p, &self.ptr, x_btn, 9.0);
            hits.push((x_btn, off(app.clone())));
            x += w + 8.0;
        }
    }

    fn slider_of(&self, i: usize) -> Option<(&'static str, &'static str, f32, f32, f32)> {
        match self.pages[self.page].rows.get(i)?.control {
            Control::Slider { table, key, min, max, step, .. } => Some((table, key, min, max.now(&self.cfg), step)),
            _ => None,
        }
    }
}

/// A tiny island as the logo, the app's name and "Settings".
/// A sidebar line, as Windows' navigation draws it: lit under the pointer;
/// when chosen, on a lighter layer with a short accent bar at its start.
fn nav_item(p: &mut Painter, r: RectF, look: Look, on: bool, colour: Rgba, glyph: char, name: &str) {
    let fill = match (on, look) {
        (true, Look::Pressed) | (false, Look::Hover) => 0x0A,
        (true, _) => 0x0F,
        (false, Look::Pressed) => 0x06,
        (false, Look::Idle) => 0x00,
    };
    if fill > 0 {
        p.round_rect(r, R_CONTROL, faint(fill));
    }
    if on {
        let bar = RectF { x: r.x, y: r.y + (r.h - NAV_BAR_H) / 2.0, w: NAV_BAR_W, h: NAV_BAR_H };
        p.round_rect(bar, NAV_BAR_W / 2.0, p.theme.accent);
    }
    p.icon(glyph, RectF { x: r.x + 14.0, w: NAV_ICON, ..r }, NAV_ICON, colour);
    let st = TextStyle { size: 14.0, color: WHITE, ..TextStyle::default() };
    p.text(name, RectF { x: r.x + 44.0, w: r.w - 50.0, ..r }, &st);
}

/// The app's name over "Settings", beside its little notch.
fn draw_brand(p: &mut Painter) {
    let accent = p.theme.accent;
    p.round_rect(RectF { x: 20.0, y: 32.0, w: 26.0, h: 10.0 }, 5.0, Rgba(0, 0, 0, 0xFF));
    p.circle(41.0, 37.0, 2.0, accent);
    let title = TextStyle { size: 14.0, weight: 600, color: WHITE, ..TextStyle::default() };
    p.text("Ripple Island", RectF { x: 56.0, y: 22.0, w: 160.0, h: 20.0 }, &title);
    let sub = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
    p.text(tr("Settings"), RectF { x: 56.0, y: 41.0, w: 160.0, h: 16.0 }, &sub);
}

/// The page's title, large as Windows' Settings has it, with its one line under it.
fn draw_head(p: &mut Painter, page: &Page, x: f32, w: f32) {
    let title = TextStyle { size: 28.0, weight: 600, color: WHITE, ..TextStyle::default() };
    p.text(tr(page.title), RectF { x, y: TITLE_Y, w, h: 38.0 }, &title);
    let sub = TextStyle { size: 13.0, color: faint(0xA8), ..TextStyle::default() };
    p.text(tr(page.subtitle), RectF { x, y: SUBTITLE_Y, w, h: 20.0 }, &sub);
}

/// Between two settings' cards in a group.
const ROW_GAP: f32 = 4.0;

/// A row's card: its rect, a little in from the next row on each side it has one.
fn row_card(r: RectF, first: bool, last: bool) -> RectF {
    let top = if first { 0.0 } else { ROW_GAP / 2.0 };
    let bottom = if last { 0.0 } else { ROW_GAP / 2.0 };
    RectF { y: r.y + top, h: r.h - top - bottom, ..r }
}

/// The words over a card, with the gap down to it.
const HEADING_H: f32 = 32.0;

fn heading_h(r: &Row) -> f32 {
    if r.heading.is_some() { HEADING_H } else { 0.0 }
}

/// A list's title at the top of `r`, and a line about it beside it.
fn draw_heading(p: &mut Painter, r: RectF, title: &str, hint: &str) {
    let st = TextStyle { size: 14.0, weight: 600, color: WHITE, ..TextStyle::default() };
    p.text(tr(title), RectF { h: 20.0, ..r }, &st);
    if !hint.is_empty() {
        let x = p.text_width(tr(title), &st).ceil() + 12.0;
        let sub = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
        p.text(tr(hint), RectF { x: r.x + x, w: r.w - x, h: 21.0, ..r }, &sub);
    }
}

/// The grip of a tab that can be dragged, and the room it takes from the words.
const GRIP_ICON: f32 = 14.0;
const GRIP_W: f32 = 28.0;
/// The card of a dragged tab: nothing shows through it.
const LIFTED: Rgba = Rgba(0x34, 0x34, 0x34, 0xFF);

/// A row: without a description, and with one.
const ROW_H: f32 = 50.0;
const ROW_DESC_H: f32 = 64.0;

/// A slider's track, and the room for its value to its left.
const SLIDER_W: f32 = 220.0;
const VALUE_W: f32 = 80.0;

/// Theme cards.
const SWATCH_W: f32 = 104.0;
const SWATCH_GAP: f32 = 14.0;
const SWATCH_STEP: f32 = 76.0;

/// Language chips: from the row's top to the first, their least width and
/// their height, and the step from one line of them to the next.
const LANG_TOP: f32 = 60.0;
const LANG_W: f32 = 130.0;
const LANG_H: f32 = 42.0;
const LANG_GAP: f32 = 10.0;
const LANG_STEP: f32 = LANG_H + LANG_GAP;

fn languages_in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + LANG_GAP) / (LANG_W + LANG_GAP)).max(1.0) as usize
}

/// The language row's height in a card this wide.
fn language_height(w: f32) -> f32 {
    LANG_TOP + languages().len().div_ceil(languages_in_row(w)) as f32 * LANG_STEP - LANG_GAP + 20.0
}

/// How many fit side by side in a row this wide.
fn themes_in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + SWATCH_GAP) / (SWATCH_W + SWATCH_GAP)).max(1.0) as usize
}

fn row_height(r: &Row, w: f32, cfg: &Config) -> f32 {
    match r.control {
        Control::Themes => 66.0 + cfg.themes.len().div_ceil(themes_in_row(w)) as f32 * SWATCH_STEP,
        Control::AiAssistants => apps::assistants_height(cfg, w),
        Control::AiAdd => apps::add_height(cfg, w),
        Control::Player => apps::player_height(cfg, w),
        Control::Sites => apps::sites_height(cfg, w),
        Control::Muted | Control::Skipped => 100.0,
        Control::DataFolder => 150.0,
        Control::Updates => 112.0,
        Control::Support => support_height(w),
        Control::Calendars => calendars::height(feeds::feeds().len()),
        Control::Language => language_height(w),
        _ if r.desc.is_empty() => ROW_H,
        _ => ROW_DESC_H,
    }
}

/// The words of a choice's options, in the current language.
fn labels(options: &[(&'static str, &'static str)]) -> Vec<&'static str> {
    options.iter().map(|(_, l)| tr(l)).collect()
}

/// With Windows' transparency off there is no acrylic: paint a deep
/// background with soft colour glows so the frosted cards still read as glass.
pub fn aurora(p: &mut Painter, w: f32, h: f32) {
    p.round_rect(RectF { x: 0.0, y: 0.0, w, h }, 0.0, Rgba(0x0E, 0x0E, 0x14, 0xFF));
    let a = p.theme.accent;
    for (cx, cy, r, c) in [
        (w * 0.85, h * 0.10, h * 0.70, Rgba(a.0, a.1, a.2, 0x40)),
        (w * 0.30, h * 1.00, h * 0.80, Rgba(0x8A, 0x3F, 0xFC, 0x55)),
        (w * 0.02, h * 0.15, h * 0.45, Rgba(0xFF, 0x3D, 0x9A, 0x38)),
    ] {
        p.glow(cx, cy, r, c);
    }
}

fn draw_data(p: &mut Painter, ptr: &Pointer, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
    let mono = TextStyle { size: 12.0, color: faint(0xD8), mono: true, ..TextStyle::default() };
    let dir = config::data_dir();
    p.text(&dir.to_string_lossy(), RectF { x: r.x + INSET, y: r.y + 58.0, w: r.w - 2.0 * INSET, h: 18.0 }, &mono);
    draw_buttons(p, ptr, r.x + INSET, r.y + 86.0, [(tr("Open data folder"), Hit::OpenData), (tr("Open config file"), Hit::OpenConfig)], hits);
    let ident = if crate::notifications::listener::has_package_identity() { tr("Notifications: set up") } else { tr("Notifications: not set up yet: see the Notifications tab") };
    let st = TextStyle { size: 11.5, color: faint(0x88), ..TextStyle::default() };
    p.text(ident, RectF { x: r.x + INSET, y: r.y + 124.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
}

fn draw_buttons<const N: usize>(p: &mut Painter, ptr: &Pointer, mut x: f32, y: f32, all: [(&str, Hit); N], hits: &mut Vec<(RectF, Hit)>) {
    for (label, hit) in all {
        let b = widgets::button(p, ptr, x, y, label);
        hits.push((b, hit));
        x += b.w + 10.0;
    }
}

/// Where things stand (if there is anything to say), and what the button is for.
fn update_words(s: &Status) -> (Option<String>, &'static str, Hit) {
    let check = |words: &str| ((!words.is_empty()).then(|| words.to_string()), tr("Check for updates"), Hit::CheckUpdate);
    match s {
        Status::Unknown if crate::store::STORE => check(tr("Updates come from the Microsoft Store")),
        Status::Unknown => check(""),
        Status::Looking => check(tr("Looking…")),
        Status::Latest => check(tr("This is the newest")),
        Status::Trouble => check(tr("GitHub couldn't be asked")),
        Status::Ready(o) => (Some(trf("{} is ready", &[&o.version])), tr("Install and restart"), Hit::InstallUpdate),
    }
}

/// From this width on both authors fit beside each other; below, the second is this much lower. Who helped comes under them.
const SUPPORT_BESIDE: f32 = 520.0;
const SUPPORT_STEP: f32 = 72.0;

fn support_height(w: f32) -> f32 {
    112.0 + SUPPORT_STEP * if w < SUPPORT_BESIDE { 2.0 } else { 1.0 }
}

/// This program and its author's support page (when there is one), and beside it whose code it is built on, with theirs.
fn draw_support(p: &mut Painter, ptr: &Pointer, r: RectF, mine: Option<&'static str>, hits: &mut Vec<(RectF, Hit)>) {
    let st = TextStyle { size: 12.0, color: faint(0xD8), ..TextStyle::default() };
    let beside = r.w >= SUPPORT_BESIDE;
    let w = if beside { (r.w - 3.0 * INSET) / 2.0 } else { r.w - 2.0 * INSET };
    let (x, y) = if beside { (r.x + 2.0 * INSET + w, r.y) } else { (r.x + INSET, r.y + SUPPORT_STEP) };
    p.text(&format!("Ripple Island {} · DrQwerciaks", env!("CARGO_PKG_VERSION")), RectF { x: r.x + INSET, y: r.y + 40.0, w, h: 18.0 }, &st);
    let own = (tr("Project page"), Hit::Project);
    match mine {
        Some(page) => draw_buttons(p, ptr, r.x + INSET, r.y + 68.0, [(tr("Support me"), Hit::Web(page)), own], hits),
        None => draw_buttons(p, ptr, r.x + INSET, r.y + 68.0, [own], hits),
    }
    p.text(&trf("Built on the code of {}", &[&"PixelPerch (MIT)"]), RectF { x, y: y + 40.0, w, h: 18.0 }, &st);
    draw_buttons(p, ptr, x, y + 68.0, [(trf("Support {}", &[&"Rover1218"]).as_str(), Hit::Web(crate::update::SUPPORT_FIRST))], hits);
    let (x, y) = (r.x + INSET, r.y + support_height(r.w) - 112.0);
    p.text(&trf("Ideas and testing: {}", &[&"IAmSympathy"]), RectF { x, y: y + 40.0, w, h: 18.0 }, &st);
    draw_buttons(p, ptr, x, y + 68.0, [("GitHub", Hit::Web(crate::update::HELPER))], hits);
}

fn draw_updates(p: &mut Painter, ptr: &Pointer, r: RectF, status: &Status, hits: &mut Vec<(RectF, Hit)>) {
    let (words, label, hit) = update_words(status);
    let st = TextStyle { size: 12.0, color: faint(0xD8), ..TextStyle::default() };
    let version = trf("Version {}", &[&env!("CARGO_PKG_VERSION")]);
    let line = match words {
        Some(w) => format!("{version} · {w}"),
        None => version,
    };
    p.text(&line, RectF { x: r.x + INSET, y: r.y + 40.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
    draw_buttons(p, ptr, r.x + INSET, r.y + 68.0, [(label, hit), (tr("Project page"), Hit::Project)], hits);
}

/// What a theme card says: the built-in ones in the current language,
/// one of the user's own as it is named.
fn theme_name(name: &str) -> String {
    let builtin = match name {
        config::WALLPAPER_THEME => k!("Wallpaper"),
        // (a name, the same in every language)
        config::RUSTYFILES_THEME => return "Rustyfiles".to_string(),
        "glass" => k!("Glass"),
        "mono" => k!("Mono"),
        "black" => k!("Black"),
        "graphite" => k!("Graphite"),
        "light" => k!("Light"),
        "ocean" => k!("Ocean"),
        "forest" => k!("Forest"),
        "sunset" => k!("Sunset"),
        "rose" => k!("Rose"),
        "violet" => k!("Violet"),
        _ => return capitalise(name),
    };
    tr(builtin).to_string()
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn read_config() -> Config {
    let text = std::fs::read_to_string(config::config_path()).unwrap_or_default();
    config::parse(&text).unwrap_or_default()
}

fn shell_open(path: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
    }
}

/// Where each row starts below the top of the page's content, and how tall
/// it all is: the rows of a card touch, and cards stand `CARD_GAP` apart.
fn stack(heights: &[f32], cards: &[Range<usize>]) -> (Vec<f32>, f32) {
    let mut ys = vec![0.0; heights.len()];
    let mut y = 0.0;
    for (k, card) in cards.iter().enumerate() {
        if k > 0 {
            y += CARD_GAP;
        }
        for i in card.clone() {
            ys[i] = y;
            y += heights[i];
        }
    }
    (ys, y)
}

/// The place of the topmost thing under the pointer, if any.
fn under(hits: &[(RectF, Hit)], at: Option<(f32, f32)>) -> Option<RectF> {
    let (x, y) = at?;
    hits.iter().rev().map(|(r, _)| *r).find(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::model::pages;

    /// The window at its first size, less the title bar.
    const W: f32 = START_W;
    const H: f32 = START_H - 32.0;

    fn view(title: &str, ptr: Pointer) -> View {
        let pages = pages();
        let page = pages.iter().position(|p| p.title == title).expect("page");
        let mut v = View { pages, page, cfg: Config::default(), scroll: 0.0, drag: None, tab_drag: None, provider: 0, apps_said: None, confirm: Confirm::default(), ptr, size: (W, H), flip: None };
        v.arrange();
        v.clamp_scroll();
        v
    }

    fn drawn(name: &str, v: &View) -> Vec<(RectF, Hit)> {
        let mut hits = Vec::new();
        crate::ui::painter::shot::take(name, W as u32, H as u32, |p| v.draw(p, true, &mut hits));
        hits
    }

    #[test]
    fn every_page_draws_inside_the_window() {
        for page in pages() {
            let hits = drawn("settings-any", &view(page.title, Pointer::default()));
            assert!(hits.iter().any(|(_, h)| !matches!(h, Hit::Nav(_))), "{}", page.title);
            for (r, h) in &hits {
                assert!(r.x >= 0.0 && r.x + r.w <= W && r.y + r.h > 0.0, "{}: {h:?} at {r:?}", page.title);
            }
        }
    }

    #[test]
    fn a_flipped_switch_slides_from_its_old_side() {
        let mut v = view("General", Pointer::default());
        v.flip = Some(("general", "start_with_windows", true, Instant::now()));
        assert!(v.slid("general", "start_with_windows", true) < 0.2, "just flipped: still near off");
        assert_eq!(v.slid("general", "other", true), 1.0, "other switches stay put");
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "the change did not take: no slide");
        v.flip = Some(("general", "start_with_windows", false, Instant::now() - Duration::from_secs(1)));
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "settled off");
    }

    #[test]
    fn a_switch_flips_from_anywhere_on_its_row() {
        let hits = drawn("settings-general", &view("General", Pointer::default()));
        let (r, _) = hits.iter().find(|(_, h)| matches!(h, Hit::Toggle("general", "start_with_windows", _))).expect("switch row");
        assert!(r.w > W - SIDEBAR_W - 2.0 * PAD - 1.0 && r.h >= ROW_H, "{r:?}");
    }

    /// The Tabs page with these on.
    fn tabs_view(panels: &[&str]) -> View {
        let mut v = view("Tabs", Pointer::default());
        v.set_cfg(Config { panels: panels.iter().map(|p| p.to_string()).collect(), ..Config::default() });
        v
    }

    /// Takes hold of `name` in the middle of its row and moves the pointer to `y`.
    fn drag_to(v: &mut View, name: &'static str, y: f32) {
        let hits = drawn("settings-any", v);
        let (r, _) = hits.iter().find(|(_, h)| matches!(h, Hit::Panel(n, false) if *n == name)).expect("its row");
        let at = r.y + r.h / 2.0;
        v.tab_drag = Some(TabDrag { name, start: (r.x + 40.0, at), y, grab: at - r.y, moved: true, flips: true });
        v.move_tab();
    }

    #[test]
    fn a_dragged_tab_changes_the_order_of_those_that_are_on() {
        let mut v = tabs_view(&["music", "files", "nonsense", "notes", "controls"]);
        drag_to(&mut v, "music", TOP + HEADING_H + 1.5 * ROW_H + 10.0);
        assert_eq!(v.cfg.panels, ["files", "music", "nonsense", "notes", "controls"]);
        v.tab_drag = None;
        drag_to(&mut v, "controls", 0.0);
        assert_eq!(v.cfg.panels, ["controls", "files", "nonsense", "music", "notes"], "stops at the top");
        v.tab_drag = None;
        drag_to(&mut v, "controls", H);
        assert_eq!(v.cfg.panels, ["files", "music", "nonsense", "notes", "controls"], "not among those that are off");
    }

    #[test]
    fn a_long_list_scrolls_along_with_the_dragged_tab() {
        let mut v = tabs_view(&config::PANELS);
        drag_to(&mut v, "music", H - 5.0);
        for _ in 0..500 {
            v.scroll_for_tab();
        }
        assert_eq!(v.cfg.panels.last().map(String::as_str), Some("music"), "reached the end");
        v.tab_drag.as_mut().expect("held").y = TOP;
        for _ in 0..500 {
            v.scroll_for_tab();
        }
        assert_eq!((v.scroll, v.cfg.panels[0].as_str()), (0.0, "music"), "and back");
    }

    #[test]
    fn only_tabs_that_are_on_have_a_grip() {
        let v = tabs_view(&["music", "files"]);
        let hits = drawn("settings-any", &v);
        let grips: Vec<&str> = hits.iter().filter_map(|(_, h)| if let Hit::Grip(n) = h { Some(*n) } else { None }).collect();
        assert_eq!(grips, ["music", "files"]);
        assert!(hits.iter().any(|(_, h)| matches!(h, Hit::Panel(_, true))), "the others are below");
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_tab_lists() {
        let on = ["music", "files", "shelf", "clipboard", "calendar"];
        drawn("settings-tab-lists", &tabs_view(&on));
        let mut v = tabs_view(&on);
        drag_to(&mut v, "files", TOP + HEADING_H + 3.1 * ROW_H);
        drawn("settings-tab-drag", &v);
    }

    /// Run with NP_SHOTS set to look at them.
    /// Long and non-Latin text in the Settings window. Run alone with NP_SHOTS
    /// set: it changes the app's language while it draws.
    #[test]
    #[ignore]
    fn picture_settings_languages() {
        use crate::i18n::{Lang, set};
        for (lang, name) in [(Lang::Ja, "ja"), (Lang::Hi, "hi"), (Lang::De, "de"), (Lang::Ru, "ru"), (Lang::ZhCn, "zh"), (Lang::Ko, "ko")] {
            set(lang);
            drawn(&format!("settings-taskbar-{name}"), &view("Taskbar", Pointer::default()));
        }
        set(Lang::En);
    }

    #[test]
    fn the_support_card_has_a_button_for_us_only_when_there_is_a_page() {
        for (w, mine, count) in [(700.0, None, 3), (700.0, Some("https://example.com"), 4), (400.0, Some("https://example.com"), 4)] {
            let mut hits = Vec::new();
            let r = RectF { x: 0.0, y: 0.0, w, h: support_height(w) };
            crate::ui::painter::shot::take(&format!("support-{w}-{count}"), 700, 260, |p| draw_support(p, &Pointer::default(), r, mine, &mut hits));
            assert_eq!(hits.len(), count);
            assert!(hits.iter().all(|(b, _)| b.x + b.w <= r.w && b.y + b.h <= r.h));
            for page in [crate::update::SUPPORT_FIRST, crate::update::HELPER] {
                assert_eq!(hits.iter().filter(|(_, h)| matches!(h, Hit::Web(p) if *p == page)).count(), 1);
            }
        }
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_about() {
        drawn("settings-about", &view("Data & about", Pointer::default()));
    }

    /// Run alone with NP_SHOTS set: it changes the app's language.
    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_health() {
        use crate::i18n::{Lang, set};
        for (lang, name) in [(Lang::En, "en"), (Lang::Fr, "fr"), (Lang::De, "de"), (Lang::Ru, "ru"), (Lang::Hi, "hi")] {
            set(lang);
            let mut v = view("Health", Pointer::default());
            (v.cfg.health.water, v.cfg.health.bedtime) = (true, true);
            drawn(&format!("settings-health-{name}"), &v);
            let mut v = view("Notifications", Pointer::default());
            v.scroll = f32::MAX;
            v.clamp_scroll();
            drawn(&format!("settings-notifications-{name}"), &v);
        }
        for (lang, name) in [(Lang::En, "en"), (Lang::Fr, "fr")] {
            set(lang);
            for page in pages() {
                let mut v = view(page.title, Pointer::default());
                v.size = (W, 1250.0);
                let mut hits = Vec::new();
                let file = format!("page-{name}-{}", page.title.replace(|c: char| !c.is_ascii_alphanumeric(), ""));
                crate::ui::painter::shot::take(&file, W as u32, 1250, |p| v.draw(p, true, &mut hits));
            }
        }
        set(Lang::En);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_ai() {
        let mut v = view("AI", Pointer::default());
        v.cfg.ai.hidden = vec!["poe".into(), "kimi".into()];
        v.cfg.ai.apps = vec![
            config::AiApp { name: "Claude".into(), target: r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude".into() },
            config::AiApp { name: "Phind".into(), target: "https://www.phind.com/".into() },
        ];
        v.apps_said = Some("The clipboard has no link or program path.");
        drawn("settings-ai", &v);
        v.scroll = f32::MAX;
       v.clamp_scroll();
        drawn("settings-ai-end", &v);
        let mut m = view("Music", Pointer::default());
        m.cfg.music.player = "Spotify.exe".into();
        drawn("settings-music", &m);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings() {
        let at = |x: f32, y: f32| Pointer { at: Some((x, y)), down: false };
        drawn("settings-general", &view("General", at(600.0, 140.0)));
        let mut language = view("General", at(560.0, 560.0));
        language.scroll = f32::MAX;
        language.clamp_scroll();
        drawn("settings-language", &language);
        drawn("settings-appearance", &view("Appearance", at(120.0, 98.0)));
        drawn("settings-taskbar", &view("Taskbar", Pointer { at: Some((697.0, 282.0)), down: true }));
        drawn("settings-tabs", &view("Tabs", at(780.0, 190.0)));
        drawn("settings-data", &view("Data & about", at(330.0, 205.0)));
        drawn("settings-calendar", &view("Calendar", Pointer::default()));
        let mut narrow = view("Taskbar", at(330.0, 210.0));
        narrow.size = (MIN_W, MIN_H - 32.0);
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("settings-narrow", MIN_W as u32, (MIN_H - 32.0) as u32, |p| narrow.draw(p, true, &mut hits));
    }

    #[test]
    fn rows_of_a_card_touch_and_cards_stand_apart() {
        let (ys, total) = stack(&[50.0, 64.0, 50.0, 120.0], &[0..2, 2..3, 3..4]);
        assert_eq!(ys, [0.0, 50.0, 114.0 + CARD_GAP, 164.0 + 2.0 * CARD_GAP]);
        assert_eq!(total, 284.0 + 2.0 * CARD_GAP);
        assert_eq!(stack(&[], &[]), (vec![], 0.0));
    }

    #[test]
    fn the_pointer_is_over_the_topmost_thing() {
        let a = RectF { x: 0.0, y: 0.0, w: 100.0, h: 40.0 };
        let b = RectF { x: 60.0, y: 10.0, w: 20.0, h: 20.0 };
        let hits = [(a, Hit::Nav(0)), (b, Hit::OpenData)];
        assert_eq!(under(&hits, Some((70.0, 20.0))), Some(b));
        assert_eq!(under(&hits, Some((10.0, 20.0))), Some(a));
        assert_eq!(under(&hits, Some((10.0, 50.0))), None);
        assert_eq!(under(&hits, None), None);
    }
}
