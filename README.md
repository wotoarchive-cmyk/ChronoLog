# ChronoLog

A small, local-first Windows app that records how long you spend in each foreground
program or game, and writes daily and weekly reports as Markdown and JSON.

Nothing leaves your computer. Only executable names (such as `chrome.exe`) are stored,
never window titles.

## Build

You need:

- Windows 10 or 11
- [Rust](https://rustup.rs) (stable, MSVC toolchain), version 1.95 or newer
- Visual Studio or the Visual Studio Build Tools with **Desktop development with C++**
  (SQLite is compiled from source)

```powershell
cargo build --release
```

The program is `target\release\chronolog.exe`. It is a single file that you can copy anywhere.

```powershell
cargo test          # run the tests
cargo clippy        # lint
```

## Use

Start `chronolog.exe`. Tracking begins immediately.

| Action | Result |
|---|---|
| Close the window (`X`) | ChronoLog stays in the system tray and keeps tracking |
| Left-click the tray icon | Opens the window |
| Right-click the tray icon | Open, Pause/Resume Tracking, Quit |
| Start `chronolog.exe` again | Opens the window of the copy already running |

The tray icon turns grey while paused. Windows may hide new tray icons under the `^` arrow;
drag the icon onto the taskbar to keep it visible.

- **Today**: active time, AFK time, app switches, and a table of programs.
- **Reports**: previously generated reports, a button to open the reports folder, and
  generation for an earlier day or week.
- **Settings**: AFK timeout, session merge gap, blacklist and AFK-exempt programs.

The buttons at the top generate a report for today or for the current week.

ChronoLog does not start with Windows. To do that yourself, press `Win+R`, run
`shell:startup` and put a shortcut to `chronolog.exe` in that folder.

## Where your data is

`%APPDATA%\ChronoLog\`

| Item | Contents |
|---|---|
| `chronolog.db` | SQLite database (`sessions`, `daily_stats`, `reports`) |
| `config.toml` | Settings, created on first launch |
| `reports\` | Generated reports |

Set the `CHRONOLOG_DATA_DIR` environment variable to use a different folder, for example
to try things out without touching your real data.

## Configuration

See [`config.example.toml`](config.example.toml). Most options are also in the Settings view.
Friendly names are set only in the file, and need a restart or a Save in Settings:

```toml
[aliases]
"eldenring.exe" = "Elden Ring"
```

If `config.toml` cannot be read, ChronoLog shows an error and does not start, so that a typo
can never cause a blacklisted program to be tracked.

## How time is counted

- The focused window is checked every 3 seconds; only that program is credited.
- Data is written to disk every 60 seconds, and immediately on pause, quit and report
  generation. A crash, power cut or Windows shutdown can lose up to the last minute.
- Returning to a program within the merge gap (60 s) continues the same session. Its duration
  counts focused time only, so time spent elsewhere is never counted twice.
- "Opens" and "Sessions" mean the number of such sessions. "App switches" counts every change
  of focused program that was seen.
- Sessions are split at midnight. Time while the PC sleeps is not counted.

### AFK (away from keyboard)

After 5 minutes without mouse or keyboard input you are marked AFK, unless one of these is
true:

- the focused window is fullscreen,
- audio is playing on any output device,
- the focused program is in `afk_exempt`.

Consequences worth knowing:

- The minutes before the timeout is reached count as active time.
- Music left playing, or a fullscreen window left open, keeps counting while you are away.
- With `discord.exe` in `afk_exempt` (the default), a focused Discord window counts as
  active for as long as it stays focused. Remove it in Settings if you prefer.
- Controller input does not reset the idle timer; games are normally covered by the
  fullscreen or audio rule.

### Blacklist

Programs in `blacklist` are not recorded and are left out of the views and reports,
including any time recorded before they were added. That earlier data stays in the database.

ChronoLog counts its own window like any other program. To leave it out, add
`chronolog.exe` to the blacklist.

## Reports

Each report is a pair of files sharing an incremental ID that is never reused:

```
0001_daily_2026-12-20.md    0001_daily_2026-12-20.json
0002_weekly_2026-W51.md     0002_weekly_2026-W51.json
```

- **Daily**: totals, app ranking and a timeline.
- **Weekly** (ISO weeks, Monday to Sunday): totals, daily average over days that have
  activity, top 10 programs, and the change against the previous week, such as
  `+2h 15m (+18%)`.

JSON durations are in seconds (`*_secs`), with readable strings next to them.

## Project layout

| File | Responsibility |
|---|---|
| `src/main.rs` | Startup, single-instance guard, tracker thread |
| `src/config.rs` | `config.toml` loading, saving, defaults |
| `src/db.rs` | SQLite schema, queries, report ID counter |
| `src/tracker.rs` | AFK rules, session merge, batched writes |
| `src/tracker/probe.rs` | Windows API calls |
| `src/report.rs` | Markdown and JSON reports |
| `src/ui.rs` | Window (`egui`) |
| `src/tray.rs` | Tray icon and menu |

Each module's tests are in a `tests.rs` file in the folder of the same name.
