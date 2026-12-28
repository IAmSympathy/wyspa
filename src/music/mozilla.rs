//! Firefox and the browsers made from it (Zen, LibreWolf, Floorp, ...). To Windows' media controls they don't say their name but a
//! hash of the folder they are installed in: CityHash64, version 1.0 (Google, MIT licence), of its path. So the program behind such
//! an id is found by hashing the folders of the programs that run.

use std::collections::HashMap;
use std::sync::Mutex;

/// The names of the browsers looked for so far, by their hashes; None: not found.
static NAMES: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);

/// The programs of the known ones, for an id that no folder explains.
const KNOWN: [&str; 6] = ["firefox", "zen", "librewolf", "waterfox", "floorp", "mullvadbrowser"];

pub fn is_hash(app_id: &str) -> bool {
    app_id.len() == 16 && app_id.chars().all(|c| c.is_ascii_hexdigit())
}

/// What a browser in `folder` calls itself.
fn id_of(folder: &str) -> String {
    let bytes: Vec<u8> = folder.encode_utf16().flat_map(u16::to_le_bytes).collect();
    format!("{:016X}", city_hash(&bytes))
}

/// Whether the program at `path` is the browser that calls itself `app_id`.
pub fn is_at(path: &str, app_id: &str) -> bool {
    path.rsplit_once('\\').is_some_and(|(folder, _)| id_of(folder).eq_ignore_ascii_case(app_id))
}

/// Whether the program at `path` is a browser of the family.
fn is_known(path: &str) -> bool {
    let exe = path.rsplit('\\').next().unwrap_or(path).to_ascii_lowercase();
    exe.strip_suffix(".exe").is_some_and(|stem| KNOWN.contains(&stem))
}

/// The one of `all` that calls itself `app_id`. When no folder has that hash (it is told otherwise in the browser's settings, or
/// written in other letters), a browser of the family stands for it.
pub fn find<'a, T>(all: &'a [T], app_id: &str, path: impl Fn(&T) -> &str) -> Option<&'a T> {
    all.iter().find(|t| is_at(path(t), app_id)).or_else(|| all.iter().find(|t| is_known(path(t))))
}

/// Finds the browser's name among the programs that run, for `name`. Looks once for each.
pub fn learn(app_id: &str) {
    let key = app_id.to_ascii_uppercase();
    if !is_hash(app_id) || NAMES.lock().is_ok_and(|n| n.as_ref().is_some_and(|n| n.contains_key(&key))) {
        return;
    }
    let paths: Vec<String> = super::ears::processes().into_iter().filter_map(|p| crate::taskmgr::sys::exe_path(p.id)).collect();
    let name = find(&paths, app_id, |p| p).map(|path| {
        let said = crate::taskmgr::sys::file_description(path).filter(|d| !d.trim().is_empty());
        said.unwrap_or_else(|| super::panel::app_name(path))
    });
    if let Ok(mut names) = NAMES.lock() {
        names.get_or_insert_default().insert(key, name);
    }
}

/// The browser's name, once `learn` found it.
pub fn name(app_id: &str) -> Option<String> {
    NAMES.lock().ok()?.as_ref()?.get(&app_id.to_ascii_uppercase())?.clone()
}

const K0: u64 = 0xc3a5_c85c_97cb_3127;
const K1: u64 = 0xb492_b66f_be98_f273;
const K2: u64 = 0x9ae1_6a3b_2f90_404f;
const K3: u64 = 0xc949_d7c7_509e_6557;

fn u64_at(s: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(s[at..at + 8].try_into().unwrap_or_default())
}

fn mix(v: u64) -> u64 {
    v ^ (v >> 47)
}

fn both(u: u64, v: u64) -> u64 {
    const M: u64 = 0x9ddf_ea08_eb38_2d69;
    let a = mix((u ^ v).wrapping_mul(M));
    mix((v ^ a).wrapping_mul(M)).wrapping_mul(M)
}

/// 32 bytes and two seeds.
fn weak(s: &[u8], a: u64, b: u64) -> (u64, u64) {
    let (w, x, y, z) = (u64_at(s, 0), u64_at(s, 8), u64_at(s, 16), u64_at(s, 24));
    let a = a.wrapping_add(w);
    let b = b.wrapping_add(a).wrapping_add(z).rotate_right(21);
    let c = a.wrapping_add(x).wrapping_add(y);
    (c.wrapping_add(z), b.wrapping_add(c.rotate_right(44)).wrapping_add(a))
}

fn city_hash(s: &[u8]) -> u64 {
    let n = s.len();
    let len = n as u64;
    match n {
        0 => K2,
        1..4 => {
            let y = s[0] as u64 + ((s[n / 2] as u64) << 8);
            let z = len + ((s[n - 1] as u64) << 2);
            mix(y.wrapping_mul(K2) ^ z.wrapping_mul(K3)).wrapping_mul(K2)
        }
        4..=8 => {
            let half = |at: usize| u32::from_le_bytes(s[at..at + 4].try_into().unwrap_or_default()) as u64;
            both(len + (half(0) << 3), half(n - 4))
        }
        9..=16 => {
            let (a, b) = (u64_at(s, 0), u64_at(s, n - 8));
            both(a, b.wrapping_add(len).rotate_right(n as u32)) ^ b
        }
        17..=32 => {
            let a = u64_at(s, 0).wrapping_mul(K1);
            let b = u64_at(s, 8);
            let c = u64_at(s, n - 8).wrapping_mul(K2);
            let d = u64_at(s, n - 16).wrapping_mul(K0);
            let u = a.wrapping_sub(b).rotate_right(43).wrapping_add(c.rotate_right(30)).wrapping_add(d);
            both(u, a.wrapping_add((b ^ K3).rotate_right(20)).wrapping_sub(c).wrapping_add(len))
        }
        33..=64 => {
            // The first and the last 32 bytes.
            let part = |a: u64, at: usize, z: u64| {
                let mut a = a;
                let b = a.wrapping_add(z).rotate_right(52);
                let mut c = a.rotate_right(37);
                a = a.wrapping_add(u64_at(s, at + 8));
                c = c.wrapping_add(a.rotate_right(7));
                a = a.wrapping_add(u64_at(s, at + 16));
                (a.wrapping_add(z), b.wrapping_add(a.rotate_right(31)).wrapping_add(c))
            };
            let first = u64_at(s, 0).wrapping_add(len.wrapping_add(u64_at(s, n - 16)).wrapping_mul(K0));
            let (vf, vs) = part(first, 0, u64_at(s, 24));
            let (wf, ws) = part(u64_at(s, 16).wrapping_add(u64_at(s, n - 32)), n - 32, u64_at(s, n - 8));
            let r = mix(vf.wrapping_add(ws).wrapping_mul(K2).wrapping_add(wf.wrapping_add(vs).wrapping_mul(K0)));
            mix(r.wrapping_mul(K0).wrapping_add(vs)).wrapping_mul(K2)
        }
        _ => {
            let y = u64_at(s, n - 16) ^ K1;
            let mut v = weak(&s[n - 64..], len, y);
            let mut w = weak(&s[n - 32..], len.wrapping_mul(K1), K0);
            let mut z = (u64_at(s, n - 56) ^ K0).wrapping_add(mix(v.1).wrapping_mul(K1));
            let mut x = z.wrapping_add(u64_at(s, 0)).rotate_right(39).wrapping_mul(K1);
            let mut y = y.rotate_right(33).wrapping_mul(K1);
            // Whole blocks of 64; the rest was in the ends above.
            for s in s[..(n - 1) & !63].chunks_exact(64) {
                x = x.wrapping_add(y).wrapping_add(v.0).wrapping_add(u64_at(s, 16)).rotate_right(37).wrapping_mul(K1);
                y = y.wrapping_add(v.1).wrapping_add(u64_at(s, 48)).rotate_right(42).wrapping_mul(K1);
                x ^= w.1;
                y ^= v.0;
                z = (z ^ w.0).rotate_right(33);
                v = weak(s, v.1.wrapping_mul(K1), x.wrapping_add(w.0));
                w = weak(&s[32..], z.wrapping_add(w.1), y);
                std::mem::swap(&mut z, &mut x);
            }
            both(both(v.0, w.0).wrapping_add(mix(y).wrapping_mul(K1)).wrapping_add(z), both(v.1, w.1).wrapping_add(x))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browsers_folder_gives_its_id() {
        // As Mozilla's own CityHash says, one of every length it treats differently.
        for (folder, id) in [
            (r"C:\Program Files\Mozilla Firefox", "308046B0AF4A39CB"),
            (r"C:\Program Files (x86)\Mozilla Firefox", "E7CF176E110C211B"),
            (r"C:\Program Files\Mozilla Firefox Beta", "E240B46E058328DD"),
            (r"C:\Program Files\Zen Browser", "F0DC299D809B9700"),
            (r"C:\Zen", "455E07591E6F6468"),
            (r"C:\Apps\Zen", "0AD17D0E160BC856"),
            (r"C:\Users\someone\AppData\Local\Programs\A long folder for Zen Browser\with more", "8FBB8CCAD20F1D6C"),
        ] {
            assert_eq!(id_of(folder), id, "{folder}");
        }
        assert!(is_at(r"C:\Program Files\Zen Browser\zen.exe", "f0dc299d809b9700"));
        assert!(!is_at(r"C:\Program Files\Mozilla Firefox\firefox.exe", "F0DC299D809B9700") && !is_at("zen.exe", "F0DC299D809B9700"));
    }

    #[test]
    fn the_right_one_of_several_browsers_is_found() {
        let (fox, zen, other) = (r"C:\Program Files\Mozilla Firefox\firefox.exe", r"C:\Program Files\Zen Browser\zen.exe", r"C:\Games\game.exe");
        let found = |all: &[&'static str], id| find(all, id, |p| p).copied();
        assert_eq!(found(&[other, fox, zen], "F0DC299D809B9700"), Some(zen));
        assert_eq!(found(&[other, zen, fox], "308046B0AF4A39CB"), Some(fox));
        assert_eq!(found(&[other, r"D:\Zen\zen.exe"], "0123456789ABCDEF"), Some(r"D:\Zen\zen.exe"), "its id is told otherwise");
        assert_eq!(found(&[other], "F0DC299D809B9700"), None);
    }
}
