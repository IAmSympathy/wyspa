//! Caps Lock, Num Lock, Scroll Lock and Insert, from raw keyboard input
//! (`RIDEV_INPUTSINK`) delivered as `WM_INPUT` even while another app has
//! focus.
//!
//! Insert only counts in a text field. Finding that out asks the app that
//! has the focus, which may be slow to answer, so it is done on a thread of
//! its own. What an app does with Insert is its own business and can't be
//! read: the popup shows the key's on/off state as Windows keeps it, like
//! for the other three.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationValuePattern, UIA_ComboBoxControlTypeId,
    UIA_EditControlTypeId, UIA_IsReadOnlyAttributeId, UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, VIRTUAL_KEY, VK_CAPITAL, VK_CONTROL, VK_INSERT, VK_LWIN, VK_MENU, VK_NUMLOCK, VK_RWIN, VK_SCROLL, VK_SHIFT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEKEYBOARD,
    RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, RI_KEY_BREAK};
use windows::core::Result;

use crate::config::PopupsCfg;
use crate::events::{AppEvent, EventSender};
use crate::log;

/// How long an app may take to say what has the focus.
const ANSWER_MS: u32 = 500;
/// Browsers only start describing their pages once asked: the first answer
/// can come too early, so a "no" is asked again after these pauses.
const AGAIN_MS: [u64; 3] = [100, 200, 400];
/// The key code of the extra shifts keyboards send around some keys.
const FAKE_KEY: u16 = 0xFF;

/// The window that listens now (0: none).
static LISTENS: AtomicIsize = AtomicIsize::new(0);

/// Listens to the keyboard while it exists.
pub struct LockKeys {
    insert: InsertKey,
    /// To the thread that looks for a text field; None if it didn't start.
    ask: Option<Sender<bool>>,
}

impl LockKeys {
    /// Whether any popup needs the keyboard.
    pub fn wanted(p: &PopupsCfg) -> bool {
        p.caps_lock || p.num_lock || p.scroll_lock || p.insert
    }

    pub fn new(hwnd: HWND, tx: EventSender) -> Result<Self> {
        listen(RIDEV_INPUTSINK, hwnd)?;
        LISTENS.store(hwnd.0 as isize, Ordering::Relaxed);
        Ok(Self { insert: InsertKey::default(), ask: start_looking(tx) })
    }

    /// From `WM_INPUT`: on the release of a lock key, its new state. Insert's
    /// comes later, as an event, if a text field has the focus.
    pub fn on_raw_input(&mut self, lparam: LPARAM, insert: bool) -> Option<AppEvent> {
        let (key, down) = key_of(lparam)?;
        if self.insert.on_key(key, down, modifier_down) && insert {
            if let Some(ask) = &self.ask {
                let _ = ask.send(is_on(VK_INSERT));
            }
        }
        if down {
            return None;
        }
        match key {
            VK_CAPITAL => Some(AppEvent::CapsLock(is_on(key))),
            VK_NUMLOCK => Some(AppEvent::NumLock(is_on(key))),
            VK_SCROLL => Some(AppEvent::ScrollLock(is_on(key))),
            _ => None,
        }
    }
}

impl Drop for LockKeys {
    fn drop(&mut self) {
        LISTENS.store(0, Ordering::Relaxed);
        let _ = listen(RIDEV_REMOVE, HWND::default());
    }
}

/// The island got the keyboard, or lost it. Windows calls none of a program's
/// keyboard hooks while it listens to raw input and has the keyboard itself,
/// and then the island's own key couldn't close it. An open island shows no
/// popup for these keys anyway, so it stops listening for that long.
pub fn island_has_keyboard(has: bool) {
    let h = LISTENS.load(Ordering::Relaxed);
    if h != 0 {
        let _ = if has { listen(RIDEV_REMOVE, HWND::default()) } else { listen(RIDEV_INPUTSINK, HWND(h as *mut _)) };
    }
}

fn listen(flags: windows::Win32::UI::Input::RAWINPUTDEVICE_FLAGS, hwnd: HWND) -> Result<()> {
    let dev = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: flags, hwndTarget: hwnd };
    unsafe { RegisterRawInputDevices(&[dev], size_of::<RAWINPUTDEVICE>() as u32) }
}

fn is_on(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) & 1 == 1 }
}

fn modifier_down() -> bool {
    [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0)
}

/// The key of a `WM_INPUT` and whether it went down.
fn key_of(lparam: LPARAM) -> Option<(VIRTUAL_KEY, bool)> {
    unsafe {
        let mut raw = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let got = GetRawInputData(
            HRAWINPUT(lparam.0 as *mut _),
            RID_INPUT,
            Some(&mut raw as *mut _ as *mut _),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        );
        if got == u32::MAX || raw.header.dwType != RIM_TYPEKEYBOARD.0 {
            return None;
        }
        let kb = raw.data.keyboard;
        (kb.VKey != FAKE_KEY).then_some((VIRTUAL_KEY(kb.VKey), (kb.Flags as u32 & RI_KEY_BREAK) == 0))
    }
}

/// Tells Insert pressed alone from Shift+Insert (paste), Ctrl+Insert (copy)
/// and the screen readers' Insert+key.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
enum InsertKey {
    #[default]
    Up,
    Alone,
    Combined,
}

impl InsertKey {
    /// True when Insert is released after being pressed alone.
    fn on_key(&mut self, key: VIRTUAL_KEY, down: bool, modified: impl FnOnce() -> bool) -> bool {
        match (key == VK_INSERT, down) {
            (true, true) if *self == InsertKey::Up => {
                *self = if modified() { InsertKey::Combined } else { InsertKey::Alone };
                false
            }
            (true, false) => std::mem::take(self) == InsertKey::Alone,
            (false, true) if *self == InsertKey::Alone => {
                *self = InsertKey::Combined;
                false
            }
            _ => false,
        }
    }
}

/// Starts the thread that is sent Insert's state at each press, and passes
/// it on when a text field has the focus. It ends with the `Sender`.
fn start_looking(tx: EventSender) -> Option<Sender<bool>> {
    let (ask, asked) = channel::<bool>();
    let spawned = std::thread::Builder::new().name("text-field".into()).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut uia = None;
        while let Ok(mut on) = asked.recv() {
            // Several presses during a slow answer: only the last counts.
            while let Ok(newer) = asked.try_recv() {
                on = newer;
            }
            if uia.is_none() {
                uia = automation().inspect_err(|e| log::debug(&format!("UI Automation failed: {e}"))).ok();
            }
            if in_text_field(uia.as_ref()) || in_text_field_soon(uia.as_ref()) {
                tx.send(AppEvent::Insert(on));
            }
        }
    });
    match spawned {
        Ok(_) => Some(ask),
        Err(e) => {
            log::debug(&format!("text field thread failed: {e}"));
            None
        }
    }
}

fn automation() -> Result<IUIAutomation2> {
    unsafe {
        let uia: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        uia.SetConnectionTimeout(ANSWER_MS)?;
        uia.SetTransactionTimeout(ANSWER_MS)?;
        Ok(uia)
    }
}

/// Whether what has the focus takes text. Apps that don't say are judged by
/// whether they show Windows' text cursor.
fn in_text_field(uia: Option<&IUIAutomation2>) -> bool {
    let told = uia.and_then(|u| unsafe { u.GetFocusedElement() }.ok()).and_then(|el| Focus::of(&el).takes_text());
    told.unwrap_or_else(has_caret)
}

/// Asks again for a while, as long as the same window is in front.
fn in_text_field_soon(uia: Option<&IUIAutomation2>) -> bool {
    let front = unsafe { GetForegroundWindow() };
    AGAIN_MS.iter().any(|ms| {
        std::thread::sleep(Duration::from_millis(*ms));
        unsafe { GetForegroundWindow() == front && in_text_field(uia) && GetForegroundWindow() == front }
    })
}

fn has_caret() -> bool {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe { GetGUIThreadInfo(0, &mut info).is_ok() && !info.hwndCaret.is_invalid() }
}

/// What an app says of the element that has the focus.
struct Focus {
    /// A text field, or a list one can type in.
    field: bool,
    /// Whether its value can't be changed, if it has one.
    value_read_only: Option<bool>,
    /// Whether its text can't be changed, if it has some and all of it is alike.
    text_read_only: Option<bool>,
}

impl Focus {
    fn of(el: &IUIAutomationElement) -> Self {
        unsafe {
            let kind = el.CurrentControlType().unwrap_or_default();
            let value = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId);
            let text = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId);
            Self {
                field: kind == UIA_EditControlTypeId || kind == UIA_ComboBoxControlTypeId,
                value_read_only: value.and_then(|v| v.CurrentIsReadOnly()).ok().map(|b| b.as_bool()),
                text_read_only: text
                    .and_then(|t| t.DocumentRange())
                    .and_then(|r| r.GetAttributeValue(UIA_IsReadOnlyAttributeId))
                    .ok()
                    .and_then(|v| bool::try_from(&v).ok()),
            }
        }
    }

    /// None: can't tell. The value alone says nothing outside a field: a
    /// spreadsheet's cell has one too.
    fn takes_text(&self) -> Option<bool> {
        let read_only = if self.field { self.value_read_only.or(self.text_read_only) } else { self.text_read_only };
        read_only.map(|r| !r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_A, VK_V};

    #[test]
    fn insert_counts_when_pressed_alone() {
        let mut k = InsertKey::default();
        assert!(!k.on_key(VK_INSERT, true, || false));
        assert!(!k.on_key(VK_INSERT, true, || false), "held down");
        assert!(k.on_key(VK_INSERT, false, || false));
        assert!(!k.on_key(VK_INSERT, false, || false), "a release without its press");
    }

    #[test]
    fn insert_with_another_key_is_a_shortcut() {
        let mut k = InsertKey::default();
        k.on_key(VK_INSERT, true, || true);
        assert!(!k.on_key(VK_INSERT, false, || false), "Shift let go first");
        k.on_key(VK_INSERT, true, || false);
        k.on_key(VK_V, true, || false);
        k.on_key(VK_V, false, || false);
        assert!(!k.on_key(VK_INSERT, false, || false), "a screen reader's Insert+V");
        // The end of the key typed just before doesn't matter.
        k.on_key(VK_INSERT, true, || false);
        k.on_key(VK_A, false, || false);
        assert!(k.on_key(VK_INSERT, false, || false));
    }

    #[test]
    fn a_text_field_is_one_that_can_be_changed() {
        let f = |field, value_read_only, text_read_only| Focus { field, value_read_only, text_read_only }.takes_text();
        assert_eq!(f(true, Some(false), None), Some(true));
        assert_eq!(f(true, Some(true), Some(true)), Some(false), "text one can only select");
        assert_eq!(f(true, None, None), None);
        assert_eq!(f(false, None, Some(false)), Some(true), "a text editor's page");
        assert_eq!(f(false, Some(true), None), None, "a web page: its text is mixed");
        assert_eq!(f(false, Some(false), None), None, "a spreadsheet's cell");
    }

    #[test]
    fn the_keyboard_is_only_listened_to_for_a_popup() {
        let mut p = PopupsCfg { caps_lock: false, num_lock: false, scroll_lock: false, insert: false, ..PopupsCfg::default() };
        assert!(!LockKeys::wanted(&p));
        p.scroll_lock = true;
        assert!(LockKeys::wanted(&p));
        assert!(LockKeys::wanted(&PopupsCfg::default()));
    }
}
