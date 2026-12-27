//! A shell that runs without a window, and the threads at its pipes.

use std::io::{self, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Globalization::{CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar, WideCharToMultiByte};
use windows::Win32::System::Console::{AttachConsole, FreeConsole, GetConsoleProcessList};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, OpenProcess, PROCESS_TERMINATE, TerminateProcess};

use super::Shell;
use super::screen::decode;
use crate::controls::system::system32;
use crate::events::{AppEvent, EventSender};
use crate::log;

/// The prompt tells the folder, unseen (see the module's notes). It stays in
/// the old code page: with UTF-8 cmd loses every é it reads from a pipe.
const CMD_START: &str = r"/d /k prompt $E]9;9;$P$E\";
const POWERSHELL_START: &str = "function prompt { [string][char]27 + ']9;9;' + $PWD.ProviderPath + [char]27 + '\\' }; \
    $ProgressPreference = 'SilentlyContinue'; \
    [Console]::InputEncoding = [Console]::OutputEncoding = $OutputEncoding = New-Object Text.UTF8Encoding $false";

/// Read and not yet shown; past this the shell waits.
const MOST_WAITING: usize = 1 << 20;
/// Output is shown this often at most.
const TELL_EVERY: Duration = Duration::from_millis(30);

#[derive(Default)]
struct Waiting {
    bytes: Vec<u8>,
    /// Nothing more will come.
    ended: bool,
    /// The session is over: the threads end.
    left: bool,
}

#[derive(Default)]
struct Output {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

impl Output {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait_while(&self, f: impl FnMut(&mut Waiting) -> bool) -> MutexGuard<'_, Waiting> {
        self.changed.wait_while(self.lock(), f).unwrap_or_else(|e| e.into_inner())
    }

    fn read_from(&self, mut from: impl Read) {
        let mut buf = [0u8; 8192];
        loop {
            let n = match from.read(&mut buf) {
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => 0,
            };
            let mut w = self.wait_while(|w| w.bytes.len() > MOST_WAITING && !w.left);
            w.bytes.extend_from_slice(&buf[..n]);
            w.ended |= n == 0;
            let done = w.ended || w.left;
            drop(w);
            self.changed.notify_all();
            if done {
                return;
            }
        }
    }

    /// Tells the island there is something new, but not for each piece.
    fn tell(&self, tx: &EventSender) {
        loop {
            let w = self.wait_while(|w| w.bytes.is_empty() && !w.ended && !w.left);
            let (ended, left) = (w.ended, w.left);
            drop(w);
            if left {
                return;
            }
            tx.send(AppEvent::Terminal);
            if ended {
                return;
            }
            thread::sleep(TELL_EVERY);
        }
    }
}

pub struct Session {
    shell: Shell,
    child: Child,
    input: Sender<Vec<u8>>,
    output: Arc<Output>,
    /// The start of a character whose end hasn't come yet.
    rest: Vec<u8>,
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(|| PathBuf::from("C:\\"))
}

fn command(shell: Shell) -> Option<Command> {
    match shell {
        Shell::PowerShell => {
            let mut c = Command::new(system32(r"WindowsPowerShell\v1.0\powershell.exe")?);
            c.args(["-NoLogo", "-NoProfile", "-NoExit", "-Command", POWERSHELL_START]);
            Some(c)
        }
        Shell::Cmd => {
            let mut c = Command::new(system32("cmd.exe")?);
            c.raw_arg(CMD_START);
            Some(c)
        }
    }
}

impl Session {
    pub fn start(shell: Shell, folder: &Path, tx: &EventSender) -> io::Result<Session> {
        let mut command = command(shell).ok_or(io::ErrorKind::NotFound)?;
        // Errors come in their place among the rest.
        let (from, to) = io::pipe()?;
        let mut child = command
            .current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(to.try_clone()?)
            .stderr(to)
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()?;
        // It holds our copies of the pipe's end, which would keep it open.
        drop(command);
        let mut stdin = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let (input, lines) = channel::<Vec<u8>>();
        // A program that doesn't read would hold up whoever writes to it.
        thread::spawn(move || {
            while let Ok(line) = lines.recv() {
                if stdin.write_all(&line).is_err() {
                    return;
                }
            }
        });
        let output = Arc::new(Output::default());
        let reads = output.clone();
        thread::spawn(move || reads.read_from(from));
        let (tells, tx) = (output.clone(), tx.clone());
        thread::spawn(move || tells.tell(&tx));
        Ok(Session { shell, child, input, output, rest: Vec::new() })
    }

    /// Sends `text` and Enter.
    pub fn send(&self, text: &str) {
        let mut line = text.replace("\r\n", "\n").replace('\n', "\r\n");
        line.push_str("\r\n");
        let _ = self.input.send(match self.shell {
            Shell::PowerShell => line.into_bytes(),
            Shell::Cmd => to_oem(&line),
        });
    }

    /// What it has said since the last time.
    pub fn take(&mut self) -> String {
        let new = std::mem::take(&mut self.output.lock().bytes);
        self.output.changed.notify_all();
        self.rest.extend(new);
        decode(&mut self.rest, from_oem)
    }

    /// Whether the shell has ended and everything it said was taken. (A
    /// program it started may hold the pipe open for longer.)
    pub fn ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None)) && self.output.lock().bytes.is_empty()
    }

    /// Ends what runs in the shell; false when it is the shell itself.
    pub fn stop_programs(&self) -> bool {
        let running: Vec<u32> = on_console(self.child.id()).into_iter().filter(|p| *p != self.child.id()).collect();
        running.iter().for_each(|p| end(*p));
        !running.is_empty()
    }
}

/// Ends like a closed console window: with what still runs in it, but not
/// the apps started from it.
impl Drop for Session {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            self.stop_programs();
            let _ = self.child.kill();
        }
        self.output.lock().left = true;
        self.output.changed.notify_all();
    }
}

/// The programs on the (unseen) console of `shell`, without this one.
fn on_console(shell: u32) -> Vec<u32> {
    let mut found = [0u32; 256];
    unsafe {
        // Only one console at a time; the island has none of its own.
        if let Err(e) = AttachConsole(shell) {
            log::debug(&format!("terminal: no console to look at: {e}"));
            return Vec::new();
        }
        let n = GetConsoleProcessList(&mut found) as usize;
        let _ = FreeConsole();
        // More than fit: none are given.
        let n = if n > found.len() { 0 } else { n };
        found[..n].iter().copied().filter(|p| *p != std::process::id()).collect()
    }
}

fn end(pid: u32) {
    unsafe {
        if let Ok(p) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(p, 1);
            let _ = CloseHandle(p);
        }
    }
}

/// Text in the code page consoles start with.
fn from_oem(bytes: &[u8]) -> String {
    let mut wide = vec![0u16; bytes.len()];
    let n = unsafe { MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut wide)) };
    String::from_utf16_lossy(&wide[..n.max(0) as usize])
}

fn to_oem(text: &str) -> Vec<u8> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    // No character takes more than two bytes there.
    let mut out = vec![0u8; wide.len() * 2];
    let n = unsafe { WideCharToMultiByte(CP_OEMCP, 0, &wide, Some(&mut out), None, None) };
    out.truncate(n.max(0) as usize);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::screen::Screen;
    use std::time::Instant;
    use windows::Win32::Foundation::HWND;

    /// Reads until `done`, for at most as long as a slow PC needs.
    fn until(s: &mut Session, screen: &mut Screen, done: impl Fn(&Screen) -> bool) {
        let from = Instant::now();
        while !done(screen) {
            assert!(from.elapsed() < Duration::from_secs(60), "still waiting; so far: {:?}", screen.shown());
            thread::sleep(Duration::from_millis(20));
            screen.write(&s.take());
        }
    }

    fn started(shell: Shell) -> (Session, Screen) {
        let (tx, _rx) = EventSender::new(HWND::default());
        let mut s = Session::start(shell, &std::env::temp_dir(), &tx).unwrap();
        let mut screen = Screen::default();
        until(&mut s, &mut screen, |s| s.ready);
        assert_eq!(screen.shown(), "", "nothing before the first command");
        (s, screen)
    }

    fn run(s: &mut Session, screen: &mut Screen, command: &str) -> String {
        screen.clear();
        screen.command("", command);
        s.send(command);
        until(s, screen, |s| s.ready);
        screen.shown().strip_prefix(&format!("> {command}")).expect("the command first").trim_start_matches('\n').to_string()
    }

    #[test]
    fn cmd_answers_and_stays_for_the_next_command() {
        let (mut s, mut screen) = started(Shell::Cmd);
        assert_eq!(run(&mut s, &mut screen, "echo hi"), "hi");
        run(&mut s, &mut screen, "set WORD=kept");
        assert_eq!(run(&mut s, &mut screen, "echo %WORD%"), "kept");
        run(&mut s, &mut screen, "cd \\");
        assert!(screen.folder.as_deref().is_some_and(|f| f.ends_with(":\\")), "{:?}", screen.folder);
        assert!(!run(&mut s, &mut screen, "no-such-program-here").is_empty(), "errors show too");
    }

    #[test]
    fn cmd_ends_when_told_to() {
        let (mut s, mut screen) = started(Shell::Cmd);
        assert!(!s.ended());
        screen.command("", "exit");
        s.send("exit");
        let from = Instant::now();
        while !s.ended() {
            assert!(from.elapsed() < Duration::from_secs(30));
            thread::sleep(Duration::from_millis(20));
            s.take();
        }
    }

    #[test]
    #[cfg_attr(not(target_env = "msvc"), ignore = "needs Windows' own shells")]
    fn cmd_reads_accents_and_asks() {
        let (mut s, mut screen) = started(Shell::Cmd);
        assert_eq!(run(&mut s, &mut screen, "echo é ü"), "é ü");
        assert_eq!(run(&mut s, &mut screen, "echo a\necho b"), "a\nb");
        screen.clear();
        screen.command("", "set /p NAME=Name?");
        s.send("set /p NAME=Name?");
        until(&mut s, &mut screen, |s| s.shown().ends_with("Name?"));
        assert!(!screen.ready);
        screen.answer("Mira");
        s.send("Mira");
        until(&mut s, &mut screen, |s| s.ready);
        assert_eq!(run(&mut s, &mut screen, "echo %NAME%"), "Mira");
    }

    #[test]
    #[cfg_attr(not(target_env = "msvc"), ignore = "needs Windows' own shells")]
    fn powershell_answers_and_stays_for_the_next_command() {
        let (mut s, mut screen) = started(Shell::PowerShell);
        assert_eq!(run(&mut s, &mut screen, "echo hi"), "hi");
        run(&mut s, &mut screen, "$word = 'kept é 日本'");
        assert_eq!(run(&mut s, &mut screen, "$word"), "kept é 日本");
        run(&mut s, &mut screen, "cd \\");
        assert!(screen.folder.as_deref().is_some_and(|f| f.ends_with(":\\")), "{:?}", screen.folder);
        assert_eq!(run(&mut s, &mut screen, "foreach ($i in 1..2) {\n$i\n}\n"), "1\n2");
        assert!(run(&mut s, &mut screen, "throw 'oh no'").contains("oh no"), "errors show too");
        assert_eq!(run(&mut s, &mut screen, "echo after"), "after");
    }

    #[test]
    #[ignore = "leaves the console the tests run in"]
    fn stopping_ends_the_program_and_keeps_the_shell() {
        let _ = unsafe { FreeConsole() };
        for (shell, set, get) in [(Shell::Cmd, "set A=kept", "echo %A%"), (Shell::PowerShell, "$a = 'kept'", "$a")] {
            let (mut s, mut screen) = started(shell);
            run(&mut s, &mut screen, set);
            assert!(!s.stop_programs(), "only the shell is there");
            screen.command("", "ping -n 600 127.0.0.1");
            s.send("ping -n 600 127.0.0.1");
            until(&mut s, &mut screen, |s| s.shown().matches("127.0.0.1").count() > 2);
            assert!(s.stop_programs());
            until(&mut s, &mut screen, |s| s.ready);
            assert_eq!(run(&mut s, &mut screen, get), "kept");
        }
    }

    #[test]
    #[cfg_attr(not(target_env = "msvc"), ignore = "needs Windows' own shells")]
    fn both_start_where_they_are_told_and_run_programs() {
        for shell in Shell::ALL {
            let (mut s, mut screen) = started(shell);
            let folder = std::fs::canonicalize(screen.folder.as_deref().unwrap()).unwrap();
            assert_eq!(folder, std::fs::canonicalize(std::env::temp_dir()).unwrap());
            assert!(run(&mut s, &mut screen, "ping -n 1 127.0.0.1").contains("127.0.0.1"));
            assert_eq!(run(&mut s, &mut screen, "cmd /c echo out"), "out");
        }
    }
}
