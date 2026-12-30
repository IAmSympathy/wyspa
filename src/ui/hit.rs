//! Clickable regions recorded while drawing, and hit testing (pure).

use crate::layout::RectF;
use crate::panels::PanelId;
use crate::ui::cursor::Cursor;

/// Something the user can do by clicking. Panel tasks add their own variants.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    SelectTab(PanelId),
    /// Opens a drive or a pinned folder in rustyfiles, from the Files tab.
    OpenFolder(std::path::PathBuf),
    /// A file opened last, from the Files tab; held and moved, it is dragged out.
    OpenFile(std::path::PathBuf),
    DragFile(std::path::PathBuf),
    /// The Files tab shows the files opened last, or the folders.
    ShowRecent(bool),
    /// Put the fetched update in place.
    Update,
    /// Opens the Settings window, from the tab row's gear.
    OpenSettings,
    Music(crate::music::MusicAction),
    /// While dragging a seek bar: the fraction under the pointer.
    SeekPreview(f32),
    Task(crate::taskmgr::panel::TaskAction),
    Clip(crate::clipboard::panel::ClipAction),
    Notif(crate::notifications::panel::NotifAction),
    Ctl(crate::controls::panel::CtlAction),
    Cal(crate::calendar::panel::CalAction),
    Todo(crate::todo::panel::TodoAction),
    Note(crate::notes::panel::NoteAction),
    Translate(crate::translate::panel::TranslateAction),
    Widget(crate::widgets::panel::WidgetAction),
    Clock(crate::clock::panel::ClockAction),
    Wall(crate::wallpaper::panel::WallAction),
    Search(crate::search::panel::SearchAction),
    Tool(crate::tools::panel::ToolAction),
    Shelf(crate::shelf::panel::ShelfAction),
    Time(crate::screentime::panel::TimeAction),
    Term(crate::terminal::panel::TermAction),
    /// Opens an assistant from the AI tab.
    Ai(usize),
    /// One of the places the empty Music tab offers.
    Listen(usize),
    /// The music panel's volume bar (a drag region).
    VolumeBar,
    /// Set the speaker volume (0..=1), from the volume bar.
    SetVolume(f32),
    /// Mute or unmute the speakers, from the volume bar's icon.
    ToggleMute,
}

/// A clickable rectangle (DIPs, relative to the island content) and what it does.
#[derive(Clone, Debug, PartialEq)]
pub struct HitRegion {
    pub rect: RectF,
    pub action: Action,
    /// The region can start a drag (clipboard drag-out).
    pub drag: bool,
}

/// What a drag on a `drag` region reports at fraction `f` across it;
/// `done` on release. A seek bar previews while moving and seeks on release.
pub fn drag_action(base: &Action, f: f32, done: bool) -> Action {
    use crate::controls::panel::CtlAction;
    match base {
        Action::VolumeBar => Action::SetVolume(f),
        Action::Ctl(CtlAction::Slider(s)) => Action::Ctl(CtlAction::Slide(*s, f, done)),
        _ if done => Action::Music(crate::music::MusicAction::Seek(f)),
        _ => Action::SeekPreview(f),
    }
}

/// What holding and moving a region does instead of its click: dragging
/// something out of the island.
pub fn drag_out(a: &Action) -> Option<Action> {
    use crate::clipboard::panel::ClipAction;
    use crate::shelf::panel::ShelfAction;
    match a {
        Action::OpenFile(path) => Some(Action::DragFile(path.clone())),
        Action::Clip(ClipAction::Copy(id)) => Some(Action::Clip(ClipAction::DragStart(*id))),
        Action::Shelf(ShelfAction::Show(path)) => Some(Action::Shelf(ShelfAction::Drag(path.clone()))),
        Action::Shelf(ShelfAction::All) => Some(Action::Shelf(ShelfAction::DragAll)),
        _ => None,
    }
}

/// Whether clicking `a` puts the keyboard in a text field.
fn is_text_field(a: &Action) -> bool {
    use crate::calendar::panel::CalAction;
    use crate::clipboard::panel::ClipAction;
    use crate::clock::panel::ClockAction;
    use crate::notes::panel::NoteAction;
    use crate::search::panel::SearchAction;
    use crate::taskmgr::panel::TaskAction;
    use crate::todo::panel::TodoAction;
    use crate::widgets::panel::WidgetAction;
    matches!(
        a,
        Action::Cal(CalAction::Write)
            | Action::Clip(ClipAction::FocusSearch)
            | Action::Clock(ClockAction::Name | ClockAction::Find)
            | Action::Note(NoteAction::Rename)
            | Action::Search(SearchAction::Focus)
            | Action::Task(TaskAction::Find)
            | Action::Todo(TodoAction::Write)
            | Action::Widget(WidgetAction::TypePlace)
    )
}

/// The mouse cursor over what `a` does.
pub fn cursor_of(a: &Action) -> Cursor {
    if is_text_field(a) { Cursor::Text } else { Cursor::Hand }
}

/// The region under a point; the last drawn (topmost) wins.
pub fn hit_test(regions: &[HitRegion], x: f32, y: f32) -> Option<&HitRegion> {
    regions.iter().rev().find(|r| r.rect.contains(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::RectF;
    use crate::panels::PanelId;

    #[test]
    fn dragging_the_music_volume_bar_sets_the_volume_not_a_seek() {
        assert_eq!(drag_action(&Action::VolumeBar, 0.4, false), Action::SetVolume(0.4));
        assert_eq!(drag_action(&Action::VolumeBar, 0.7, true), Action::SetVolume(0.7));
    }

    fn region(x: f32, id: PanelId) -> HitRegion {
        HitRegion { rect: RectF { x, y: 0.0, w: 10.0, h: 10.0 }, action: Action::SelectTab(id), drag: false }
    }

    #[test]
    fn hit_test_last_drawn_wins_and_misses_return_none() {
        let regions = [region(0.0, PanelId::Music), region(5.0, PanelId::Clipboard)];
        assert_eq!(hit_test(&regions, 7.0, 5.0).unwrap().action, Action::SelectTab(PanelId::Clipboard));
        assert_eq!(hit_test(&regions, 2.0, 5.0).unwrap().action, Action::SelectTab(PanelId::Music));
        assert!(hit_test(&regions, 50.0, 5.0).is_none());
    }

    #[test]
    fn buttons_get_the_hand_and_text_fields_the_text_cursor() {
        use crate::search::panel::SearchAction;
        use crate::widgets::panel::WidgetAction;
        assert_eq!(cursor_of(&Action::SelectTab(PanelId::Music)), Cursor::Hand);
        assert_eq!(cursor_of(&Action::VolumeBar), Cursor::Hand);
        assert_eq!(cursor_of(&Action::Search(SearchAction::Focus)), Cursor::Text);
        assert_eq!(cursor_of(&Action::Search(SearchAction::ForgetAll)), Cursor::Hand);
        // The pencil beside the town, and the field it opens.
        assert_eq!(cursor_of(&Action::Widget(WidgetAction::EditPlace)), Cursor::Hand);
        assert_eq!(cursor_of(&Action::Widget(WidgetAction::TypePlace)), Cursor::Text);
        // An alarm's name and the search for a city.
        assert_eq!(cursor_of(&Action::Clock(crate::clock::panel::ClockAction::Name)), Cursor::Text);
        assert_eq!(cursor_of(&Action::Clock(crate::clock::panel::ClockAction::Find)), Cursor::Text);
    }

    #[test]
    fn dragging_a_control_slider_reports_that_slider_not_a_seek() {
        use crate::controls::panel::{CtlAction, Slider};
        let vol = Action::Ctl(CtlAction::Slider(Slider::Volume));
        assert_eq!(drag_action(&vol, 0.4, false), Action::Ctl(CtlAction::Slide(Slider::Volume, 0.4, false)));
        assert_eq!(drag_action(&vol, 0.7, true), Action::Ctl(CtlAction::Slide(Slider::Volume, 0.7, true)));
        let seek = Action::Music(crate::music::MusicAction::Seek(0.0));
        assert_eq!(drag_action(&seek, 0.3, false), Action::SeekPreview(0.3));
        assert_eq!(drag_action(&seek, 0.3, true), Action::Music(crate::music::MusicAction::Seek(0.3)));
    }
}
