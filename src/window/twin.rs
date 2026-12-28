//! With "Every screen" on, the island itself is where the pointer is; on each of the other screens stands a twin that shows the same
//! closed island. A twin only shows: clicks go through it, and as the pointer comes to its screen, the island takes its place.

use std::cell::RefCell;
use std::collections::HashSet;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, HWND_TOPMOST, LWA_ALPHA, MA_NOACTIVATE, PostMessageW, RegisterClassExW,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_MOUSEACTIVATE, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, Result, w};

use crate::config::Theme;
use crate::events::{WM_APP_GLASS, WM_APP_TWINS};
use crate::layout::{RectI, SizeClass};
use crate::monitors::MonitorInfo;
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;

const CLASS: PCWSTR = w!("WyspaTwin");

thread_local! {
    /// The twins (their windows) that have HyperGlass under them now.
    static GLASS: RefCell<HashSet<isize>> = RefCell::new(HashSet::new());
}

pub struct Twin {
    hwnd: HWND,
    pub visual: IslandVisual,
    pub monitor: MonitorInfo,
    /// What it shows; `None` while it is out of sight.
    pub size: Option<SizeClass>,
    pub frame: RectI,
    theme: Option<(Theme, bool)>,
}

impl Twin {
    /// `island` hears (`WM_APP_TWINS`) when the glass under it comes or goes.
    pub fn new(dev: &RenderDevice, island: HWND, monitor: MonitorInfo, content: (f32, f32)) -> Result<Twin> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT;
            let hwnd = CreateWindowExW(ex, CLASS, w!("Ripple Island"), WS_POPUP, 0, 0, 1, 1, None, None, Some(instance.into()), None)?;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, island.0 as isize);
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
            let on = windows::core::BOOL(1);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const windows::core::BOOL).cast(), size_of::<windows::core::BOOL>() as u32);
            let made = IslandVisual::new(dev, hwnd).and_then(|mut v| {
                v.content_from_island();
                v.use_hyper_glass();
                v.resize_content(dev, content.0, content.1)?;
                Ok(v)
            });
            match made {
                Ok(visual) => Ok(Twin { hwnd, visual, monitor, size: None, frame: RectI::default(), theme: None }),
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    Err(e)
                }
            }
        }
    }

    pub fn put(&mut self, r: RectI) -> Result<()> {
        if self.frame != r {
            unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), r.left, r.top, r.width(), r.height(), SWP_NOACTIVATE)? };
            self.frame = r;
        }
        Ok(())
    }

    pub fn show(&self) {
        let _ = self.visual.set_visible(true);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }

    pub fn hide(&mut self) {
        if self.size.take().is_some() {
            let _ = self.visual.set_bars(None);
            let _ = self.visual.set_visible(false);
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn dress(&mut self, theme: Theme) -> Result<()> {
        let glass = GLASS.with_borrow(|g| g.contains(&(self.hwnd.0 as isize)));
        let new = Some((theme, glass));
        if self.theme != new {
            self.theme = new;
            self.visual.set_glass(glass);
            if let Some((t, _)) = &self.theme {
                self.visual.set_theme(t)?;
            }
        }
        Ok(())
    }
}

impl Drop for Twin {
    fn drop(&mut self) {
        GLASS.with_borrow_mut(|g| g.remove(&(self.hwnd.0 as isize)));
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_APP_GLASS => {
                let me = hwnd.0 as isize;
                GLASS.with_borrow_mut(|g| if wparam.0 != 0 { g.insert(me) } else { g.remove(&me) });
                let _ = PostMessageW(Some(HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut _)), WM_APP_TWINS, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
