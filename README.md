# ChronoLog

A small, local-first time tracker for Windows. It notes which program or game you are using,
and turns that into daily and weekly reports you can read yourself or hand to your own AI
assistant.

- **Local only.** No account, no cloud, no network code. Your data stays in one folder on your PC.
- **Quiet.** It lives in the system tray, checks the focused window every 3 seconds and writes
  to disk once a minute.
- **Readable output.** Every report is a pair of files: Markdown for people, JSON for programs.

Written in Rust with `egui`/`eframe`, a tray icon and SQLite.

**Contents:** [Features](#features) · [Install](#install) · [Everyday use](#everyday-use) ·
[Configuration](#configuration) · [Reports and data](#reports-and-data) ·
[Privacy](#privacy) · [Troubleshooting and notes](#troubleshooting-and-notes) ·
[Development](#development)

## Features

| Feature | What it does |
|---|---|
| Focused app tracking | Only the program in front is credited. Coming back within 60 seconds continues the same session. |
| Away detection | After 5 minutes without mouse or keyboard input, time counts as away (AFK), unless something is fullscreen, audio is playing, or the program is exempt. |
| Browser names | Browsers that share a file name are told apart: Helium and Google Chrome are both `chrome.exe`, but are listed separately. |
| Time per site | Optional [browser rules](#time-per-site-browser_rules) such as `GitHub` or `YouTube`, without storing window titles. |
| Background audio | Counts programs playing behind the one you use, such as a Discord call during a game, without adding to active time. |
| Daily and weekly reports | Totals, app ranking and timeline; weekly reports compare with the previous week. |
| CSV export | Tables for Excel, LibreOffice Calc or Google Sheets. |
| Privacy blacklist | Listed programs are never tracked. Bitwarden, the lock screen and ChronoLog itself are listed by default. |

## Install

**Ready-made:** download the ZIP from the
[latest release](https://github.com/wotoarchive-cmyk/ChronoLog/releases/latest), extract it and
double-click `Install-ChronoLog.cmd`. The program is not digitally signed, so Windows may warn
you; check the file against `SHA256SUMS.txt`, or run
`gh attestation verify <file> --repo wotoarchive-cmyk/ChronoLog`.

**From source:** the installer builds the program. It takes a few minutes the first time.

### 1. Get the tools

- Windows 10 or 11 (developed and tested on Windows 11)
- [Rust](https://rustup.rs), stable, MSVC toolchain, version 1.95 or newer
- [Visual Studio Build Tools](https://visualstudio.microsoft.com/downloads/) (or Visual Studio)
  with **Desktop development with C++**

### 2. Get ChronoLog and install it

1. Download the source as a ZIP file and extract it, or run
   `git clone https://github.com/wotoarchive-cmyk/ChronoLog.git`.
2. Double-click **`Install-ChronoLog.cmd`** in that folder.

No administrator rights are needed. The installer:

- copies the program to `%LOCALAPPDATA%\ChronoLog\chronolog.exe`
- adds ChronoLog to the Start menu
- makes it start with Windows, hidden in the tray
- starts it: with its window the first time, in the tray after an update

**To update,** get the new source and double-click `Install-ChronoLog.cmd` again. A running
ChronoLog is closed and started again. Your settings, tracked time and reports are never touched.

### Installer options

In PowerShell, `.\Install-ChronoLog.cmd` accepts the same options as `install.ps1`:

| Option | Effect |
|---|---|
| `-NoStartup` | Leaves the **Start with Windows** setting as it is |
| `-NoBuild` | Uses the `chronolog.exe` already built, or one placed next to the installer |
| `-Uninstall` | Removes the program, the shortcut and the startup entry, and keeps your data |

`chronolog.exe` is a single file. To share it, put it in a folder with `install.ps1` and
`Install-ChronoLog.cmd`; Rust is not needed there. It also runs from any folder without
installing.

## Everyday use

Tracking begins as soon as ChronoLog starts.

| Action | Result |
|---|---|
| Close the window (`X`) | ChronoLog stays in the system tray and keeps tracking |
| Left-click the tray icon | Opens the window |
| Right-click the tray icon | Open, Pause or Resume Tracking, Quit |
| Start `chronolog.exe` again | Opens the window of the copy already running |

The hourglass in the tray has blue sand while tracking and is all grey while paused. Windows may hide new tray icons
under the `^` arrow; drag the icon onto the taskbar to keep it in view.

The window has three views:

- **Today:** active time, away time, app switches, background audio and a table of programs.
- **Reports:** reports made so far, a button to open their folder, reports for an earlier
  day or week, and CSV export.
- **Settings:** start with Windows, away timeout, session merge gap, blacklist and AFK-exempt
  programs.

### Automatic reports

ChronoLog creates the report of each finished day and week by itself: when the date changes, or
the next time it starts if the PC was off or asleep at midnight. This also happens while
tracking is paused.

- Every past day with activity gets a daily report, including older ones that are still missing.
- A weekly report is made from Monday 00:00, so that it includes all of Sunday.
- If you made a report and kept using the PC afterwards, it is partial, so a final one is
  still created. Existing reports are never changed.
- If a report cannot be written, the window says why and ChronoLog tries again later.

You can also make one at any time, with **Generate Daily Report** or **Generate Weekly Report**
at the top of the window.

### Start with Windows

The **Start with Windows** box in Settings takes effect at once, without pressing **Save**. It
is the same switch as the ChronoLog entry in Task Manager, under **Startup apps**. If Windows
would start a copy in another folder, Settings says so and offers to switch to this one.

Windows starts it with `chronolog.exe --minimized`, which begins tracking without opening the
window. If ChronoLog is already running, `--minimized` does nothing.

### How time is counted

- "Opens" and "Sessions" mean the number of sessions. "App switches" counts every change of
  program that was seen.
- A session's duration counts focused time only, so a short visit elsewhere is never counted
  twice.
- Sessions are split at midnight. Time while the PC sleeps is not counted.

**Away detection.** You are not marked away while the focused window is fullscreen, while audio
is playing on any output device, or while the focused program is in `afk_exempt`. So:

- The 5 minutes before the timeout count as active time.
- Music left playing, or a fullscreen window left open, keeps counting while you are away.
- A focused Discord window counts as active (it is in `afk_exempt` by default).
- Controller input does not reset the timer; games are normally covered by the fullscreen or
  audio rule.

## Configuration

The settings file is `%APPDATA%\ChronoLog\config.toml`. It is created on first launch, with a
comment on every option; [`config.example.toml`](config.example.toml) is the same file.

Common settings are in the **Settings** view. The browser list, browser rules and friendly
names are edited in the file; press **Save** in Settings or restart ChronoLog afterwards.

Plain settings go first, and the sections in `[square brackets]` go after them:

```toml
# Never tracked. A list here replaces the default list, so keep the entries you still want.
blacklist = ["Bitwarden.exe", "LockApp.exe", "chronolog.exe"]

# Never marked as away while focused.
afk_exempt = ["mpv.exe", "vlc.exe", "discord.exe"]

# Title text on the left, site name on the right.
[browser_rules]
"WhatsApp" = "WhatsApp Web"
"Instagram" = "Instagram"
"GitHub" = "GitHub"
"YouTube" = "YouTube"

# Friendly names, by executable or browser product name.
[aliases]
"eldenring.exe" = "Elden Ring"
"Google Chrome" = "Chrome"
```

Program names are matched without regard to letter case. To find a program's executable name,
hover over it in the **Today** view.

### Browser names

For the programs in `browsers` (`chrome.exe`, `helium.exe`, `msedge.exe`, `brave.exe`,
`firefox.exe`), ChronoLog reads the product name from the program file and lists `Helium`,
`Google Chrome`, `Microsoft Edge` and so on. Give a browser's alias by that product name.

### Time per site (`browser_rules`)

- A rule matches when the title of the focused browser window contains the text on the left,
  ignoring case. If several rules match, the longest text wins.
- Matched time is listed as `GitHub (Helium)`. Other pages are listed as `Helium`.
- Rules see the title of the tab, not its address. Any page whose title contains the text
  counts, including pages in private windows.
- Changing tabs moves time to another site but is not an app switch.

No rules are set by default, and without rules ChronoLog never reads window titles.

## Reports and data

Everything is in `%APPDATA%\ChronoLog\`:

| Item | Contents |
|---|---|
| `config.toml` | Settings |
| `chronolog.db` | SQLite database (`sessions`, `daily_stats`, `background_audio`, `reports`) |
| `reports\` | Generated reports |
| `exports\` | CSV exports |

Set the `CHRONOLOG_DATA_DIR` environment variable to use a different folder, for example to
try things out without touching your real data. It runs next to your normal ChronoLog.

### File names

```text
0001_daily_YYYY-MM-DD.md      0001_daily_YYYY-MM-DD.json
0002_weekly_YYYY-Www.md       0002_weekly_YYYY-Www.json
```

The number is shared by daily and weekly reports, goes up by one each time and is never
reused. `YYYY-Www` is an ISO week, Monday to Sunday.

- **Daily:** totals, app ranking, timeline and background audio.
- **Weekly:** totals, daily average over days with activity, top 10 programs, the change from
  the previous week (such as `+2h 15m (+18%)`) and background audio.

Part of a daily report, with made-up data:

```markdown
## App Ranking

| # | App | Time | Share | Sessions |
|---:|---|---:|---:|---:|
| 1 | Elden Ring | 2h 10m | 52.0% | 3 |
| 2 | GitHub (Helium) | 1h 15m | 30.0% | 6 |
| 3 | Google Chrome | 45m | 18.0% | 4 |

## Background Audio

| App | Time |
|---|---:|
| Discord.exe | 1h 52m |
```

In JSON, durations are in seconds (`*_secs`), with readable text next to them. Each app and
timeline entry has `app_name` (the executable), `product` and `site` (`null` when not known)
and `display_name`.

## CSV export

In the **Reports** view, **Export CSV** exports the chosen day or week, and **Export All to CSV**
exports everything tracked so far. The folder with the files opens when they are ready. Every
export gets a new folder, so a file you have edited is never overwritten.

| File | One row per | Columns |
|---|---|---|
| `..._days.csv` | day | date, weekday, week, active and AFK time, app switches, most used app |
| `..._apps.csv` | day and app | date, week, app, program, website, time, share, sessions |
| `..._timeline.csv` | interval | date, week, start, end, duration, app, program, website |
| `..._background_audio.csv` | day and program | date, week, app, program, time |

- Times are written twice: as `h:mm:ss`, and as a plain number of hours or minutes. Use the
  number columns for totals and charts: in Excel a sum of `h:mm:ss` cells starts again at zero
  after 24 hours unless you format it as `[h]:mm:ss`.
- The column separator and decimal mark follow your Windows regional settings, so the files open
  correctly with a double click in Excel.
- In LibreOffice Calc, tick **Detect special numbers** in the import window, or the `h:mm:ss`
  columns are read as text. In Google Sheets, check that the separator and the decimal mark
  match the language of the spreadsheet.
- The **Week** and **App** columns are handy for filters and pivot tables.

## Delete old history

**Settings → Delete old history** removes everything older than 30 days, 3 months, 6 months or
1 year, after asking you to confirm. Whole weeks are removed, so a little more than the chosen
time is kept. By default the reports and CSV exports of that time are deleted too, including
every **Export All** folder; files you added yourself are left alone. This cannot be undone.

## Privacy

ChronoLog is meant for tracking your own time. Do not install it on someone else's PC or account
without their knowledge.

Nothing leaves your PC. ChronoLog makes no network connections.

**Stored:** executable names, browser product names, the site names from your own rules,
times and durations.

**Never stored:** window titles, web addresses, keystrokes, screen contents or audio. A
browser title is compared with your rules in memory and then discarded.

A report is an ordinary file that lists what you used and when. If you give one to an online
AI assistant or another person, you are sharing that information with them.

## Troubleshooting and notes

| Question | Answer |
|---|---|
| Nothing new is recorded | Check the tray icon: grey means paused. Choose **Resume Tracking**. |
| I cannot see the tray icon | Look under the `^` arrow on the taskbar. Starting `chronolog.exe` again also opens the window. |
| "Not a valid configuration file" at start | Fix the line named in the message. ChronoLog will not start with a broken file, so a typo can never cause a blacklisted program to be tracked. |
| `cargo build` says access is denied | ChronoLog is running from `target\release`. Quit it from the tray and build again, or use the installer. |
| A program is in Background Audio but I heard nothing | It counts while a program holds an audio stream open, which can be silent. Blacklist the program to leave it out. |
| Old browser time shows as `chrome.exe` | Version 1 did not record which browser it was. Those rows are kept as they are. |

Other things worth knowing:

- Background audio is counted while you are away too, but not while tracking is paused. The
  program you are using is never counted as background audio.
- Pause is not remembered: after a restart, ChronoLog tracks again.
- A crash, power cut or Windows shutdown can lose up to the last minute.
- Blacklisting a program also hides its earlier time from views and reports. The data stays
  in the database.
- The app uses roughly 80 to 140 MB of memory, much of it for the graphics driver.
- Report "generated at" times are local time without a time zone. After a change of time
  zone, old sessions are shown in the new zone's clock but keep their date.

### Upgrading from version 1

- Quit ChronoLog from the tray before installing, so that the last minute is saved.
- The database is upgraded on first start. Existing rows are not rewritten.
- In the first weekly report afterwards, browser entries show as `(new)`, because earlier
  browser time is listed as `chrome.exe`.
- An existing `config.toml` keeps its own blacklist. Add `"chronolog.exe"` to it, and add a
  `[browser_rules]` section if you want time per site.

## Development

```powershell
cargo test                     # tests
cargo test -- --ignored        # also the test that reads the real desktop
cargo check
cargo clippy --all-targets
cargo fmt --check
```

| File | Responsibility |
|---|---|
| `src/main.rs` | Startup, single-instance guard, tracker thread |
| `src/config.rs` | `config.toml` loading, saving, defaults, browser rules |
| `src/db.rs` | SQLite schema and migrations, queries, report ID counter |
| `src/tracker.rs` | Away rules, session merge, background audio, batched writes |
| `src/tracker/probe.rs` | Windows API calls |
| `src/report.rs` | Markdown and JSON reports |
| `src/ui.rs` | Window (`egui`) |
| `src/tray.rs` | Tray icon and menu, window icon |
| `src/startup.rs` | Start with Windows, `--minimized` |
| `build.rs` | Embeds the icons in `chronolog.exe` |
| `install.ps1`, `Install-ChronoLog.cmd` | Installer |
| `assets/*.svg`, `assets/small/*.svg` | Icon drawings; `small` has one per size up to 48 pixels |

After changing a drawing, build the `.ico` files again with
`cargo run --release --manifest-path assets/generator/Cargo.toml`.

Tests are in a `tests.rs` file in the folder named after the module; those for `probe.rs` and
`main.rs` are at the end of those files.

## License

ChronoLog is free software under the [GNU General Public License v3.0 or later](LICENSE).
Copyright (C) 2027 wotoarchive-cmyk.
