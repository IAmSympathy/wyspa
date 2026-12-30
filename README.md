# Ripple Island

An island at the top of the screen for [rustyfiles](https://github.com/gelenmedya/rustyfiles), as an add-on. It rests as a small pill (or a
thin line over maximised windows) and opens when you hover it. Up to 0.1.0 it was called Wyspa, Polish for island; its program, its id in the
add-on list and its folders keep that name.

![A tour of the island](media/ripple-island.gif)

**[Watch the whole video, with sound](media/ripple-island-edit.mp4)** (51 seconds; both show 0.2.0)

<sub>In the recording: "Fame is a Gun" by Addison Rae, its cover and lyrics as the island shows them; the lyrics come from
[LRCLIB](https://lrclib.net). The song, its lyrics and its cover belong to their owners. The other content is made up.</sub>

![The Music tab](assets/music.png)

![The Files tab while a download runs](assets/files.png)

![A message pops up](assets/popup.png)

![Alarms in the Clock tab](assets/clock.png)

![The clipboard history](assets/clipboard.png)

![The shelf](assets/shelf.png)

- **Looks like rustyfiles.** Its colours, accent, font, text size, language and HyperGlass, followed while it runs.
  With HyperGlass its sliders and music buttons are of glass too.
- **Music**: cover, controls, volume (the wheel turns it too) and synced lyrics, for any player that tells Windows what it plays. While something
  plays, the closed island comes out a little: how far the song is, its
  cover and title, the lyrics flowing along as they are sung, and bars that move to that app's sound (nothing of it is kept).
  From a browser only music websites show (YouTube, YouTube Music, Spotify, Apple Music and 12 more), not films on Netflix or TikTok.
  In Settings, Music you turn each one off or on, add your own by pasting its link, or let everything show.
  The island can take the cover's colour, which then flows into the next song's (Settings, Music).
- **On every screen**: follows the pointer, stays on one screen, or shows an island on each (Settings, Screen).
- **Out of the way**: take the open island by a free spot and push it up; a thin line stays, which you click or pull to get it back.
- **More room**: pull the grip at the bottom of the open island down to see more (up to 400), or up for less; closed and opened again, it has the height
  set in Settings.
- **Files**: the drives, your pinned folders (they open in rustyfiles), the files opened last, and how far a running copy or a
  HyperDownload download is, also on the closed island. A short message says when one is done.
- **Clock**: alarms, the time and temperature in other cities, a stopwatch and a timer. Ripple Island has to run for an alarm to ring.
- **Drop files on it**: into a folder or onto a drive, copied or moved by Windows itself, or kept on the shelf.
- **Clipboard history** in step with rustyfiles: what you copy is in it, and what you pick again from rustyfiles' own list moves up here.
- **Popups** for messages (their title and first words), finished copies and downloads, volume, headphones, timers, alarms, and Caps Lock, Num Lock,
  Scroll Lock and Insert, each with its own switch.
- **Notifications** by date or by app, with Windows' sound if you want it (off at first).
- **Health reminders** (Settings, Health; off at first): to drink, to rest your eyes, to take a break and to go to bed. They drop down for a
  moment and go by themselves. The first three count only the time you are at the PC, and nothing of it is kept.
- **Yours to arrange**: drag the tabs into your order, choose how fast the island opens and closes, or hide it until the pointer rests at the
  top edge (Settings, Tabs and Behaviour).
- **Asks before it deletes**: the first click asks in red, only the second one does it.
- **Shelf, calendar, notes, weather and timer, screenshots and conversions, notifications, quick controls.**
- Off until you turn them on in its Settings: search, AI, to-dos, wallpapers, task manager, terminal (PowerShell or cmd), screen time.

It speaks English, Polish and eleven more languages.

## Using it

Install it from Settings › Add-ons in rustyfiles, where new versions come from too, and open it. Then hover the top edge of the screen, or press
Ctrl+Shift+Space, which works over fullscreen apps and games too (Settings, General has Win+Space, or none). With Win+Space chosen,
Windows' own next keyboard layout is on Win+Shift+Space. The
gear at the right of its tabs opens Settings; right-click the island for Settings and Quit; starting it again opens Settings too. It starts
with Windows only if you turn that on.

`wyspa.exe --settings` opens Settings, `--quit` ends it, `--uninstall` ends it and takes its start entry back.

## What it keeps and what it sends

Settings and data are in `%APPDATA%\Wyspa`. The clipboard history is kept there, on this PC; copies a password manager marks as private
are encrypted for your Windows account.

It goes online only for: lyrics (title and artist, to [LRCLIB](https://lrclib.net)), the weather in the Widgets and Clock
tabs (the places you type, to [Open-Meteo](https://open-meteo.com)), calendars you add by link, and, if you turn that tab on, wallpapers (Bing, Wallhaven, Lorem
Picsum). Search and AI only open pages in your browser.
To tell where a browser's music comes from, the island reads its tabs' names and the address bar while it plays (in Firefox and its kin, like Zen, the open pages'
titles and addresses): only on your PC, never what is in the pages, and nothing of it is saved or sent.

It reads, and never writes, rustyfiles' `look.json`, its pinned folders, its choice of a task manager and the journals of running copies, and Windows' list
of the files opened last. If HyperDownload runs, it asks it on this PC how far its downloads are; it never starts it.

For a notification's picture and buttons, and with the notification sound on whether a message is a silent one, it looks them up in Windows' own notification database, without changing it.
The Terminal tab, once you turn it on, runs what you type in PowerShell or cmd with the rights of your account.

## New in 0.3.0

Nearly all of it began with [IAmSympathy](https://github.com/IAmSympathy), who had the ideas and tested them by hand; the code was written
with AI: the Clock tab, the Terminal tab, the gear, tabs that glide, tabs you can drag into order, the animation speed, the island that is
always hidden, notifications by date, with their text and with sound, popups for more lock keys, questions before deleting, and the hand and
text cursors.

0.3.1 draws its icons on Windows 10 too, where they were empty boxes. It also opens where it sometimes stayed away: on another screen
while one shows a fullscreen app, and when the pointer comes back right after it closed.

0.3.6 is IAmSympathy's too: the closed width now counts for the clock and the thin line and goes as far as the open one, the grip pulls the
open island taller or lower, and the Task Manager tab sorts by name, shows each app's GPU use, opens the task manager you use and
restarts Explorer instead of closing it.

0.3.7 is IAmSympathy's too: a key opens the island from any app, games too, and a long note opens at its top.

0.3.8 makes that key Ctrl+Shift+Space, so that Win+Space keeps switching the keyboard layout; Win+Space is a choice in Settings.

0.3.9 is IAmSympathy's: notifications show an unread count, their pictures, buttons and lists, and a click goes where the app said. Only pictures kept on this PC are shown: nothing is fetched from the internet or another computer.

0.3.10 is IAmSympathy's too: reminders to drink water, rest your eyes, take a break and go to bed, a time for each kind of popup, and a switch that lets notifications and reminders show over fullscreen apps. The reminders and that switch are off at first.

0.3.11 is also theirs: in Settings, each option now sits on the page it is about, such as everything about notifications on Notifications. Nothing you set changes.

0.3.12 adds a Translator tab, asked for on GitHub. It is off until you switch it on; see below what it sends.

0.3.5, IAmSympathy's too, gives notes names and formats: click the open note's name to change it, and bold, headings, lists and
quotes come from a bar over a selection or from typed Markdown.

0.3.4 is IAmSympathy's: Zen and other Firefox-based browsers are recognised in Music, nothing overlaps in a low island, the
wheel turns the volume, and a double or triple click selects a word or a line.

0.3.3 has a new logo. 0.3.2 shows music from websites in a browser on the closed island too, and its glass asks less of the processor while nothing moves behind it.
Settings, Behaviour has two presets for how it opens and closes: Smooth, as before, and Fast, almost at once.

The Translator tab is off until you switch it on in Settings > Tabs. It sends what you write to
[MyMemory](https://mymemory.translated.net), only when you press Enter or Translate, and MyMemory keeps it: write nothing private.
It is free and needs no key: one short paragraph at a time (500 bytes), with a daily limit.

## Building

Windows 11 and Rust (MSVC): `cargo build --release`, `cargo test`.

## Thanks

To [PixelPerch](https://github.com/Rover1218/PixelPerch) by Rover1218, whose island this began as, to
[IAmSympathy](https://github.com/IAmSympathy) for the ideas and testing behind most of 0.3.0, and to rustyfiles for the glass. See
[UPSTREAM.md](UPSTREAM.md). MIT licence.
