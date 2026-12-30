//! The compositor visual tree for the island.
//!
//! ```text
//! root (ContainerVisual, window-sized)
//! └── island (ContainerVisual, rounded geometric clip)
//!     ├── backdrop (SpriteVisual: host-backdrop blur, or solid colour)
//!     ├── tint     (SpriteVisual: theme tint colour over the blur)
//!     ├── hl_layer (ContainerVisual, pinned to the window like content)
//!     │   └── hl   (SpriteVisual: rounded hover highlight; taskbar)
//!     └── content  (SpriteVisual: D2D drawing surface)
//!         └── back, front, row (once a page was turned: see `Pages`)
//! └── shoulders (two corner pieces for the hanging notch; see shoulder.rs)
//! ```
//!
//! Size, offset and corner radius are animated by the compositor itself
//! (spring animations), so the app does no per-frame work.

use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Foundation::{IReference, TimeSpan, TypedEventHandler};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    AnimationIterationBehavior, CompositionBatchTypes, CompositionBrush, CompositionColorBrush, CompositionDrawingSurface, CompositionPropertySet, CompositionRoundedRectangleGeometry,
    CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual, SpriteVisual, Visual, Vector2KeyFrameAnimation, Vector3KeyFrameAnimation,
};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{HSTRING, Interface, Result};

use crate::config::{Backdrop, Rgba, Theme};
use crate::events::WM_APP_ANIM_DONE;
use crate::render::device::RenderDevice;
use crate::render::hyper::Hyper;
use crate::render::shoulder::{Edge, Shoulders, body_clip};
use crate::render::verses::Verses;

/// How a spring goes: its damping ratio and its period without damping (100 ns).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feel {
    pub damping: f32,
    pub period: i64,
}

impl Feel {
    /// The speed of Windows' own springs, measured (`live_the_glass_goes_with_the_island`): their "period" is one radian of the
    /// swing, not a whole one. (rad/s)
    pub fn omega(self) -> f32 {
        1e7 / self.period as f32
    }
}

/// The island opens like something that flows: it is there after about half a second, hardly past its size. (PixelPerch's 45 ms were
/// two or three frames of real movement, which looks like a stutter as soon as one is late; seven still looked abrupt.)
pub const OPENS: Feel = Feel { damping: 0.86, period: 2_100_000 };
/// It closes a little sooner, and without going past.
pub const CLOSES: Feel = Feel { damping: 1.0, period: 1_800_000 };
/// After this (ms) a closing one is within some 2 % of its size. Windows calls the spring done only more than a second later.
const CLOSED_MS: u32 = (CLOSES.period / 10_000 * 11 / 2) as u32;
/// Highlights and the like: slightly under-damped, quick.
const QUICK: Feel = Feel { damping: SPRING_DAMPING, period: SPRING_PERIOD_100NS };
const SPRING_DAMPING: f32 = 0.82;
const SPRING_PERIOD_100NS: i64 = 450_000; // 45 ms

/// The content in parts, so that the lower one can be turned like a page: the
/// new one slides in while the one before slides out. The compositor moves
/// them, so they stay smooth however long a panel takes to open.
struct Pages {
    /// Shows `IslandVisual::surface` below the row; `back` the page before.
    front: SpriteVisual,
    back: SpriteVisual,
    /// The top of `IslandVisual::surface`, which stays where it is.
    row: SpriteVisual,
    /// The page before is on this one; the next page is drawn on it.
    spare: CompositionDrawingSurface,
}

/// A page's way in, and the fades of the old and the new one.
const PAGE_SLIDE_MS: i64 = 280;
const PAGE_OUT_MS: i64 = 110;
const PAGE_IN_MS: i64 = 200;
/// What changes in place comes in over this long, while what was there stays
/// a moment and then goes (ms): what didn't change never looks faint.
const CHANGE_IN_MS: i64 = 200;
const CHANGE_OUT_MS: i64 = 300;
const CHANGE_HELD: f32 = 0.35;

pub struct IslandVisual {
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    island: ContainerVisual,
    geometry: CompositionRoundedRectangleGeometry,
    backdrop: SpriteVisual,
    tint: SpriteVisual,
    content: SpriteVisual,
    /// The glass highlight under the hovered taskbar icon.
    hl: SpriteVisual,
    hl_geo: CompositionRoundedRectangleGeometry,
    hl_on: bool,
    surface: CompositionDrawingSurface,
    pages: Option<Pages>,
    /// Equaliser bars shown on the closed island while music plays; animated
    /// by the compositor so the app does no per-frame work.
    bars: ContainerVisual,
    bar_sprites: Vec<SpriteVisual>,
    bars_on: bool,
    /// They move to the music, not by themselves.
    bars_hear: bool,
    /// Holds the bars and the lyrics where the content is.
    over: ContainerVisual,
    /// What the island is painted with: its colour flows into the next one.
    paint: Option<(Coat, CompositionColorBrush, Rgba)>,
    bar_paint: Option<(CompositionColorBrush, Rgba)>,
    /// The lyrics between them and the cover.
    pub verses: Verses,
    hwnd: isize,
    dev_compositor: windows::UI::Composition::Compositor,
    /// Set while the glass waits (`hold_glass`), with the move it was told meanwhile.
    held: Option<Option<(crate::render::hyper::Shape, Option<Feel>)>>,
    shoulders: Shoulders,
    /// `at`: where the content's corner is in the window. The content stays
    /// there while the island's offset springs.
    anchor: CompositionPropertySet,
    /// The content is drawn from the island's corner (see
    /// `content_from_island`), not the window's.
    content_from_island: bool,
    /// Where the content goes once a shrink has settled (`settle_content`):
    /// it stays put while it fades out.
    content_after: Option<Vector3>,
    /// The next shape goes with its content at once (see
    /// `snap_content_next_shape`).
    snap_content: bool,
    /// The island's size as last set.
    shape_size: Vector2,
    /// How many shapes were set (see `is_last_shape`).
    shapes: usize,
    /// How long its animations take next to the usual ones.
    pace: f32,
    /// The dock's glass beneath it all, and whether it is there.
    hyper: Option<Hyper>,
    glass: bool,
}

/// What is left of a glass theme's tint over HyperGlass, which has a tint of
/// its own: enough to tell the themes apart.
const TINT_OVER_GLASS: f32 = 0.25;

fn color(c: Rgba) -> Color {
    Color { A: c.3, R: c.0, G: c.1, B: c.2 }
}

/// How the island is painted: a tint over HyperGlass or the bare desktop, a tint over Windows' blur, or one solid colour.
#[derive(Clone, Copy, PartialEq)]
enum Coat {
    Tint,
    Blur,
    Solid,
}

/// How long the island takes from one colour to the next (another song's).
const COLOUR_MS: i64 = 900;

/// The brush goes over to `to` from the colour it has now.
fn flow_to(c: &Compositor, brush: &CompositionColorBrush, to: Rgba) -> Result<()> {
    let ease = c.CreateCubicBezierEasingFunction(Vector2 { x: 0.4, y: 0.0 }, Vector2 { x: 0.3, y: 1.0 })?;
    let a = c.CreateColorKeyFrameAnimation()?;
    a.InsertKeyFrameWithEasingFunction(1.0, color(to), &ease)?;
    a.SetDuration(TimeSpan { duration: COLOUR_MS * 10_000 })?;
    brush.StartAnimation(&HSTRING::from("Color"), &a)
}

/// The hover highlight's fade in and out.
const HIGHLIGHT_FADE_MS: i64 = 120;
/// A popup's entrance: it grows from this scale while fading in, and leaves
/// shrinking back to it while fading out (ms).
const POP_SCALE: f32 = 0.92;
const POP_IN_MS: i64 = 140;
const POP_OUT_MS: i64 = 120;
/// The shortest an animation can be.
const AT_ONCE: TimeSpan = TimeSpan { duration: 10_000 };
/// A sliding dock's fade.
const SLIDE_FADE_MS: i64 = 200;

/// Puts a property somewhere at once. Setting it plainly is ignored while a
/// spring still moves it, even after `StopAnimation`: it stays wherever the
/// spring had taken it. An animation that stands still takes over for sure,
/// but a spring started at once after it starts from the plain value: set
/// both.
fn at_once2(c: &Compositor, v: Vector2) -> Result<Vector2KeyFrameAnimation> {
    let a = c.CreateVector2KeyFrameAnimation()?;
    a.InsertKeyFrame(0.0, v)?;
    a.InsertKeyFrame(1.0, v)?;
    a.SetDuration(AT_ONCE)?;
    Ok(a)
}

fn at_once3(c: &Compositor, v: Vector3) -> Result<Vector3KeyFrameAnimation> {
    let a = c.CreateVector3KeyFrameAnimation()?;
    a.InsertKeyFrame(0.0, v)?;
    a.InsertKeyFrame(1.0, v)?;
    a.SetDuration(AT_ONCE)?;
    Ok(a)
}

/// The bars beside the cover, how long their wave takes until it starts anew, and in how many steps it is given.
pub const BARS: usize = 5;
const WAVE_MS: i64 = 3_600;
/// A bar in silence, and how long it takes to where the music wants it: a little longer than until the next look.
const BAR_LEAST: f32 = 0.2;
const BAR_MOVE_MS: i64 = 50;
const WAVE_STEPS: usize = 48;

/// How high bar `i` is at `t` (0 to 1) of the wave: one that runs from the left to the right, and a slower swell over it. Both go round
/// a whole number of times, so the end meets the beginning.
fn bar_height(i: usize, t: f32) -> f32 {
    let turn = std::f32::consts::TAU;
    let wave = 0.5 + 0.5 * (turn * (4.0 * t - i as f32 * 0.17)).sin();
    let swell = 0.75 + 0.25 * (turn * (t + i as f32 * 0.31)).sin();
    0.25 + 0.75 * wave * swell
}

/// A spring's period, `pace` times the usual.
fn period(feel: Feel, pace: f32) -> TimeSpan {
    TimeSpan { duration: (feel.period as f32 * pace) as i64 }
}

fn spring2(c: &windows::UI::Composition::Compositor, feel: Feel, pace: f32, v: Vector2) -> Result<windows::UI::Composition::SpringVector2NaturalMotionAnimation> {
    let a = c.CreateSpringVector2Animation()?;
    a.SetFinalValue(&IReference::from(v))?;
    a.SetDampingRatio(feel.damping)?;
    a.SetPeriod(period(feel, pace))?;
    Ok(a)
}

fn spring3(c: &windows::UI::Composition::Compositor, feel: Feel, pace: f32, v: Vector3) -> Result<windows::UI::Composition::SpringVector3NaturalMotionAnimation> {
    let a = c.CreateSpringVector3Animation()?;
    a.SetFinalValue(&IReference::from(v))?;
    a.SetDampingRatio(feel.damping)?;
    a.SetPeriod(period(feel, pace))?;
    Ok(a)
}

fn fade(c: &windows::UI::Composition::Compositor, pace: f32, to: f32, ms: i64) -> Result<windows::UI::Composition::ScalarKeyFrameAnimation> {
    let a = c.CreateScalarKeyFrameAnimation()?;
    a.InsertKeyFrame(1.0, to)?;
    a.SetDuration(TimeSpan { duration: (ms as f32 * pace) as i64 * 10_000 })?;
    Ok(a)
}

impl IslandVisual {
    pub fn new(dev: &RenderDevice, hwnd: HWND) -> Result<Self> {
        Self::build(dev, hwnd, true)
    }

    /// Drawn beneath what Windows itself puts on the window (live previews
    /// of other windows).
    pub fn beneath(dev: &RenderDevice, hwnd: HWND) -> Result<Self> {
        Self::build(dev, hwnd, false)
    }

    fn build(dev: &RenderDevice, hwnd: HWND, topmost: bool) -> Result<Self> {
        let c = &dev.compositor;
        let interop: ICompositorDesktopInterop = c.cast()?;
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, topmost)? };

        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
        target.SetRoot(&root)?;

        let island = c.CreateContainerVisual()?;
        let geometry = c.CreateRoundedRectangleGeometry()?;
        let clip = c.CreateGeometricClipWithGeometry(&geometry)?;
        island.SetClip(&clip)?;
        root.Children()?.InsertAtTop(&island)?;

        let full = Vector2 { x: 1.0, y: 1.0 };
        let backdrop = c.CreateSpriteVisual()?;
        backdrop.SetRelativeSizeAdjustment(full)?;
        let tint = c.CreateSpriteVisual()?;
        tint.SetRelativeSizeAdjustment(full)?;
        let content = c.CreateSpriteVisual()?;
        let hl_layer = c.CreateContainerVisual()?;
        let hl = c.CreateSpriteVisual()?;
        hl.SetOpacity(0.0)?;
        let hl_geo = c.CreateRoundedRectangleGeometry()?;
        hl.SetClip(&c.CreateGeometricClipWithGeometry(&hl_geo)?)?;
        // The clip follows the highlight's (animated) size.
        let follow = c.CreateExpressionAnimationWithExpression(&HSTRING::from("hl.Size"))?;
        follow.SetReferenceParameter(&HSTRING::from("hl"), &hl)?;
        hl_geo.StartAnimation(&HSTRING::from("Size"), &follow)?;
        hl_layer.Children()?.InsertAtTop(&hl)?;
        let kids = island.Children()?;
        kids.InsertAtTop(&backdrop)?;
        kids.InsertAtTop(&tint)?;
        kids.InsertAtTop(&hl_layer)?;
        kids.InsertAtTop(&content)?;
        let bars = c.CreateContainerVisual()?;
        bars.SetIsVisible(false)?;
        let over = c.CreateContainerVisual()?;
        kids.InsertAtTop(&over)?;
        over.Children()?.InsertAtTop(&bars)?;
        let verses = Verses::new(c, &over)?;

        let surface = dev.create_surface(1.0, 1.0)?;
        let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        content.SetBrush(&brush)?;

        // Keep the content where the island is going while the island's
        // offset animates, so the clip reveals/hides it instead of sliding it.
        let shoulders = Shoulders::new(c, &dev.d2d_factory, &root, &island)?;
        let anchor = c.CreatePropertySet()?;
        anchor.InsertVector3(&HSTRING::from("at"), Vector3::default())?;
        let pin = c.CreateExpressionAnimationWithExpression(&HSTRING::from("anchor.at - island.Offset"))?;
        pin.SetReferenceParameter(&HSTRING::from("island"), &island)?;
        pin.SetReferenceParameter(&HSTRING::from("anchor"), &anchor)?;
        content.StartAnimation(&HSTRING::from("Offset"), &pin)?;
        hl_layer.StartAnimation(&HSTRING::from("Offset"), &pin)?;
        over.StartAnimation(&HSTRING::from("Offset"), &pin)?;

        Ok(Self {
            _target: target,
            root,
            island,
            geometry,
            backdrop,
            tint,
            content,
            hl,
            hl_geo,
            hl_on: false,
            surface,
            pages: None,
            bars,
            bar_sprites: Vec::new(),
            bars_on: false,
            bars_hear: false,
            paint: None,
            bar_paint: None,
            over,
            verses,
            hwnd: hwnd.0 as isize,
            dev_compositor: c.clone(),
            held: None,
            shoulders,
            anchor,
            content_from_island: false,
            content_after: None,
            snap_content: false,
            shape_size: Vector2 { x: 0.0, y: 0.0 },
            shapes: 0,
            pace: 1.0,
            hyper: None,
            glass: false,
        })
    }

    /// Makes its animations take `pace` times as long (1 is the usual).
    /// The content is drawn from the island's own corner and goes where the
    /// island goes (the notch, whose window has room for every size). Others
    /// draw from the window's corner.
    pub fn content_from_island(&mut self) {
        self.content_from_island = true;
    }

    /// The next `set_shape` moves the content to its new place at once, even
    /// when the shape shrinks. For new content (a popup) drawn for the new
    /// size: waiting for the shrink would show it at the old place first.
    pub fn snap_content_next_shape(&mut self) {
        self.snap_content = true;
    }

    /// A shrink has settled: the content goes where the island now is.
    pub fn settle_content(&mut self) -> Result<()> {
        match self.content_after.take() {
            Some(at) => self.anchor.InsertVector3(&HSTRING::from("at"), at),
            None => Ok(()),
        }
    }

    /// How long a closing takes until it looks done (`CLOSED_MS`), at its pace.
    pub fn closed_ms(&self) -> u32 {
        (CLOSED_MS as f32 * self.pace) as u32
    }

    pub fn set_pace(&mut self, pace: f32) {
        self.pace = pace.clamp(0.25, 4.0);
    }

    /// Uses HyperGlass from now on, where it can be had.
    pub fn use_hyper_glass(&mut self) {
        self.hyper = Some(Hyper::new(self.hwnd));
    }

    /// The glass waits with its next move until `release_glass`. The compositor starts what it was told only when this thread is done
    /// with its turn; the glass, on a thread of its own, would be ahead by the time a tab takes to be read and drawn.
    /// Says whether it waits from here on: who is told so lets it go.
    pub fn hold_glass(&mut self) -> bool {
        let mine = self.held.is_none();
        if mine {
            self.held = Some(None);
        }
        mine
    }

    pub fn release_glass(&mut self) {
        if let (Some(Some((to, feel))), Some(h)) = (self.held.take(), &self.hyper) {
            h.go(to, feel);
        }
    }

    /// HyperGlass came or went: set the theme again after it.
    pub fn set_glass(&mut self, there: bool) {
        self.glass = there;
    }

    pub fn set_theme(&mut self, t: &Theme) -> Result<()> {
        let c = &self.dev_compositor;
        if let Some(h) = &self.hyper {
            h.dark(crate::window::tray::wants_dark_menu(t));
            h.on(t.backdrop == Backdrop::Glass);
        }
        let Rgba(r, g, b, a) = t.tint;
        let (coat, tint) = match t.backdrop {
            Backdrop::Glass if self.glass => (Coat::Tint, Rgba(r, g, b, (a as f32 * TINT_OVER_GLASS) as u8)),
            // Transparency effects off: Windows would paint the blur as a flat
            // colour, so show the desktop through a denser tint instead.
            Backdrop::Glass if !super::transparency_enabled() => (Coat::Tint, super::glass_tint(t.tint, false)),
            Backdrop::Glass => (Coat::Blur, t.tint),
            Backdrop::Solid => (Coat::Solid, t.tint),
        };
        if let Some((was, paint, shown)) = &mut self.paint
            && *was == coat
        {
            if *shown != tint {
                *shown = tint;
                flow_to(c, paint, tint)?;
            }
            return Ok(());
        }
        let paint = c.CreateColorBrushWithColor(color(tint))?;
        let brush: CompositionBrush = paint.cast()?;
        match coat {
            Coat::Tint => {
                self.backdrop.SetBrush(None::<&CompositionBrush>)?;
                self.tint.SetBrush(&brush)?;
                self.shoulders.set_brushes(&brush, None)?;
            }
            Coat::Blur => {
                let back: CompositionBrush = c.CreateHostBackdropBrush()?.cast()?;
                self.backdrop.SetBrush(&back)?;
                self.tint.SetBrush(&brush)?;
                self.shoulders.set_brushes(&back, Some(&brush))?;
            }
            Coat::Solid => {
                self.backdrop.SetBrush(&brush)?;
                self.tint.SetBrush(None::<&CompositionBrush>)?;
                self.shoulders.set_brushes(&brush, None)?;
            }
        }
        self.paint = Some((coat, paint, tint));
        Ok(())
    }

    /// Shows or hides the whole island (fullscreen apps, tray "Pause").
    pub fn set_visible(&self, visible: bool) -> Result<()> {
        self.root.SetIsVisible(visible)
    }

    /// Sets the island's size, its offset inside the window and its corner
    /// radius (all physical pixels). An island that `hang`s from an edge has
    /// square corners on that edge (flush with the screen) and, with
    /// `shoulder` > 0, curved shoulders at both ends of the body there.
    /// With `animate`, the compositor springs to the new values and
    /// `WM_APP_ANIM_DONE` is posted when it settles, or when another shape
    /// takes its place (see `is_last_shape`).
    pub fn set_shape(&mut self, size: Vector2, offset: Vector2, radius: f32, hang: Option<Edge>, shoulder: f32, animate: bool) -> Result<()> {
        let r = Vector2 { x: radius, y: radius };
        let off3 = Vector3 { x: offset.x, y: offset.y, z: 0.0 };
        let (geo_off, geo_size) = body_clip(hang, size, radius, shoulder);
        let sh = if hang.is_some() { shoulder } else { 0.0 };
        self.shoulders.set_size(hang.unwrap_or(Edge::Top), sh)?;
        let snap = std::mem::take(&mut self.snap_content);
        if self.content_from_island {
            let shrinks = animate && !snap && size.x * size.y < self.shape_size.x * self.shape_size.y;
            if shrinks {
                self.content_after = Some(off3);
            } else {
                self.content_after = None;
                self.anchor.InsertVector3(&HSTRING::from("at"), off3)?;
            }
        }
        let feel = if size.x * size.y < self.shape_size.x * self.shape_size.y { CLOSES } else { OPENS };
        self.shape_size = size;
        self.shapes += 1;
        if let Some(h) = &self.hyper {
            let to = [offset.x + geo_off.x, offset.y + geo_off.y, geo_size.x, geo_size.y, radius];
            let how = animate.then_some(Feel { period: (feel.period as f32 * self.pace) as i64, ..feel });
            match &mut self.held {
                Some(held) => *held = Some((to, how)),
                None => h.go(to, how),
            }
        }
        let c = &self.dev_compositor;
        if !animate {
            self.island.SetSize(size)?;
            self.island.SetOffset(off3)?;
            self.geometry.SetSize(geo_size)?;
            self.geometry.SetOffset(geo_off)?;
            self.geometry.SetCornerRadius(r)?;
            self.island.StartAnimation(&HSTRING::from("Size"), &at_once2(c, size)?)?;
            self.island.StartAnimation(&HSTRING::from("Offset"), &at_once3(c, off3)?)?;
            self.geometry.StartAnimation(&HSTRING::from("Size"), &at_once2(c, geo_size)?)?;
            self.geometry.StartAnimation(&HSTRING::from("Offset"), &at_once2(c, geo_off)?)?;
            return self.geometry.StartAnimation(&HSTRING::from("CornerRadius"), &at_once2(c, r)?);
        }

        let batch = c.CreateScopedBatch(CompositionBatchTypes::Animation)?;
        self.island.StartAnimation(&HSTRING::from("Size"), &spring2(c, feel, self.pace, size)?)?;
        self.island.StartAnimation(&HSTRING::from("Offset"), &spring3(c, feel, self.pace, off3)?)?;
        self.geometry.StartAnimation(&HSTRING::from("Size"), &spring2(c, feel, self.pace, geo_size)?)?;
        self.geometry.StartAnimation(&HSTRING::from("Offset"), &spring2(c, feel, self.pace, geo_off)?)?;
        self.geometry.StartAnimation(&HSTRING::from("CornerRadius"), &spring2(c, feel, self.pace, r)?)?;
        batch.End()?;

        let (hwnd, shape) = (self.hwnd, self.shapes);
        batch.Completed(&TypedEventHandler::new(move |_, _| {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_ANIM_DONE, WPARAM(shape), LPARAM(0));
            }
            Ok(())
        }))?;
        Ok(())
    }

    /// Whether the `WM_APP_ANIM_DONE` with this `wparam` is about the shape
    /// set last. One that was cut short by the next says it is done at once,
    /// while the next has only begun.
    pub fn is_last_shape(&self, wparam: usize) -> bool {
        wparam == self.shapes
    }

    /// Moves the hover highlight to `r` (physical px, window coordinates),
    /// gliding there with the island's spring if it is already showing;
    /// `None` fades it out.
    pub fn set_highlight(&mut self, r: Option<crate::layout::RectF>, radius: f32, col: Rgba) -> Result<()> {
        let c = &self.dev_compositor;
        let Some(r) = r else {
            if self.hl_on {
                self.hl_on = false;
                self.hl.StartAnimation(&HSTRING::from("Opacity"), &fade(c, self.pace, 0.0, HIGHLIGHT_FADE_MS)?)?;
            }
            return Ok(());
        };
        self.hl.SetBrush(&c.CreateColorBrushWithColor(color(col))?)?;
        self.hl_geo.SetCornerRadius(Vector2 { x: radius, y: radius })?;
        let off = Vector3 { x: r.x, y: r.y, z: 0.0 };
        let size = Vector2 { x: r.w, y: r.h };
        if self.hl_on {
            self.hl.StartAnimation(&HSTRING::from("Offset"), &spring3(c, QUICK, self.pace, off)?)?;
            self.hl.StartAnimation(&HSTRING::from("Size"), &spring2(c, QUICK, self.pace, size)?)?;
        } else {
            self.hl.SetOffset(off)?;
            self.hl.SetSize(size)?;
            self.hl.StartAnimation(&HSTRING::from("Offset"), &at_once3(c, off)?)?;
            self.hl.StartAnimation(&HSTRING::from("Size"), &at_once2(c, size)?)?;
            self.hl.StartAnimation(&HSTRING::from("Opacity"), &fade(c, self.pace, 1.0, HIGHLIGHT_FADE_MS)?)?;
            self.hl_on = true;
        }
        Ok(())
    }

    /// Springs the whole visual to `by` px from its place, fading to
    /// `opacity`. With `notify`, `WM_APP_ANIM_DONE` is posted when it
    /// settles.
    pub fn slide(&self, by: Vector2, opacity: f32, notify: bool) -> Result<()> {
        let c = &self.dev_compositor;
        let to = Vector3 { x: by.x, y: by.y, z: 0.0 };
        let batch = c.CreateScopedBatch(CompositionBatchTypes::Animation)?;
        self.root.StartAnimation(&HSTRING::from("Offset"), &spring3(c, QUICK, self.pace, to)?)?;
        self.root.StartAnimation(&HSTRING::from("Opacity"), &fade(c, self.pace, opacity, SLIDE_FADE_MS)?)?;
        batch.End()?;
        if notify {
            let hwnd = self.hwnd;
            batch.Completed(&TypedEventHandler::new(move |_, _| {
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_ANIM_DONE, WPARAM(0), LPARAM(0));
                }
                Ok(())
            }))?;
        }
        Ok(())
    }

    /// Springs the whole visual in from `origin` (px, from the window's
    /// corner), growing and fading in; with `open` false, shrinks it back
    /// toward `origin` and fades it out.
    pub fn pop(&self, origin: Vector2, open: bool) -> Result<()> {
        let c = &self.dev_compositor;
        self.root.SetCenterPoint(Vector3 { x: origin.x, y: origin.y, z: 0.0 })?;
        let small = Vector3 { x: POP_SCALE, y: POP_SCALE, z: 1.0 };
        if open {
            self.root.SetOpacity(0.0)?;
            self.root.SetScale(small)?;
            self.root.StartAnimation(&HSTRING::from("Scale"), &spring3(c, QUICK, self.pace, Vector3 { x: 1.0, y: 1.0, z: 1.0 })?)?;
            self.root.StartAnimation(&HSTRING::from("Opacity"), &fade(c, self.pace, 1.0, POP_IN_MS)?)
        } else {
            self.root.StartAnimation(&HSTRING::from("Scale"), &spring3(c, QUICK, self.pace, small)?)?;
            self.root.StartAnimation(&HSTRING::from("Opacity"), &fade(c, self.pace, 0.0, POP_OUT_MS)?)
        }
    }

    /// The content and what lies over it: they come and go together.
    fn layers(&self) -> Result<[Visual; 2]> {
        Ok([self.content.cast()?, self.over.cast()?])
    }

    /// The bars go to these heights (0..=1).
    pub fn move_bars(&mut self, levels: [f32; BARS]) -> Result<()> {
        if !self.bars_on {
            return Ok(());
        }
        self.bars_hear = true;
        let even = self.dev_compositor.CreateLinearEasingFunction()?;
        for (b, l) in self.bar_sprites.iter().zip(levels) {
            let a = self.dev_compositor.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrameWithEasingFunction(1.0, BAR_LEAST + (1.0 - BAR_LEAST) * l.clamp(0.0, 1.0), &even)?;
            a.SetDuration(TimeSpan { duration: BAR_MOVE_MS * 10_000 })?;
            b.StartAnimation(&HSTRING::from("Scale.Y"), &a)?;
        }
        Ok(())
    }

    /// Nothing can be heard: the bars move by themselves again.
    pub fn wave_bars(&mut self) -> Result<()> {
        if std::mem::take(&mut self.bars_hear) {
            self.bar_sprites.iter().enumerate().try_for_each(|(i, b)| self.wave(b, i))?;
        }
        Ok(())
    }

    fn wave(&self, b: &SpriteVisual, i: usize) -> Result<()> {
        let c = &self.dev_compositor;
        let a = c.CreateScalarKeyFrameAnimation()?;
        let even = c.CreateLinearEasingFunction()?;
        for k in 0..=WAVE_STEPS {
            let at = k as f32 / WAVE_STEPS as f32;
            a.InsertKeyFrameWithEasingFunction(at, bar_height(i, at), &even)?;
        }
        a.SetDuration(TimeSpan { duration: WAVE_MS * 10_000 })?;
        a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        b.StartAnimation(&HSTRING::from("Scale.Y"), &a)
    }

    /// Sets the content layer's opacity at once (stops any running fade).
    pub fn set_content_opacity(&self, v: f32) -> Result<()> {
        for l in self.layers()? {
            l.StopAnimation(&HSTRING::from("Opacity"))?;
            l.SetOpacity(v)?;
        }
        Ok(())
    }

    /// The content's fades go with a quicker island, down to half their time (shorter looks like a flicker); a calm one keeps them.
    pub fn fade_ms(&self, ms: i64) -> i64 {
        (ms as f32 * self.pace.clamp(0.5, 1.0)) as i64
    }

    /// Fades the content layer to `to` over `duration_ms`, after `delay_ms`.
    pub fn fade_content(&self, to: f32, duration_ms: i64, delay_ms: i64) -> Result<()> {
        let (duration_ms, delay_ms) = (self.fade_ms(duration_ms), self.fade_ms(delay_ms));
        let a = self.dev_compositor.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrame(1.0, to)?;
        a.SetDuration(TimeSpan { duration: duration_ms * 10_000 })?;
        a.SetDelayTime(TimeSpan { duration: delay_ms * 10_000 })?;
        for l in self.layers()? {
            l.StartAnimation(&HSTRING::from("Opacity"), &a)?;
        }
        Ok(())
    }

    /// Shows animated equaliser bars at `(x, y)` (physical px, island-relative),
    /// `h` tall, in `color`; `None` hides and stops them.
    pub fn set_bars(&mut self, place: Option<(f32, f32, f32, f32, Rgba)>) -> Result<()> {
        let Some((x, y, h, scale, col)) = place else {
            if self.bars_on {
                for b in &self.bar_sprites {
                    b.StopAnimation(&HSTRING::from("Scale.Y"))?;
                }
                self.bars.SetIsVisible(false)?;
                self.bars_on = false;
                self.bars_hear = false;
            }
            return Ok(());
        };
        let c = &self.dev_compositor;
        while self.bar_sprites.len() < BARS {
            let b = c.CreateSpriteVisual()?;
            self.bars.Children()?.InsertAtTop(&b)?;
            self.bar_sprites.push(b);
        }
        let (w, gap) = (3.0 * scale, 2.5 * scale);
        self.bars.SetOffset(Vector3 { x, y, z: 0.0 })?;
        let paint = match &mut self.bar_paint {
            Some((paint, shown)) => {
                if *shown != col {
                    *shown = col;
                    flow_to(c, paint, col)?;
                }
                paint.clone()
            }
            None => self.bar_paint.insert((c.CreateColorBrushWithColor(color(col))?, col)).0.clone(),
        };
        for (i, b) in self.bar_sprites.iter().enumerate() {
            b.SetBrush(&paint)?;
            b.SetSize(Vector2 { x: w, y: h })?;
            b.SetOffset(Vector3 { x: i as f32 * (w + gap), y: 0.0, z: 0.0 })?;
            b.SetCenterPoint(Vector3 { x: w / 2.0, y: h / 2.0, z: 0.0 })?;
            let round = c.CreateRoundedRectangleGeometry()?;
            round.SetSize(Vector2 { x: w, y: h })?;
            round.SetCornerRadius(Vector2 { x: w / 2.0, y: w / 2.0 })?;
            b.SetClip(&c.CreateGeometricClipWithGeometry(&round)?)?;
            if !self.bars_on {
                self.wave(b, i)?;
            }
        }
        self.bars.SetIsVisible(true)?;
        self.bars_on = true;
        Ok(())
    }

    pub fn bars_shown(&self) -> bool {
        self.bars_on
    }

    /// Resizes the content drawing surface (physical pixels) and the visual showing it.
    pub fn resize_content(&mut self, dev: &RenderDevice, w: f32, h: f32) -> Result<()> {
        self.surface = dev.create_surface(w, h)?;
        if self.pages.take().is_some() {
            self.content.Children()?.RemoveAll()?;
        }
        self.content.SetBrush(&self.brush_of(&self.surface)?)?;
        self.content.SetSize(Vector2 { x: w, y: h })
    }

    fn brush_of(&self, surface: &CompositionDrawingSurface) -> Result<CompositionSurfaceBrush> {
        let brush = self.dev_compositor.CreateSurfaceBrushWithSurface(surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        Ok(brush)
    }

    /// Splits the content `row` px from its top.
    fn split(&self, dev: &RenderDevice, row: f32) -> Result<Pages> {
        let c = &self.dev_compositor;
        let size = self.content.Size()?;
        let part = |from: f32, to: f32| -> Result<SpriteVisual> {
            let v = c.CreateSpriteVisual()?;
            v.SetSize(size)?;
            v.SetClip(&c.CreateInsetClipWithInsets(0.0, from, 0.0, size.y - to)?)?;
            Ok(v)
        };
        let pages = Pages { front: part(row, size.y)?, back: part(row, size.y)?, row: part(0.0, row)?, spare: dev.create_surface(size.x, size.y)? };
        pages.front.SetBrush(&self.brush_of(&self.surface)?)?;
        pages.back.SetBrush(&self.brush_of(&pages.spare)?)?;
        let kids = self.content.Children()?;
        for v in [&pages.back, &pages.front, &pages.row] {
            kids.InsertAtTop(v)?;
        }
        self.content.SetBrush(None::<&CompositionBrush>)?;
        Ok(pages)
    }

    /// Turns to a new page below the first `row` px of the content: it comes
    /// in from `by` px to the side while the one before leaves the other way.
    /// The whole content must be drawn right after, before the next message:
    /// `content_surface` is another one now.
    pub fn turn_page(&mut self, dev: &RenderDevice, row: f32, by: f32) -> Result<()> {
        let mut pages = match self.pages.take() {
            Some(p) => p,
            None => self.split(dev, row)?,
        };
        std::mem::swap(&mut pages.front, &mut pages.back);
        std::mem::swap(&mut self.surface, &mut pages.spare);
        let pages = self.pages.insert(pages);
        let c = &self.dev_compositor;
        pages.row.SetBrush(&pages.front.Brush()?)?;

        let ease = c.CreateCubicBezierEasingFunction(Vector2 { x: 0.1, y: 0.9 }, Vector2 { x: 0.2, y: 1.0 })?;
        let slide = |from: Option<f32>, to: f32| -> Result<Vector3KeyFrameAnimation> {
            let a = c.CreateVector3KeyFrameAnimation()?;
            if let Some(x) = from {
                a.InsertKeyFrame(0.0, Vector3 { x, y: 0.0, z: 0.0 })?;
            }
            a.InsertKeyFrameWithEasingFunction(1.0, Vector3 { x: to, y: 0.0, z: 0.0 }, &ease)?;
            a.SetDuration(TimeSpan { duration: PAGE_SLIDE_MS * 10_000 })?;
            Ok(a)
        };
        // Without a first frame, a page that was still coming in turns back from where it is.
        pages.back.StartAnimation(&HSTRING::from("Offset"), &slide(None, -by)?)?;
        pages.back.StartAnimation(&HSTRING::from("Opacity"), &fade(c, 1.0, 0.0, PAGE_OUT_MS)?)?;
        let appear = fade(c, 1.0, 1.0, PAGE_IN_MS)?;
        appear.InsertKeyFrame(0.0, 0.0)?;
        pages.front.StartAnimation(&HSTRING::from("Offset"), &slide(Some(by), 0.0)?)?;
        pages.front.StartAnimation(&HSTRING::from("Opacity"), &appear)
    }

    /// What is below the first `row` px of the content changes: the old
    /// fades into the new. As with `turn_page`, the whole content must be
    /// drawn right after.
    pub fn cross_fade(&mut self, dev: &RenderDevice, row: f32) -> Result<()> {
        let mut pages = match self.pages.take() {
            Some(p) => p,
            None => self.split(dev, row)?,
        };
        std::mem::swap(&mut pages.front, &mut pages.back);
        std::mem::swap(&mut self.surface, &mut pages.spare);
        let pages = self.pages.insert(pages);
        let c = &self.dev_compositor;
        pages.row.SetBrush(&pages.front.Brush()?)?;
        // (a page may still be sliding)
        for v in [&pages.back, &pages.front] {
            v.StopAnimation(&HSTRING::from("Offset"))?;
            v.SetOffset(Vector3::default())?;
        }
        let leave = fade(c, 1.0, 0.0, CHANGE_OUT_MS)?;
        leave.InsertKeyFrame(0.0, 1.0)?;
        leave.InsertKeyFrame(CHANGE_HELD, 1.0)?;
        pages.back.StartAnimation(&HSTRING::from("Opacity"), &leave)?;
        let appear = fade(c, 1.0, 1.0, CHANGE_IN_MS)?;
        appear.InsertKeyFrame(0.0, 0.0)?;
        pages.front.StartAnimation(&HSTRING::from("Opacity"), &appear)
    }

    pub fn content_surface(&self) -> &CompositionDrawingSurface {
        &self.surface
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{RectF, RectI};
    use std::time::{Duration, Instant};
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    const W: i32 = 420;
    const H: i32 = 60;

    /// Lets the compositor work for `ms`.
    fn wait(ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            unsafe {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The box around everything red in the window.
    fn red(at: RectI) -> Option<(i32, i32, i32, i32)> {
        let shot = crate::tools::capture::grab(at).unwrap();
        let mut b: Option<(i32, i32, i32, i32)> = None;
        for (k, p) in shot.px.chunks_exact(4).enumerate() {
            if p[2] > 200 && p[1] < 60 && p[0] < 60 {
                let (x, y) = (k as i32 % W, k as i32 / W);
                b = Some(b.map_or((x, y, x + 1, y + 1), |b| (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1))));
            }
        }
        b
    }

    /// A small black window with nothing in it, in the corner of the screen.
    struct Stage {
        dev: RenderDevice,
        hwnd: HWND,
        at: RectI,
        _queue: windows::System::DispatcherQueueController,
    }

    impl Stage {
        fn new() -> (Stage, IslandVisual) {
            let _queue = crate::ui_thread().unwrap();
            let dev = RenderDevice::new().unwrap();
            // Where nothing red of another program shows through.
            let places = (0..8).map(|k| RectI { left: 40, top: 200 + k * 70, right: 40 + W, bottom: 200 + k * 70 + H });
            let at = places.into_iter().find(|r| red(*r).is_none()).expect("a place without red on the screen");
            let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP;
            let hwnd =
                unsafe { CreateWindowExW(ex, w!("Static"), w!("Wyspa test"), WS_POPUP, at.left, at.top, W, H, None, None, None, None).unwrap() };
            let mut v = IslandVisual::new(&dev, hwnd).unwrap();
            v.resize_content(&dev, W as f32, H as f32).unwrap();
            unsafe {
                SetWindowPos(hwnd, Some(HWND_TOPMOST), at.left, at.top, W, H, SWP_SHOWWINDOW | SWP_NOACTIVATE).unwrap();
            }
            (Stage { dev, hwnd, at, _queue }, v)
        }
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }

    fn solid(c: Rgba) -> Theme {
        Theme { backdrop: Backdrop::Solid, tint: c, ..Theme::default() }
    }

    const RED: Rgba = Rgba(255, 0, 0, 255);

    /// The glass follows a spring of its own (`hyper.rs`): it has to be where the compositor has the island.
    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_the_glass_goes_with_the_island() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(RED)).unwrap();
        for (feel, from, to) in [(OPENS, 60.0, 260.0), (CLOSES, 260.0, 60.0)] {
            let at = Vector2 { x: 20.0, y: 10.0 };
            v.set_shape(Vector2 { x: from, y: 40.0 }, at, 0.0, None, 0.0, false).unwrap();
            wait(300);
            v.set_shape(Vector2 { x: to, y: 40.0 }, at, 0.0, None, 0.0, true).unwrap();
            let start = Instant::now();
            let (mut glass, mut last, mut most) = (crate::render::hyper::Spring { at: from, speed: 0.0, to }, 0.0, 0.0f32);
            while start.elapsed() < Duration::from_millis(900) {
                let now = start.elapsed().as_secs_f32();
                let r = red(stage.at).unwrap();
                glass.step(now - last, feel.damping, feel.omega());
                last = now;
                most = most.max((glass.at - (r.2 - r.0) as f32).abs());
                wait(12);
            }
            println!("{from} to {to}: {most} px apart at most");
            assert!(most < 22.0, "{from} to {to}: {most} px apart");
        }
    }

    /// A row that goes fades out, one that comes fades in, and what stays never looks faint.
    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_what_changes_fades_instead_of_popping() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(Rgba(0, 0, 0, 255))).unwrap();
        v.set_shape(Vector2 { x: W as f32, y: H as f32 }, Vector2::default(), 0.0, None, 0.0, false).unwrap();
        let cache = crate::ui::painter::TextCache::default();
        let theme = solid(Rgba(0, 0, 0, 255));
        // A block that stays on the left, and one on the right that goes or comes.
        let draw = |v: &IslandVisual, right: bool| {
            crate::ui::painter::draw_on(v.content_surface(), &stage.dev.dwrite, &cache, &theme, 1.0, |p| {
                p.round_rect(RectF { x: 20.0, y: 20.0, w: 40.0, h: 30.0 }, 0.0, RED);
                if right {
                    p.round_rect(RectF { x: 200.0, y: 20.0, w: 40.0, h: 30.0 }, 0.0, RED);
                }
            })
            .unwrap();
        };
        let at = |x: usize| crate::tools::capture::grab(stage.at).unwrap().px[(35 * W as usize + x) * 4 + 2];
        draw(&v, true);
        wait(400);
        for right in [false, true] {
            v.cross_fade(&stage.dev, 10.0).unwrap();
            draw(&v, right);
            let start = Instant::now();
            let (mut stays, mut changes) = (Vec::new(), Vec::new());
            while start.elapsed() < Duration::from_millis(500) {
                stays.push(at(40));
                changes.push(at(220));
                wait(12);
            }
            println!("stays {stays:?}\nchanges {changes:?}");
            assert!(stays.iter().all(|r| *r > 200), "no dip: {stays:?}");
            assert!(changes.iter().filter(|r| (5..250).contains(*r)).count() >= 1, "no pop: {changes:?}");
            assert_eq!(changes.last().map(|r| *r > 235), Some(right));
        }
    }

    /// Another colour comes over a time, from the one seen, also when it changes on the way.
    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_the_colour_flows_into_the_next() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(Rgba(0, 0, 0, 255))).unwrap();
        v.set_shape(Vector2 { x: W as f32, y: H as f32 }, Vector2::default(), 0.0, None, 0.0, false).unwrap();
        wait(300);
        let green = || {
            let shot = crate::tools::capture::grab(stage.at).unwrap();
            shot.px[((H as usize / 2) * W as usize + W as usize / 2) * 4 + 1]
        };
        assert_eq!(green(), 0);
        v.set_theme(&solid(Rgba(0, 200, 0, 255))).unwrap();
        let start = Instant::now();
        let mut seen = Vec::new();
        while start.elapsed() < Duration::from_millis(1_300) {
            seen.push(green());
            wait(16);
        }
        println!("{seen:?}");
        assert!(seen.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] < 60), "no jump: {seen:?}");
        assert!(seen.iter().filter(|g| (5..195).contains(*g)).count() >= 8, "{seen:?}");
        assert_eq!(seen.last(), Some(&200));
        v.set_theme(&solid(Rgba(0, 0, 0, 255))).unwrap();
        wait(450);
        let half = green();
        v.set_theme(&solid(Rgba(0, 200, 0, 255))).unwrap();
        wait(30);
        assert!(half.abs_diff(green()) < 50, "goes on from what is seen");
    }

    /// The light runs through a line as fast as the song does, also through one longer than its room, and the next line comes up.
    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_the_light_goes_through_the_line_in_time() {
        use crate::render::verses::{Pen, Room, SMALL, Verse, style};
        let (stage, mut v) = Stage::new();
        let theme = solid(Rgba(0, 0, 0, 255));
        v.set_theme(&theme).unwrap();
        v.set_shape(Vector2 { x: W as f32, y: H as f32 }, Vector2::default(), 0.0, None, 0.0, false).unwrap();
        let cache = crate::ui::painter::TextCache::default();
        let room = Room { x: 100.0, y: 0.0, w: 200.0, h: 34.0, scale: 1.0, size: SMALL };
        let lines = ["HHHHHHHHHHHHHHHH", "HHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHH", "HHHH HHHH"];
        let width = |t: &str| {
            let mut w = 0.0;
            crate::ui::painter::draw_on(v.content_surface(), &stage.dev.dwrite, &cache, &theme, 1.0, |p| w = p.text_width(t, &style(SMALL))).unwrap();
            w
        };
        let widths = lines.map(width);
        let edge = || {
            let shot = crate::tools::capture::grab(stage.at).unwrap();
            // The last column of the upper row that is fully lit.
            (0..W as usize).rev().find(|x| (2..16usize).any(|y| shot.px[(y * W as usize + x) * 4] > 200)).map(|x| x as i32 - 100)
        };
        let mut wrong = Vec::new();
        for i in 0..2 {
            let verse = Verse { at: i + 1, now: lines[i].into(), next: lines[i + 1].into(), origin: 0, starts_in: 200, sung: 2_000, still: false };
            v.verses.show(&verse, room, (widths[i], widths[i + 1]), &Pen { dev: &stage.dev, cache: &cache, theme: &theme }).unwrap();
            let start = Instant::now();
            let mut seen = Vec::new();
            while start.elapsed() < Duration::from_millis(2_500) {
                let t = start.elapsed().as_millis() as i64;
                seen.push((t, edge()));
                wait(16);
            }
            for (t, e) in &seen {
                let part = ((*t - 200) as f32 / 2_000.0).clamp(0.0, 1.0);
                let lit = widths[i] * part;
                let want = (lit - (lit - 100.0).clamp(0.0, (widths[i] - 200.0).max(0.0))) as i32;
                // 70 ms of it, and the gap between two letters.
                let slack = (widths[i] * 0.035) as i32 + 10;
                if (700..2_150).contains(t) && e.is_none_or(|e| (e - want).abs() > slack) {
                    wrong.push((i, *t, *e, want));
                }
            }
            println!("line {i}, {} wide, {} looks: {:?}", widths[i], seen.len(), seen.iter().step_by(12).collect::<Vec<_>>());
        }
        assert!(wrong.is_empty(), "(line, ms, seen, wanted): {wrong:?}");
    }

    #[test]
    fn the_bars_flow_without_a_jump() {
        for i in 0..BARS {
            let all: Vec<f32> = (0..=WAVE_STEPS).map(|k| bar_height(i, k as f32 / WAVE_STEPS as f32)).collect();
            assert!((all[0] - all[WAVE_STEPS]).abs() < 0.001, "it starts anew where it ended");
            assert!(all.iter().all(|h| (0.2..=1.0).contains(h)));
            assert!(all.windows(2).all(|w| (w[0] - w[1]).abs() < 0.25), "{all:?}");
        }
    }

    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_highlight_is_where_it_was_put() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(Rgba(0, 0, 0, 255))).unwrap();
        v.set_shape(Vector2 { x: W as f32, y: H as f32 }, Vector2 { x: 0.0, y: 0.0 }, 0.0, None, 0.0, false).unwrap();
        let mut show = |r: Option<(f32, f32, f32)>, ms: u64| {
            v.set_highlight(r.map(|(x, y, side)| RectF { x, y, w: side, h: side }), 8.0, RED).unwrap();
            wait(ms);
        };
        let mut wrong = Vec::new();
        // On one button, on to the next, off it for a moment, on a third.
        for (rest, gap) in [(0, 0), (0, 30), (0, 125), (130, 0), (130, 30), (130, 125), (400, 0), (400, 125)] {
            show(Some((20.0, 4.0, 48.0)), 300);
            show(Some((100.0, 4.0, 48.0)), rest);
            show(None, gap);
            show(Some((170.0, 12.0, 34.0)), 450);
            let seen = red(stage.at);
            if seen != Some((170, 12, 204, 46)) {
                wrong.push((rest, gap, seen));
            }
            show(None, 150);
        }
        assert!(wrong.is_empty(), "(rested, gap, seen): {wrong:?}");
    }

    /// The pointer going along the dock a hundred times at each speed. Takes
    /// six minutes.
    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_highlight_follows_the_pointer_at_every_speed() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(Rgba(0, 0, 0, 255))).unwrap();
        v.set_shape(Vector2 { x: W as f32, y: H as f32 }, Vector2 { x: 0.0, y: 0.0 }, 0.0, None, 0.0, false).unwrap();
        // Xorshift: the same moves every time.
        let mut seed = 0x2545_F491u32;
        let mut pick = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        let mut wrong = Vec::new();
        // How long it stays on a button, or between two (ms).
        let speeds = [("fast", 0, 60, 12), ("medium", 60, 190, 6), ("slow", 250, 650, 3)];
        for (speed, least, more, steps) in speeds.iter().flat_map(|s| std::iter::repeat_n(*s, 100)) {
            let mut last = None;
            for _ in 0..2 + pick(steps) {
                last = (pick(4) > 0).then(|| {
                    let (k, side) = (pick(8) as i32, if pick(2) == 0 { 34 } else { 48 });
                    (10 + k * 50, (H - side) / 2, side)
                });
                v.set_highlight(last.map(|(x, y, s)| RectF { x: x as f32, y: y as f32, w: s as f32, h: s as f32 }), 8.0, RED).unwrap();
                wait(u64::from(least + pick(more)));
            }
            wait(500);
            let seen = red(stage.at);
            if seen != last.map(|(x, y, s)| (x, y, x + s, y + s)) {
                wrong.push((speed, last, seen));
            }
        }
        assert!(wrong.is_empty(), "(speed, wanted, seen): {wrong:?}");
    }

    /// Put somewhere, then sprung on from there at once (the island opening
    /// from its slim line): it never starts from anywhere else.
    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_a_spring_starts_where_the_shape_was_put() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(RED)).unwrap();
        let mut wrong = Vec::new();
        for settled in [true, false] {
            v.set_shape(Vector2 { x: 60.0, y: 20.0 }, Vector2 { x: 300.0, y: 30.0 }, 0.0, None, 0.0, false).unwrap();
            wait(if settled { 300 } else { 0 });
            v.set_shape(Vector2 { x: 80.0, y: 10.0 }, Vector2 { x: 200.0, y: 40.0 }, 0.0, None, 0.0, false).unwrap();
            v.set_shape(Vector2 { x: 200.0, y: 50.0 }, Vector2 { x: 100.0, y: 5.0 }, 0.0, None, 0.0, true).unwrap();
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(400) {
                // It goes from 200 to 100, overshooting a little. Until the next
                // frame (60 Hz) the screen may still show what was there.
                let before = settled && start.elapsed() < Duration::from_millis(17);
                if let Some(seen) = red(stage.at).filter(|s| (s.0 < 85 || s.0 > 201) && !(before && s.0 == 300)) {
                    wrong.push((settled, start.elapsed().as_millis(), seen));
                }
                wait(4);
            }
            wait(600);
        }
        assert!(wrong.is_empty(), "(settled, ms, seen): {wrong:?}");
    }

    /// Closed while it was still opening: the opening says it is done as the
    /// closing begins, and mustn't be taken for it.
    #[test]
    #[ignore = "shows a window"]
    fn live_a_shape_cut_short_is_not_the_last_one() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(RED)).unwrap();
        v.set_shape(Vector2 { x: 60.0, y: 6.0 }, Vector2 { x: 180.0, y: 0.0 }, 0.0, None, 0.0, false).unwrap();
        wait(300);
        v.set_shape(Vector2 { x: 400.0, y: 60.0 }, Vector2 { x: 10.0, y: 0.0 }, 0.0, None, 0.0, true).unwrap();
        wait(40);
        v.set_shape(Vector2 { x: 60.0, y: 6.0 }, Vector2 { x: 180.0, y: 0.0 }, 0.0, None, 0.0, true).unwrap();
        let start = Instant::now();
        let mut done = Vec::new();
        // Windows calls the slower springs done only after more than two seconds.
        while start.elapsed() < Duration::from_millis(5000) {
            let mut m = MSG::default();
            while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                if m.hwnd == stage.hwnd && m.message == WM_APP_ANIM_DONE {
                    done.push((v.is_last_shape(m.wParam.0), start.elapsed().as_millis()));
                }
                unsafe { DispatchMessageW(&m) };
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        println!("(last, ms): {done:?}");
        assert!(matches!(done[..], [(false, cut), (true, end)] if cut <= end), "(last, ms): {done:?}");
    }

    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_a_quick_island_opens_and_closes_sooner() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(RED)).unwrap();
        // The time (ms) until it has gone nine tenths of the way.
        let mut go = |from: f32, to: f32, pace: f32| {
            v.set_pace(pace);
            for (w, animate, ms) in [(from, false, 300), (to, true, 0)] {
                v.set_shape(Vector2 { x: w, y: 50.0 }, Vector2 { x: 10.0, y: 5.0 }, 0.0, None, 0.0, animate).unwrap();
                wait(ms);
            }
            let start = Instant::now();
            loop {
                wait(1);
                let w = red(stage.at).map_or(0, |r| r.2 - r.0) as f32;
                if (w - to).abs() <= (from - to).abs() / 10.0 || start.elapsed() > Duration::from_secs(3) {
                    return start.elapsed().as_millis();
                }
            }
        };
        let quick = crate::config::IslandCfg { speed: crate::config::BarSpeed::Quick, ..Default::default() }.pace();
        let seen = [(100.0, 400.0), (400.0, 100.0)].map(|(a, b)| (go(a, b, 1.0), go(a, b, quick)));
        println!("(usual, quick) opening, closing: {seen:?}");
        assert!(seen.iter().all(|(usual, quick)| quick * 2 < *usual), "{seen:?}");
    }

    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_shape_is_where_it_was_put() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(RED)).unwrap();
        let mut shape = |x: f32, y: f32, w: f32, h: f32, animate: bool, ms: u64| {
            v.set_shape(Vector2 { x: w, y: h }, Vector2 { x, y }, 0.0, None, 0.0, animate).unwrap();
            wait(ms);
        };
        let mut wrong = Vec::new();
        for gap in [0, 30, 125, 300, 600] {
            shape(20.0, 4.0, 100.0, 40.0, false, 100);
            shape(120.0, 4.0, 140.0, 40.0, true, gap);
            shape(200.0, 14.0, 90.0, 36.0, false, 450);
            let seen = red(stage.at);
            if seen != Some((200, 14, 290, 50)) {
                wrong.push((gap, seen));
            }
            // To the very place a spring is heading for.
            shape(60.0, 8.0, 120.0, 30.0, true, gap);
            shape(60.0, 8.0, 120.0, 30.0, false, 450);
            let seen = red(stage.at);
            if seen != Some((60, 8, 180, 38)) {
                wrong.push((gap, seen));
            }
        }
        assert!(wrong.is_empty(), "(gap, seen): {wrong:?}");
    }

    /// The running app's island, opened by putting the pointer on it for a
    /// moment (it goes back after): it grows where it is, never first moving
    /// aside. Prints edges only.
    #[test]
    #[ignore = "moves the pointer onto the running app's island"]
    fn live_the_running_island_opens_where_it_is() {
        use windows::Win32::Foundation::{POINT, RECT};
        let hwnd = unsafe { FindWindowW(crate::window::overlay::CLASS_NAME, None) }.expect("Wyspa is running");
        let mut r = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut r).unwrap() };
        let at = RectI { left: r.left - 40, top: r.top, right: r.right + 40, bottom: r.top + 70 };
        // The island against the wallpaper: brighter than black.
        let edges = || {
            let shot = crate::tools::capture::grab(at).unwrap();
            let w = at.width() as usize;
            let mut cols = (0..w).filter(|x| (0..70usize).any(|y| {
                let p = &shot.px[(y * w + x) * 4..][..4];
                p[0].max(p[1]).max(p[2]) > 14
            }));
            let left = cols.next();
            (left, cols.last().or(left))
        };
        let mut was = POINT::default();
        unsafe { GetCursorPos(&mut was).unwrap() };
        let before = edges();
        let centre = ((r.left + r.right) / 2, r.top + 12);
        unsafe { SetCursorPos(centre.0, centre.1).unwrap() };
        let start = Instant::now();
        let mut seen = Vec::new();
        while start.elapsed() < Duration::from_millis(500) {
            seen.push((start.elapsed().as_millis(), edges()));
        }
        unsafe { SetCursorPos(was.x, was.y).unwrap() };
        println!("closed: {before:?}");
        let (Some(l0), Some(r0)) = before else { panic!("no island seen") };
        let mut jumped = Vec::new();
        for (ms, e) in &seen {
            if let (Some(l), Some(rt)) = e {
                if *rt + 6 < r0 || *l > l0 + 6 {
                    jumped.push((*ms, *l, *rt));
                }
            }
        }
        println!("frames: {}, last: {:?}, aside: {jumped:?}", seen.len(), seen.last());
        assert!(jumped.is_empty(), "moved aside: (ms, left, right) {jumped:?}");
    }
}
