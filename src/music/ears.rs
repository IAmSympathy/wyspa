//! What the bars on the closed island move to: how loud the music player is, low to high. Only that program is listened to (Windows'
//! process loopback), only while the bars are seen, and nothing of it is kept: five numbers, thirty times a second.

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, E_FAIL, E_POINTER, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient,
    IAudioClient, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{BLOB, COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{Error, IUnknown, Interface, Result, implement};

use super::mozilla;
use crate::events::WM_APP_LEVELS;
use crate::log;

pub const BANDS: usize = 5;
/// Their middles (Hz): the kick, the bass, voices, their edge, cymbals.
const CENTRES: [f32; BANDS] = [65.0, 190.0, 560.0, 1_900.0, 6_500.0];
const RATE: u32 = 44_100;
/// Samples per look: thirty looks a second.
const BLOCK: usize = 1_470;
/// Quieter than this is silence.
const HUSH: f32 = 0.0002;
const DEAF_AFTER: Duration = Duration::from_millis(1_500);

/// Whether the program `exe` (a file's name) is the player that Windows' media controls call `app_id`. (Firefox and its kin don't say
/// a name there: `mozilla` finds those.)
pub fn plays_as(exe: &str, app_id: &str) -> bool {
    let (exe, id) = (exe.to_ascii_lowercase(), app_id.to_ascii_lowercase());
    let stem = exe.strip_suffix(".exe").unwrap_or(&exe);
    let mut tokens = id.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty());
    !stem.is_empty() && (exe == id || stem == id || tokens.any(|t| t == stem || (stem.len() >= 4 && t.starts_with(stem))))
}

struct Shared {
    stop: AtomicBool,
    levels: Mutex<[f32; BANDS]>,
}

/// Listens until it is dropped.
pub struct Ears {
    pub app: String,
    shared: Arc<Shared>,
}

impl Ears {
    /// `hwnd` gets `WM_APP_LEVELS`: 1 with new levels, 0 when nothing can be heard.
    pub fn listen(app: &str, hwnd: HWND) -> Ears {
        let shared = Arc::new(Shared { stop: AtomicBool::new(false), levels: Mutex::new([0.0; BANDS]) });
        let (theirs, app_id, to) = (shared.clone(), app.to_string(), hwnd.0 as isize);
        let run = move || {
            if let Err(e) = unsafe { hear(&app_id, &theirs, to) } {
                log::debug(&format!("listening to the player failed: {e}"));
                tell(to, false);
            }
        };
        if let Err(e) = std::thread::Builder::new().name("ears".into()).spawn(run) {
            log::debug(&format!("ears thread failed: {e}"));
        }
        Ears { app: app.into(), shared }
    }

    pub fn levels(&self) -> [f32; BANDS] {
        *self.shared.levels.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Ears {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

fn tell(hwnd: isize, heard: bool) {
    let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_LEVELS, WPARAM(heard as usize), LPARAM(0)) };
}

/// A program that runs.
pub struct Process {
    pub id: u32,
    parent: u32,
    /// Its file's name.
    exe: String,
}

pub fn processes() -> Vec<Process> {
    let mut out = Vec::new();
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(all, &mut e).is_ok();
        while more {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            out.push(Process { id: e.th32ProcessID, parent: e.th32ParentProcessID, exe: String::from_utf16_lossy(&e.szExeFile[..len]) });
            more = Process32NextW(all, &mut e).is_ok();
        }
        let _ = CloseHandle(all);
    }
    out
}

/// The player's first process: the others of its name are its children, and heard with it.
fn process_of(app_id: &str) -> Option<u32> {
    let mut found = processes();
    if mozilla::is_hash(app_id) {
        let paths: Vec<(u32, String)> = found.iter().filter_map(|p| Some((p.id, crate::taskmgr::sys::exe_path(p.id)?))).collect();
        let path = &mozilla::find(&paths, app_id, |(_, path)| path)?.1;
        found.retain(|p| paths.iter().any(|(id, at)| *id == p.id && at.eq_ignore_ascii_case(path)));
    } else {
        found.retain(|p| plays_as(&p.exe, app_id));
    }
    found.iter().find(|p| !found.iter().any(|o| o.id == p.parent)).map(|p| p.id)
}

struct Event(HANDLE);

impl Event {
    fn new() -> Result<Event> {
        Ok(Event(unsafe { CreateEventW(None, false, false, None)? }))
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Ready(Arc<Event>);

unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl IActivateAudioInterfaceCompletionHandler_Impl for Ready_Impl {
    fn ActivateCompleted(&self, _: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        unsafe { SetEvent(self.0.0) }
    }
}

/// A stream of what the process `pid` and its children play.
unsafe fn client_of(pid: u32) -> Result<IAudioClient> {
    unsafe {
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        // Not dropped: that would free the blob, which is ours.
        let mut var = std::mem::ManuallyDrop::new(PROPVARIANT::default());
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB { cbSize: size_of_val(&params) as u32, pBlobData: (&raw mut params).cast() };
        let done = Arc::new(Event::new()?);
        let handler: IActivateAudioInterfaceCompletionHandler = Ready(done.clone()).into();
        let op = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*var), &handler)?;
        if WaitForSingleObject(done.0, 3_000) != WAIT_OBJECT_0 {
            return Err(Error::from_hresult(E_FAIL));
        }
        let (mut hr, mut got) = (E_FAIL, None::<IUnknown>);
        op.GetActivateResult(&mut hr, &mut got)?;
        hr.ok()?;
        got.ok_or(Error::from_hresult(E_POINTER))?.cast()
    }
}

unsafe fn hear(app_id: &str, shared: &Shared, hwnd: isize) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let pid = process_of(app_id).ok_or(Error::new(E_FAIL, "its process was not found"))?;
        let client = client_of(pid)?;
        let format = WAVEFORMATEX {
            wFormatTag: 1, // PCM
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 0, 0, &format, None)?;
        let more = Event::new()?;
        client.SetEventHandle(more.0)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let mut meter = Meter::new();
        let (mut last_sound, mut deaf) = (Instant::now(), false);
        while !shared.stop.load(Ordering::Relaxed) {
            WaitForSingleObject(more.0, 200);
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                for i in 0..frames as usize {
                    let s = if silent {
                        0.0
                    } else {
                        let at = data.cast::<i16>().add(i * 2);
                        (at.read_unaligned() as f32 + at.add(1).read_unaligned() as f32) / 65_536.0
                    };
                    let Some((levels, sound)) = meter.take(s) else { continue };
                    if sound {
                        (last_sound, deaf) = (Instant::now(), false);
                    }
                    if !deaf {
                        *shared.levels.lock().unwrap_or_else(PoisonError::into_inner) = levels;
                        tell(hwnd, true);
                    }
                }
                capture.ReleaseBuffer(frames)?;
            }
            // It plays somewhere else (on a phone, say): the bars move by themselves again.
            if !deaf && last_sound.elapsed() > DEAF_AFTER {
                deaf = true;
                tell(hwnd, false);
            }
        }
        client.Stop()
    }
}

/// Lets one band through (a second-order band-pass).
#[derive(Clone, Copy, Default)]
struct Band {
    b0: f32,
    a1: f32,
    a2: f32,
    x: [f32; 2],
    y: [f32; 2],
}

impl Band {
    fn new(centre: f32) -> Band {
        let w = TAU * centre / RATE as f32;
        let alpha = w.sin() / (2.0 * 0.9);
        let a0 = 1.0 + alpha;
        Band { b0: alpha / a0, a1: -2.0 * w.cos() / a0, a2: (1.0 - alpha) / a0, ..Band::default() }
    }

    fn pass(&mut self, x: f32) -> f32 {
        let y = self.b0 * (x - self.x[1]) - self.a1 * self.y[0] - self.a2 * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

/// Turns samples into the bars' heights (0..=1), each against the loudest its band was lately, so quiet songs move them too.
struct Meter {
    bands: [Band; BANDS],
    sums: [f32; BANDS],
    n: usize,
    most: [f32; BANDS],
    shown: [f32; BANDS],
}

impl Meter {
    fn new() -> Meter {
        Meter { bands: CENTRES.map(Band::new), sums: [0.0; BANDS], n: 0, most: [HUSH; BANDS], shown: [0.0; BANDS] }
    }

    /// The heights and whether anything was heard, once per block.
    fn take(&mut self, s: f32) -> Option<([f32; BANDS], bool)> {
        for (b, sum) in self.bands.iter_mut().zip(&mut self.sums) {
            let y = b.pass(s);
            *sum += y * y;
        }
        self.n += 1;
        if self.n < BLOCK {
            return None;
        }
        self.n = 0;
        let loud = std::mem::take(&mut self.sums).map(|s| (s / BLOCK as f32).sqrt());
        for (m, l) in self.most.iter_mut().zip(loud) {
            // Half as loud after some ten seconds.
            *m = (*m * 0.9977).max(l).max(HUSH);
        }
        let top = self.most.iter().copied().fold(0.0, f32::max);
        for i in 0..BANDS {
            // A band with next to nothing in it stays low.
            let part = loud[i] / self.most[i].max(top * 0.04);
            let h = (1.0 + part.max(1e-6).log10() * 20.0 / RANGE_DB).clamp(0.0, 1.0);
            // Up at once, down like something with weight.
            self.shown[i] = h.max(self.shown[i] * 0.72);
        }
        Some((self.shown, loud.iter().any(|l| *l > HUSH)))
    }
}

/// From a band's loudest to where its bar is at rest.
const RANGE_DB: f32 = 10.0;

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(m: &mut Meter, hz: f32, loud: f32, blocks: usize) -> [f32; BANDS] {
        let mut last = [0.0; BANDS];
        for i in 0..blocks * BLOCK {
            if let Some((l, _)) = m.take(loud * (TAU * hz * i as f32 / RATE as f32).sin()) {
                last = l;
            }
        }
        last
    }

    #[test]
    fn each_bar_hears_its_own_part_of_the_music() {
        for (i, hz) in CENTRES.into_iter().enumerate() {
            let mut m = Meter::new();
            // All parts first, so each knows its loudest.
            for hz in CENTRES {
                tone(&mut m, hz, 0.4, 10);
            }
            let l = tone(&mut m, hz, 0.4, 30);
            assert!(l[i] > 0.9, "{hz} Hz: {l:?}");
            assert!(l.iter().enumerate().all(|(k, h)| k == i || *h < 0.6), "{hz} Hz: {l:?}");
        }
    }

    #[test]
    fn a_beat_goes_up_at_once_and_falls_away() {
        let mut m = Meter::new();
        tone(&mut m, 65.0, 0.5, 15);
        let quiet = tone(&mut m, 65.0, 0.0, 15);
        assert!(quiet[0] < 0.05, "{quiet:?}");
        let beat = tone(&mut m, 65.0, 0.5, 2);
        assert!(beat[0] > 0.8, "{beat:?}");
    }

    #[test]
    fn silence_is_told_from_music() {
        let mut m = Meter::new();
        let heard = |m: &mut Meter, loud: f32| (0..BLOCK * 4).filter_map(|i| m.take(loud * (i as f32 * 0.05).sin())).last().unwrap().1;
        assert!(!heard(&mut m, 0.0));
        assert!(heard(&mut m, 0.05));
    }

    #[test]
    fn a_player_is_known_by_its_file() {
        assert!(plays_as("Rustify-Jam-7-windows-x86_64.exe", "Rustify-Jam-7-windows-x86_64.exe"));
        assert!(plays_as("Spotify.exe", "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"));
        assert!(plays_as("AppleMusic.exe", "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"));
        assert!(!plays_as("Discord.exe", "Spotify.exe") && !plays_as("", "Spotify.exe"));
    }

    /// Prints how the bars move to what plays now (`NP_APP`: the player's id).
    #[test]
    #[ignore = "listens to the running player"]
    fn live_the_player_is_heard() {
        let app = std::env::var("NP_APP").expect("NP_APP");
        let ears = Ears::listen(&app, HWND::default());
        let (mut all, start) = (Vec::new(), Instant::now());
        while start.elapsed() < Duration::from_secs(12) {
            std::thread::sleep(Duration::from_millis(33));
            all.push(ears.levels());
        }
        for i in 0..BANDS {
            let mut v: Vec<f32> = all.iter().skip(60).map(|l| l[i]).collect();
            v.sort_by(f32::total_cmp);
            println!("{} Hz: tenth {:.2}, middle {:.2}, ninetieth {:.2}", CENTRES[i], v[v.len() / 10], v[v.len() / 2], v[v.len() * 9 / 10]);
        }
        println!("{}", all.iter().skip(100).take(60).map(|l| char::from(b'0' + (l[0] * 9.0) as u8)).collect::<String>());
        assert!(all.iter().any(|l| l[0] > 0.5), "nothing was heard");
    }
}
