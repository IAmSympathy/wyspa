//! What HyperDownload (rustyfiles' add-on for downloads) is doing now, for the Files tab and the closed island. It is only asked, over
//! the local JSON-RPC it has for rustyfiles, and only while it runs: it is never started and never told to do anything.
//!
//! Its `rpc.json` holds a secret for that; it goes nowhere but to 127.0.0.1, and into no log.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::PWSTR;

/// It answers from memory: longer means that something is wrong.
const PATIENCE: Duration = Duration::from_millis(800);
/// Larger answers are given up.
const MOST: u64 = 4 << 20;

struct Rpc {
    port: u16,
    token: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Download {
    pub name: String,
    /// The file, or the folder of a torrent with several.
    pub path: PathBuf,
    pub total: u64,
    pub done: u64,
    /// Bytes a second.
    pub speed: u64,
}

impl Download {
    pub fn percent(&self) -> Option<u32> {
        (self.total > 0).then(|| (self.done as f64 / self.total as f64 * 100.0).min(100.0) as u32)
    }

    /// Seconds left at this speed.
    pub fn left(&self) -> Option<u64> {
        (self.total > self.done && self.speed > 0).then(|| (self.total - self.done).div_ceil(self.speed))
    }

    fn whole(&self) -> bool {
        self.total > 0 && self.done >= self.total
    }
}

/// What was running at the last look, by its id there.
#[derive(Default)]
pub struct Known(HashMap<String, Download>);

impl Known {
    pub fn running(&self) -> impl Iterator<Item = &Download> {
        // (a torrent that only gives is not one to wait for)
        self.0.values().filter(|d| !d.whole())
    }
}

pub fn folder() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"rustyfiles\hyperdownload"))
}

/// Whether process `pid` is HyperDownload: its file outlives it, and the secret is for nobody else.
fn is_it(pid: u32) -> bool {
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut name = [0u16; 1024];
        let mut len = name.len() as u32;
        let got = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(name.as_mut_ptr()), &mut len);
        let _ = CloseHandle(p);
        got.is_ok() && Path::new(&String::from_utf16_lossy(&name[..len as usize])).file_name().is_some_and(|n| n.eq_ignore_ascii_case("hyperdownload.exe"))
    }
}

fn rpc_in(folder: &Path) -> Option<Rpc> {
    let v: Value = serde_json::from_slice(&std::fs::read(folder.join("rpc.json")).ok()?).ok()?;
    if !is_it(v.get("pid")?.as_u64()?.try_into().ok()?) {
        return None;
    }
    Some(Rpc { port: v.get("port")?.as_u64()?.try_into().ok()?, token: v.get("token")?.as_str()?.into() })
}

impl Rpc {
    /// None: no answer, or a refusal.
    fn call(&self, method: &str, more: &[Value]) -> Option<Value> {
        let mut params = vec![json!(format!("token:{}", self.token))];
        params.extend_from_slice(more);
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
        let mut s = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], self.port)), PATIENCE).ok()?;
        s.set_read_timeout(Some(PATIENCE)).ok()?;
        s.set_write_timeout(Some(PATIENCE)).ok()?;
        // (1.0: the answer comes in one piece and ends with the connection)
        let head = format!(
            "POST /jsonrpc HTTP/1.0\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.port,
            body.len()
        );
        s.write_all(head.as_bytes()).ok()?;
        s.write_all(body.as_bytes()).ok()?;
        let mut answer = Vec::new();
        // (some close without a goodbye: what came counts)
        let _ = s.take(MOST).read_to_end(&mut answer);
        result_of(&answer)
    }
}

fn result_of(answer: &[u8]) -> Option<Value> {
    let start = answer.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let mut v: Value = serde_json::from_slice(&answer[start..]).ok()?;
    v.get_mut("result").map(Value::take)
}

/// A download as aria2's answers tell it. None: nothing to show yet (a magnet link that still looks for what it is).
fn download_of(v: &Value) -> Option<(String, Download)> {
    let gid = v.get("gid")?.as_str()?.to_string();
    let num = |k: &str| v.get(k).and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or(0);
    let text = |p: &str| v.pointer(p).and_then(Value::as_str).filter(|s| !s.is_empty());
    let path = match (text("/bittorrent/info/name"), text("/dir")) {
        (Some(name), Some(dir)) => Path::new(dir).join(name),
        _ => PathBuf::from(text("/files/0/path").filter(|p| !p.starts_with("[METADATA]"))?),
    };
    let name = path.file_name()?.to_string_lossy().into_owned();
    Some((gid, Download { name, path, total: num("totalLength"), done: num("completedLength"), speed: num("downloadSpeed") }))
}

/// Brings `known` in line with the HyperDownload of `folder`; returns those that have ended well since the last look.
pub fn look(folder: &Path, known: &mut Known) -> Vec<Download> {
    let now = rpc_in(folder).and_then(|r| Some((r.call("aria2.tellActive", &[])?, r)));
    let Some((active, rpc)) = now else {
        known.0.clear();
        return Vec::new();
    };
    let active: HashMap<String, Download> = active.as_array().into_iter().flatten().filter_map(download_of).collect();
    let mut ended = Vec::new();
    for (gid, was) in std::mem::take(&mut known.0) {
        if was.whole() {
            continue;
        }
        match active.get(&gid) {
            Some(d) if d.whole() => ended.push(d.clone()),
            Some(_) => {}
            // Gone from the list: ended, paused, stopped or failed. rustyfiles may already have taken the result away: then the
            // file tells (an unfinished one has another name).
            None => {
                let status = rpc.call("aria2.tellStatus", &[json!(gid)]);
                let said = status.as_ref().and_then(|v| v.get("status")).and_then(Value::as_str);
                match said {
                    Some("complete") => ended.push(status.as_ref().and_then(download_of).map_or(was, |(_, d)| d)),
                    Some(_) => {}
                    None if std::fs::metadata(&was.path).is_ok_and(|m| m.is_file() && was.total > 0 && m.len() == was.total) => ended.push(was),
                    None => {}
                }
            }
        }
    }
    known.0 = active;
    ended
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::time::Instant;

    #[test]
    fn an_answer_is_read_and_a_refusal_is_none() {
        assert_eq!(result_of(b"HTTP/1.1 200 OK\r\nA: b\r\n\r\n{\"id\":1,\"result\":[1]}"), Some(json!([1])));
        assert_eq!(result_of(b"HTTP/1.1 400 Bad\r\n\r\n{\"id\":1,\"error\":{\"code\":1}}"), None);
        assert_eq!(result_of(b"HTTP/1.1 200 OK\r\n"), None);
        assert_eq!(result_of(b""), None);
    }

    #[test]
    fn a_download_says_its_name_and_what_is_left() {
        let v = json!({"gid": "a1", "totalLength": "1000", "completedLength": "250", "downloadSpeed": "100", "files": [{"path": "D:/Down/movie.mkv"}]});
        let (gid, d) = download_of(&v).unwrap();
        assert_eq!((gid.as_str(), d.name.as_str(), d.percent(), d.left()), ("a1", "movie.mkv", Some(25), Some(8)));
        let torrent = json!({"gid": "b", "dir": "D:/Down", "bittorrent": {"info": {"name": "Album"}}, "files": [{"path": "D:/Down/Album/1.flac"}]});
        let d = download_of(&torrent).unwrap().1;
        assert_eq!((d.path, d.name.as_str(), d.total), (PathBuf::from("D:/Down").join("Album"), "Album", 0));
        assert!(download_of(&json!({"gid": "c", "files": [{"path": "[METADATA]x"}]})).is_none(), "a magnet link that still looks");
        assert!(download_of(&json!({"gid": "d", "files": []})).is_none());
        assert_eq!(Download { total: 0, done: 5, speed: 0, ..Download::default() }.percent(), None);
        assert_eq!(Download { total: 10, done: 5, speed: 0, ..Download::default() }.left(), None, "stands still");
    }

    #[test]
    fn nobody_else_is_told_the_secret() {
        let dir = std::env::temp_dir().join(format!("wyspa-rpc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A process that lives, but is another program.
        std::fs::write(dir.join("rpc.json"), json!({"port": 1, "token": "t", "pid": std::process::id()}).to_string()).unwrap();
        assert!(rpc_in(&dir).is_none());
        std::fs::write(dir.join("rpc.json"), "{").unwrap();
        assert!(rpc_in(&dir).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(look(&dir, &mut Known::default()).is_empty());
    }

    /// With the installed add-on, in folders of its own (the user's downloads are not touched).
    #[test]
    #[ignore = "starts HyperDownload"]
    fn a_real_download_is_followed_to_its_end() {
        let exe = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join(r"rustyfiles-addons\hyperdownload\current\hyperdownload.exe");
        let tmp = std::env::temp_dir().join(format!("wyspa-hd-{}", std::process::id()));
        let out = tmp.join("out");
        std::fs::create_dir_all(&out).unwrap();
        // A slow server: 3 MB in about three seconds.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut c in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut line = String::new();
                    let mut r = BufReader::new(c.try_clone().unwrap());
                    while r.read_line(&mut line).unwrap_or(0) > 2 {
                        line.clear();
                    }
                    let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3000000\r\nConnection: close\r\n\r\n");
                    for _ in 0..30 {
                        if c.write_all(&[7u8; 100_000]).is_err() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                });
            }
        });
        let mut hd = Command::new(exe).arg("serve").arg("--data").arg(&tmp).arg("--downloads").arg(&out).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let start = Instant::now();
        let rpc = loop {
            if let Some(r) = rpc_in(&tmp).filter(|r| r.call("aria2.getVersion", &[]).is_some()) {
                break r;
            }
            assert!(start.elapsed() < Duration::from_secs(15), "it did not answer");
            std::thread::sleep(Duration::from_millis(100));
        };
        rpc.call("aria2.addUri", &[json!([format!("http://127.0.0.1:{port}/film.bin")]), json!({"dir": out})]).unwrap();
        let (mut known, mut seen, mut ended) = (Known::default(), Vec::new(), Vec::new());
        while ended.is_empty() && start.elapsed() < Duration::from_secs(40) {
            ended = look(&tmp, &mut known);
            seen.extend(known.running().filter_map(Download::percent));
            std::thread::sleep(Duration::from_millis(300));
        }
        let again = look(&tmp, &mut known);
        let _ = rpc.call("aria2.shutdown", &[]);
        std::thread::sleep(Duration::from_millis(800));
        let _ = hd.kill();
        let _ = hd.wait();
        println!("percent seen: {seen:?}");
        assert!(seen.iter().any(|p| *p > 0 && *p < 100), "seen on its way: {seen:?}");
        assert_eq!((ended.len(), ended[0].name.as_str(), ended[0].path.is_file()), (1, "film.bin", true));
        assert!(again.is_empty(), "said once");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
