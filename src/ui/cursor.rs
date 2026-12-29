//! The mouse cursor: a hand over what can be clicked, a text cursor where
//! something can be typed or selected, two arrows over what can be pulled,
//! the arrow over the rest.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, HTCLIENT, IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_SIZENS, LoadCursorW, SetCursor};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    Arrow,
    Hand,
    Text,
    /// Over what can be pulled up and down.
    UpDown,
}

impl Cursor {
    /// The hand over something clickable, the arrow elsewhere.
    pub fn over(clickable: bool) -> Cursor {
        if clickable { Cursor::Hand } else { Cursor::Arrow }
    }
}

/// Answers `WM_SETCURSOR` with what `pick` says for the pointer's place in
/// the window (physical px). `None` over the frame: Windows sets that one.
pub fn answer(hwnd: HWND, lparam: LPARAM, pick: impl FnOnce(i32, i32) -> Cursor) -> Option<LRESULT> {
    if !in_client(lparam) {
        return None;
    }
    let mut p = POINT::default();
    unsafe {
        GetCursorPos(&mut p).ok()?;
        if !ScreenToClient(hwnd, &mut p).as_bool() {
            return None;
        }
        let shape = match pick(p.x, p.y) {
            Cursor::Arrow => IDC_ARROW,
            Cursor::Hand => IDC_HAND,
            Cursor::Text => IDC_IBEAM,
            Cursor::UpDown => IDC_SIZENS,
        };
        // Windows' own cursors are shared: loading one again gives the same.
        SetCursor(Some(LoadCursorW(None, shape).ok()?));
    }
    // Set: Windows must not put the window's own back.
    Some(LRESULT(1))
}

/// Whether a `WM_SETCURSOR` is about the inside of the window.
fn in_client(lparam: LPARAM) -> bool {
    (lparam.0 & 0xFFFF) as u32 == HTCLIENT
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{HTCAPTION, HTRIGHT, WM_MOUSEMOVE};

    #[test]
    fn the_windows_frame_keeps_its_own_cursors() {
        // The high word is the mouse message behind it.
        let l = |place: u32| LPARAM(((WM_MOUSEMOVE << 16) | place) as isize);
        assert!(in_client(l(HTCLIENT)));
        assert!(!in_client(l(HTRIGHT)));
        assert!(!in_client(l(HTCAPTION)));
    }
}
