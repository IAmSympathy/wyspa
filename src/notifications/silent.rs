//! Whether an app sent a notification silently (`<audio silent="true"/>`).
//! What Windows lets apps read of a notification doesn't say, so this looks
//! at the notification itself, in the database Windows keeps them in. It is
//! only read, never written, with the SQLite that is part of Windows.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

type Handle = *mut c_void;

windows::core::link!("winsqlite3.dll" "system" fn sqlite3_open_v2(file: *const c_char, db: *mut Handle, flags: c_int, vfs: *const c_char) -> c_int);
windows::core::link!("winsqlite3.dll" "system" fn sqlite3_close_v2(db: Handle) -> c_int);
windows::core::link!("winsqlite3.dll" "system" fn sqlite3_busy_timeout(db: Handle, ms: c_int) -> c_int);
windows::core::link!("winsqlite3.dll" "system" fn sqlite3_errmsg(db: Handle) -> *const c_char);
windows::core::link!("winsqlite3.dll" "system" fn sqlite3_prepare_v2(db: Handle, sql: *const c_char, len: c_int, stmt: *mut Handle, tail: *mut *const c_char) -> c_int);
windows::core::link!("winsqlite3.dll" "system" fn sqlite3_bind_int64(stmt: Handle, at: c_int, v: i64) -> c_int);
windows::core::link!("winsqlite3.dll" "system" fn sqlite3_step(stmt: Handle) -> c_int);
windows::core::link!("winsqlite3.dll" "system" fn sqlite3_column_blob(stmt: Handle, col: c_int) -> *const c_void);
windows::core::link!("winsqlite3.dll" "system" fn sqlite3_column_bytes(stmt: Handle, col: c_int) -> c_int);
windows::core::link!("winsqlite3.dll" "system" fn sqlite3_finalize(stmt: Handle) -> c_int);

const OK: c_int = 0;
const ROW: c_int = 100;
const DONE: c_int = 101;
const OPEN_READONLY: c_int = 1;
/// How long to wait while Windows writes.
const BUSY_MS: c_int = 200;

/// `Id` is the one `UserNotification.Id` gives.
const QUERY: &CStr = c"SELECT Payload FROM Notification WHERE Id = ?1 AND Type = 'toast'";

/// What the database says of one notification.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Told {
    Sound,
    Silent,
    /// It isn't in there (yet).
    Nothing,
}

/// Where Windows keeps the notifications.
pub fn database() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"Microsoft\Windows\Notifications\wpndatabase.db"))
}

/// What `db` says of the notification `id`.
pub fn look(db: &Path, id: u32) -> Result<Told, String> {
    let found = payloads(db, id)?;
    Ok(if found.is_empty() {
        Told::Nothing
    } else if found.iter().all(|p| is_silent(&String::from_utf8_lossy(p)) == Some(false)) {
        Told::Sound
    } else {
        // Also when it can't be understood: rather no sound than one the
        // app didn't want.
        Told::Silent
    })
}

/// Whether a toast's XML asks for no sound; None when it isn't a toast's.
fn is_silent(xml: &str) -> Option<bool> {
    // (`<` is written `&lt;` in texts and attributes, so this is the element)
    xml.find("<toast")?;
    let mut rest = xml;
    while let Some(at) = rest.find("<audio") {
        rest = &rest[at + "<audio".len()..];
        if rest.starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>') && attribute(rest, "silent").is_some_and(|v| matches!(v.trim(), "true" | "1")) {
            return Some(true);
        }
    }
    Some(false)
}

/// The value of the attribute `name` in `tag`, what follows an element's name.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        rest = rest.trim_start();
        let end = rest.find(['=', '>', '/'])?;
        if !rest[end..].starts_with('=') {
            return None;
        }
        let key = rest[..end].trim();
        let value = rest[end + 1..].trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, after) = value[1..].split_once(quote)?;
        if key == name {
            return Some(value);
        }
        rest = after;
    }
}

/// Closed when dropped.
struct Db(Handle);

impl Db {
    fn check(&self, code: c_int, wanted: c_int) -> Result<(), String> {
        if code == wanted {
            return Ok(());
        }
        // SQLite's own words, about the file and never what is in it.
        let why = unsafe { sqlite3_errmsg(self.0) };
        let why = if why.is_null() { "".into() } else { unsafe { CStr::from_ptr(why) }.to_string_lossy() };
        Err(format!("SQLite error {code}: {why}"))
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        unsafe { sqlite3_close_v2(self.0) };
    }
}

/// Finalized when dropped.
struct Stmt(Handle);

impl Drop for Stmt {
    fn drop(&mut self) {
        unsafe { sqlite3_finalize(self.0) };
    }
}

/// The notifications with this id, as their apps sent them.
pub(super) fn payloads(db: &Path, id: u32) -> Result<Vec<Vec<u8>>, String> {
    let file = db.to_str().and_then(|p| CString::new(p).ok()).ok_or("the database's path isn't text")?;
    let mut handle = null_mut();
    let opened = unsafe { sqlite3_open_v2(file.as_ptr(), &mut handle, OPEN_READONLY, std::ptr::null()) };
    // (there is a handle to close also when it couldn't be opened)
    let db = Db(handle);
    db.check(opened, OK)?;
    unsafe { sqlite3_busy_timeout(db.0, BUSY_MS) };
    let mut handle = null_mut();
    let prepared = unsafe { sqlite3_prepare_v2(db.0, QUERY.as_ptr(), -1, &mut handle, null_mut()) };
    let stmt = Stmt(handle);
    db.check(prepared, OK)?;
    db.check(unsafe { sqlite3_bind_int64(stmt.0, 1, id.into()) }, OK)?;
    let mut out = Vec::new();
    loop {
        let step = unsafe { sqlite3_step(stmt.0) };
        if step == DONE {
            return Ok(out);
        }
        db.check(step, ROW)?;
        // The pointer first, then its size; both hold until the next step.
        let (p, len) = unsafe { (sqlite3_column_blob(stmt.0, 0), sqlite3_column_bytes(stmt.0, 0)) };
        out.push(if p.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len.max(0) as usize) }.to_vec() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    windows::core::link!("winsqlite3.dll" "system" fn sqlite3_exec(db: Handle, sql: *const c_char, each: *const c_void, arg: *const c_void, error: *mut *mut c_char) -> c_int);

    #[test]
    fn a_toast_is_silent_only_when_its_audio_says_so() {
        let toast = |audio: &str| is_silent(&format!("<toast launch=\"a\"><visual><binding template=\"ToastGeneric\"><text>Hi</text></binding></visual>{audio}</toast>"));
        assert_eq!(toast(""), Some(false));
        assert_eq!(toast("<audio silent=\"true\"/>"), Some(true));
        assert_eq!(toast("<audio silent='true' />"), Some(true));
        assert_eq!(toast("<audio\n  src = \"ms-winsoundevent:Notification.IM\"\n  silent = \"true\"></audio>"), Some(true));
        assert_eq!(toast("<audio silent=\"1\"/>"), Some(true));
        assert_eq!(toast("<audio silent=\"false\"/>"), Some(false));
        assert_eq!(toast("<audio src=\"ms-winsoundevent:Notification.Default\" loop=\"false\"/>"), Some(false));
        assert_eq!(toast("<audio/>"), Some(false));
        assert_eq!(toast("<audio src=\"file:///c:/silent=/a.wav\"/>"), Some(false));
    }

    #[test]
    fn words_about_silence_in_a_text_are_only_words() {
        assert_eq!(is_silent("<toast><text>&lt;audio silent=\"true\"/&gt;</text></toast>"), Some(false));
        assert_eq!(is_silent("<toast><audios silent=\"true\"/></toast>"), Some(false));
    }

    #[test]
    fn what_is_not_a_toast_says_nothing() {
        assert_eq!(is_silent(""), None);
        assert_eq!(is_silent("<tile><visual/></tile>"), None);
    }

    #[test]
    fn the_database_is_asked_by_id() {
        let file = std::env::temp_dir().join(format!("wyspa-silent-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let name = CString::new(file.to_str().unwrap()).unwrap();
        let mut handle = null_mut();
        // 6: to read and write, made when it isn't there.
        assert_eq!(unsafe { sqlite3_open_v2(name.as_ptr(), &mut handle, 6, std::ptr::null()) }, OK);
        let windows = Db(handle);
        // Windows' own is in this mode too: the newest are in a file beside it.
        let made = c"PRAGMA journal_mode = WAL;
            CREATE TABLE Notification (\"Order\" INTEGER PRIMARY KEY, Id INTEGER, Type TEXT, Payload BLOB);
            INSERT INTO Notification (Id, Type, Payload) VALUES
                (1, 'toast', CAST('<toast><audio silent=\"true\"/></toast>' AS BLOB)),
                (2, 'toast', CAST('<toast><visual/></toast>' AS BLOB)),
                (3, 'toast', NULL),
                (4, 'tile', CAST('<tile/>' AS BLOB));";
        assert_eq!(unsafe { sqlite3_exec(windows.0, made.as_ptr(), std::ptr::null(), std::ptr::null(), null_mut()) }, OK);
        assert_eq!(look(&file, 1), Ok(Told::Silent));
        assert_eq!(look(&file, 2), Ok(Told::Sound));
        assert_eq!(look(&file, 3), Ok(Told::Silent), "can't be understood");
        assert_eq!(look(&file, 4), Ok(Told::Nothing));
        assert_eq!(look(&file, 5), Ok(Told::Nothing));
        drop(windows);
        let _ = std::fs::remove_file(&file);
        assert!(look(&file, 1).is_err(), "no database");
        assert!(!file.exists(), "it is never made");
    }
}
