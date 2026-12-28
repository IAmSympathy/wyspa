# Where this comes from

`src` began as [PixelPerch](https://github.com/Rover1218/PixelPerch) 1.2.9, commit `a4e3c562fc64e84ddf44fce006880c5f645f807d`, by
Rover1218, under the MIT licence (`LICENSE`), in the shape rustyfiles' pull request
[2838](https://github.com/gelenmedya/rustyfiles/pull/2838) by wirdes gave it (HyperGlass behind the island).

`vendor/rf-glass` is rustyfiles' HyperGlass (MIT, `vendor/rf-glass/LICENSE`), with two changes: glass over a picture that stands still takes
only two frames a second (`settled` in `src/rest.rs`), and `set_behind_fps` sets how
often the glass of a window that is not under the pointer follows the picture (`src/lib.rs`, `src/rest.rs`).

What is Ripple's own (called Wyspa up to 0.1.0):

- The look follows rustyfiles' `look.json`: colours, accent, font, text size, language, glass (`src/files.rs`).
- The tab row, the Music tab and the cards are drawn anew; the Files tab (`src/files.rs`, `src/jobs.rs`) is new.
- Dropping files into folders (`src/transfer.rs`), the files opened last (`src/recent.rs`), HyperDownload (`src/downloads.rs`).
- Polish.
- PixelPerch's setup, updater, Store copy and signed package are taken out (`src/setup.rs`, `src/update.rs`, `src/store.rs` are what is
  left of them). Its dock is there but never on.
