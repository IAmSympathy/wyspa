//! The lyrics on the closed island: the line being sung fills with light as it is sung, the one after it waits dimmed below, and they
//! move up with the song. The compositor does all of it, so nothing is drawn while a line runs.

use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Foundation::TimeSpan;
use windows::UI::Composition::{CompositionEasingFunction, CompositionStretch, Compositor, ContainerVisual, ScalarKeyFrameAnimation, SpriteVisual};
use windows::core::{HSTRING, Interface, Result};

use crate::config::Theme;
use crate::render::device::RenderDevice;
use crate::ui::painter::{TextCache, TextStyle, draw_on};

/// Where the song is in its lyrics.
#[derive(Clone, Debug, PartialEq)]
pub struct Verse {
    /// Which line is sung, from 1; 0 before the first.
    pub at: usize,
    pub now: String,
    pub next: String,
    /// When the song began by this PC's clock (ms): it only changes when somebody seeks.
    pub origin: i64,
    /// Until the line starts (less than 0: since it did), and how long it is sung (ms).
    pub starts_in: i64,
    pub sung: i64,
    /// The song is paused: the light stands where it is.
    pub still: bool,
}

/// What to show of the lyrics: the lines, where, how wide each is, and how big the text is.
pub type Lyrics = (Verse, crate::layout::RectF, (f32, f32), f32);

/// The room for the lines and their widths (DIP), and the screen's scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    /// Of the text (DIP).
    pub size: f32,
}

/// The lines go up this much before the next is sung, to be there in time.
pub const LEAD_MS: u64 = 200;
const MOVE_MS: i64 = 420;
/// A clock this far off is a seek; less is a player's uneven report.
const SLIP_MS: i64 = 150;
/// On the closed island, and on the open one's Music tab.
pub const SMALL: f32 = 12.0;
pub const LARGE: f32 = 13.5;
/// Of a line that isn't sung yet.
const DIM: f32 = 0.42;

pub fn row_h(size: f32) -> f32 {
    (size * 4.0 / 3.0).round()
}

pub fn style(size: f32) -> TextStyle {
    TextStyle { size, weight: 600, ..TextStyle::default() }
}

/// How long `text` is sung when the next line comes `gap` ms later: until then, but no longer than words take, so a line before a long
/// break doesn't creep through it. (The lyrics only say when a line starts.)
pub fn sung_ms(text: &str, gap: Option<u64>) -> i64 {
    let most = (text.chars().count() as i64 * 130).max(1_200);
    gap.map_or(most, |g| most.min(g as i64 - 60)).max(150)
}

/// How far a line `w` wide has moved to the left once `lit` of it is sung, in `room`: what is sung stays in view.
fn moved(w: f32, room: f32, lit: f32) -> f32 {
    (lit - room / 2.0).clamp(0.0, (w - room).max(0.0))
}

struct Row {
    text: String,
    w: f32,
    root: ContainerVisual,
    /// Goes to the left with a line longer than its room.
    strip: ContainerVisual,
    lit: SpriteVisual,
}

pub struct Verses {
    layer: ContainerVisual,
    c: Compositor,
    shown: Option<(Verse, Room, Theme)>,
    now: Option<Row>,
    next: Option<Row>,
    /// Fades away; taken out at the next change.
    gone: Option<Row>,
}

fn ms(n: i64) -> TimeSpan {
    TimeSpan { duration: n.max(1) * 10_000 }
}

/// What draws a line's text, for its surface.
pub struct Pen<'a> {
    pub dev: &'a RenderDevice,
    pub cache: &'a TextCache,
    pub theme: &'a Theme,
}

impl Verses {
    /// Its layer goes on top of `parent`'s children.
    pub fn new(c: &Compositor, parent: &ContainerVisual) -> Result<Verses> {
        let layer = c.CreateContainerVisual()?;
        layer.SetClip(&c.CreateInsetClip()?)?;
        parent.Children()?.InsertAtTop(&layer)?;
        Ok(Verses { layer, c: c.clone(), shown: None, now: None, next: None, gone: None })
    }

    pub fn hide(&mut self) -> Result<()> {
        if self.shown.take().is_some() {
            self.empty()?;
        }
        Ok(())
    }

    fn empty(&mut self) -> Result<()> {
        (self.now, self.next, self.gone) = (None, None, None);
        self.layer.Children()?.RemoveAll()
    }

    /// `widths`: of the two lines, in DIP.
    pub fn show(&mut self, v: &Verse, room: Room, widths: (f32, f32), pen: &Pen) -> Result<()> {
        let mut goes_on = false;
        if let Some((was, r, t)) = &self.shown {
            let looks = *r == room && t == pen.theme;
            let steady = looks && was.still == v.still && (was.origin - v.origin).abs() <= SLIP_MS;
            if looks && (was.at, &was.now, &was.next) == (v.at, &v.now, &v.next) {
                if steady {
                    return Ok(());
                }
                // Paused, or somebody moved within the line: only the light does.
                if let Some(row) = self.now.as_ref().filter(|r| !r.text.is_empty()) {
                    self.sing(row, v, room.w * room.scale)?;
                }
                self.shown = Some((v.clone(), room, pen.theme.clone()));
                return Ok(());
            }
            goes_on = steady && v.at == was.at + 1 && self.next.as_ref().is_some_and(|n| n.text == v.now);
        }
        let (s, row_h) = (room.scale, row_h(room.size));
        self.layer.SetOffset(Vector3 { x: room.x * s, y: room.y * s, z: 0.0 })?;
        self.layer.SetSize(Vector2 { x: room.w * s, y: room.h * s })?;
        let top = (room.h / 2.0 - row_h) * s;
        let (first, second) = (top, top + row_h * s);
        if goes_on {
            if let Some(old) = self.gone.take() {
                self.layer.Children()?.Remove(&old.root)?;
            }
            if let Some(old) = self.now.take() {
                self.go(&old.root, first - row_h * s, 0.0)?;
                self.gone = Some(old);
            }
            if let Some(row) = self.next.take() {
                self.go(&row.root, first, 1.0)?;
                self.now = Some(row);
            }
            let row = self.row(&v.next, widths.1, second + row_h * s, room, pen)?;
            self.go(&row.root, second, 1.0)?;
            self.next = Some(row);
        } else {
            self.empty()?;
            let now = self.row(&v.now, widths.0, first, room, pen)?;
            let next = self.row(&v.next, widths.1, second, room, pen)?;
            self.go(&now.root, first, 1.0)?;
            self.go(&next.root, second, 1.0)?;
            (self.now, self.next) = (Some(now), Some(next));
        }
        if let Some(row) = self.now.as_ref().filter(|r| !r.text.is_empty()) {
            self.sing(row, v, room.w * s)?;
        }
        self.shown = Some((v.clone(), room, pen.theme.clone()));
        Ok(())
    }

    /// A dimmed line at `y`, not to be seen yet.
    fn row(&self, text: &str, w: f32, y: f32, room: Room, pen: &Pen) -> Result<Row> {
        let c = &self.c;
        let (s, row_h) = (room.scale, row_h(room.size));
        let size = Vector2 { x: (w.ceil() + 2.0) * s, y: row_h * s };
        let surface = pen.dev.create_surface(size.x, size.y)?;
        draw_on(&surface, &pen.dev.dwrite, pen.cache, pen.theme, s, |p| {
            let r = crate::layout::RectF { x: 0.0, y: 0.0, w: w.ceil() + 2.0, h: row_h };
            p.text(text, r, &TextStyle { color: p.theme.text, ..style(room.size) });
        })?;
        let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        let (root, strip) = (c.CreateContainerVisual()?, c.CreateContainerVisual()?);
        let (dim, lit) = (c.CreateSpriteVisual()?, c.CreateSpriteVisual()?);
        for v in [&dim, &lit] {
            v.SetBrush(&brush)?;
            v.SetSize(size)?;
            strip.Children()?.InsertAtTop(v)?;
        }
        dim.SetOpacity(DIM)?;
        lit.SetClip(&c.CreateInsetClipWithInsets(0.0, 0.0, size.x, 0.0)?)?;
        root.Children()?.InsertAtTop(&strip)?;
        root.SetOffset(Vector3 { x: 0.0, y, z: 0.0 })?;
        root.SetOpacity(0.0)?;
        self.layer.Children()?.InsertAtTop(&root)?;
        Ok(Row { text: text.into(), w: size.x, root, strip, lit })
    }

    /// Glides to `y`, and to the opacity `to`.
    fn go(&self, v: &ContainerVisual, y: f32, to: f32) -> Result<()> {
        let ease: CompositionEasingFunction = self.c.CreateCubicBezierEasingFunction(Vector2 { x: 0.25, y: 0.1 }, Vector2 { x: 0.2, y: 1.0 })?.cast()?;
        for (what, to) in [("Offset.Y", y), ("Opacity", to)] {
            let a = self.c.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrameWithEasingFunction(1.0, to, &ease)?;
            a.SetDuration(ms(MOVE_MS))?;
            v.StartAnimation(&HSTRING::from(what), &a)?;
        }
        Ok(())
    }

    /// The light runs through the line from where the song is.
    fn sing(&self, row: &Row, v: &Verse, room: f32) -> Result<()> {
        let done = (-v.starts_in as f32 / v.sung as f32).clamp(0.0, 1.0);
        let left = ((1.0 - done) * v.sung as f32) as i64;
        let (light, slide) = (self.c.CreateScalarKeyFrameAnimation()?, self.c.CreateScalarKeyFrameAnimation()?);
        let even = self.c.CreateLinearEasingFunction()?;
        if v.still {
            light.InsertKeyFrame(1.0, row.w * (1.0 - done))?;
            slide.InsertKeyFrame(1.0, -moved(row.w, room, row.w * done))?;
        }
        // The line moves only between the first and the last of these.
        let turns = [done, (room / 2.0 / row.w).clamp(done, 1.0), (1.0 - room / 2.0 / row.w).clamp(done, 1.0), 1.0];
        let mut last = -1.0;
        for t in turns.into_iter().filter(|_| !v.still) {
            let k = if done < 1.0 { (t - done) / (1.0 - done) } else { 1.0 };
            if k <= last {
                continue;
            }
            last = k;
            light.InsertKeyFrameWithEasingFunction(k, row.w * (1.0 - t), &even)?;
            slide.InsertKeyFrameWithEasingFunction(k, -moved(row.w, room, row.w * t), &even)?;
        }
        let run = |a: &ScalarKeyFrameAnimation| {
            a.SetDuration(ms(if v.still { 1 } else { left }))?;
            a.SetDelayTime(TimeSpan { duration: if v.still { 0 } else { v.starts_in.max(0) * 10_000 } })
        };
        run(&light)?;
        run(&slide)?;
        row.lit.Clip()?.StartAnimation(&HSTRING::from("RightInset"), &light)?;
        row.strip.StartAnimation(&HSTRING::from("Offset.X"), &slide)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_sung_until_the_next_but_not_through_a_break() {
        assert_eq!(sung_ms("a line of some words", Some(2_000)), 1_940);
        assert_eq!(sung_ms("a line of some words", Some(30_000)), 2_600);
        assert_eq!(sung_ms("Go!", None), 1_200);
        assert_eq!(sung_ms("Go!", Some(20)), 150);
    }

    #[test]
    fn what_is_sung_stays_in_view() {
        assert_eq!(moved(100.0, 200.0, 100.0), 0.0, "a short line stands");
        for lit in [0.0, 80.0, 150.0, 300.0, 400.0] {
            let at = lit - moved(400.0, 200.0, lit);
            assert!((0.0..=200.0).contains(&at), "{lit}: {at}");
        }
        assert_eq!(moved(400.0, 200.0, 400.0), 200.0, "at the end its end is seen");
    }
}
