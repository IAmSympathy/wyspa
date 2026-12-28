//! The Music tab while nothing plays: what played last, and the music apps
//! on this PC to start something in.

use crate::i18n::{tr, trf};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;

use crate::layout::RectF;
use crate::music::panel::{app_name, draw_cover};
use crate::render::device::RenderDevice;
use crate::taskbar::icons::{opens, shell_icon};
use crate::taskbar::pins;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Painter, TextStyle};


const PILL_H: f32 = 32.0;
const PILL_PAD: f32 = 8.0;
const PILL_ICON: f32 = 16.0;
const PILL_GAP: f32 = 6.0;
const PILLS: usize = 3;
const ICON_PX: i32 = 32;
const GLYPH_APP: char = '\u{E8D6}';

/// Music apps, by the names Windows gives them.
const APPS: [(&str, &str); 4] = [
    ("Spotify", r"shell:AppsFolder\SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"),
    ("Spotify", r"shell:AppsFolder\Spotify"),
    ("Apple Music", r"shell:AppsFolder\AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"),
    ("Media Player", r"shell:AppsFolder\Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"),
];
const APPS_FOLDER: &str = "shell:AppsFolder\\";

/// Somewhere to start something.
pub struct Place {
    name: Option<String>,
    pub target: String,
    icon: Option<ID2D1Bitmap1>,
}

/// What the followed player's button opens: its Applications folder entry,
/// or a pinned shortcut for the same program. A player named only by its exe
/// (ytm-rs.exe) has no entry there; its pin does.
fn player_target(player: &str, pinned: &[String], there: impl Fn(&str) -> bool) -> Option<String> {
    if player.is_empty() {
        return None;
    }
    let app = format!("{APPS_FOLDER}{player}");
    if there(&app) {
        return Some(app);
    }
    if there(player) {
        return Some(player.to_string());
    }
    pinned.iter().find(|e| same_program(e, player) && there(e)).cloned()
}

/// Whether a pin opens the program `player` names, by app id or exe name.
fn same_program(entry: &str, player: &str) -> bool {
    let k = pins::keys_for(entry);
    let name = |p: &str| std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().to_lowercase());
    k.aumid.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(player))
        || match (k.exe.as_deref().and_then(name), name(player)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
}

/// What to offer: the player the island follows, then the music apps on this
/// PC. No websites: this tab opens no browser.
fn choose(there: impl Fn(&str) -> bool, player: &str, pinned: &[String]) -> Vec<(String, String)> {
    let followed = player_target(player, pinned, &there).map(|t| (app_name(player), t));
    let mut out: Vec<(String, String)> = Vec::new();
    for (name, target) in followed.into_iter().chain(APPS.into_iter().filter(|(_, t)| there(t)).map(|(n, t)| (n.to_string(), t.to_string()))) {
        // (Spotify has two names with Windows)
        if !out.iter().any(|(n, _)| *n == name) {
            out.push((name, target));
        }
    }
    out.truncate(PILLS);
    out
}

pub fn places(dev: &RenderDevice, player: &str, pinned: &[String], icons_only: bool) -> Vec<Place> {
    choose(opens, player, pinned)
        .into_iter()
        .map(|(name, target)| Place {
            icon: shell_icon(dev, &target, ICON_PX).ok(),
            name: (!icons_only).then_some(name),
            target,
        })
        .collect()
}

/// What played last, until the app is closed.
#[derive(Clone)]
pub struct Last {
    pub title: String,
    pub artist: String,
    pub art: Option<ID2D1Bitmap1>,
}

fn second_line(last: Option<&Last>) -> String {
    match last {
        Some(l) if !l.title.is_empty() && !l.artist.is_empty() => trf("Last: {} · {}", &[&l.title, &l.artist]),
        Some(l) if !l.title.is_empty() => trf("Last: {}", &[&l.title]),
        _ => tr("Whatever you start shows up here").into(),
    }
}

fn draw_pills(p: &mut Painter, r: RectF, places: &[Place], hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    let st = TextStyle { size: 12.0, weight: 600, color: theme.text, ..TextStyle::default() };
    let mut x = r.x;
    for (i, place) in places.iter().enumerate() {
        let label = place.name.as_deref().map(|n| (n, p.text_width(n, &st).ceil() + 1.0));
        let pill = RectF { x, y: r.y, w: PILL_PAD * 2.0 + PILL_ICON + label.map_or(0.0, |(_, w)| w + 7.0), h: PILL_H };
        if pill.x + pill.w > r.x + r.w {
            break;
        }
        p.button(pill);
        let icon = RectF { x: x + PILL_PAD, y: r.y + (PILL_H - PILL_ICON) / 2.0, w: PILL_ICON, h: PILL_ICON };
        match &place.icon {
            Some(bmp) => p.scaled_image(bmp, icon),
            None => p.icon(GLYPH_APP, icon, 13.0, theme.subtext),
        }
        if let Some((name, w)) = label {
            p.text(name, RectF { x: icon.x + PILL_ICON + 7.0, w, ..pill }, &st);
        }
        hits.push(HitRegion { rect: pill, action: Action::Listen(i), drag: false });
        x += pill.w + PILL_GAP;
    }
}

pub fn draw(p: &mut Painter, area: RectF, last: Option<&Last>, places: &[Place], hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    let cover = RectF { w: area.h, ..area };
    draw_cover(p, cover, last.and_then(|l| l.art.as_ref()));
    let x = cover.x + cover.w + 20.0;
    let cy = area.y + area.h / 2.0;
    let text = RectF { x, y: cy, w: area.x + area.w - x, h: 0.0 };
    let title = TextStyle { size: 18.0, weight: 600, color: theme.text, ..TextStyle::default() };
    p.text(tr("Nothing playing"), RectF { y: cy - 50.0, h: 26.0, ..text }, &title);
    let sub = TextStyle { size: 12.5, color: theme.subtext, ..TextStyle::default() };
    p.text(&second_line(last), RectF { y: cy - 22.0, h: 18.0, ..text }, &sub);
    draw_pills(p, RectF { y: cy + 12.0, h: PILL_H, ..text }, places, hits);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_music_apps_are_offered_and_the_followed_one_comes_first() {
        let names = |there: fn(&str) -> bool, player: &str| choose(there, player, &[]).into_iter().map(|p| p.0).collect::<Vec<_>>();
        assert_eq!(names(|_| true, ""), ["Spotify", "Apple Music", "Media Player"]);
        assert_eq!(names(|_| true, "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), ["Media Player", "Spotify", "Apple Music"]);
        assert!(names(|_| false, "").is_empty(), "no website instead");
    }

    #[test]
    fn a_player_named_by_its_exe_is_found_through_its_pin() {
        let exe = r"C:\Apps\ytm-rs\ytm-rs.exe".to_string();
        let found = choose(|t| t == exe, "ytm-rs.exe", &[exe.clone()]);
        assert_eq!(found, [("Ytm-rs".to_string(), exe.clone())]);
        assert!(choose(|t| t == exe, "ytm-rs.exe", &[]).is_empty());
    }

    #[test]
    fn every_place_can_be_clicked() {
        let places: Vec<Place> = choose(|_| true, "", &[]).into_iter().map(|(name, target)| Place { name: Some(name), target, icon: None }).collect();
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("music-empty", 528, 202, |p| draw(p, RectF { x: 0.0, y: 0.0, w: 528.0, h: 198.0 }, None, &places, &mut hits));
        assert_eq!(hits.iter().map(|h| h.action.clone()).collect::<Vec<_>>(), [Action::Listen(0), Action::Listen(1), Action::Listen(2)]);
    }

    #[test]
    fn says_what_played_last() {
        let last = |title: &str, artist: &str| Last { title: title.into(), artist: artist.into(), art: None };
        assert_eq!(second_line(Some(&last("Song", "Band"))), "Last: Song · Band");
        assert_eq!(second_line(Some(&last("Video", ""))), "Last: Video");
        assert_eq!(second_line(None), "Whatever you start shows up here");
    }

}
