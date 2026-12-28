//! This program as rustyfiles installed it: `<add-ons>\wyspa\<version>\wyspa.exe`, with `installed.json` beside the version folders naming
//! the one in use and a junction `current` that leads to it.
//!
//! rustyfiles puts a new version beside the running one and does not start it. So the island looks for it and hands over to it; else the old
//! one would go on, and be started with Windows again, until somebody opened the new one.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The program `installed.json` in an add-on's folder names.
pub fn program(home: &Path) -> Option<PathBuf> {
    #[derive(serde::Deserialize)]
    struct Installed {
        version: String,
        exe: String,
    }
    let i: Installed = serde_json::from_str(&std::fs::read_to_string(home.join("installed.json")).ok()?).ok()?;
    // (plain names only: nothing outside the add-on's folder)
    let plain = |s: &str| !s.is_empty() && !s.contains(['/', '\\', ':']) && s != "." && s != "..";
    if !plain(&i.version) || !plain(&i.exe) {
        return None;
    }
    Some(home.join(i.version).join(i.exe)).filter(|p| p.is_file())
}

/// What `installed.json` in the add-on's folder names, when it is another program than `own`.
fn other_than(own: &Path) -> Option<PathBuf> {
    let own = own.canonicalize().ok()?;
    let there = program(own.parent()?.parent()?)?.canonicalize().ok()?;
    (there != own).then_some(there)
}

static OWN: OnceLock<PathBuf> = OnceLock::new();

/// Notes which file this process was started from, at its start: started through `current`, its path leads to the new version later.
pub fn note_own() {
    if let Some(own) = std::env::current_exe().ok().and_then(|e| e.canonicalize().ok()) {
        let _ = OWN.set(own);
    }
}

/// The version to hand over to.
pub fn newer() -> Option<PathBuf> {
    other_than(OWN.get()?).map(|p| plain_path(&p))
}

/// Without the `\\?\` that `canonicalize` puts in front.
fn plain_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

/// The path of `own` that stays the same over updates: through `current`, where that leads to it.
pub fn steady(own: &Path) -> PathBuf {
    let through = || {
        let real = own.canonicalize().ok()?;
        let link = plain_path(real.parent()?.parent()?).join("current").join(real.file_name()?);
        (link.canonicalize().ok()? == real).then_some(link)
    };
    through().unwrap_or_else(|| own.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_over_to_the_version_rustyfiles_names_and_to_nothing_else() {
        let home = std::env::temp_dir().join(format!("wyspa-installed-{}", std::process::id()));
        let exe = |v: &str| home.join(v).join("wyspa.exe");
        for v in ["0.1.0", "0.2.0"] {
            std::fs::create_dir_all(home.join(v)).unwrap();
            std::fs::write(exe(v), b"MZ").unwrap();
        }
        let old = exe("0.1.0");
        assert_eq!(other_than(&old), None, "not installed by rustyfiles");
        let say = |s: &str| std::fs::write(home.join("installed.json"), s).unwrap();
        say(r#"{"version":"0.1.0","exe":"wyspa.exe"}"#);
        assert_eq!(other_than(&old), None);
        say(r#"{"version":"0.2.0","exe":"wyspa.exe"}"#);
        assert_eq!(other_than(&old).map(|p| plain_path(&p)), exe("0.2.0").canonicalize().ok().map(|p| plain_path(&p)));
        assert_eq!(other_than(&exe("0.2.0")), None, "the new one stays");
        for bad in ["", r#"{"version":"0.3.0","exe":"wyspa.exe"}"#, r#"{"version":"..","exe":"x.exe"}"#, r#"{"version":"0.2.0","exe":"..\\0.2.0\\wyspa.exe"}"#] {
            say(bad);
            assert_eq!(other_than(&old), None, "{bad}");
        }
        assert_eq!(steady(&old), old, "no `current` there");
        std::fs::remove_dir_all(&home).unwrap();
    }
}
