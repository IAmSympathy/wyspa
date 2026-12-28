//! Files dropped on one of the folders the island shows: copied or moved there by Windows itself (`IFileOperation`, as Explorer does it:
//! its own questions, its own window with Cancel, and Undo in Explorer). The island shows how far it is.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMMKDIR, FOF_RENAMEONCOLLISION, FOFX_ADDUNDORECORD, FOFX_SHOWELEVATIONPROMPT, FileOperation, IFileOperation, IFileOperationProgressSink,
    IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, Result, implement};

use crate::log;

/// One that runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    id: u64,
    pub moves: bool,
    pub dest: PathBuf,
    pub percent: Option<u32>,
}

static RUNNING: Mutex<Vec<Running>> = Mutex::new(Vec::new());

fn list() -> std::sync::MutexGuard<'static, Vec<Running>> {
    RUNNING.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn running() -> Vec<Running> {
    list().clone()
}

/// How far the files are, told by Windows.
#[implement(IFileOperationProgressSink)]
struct Sink {
    id: u64,
    last: AtomicU32,
}

impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn UpdateProgress(&self, total: u32, so_far: u32) -> Result<()> {
        if total > 0 {
            let v = (u64::from(so_far) * 100 / u64::from(total)).min(100) as u32;
            if self.last.swap(v, Ordering::Relaxed) != v
                && let Some(r) = list().iter_mut().find(|r| r.id == self.id)
            {
                r.percent = Some(v);
            }
        }
        Ok(())
    }
    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}

fn same(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().trim_end_matches('\\').to_lowercase() == b.to_string_lossy().trim_end_matches('\\').to_lowercase()
}

fn lies_in(file: &Path, folder: &Path) -> bool {
    file.parent().is_some_and(|p| same(p, folder))
}

/// Without a key files are moved on their own drive and copied to another, as in Explorer; Ctrl copies, Shift moves. A source that
/// lets nothing be taken away (`may_move`) is always copied.
pub fn moves(first: &Path, dest: &Path, ctrl: bool, shift: bool, may_move: bool) -> bool {
    let drive = |p: &Path| p.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    may_move && !ctrl && (shift || (drive(first).is_some() && drive(first) == drive(dest)))
}

/// Which of `files` there is something to do for: a folder does not go into itself, and what lies there already is not moved there.
fn wanted(files: &[String], dest: &Path, moves: bool) -> Vec<PathBuf> {
    files.iter().map(PathBuf::from).filter(|f| !same(f, dest) && !(moves && lies_in(f, dest))).collect()
}

/// Whether all of it was done.
fn run(id: u64, files: &[PathBuf], dest: &Path, moves: bool) -> Result<bool> {
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        let mut flags = FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR | FOFX_ADDUNDORECORD | FOFX_SHOWELEVATIONPROMPT;
        if files.iter().all(|f| lies_in(f, dest)) {
            // Copied beside itself: "… - Copy".
            flags |= FOF_RENAMEONCOLLISION;
        }
        op.SetOperationFlags(FILEOPERATION_FLAGS(flags.0))?;
        let sink: IFileOperationProgressSink = Sink { id, last: AtomicU32::new(u32::MAX) }.into();
        let token = op.Advise(&sink)?;
        let to: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(dest.as_os_str()), None)?;
        for f in files {
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(f.as_os_str()), None)?;
            if moves { op.MoveItem(&item, &to, None, None)? } else { op.CopyItem(&item, &to, None, None)? }
        }
        let done = op.PerformOperations();
        let _ = op.Unadvise(token);
        done?;
        Ok(!op.GetAnyOperationsAborted()?.as_bool())
    }
}

/// What was done, for the island to say.
#[derive(Clone, Debug, PartialEq)]
pub struct Ended {
    pub moves: bool,
    pub dest: PathBuf,
    /// The names of what is there now.
    pub names: Vec<String>,
}

/// Copies or moves `files` into `dest` in the background; `ended` hears of it when all went well.
pub fn start(files: &[String], dest: PathBuf, moves: bool, ended: impl FnOnce(Ended) + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let files = wanted(files, &dest, moves);
    if files.is_empty() {
        return None;
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    list().push(Running { id, moves, dest: dest.clone(), percent: None });
    let spawned = std::thread::Builder::new().name("transfer".into()).spawn(move || {
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let done = run(id, &files, &dest, moves);
        list().retain(|r| r.id != id);
        match done {
            Ok(true) => {
                let names = files.iter().filter_map(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
                ended(Ended { moves, dest, names });
            }
            // (Windows has said what was wrong)
            Ok(false) => {}
            Err(e) => log::debug(&format!("files dropped on a folder: {}", e.code())),
        }
        if com {
            unsafe { CoUninitialize() };
        }
    });
    spawned
        .inspect_err(|e| {
            list().retain(|r| r.id != id);
            log::debug(&format!("transfer thread failed: {e}"));
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn files_are_moved_or_copied_as_in_explorer() {
        let (c, c2, d) = (Path::new("C:\\a.txt"), Path::new("c:\\Users"), Path::new("D:\\"));
        assert!(moves(c, c2, false, false, true), "the same drive");
        assert!(!moves(c, d, false, false, true), "another drive");
        assert!(!moves(c, c2, true, false, true) && moves(c, d, false, true, true), "Ctrl copies, Shift moves");
        assert!(!moves(c, c2, false, true, false), "it may not be taken away");
        assert!(moves(Path::new(r"\\pc\share\a"), Path::new(r"\\PC\Share\b"), false, false, true));
    }

    #[test]
    fn a_folder_does_not_go_into_itself() {
        let files = ["D:\\Work".to_string(), "D:\\a.txt".into(), "C:\\b.txt".into()];
        assert_eq!(wanted(&files, Path::new("d:\\work\\"), true), [PathBuf::from("D:\\a.txt"), PathBuf::from("C:\\b.txt")]);
        assert_eq!(wanted(&files, Path::new("D:\\"), true), [PathBuf::from("C:\\b.txt")], "they are there");
        assert_eq!(wanted(&files, Path::new("D:\\"), false).len(), 3, "a copy beside itself is one to make");
    }

    #[test]
    fn dropped_files_get_there() {
        let dir = std::env::temp_dir().join(format!("wyspa-transfer-{}", std::process::id()));
        let (from, to) = (dir.join("from"), dir.join("do zażółć"));
        std::fs::create_dir_all(from.join("folder")).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("a.txt"), "a").unwrap();
        std::fs::write(from.join("folder/b.txt"), "b").unwrap();
        let go = |files: &[PathBuf], dest: &Path, moves: bool| {
            let files: Vec<String> = files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
            let (tx, rx) = channel();
            let t = start(&files, dest.to_path_buf(), moves, move |e| tx.send(e).unwrap());
            t.map(|t| t.join().unwrap());
            rx.try_recv().ok()
        };
        let ended = go(&[from.join("a.txt"), from.join("folder")], &to, false).unwrap();
        assert_eq!(ended.names, ["a.txt", "folder"]);
        assert!(to.join("a.txt").is_file() && to.join("folder/b.txt").is_file() && from.join("a.txt").is_file());
        // Beside itself: another name, nothing asked.
        go(&[to.join("a.txt")], &to, false).unwrap();
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 3);
        let up = dir.join("moved");
        std::fs::create_dir_all(&up).unwrap();
        assert!(go(&[from.join("folder")], &up, true).unwrap().moves);
        assert!(up.join("folder/b.txt").is_file() && !from.join("folder").exists());
        assert!(go(&[up.join("folder")], &up, true).is_none(), "nothing to do");
        assert!(running().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
