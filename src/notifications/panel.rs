//! The Notifications tab: what Windows' notification centre holds, by
//! date or grouped by app. Click opens the app, × dismisses (in Windows too).

use std::collections::{HashMap, HashSet};

use super::controls::{self, Ctl};
use super::toast::Toast;
#[cfg(test)]
use super::toast::Does;
use super::activate;

use super::windows_settings::{self, Allowed};
use std::time::{SystemTime, UNIX_EPOCH};

use super::listener::{Listener, has_package_identity};
use super::store::{NotifItem, NotifStore, is_muted, muted_with};
use crate::clipboard::panel::{relative_time, tick_ms};
use crate::config::NotifSort;
use crate::events::AppEvent;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::ui::motion;
use crate::panels::{Ctx, Panel, PanelId, StripIndicator};
use crate::popups::PopupKind;
use crate::setup::identity::{self, Outcome};
use crate::ui::confirm::{ASKING_MS, Confirm, DANGER, question};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, CONTROL_RADIUS, Painter, TextStyle, ink_on};

const HEAD_H: f32 = 24.0;
const GROUP_H: f32 = 22.0;
const ITEM_H: f32 = 54.0;
const GAP: f32 = 6.0;
const WHEEL_STEP: f32 = 48.0;
const GLYPH_BELL: char = '\u{EA8F}';
const GLYPH_CLOSE: char = '\u{E711}';
const GLYPH_DOT: char = '\u{E91F}';
const GLYPH_MUTE: char = '\u{E7ED}';
const GLYPH_SORT: char = '\u{E8CB}';
const GLYPH_BY_DATE: char = '\u{E823}';
const GLYPH_BY_APP: char = '\u{E71D}';
/// The button that changes the sort: the arrows and the sort in use.
const SORT_W: f32 = 46.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NotifAction {
    Open(u32),
    Dismiss(u32),
    DismissAll,
    /// List them the other way: by date or by app.
    SwitchSort,
    /// Never pop up this item's app again.
    Mute(u32),
    /// Get the identity Windows asks for.
    SetUp,
    /// One of a notification's own buttons or lists.
    Press(u32, Ctl),
    /// Its popup was clicked, which opens the app.
    Seen(u32),
    /// It was cleared, or its button pressed, and it has left the screen.
    Gone(u32),
}

/// Where the panel stands with Windows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Access {
    /// The exe has no package identity yet.
    NoIdentity,
    /// It is getting one.
    SettingUp,
    Waiting,
    Denied,
    Allowed,
}

/// Items that should pop up: new since the last list, not muted, and only
/// after the first list (what was already there at start isn't news).
/// `banner`: whether Windows lets the item's app show banners.
pub fn new_popups<'a>(known: &HashSet<u32>, items: &'a [NotifItem], muted: &[String], primed: bool, banner: &dyn Fn(&NotifItem) -> bool) -> Vec<&'a NotifItem> {
    if !primed {
        return Vec::new();
    }
    items.iter().filter(|i| !known.contains(&i.id) && !is_muted(&i.app, muted) && banner(i)).collect()
}

/// What the buttons of a row add to its height.
fn item_h(i: &NotifItem) -> f32 {
    ITEM_H + if i.toast.has_controls() { controls::ROW_H + 8.0 } else { 0.0 }
}

/// Total height of the list, with its headings.
pub fn list_height(groups: &[(Option<String>, Vec<&NotifItem>)]) -> f32 {
    groups.iter().map(|(app, v)| if app.is_some() { GROUP_H } else { 0.0 } + v.iter().map(|i| item_h(i) + GAP).sum::<f32>()).sum()
}

/// The sending app's picture in a notification's row (DIP).
const APP_ICON: f32 = 28.0;
/// The sender's, larger, when the notification has one.
const SENDER: f32 = 36.0;
/// Shown until the app's picture is ready, or when it has none.
const GLYPH_NOTE: char = '\u{EA8F}';

pub struct NotifPanel {
    store: NotifStore,
    access: Access,
    listener: Option<Listener>,
    primed: bool,
    /// New since the tab was last looked at.
    unread: HashSet<u32>,
    is_open: bool,
    sort: NotifSort,
    scroll: f32,
    confirm: Confirm<NotifAction>,
    popups: Vec<PopupKind>,
}

impl NotifPanel {
    pub fn new(ctx_tx: &crate::events::EventSender) -> Self {
        let identity = has_package_identity();
        if identity {
            crate::ui::app_icons::start(ctx_tx.clone());
        }
        NotifPanel {
            store: NotifStore::default(),
            access: if identity { Access::Waiting } else { Access::NoIdentity },
            listener: identity.then(|| Listener::start(ctx_tx.clone())),
            primed: false,
            unread: HashSet::new(),
            is_open: false,
            sort: NotifSort::default(),
            scroll: 0.0,
            confirm: Confirm::default(),
            popups: Vec::new(),
        }
    }

    fn take_list(&mut self, items: &[NotifItem], ctx: &Ctx) {
        // What was turned off in Windows stays off here too.
        let mut looked: HashMap<String, Allowed> = HashMap::new();
        let mut allowed = |i: &NotifItem| *looked.entry(i.aumid.clone()).or_insert_with(|| windows_settings::for_app(&i.aumid));
        let kept: Vec<NotifItem> = items.iter().filter(|i| allowed(i) != Allowed::Nothing).cloned().collect();
        let without = ctx.cfg.notifications.without_banners;
        let banners: HashSet<u32> = kept.iter().filter(|i| windows_settings::pops(allowed(i), without)).map(|i| i.id).collect();
        let items = &kept[..];
        let known: HashSet<u32> = self.store.items.iter().map(|i| i.id).collect();
        let mut fresh = new_popups(&known, items, &ctx.cfg.notifications.muted_apps, self.primed, &|i| banners.contains(&i.id));
        // Oldest first, so that they pop up in the order they came.
        fresh.sort_by_key(|i| (i.at_ms, i.id));
        // Unread also without a banner: the count is of what wasn't seen.
        if !self.is_open {
            let new = new_popups(&known, items, &ctx.cfg.notifications.muted_apps, self.primed, &|_| true);
            self.unread.extend(new.iter().map(|i| i.id));
        }
        // Asked for now: some apps delete the file soon after.
        for i in items {
            if let Some(pic) = &i.toast.picture {
                crate::ui::app_icons::get(&format!("{}{}", crate::ui::app_icons::PICTURE, pic.src));
            }
        }
        if ctx.cfg.popups.notifications {
            self.popups.extend(fresh.iter().map(|i| PopupKind::Notification { app: i.app.clone(), title: i.title.clone(), body: i.body.clone(), aumid: i.aumid.clone(), id: i.id, toast: i.toast.clone() }));
        }
        // Once, however many came together.
        if ctx.cfg.notifications.sound {
            let ids: Vec<u32> = fresh.iter().filter(|i| windows_settings::sounds_for_app(&i.aumid)).map(|i| i.id).collect();
            if !ids.is_empty() {
                super::sound::play_for(ids);
            }
        }
        let mut ids: HashSet<u32> = items.iter().map(|i| i.id).collect();
        // An app may take its notification away at once: it stays until it
        // has been seen to go.
        ids.extend(self.store.items.iter().map(|i| i.id).filter(|id| controls::leaving(*id, 0).is_some()));
        self.store.sync(&ids);
        self.unread.retain(|id| ids.contains(id));
        controls::keep(|id| ids.contains(&id));
        for i in items {
            self.store.upsert(i.clone());
        }
        self.primed = true;
    }

    /// A button of the notification `id` was pressed: as in Windows, the
    /// notification goes with it, once it has shown that it was pressed.
    fn run_button(&mut self, id: u32, n: usize) {
        if controls::leaving(id, 0).is_some() {
            return;
        }
        let Some(item) = self.store.items.iter().find(|i| i.id == id) else { return };
        let Some(button) = item.toast.buttons.get(n) else { return };
        activate::perform(&item.aumid, &button.does, controls::chosen(id, &item.toast));
        controls::leave(id, n, tick_ms());
        self.unread.remove(&id);
    }

    fn draw_message(&self, p: &mut Painter, r: RectF, title: &str, sub: &str) {
        let theme = p.theme.clone();
        p.sign(r, GLYPH_BELL, theme.subtext, title, sub);
    }

    fn draw_head(&self, p: &mut Painter, r: RectF, count: usize, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let t = TextStyle { size: 13.0, weight: 600, color: theme.text, ..TextStyle::default() };
        let title = tr("Notifications");
        let tw = p.text_width(title, &t).ceil().min(r.w * 0.5);
        p.text(title, RectF { w: tw + 2.0, ..r }, &t);
        let c = TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() };
        p.text(&count.to_string(), RectF { x: r.x + (tw + 8.0).max(104.0), w: 40.0, ..r }, &c);
        if count == 0 {
            return;
        }
        let st = TextStyle { size: 11.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
        let label = tr("Clear all");
        let w = (p.text_width(label, &st).ceil() + 22.0).max(72.0);
        let b = RectF { x: r.x + r.w - w, w, ..r };
        let b = if self.confirm.asks(&NotifAction::DismissAll) {
            question(p, b, tr("Clear all?"))
        } else {
            p.button(b);
            p.text(label, b, &st);
            b
        };
        hits.push(HitRegion { rect: b, action: Action::Notif(NotifAction::DismissAll), drag: false });
        let s = RectF { x: b.x - 6.0 - SORT_W, w: SORT_W, ..r };
        p.button(s);
        let by = match self.sort {
            NotifSort::Date => GLYPH_BY_DATE,
            NotifSort::App => GLYPH_BY_APP,
        };
        p.icon(GLYPH_SORT, RectF { x: s.x + 5.0, w: 18.0, ..s }, 11.0, theme.subtext);
        p.icon(by, RectF { x: s.x + 23.0, w: 18.0, ..s }, 12.0, theme.text);
        hits.push(HitRegion { rect: s, action: Action::Notif(NotifAction::SwitchSort), drag: false });
    }

    fn draw_item(&self, p: &mut Painter, r: RectF, it: &NotifItem, now: i64, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.card(r, 8.0);
        hits.push(HitRegion { rect: r, action: Action::Notif(NotifAction::Open(it.id)), drag: false });
        // The app's own picture says who sent it (#24).
        let pic = RectF { x: r.x + 12.0, y: r.y + (ITEM_H - APP_ICON) / 2.0, w: APP_ICON, h: APP_ICON };
        let tile = RectF { x: r.x + 8.0, y: r.y + (ITEM_H - SENDER) / 2.0, w: SENDER, h: SENDER };
        if !it.toast.picture.as_ref().is_some_and(|from| controls::draw_sender(p, tile, &it.aumid, from)) {
            match crate::ui::app_icons::get(&it.aumid) {
                Some(bmp) => p.scaled_image(&bmp, pic),
                None => p.icon(GLYPH_NOTE, pic, 16.0, theme.subtext),
            }
        }
        let x = tile.x + tile.w + 8.0;
        let w = r.x + r.w - 94.0 - x;
        let title = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
        p.text(&it.title, RectF { x, y: r.y + 8.0, w, h: 18.0 }, &title);
        let body = TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() };
        let line = it.body.lines().next().unwrap_or("");
        p.text(line, RectF { x, y: r.y + 28.0, w, h: 18.0 }, &body);
        if it.toast.has_controls() {
            let row = RectF { x, y: r.y + ITEM_H - 2.0, w: r.x + r.w - 8.0 - x, h: controls::ROW_H };
            controls::draw(p, row, it.id, &it.toast, hits);
        }
        let dismiss = NotifAction::Dismiss(it.id);
        if self.confirm.asks(&dismiss) {
            let b = question(p, RectF { x: r.x + r.w - 88.0, y: r.y + 6.0, w: 82.0, h: 24.0 }, tr("Clear?"));
            hits.push(HitRegion { rect: b, action: Action::Notif(dismiss), drag: false });
            return;
        }
        let age = TextStyle { size: 11.0, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
        p.text(&relative_time(now, it.at_ms), RectF { x: r.x + r.w - 94.0, y: r.y + 8.0, w: 30.0, h: 18.0 }, &age);
        let mute = RectF { x: r.x + r.w - 58.0, y: r.y + 4.0, w: 26.0, h: 26.0 };
        p.icon(GLYPH_MUTE, mute, 11.0, theme.subtext);
        hits.push(HitRegion { rect: mute, action: Action::Notif(NotifAction::Mute(it.id)), drag: false });
        let close = RectF { x: r.x + r.w - 30.0, y: r.y + 4.0, w: 26.0, h: 26.0 };
        p.icon(GLYPH_CLOSE, close, 10.0, theme.subtext);
        hits.push(HitRegion { rect: close, action: Action::Notif(dismiss), drag: false });
    }

    /// The list in `at`; `list` is where it is seen.
    fn draw_list(&self, p: &mut Painter, list: RectF, at: RectF, groups: &[(Option<String>, Vec<&NotifItem>)], hits: &mut Vec<HitRegion>) {
        motion::show("notifications");
        let now = now_unix_ms();
        let theme = p.theme.clone();
        let mut y = at.y - self.scroll;
        for (app, items) in groups {
            if let Some(app) = app {
                let st = TextStyle { size: 11.5, weight: 600, color: theme.subtext, ..TextStyle::default() };
                p.text(app, RectF { x: at.x + 4.0, y, w: at.w - 8.0, h: GROUP_H }, &st);
                y += GROUP_H;
            }
            for it in items {
                let r = RectF { x: at.x, y, w: at.w, h: item_h(it) };
                // One whose button was pressed slides away, and the rows
                // under it move up.
                let gone = controls::leaving(it.id, motion::now()).map(|l| motion::ease(l.gone));
                // (also the ones out of view, so that scrolling to one doesn't bring it in)
                let r = motion::place("notifications", it.id.into(), (0.0, 0.0), r, (list.w, 0.0), motion::now());
                if r.y + r.h >= list.y && r.y <= list.y + list.h {
                    let from = hits.len();
                    self.draw_item(p, RectF { x: r.x + gone.unwrap_or(0.0) * list.w, ..r }, it, now, hits);
                    if gone.is_some() {
                        hits.truncate(from);
                    }
                }
                y += (r.h + GAP) * (1.0 - gone.unwrap_or(0.0));
            }
        }
    }
}

impl Panel for NotifPanel {
    fn id(&self) -> PanelId {
        PanelId::Notifications
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.is_open = true;
        self.sort = ctx.cfg.notifications.sort;
        self.unread.clear();
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.is_open = false;
        self.confirm.forget();
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        self.confirm.look();
        match self.access {
            Access::NoIdentity => {
                self.draw_message(p, RectF { h: area.h - 40.0, ..area }, tr("Notifications need your permission"), tr("Windows asks once; Ripple then restarts"));
                let accent = p.theme.accent;
                let st = TextStyle { size: 12.5, weight: 600, color: ink_on(accent), align: Align::Center, ..TextStyle::default() };
                let label = tr("Set up");
                let bw = (p.text_width(label, &st).ceil() + 28.0).max(92.0);
                let b = RectF { x: area.x + (area.w - bw) / 2.0, y: area.y + area.h / 2.0 + 24.0, w: bw, h: 30.0 };
                p.round_rect(b, CONTROL_RADIUS, accent);
                p.text(label, b, &st);
                hits.push(HitRegion { rect: b, action: Action::Notif(NotifAction::SetUp), drag: false });
                return;
            }
            Access::SettingUp => {
                return self.draw_message(p, area, tr("Setting up"), tr("Say Yes when Windows asks"));
            }
            Access::Denied => {
                return self.draw_message(p, area, tr("Notification access is off"), tr("Allow it in Windows Settings › Privacy & security › Notifications"));
            }
            Access::Waiting | Access::Allowed => {}
        }
        let groups = self.store.listed(self.sort);
        self.draw_head(p, RectF { h: HEAD_H, ..area }, self.store.items.len(), hits);
        let list = RectF { y: area.y + HEAD_H + 8.0, h: area.h - HEAD_H - 8.0, ..area };
        if groups.is_empty() {
            motion::show("notifications");
            return self.draw_message(p, list, tr("You're all caught up"), tr("New notifications from your apps show up here"));
        }
        motion::show("notifications");
        self.scroll = self.scroll.clamp(0.0, (list_height(&groups) - list.h).max(0.0));
        // Sorted another way, the list comes down from above.
        let (new, old) = motion::drop_in("notif-list", self.sort as i64, list, motion::now());
        p.push_clip(list);
        if let Some((was, at)) = old {
            let shown = self.sort;
            self.sort = if was == NotifSort::App as i64 { NotifSort::App } else { NotifSort::Date };
            let groups = self.store.listed(self.sort);
            self.draw_list(p, list, at, &groups, &mut Vec::new());
            self.sort = shown;
        }
        let from = hits.len();
        self.draw_list(p, list, new, &groups, hits);
        p.pop_clip();
        // What is scrolled out of view takes no click: the buttons above get it.
        clip_hits(hits, from, list);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Notif(a) = a else { return false };
        if let NotifAction::Press(id, ctl) = *a {
            self.confirm.forget();
            match ctl {
                Ctl::Button(n) => self.run_button(id, n.into()),
                _ => controls::press(id, ctl),
            }
            return true;
        }
        if let NotifAction::Gone(id) = *a {
            controls::forget(id);
            self.store.remove(id);
            if let Some(l) = &self.listener {
                l.dismiss(id);
            }
            return true;
        }
        if let NotifAction::Seen(id) = *a {
            self.unread.remove(&id);
            return true;
        }
        match a {
            NotifAction::Dismiss(_) | NotifAction::DismissAll if !self.confirm.click(*a) => return true,
            _ => self.confirm.forget(),
        }
        match *a {
            NotifAction::Open(id) => {
                if let Some(i) = self.store.items.iter().find(|i| i.id == id) {
                    if !i.aumid.is_empty() {
                        activate::perform(&i.aumid, &i.toast.click, controls::chosen(id, &i.toast));
                    }
                }
            }
            NotifAction::Dismiss(id) => {
                // Taken away once it has slid out (`Gone`).
                self.unread.remove(&id);
                controls::sweep(id, 0, tick_ms());
            }
            NotifAction::Mute(id) => {
                let Some(app) = self.store.items.iter().find(|i| i.id == id).map(|i| i.app.clone()) else { return false };
                let list = muted_with(&ctx.cfg.notifications.muted_apps, &app);
                if let Err(e) = crate::settings::edit::save_key("notifications", "muted_apps", &crate::settings::edit::toml_array(&list)) {
                    crate::log::debug(&format!("mute failed: {e}"));
                }
            }
            NotifAction::SwitchSort => {
                self.sort = self.sort.other();
                self.scroll = 0.0;
                if let Err(e) = crate::settings::edit::save_key("notifications", "sort", &crate::settings::edit::toml_string(self.sort.name())) {
                    crate::log::debug(&format!("notification sort not saved: {e}"));
                }
            }
            NotifAction::SetUp => {
                self.access = Access::SettingUp;
                let tx = ctx.tx.clone();
                crate::net::spawn("identity", move || {
                    let exe = std::env::current_exe().unwrap_or_default();
                    tx.send(AppEvent::Identity(identity::register(exe.parent().unwrap_or(&exe), true)));
                });
            }
            NotifAction::Press(..) | NotifAction::Seen(_) | NotifAction::Gone(_) => {}
            NotifAction::DismissAll => {
                self.unread.clear();
                let now = tick_ms();
                let listed = self.store.listed(self.sort);
                for (place, i) in listed.iter().flat_map(|(_, items)| items).enumerate() {
                    controls::sweep(i.id, place, now);
                }
                if let Some(l) = &self.listener {
                    l.dismiss_all();
                }
            }
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::NotificationAccess(ok) => {
                self.access = if *ok { Access::Allowed } else { Access::Denied };
                true
            }
            AppEvent::Identity(how) if *how != Outcome::Done => {
                self.access = Access::NoIdentity;
                true
            }
            AppEvent::Notifications(items) if ctx.cfg.notifications.enabled => {
                self.access = Access::Allowed;
                self.take_list(items, ctx);
                true
            }
            _ => false,
        }
    }

    /// Only until the question is gone.
    fn tick_ms(&self) -> Option<u32> {
        self.confirm.asking().then_some(ASKING_MS)
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.scroll -= delta as f32 / 120.0 * WHEEL_STEP;
        true
    }

    fn on_visibility(&mut self, visible: bool) {
        if let Some(l) = &self.listener {
            l.set_active(visible);
        }
    }

    fn take_popups(&mut self) -> Vec<PopupKind> {
        std::mem::take(&mut self.popups)
    }

    fn strip_indicator(&self) -> Option<StripIndicator> {
        (!self.unread.is_empty()).then_some(StripIndicator { glyph: GLYPH_DOT, color: DANGER })
    }

    fn badge(&self) -> usize {
        self.unread.len()
    }

    fn popup_wanted(&self, k: &PopupKind) -> bool {
        match k {
            PopupKind::Notification { id, .. } => self.unread.contains(id),
            _ => true,
        }
    }
}

/// Cuts the hit regions from `from` on to what of them is inside `view`.
fn clip_hits(hits: &mut Vec<HitRegion>, from: usize, view: RectF) {
    let rest = hits.split_off(from);
    hits.extend(rest.into_iter().filter_map(|mut h| {
        let top = h.rect.y.max(view.y);
        let bottom = (h.rect.y + h.rect.h).min(view.y + view.h);
        h.rect = RectF { y: top, h: bottom - top, ..h.rect };
        (bottom > top).then_some(h)
    }));
}

fn now_unix_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: u32, app: &str) -> NotifItem {
        NotifItem { id, aumid: String::new(), app: app.into(), title: "t".into(), body: String::new(), at_ms: id as i64, toast: Toast::default() }
    }

    #[test]
    fn nothing_pops_up_for_the_first_list() {
        let items = [n(1, "Mail")];
        assert!(new_popups(&HashSet::new(), &items, &[], false, &|_| true).is_empty());
    }

    #[test]
    fn only_new_unmuted_items_pop_up() {
        let items = [n(1, "Mail"), n(2, "Mail"), n(3, "Spam")];
        let got = new_popups(&HashSet::from([1]), &items, &["spam".to_string()], true, &|_| true);
        assert_eq!(got.iter().map(|i| i.id).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn apps_without_banners_in_windows_do_not_pop_up() {
        let items = [n(1, "Mail"), n(2, "Chat")];
        let got = new_popups(&HashSet::new(), &items, &[], true, &|i: &NotifItem| i.app != "Chat");
        assert_eq!(got.iter().map(|i| i.id).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn a_row_scrolled_under_the_buttons_above_leaves_them_their_click() {
        let hit = |y| HitRegion { rect: RectF { x: 0.0, y, w: 100.0, h: 50.0 }, action: Action::Notif(NotifAction::Open(1)), drag: false };
        let mut hits = vec![hit(0.0), hit(-40.0), hit(10.0), hit(120.0)];
        clip_hits(&mut hits, 1, RectF { x: 0.0, y: 32.0, w: 100.0, h: 80.0 });
        assert_eq!(hits.iter().map(|h| (h.rect.y, h.rect.h)).collect::<Vec<_>>(), [(0.0, 50.0), (32.0, 28.0)]);
    }

    #[test]
    fn list_height_counts_headers_and_rows() {
        let (a, b) = (n(1, "A"), n(2, "A"));
        let g = vec![(Some("A".to_string()), vec![&a, &b])];
        assert_eq!(list_height(&g), GROUP_H + 2.0 * (ITEM_H + GAP));
        assert_eq!(list_height(&[(None, vec![&a, &b])]), 2.0 * (ITEM_H + GAP));
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_notification_buttons() {
        use crate::notifications::toast::{Button, Choice, Picture};
        use crate::ui::painter::shot;
        let (tx, _rx) = crate::events::EventSender::new(Default::default());
        let mut panel = NotifPanel::new(&tx);
        panel.access = Access::Allowed;
        let button = |label: &str| Button { label: label.into(), does: Does::Dismiss };
        let options = vec![("1".to_string(), "5 minutes".to_string()), ("2".into(), "1 hour".into())];
        let toast = Toast {
            click: Does::Open,
            picture: Some(Picture { src: "face".into(), round: true }),
            choices: vec![Choice { id: "when".into(), title: "Remind me".into(), options, default: 0 }],
            buttons: vec![button("Mark as read"), button("Delete")],
        };
        let now = now_unix_ms();
        let mail = NotifItem { aumid: "mail".into(), title: "Anna Martin".into(), body: "Shall we take the one about the lighthouse next?".into(), at_ms: now - 60_000, toast: toast.clone(), ..n(1, "Mail") };
        let other = NotifItem { aumid: "cal".into(), title: "Dentist".into(), body: "Tomorrow at 10:15".into(), at_ms: now - 600_000, ..n(2, "Calendar") };
        panel.store.items = vec![mail.clone(), other];
        let pictures = |p: &mut Painter| {
            crate::ui::app_icons::put(&format!("{}face", crate::ui::app_icons::PICTURE), shot::landscape(p, 96, 96, 2));
            crate::ui::app_icons::put("mail", shot::app_icon(p, 64, '\u{E715}', crate::config::Rgba(0x2B, 0x7C, 0xD3, 0xFF)));
            crate::ui::app_icons::put("cal", shot::app_icon(p, 64, '\u{E787}', crate::config::Rgba(0xC2, 0x40, 0x40, 0xFF)));
        };
        shot::take("tab-buttons", 560, 300, |p| {
            pictures(p);
            let full = RectF { x: 0.0, y: 0.0, w: 560.0, h: 300.0 };
            let tabs = [PanelId::Music, PanelId::Notifications, PanelId::Clock];
            let area = crate::ui::tabs::draw_tabs(p, full, &tabs, PanelId::Music, None, false, &[(PanelId::Notifications, 3)], &mut Vec::new());
            panel.draw(p, area, &mut Vec::new());
        });
        let popup = PopupKind::Notification { app: "Mail".into(), title: mail.title, body: mail.body, aumid: "mail".into(), id: 1, toast };
        shot::take("popup-buttons", 380, 96, |p| {
            pictures(p);
            crate::popups::draw(p, RectF { x: 0.0, y: 0.0, w: 380.0, h: 96.0 }, &popup, &mut Vec::new());
        });
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_notification_pressed() {
        use crate::notifications::toast::Button;
        use crate::ui::painter::shot;
        let button = |label: &str| Button { label: label.into(), does: Does::Dismiss };
        let toast = Toast { buttons: vec![button("Mark as read"), button("Delete")], ..Toast::default() };
        for (name, id, ago) in [("pressed", 71_001, 100), ("pressed-leaving", 71_002, 650)] {
            controls::leave(id, 0, tick_ms() - ago);
            let popup = PopupKind::Notification { app: "Mail".into(), title: "Anna Martin".into(), body: "Lunch?".into(), aumid: String::new(), id, toast: toast.clone() };
            shot::take(name, 380, 96, |p| crate::popups::draw(p, RectF { x: 0.0, y: 0.0, w: 380.0, h: 96.0 }, &popup, &mut Vec::new()));
            controls::forget(id);
        }
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_notifications() {
        let (tx, _rx) = crate::events::EventSender::new(Default::default());
        let mut panel = NotifPanel::new(&tx);
        panel.access = Access::Allowed;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
        let item = |id, app: &str, title: &str, body: &str| NotifItem { title: title.into(), body: body.into(), at_ms: now - id as i64 * 240_000, ..n(id, app) };
        panel.store.items = vec![
            item(1, "Mail", "Your tickets for Saturday", "Two seats, row F. Doors open at 19:30."),
            item(2, "Mail", "Book club", "Shall we take the one about the lighthouse next?"),
            item(3, "Calendar", "Dentist", "Tomorrow at 10:15"),
        ];
        crate::ui::painter::shot::tab(PanelId::Notifications, |p, area, hits| panel.draw(p, area, hits));
    }
}
