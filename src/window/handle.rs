//! What is left to take hold of while the island is pushed up behind the screen's edge: an unseen window right over its thin line. The
//! island itself lets clicks through. Pulled down or clicked, it brings the island back.

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, HWND_TOPMOST, IDC_HAND, LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, PostMessageW,
    RegisterClassExW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, Result, w};

use crate::events::WM_APP_PULL;
use crate::layout::RectI;

const CLASS: PCWSTR = w!("WyspaHandle");
/// Pulled this far down (px) it needs no letting go.
const PULLED: i32 = 14;

pub struct Handle(HWND);

impl Handle {
    /// `island` gets `WM_APP_PULL`.
    pub fn new(island: HWND) -> Result<Handle> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_HAND)?,
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED;
            let hwnd = CreateWindowExW(ex, CLASS, w!("Ripple"), WS_POPUP, 0, 0, 1, 1, None, None, Some(instance.into()), None)?;
            // Not to be seen, but there for the mouse (at 0 it would not be).
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA)?;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, island.0 as isize);
            Ok(Handle(hwnd))
        }
    }

    pub fn put(&self, r: RectI) {
        unsafe {
            let _ = SetWindowPos(self.0, Some(HWND_TOPMOST), r.left, r.top, r.width(), r.height(), SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.0, SW_HIDE);
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let y = (lparam.0 >> 16) as i16 as i32;
        match msg {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
            }
            WM_LBUTTONUP | WM_MOUSEMOVE if GetCapture() == hwnd && (msg == WM_LBUTTONUP || y >= PULLED) => {
                let _ = ReleaseCapture();
                let _ = PostMessageW(Some(HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut _)), WM_APP_PULL, WPARAM(0), LPARAM(0));
            }
            _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
        }
        LRESULT(0)
    }
}
