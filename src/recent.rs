//! The files opened last, for the Files tab: what Windows itself keeps (the shortcuts in its "Recent" folder; none when the user has
//! turned that off). Read only, and only where they are is looked at.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::Win32::Foundation::MAX_PATH;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, WIN32_FIND_DATAW};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
use windows::core::{HSTRING, Interface, Result};

/// So many are shown.
pub const MOST: usize = 12;
/// At most so many shortcuts are opened at one look: folders and files that are gone are passed over.
const LOOKED_AT: usize = 80;
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct Recent {
    pub name: String,
    pub path: PathBuf,
}

/// Where each shortcut led when it was written at that time.
#[derive(Default)]
pub struct Known(HashMap<PathBuf, (SystemTime, Option<PathBuf>)>);

/// Windows' own folder of them.
pub fn folder() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join(r"Microsoft\Windows\Recent"))
}

fn target(link: &Path) -> Result<PathBuf> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.cast::<IPersistFile>()?.Load(&HSTRING::from(link.as_os_str()), STGM_READ)?;
        let mut path = [0u16; 4 * MAX_PATH as usize];
        let mut found = WIN32_FIND_DATAW::default();
        l.GetPath(&mut path, &mut found, SLGP_RAWPATH.0 as u32)?;
        let end = path.iter().position(|c| *c == 0).unwrap_or(0);
        Ok(PathBuf::from(String::from_utf16_lossy(&path[..end])))
    }
}

/// On a drive of this PC: a server that is away would hold everything up.
fn is_here(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let b = text.as_bytes();
    b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(unsafe { GetDriveTypeW(&HSTRING::from(&text[..3])) }, DRIVE_REMOVABLE | DRIVE_FIXED)
}

/// The files of `folder`'s shortcuts, the last one first. COM has to be there on this thread.
pub fn read(folder: &Path, known: &mut Known) -> Vec<Recent> {
    let mut links: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(folder)
        .map(|d| d.flatten().map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH), e.path())).collect())
        .unwrap_or_default();
    links.retain(|(_, p)| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")));
    links.sort_by(|a, b| b.0.cmp(&a.0));
    links.truncate(LOOKED_AT);
    known.0.retain(|p, _| links.iter().any(|(_, l)| l == p));
    let mut out: Vec<Recent> = Vec::new();
    for (at, link) in links {
        if out.len() == MOST {
            break;
        }
        let to = match known.0.get(&link) {
            Some((then, to)) if *then == at => to.clone(),
            _ => {
                let to = target(&link).ok().filter(|p| is_here(p));
                known.0.insert(link, (at, to.clone()));
                to
            }
        };
        let Some(path) = to.filter(|p| p.is_file()) else { continue };
        let same = |r: &Recent| r.path.to_string_lossy().to_lowercase() == path.to_string_lossy().to_lowercase();
        if out.iter().any(same) {
            continue;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        out.push(Recent { name, path });
    }
    out
}

/// A picture for the kind of file its name says.
pub fn glyph(path: &Path) -> char {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "heic" | "avif" | "svg" | "psd" => '\u{E91B}',
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "opus" | "aac" => '\u{E8D6}',
        "mp4" | "mkv" | "mov" | "avi" | "webm" => '\u{E714}',
        "zip" | "7z" | "rar" | "tar" | "gz" => '\u{F012}',
        "pdf" => '\u{EA90}',
        _ => '\u{E8A5}',
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn link(at: &Path, to: &Path) {
        unsafe {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            l.SetPath(&HSTRING::from(to.as_os_str())).unwrap();
            l.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(at.as_os_str()), true).unwrap();
        }
    }

    #[test]
    fn the_last_opened_file_comes_first_without_folders_and_doubles() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        let dir = std::env::temp_dir().join(format!("wyspa-recent-{}", std::process::id()));
        let (links, files) = (dir.join("links"), dir.join("files"));
        std::fs::create_dir_all(&links).unwrap();
        std::fs::create_dir_all(files.join("folder")).unwrap();
        for f in ["old zażółć.txt", "new.png", "gone.txt"] {
            std::fs::write(files.join(f), "x").unwrap();
        }
        let made = ["old zażółć.txt", "gone.txt", "folder", "new.png"];
        let start = SystemTime::now() - Duration::from_secs(1000);
        for (i, f) in made.iter().enumerate() {
            let l = links.join(format!("{i}.lnk"));
            link(&l, &files.join(f));
            std::fs::File::options().write(true).open(&l).unwrap().set_modified(start + Duration::from_secs(i as u64)).unwrap();
        }
        link(&links.join("again.lnk"), &files.join("new.png"));
        std::fs::remove_file(files.join("gone.txt")).unwrap();
        let mut known = Known::default();
        let names = |k: &mut Known| read(&links, k).into_iter().map(|r| r.name).collect::<Vec<_>>();
        assert_eq!(names(&mut known), ["new.png", "old zażółć.txt"]);
        // Remembered, but still looked for.
        std::fs::remove_file(files.join("new.png")).unwrap();
        assert_eq!(names(&mut known), ["old zażółć.txt"]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(names(&mut known).is_empty(), "Windows keeps none");
    }

    #[test]
    fn a_server_is_not_asked() {
        assert!(!is_here(Path::new(r"\\server\share\a.txt")));
        assert!(!is_here(Path::new("")) && !is_here(Path::new("ż:")));
    }
}
