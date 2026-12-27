# Wyspa

An island at the top of the screen for [rustyfiles](https://github.com/gelenmedya/rustyfiles), as an add-on. It rests as a small pill (or a
thin line over maximised windows) and opens when you hover it.

![The Music tab](assets/music.png)

![The Files tab while a copy runs](assets/files.png)

- **Looks like rustyfiles.** Its colours, accent, font, text size, language and HyperGlass, followed while it runs.
- **Music**: cover, controls, volume and synced lyrics, for any player that tells Windows what it plays.
- **Files**: the drives, your pinned folders (they open in rustyfiles) and how far a running copy is, also on the closed island.
- **Clock**: alarms, the time and temperature in other cities, a stopwatch and a timer. Wyspa has to run for an alarm to ring.
- **Shelf, clipboard history, calendar, notes, weather and timer, screenshots and conversions, notifications, quick controls.**
- Off until you turn them on in its Settings: search, AI, to-dos, wallpapers, task manager, terminal (PowerShell or cmd), screen time.

It speaks English, Polish and eleven more languages.

## Using it

Hover the top edge of the screen. The gear at the right of its tabs opens Settings; right-click the island for Settings
and Quit; starting it again opens Settings too. It starts with
Windows only if you turn that on.

`wyspa.exe --settings` opens Settings, `--quit` ends it, `--uninstall` ends it and takes its start entry back.

## What it keeps and what it sends

Settings and data are in `%APPDATA%\Wyspa`. The clipboard history is kept there, on this PC; copies a password manager marks as private
are encrypted for your Windows account.

It goes online only for: lyrics (title and artist, to [LRCLIB](https://lrclib.net)), the weather in the Widgets and Clock
tabs (the places you type, to [Open-Meteo](https://open-meteo.com)), calendars you add by link, and, if you turn that tab on, wallpapers (Bing, Wallhaven, Lorem
Picsum). Search and AI only open pages in your browser.

It reads, and never writes, rustyfiles' `look.json`, its pinned folders and the journals of running copies.

## Building

Windows 11 and Rust (MSVC): `cargo build --release`, `cargo test`.

## Thanks

To [PixelPerch](https://github.com/Rover1218/PixelPerch) by Rover1218, whose island this began as, and to rustyfiles for the glass. See
[UPSTREAM.md](UPSTREAM.md). MIT licence.
