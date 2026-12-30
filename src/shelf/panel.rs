//! The File shelf tab: what is on it, and where to drop while files are
//! dragged over the island: here, to be converted, or into a folder.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_NONE};

use super::{Item, News, Shelf, drop, look, same, with, without_moved};
use crate::clipboard::dragout::{self, DragPayload};
use crate::config::{Rgba, data_dir};
use crate::events::{AppEvent, EventSender};
use crate::i18n::{tr, trf};
use crate::ui::motion;
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::render::image::upload_pbgra;
use crate::search::shell::show_in_folder;
use crate::tools::panel::fitted;
use crate::ui::confirm::{ASKING_MS, Confirm, DANGER, question, question_w};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, CONTROL_RADIUS, Painter, TextStyle};
use crate::{kept, log, tools};

const HEAD: f32 = 26.0;
const TILE_H: f32 = 81.0;
/// Tiles are at least this wide; they share what is left.
const TILE_MIN: f32 = 80.0;
const GAP: f32 = 6.0;
const PICTURE: f32 = 44.0;
const SWITCH_W: f32 = 112.0;
const RADIUS: f32 = 8.0;
/// How much of the width the shelf (and converting, below it) has while files
/// are over the island and there are folders beside it.
const KEEP_PART: f32 = 0.4;
/// The folders and drives shown at most, and how high one is.
const PLACES: usize = 15;
const PLACE_H: f32 = 36.0;
/// Explorer moves files after the drop.
const MOVED_AFTER: Duration = Duration::from_millis(1500);

const GLYPH_SHELF: char = '\u{E7B8}';
const GLYPH_CONVERT: char = '\u{E90F}';
const GLYPH_FILE: char = '\u{E7C3}';
const GLYPH_REMOVE: char = '\u{E711}';
const GLYPH_ALL: char = '\u{E7C2}';

#[derive(Clone, Debug, PartialEq)]
pub enum ShelfAction {
    /// Show it in its folder; held and moved, it is dragged out.
    Show(String),
    Drag(String),
    Remove(String),
    /// Held and moved, all of them are dragged out.
    All,
    DragAll,
    /// Move what is dragged out, or copy it.
    Moves(bool),
    Clear,
}

#[derive(Default)]
pub struct ShelfPanel {
    items: Vec<Item>,
    moves: bool,
    /// Where they are kept, once read.
    file: Option<PathBuf>,
    pictures: HashMap<String, ID2D1Bitmap1>,
    gone: HashSet<String>,
    /// Files are over the island (and can be converted).
    dragged: Option<bool>,
    /// Folders to drop them into, read when they came.
    places: Vec<(char, String, PathBuf)>,
    /// Where the pointer is, and the tab as drawn last.
    at: (f32, f32),
    area: RectF,
    scroll: f32,
    trouble: Option<&'static str>,
    confirm: Confirm<ShelfAction>,
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// Where to drop to keep files, to convert them (below), and into a folder.
fn zones(area: RectF, convert: bool, places: usize) -> (RectF, Option<RectF>, Vec<RectF>) {
    let w = if places == 0 { area.w } else { (area.w - 2.0 * GAP) * KEEP_PART };
    let left = RectF { w, ..area };
    let (keep, to_tools) = if convert {
        let h = (area.h - GAP) / 2.0;
        (RectF { h, ..left }, Some(RectF { y: left.y + h + GAP, h, ..left }))
    } else {
        (left, None)
    };
    let right = RectF { x: area.x + w + 2.0 * GAP, y: area.y + HEAD, w: area.w - w - 2.0 * GAP, h: area.h - HEAD };
    let cols = if places > 8 { 3 } else { 2 };
    let rows = places.div_ceil(cols).max(1);
    let cw = (right.w + GAP) / cols as f32 - GAP;
    let ch = ((right.h + GAP) / rows as f32 - GAP).min(PLACE_H);
    let cell = |i: usize| RectF { x: right.x + (i % cols) as f32 * (cw + GAP), y: right.y + (i / cols) as f32 * (ch + GAP), w: cw, h: ch };
    (keep, to_tools, (0..places).map(cell).collect())
}

/// How wide the Copy / Move switch is: each half fits the longer word.
fn switch_w(p: &Painter) -> f32 {
    let st = TextStyle { size: 12.0, weight: 600, ..TextStyle::default() };
    let words = [tr("Copy"), tr("Move")].map(|w| p.text_width(w, &st).ceil() + 16.0);
    (2.0 * words[0].max(words[1])).max(SWITCH_W)
}

impl ShelfPanel {
    pub fn new() -> Self {
        Self::default()
    }

    fn load(&mut self, file: PathBuf) {
        if self.file.is_none() {
            Shelf { items: self.items, moves: self.moves } = kept::load(&file);
            self.file = Some(file);
        }
    }

    fn set(&mut self, items: Vec<Item>) {
        if items == self.items {
            return;
        }
        self.items = items;
        self.pictures.retain(|p, _| self.items.iter().any(|i| i.path == *p));
        self.save();
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Err(e) = kept::save(file, &Shelf { items: self.items.clone(), moves: self.moves }) {
            log::debug(&format!("keeping the shelf failed: {e}"));
        }
    }

    fn look(&self, wait: Duration, tx: &EventSender) {
        if self.items.is_empty() {
            return;
        }
        let all: Vec<String> = self.items.iter().map(|i| i.path.clone()).collect();
        let bare = all.iter().filter(|p| !self.pictures.contains_key(*p)).cloned().collect();
        look(all, bare, wait, tx.clone());
    }

    /// The pointer is where files are converted, not kept.
    fn for_tools(&self, convert: bool) -> bool {
        zones(self.area, convert, self.places.len()).1.is_some_and(|z| z.contains(self.at.0, self.at.1))
    }

    /// The folder the pointer is on while files are dragged.
    fn place_at(&self) -> Option<&(char, String, PathBuf)> {
        let cells = zones(self.area, false, self.places.len()).2;
        self.places.get(cells.iter().position(|c| c.contains(self.at.0, self.at.1))?)
    }

    fn take(&mut self, files: &[String]) {
        let (items, all) = with(&self.items, files);
        self.trouble = (!all).then_some(k!("The shelf is full"));
        self.gone.retain(|g| !files.contains(g));
        self.set(items);
    }

    /// Drags files out. Copied ones stay for the next place; moved ones leave
    /// the shelf.
    fn drag(&mut self, files: Vec<String>, tx: &EventSender) {
        let files: Vec<String> = files.into_iter().filter(|f| !self.gone.contains(f)).collect();
        if files.is_empty() {
            return;
        }
        self.trouble = None;
        let ours = |i: &Item| files.iter().any(|f| same(f, &i.path));
        match dragout::drag(DragPayload::Files(&files), if self.moves { dragout::MOVE } else { DROPEFFECT_COPY }) {
            // Also when Explorer moves them itself: then they are gone soon.
            Ok(Some(DROPEFFECT_NONE)) => {
                let items = self.items.iter().map(|i| Item { out: i.out || ours(i), ..i.clone() }).collect();
                self.set(items);
                self.look(MOVED_AFTER, tx);
            }
            Ok(None) => {}
            Ok(_) if !self.moves => {}
            Ok(Some(_)) => {
                let items = self.items.iter().filter(|i| !ours(i)).cloned().collect();
                self.set(items);
            }
            Err(e) => log::debug(&format!("drag out of the shelf failed: {e}")),
        }
    }

    fn draw_zones(&self, p: &mut Painter, area: RectF, convert: bool) {
        let theme = p.theme.clone();
        let (keep, to_tools, cells) = zones(area, convert, self.places.len());
        let for_tools = self.for_tools(convert);
        let into = self.place_at().map(|p| p.2.clone());
        let on_shelf = !for_tools && into.is_none();
        let mut zone = |r: RectF, glyph, title: &str, detail: &str, on: bool| {
            if on { p.round_rect(r, RADIUS, faint(theme.accent, 0x3A)) } else { p.card(r, RADIUS) }
            p.sign(r, glyph, if on { theme.accent } else { theme.subtext }, title, detail);
        };
        zone(keep, GLYPH_SHELF, tr("Keep on the shelf"), tr("To drag out again anywhere"), on_shelf);
        if let Some(r) = to_tools {
            zone(r, GLYPH_CONVERT, tr("Convert"), tr("Into another format"), for_tools);
        }
        let Some(first) = cells.first() else { return };
        let words = match self.place_at() {
            Some((_, name, path)) if drop::moves_to(path) => trf("Move to {}", &[name]),
            Some((_, name, _)) => trf("Copy to {}", &[name]),
            None => tr("Into a folder").into(),
        };
        let head = RectF { x: first.x + 2.0, y: area.y, w: area.x + area.w - first.x - 2.0, h: HEAD - 6.0 };
        p.text(&words, head, &TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() });
        for (c, (glyph, name, path)) in cells.iter().zip(&self.places) {
            let on = into.as_ref() == Some(path);
            if on { p.round_rect(*c, RADIUS, faint(theme.accent, 0x3A)) } else { p.card(*c, RADIUS) }
            p.icon(*glyph, RectF { x: c.x + 8.0, w: 16.0, ..*c }, 13.0, theme.accent);
            p.text(name, RectF { x: c.x + 30.0, w: c.w - 36.0, ..*c }, &TextStyle { size: 12.0, color: theme.text, ..TextStyle::default() });
        }
    }

    fn draw_head(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let st = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
        let mut right = r.x + r.w;
        let asks = self.confirm.asks(&ShelfAction::Clear);
        if asks {
            let mid = TextStyle { size: 12.0, ..st };
            let w = p.text_width(tr("Clear"), &mid).ceil() + 25.0;
            let b = question(p, RectF { x: right - w, w, ..r }, tr("Clear?"));
            hits.push(HitRegion { rect: b, action: Action::Shelf(ShelfAction::Clear), drag: false });
            right = b.x - GAP;
        }
        let mut pill = |p: &mut Painter, glyph: Option<char>, label: &str, a: ShelfAction| {
            let mid = TextStyle { size: 12.0, align: Align::Center, ..st };
            let icon = if glyph.is_some() { 20.0 } else { 0.0 };
            let tw = p.text_width(label, &mid).ceil() + 1.0;
            let b = RectF { x: right - tw - icon - 24.0, w: tw + icon + 24.0, ..r };
            p.button(b);
            if let Some(g) = glyph {
                p.icon(g, RectF { x: b.x + 12.0, w: 14.0, ..b }, 12.0, theme.accent);
            }
            p.text(label, RectF { x: b.x + 12.0 + icon, w: tw, ..b }, &mid);
            hits.push(HitRegion { rect: b, action: Action::Shelf(a), drag: false });
            right = b.x - GAP;
        };
        if !asks {
            pill(p, None, tr("Clear"), ShelfAction::Clear);
        }
        if self.items.len() > 1 {
            pill(p, Some(GLYPH_ALL), tr("Drag all"), ShelfAction::All);
        }
        self.draw_switch(p, RectF { w: right - r.x, ..r }, hits);
        right -= switch_w(p) + GAP;
        let words = trf("{} on the shelf", &[&self.items.len()]);
        p.text(self.trouble.map_or(words.as_str(), tr), RectF { x: r.x + 2.0, w: right - r.x - 4.0, ..r }, &st);
    }

    /// Copy or Move, at the right end of `r`.
    fn draw_switch(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let sw = switch_w(p);
        let whole = RectF { x: r.x + r.w - sw, w: sw, ..r };
        p.button(whole);
        let w = sw / 2.0;
        for (i, (label, moves)) in [(tr("Copy"), false), (tr("Move"), true)].into_iter().enumerate() {
            let half = RectF { x: whole.x + i as f32 * w, w, ..whole };
            let on = self.moves == moves;
            if on {
                p.round_rect(half.inset(2.0), CONTROL_RADIUS - 2.0, faint(theme.accent, 0x40));
            }
            let color = if on { theme.text } else { theme.subtext };
            p.text(label, half, &TextStyle { size: 12.0, weight: 600, color, align: Align::Center, ..TextStyle::default() });
            hits.push(HitRegion { rect: half, action: Action::Shelf(ShelfAction::Moves(moves)), drag: false });
        }
    }

    fn draw_tile(&self, p: &mut Painter, r: RectF, i: &Item, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let gone = self.gone.contains(&i.path);
        p.card(r, RADIUS);
        let place = RectF { x: r.x + (r.w - PICTURE) / 2.0, y: r.y + 9.0, w: PICTURE, h: PICTURE };
        match self.pictures.get(&i.path).filter(|_| !gone) {
            Some(b) => {
                let px = unsafe { b.GetPixelSize() };
                p.image(b, fitted((px.width, px.height), place), 4.0);
            }
            None => p.icon(GLYPH_FILE, place, 26.0, theme.subtext),
        }
        let remove = ShelfAction::Remove(i.path.clone());
        let asks = self.confirm.asks(&remove);
        let st = TextStyle { size: 11.0, color: if gone { theme.subtext } else { theme.text }, align: Align::Center, ..TextStyle::default() };
        let name = RectF { x: r.x + 6.0, y: r.y + r.h - 24.0, w: r.w - 12.0, h: 18.0 };
        hits.push(HitRegion { rect: r, action: Action::Shelf(ShelfAction::Show(i.path.clone())), drag: false });
        let x = RectF { x: r.x + r.w - 21.0, y: r.y + 1.0, w: 20.0, h: 20.0 };
        if asks {
            // The question stands where the name was: the × has no room for it.
            let w = question_w(p, RectF::default(), tr("Remove?")).min(name.w);
            let b = question(p, RectF { x: name.x + (name.w - w) / 2.0, w, ..name }, tr("Remove?"));
            hits.push(HitRegion { rect: b, action: Action::Shelf(remove.clone()), drag: false });
        } else {
            let words = if gone { tr("Not there now").into() } else { i.name() };
            p.text(&words, name, &st);
        }
        p.icon(GLYPH_REMOVE, x, 8.0, if asks { DANGER } else { theme.subtext });
        hits.push(HitRegion { rect: x, action: Action::Shelf(remove), drag: false });
    }

    fn draw_tiles(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let across = (((r.w + GAP) / (TILE_MIN + GAP)) as usize).max(1);
        let w = (r.w + GAP) / across as f32 - GAP;
        let rows = self.items.len().div_ceil(across) as f32;
        self.scroll = self.scroll.min(rows * (TILE_H + GAP) - GAP - r.h).max(0.0);
        p.push_clip(r);
        let mut mine = Vec::new();
        for (n, i) in self.items.iter().enumerate() {
            let (col, row) = ((n % across) as f32, (n / across) as f32);
            let slot = (col * (w + GAP), row * (TILE_H + GAP));
            let (t, seen) = motion::place_fading("shelf", motion::key(&i.path), slot, RectF { x: r.x + slot.0, y: r.y + slot.1 - self.scroll, w, h: TILE_H }, (0.0, -r.h), motion::now());
            if t.y + t.h > r.y && t.y < r.y + r.h {
                p.push_fade(seen);
                self.draw_tile(p, t, i, &mut mine);
                p.pop_fade();
            }
        }
        p.pop_clip();
        // Only what can be seen can be clicked.
        hits.extend(mine.into_iter().filter_map(|h| {
            let top = h.rect.y.max(r.y);
            let low = (h.rect.y + h.rect.h).min(r.y + r.h);
            (low > top).then_some(HitRegion { rect: RectF { y: top, h: low - top, ..h.rect }, ..h })
        }));
    }
}

impl Panel for ShelfPanel {
    fn id(&self) -> PanelId {
        PanelId::Shelf
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.load(data_dir().join("shelf.json"));
        self.look(Duration::ZERO, ctx.tx);
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.dragged = None;
        self.trouble = None;
        self.confirm.forget();
        self.scroll = 0.0;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        self.area = area;
        self.confirm.look();
        // The places to drop on, or nothing left, come in from below.
        let which = if self.dragged.is_some() { 2 } else { i64::from(!self.items.is_empty()) };
        let area = motion::turn("shelf-body", which, area, motion::now()).0;
        motion::show("shelf");
        if let Some(convert) = self.dragged {
            self.draw_zones(p, area, convert);
            return;
        }
        if self.items.is_empty() {
            let theme = p.theme.clone();
            p.card(area, RADIUS);
            p.sign(area, GLYPH_SHELF, theme.subtext, tr("Drop files here"), tr("Then go to another folder or app and drag them out again"));
            return;
        }
        self.draw_head(p, RectF { h: HEAD, ..area }, hits);
        self.draw_tiles(p, RectF { y: area.y + HEAD + 8.0, h: area.h - HEAD - 8.0, ..area }, hits);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Shelf(a) = a else { return false };
        match a {
            ShelfAction::Remove(_) | ShelfAction::Clear if !self.confirm.click(a.clone()) => return true,
            _ => self.confirm.forget(),
        }
        match a {
            ShelfAction::Show(path) => {
                if !self.gone.contains(path) {
                    show_in_folder(path);
                }
            }
            ShelfAction::Drag(path) => self.drag(vec![path.clone()], ctx.tx),
            ShelfAction::DragAll => self.drag(self.items.iter().map(|i| i.path.clone()).collect(), ctx.tx),
            ShelfAction::Remove(path) => {
                let items = self.items.iter().filter(|i| i.path != *path).cloned().collect();
                self.trouble = None;
                self.set(items);
            }
            ShelfAction::Moves(on) => {
                self.moves = *on;
                self.trouble = None;
                self.save();
            }
            ShelfAction::All => self.trouble = Some(k!("Hold it down and drag")),
            ShelfAction::Clear => {
                self.trouble = None;
                self.set(Vec::new());
            }
        }
        true
    }

    fn removes(&self, a: &Action) -> Vec<(&'static str, u64)> {
        let Action::Shelf(a) = a else { return Vec::new() };
        if !self.confirm.asks(a) {
            return Vec::new();
        }
        let gone = self.items.iter().filter(|i| match a {
            ShelfAction::Remove(path) => i.path == *path,
            ShelfAction::Clear => true,
            _ => false,
        });
        gone.map(|i| ("shelf", motion::key(&i.path))).collect()
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        let AppEvent::Shelf(news) = e else { return false };
        match news {
            News::Over { convert, .. } => {
                if self.dragged.replace(*convert).is_none() {
                    self.places = crate::files::places(PLACES);
                }
                drop::over_folder(self.place_at().map(|p| p.2.clone()));
            }
            News::Left => return self.dragged.take().is_some(),
            News::Dropped { files, convert, .. } => {
                self.dragged = None;
                if let Some((_, _, dest)) = self.place_at() {
                    crate::files::drop_into(files, dest.clone(), drop::moves_to(dest), ctx.tx);
                    ctx.tx.send(AppEvent::CloseIsland);
                    return true;
                }
                if self.for_tools(*convert) {
                    ctx.tx.send(AppEvent::Tool(tools::News::Files(files.clone())));
                    return true;
                }
                self.load(data_dir().join("shelf.json"));
                self.take(files);
                self.look(Duration::ZERO, ctx.tx);
            }
            News::Looked(looked) => {
                self.gone = looked.iter().filter(|(_, there)| !there).map(|(p, _)| p.clone()).collect();
                let items = without_moved(&self.items, looked);
                self.set(items);
            }
            News::Picture { of, size, pixels } => match upload_pbgra(ctx.dev, size.0, size.1, pixels) {
                Ok(b) => {
                    self.pictures.insert(of.clone(), b);
                }
                Err(e) => log::debug(&format!("shelf picture failed: {e}")),
            },
        }
        true
    }

    fn on_hover(&mut self, x: f32, y: f32) {
        self.at = (x, y);
    }

    /// Only until the question is gone.
    fn tick_ms(&self) -> Option<u32> {
        self.confirm.asking().then_some(ASKING_MS)
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.scroll -= delta as f32 / 120.0 * (TILE_H + GAP);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    #[test]
    fn what_is_dropped_is_there_again_next_time() {
        let file = kept::test_file("shelf");
        let mut s = ShelfPanel::new();
        s.load(file.clone());
        assert!(!s.moves, "files are only moved once that was chosen");
        s.moves = true;
        s.take(&["D:/a.txt".into(), "D:/b".into()]);
        let mut again = ShelfPanel::new();
        again.load(file.clone());
        assert_eq!(again.items, s.items);
        assert_eq!((again.items.len(), again.moves), (2, true));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn where_it_is_dropped_says_what_for() {
        let mut s = ShelfPanel { area: RectF { x: 0.0, y: 40.0, w: 500.0, h: 200.0 }, ..ShelfPanel::default() };
        // Below: converted. Above: kept.
        s.on_hover(100.0, 200.0);
        assert!(s.for_tools(true) && !s.for_tools(false));
        s.on_hover(100.0, 100.0);
        assert!(!s.for_tools(true));
    }

    #[test]
    fn a_folder_takes_what_is_dropped_on_it() {
        let place = |n: usize| ('\u{E8B7}', format!("F{n}"), PathBuf::from(format!("D:\\F{n}")));
        for n in [1, 6, 9, PLACES] {
            let area = RectF { x: 14.0, y: 44.0, w: 532.0, h: 204.0 };
            let mut s = ShelfPanel { area, places: (0..n).map(place).collect(), ..ShelfPanel::default() };
            let (keep, to_tools, cells) = zones(area, true, n);
            let tools = to_tools.unwrap();
            assert_eq!(cells.len(), n);
            for (i, c) in cells.iter().enumerate() {
                assert!(c.h >= 24.0 && c.x + c.w <= area.x + area.w + 0.1 && c.y + c.h <= area.y + area.h + 0.1, "{n}: {c:?}");
                s.on_hover(c.x + c.w / 2.0, c.y + c.h / 2.0);
                assert_eq!(s.place_at().unwrap().1, format!("F{i}"));
                assert!(!s.for_tools(true));
            }
            for z in [keep, tools] {
                s.on_hover(z.x + z.w / 2.0, z.y + z.h / 2.0);
                assert!(s.place_at().is_none());
            }
        }
    }

    /// Files over the island, as they can be dropped into folders.
    #[test]
    fn picture_dropping() {
        let names = ["Desktop", "Downloads", "Documents", "Pictures", "Music", "Videos"];
        let mut places: Vec<_> = names.iter().map(|n| ('\u{E8B7}', n.to_string(), PathBuf::from(format!("C:\\{n}")))).collect();
        places.extend(["C:", "D:", "E:"].map(|d| ('\u{EDA2}', d.to_string(), PathBuf::from(format!("{d}\\")))));
        for (name, convert, n) in [("tab-shelf-drop", false, 9), ("tab-shelf-drop-convert", true, 9), ("tab-shelf-drop-few", true, 6)] {
            let places = places[..n].to_vec();
            let mut s = ShelfPanel { dragged: Some(convert), at: (330.0, 90.0), places, ..ShelfPanel::default() };
            shot::tab_as(name, PanelId::Shelf, |p, area, hits| s.draw(p, area, hits));
        }
    }

    fn filled(p: &mut Painter) -> ShelfPanel {
        let mut s = ShelfPanel::new();
        let names = ["Holiday photo.jpg", "Report 2026.docx", "Budget.xlsx", "Song.mp3", "Sunset.png", "Trip plan.pdf", "Project", "A very long name of a file.txt"];
        s.items = names.iter().map(|n| Item { path: format!("D:/{n}"), out: false }).collect();
        let looks = [
            (1, '\u{E8A5}', Rgba(0x2B, 0x7C, 0xD3, 0xFF)),
            (2, '\u{E80A}', Rgba(0x21, 0x8C, 0x5A, 0xFF)),
            (3, '\u{E8D6}', Rgba(0xE0, 0x5A, 0x8A, 0xFF)),
            (5, '\u{EA90}', Rgba(0xD2, 0x3B, 0x3B, 0xFF)),
            (6, '\u{E8B7}', Rgba(0xE8, 0xA8, 0x38, 0xFF)),
            (7, '\u{E8A5}', Rgba(0x6C, 0x74, 0x80, 0xFF)),
        ];
        for (i, glyph, c) in looks {
            let icon = shot::app_icon(p, 88, glyph, c);
            s.pictures.insert(s.items[i].path.clone(), icon);
        }
        for (i, kind) in [(0, 1), (4, 3)] {
            let photo = shot::landscape(p, 112, 76, kind);
            s.pictures.insert(s.items[i].path.clone(), photo);
        }
        s
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_shelf() {
        shot::tab(PanelId::Shelf, |p, area, hits| filled(p).draw(p, area, hits));
    }

    /// A file over the island, and then on the shelf.
    #[test]
    #[ignore = "for scripts/film.py"]
    fn film_shelf() {
        let mut over = ShelfPanel { dragged: Some(true), at: (150.0, 130.0), ..ShelfPanel::default() };
        shot::tab_as("film-shelf-000", PanelId::Shelf, |p, area, hits| over.draw(p, area, hits));
        shot::tab_as("film-shelf-001", PanelId::Shelf, |p, area, hits| {
            let mut s = filled(p);
            s.items.truncate(1);
            s.draw(p, area, hits);
        });
    }

    /// Its other looks: empty at the small width, files over it at the usual.
    #[test]
    #[ignore = "pictures to look at"]
    fn look_shelf() {
        let small = std::env::var("NP_WIDTH").is_ok_and(|w| w == "520");
        let mut s = ShelfPanel { dragged: (!small).then_some(true), at: (450.0, 100.0), ..ShelfPanel::default() };
        shot::tab(PanelId::Shelf, |p, area, hits| s.draw(p, area, hits));
    }
}
