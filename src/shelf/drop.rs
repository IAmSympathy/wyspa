//! Files dragged onto the open island: for the shelf, to be converted, or into one of the folders shown meanwhile.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};

use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, RegisterDragDrop};
use windows::Win32::System::SystemServices::{MK_CONTROL, MK_SHIFT, MODIFIERKEYS_FLAGS};
use windows::core::{Ref, Result, implement};

use super::News;
use crate::clipboard::dragout;
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::taskbar::drop::dropped_files;
use crate::tools;
use crate::tools::convert::kind_of;
use crate::transfer;

/// Which of the two tabs that take files there are.
static SHELF: AtomicBool = AtomicBool::new(false);
static TOOLS: AtomicBool = AtomicBool::new(false);

pub fn set_tabs(shelf: bool, tools: bool) {
    SHELF.store(shelf, Ordering::Relaxed);
    TOOLS.store(tools, Ordering::Relaxed);
}

/// What is over the island now, or was dropped last.
#[derive(Default)]
struct Dragged {
    first: PathBuf,
    /// The source lets files be taken away.
    may_move: bool,
    ctrl: bool,
    shift: bool,
    /// The folder the pointer is on, as the tab drew it last.
    on: Option<PathBuf>,
}

static DRAGGED: Mutex<Option<Dragged>> = Mutex::new(None);

fn dragged() -> std::sync::MutexGuard<'static, Option<Dragged>> {
    DRAGGED.lock().unwrap_or_else(|p| p.into_inner())
}

/// The tab says which folder is under the pointer.
pub fn over_folder(on: Option<PathBuf>) {
    if let Some(d) = dragged().as_mut() {
        d.on = on;
    }
}

/// Dropped on `dest`, the files are moved there; else copied.
pub fn moves_to(dest: &Path) -> bool {
    dragged().as_ref().is_some_and(|d| transfer::moves(&d.first, dest, d.ctrl, d.shift, d.may_move))
}

#[implement(IDropTarget)]
struct Target {
    tx: EventSender,
    /// What is dragged can be used, and converted.
    good: AtomicBool,
    convert: AtomicBool,
    x: AtomicI32,
    y: AtomicI32,
    keys: AtomicU32,
}

/// What the source is told: the files stay where they are, never a move (one into a folder is done here, `transfer.rs`).
fn taken(allowed: DROPEFFECT) -> DROPEFFECT {
    if allowed.0 & DROPEFFECT_COPY.0 != 0 { DROPEFFECT_COPY } else { DROPEFFECT(allowed.0 & DROPEFFECT_LINK.0) }
}

impl Target_Impl {
    /// The pointer's sign while over a folder says what a drop there does.
    fn show(&self, effect: *mut DROPEFFECT) {
        let moves = dragged().as_ref().is_some_and(|d| d.on.as_ref().is_some_and(|to| transfer::moves(&d.first, to, d.ctrl, d.shift, d.may_move)));
        // SAFETY: as below.
        match unsafe { effect.as_mut() } {
            Some(e) if moves && self.good.load(Ordering::Relaxed) => *e = DROPEFFECT_MOVE,
            _ => self.set(effect),
        }
    }

    fn set(&self, effect: *mut DROPEFFECT) {
        // SAFETY: OLE passes a valid effect for the call (checked anyway).
        if let Some(e) = unsafe { effect.as_mut() } {
            *e = if self.good.load(Ordering::Relaxed) { taken(*e) } else { DROPEFFECT_NONE };
        }
    }

    /// Says where it is, when it has moved (OLE asks all the time).
    fn over(&self, pt: &POINTL, keys: MODIFIERKEYS_FLAGS, first: bool) {
        let keys = keys.0 & (MK_CONTROL.0 | MK_SHIFT.0);
        if let Some(d) = dragged().as_mut() {
            (d.ctrl, d.shift) = (keys & MK_CONTROL.0 != 0, keys & MK_SHIFT.0 != 0);
        }
        let first = self.keys.swap(keys, Ordering::Relaxed) != keys || first;
        let x = self.x.swap(pt.x, Ordering::Relaxed);
        let y = self.y.swap(pt.y, Ordering::Relaxed);
        let moved = first || (x, y) != (pt.x, pt.y);
        if moved && self.good.load(Ordering::Relaxed) && SHELF.load(Ordering::Relaxed) {
            self.tx.send(AppEvent::Shelf(News::Over { x: pt.x, y: pt.y, convert: self.convert.load(Ordering::Relaxed) }));
        }
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        // Our own drags (a clipboard card, a file of the shelf) start over the island.
        let files = if dragout::running() { Vec::new() } else { data.as_ref().map(dropped_files).unwrap_or_default() };
        let convert = TOOLS.load(Ordering::Relaxed) && files.iter().any(|f| kind_of(f).is_some());
        let shelf = SHELF.load(Ordering::Relaxed);
        let may_move = unsafe { effect.as_ref() }.is_some_and(|e| e.0 & DROPEFFECT_MOVE.0 != 0);
        *dragged() = files.first().map(|f| Dragged { first: f.into(), may_move, ..Dragged::default() });
        self.convert.store(convert, Ordering::Relaxed);
        self.good.store(convert || (shelf && !files.is_empty()), Ordering::Relaxed);
        if convert && !shelf {
            self.tx.send(AppEvent::Tool(tools::News::DragIn));
        }
        self.over(pt, keys, true);
        self.show(effect);
        Ok(())
    }

    fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.over(pt, keys, false);
        self.show(effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.tx.send(AppEvent::Shelf(News::Left));
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.set(effect);
        if !self.good.load(Ordering::Relaxed) {
            return Ok(());
        }
        let files = data.as_ref().map(dropped_files).unwrap_or_default();
        self.tx.send(if SHELF.load(Ordering::Relaxed) {
            AppEvent::Shelf(News::Dropped { files, x: pt.x, y: pt.y, convert: self.convert.load(Ordering::Relaxed) })
        } else {
            AppEvent::Tool(tools::News::Files(files))
        });
        Ok(())
    }
}

/// Lets the island take files.
pub fn accept(hwnd: HWND, tx: EventSender) {
    let (good, convert) = (AtomicBool::new(false), AtomicBool::new(false));
    let target: IDropTarget = Target { tx, good, convert, x: AtomicI32::new(0), y: AtomicI32::new(0), keys: AtomicU32::new(0) }.into();
    if let Err(e) = unsafe { RegisterDragDrop(hwnd, &target) } {
        log::debug(&format!("island: no drops: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_file_is_never_moved() {
        assert_eq!(taken(DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK), DROPEFFECT_COPY);
        assert_eq!(taken(DROPEFFECT_MOVE | DROPEFFECT_LINK), DROPEFFECT_LINK);
        assert_eq!(taken(DROPEFFECT_MOVE), DROPEFFECT_NONE);
    }
}
