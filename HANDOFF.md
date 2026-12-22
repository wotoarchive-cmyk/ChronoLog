# ChronoLog: handoff from v1 to v2

Written 2026-12-22. Read this first in the next session, then `README.md`.

## 1. Current state (v1)

| Item | Value |
|---|---|
| Repo | `C:\Users\Lore\Documents\project\ChronoLog` |
| Remote | `https://github.com/wotoarchive-cmyk/ChronoLog.git` (private) |
| Branch | `main`, in sync with `origin/main` when this file was written |
| Latest commit | `03e8fe4`, 2026-12-20, `chore: initial ChronoLog v1 snapshot` (18 files) |
| Toolchain | Rust stable, MSVC, installed with rustup through winget. Edition 2021 |

### Runtime data: `%APPDATA%\ChronoLog\` (real user data, never overwrite or delete)

- `config.toml`: created on first launch (2026-12-20), still the default template.
- `chronolog.db`: SQLite, in use.
- `reports\`: `0001_daily_2026-12-20` and `0002_daily_2026-12-21` (each a `.md` and `.json`).

The user's copy of `target\release\chronolog.exe` is usually running. It is single-instance, so
a second launch only re-shows the first window and exits. To run the app for testing, either ask
the user to quit it, or test through unit tests. Set `CHRONOLOG_DATA_DIR` to a temp folder for any
manual run, so real data is never touched.

### Modules

| File | Responsibility |
|---|---|
| `src/main.rs` | Startup, single-instance guard (`Local\ChronoLog.ShowWindow`), tracker thread (3 s poll) |
| `src/config.rs` | `config.toml` load, save (`toml_edit`, keeps comments), defaults, `deny_unknown_fields` |
| `src/db.rs` | SQLite schema, batched writes, range queries, report ID counter |
| `src/tracker.rs` | `Engine`: AFK rules, session merge, midnight split, 60 s batched flush |
| `src/tracker/probe.rs` | Windows calls: foreground exe, idle time, fullscreen, audio peak (COM) |
| `src/report.rs` | Daily and weekly Markdown and JSON reports |
| `src/ui.rs` | egui window: Today, Reports, Settings |
| `src/tray.rs` | Tray icon and menu |

Each module has its tests in a `tests.rs` file in the folder of the same name.

### SQLite schema (`PRAGMA user_version = 1`)

```sql
sessions(id INTEGER PRIMARY KEY, app_name TEXT, day TEXT /* local YYYY-MM-DD */,
         start_at INTEGER /* unix s */, end_at INTEGER, duration_secs INTEGER /* focused time only */)
         + index idx_sessions_day(day)
daily_stats(day TEXT PRIMARY KEY, afk_secs INTEGER DEFAULT 0, switch_count INTEGER DEFAULT 0)
reports(id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT CHECK IN ('daily','weekly'),
        period TEXT, created_at INTEGER, md_file TEXT, json_file TEXT)
```

**Migration trap:** `Db::init` runs the whole `SCHEMA` string on every open, and that string ends
with `PRAGMA user_version = 1;`. There is no version check and no migration code yet. A v2 schema
change must read `user_version` before running the schema, apply migrations in order, and only
then write the new version. Otherwise every launch resets the version to 1.

### Last verification (2026-12-22, on commit `03e8fe4`)

| Command | Result |
|---|---|
| `cargo test` | exit 0, 33 passed, 0 failed, 1 ignored (`windows_queries_work_on_this_machine`, run it with `cargo test -- --ignored --nocapture`) |
| `cargo check` | exit 0 |
| `cargo clippy --all-targets` | exit 0, no warnings |
| `cargo fmt --check` | exit 0 |

Not covered by any check: a real 5-minute AFK transition, a real fullscreen game, hand-clicked
tray menus, the Open Reports Folder button, Windows shutdown.

## 2. Open notes and known issues from v1

1. **Unexplained gap in the first real run.** Report #1 (generated 2026-12-20 17:12) shows 147 s
   active, 0 s AFK, and its last interval ends at 15:14. The database was not written again after
   17:12:43 for at least 6 minutes. Unpaused tracking writes every minute, so the app was either
   paused or not recording. Since then it has worked: a report for 2026-12-21 exists (45 KB), and
   the database was written on 2026-12-22 at 10:20 by a copy started at 09:34. A manual pause is
   the likeliest cause, but **the user has not confirmed it**. Ask them whether they paused around
   15:14 on 2026-12-20. If they did not, treat it as a tracking bug. The tracker loop
   (`spawn_tracker` in `src/main.rs`) showed no obvious fault when read.
2. **Memory while hidden in the tray: about 136 MB.** Measured on the release build (working set
   136 MB, private 131 MB). The largest modules in the process are the NVIDIA OpenGL driver
   libraries (`nvgpucomp64.dll`, `nvoglv64.dll`) that the `eframe` glow window loads. CPU is
   negligible (47 ms over 30 s). The only fix found so far is to run the tracker without a window
   and create the window on demand. That is a larger change and was not agreed.
3. **Minor timestamp limits** (no bugs found):
   - `generated_at` is local time without a UTC offset, while `start_at` and `end_at` carry one.
     It is ambiguous in the repeated hour when clocks go back.
   - If the PC's time zone changes, old sessions show in the new zone's clock but keep their date.
   - Around midnight, up to one poll interval (3 s, at most 15 s) from before 00:00 can be counted
     in the new day's duration.
4. A Windows shutdown or crash can lose up to the last 60 s (batched writes).
5. `chronolog.exe` appears in reports because it tracks its own window (README now says how to
   blacklist it). v2 fixes this by default, see below.

## 3. Agreed v2 scope

### 3.1 Self-tracking off by default

- Add `chronolog.exe` to the default `blacklist` in `Config::default()` (`src/config.rs`) and in
  `config.example.toml`. The test `shipped_template_matches_the_built_in_defaults` enforces that
  the two match.
- The user's existing `%APPDATA%\ChronoLog\config.toml` has an explicit blacklist, so a new default
  does not reach it. Tell the user to add `chronolog.exe` in Settings or by hand. Do not edit their
  file yourself.
- Old `chronolog.exe` rows stay in the database and are only hidden by the blacklist.
- Update the README sentence added in v1 that tells users to blacklist it themselves.

### 3.2 Helium browser identification

- The user runs **Helium** (installed with `helium_0.22.7.1_x64-installer.exe`). Its executable is
  `C:\Users\Lore\AppData\Local\imput\Helium\Application\chrome.exe`, so v1 records it as
  `chrome.exe`. Verified on 2026-12-22: the file exists and its version info says
  `FileDescription = Helium`, `ProductName = Helium`, `CompanyName = The Helium Authors`,
  `InternalName = chrome_exe`, `OriginalFilename = chrome.exe`, `ProductVersion = 159.0.8154.112`.
- **Real Google Chrome is installed too** (`C:\Program Files\Google\Chrome\Application\chrome.exe`)
  and was running at the same time. Both report as `chrome.exe`, so an alias on the exe name alone
  would label Chrome as Helium, or the reverse. The two must be told apart by full path or by
  version-info strings.
- Goal: report Helium as `Helium` and Chrome as its own name (for example `Google Chrome`), with
  the browser rules in 3.3 applying to both.
- `image_path` in `src/tracker/probe.rs` already reads the full path. Reading version info needs
  the `windows` feature `Win32_Storage_FileSystem`. Prefer `ProductName` or `FileDescription`
  over the install path, because a different install folder (the `imput` folder name is the
  installer's choice) or a portable copy would break a path rule. Look the metadata up once per
  executable path and cache it, not on every 3 s poll.
- Open design question: the stored `app_name` is the key for merging, ranking and the blacklist.
  Decide whether to store a resolved name such as `Helium` or keep `chrome.exe` and resolve the
  display name at report time. Resolving at report time keeps old rows consistent, but two
  browsers sharing one `app_name` cannot be separated afterwards, so any change must leave old
  `chrome.exe` rows readable and must not rewrite them.

### 3.3 Browser rules (in memory only)

- For configured browsers (`chrome.exe`, `helium.exe`, `msedge.exe`, `brave.exe`, `firefox.exe`),
  read the foreground window title only in memory. Match it case-insensitively by substring against
  `[browser_rules]` in `config.toml`, for example `"WhatsApp" = "WhatsApp Web"`,
  `"Instagram" = "Instagram"`, `"GitHub" = "GitHub"`, `"YouTube" = "YouTube"`.
- **Never** write a raw window title to SQLite, reports, logs or error messages.
- `Config` uses `deny_unknown_fields`, so the new section needs a field, a default, a test, and a
  place in `config.example.toml`. `[aliases]` is documented as "keep at the end of the file", so
  decide where the second table goes. Saving through `toml_edit` must keep comments and both tables.
- **Open design question to settle before coding:** how a matched rule is stored. It could become
  part of `app_name`, or a new column. That decides whether a tab change starts a new session, and
  so how it affects "Opens", the merge gap and "App switches".

### 3.4 Background audio as a separate metric

- Extend the COM probing (`IAudioSessionManager2` / `IAudioSessionEnumerator`) to find which
  processes have an active audio session, for example `Discord.exe` during a voice call while a
  game is focused. The `Media_Audio` feature of the `windows` crate is already enabled. The current
  probe only reads the peak level of each output device (`audio_is_playing`).
- Store it in a new table (`background_audio` or `audio_sessions`) through a real migration (see
  the trap in section 1). Aggregating seconds per day and app keeps writes small.
- It must **not** change `active_secs` or `app_switches`, so there is no double counting.
- Show it in daily and weekly `.md` and `.json` reports (add fields and sections, keep the
  existing ones stable) and compactly in the Today view.
- The existing AFK exception for "any audio is playing" stays as it is unless the user asks.

## 4. Working conventions and constraints

- **English only**: UI, tray, reports, config comments, code comments, errors, docs.
- **TDD**: write the failing test first and watch it fail for the right reason.
- Keep the stack: `egui`/`eframe` (glow), `tray-icon`, `rusqlite` (bundled). Keep CPU and RAM low.
  Poll every 3 s, flush every 60 s. Do not add HTTP, MCP, LLM categorisation, charts, or autostart.
- Privacy: executable names only. No window titles in storage (see 3.3).
- Before committing or pushing, all four must pass:
  `cargo test`, `cargo check`, `cargo clippy --all-targets`, `cargo fmt --check`.
- Never touch `%APPDATA%\ChronoLog\`. Use `CHRONOLOG_DATA_DIR` in a temp folder for manual runs.
- Shell note: in this environment `GIT_TERMINAL_PROMPT=0` and `GCM_INTERACTIVE=never` are preset.
  Remove them (`Remove-Item Env:GIT_TERMINAL_PROMPT, Env:GCM_INTERACTIVE`) before `git push`, or the
  credential manager cannot sign in.
