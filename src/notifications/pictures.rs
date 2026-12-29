//! Where the picture a notification names is: a file on this PC or an
//! address on the internet.

use std::path::PathBuf;

/// `src` as a file's path or an `http` address; None for what isn't either.
pub fn resolve(src: &str, aumid: &str) -> Option<String> {
    let lower = src.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Some(src.to_string());
    }
    if lower.starts_with("file:///") {
        return Some(unescape(&src[8..]).replace('/', "\\"));
    }
    let family = aumid.split_once('!').map(|(f, _)| f).filter(|f| crate::taskbar::pins::valid_app_id(f) && !f.contains(['\\', '/']));
    if lower.starts_with("ms-appdata:///") {
        let (store, rest) = src[14..].split_once('/')?;
        let folder = match store.to_ascii_lowercase().as_str() {
            "local" => "LocalState",
            "temp" => "TempState",
            "roaming" => "RoamingState",
            _ => return None,
        };
        let data = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Packages").join(family?).join(folder);
        return inside(data, rest);
    }
    if lower.starts_with("ms-appx:///") {
        return inside(super::activate::package_folder(family?)?, &src[11..]);
    }
    let b = src.as_bytes();
    (b.len() > 3 && b[0].is_ascii_alphabetic() && &src[1..3] == ":\\").then(|| src.to_string())
}

/// `rest` under `folder`, which it may not leave.
fn inside(folder: PathBuf, rest: &str) -> Option<String> {
    let mut out = folder;
    for part in unescape(rest).split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            p if p.contains(':') => return None,
            p => out.push(p),
        }
    }
    out.to_str().map(str::to_string)
}

/// `%20` and the like taken back to what they stand for.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let code = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        match code {
            Some(c) => {
                out.push(c);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_and_addresses_are_told_apart() {
        assert_eq!(resolve("file:///C:/Users/a%20b/%C3%A9.png", "x").as_deref(), Some(r"C:\Users\a b\é.png"));
        assert_eq!(resolve("https://a.b/p.png", "x").as_deref(), Some("https://a.b/p.png"));
        assert_eq!(resolve(r"C:\p.png", "x").as_deref(), Some(r"C:\p.png"));
        assert_eq!(resolve("p.png", "x"), None);
        assert_eq!(resolve(r"\\server\share\p.png", "x"), None);
    }

    #[test]
    fn an_apps_own_data_is_never_left() {
        let got = resolve("ms-appdata:///local/a/b.png", "Fam_1!App").expect("a path");
        assert!(got.ends_with(r"Packages\Fam_1\LocalState\a\b.png"), "{got}");
        assert_eq!(resolve("ms-appdata:///local/../../x", "Fam_1!App"), None);
        assert_eq!(resolve("ms-appdata:///local/a.png", "NotPackaged"), None);
    }
}
