//! Music: the media session (any app that publishes to Windows' media
//! controls — browsers, Spotify, media players), its timeline, and the panel.

pub mod ears;
pub mod empty;
pub mod lyrics;
pub mod mozilla;
pub mod panel;
pub mod session;
pub mod sites;
pub mod timeline;

/// What the music panel needs to know about the session being shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaSnapshot {
    pub app_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    /// When `position_ms` was true, in `GetTickCount64` milliseconds.
    pub updated_at_ms: u64,
    pub rate: f64,
    /// Encoded thumbnail (PNG/JPEG), present when the track has art.
    pub art: Option<std::sync::Arc<Vec<u8>>>,
}

/// Things the music panel can ask the session to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MusicAction {
    PlayPause,
    Next,
    Prev,
    /// Seek to a fraction (0..=1) of the track.
    Seek(f32),
}

/// Programs that play music, by a part of the id Windows' media controls give them. With `[music] show = "music"` only these and
/// the music websites (`sites`) show themselves on the closed island: a game or a film stays in the Music tab.
const PLAYERS: [&str; 23] =
    ["spotify", "applemusic", "itunes", "rustyfiles", "rustify", "zunemusic", "tidal", "deezer", "amazonmusic", "qobuz", "foobar2000", "musicbee", "aimp", "winamp", "ytmdesktop",
    "youtube-music", "cider", "feishin", "strawberry", "mediamonkey", "plexamp", "supersonic", "dopamine"];

pub fn is_player(app_id: &str) -> bool {
    let id = app_id.to_ascii_lowercase();
    PLAYERS.iter().any(|p| id.contains(p))
}
