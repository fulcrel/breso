# Changelog

All notable changes to **Breso** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0/).

## [Unreleased]

### Added
- **Lightweight Team tasks (Workflow + Swarm)** integrated into the existing task system: pick the **Agent / Workflow / Swarm** template directly inside the unified New Task dialog (explicit local project, no implicit project fallback; Workflow/Swarm start automatically on creation). A Team appears as a composite task in the Sidebar, Mission Control, and Waiting Inbox with nested members and aggregate Attention. **Workflow** runs fixed `Plan → Run → Review` stages with **Auto** routing by default or per-stage manual harness + optional model (blank uses CLI current default), starts immediately, auto-advances only on confirmed completion, guards against stale startup Attention, and asks for confirmation when completion is heuristic. **Swarm** starts an editable default Coordinator that decomposes the goal into named `@handle` Workers/Verifier members through `Breso new --project <p> --team <id> --role <role> --handle @<name> --model <model> --worktree` and posts to a shared Board (`Breso team post`). Team setup defaults to **Auto** routing: deterministic, inspectable scoring of built-in heuristic capability profiles (planning, coding, testing, review, research, docs, orchestration, speed) over installed Harnesses for Workflow stages, the Swarm Coordinator, and every canonical role (Planner / Implementer / Tester / Reviewer / Verifier / Researcher / Docs), with Verifier preferring a different Harness from Implementer when confidence allows. Built-in profiles leave the model blank so each CLI uses its own current/default model; Breso does not hardcode guessed model ids (hardcoded manual model presets were removed for the same reason). Auto routing never calls a model API and never picks randomly; ties, weak matches, or unavailable profiles stop the start and ask the user to switch to **Manual**, where the Coordinator and every role/stage are chosen explicitly. Users who want automatic selection among concrete models they actually have can add or replace `(agent_id, model)` profiles through `auto_route_profiles` in `config.json`. The resolved mapping is stored with the run and enforced when members are created. The Coordinator only decomposes the goal and chooses each member's role from the fixed catalog (unknown labels normalize to Implementer); Breso launches each member with the configured harness + model for that role and ignores Coordinator-supplied `--agent` / `--model` overrides. Coordinator/Worker command-permission prompts surface as a **Needs approval to run a command** Team warning with member badge, toast, and native OS notification (including hookless CLI prompt detection); a Coordinator that ends without creating members is marked Needs attention instead of Completed. Team detail shows the Workflow stepper + active-stage panel + handoff cards or the full-height Swarm Board + Members panels. Opening a waiting task from Needs You / Mission Control acknowledges it and clears its Needs You badge immediately (new attention episodes surface again). Workflow and Swarm are visually distinct everywhere: Mission Control / Waiting Inbox cards and Needs You rows show a blue **WF** / amber **SW** kind tag, kind-colored team sigil and `Team Workflow` / `Team Swarm` label, and kind-specific previews (Workflow stage/handoff summary vs Swarm members/Board) with attention notices kept visible; Sidebar tags and Team detail badges use the same blue/amber semantics. Context transfer uses workspace state plus credential-filtered, bounded Brief/Handoff artifacts and a Git snapshot under Breso's app data dir (never the raw terminal scrollback verbatim). Team runs persist in `teams.json`; local projects only. Follow-up delivery (`Breso send` and Swarm Board messages) now pastes the body, waits for TUI paste handling, then sends Enter separately with retries until the target session is actually Running (or freshly Attention) — fixing Workers/Coordinators being left Idle with an unsubmitted draft. Deliveries to the same session are serialized, retries stop once the draft leaves the composer, and automated input is withheld (with an explicit notice) whenever an approval prompt or interactive question/selection/startup dialog owns the input area so Enter can never approve a command or answer an overlay; Team ticks also stop treating Idle as Running and surface **Idle · prompt not submitted** warnings for unstarted members. Workflow completion shows an **Open final handoff** action, and Swarm Board `RESULT` posts are highlighted for review. Swarm closeout generates a durable `summary.md` (members, branches, decisions, Board results), provides explicit per-branch Merge with persisted merged state, and Teams interrupted by app restart auto-resume once from saved stage/handoff/pending-question/Board state. Blocking decision gates via `Breso team ask --team <id> --author <who> --question <text> --choices "<A>|<B>"` surface in Needs You and Team detail and wake the target session with the chosen answer; automation and remote shells can answer with `Breso team answer --team <id> --answer <choice> [--question-id <id>] [--json]`. Merge conflicts during per-branch Merge abort safely (`git merge --abort`), leave the main checkout clean, and report the conflicting files in the error.

## [0.2.0] - 2026-12-18

### Added
- **Expanded CLI Agent Support**:
  - Added built-in presets, official monochrome brand marks, and documented install/usage for **GitHub Copilot CLI**, **Cursor CLI**, **Qwen Code**, **Amp**, **Cline CLI**, and **Kilo Code**, plus built-in **Pi** support; retired the untouched built-in **Aider** preset.
  - Exact folder-scoped conversation resume for Qwen (`--resume <id>`), Cursor (`--resume <chatId>`), Cline (`--id <session-id>`), Copilot (`--resume=<session-id>`), and Kilo (`--session <id>`), with folder-scoped fallback where supported and picker args for manual selection; never resumes a conversation from another repository.
- **Mission Control & Demo Experience**:
  - Project-grouped fixed-order Mission Control grid, optional status lanes, Waiting Inbox priority queue, multi-select broadcast, official agent sigils, and `Breso --demo` isolated synthetic fleet timeline.
- **Zero-Server Mobile Remote Control**:
  - Built-in pure-Rust HTTP + WebSocket PWA with one-time QR pairing, `/api/health` reachability verification, `localhost.run` + `cloudflared` fallback, and stable channels (`Tailscale`, `Cloudflare Fixed Domain`, custom fixed port).
- **Credential-Safe Auto Titles**:
  - Auto-title detection blocks passwords/API keys/tokens (including CLI auth prompts and device/OAuth codes) from input and OSC titles, suppresses secret lines across TUI redraws, and repairs leaked non-custom titles on task load.
- **Cross-platform OS abstraction (`src/core/platform/`) & Windows 10/11 support**:
  - Native Windows shell support for **PowerShell 7 (`pwsh.exe`)**, **Windows PowerShell 5.1 (`powershell.exe`, UTF-8 BOM)**, **Command Prompt (`cmd.exe`)**, and **WSL2 distros (`wsl.exe`)**.
  - Windows System Proxy detection via WinHTTP/WinINet (`WinHttpGetIEProxyConfigForCurrentUser`) with `ProxyOverride` (`;`, `<local>`, `10.*`) bypass rules.
  - Win32 Job Object process tree cleanup (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), Toolhelp32 foreground process detection, safe `ShellExecuteW` URL/file opening, and Windows Terminal (`wt.exe`) handoff.
  - Cross-platform titlebar controls (Windows Minimize / Maximize / Close with `WindowControlArea` Snap Layouts), `Ctrl+Shift` / `Alt+1..9` workspace shortcuts preserving terminal `Ctrl+C`, Windows CJK font fallbacks, and Windows icon/PerMonitorV2 DPI/UTF-8 manifest (`build.rs`).
- **Cross-platform self-invoked lifecycle hooks (`Breso --emit-hook`)**:
  - Replaces `/usr/bin/curl` and POSIX shell scripts with a sub-5ms built-in loopback notifier authenticated via `BRESO_HOOK_TOKEN` / `X-Breso-Token` header and `POST`-only loopback `Host` validation.
- **Declarative Custom CLI Agents**:
  - New **Settings → Agents** tab to add custom CLI agents (`command`, `args`, `resume_args`, hook protocol), hide/show built-in presets, and edit `config.json` without recompiling.
  - Versioned config & task schemas (`schema_version: 2`) with backward-compatible legacy migration and non-destructive corrupt-config backup + toast notification.
- **Zero-Server Remote SSH Projects & Remote Agents (`src/core/remote_ssh.rs`)**:
  - First-class SSH projects alongside local folders in the sidebar (with custom display names, Pin, Groups, Drag-and-Drop, and 1-click `~/.ssh/config` host pills — zero remote server binary uploaded).
  - Supports optional private key / `.pem` (`IdentityFile -i`) and optional password stored strictly in **macOS Keychain / Windows Credential Manager / Linux Secret Service** via OpenSSH `SSH_ASKPASS` (never written to `config.json`, host-key prompts strictly rejected).
  - Native OpenSSH PTY sessions with Unix `ControlMaster` multiplexing, optional `tmux` keep-alive across network drops, `ssh -R` reverse proxy live hot-switching, reverse status hooks (graceful `ExitOnForwardFailure=no` degradation), automatic remote CLI agent detection & 1-click remote install, external terminal SSH handoff, and on-demand remote Git branch, Diff, and file preview.
- **Git Worktree Task Isolation (`src/core/git_worktree.rs`)**:
  - Optional per-task `Isolate in Git Worktree` toggle in **New Task** plus a global default toggle in **Settings → Terminal & Shell** (`default_git_worktree`).
  - Stores isolated worktrees cleanly under `~/.config/breso/worktrees/` on dedicated `breso/<slug>` branches, marks tasks with `⑂`, and offers **Keep Worktree** / **Remove Worktree** (with dirty-state warning) on close.
- **Native Desktop Notifications (`src/core/notifications.rs`)**:
  - Edge-triggered macOS (`terminal-notifier` click-to-focus + `osascript` fallback), Windows (PowerShell WinRT Toast), and Linux (`notify-send`) notifications when background agents wait for input (`Settings → Terminal & Shell` toggleable).
- **Right-Panel 3-State Transparent Git Commit / Push / PR (`src/core/git_ops.rs`)**:
  - Per-file staging checkboxes (never blind `git add -A`), live single-line `$ git ...` command preview before execution, compact success bar with Commit SHA / clickable PR URL + collapsible output log, and auto-expanded stderr with **Copy Error** and **Fix in Agent →** on failure.
- **In-Task Collapsible Companion Shell (`⌘⇧\` / `Ctrl+Shift+J`)**:
  - Lightweight split shell bound to the active task's exact Git worktree, SSH host, and proxy route without cluttering the sidebar or Attention Queue; auto-cleaned up when the parent task closes.
- **Local CLI Control Plane (`src/core/ipc_server.rs`)**:
  - Sub-5ms `Breso list | new | send | tail | focus` subcommands over authenticated loopback IPC (`0600` `~/.config/breso/ipc.json`), with `BRESO_BIN` and `BRESO_SESSION_ID` injected into every spawned terminal.
- **Bilingual UI (English Default + Simplified Chinese)**:
  - Instant live language switch (`English (Default)` / `简体中文`) in **Settings → Appearance** covering native menus, sidebars, context menus, right panel, terminal overlays, modals, and all input placeholders.
- **Attention Queue & Hybrid Historical Session Wake-Up**:
  - Topbar `N waiting` pill and `⌘⇧A` / `Ctrl+Shift+A` shortcut to jump straight to background agents waiting for input.
  - Clicking a task in the sidebar / Quick Switcher / `⌘1..9` immediately displays its saved ANSI snapshot and auto-resumes; rapid keyboard cycling (`⌘[` / `⌘]`) previews dormant snapshots without mass-spawning PTYs, waking immediately on click or keypress.
- **CI, Release & OSS Governance**:
  - Cross-platform GitHub Actions CI matrix (`macos-latest`, `windows-latest`, `ubuntu-latest`), Windows portable ZIP release bundling + `SHA256SUMS.txt`, `CODE_OF_CONDUCT.md`, Issue & PR templates.

### Changed
- Replaced the experimental IM bot integration (Feishu/Telegram/Discord/webhook) with the built-in QR/PWA mobile remote control; deleted `src/core/im_bot.rs` and `docs/IM_REMOTE_SETUP.md`.
- Replaced the 8ms terminal render polling loop with event-driven `tokio::sync::Notify` wakeups (0 Hz idle CPU).
- Replaced lock-held PTY writeback with a lock-free bounded writer queue, eliminating resize/DSR deadlocks.
- Consolidated per-session foreground watcher threads into a single shared background watcher and split UI background timers into independent non-blocking tasks.
- Unified `ProxyMode::Direct` through the session loopback router for zero-restart live switching between `Direct`, `System Proxy`, and `Custom` profiles.
- Upgraded ANSI snapshot persistence to preserve background colors, underline/inverse attributes, combining marks, and line-boundary truncation.

### Fixed
- Fixed Windows URL/file command injection risk by replacing `cmd /C start` with direct `ShellExecuteW`.
- Fixed HTTP `CONNECT` tunnel data loss when upstream proxies coalesce response headers with initial TLS bytes.
- Fixed `HookServer` partial TCP read truncation, `GET` CSRF/DNS-rebinding exposure, and URL query token leakage.
- Fixed `O(N²)` artifact rescanning on long sessions, `read_file_preview` unbounded memory allocation, and `agy` folder-scoped session matching.
- Fixed sidebar project and task drag-and-drop reordering across pinned, ungrouped, and grouped buckets.
- Fixed GPUI re-entrant entity borrow `SIGABRT` crashes on dormant session wake-up and `TextInput` callbacks via `window.defer`, and ensured dormant snapshots resize cleanly across the full viewport.
- Fixed sidebar context menu clipping when the projects list fills the viewport by lifting menus to a root-level viewport-clamped overlay with upward bottom-edge flip and true right-click support, plus modal viewport clamping and `TextInput` click-to-cursor / double-click / Tab navigation.
- Fixed terminal rendering: `BOLD | ITALIC` combinations, `STRIKEOUT`, combining characters, DECSCUSR cursor shapes, `Alt+<char>` forwarding, mouse press/drag/release reporting, and IME candidate window positioning.

## [0.1.0] - 2026-12-10

### Added
- Initial pure-Rust GPUI + `alacritty_terminal` desktop workspace for macOS.
- Sidebar project/task tree, right-hand `Changes / Links / Files` drawer, embedded HTTP/CONNECT + SOCKS5 local proxy router, iTerm2 profile sync, and external terminal handoff.
