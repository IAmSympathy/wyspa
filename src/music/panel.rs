//! The music panel: art, title, artist, seek bar and transport buttons, plus
//! the closed island's live activity (art + equaliser) while playing.

use crate::render::verses::{LARGE, LEAD_MS, Lyrics, Verse, row_h, style, sung_ms};
use crate::i18n::tr;
use std::collections::VecDeque;
use std::sync::Arc;

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::SystemInformation::GetTickCount64;

use super::lyrics::{DURATION_SLACK_MS, LyricLine, TrackQuery, current_line, fetch};
use super::mozilla;
use super::session::MusicService;
use super::timeline::{estimate_position, steady_position};
use super::sites::{self, Sites};
use super::{MediaSnapshot, MusicAction, empty};
use crate::config::{MusicCfg, MusicShow, Rgba};
use crate::controls::audio::{AppVolume, Audio};
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Live, Panel, PanelId};
use crate::render::image::decode_art;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

/// Rustyfiles' own corner of a card and of a button.
const RADIUS: f32 = 8.0;
const BUTTON_RADIUS: f32 = 8.0;
/// Decoded art size (px); big enough for the panel at 200 % scaling.
const ART_DECODE_PX: u32 = 420;
const GLYPH_PLAY: char = '\u{F5B0}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_PREV: char = '\u{E892}';
const GLYPH_NEXT: char = '\u{E893}';
const GLYPH_MUSIC: char = '\u{E8D6}';

/// Redraw interval while a button press fades (~30 fps), and while the time goes on.
const FRAME_MS: u32 = 33;
const MOVING_MS: u32 = 250;
/// How long a pressed button's glow takes to fade.
const PRESS_MS: u64 = 260;
/// Between the cover and what is beside it.
const COVER_GAP: f32 = 20.0;
/// The row of buttons, and one of them.
const BUTTONS_H: f32 = 36.0;
const BUTTON_W: f32 = 40.0;
const PLAY_W: f32 = 48.0;
const BUTTON_GAP: f32 = 0.0;
/// Beside the cover at least: the buttons and a volume bar that can still be used.
const SIDE_MIN: f32 = 260.0;
/// Under the title: the artist, the quiet line, and the lyrics or the note that there are none.
const ARTIST: (f32, f32) = (27.0, 20.0);
const QUIET: (f32, f32) = (47.0, 18.0);
const LYRICS_Y: f32 = 69.0;
const NOTE_Y: f32 = 74.0;
const NOTE_H: f32 = 18.0;
/// From the seek bar's top to the buttons, with the times between them: at best, and where there is little room.
const BAR_ABOVE: f32 = 42.0;
const BAR_ABOVE_MIN: f32 = 30.0;
/// The seek bar's thumb stands out of it by this, and stays this far from the text.
const BAR_CLEAR: f32 = 6.0;
const NO_LYRICS: &str = k!("No lyrics for this track");

/// The note shown in place of lyrics once a lookup found none.
fn lyric_note(on: bool, lines: Option<&Vec<LyricLine>>) -> Option<&'static str> {
    (on && lines.is_some_and(|l| l.is_empty())).then_some(NO_LYRICS)
}

/// How often the open panel must redraw: a few times a second while the time
/// goes on, every frame while a press glow fades, otherwise never.
fn frame_interval(moving: bool, press_age_ms: Option<u64>) -> Option<u32> {
    let fading = press_age_ms.is_some_and(|a| a <= PRESS_MS);
    if fading { Some(FRAME_MS) } else { moving.then_some(MOVING_MS) }
}

/// The pressed button's glow strength, 1 at the press down to nothing.
fn press_glow(age_ms: u64) -> Option<f32> {
    (age_ms < PRESS_MS).then(|| 1.0 - age_ms as f32 / PRESS_MS as f32)
}

/// Optimistic local change after a button press, so the panel reacts
/// before the app reports back; the next snapshot replaces it.
fn local_update(s: &mut MediaSnapshot, a: MusicAction, now: u64) {
    match a {
        MusicAction::PlayPause => {
            s.position_ms = estimate_position(s, now);
            s.updated_at_ms = now;
            s.playing = !s.playing;
        }
        MusicAction::Seek(f) => {
            s.position_ms = (f.clamp(0.0, 1.0) as f64 * s.duration_ms as f64) as u64;
            s.updated_at_ms = now;
        }
        MusicAction::Next | MusicAction::Prev => {
            s.position_ms = 0;
            s.updated_at_ms = now;
        }
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// Where the cover goes, and what is beside it: the cover is as tall as the tab, but leaves room for the rest in a tall and narrow one.
pub(super) fn boxes(area: RectF) -> (RectF, RectF) {
    let size = area.h.min(area.w - COVER_GAP - SIDE_MIN).max(0.0);
    let cover = RectF { y: area.y + (area.h - size) / 2.0, w: size, h: size, ..area };
    let x = cover.x + cover.w + COVER_GAP;
    (cover, RectF { x, w: area.x + area.w - x, ..area })
}

/// What fits between the title and the buttons of a tab `h` tall, from the side's top: nothing lies over something else.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rows {
    /// The album and the player.
    quiet: bool,
    /// Where the lyrics (or the note) begin, when there is room for them.
    words: Option<f32>,
    /// The seek bar's top.
    bar: f32,
}

/// `quiet`: there is something to say on that line; `words`: where the lyrics or the note go at best, and how tall they are.
fn rows(h: f32, quiet: bool, words: Option<(f32, f32)>) -> Rows {
    let buttons = h - BUTTONS_H;
    let room = buttons - BAR_ABOVE_MIN - BAR_CLEAR;
    let artist = ARTIST.0 + ARTIST.1;
    // The lyrics go up into the quiet line's place before they go away.
    let words = words.and_then(|(y, tall)| [(y, quiet), (y - QUIET.1, false)].into_iter().find(|(y, _)| y + tall <= room).map(|(y, q)| (y, y + tall, q)));
    let (quiet, end) = match words {
        Some((_, end, quiet)) => (quiet, end),
        None if quiet && QUIET.0 + QUIET.1 <= room => (true, QUIET.0 + QUIET.1),
        None => (false, artist),
    };
    let bar = (buttons - BAR_ABOVE).max((end + BAR_CLEAR).min(buttons - BAR_ABOVE_MIN));
    Rows { quiet, words: words.map(|(y, ..)| y), bar }
}

/// The buttons from the left: back, play or pause (wider), on.
fn button_boxes(r: RectF) -> [(MusicAction, RectF); 3] {
    let play = r.x + BUTTON_W + BUTTON_GAP;
    let next = play + PLAY_W + BUTTON_GAP;
    [(MusicAction::Prev, RectF { w: BUTTON_W, ..r }), (MusicAction::PlayPause, RectF { x: play, w: PLAY_W, ..r }), (MusicAction::Next, RectF { x: next, w: BUTTON_W, ..r })]
}

/// One of the well-known web browsers (`sites::is_browser` knows all of them).
pub(super) fn is_browser(app_id: &str) -> bool {
    ["Chrome", "Edge", "Opera", "Brave", "Vivaldi", "Firefox"].contains(&app_name(app_id).as_str())
}

/// The quiet line under the artist: the album and the player, never a browser, whose name says nothing about the song.
fn detail(s: &MediaSnapshot) -> String {
    let app = if sites::is_browser(&s.app_id) { String::new() } else { app_name(&s.app_id) };
    [s.album.clone(), app].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("  ·  ")
}

/// The cover on a card, with the hairline rustyfiles draws around pictures.
pub(super) fn draw_cover(p: &mut Painter, r: RectF, art: Option<&ID2D1Bitmap1>) {
    let theme = p.theme.clone();
    match art {
        Some(bmp) => p.image(bmp, r, RADIUS),
        None => {
            p.round_rect(r, RADIUS, faint(theme.text, 0x0F));
            p.icon(GLYPH_MUSIC, r, 44.0, theme.subtext);
        }
    }
    p.round_rect_stroke(r, RADIUS, 1.0, faint(theme.text, 0x20));
}

fn draw_buttons(p: &mut Painter, r: RectF, playing: bool, glow: Option<(MusicAction, f32)>, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    let boxes = button_boxes(r);
    // One flat field: the play button in the middle, the others quieter at its ends.
    p.well(RectF { w: boxes[2].1.x + boxes[2].1.w - r.x, ..r }, BUTTON_RADIUS);
    for (a, b) in boxes {
        if let Some((_, k)) = glow.filter(|(g, _)| *g == a) {
            p.round_rect(b, BUTTON_RADIUS, faint(theme.text, (k * 60.0) as u8));
        }
        let (glyph, size, color) = match a {
            MusicAction::Prev => (GLYPH_PREV, 13.0, faint(theme.text, 0xB0)),
            MusicAction::Next => (GLYPH_NEXT, 13.0, faint(theme.text, 0xB0)),
            _ => (if playing { GLYPH_PAUSE } else { GLYPH_PLAY }, 17.0, theme.text),
        };
        p.icon(glyph, b, size, color);
        hits.push(HitRegion { rect: b, action: Action::Music(a), drag: false });
    }
}

/// The volume goes up or down by this with every notch of the wheel.
const WHEEL_STEP: f32 = 0.02;
const NOTCH: i32 = 120;

/// The level after `notches` of the wheel (positive: louder), in whole percent.
fn turned(level: f32, notches: i32) -> f32 {
    (((level + notches as f32 * WHEEL_STEP) * 100.0).round() / 100.0).clamp(0.0, 1.0)
}

/// Lyrics kept for this many recent tracks.
const LYRICS_CACHE: usize = 20;

type TrackKey = (String, String);

/// What is left, counted in whole seconds: it changes together with the time
/// that has passed, not a moment later.
fn left_ms(duration: u64, shown: u64) -> u64 {
    (duration / 1000).saturating_sub(shown / 1000) * 1000
}

pub fn fmt_time(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// A short name for the app behind a media session (its AppUserModelID).
pub fn app_name(app_id: &str) -> String {
    let lower = app_id.to_ascii_lowercase();
    let known = [
        ("spotify", "Spotify"),
        ("chrome", "Chrome"),
        ("msedge", "Edge"),
        ("opera", "Opera"),
        ("brave", "Brave"),
        ("vivaldi", "Vivaldi"),
        ("308046b0af4a39cb", "Firefox"),
        ("firefox", "Firefox"),
        ("zunemusic", "Media Player"),
        ("applemusic", "Apple Music"),
        ("youtube", "YouTube"),
    ];
    if let Some((_, name)) = known.iter().find(|(k, _)| lower.contains(k)) {
        return (*name).to_string();
    }
    if mozilla::is_hash(app_id) {
        return mozilla::name(app_id).unwrap_or_else(|| "Firefox".into());
    }
    let last = app_id.rsplit(['!', '\\', '/']).next().unwrap_or(app_id);
    let stem = last.strip_suffix(".exe").or_else(|| last.strip_suffix(".EXE")).unwrap_or(last);
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c.flat_map(|ch| ch.to_lowercase())).collect(),
        None => String::new(),
    }
}

/// The audio row of the player behind a media session, matched by program
/// name: the session's AppUserModelID names it ("Spotify.exe", "Chrome",
/// "SpotifyAB.SpotifyMusic_...!Spotify"; Firefox and its kin by a hash of their
/// folder), while a row's key is its exe path.
/// None when nothing matches, and the caller keeps the master volume.
fn player_row<'a>(apps: &'a [AppVolume], app_id: &str) -> Option<&'a AppVolume> {
    if mozilla::is_hash(app_id) {
        return mozilla::find(apps, app_id, |a| &a.key);
    }
    apps.iter().find(|a| super::ears::plays_as(a.key.rsplit(['\\', '/']).next().unwrap_or(&a.key), app_id))
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

pub struct MusicPanel {
    svc: MusicService,
    snap: Option<MediaSnapshot>,
    art_src: Option<Arc<Vec<u8>>>,
    art: Option<ID2D1Bitmap1>,
    art_accent: Option<Rgba>,
    /// The colour of the closed island's bars: rustyfiles' accent, or the cover's where the user asked for it.
    bars: Option<Rgba>,
    cover_colour: bool,
    /// What the closed island shows, and where a browser's music comes from.
    cfg: MusicCfg,
    sites: Sites,
    /// Seek fraction while the user drags the bar.
    drag: Option<f32>,
    lyrics_on: bool,
    /// Recent tracks' lyrics (empty = looked up, none found).
    lyrics: VecDeque<Found>,
    lyrics_pending: Option<(TrackKey, u64)>,
    /// Nobody could say what a song's lyrics are: it is asked about again after this.
    lyrics_rest: Option<(TrackKey, u64)>,
    /// What the panel shows of them, as it was last drawn.
    sung: Option<Lyrics>,
    /// The last button pressed and when, for its fading glow.
    pressed: Option<(MusicAction, u64)>,
    /// The position last shown, for the track it belongs to.
    shown_pos: Option<(TrackKey, u64)>,
    /// The volume row's level and mute: the player's own when its audio
    /// session is found (`volume_key` is then its exe path), else the
    /// speakers' master volume.
    audio: Option<Audio>,
    volume: Option<(f32, bool)>,
    volume_key: Option<String>,
    /// The player that was read for, and when.
    volume_of: Option<(String, bool)>,
    volume_at: u64,
    /// Where the volume was last drawn, whether the pointer is there, and what the wheel turned there short of a notch.
    volume_box: RectF,
    over_volume: bool,
    turn: i32,
    /// For while nothing plays.
    last: Option<empty::Last>,
    places: Vec<empty::Place>,
}

impl MusicPanel {
    pub fn new(tx: EventSender) -> Self {
        MusicPanel {
            svc: MusicService::start(tx.clone()),
            snap: None,
            art_src: None,
            art: None,
            art_accent: None,
            bars: None,
            cover_colour: false,
            cfg: MusicCfg::default(),
            sites: Sites::new(tx),
            drag: None,
            lyrics_on: false,
            lyrics: VecDeque::new(),
            lyrics_pending: None,
            lyrics_rest: None,
            sung: None,
            pressed: None,
            shown_pos: None,
            audio: None,
            volume: None,
            volume_key: None,
            volume_of: None,
            volume_at: 0,
            volume_box: RectF::default(),
            over_volume: false,
            turn: 0,
            last: None,
            places: Vec::new(),
        }
    }

    /// Re-reads the default speaker (it may have changed) and the volume
    /// row: the followed player's own level when its session is found, so
    /// the slider moves that player and not everything; else the master.
    fn refresh_volume(&mut self) {
        self.audio = Audio::new().ok();
        self.volume_key = None;
        self.volume = self.audio.as_ref().and_then(Audio::volume);
        let row = match (&self.audio, &self.snap) {
            (Some(audio), Some(snap)) => player_row(&audio.apps(), &snap.app_id).map(|r| (r.level, r.muted, r.key.clone())),
            _ => None,
        };
        if let Some((level, muted, key)) = row {
            self.volume = Some((level, muted));
            self.volume_key = Some(key);
        }
    }

    /// Sets the player's level, or the speakers' where it has none of its own.
    fn set_volume(&mut self, f: f32) {
        let f = f.clamp(0.0, 1.0);
        if let Some(a) = &self.audio {
            let done = match &self.volume_key {
                Some(key) => a.set_app_volume(key, f),
                None => a.set_volume(f),
            };
            if let Err(e) = done {
                log::debug(&format!("music volume: {e}"));
            }
        }
        if let Some(v) = &mut self.volume {
            v.0 = f;
            if f > 0.0 {
                v.1 = false;
            }
        }
    }

    /// The volume beside the buttons: a mute button and a bar.
    fn draw_volume(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let Some((level, muted)) = self.volume else { return };
        let theme = p.theme.clone();
        p.well(r, BUTTON_RADIUS);
        let icon = RectF { x: r.x + 2.0, w: 28.0, ..r };
        p.icon(crate::controls::panel::volume_glyph(level, muted), icon, 14.0, theme.subtext);
        hits.push(HitRegion { rect: icon, action: Action::ToggleMute, drag: false });
        const VALUE_W: f32 = 36.0;
        let value = RectF { x: r.x + r.w - VALUE_W - 8.0, w: VALUE_W, ..r };
        let st = TextStyle { size: 12.0, weight: 600, color: if muted { theme.subtext } else { theme.text }, align: Align::Right, ..TextStyle::default() };
        p.text(&format!("{}%", (level * 100.0).round()), value, &st);
        // (half the thumb hangs over at both ends)
        let x = icon.x + icon.w + 12.0;
        let bar = RectF { x, y: r.y + r.h / 2.0 - 7.0, w: value.x - 13.0 - x, h: 14.0 };
        p.slider(bar, level, if muted { theme.subtext } else { theme.text });
        // A taller grab area than the bar; x and width must match the bar.
        hits.push(HitRegion { rect: RectF { y: bar.y - 8.0, h: bar.h + 16.0, ..bar }, action: Action::VolumeBar, drag: true });
    }

    fn follow_look(&mut self, ctx: &Ctx) {
        self.bars = Some(ctx.cfg.active_theme().accent);
        self.cover_colour = ctx.cfg.music.tint;
        self.cfg = ctx.cfg.music.clone();
        self.follow_site();
    }

    /// A browser says a title and not the website: that is looked up while it plays.
    fn follow_site(&mut self) {
        let song = self.snap.as_ref().filter(|s| s.playing && self.cfg.show == MusicShow::Music && sites::is_browser(&s.app_id));
        self.sites.follow(song.map(|s| (s.app_id.as_str(), s.title.as_str(), s.artist.as_str())), &self.cfg);
    }

    /// Whether the closed island shows what plays.
    fn is_music(&self, s: &MediaSnapshot) -> bool {
        self.cfg.show == MusicShow::All || super::is_player(&s.app_id) || sites::is_site_app(&s.app_id, &self.cfg) || self.sites.shows(&s.app_id)
    }

    fn lines_for(&self, key: &TrackKey) -> Option<&Vec<LyricLine>> {
        self.lyrics.iter().find(|f| f.key == *key).map(|f| &f.lines)
    }

    /// Asks LRCLIB once per track and length, only when lyrics are turned on. (Players often tell the new song's name before its
    /// length, and the lyrics are found by both.)
    fn maybe_fetch_lyrics(&mut self, ctx: &Ctx) {
        self.lyrics_on = ctx.cfg.music.lyrics;
        let Some(s) = &self.snap else { return };
        if !self.lyrics_on || s.title.is_empty() {
            return;
        }
        let key = (s.title.clone(), s.artist.clone());
        let known = self.lyrics.iter().any(|f| f.key == key && same_length(f.duration_ms, s.duration_ms));
        let asked = self.lyrics_pending.as_ref().is_some_and(|(k, d)| *k == key && same_length(*d, s.duration_ms));
        let rests = self.lyrics_rest.as_ref().is_some_and(|(k, until)| *k == key && now_ms() < *until);
        if known || asked || rests {
            return;
        }
        self.lyrics_pending = Some((key.clone(), s.duration_ms));
        fetch(ctx.tx.clone(), TrackQuery { key, album: s.album.clone(), duration_ms: s.duration_ms });
    }

    /// The lyrics of the song that is on, when they are on and known.
    fn lines_now(&self) -> Option<&Vec<LyricLine>> {
        let s = self.snap.as_ref()?;
        self.lines_for(&(s.title.clone(), s.artist.clone())).filter(|l| self.lyrics_on && !l.is_empty())
    }

    fn update_art(&mut self, ctx: &Ctx) {
        let src = self.snap.as_ref().and_then(|s| s.art.clone());
        let same = match (&src, &self.art_src) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.art = None;
        self.art_accent = None;
        if let Some(bytes) = &src {
            match decode_art(ctx.dev, bytes, ART_DECODE_PX) {
                Ok(a) => {
                    self.art = Some(a.bitmap);
                    self.art_accent = a.accent;
                }
                Err(e) => log::debug(&format!("album art decode failed: {e}")),
            }
        }
        self.art_src = src;
    }

    /// Optimistic local update so buttons feel instant; the next snapshot
    /// from the session replaces it.
    fn apply_local(&mut self, a: MusicAction) {
        let now = now_ms();
        if !matches!(a, MusicAction::Seek(_)) {
            self.pressed = Some((a, now));
        }
        if let Some(s) = &mut self.snap {
            local_update(s, a, now);
        }
        // A seek or track change is a real jump: don't hold the old time.
        self.shown_pos = None;
    }

}

/// A song's lyrics as they were found for that length of it; no lines: there are none.
struct Found {
    key: TrackKey,
    duration_ms: u64,
    lines: Vec<LyricLine>,
}

/// The player's volume is read again after this, when nothing else calls for it.
const VOLUME_MS: u64 = 2_000;

/// After this many ms a song nobody could say anything about is asked about again.
const LYRICS_REST_MS: u64 = 30_000;

fn same_length(a: u64, b: u64) -> bool {
    a.abs_diff(b) <= DURATION_SLACK_MS
}

/// The closed island's ring moves on this often.
const LIVE_MS: u32 = 1000;

/// The lines at `pos_ms`: they go up a little before they are sung. A break is a note.
fn verse(lines: &[LyricLine], pos_ms: u64, now_ms: u64) -> Verse {
    let words = |i: usize| lines.get(i).map_or(String::new(), |l| if l.text.trim().is_empty() { "♪".into() } else { l.text.trim().to_string() });
    let at = current_line(lines, pos_ms + LEAD_MS).map_or(0, |i| i + 1);
    let start = at.checked_sub(1).map_or(0, |i| lines[i].at_ms as u64);
    let now = at.checked_sub(1).map_or(String::new(), words);
    let gap = lines.get(at).map(|l| (l.at_ms as u64).saturating_sub(start));
    Verse { at, sung: sung_ms(&now, gap), now, next: words(at), origin: now_ms as i64 - pos_ms as i64, starts_in: start as i64 - pos_ms as i64, still: false }
}

/// Until the next line of the lyrics is sung, or the ring moves on.
fn until_next_line(lines: &[LyricLine], pos_ms: u64) -> u32 {
    let next = lines.iter().map(|l| l.at_ms as u64).find(|at| *at > pos_ms);
    next.map_or(LIVE_MS, |at| (at - pos_ms).clamp(30, LIVE_MS as u64) as u32)
}

impl Panel for MusicPanel {
    fn id(&self) -> PanelId {
        PanelId::Music
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.follow_look(ctx);
        if self.snap.is_none() {
            self.places = empty::places(ctx.dev, &ctx.cfg.music.player, ctx.cfg.taskbar.pinned.as_deref().unwrap_or_default(), ctx.cfg.music.icons_only);
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.drag = None;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let Some(s) = self.snap.clone() else { return empty::draw(p, area, self.last.as_ref(), &self.places, hits) };
        let now = now_ms();
        let key = (s.title.clone(), s.artist.clone());
        let last = self.shown_pos.as_ref().filter(|(k, _)| *k == key).map(|(_, p)| *p);
        let pos = steady_position(last, estimate_position(&s, now), s.playing);
        // Paused, it stands: then `origin` tells the place alone.
        let lyric = self.lines_now().map(|l| if s.playing { verse(l, pos, now) } else { Verse { still: true, ..verse(l, pos, 0) } });
        let note = lyric_note(self.lyrics_on, self.lines_for(&key));
        self.shown_pos = Some((key, pos));

        let (cover, side) = boxes(area);
        draw_cover(p, cover, self.art.as_ref());
        let line = |y: f32, h: f32| RectF { y: side.y + y, h, ..side };
        let name = if s.title.is_empty() { tr("Unknown title") } else { s.title.as_str() };
        p.text(name, line(0.0, 26.0), &TextStyle { size: 18.0, weight: 600, color: theme.text, ..TextStyle::default() });
        // Browsers often send no artist: then the next line moves up.
        let quiet = detail(&s);
        let (second, third) = if s.artist.is_empty() { (quiet.as_str(), "") } else { (s.artist.as_str(), quiet.as_str()) };
        let words = if lyric.is_some() { Some((LYRICS_Y, 2.0 * row_h(LARGE))) } else { note.map(|_| (NOTE_Y, NOTE_H)) };
        let rows = rows(side.h, !third.is_empty(), words);
        p.text(second, line(ARTIST.0, ARTIST.1), &TextStyle { size: 13.5, color: theme.text, ..TextStyle::default() });
        if rows.quiet {
            p.text(third, line(QUIET.0, QUIET.1), &TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() });
        }

        self.sung = None;
        if let (Some(v), Some(y)) = (lyric, rows.words) {
            let st = style(LARGE);
            let widths = (p.text_width(&v.now, &st), p.text_width(&v.next, &st));
            self.sung = Some((v, line(y, 2.0 * row_h(LARGE)), widths, LARGE));
        } else if let (Some(n), Some(y)) = (note, rows.words) {
            p.text(tr(n), line(y, NOTE_H), &TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() });
        }

        let duration = s.duration_ms;
        let frac = match (self.drag, duration) {
            (Some(f), _) => f,
            (None, 0) => 0.0,
            (None, d) => pos as f32 / d as f32,
        };
        let buttons = RectF { y: side.y + side.h - BUTTONS_H, h: BUTTONS_H, ..side };
        let bar = RectF { y: side.y + rows.bar, h: 4.0, ..side };
        p.slider(RectF { y: bar.y - 4.0, h: 12.0, ..bar }, frac, theme.text);
        if duration > 0 {
            hits.push(HitRegion { rect: RectF { y: bar.y - 9.0, h: 22.0, ..bar }, action: Action::Music(MusicAction::Seek(0.0)), drag: true });
        }
        let shown_ms = (frac.clamp(0.0, 1.0) as f64 * duration as f64) as u64;
        let times = RectF { y: bar.y + 8.0, h: 16.0, ..side };
        let small = TextStyle { size: 11.5, color: theme.subtext, ..TextStyle::default() };
        p.text(&fmt_time(shown_ms), times, &small);
        p.text(&format!("-{}", fmt_time(left_ms(duration, shown_ms))), times, &TextStyle { align: Align::Right, ..small });

        let glow = self.pressed.and_then(|(a, at)| press_glow(now.saturating_sub(at)).map(|k| (a, k)));
        draw_buttons(p, buttons, s.playing, glow, hits);
        let x = button_boxes(buttons)[2].1.x + BUTTON_W + 10.0;
        self.volume_box = RectF { x, w: buttons.x + buttons.w - x, ..buttons };
        self.draw_volume(p, self.volume_box, hits);
    }

    fn on_hover(&mut self, x: f32, y: f32) {
        self.over_volume = self.volume_box.contains(x, y);
    }

    /// Over the volume, the wheel makes it louder or quieter.
    fn on_wheel(&mut self, delta: i32) -> bool {
        let Some((level, _)) = self.volume.filter(|_| self.over_volume && self.snap.is_some()) else {
            self.turn = 0;
            return false;
        };
        // (a touchpad and some mice turn by parts of a notch)
        if self.turn.signum() != delta.signum() {
            self.turn = 0;
        }
        self.turn += delta;
        let notches = self.turn / NOTCH;
        self.turn %= NOTCH;
        let to = turned(level, notches);
        if notches == 0 || to == level {
            return false;
        }
        self.set_volume(to);
        true
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        match a {
            Action::Listen(i) => {
                if let Some(place) = self.places.get(*i) {
                    crate::controls::system::open(&place.target);
                    ctx.tx.send(AppEvent::CloseIsland);
                }
                false
            }
            Action::Music(m) => {
                self.drag = None;
                self.svc.act(*m);
                self.apply_local(*m);
                true
            }
            Action::SeekPreview(f) => {
                self.drag = Some(f.clamp(0.0, 1.0));
                true
            }
            Action::SetVolume(f) => {
                self.set_volume(*f);
                true
            }
            Action::ToggleMute => {
                if let (Some(a), Some(v)) = (&self.audio, &mut self.volume) {
                    let m = !v.1;
                    let done = match &self.volume_key {
                        Some(key) => a.set_app_mute(key, m),
                        None => a.set_speaker_mute(m),
                    };
                    match done {
                        Ok(()) => v.1 = m,
                        Err(e) => log::debug(&format!("music mute: {e}")),
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::ConfigChanged => {
                self.follow_look(ctx);
                true
            }
            AppEvent::Media(snap) => {
                let before = std::mem::replace(&mut self.snap, snap.clone());
                // Nothing played, or something else begins after a pause: it may come from anywhere.
                let goes_on = before.as_ref().zip(snap.as_ref()).is_some_and(|(b, s)| b.playing || b.title == s.title);
                if !goes_on {
                    self.sites.forget();
                }
                self.follow_look(ctx);
                if let (Some(s), None) = (before, snap) {
                    self.last = Some(empty::Last { title: s.title, artist: s.artist, art: self.art.clone() });
                    self.places = empty::places(ctx.dev, &ctx.cfg.music.player, ctx.cfg.taskbar.pinned.as_deref().unwrap_or_default(), ctx.cfg.music.icons_only);
                }
                self.update_art(ctx);
                self.maybe_fetch_lyrics(ctx);
                // (it asks Windows for every program's sound: not at each word of the player)
                let who = self.snap.as_ref().map(|s| (s.app_id.clone(), s.playing));
                if who != self.volume_of || now_ms() >= self.volume_at + VOLUME_MS {
                    (self.volume_of, self.volume_at) = (who, now_ms());
                    self.refresh_volume();
                }
                true
            }
            AppEvent::MusicSite { app, title, shows } => self.sites.answer(app, title, *shows),
            AppEvent::Volume { level, muted } => {
                // The master volume moved; the row shows the player's own
                // level when it has one, and that did not change.
                if self.volume_key.is_some() {
                    false
                } else {
                    self.volume = Some((*level, *muted));
                    self.snap.is_some()
                }
            }
            AppEvent::Lyrics { key, duration_ms, lines } => {
                // (an answer for the length the song before had comes too late)
                if self.lyrics_pending.as_ref().is_some_and(|(k, d)| k == key && d != duration_ms) {
                    return false;
                }
                if self.lyrics_pending.as_ref().is_some_and(|(k, _)| k == key) {
                    self.lyrics_pending = None;
                }
                let Some(lines) = lines else {
                    self.lyrics_rest = Some((key.clone(), now_ms() + LYRICS_REST_MS));
                    return false;
                };
                self.lyrics.retain(|f| f.key != *key);
                if self.lyrics.len() >= LYRICS_CACHE {
                    self.lyrics.pop_front();
                }
                self.lyrics.push_back(Found { key: key.clone(), duration_ms: *duration_ms, lines: lines.clone() });
                true
            }
            _ => false,
        }
    }

    fn tick_ms(&self) -> Option<u32> {
        let moving = self.snap.as_ref().is_some_and(|s| s.playing && s.duration_ms > 0);
        let age = self.pressed.map(|(_, at)| now_ms().saturating_sub(at));
        // The next line comes up in time.
        let line = self.snap.as_ref().filter(|_| moving).zip(self.lines_now()).map(|(s, l)| until_next_line(l, estimate_position(s, now_ms()) + LEAD_MS));
        frame_interval(moving, age).map(|ms| line.map_or(ms, |l| ms.min(l)))
    }

    fn lyrics(&self) -> Option<Lyrics> {
        self.sung.clone()
    }

    fn live(&self) -> Option<Live> {
        let s = self.snap.as_ref()?;
        if !s.playing || !self.is_music(s) {
            return None;
        }
        let now = now_ms();
        let pos = estimate_position(s, now);
        let lines = self.lines_now();
        Some(Live {
            art: self.art.clone(),
            color: self.art_accent.filter(|_| self.cover_colour).or(self.bars).unwrap_or(Rgba(0xFF, 0xFF, 0xFF, 0xFF)),
            playing: true,
            title: s.title.clone(),
            artist: s.artist.clone(),
            app: s.app_id.clone(),
            verse: lines.map(|l| verse(l, pos, now)),
            part: (s.duration_ms > 0).then(|| pos as f32 / s.duration_ms as f32),
            next_ms: lines.map_or(LIVE_MS, |l| until_next_line(l, pos + LEAD_MS)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    #[test]
    fn no_lyrics_note_shows_only_after_a_lookup_found_none() {
        let line = LyricLine { at_ms: 0, text: "la".into() };
        assert_eq!(lyric_note(true, Some(&Vec::new())), Some(NO_LYRICS));
        assert_eq!(lyric_note(true, Some(&vec![line])), None);
        assert_eq!(lyric_note(true, None), None);
        assert_eq!(lyric_note(false, Some(&Vec::new())), None);
    }

    #[test]
    fn redraws_fast_only_while_playing_or_a_press_fades() {
        assert_eq!(frame_interval(true, None), Some(MOVING_MS));
        assert_eq!(frame_interval(false, None), None);
        assert_eq!(frame_interval(false, Some(50)), Some(FRAME_MS));
        assert_eq!(frame_interval(false, Some(PRESS_MS + 1)), None);
    }

    #[test]
    fn press_glow_fades_out() {
        assert_eq!(press_glow(0), Some(1.0));
        let mid = press_glow(PRESS_MS / 2).unwrap();
        assert!(mid > 0.0 && mid < 1.0);
        assert_eq!(press_glow(PRESS_MS), None);
    }

    #[test]
    fn skipping_restarts_the_bar_at_once() {
        for a in [MusicAction::Next, MusicAction::Prev] {
            let mut s = MediaSnapshot {
                playing: true,
                position_ms: 90_000,
                duration_ms: 200_000,
                updated_at_ms: 1_000,
                rate: 1.0,
                ..Default::default()
            };
            local_update(&mut s, a, 5_000);
            assert_eq!(estimate_position(&s, 5_000), 0);
        }
    }

    #[test]
    fn time_formats_as_minutes_and_hours() {
        // Both change at the same moment.
        assert_eq!((left_ms(10_700, 2_999), left_ms(10_700, 3_000), left_ms(0, 5)), (8_000, 7_000, 0));
        assert_eq!(fmt_time(0), "0:00");
        assert_eq!(fmt_time(187_400), "3:07");
        assert_eq!(fmt_time(3_725_000), "1:02:05");
    }

    #[test]
    fn app_names_are_friendly() {
        assert_eq!(app_name("Spotify.exe"), "Spotify");
        assert_eq!(app_name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(app_name("Chrome"), "Chrome");
        assert_eq!(app_name("Opera.exe"), "Opera");
        assert_eq!(app_name("MSEdge"), "Edge");
        assert_eq!(app_name("308046B0AF4A39CB"), "Firefox");
        assert_eq!(app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "Media Player");
        assert_eq!(app_name("vlc.exe"), "Vlc");
        assert_eq!(app_name("F0DC299D809B9700"), "Firefox", "never the hash");
    }

    #[test]
    fn the_player_row_is_found_by_program_name() {
        let app = |key: &str| AppVolume { key: key.into(), name: String::new(), level: 0.5, muted: false };
        let (fox, zen) = (r"C:\Program Files\Mozilla Firefox\firefox.exe", r"C:\Program Files\Zen Browser\zen.exe");
        let apps = vec![app(r"c:\apps\Spotify.exe"), app(r"c:\apps\chrome.exe"), app(r"c:\apps\msedge.exe"), app(fox), app(zen)];
        let key = |id| player_row(&apps, id).map(|r| r.key.as_str());
        assert_eq!(key("Spotify.exe"), Some(r"c:\apps\Spotify.exe"));
        assert_eq!(key("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), Some(r"c:\apps\Spotify.exe"));
        assert_eq!(key("Chrome"), Some(r"c:\apps\chrome.exe"));
        assert_eq!(key("MSEdge"), Some(r"c:\apps\msedge.exe"));
        assert_eq!(key("308046B0AF4A39CB"), Some(fox));
        assert_eq!(key("F0DC299D809B9700"), Some(zen));
        assert_eq!(key("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), None);
        assert_eq!(key(""), None);
    }

    fn playing() -> MusicPanel {
        let (tx, _rx) = EventSender::new(Default::default());
        let mut m = MusicPanel::new(tx);
        m.snap = Some(MediaSnapshot {
            app_id: String::new(),
            title: "Evening over the hills".into(),
            artist: "The Paper Lanterns".into(),
            album: "Slow Roads".into(),
            playing: true,
            position_ms: 83_000,
            duration_ms: 214_000,
            updated_at_ms: now_ms(),
            rate: 1.0,
            art: None,
        });
        m.art_accent = Some(Rgba(0xFF, 0xA8, 0x8C, 0xFF));
        m.volume = Some((0.62, false));
        m.lyrics_on = true;
        let line = |at_ms, text: &str| LyricLine { at_ms, text: text.into() };
        m.lyrics.push_back(Found { key: ("Evening over the hills".into(), "The Paper Lanterns".into()), duration_ms: 214_000, lines: vec![line(80_000, "And the lights come on below"), line(88_000, "One by one by one")] });
        m
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_music() {
        let mut m = playing();
        shot::tab(PanelId::Music, |p, area, hits| {
            m.art = Some(shot::landscape(p, 320, 320, 0));
            m.draw(p, area, hits);
            // On the island these are a layer of their own.
            if let Some((v, r, _, size)) = m.lyrics() {
                let row = |i: f32| RectF { y: r.y + i * row_h(size), h: row_h(size), ..r };
                p.text(&v.now, row(0.0), &TextStyle { color: p.theme.text, ..style(size) });
                p.text(&v.next, row(1.0), &TextStyle { color: p.theme.subtext, ..style(size) });
            }
        });
    }

    #[test]
    fn a_length_that_was_the_song_befores_asks_for_the_lyrics_again() {
        assert!(same_length(214_000, 215_500) && !same_length(214_000, 183_000));
        let mut m = playing();
        let key: TrackKey = ("Evening over the hills".into(), "The Paper Lanterns".into());
        assert_eq!(m.lines_now().map(|l| l.len()), Some(2));
        m.lyrics[0].lines.clear();
        assert!(m.lines_now().is_none() && m.lines_for(&key).is_some(), "looked up, none found");
    }

    #[test]
    fn everything_beside_the_cover_stays_in_the_tab_at_any_width() {
        // (the open island is 520 to 800 wide and 200 to 400 tall)
        for (w, h) in [488.0, 528.0, 640.0, 760.0].into_iter().flat_map(|w| [130.0, 190.0, 260.0, 330.0].map(|h| (w, h))) {
            let area = RectF { x: 16.0, y: 46.0, w, h };
            let (cover, side) = boxes(area);
            assert!(cover.w == cover.h && cover.y >= area.y && cover.y + cover.h <= area.y + area.h, "{w} {h}");
            assert!(side.x >= cover.x + cover.w + COVER_GAP && side.x + side.w <= area.x + area.w, "{w}");
            let next = button_boxes(side)[2].1;
            assert!(side.x + side.w - (next.x + next.w) >= 100.0, "{w}: room for the volume");
        }
    }

    #[test]
    fn nothing_beside_the_cover_lies_over_something_else_at_any_height() {
        let lyrics = Some((LYRICS_Y, 2.0 * row_h(LARGE)));
        for h in 120..=330 {
            let h = h as f32;
            for (quiet, words) in [(true, lyrics), (true, Some((NOTE_Y, NOTE_H))), (true, None), (false, lyrics), (false, None)] {
                let r = rows(h, quiet, words);
                let mut end = ARTIST.0 + ARTIST.1;
                if r.quiet {
                    assert!(quiet && end <= QUIET.0, "{h}");
                    end = QUIET.0 + QUIET.1;
                }
                if let Some((y, (_, tall))) = r.words.zip(words) {
                    assert!(end <= y, "{h}: {r:?}");
                    end = y + tall;
                }
                // The thumb is 4 above the bar, the times end 24 below its top.
                assert!(end <= r.bar - 4.0 && r.bar + 24.0 <= h - BUTTONS_H, "{h}: {r:?}");
            }
        }
        // As it always was in the usual height. In a lower one the lyrics take the album's place, then only the album stays, and in the
        // lowest the title and the artist.
        assert_eq!(rows(190.0, true, lyrics), Rows { quiet: true, words: Some(LYRICS_Y), bar: 112.0 });
        assert_eq!(rows(160.0, true, lyrics), Rows { quiet: false, words: Some(LYRICS_Y - QUIET.1), bar: 93.0 });
        assert_eq!(rows(150.0, true, lyrics), Rows { quiet: true, words: None, bar: 72.0 });
        assert_eq!(rows(130.0, true, lyrics), Rows { quiet: false, words: None, bar: 53.0 });
    }

    /// The tab in the lowest, a low, and the tallest island.
    #[test]
    #[ignore = "a picture to look at"]
    fn picture_music_heights() {
        for h in [200.0, 220.0, 230.0, 260.0, 400.0] {
            let mut m = playing();
            m.snap.as_mut().unwrap().app_id = "Spotify.exe".into();
            shot::clear(&format!("music-height-{h}"), 536, h as u32, |p| {
                let mut hits = Vec::new();
                m.art = Some(shot::landscape(p, 320, 320, 0));
                m.draw(p, RectF { x: 16.0, y: 54.0, w: 504.0, h: h - 70.0 }, &mut hits);
                if let Some((v, r, _, size)) = m.lyrics() {
                    let row = |i: f32| RectF { y: r.y + i * row_h(size), h: row_h(size), ..r };
                    p.text(&v.now, row(0.0), &TextStyle { color: p.theme.text, ..style(size) });
                    p.text(&v.next, row(1.0), &TextStyle { color: p.theme.subtext, ..style(size) });
                }
            });
        }
    }

    #[test]
    fn only_music_players_show_themselves_on_the_closed_island() {
        for id in ["Spotify.exe", "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App", "velopack.rustyfiles", "Rustify-Jam-6-windows-x86_64.exe", "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"] {
            assert!(crate::music::is_player(id), "{id}");
        }
        for id in ["MSEdge", "Chrome", "308046B0AF4A39CB", "Opera.exe", "GTA5.exe", "vlc.exe", "Discord.exe", ""] {
            assert!(!crate::music::is_player(id), "{id}");
        }
    }

    #[test]
    fn the_wheel_turns_the_volume_by_two_percent_and_only_over_it() {
        assert_eq!((turned(0.62, 1), turned(0.62, -1), turned(0.617, 1)), (0.64, 0.60, 0.64));
        assert_eq!((turned(0.99, 1), turned(0.01, -1), turned(0.5, 3)), (1.0, 0.0, 0.56));
        let mut m = playing();
        m.volume_box = RectF { x: 100.0, y: 100.0, w: 120.0, h: 36.0 };
        m.on_hover(10.0, 10.0);
        assert!(!m.on_wheel(120));
        m.on_hover(150.0, 110.0);
        assert!(m.on_wheel(120) && m.volume == Some((0.64, false)));
        assert!(m.on_wheel(-240) && m.volume == Some((0.60, false)));
        // Half a notch waits for the other half, unless the wheel turns back.
        assert!(!m.on_wheel(60) && m.on_wheel(60) && m.volume == Some((0.62, false)));
        assert!(!m.on_wheel(60) && !m.on_wheel(-60) && m.on_wheel(-60) && m.volume == Some((0.60, false)));
        m.snap = None;
        assert!(!m.on_wheel(120), "nothing plays: there is no volume to see");
    }

    #[test]
    fn the_closed_island_knows_the_line_and_the_one_after() {
        let l = |at_ms, text: &str| LyricLine { at_ms, text: text.into() };
        let lines = [l(5_000, "a"), l(7_000, " "), l(20_000, "c")];
        let v = |pos| verse(&lines, pos, 100_000);
        assert_eq!((v(0).at, v(0).now.as_str(), v(0).next.as_str()), (0, "", "a"));
        let early = v(5_000 - LEAD_MS);
        assert_eq!((early.at, early.now.as_str(), early.next.as_str(), early.starts_in), (1, "a", "♪", LEAD_MS as i64));
        assert_eq!((v(6_000).starts_in, v(6_000).origin), (-1_000, 94_000));
        assert_eq!((v(30_000).now.as_str(), v(30_000).next.as_str()), ("c", ""));
    }

    #[test]
    fn the_closed_island_waits_for_the_next_line() {
        let l = |at_ms, text: &str| LyricLine { at_ms, text: text.into() };
        let lines = [l(5_000, "a"), l(5_400, "b"), l(20_000, "c")];
        assert_eq!(until_next_line(&lines, 5_100), 300);
        assert_eq!(until_next_line(&lines, 6_000), LIVE_MS, "the ring moves meanwhile");
        assert_eq!(until_next_line(&lines, 30_000), LIVE_MS);
    }

    #[test]
    fn a_browser_shows_on_the_closed_island_only_when_everything_is_asked_for_or_its_website_is_known() {
        let mut m = playing();
        use MusicShow::{All, Music};
        for (app, show, shown) in [("MSEdge", All, true), ("MSEdge", Music, false), ("Spotify.exe", Music, true), ("vlc.exe", All, true), ("vlc.exe", Music, false)] {
            m.snap.as_mut().unwrap().app_id = app.into();
            m.cfg.show = show;
            assert_eq!(m.live().is_some(), shown, "{app}, {show:?}");
        }
        m.snap.as_mut().unwrap().playing = false;
        m.cfg.show = All;
        assert!(m.live().is_none(), "paused");
    }

    #[test]
    fn a_browser_is_never_named() {
        let s = |app: &str, album: &str| MediaSnapshot { app_id: app.into(), album: album.into(), ..Default::default() };
        assert_eq!(detail(&s("Spotify.exe", "Slow Roads")), "Slow Roads  ·  Spotify");
        for b in ["Chrome", "MSEdge", "308046B0AF4A39CB", "F0DC299D809B9700", "Zen.exe", "Opera.exe", "Brave", "Vivaldi.exe"] {
            assert_eq!(detail(&s(b, "")), "", "{b}");
        }
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_music_long_title_paused() {
        let mut m = playing();
        if let Some(s) = m.snap.as_mut() {
            s.title = "Evening over the hills (the long version, live)".into();
            s.playing = false;
            s.app_id = "Spotify.exe".into();
        }
        shot::tab_as("tab-music-paused", PanelId::Music, |p, area, hits| {
            m.art = Some(shot::landscape(p, 320, 320, 0));
            m.draw(p, area, hits);
        });
    }


    /// What each browser that plays gives the tab, and whether its volume stays where it is put.
    #[test]
    #[ignore = "needs browsers that play"]
    fn live_firefox() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let (tx, _rx) = EventSender::new(Default::default());
        let _svc = MusicService::start(tx);
        std::thread::sleep(std::time::Duration::from_secs(3));
        let audio = Audio::new().unwrap();
        println!("speakers {:?}", audio.volume());
        for a in audio.apps() {
            println!("sound: {} | {} | {} {}", a.key, a.name, a.level, a.muted);
        }
        for id in super::super::session::players_seen() {
            println!("== player {id}: name {:?}, browser {}", app_name(&id), sites::is_browser(&id));
            println!("line under the artist: {:?}", detail(&MediaSnapshot { app_id: id.clone(), ..Default::default() }));
            let Some(key) = player_row(&audio.apps(), &id).map(|r| r.key.clone()) else { println!("NO VOLUME ROW"); continue };
            println!("volume row {key}");
            audio.set_app_volume(&key, 0.3).unwrap();
            for s in [0, 1, 4] {
                std::thread::sleep(std::time::Duration::from_secs(s));
                println!("after {s} s more: {:?}", player_row(&audio.apps(), &id).map(|r| r.level));
            }
            audio.set_app_volume(&key, 1.0).unwrap();
            let ears = super::super::ears::Ears::listen(&id, windows::Win32::Foundation::HWND::default());
            std::thread::sleep(std::time::Duration::from_secs(2));
            println!("heard {:?}", ears.levels());
            for title in ["Evening zen", "Evening fox"] {
                for _ in 0..3 {
                    println!("site of {title}: {}", sites::live_say(&id, title, "The Lanterns"));
                }
            }
        }
    }
}
