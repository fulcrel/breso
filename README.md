<p align="center">
  <img src="assets/icons/icon.png" width="84" height="84" alt="Breso icon" />
</p>

<h1 align="center">Breso</h1>

<p align="center">
  <strong>Keep the real CLI. Own the fleet.</strong><br/>
  An ~8 MB pure-Rust native GPU control room for parallel CLI coding agents — zero Electron, zero remote daemon, zero telemetry.<br/>
  Run <code>Claude Code</code>, <code>Codex</code>, <code>Gemini CLI</code>, <code>Antigravity (agy)</code>, <code>OpenCode</code>, <code>Pi</code>, <code>GitHub Copilot CLI</code>, <code>Cursor CLI</code>, <code>Qwen Code</code>, <code>Amp</code>, <code>Cline CLI</code>, <code>Kilo Code</code>, custom CLIs, and native shells side by side with <strong>GPUI</strong> + <strong>alacritty_terminal</strong>.
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License" /></a>
  <a href="https://github.com/fulcrel/breso/actions/workflows/ci.yml"><img src="https://github.com/fulcrel/breso/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://github.com/fulcrel/breso/releases"><img src="https://img.shields.io/github/v/release/fulcrel/breso?include_prereleases&label=release" alt="GitHub Release" /></a>
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%2010%2F11%20%7C%20Linux-38bdf8.svg" alt="macOS, Windows, Linux" />
  <img src="https://img.shields.io/badge/telemetry-zero-4ade80.svg" alt="Zero Telemetry" />
</p>

<p align="center">
  <strong>English</strong> ·
  <a href="./README_CN.md">简体中文</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#why-breso">Compare</a> ·
  <a href="#mobile-remote-control">Mobile Control</a> ·
  <a href="SECURITY.md">Security</a>
</p>

<p align="center">
  <img src="assets/screenshot.png" alt="Breso — Native GPU workspace for parallel CLI coding agents" width="100%" />
</p>

---

## Why Breso? (And Why Real Terminals?)

Not another chat wrapper. Not another Electron IDE. Not another tmux.

If you only run one agent for Q&A, a GUI chat wrapper is often more convenient. The reason Breso keeps the **real native PTY** is pragmatic, not nostalgic: coding CLIs evolve weekly (new interactive permission menus, plan modes, slash commands, subagent indicators, keybindings). Chat wrappers lag behind every CLI release and always leave features you can only reach in the terminal. Breso renders the **real CLI with zero adapter lag**, and solves the parts of raw terminals that break down at 5–10 parallel agents: status awareness, approval queues, unified Diff/Markdown file modals, cross-harness post-turn reviews, mobile QR control, zero-server SSH, and hot-switched proxies.

### Where Breso Fits

| Dimension | **Breso** | **Orca** (`stablyai/orca`) | **T3 Code** | **Herdr** (`herdr.dev`) |
|---|---|---|---|---|
| **Core Model** | Pure-Rust native GPU shell + real PTY + lightweight workbench | Full Electron/WebView ADE (`xterm.js` + chat + browser tabs) | GUI control plane (chat/threads/PRs outside terminal) | Rust terminal multiplexer ("tmux for AI agents") |
| **Footprint & IME** | **~8 MB**, Metal / DX11 / Vulkan, **idle 0 Hz**, **native CJK IME** | Heavier desktop runtime | Desktop / Web / Mobile control plane | Lightweight Rust multiplexer |
| **Remote SSH** | **Zero-server** (`~/.ssh/config` + OS Keychain + optional `tmux`) | Remote server runtime (`orca serve`) | Control-plane companion architecture | Requires Herdr server daemon on remote host |
| **Mobile Control** | **Built-in QR PWA** (`localhost.run` / `cloudflared` / Tailscale / fixed port) | Companion mobile apps + remote service | Companion mobile apps | Mobile SSH / companion app |
| **Git Worktrees** | **Direct folder by default**, opt-in Worktree per task | Worktree-first isolation per task | Parallel worktree branches | Manual / script-driven |
| **Cross-Harness Check** | **Native headless post-turn subagents** (`codex exec -o` / `claude -p` / `agy -p`, **no hard timeout**) + Workflow/Swarm | Parallel tasks inside ADE | In-thread delegation / model switching | CLI / socket API orchestration |
| **Per-Session Proxy** | **Built-in local HTTP/CONNECT + SOCKS5 router (no restart)** | External / global | External / global | External / global |
| **Telemetry / Account** | **Strictly zero telemetry, zero cloud account** | Varies by remote/sync features | Varies by companion services | Local-first |

**Pick the right tool:** want to leave the terminal behind for a unified chat UI? Try **T3 Code**. Want an all-in-one Electron ADE with worktree-first isolation and embedded browser tabs? Try **Orca**. Want a persistent remote daemon multiplexer with tmux-style panes and socket scripting? Try **Herdr**. Want an **8 MB pure-Rust native console** with real CLIs, native CJK IME, zero remote daemon, hot proxy switching, unified Diff/Markdown preview, and zero-timeout cross-harness reviews? **That's Breso.**

---

## Quick Start

### Instant demo (no agents, config, or network needed)

```bash
# From source:
cargo run --release -- --demo

# Or using the installed macOS app binary (not added to PATH by the DMG):
/Applications/Breso.app/Contents/MacOS/Breso --demo
# Windows portable ZIP: run .\Breso.exe --demo in the extracted folder
```

Launches an isolated synthetic fleet timeline (always marked **DEMO**) with the same official-logo agent sigils, calm card chrome, styled terminal previews, fixed project lanes, and accent action buttons as Mission Control. It never reads or writes your real config, tasks, keychain, or projects.

### Option 1: Prebuilt Binaries (macOS & Windows)

1. Download the latest archive from **[GitHub Releases](https://github.com/fulcrel/breso/releases)**:
   - **macOS (Apple Silicon / Intel)**: `Breso_<version>_aarch64.dmg` or `Breso_<version>_x86_64.dmg` → drag **Breso.app** into `/Applications`.
   - **Windows 10 / 11 (x64 Portable)**: `Breso_<version>_x86_64_windows.zip` → extract and launch `Breso.exe`.
2. **Unsigned build first-launch note**:
   - **macOS**: clear Gatekeeper quarantine once:
     ```bash
     xattr -cr /Applications/Breso.app
     ```
   - **Windows**: if SmartScreen prompts, click **More info → Run anyway** (or build from source below).

### Option 2: Build from Source (Rust 1.88+, Zero Node.js)

```bash
git clone https://github.com/fulcrel/breso.git
cd breso
cargo run --release
```

Build native packages locally:

```bash
# macOS Breso.app + DMG
bash scripts/bundle_macos.sh
```

```powershell
# Windows portable ZIP
.\scripts\bundle_windows.ps1
```

---

## Core Features

### 1. Native GPU Terminal & Multi-Agent Mission Control
- **Pure Rust (`GPUI` + `alacritty_terminal`)**: PTY bytes feed straight into `alacritty_terminal` and render via **Metal** (macOS), **DirectX 11** (Windows), or **Vulkan** (Linux) with **0 Hz idle CPU** when output is quiet.
- **Mission Control live wall & Waiting Inbox**: Default **project-grouped fleet grid** with fixed project order and creation order inside each project, so status changes update cards in place and never move them. `s` or the header tabs switch to the optional **status lanes** (Needs You / Working / Ready / Sleeping); the **Waiting** filter and Waiting Inbox switch to a one-column priority queue (approval before finished turns, oldest waiting first). Four compact stat tiles summarize the fleet; **Needs You** and **Working** are also one-click filters. Agent identity is terminal-native and quiet: each agent gets an **agent sigil** (its monochrome official brand mark, tinted with the agent accent, in a hairline square; custom/unsupported agents fall back to a geometric glyph), a 2px desaturated accent stripe and a monospace agent tag — no mascots, no flashing halos, no color-filled lane boxes. State is carried by a static monospace status token (small square dot + label) and hairline borders, with amber reserved for Needs You. Cards have fixed title / preview heights, resize to the visible stage (sidebar / right drawer), show a bounded terminal preview with the newest line marked `▸`, and display runtime labels (`working`, `waiting`, `ready`) with output age. Mission Control has no continuous animation; only the focused terminal pulses on new output. Explicit Attention semantics (viewing never clears Attention — respond in the terminal, press `d` / ✓ Done to dismiss, or run `Breso ack`), keyboard focus + **Peek** overlay (`↑/↓` or `j/k`, `Space`, `Enter`), multi-select + **Broadcast** (`x` or Shift-click to select, `b` to send one line to all selected live agents), and a dedicated **Waiting Inbox** (`⌘⇧A` / `Ctrl+Shift+A`) so no blocked agent approval goes unnoticed.
- **Lightweight Team tasks (Workflow + Swarm), integrated into tasks**: Choose **Workflow** or **Swarm** directly in the unified **New Task** dialog for the selected project (local projects only; explicit project, never an implicit fallback; Team runs start automatically on creation). The Team is a composite task in the Sidebar, Mission Control, and Waiting Inbox with aggregate status/Attention and nested members. **Workflow** runs fixed `Plan → Run → Review` stages with **Auto** routing (default) or a manual harness + optional model per stage (blank model uses the CLI's own current default); it starts immediately, advances only on confirmed completion, pauses for CLI approvals, and asks for confirmation when completion is only heuristic. **Swarm** starts an editable default Coordinator that assigns named `@handle` Workers and Verifier(s) in isolated worktrees via `Breso new --team <id> --role ... --handle ...` and posts to a shared public Board (`Breso team post`). Team setup defaults to **Auto** routing, which deterministically scores built-in heuristic capability profiles (planning, coding, testing, review, research, docs, orchestration, speed) of installed Harnesses for every Workflow stage, the Swarm Coordinator, and each canonical Swarm role (Planner / Implementer / Tester / Reviewer / Verifier / Researcher / Docs); the Verifier prefers a different Harness from the Implementer when confidence allows. Built-in profiles leave the model blank so each CLI uses its own current/default model — Breso never guesses model ids that the installed CLI or account may not support. Automatic routing never calls a model API and never picks randomly: ties, weak matches, or missing profiles stop the start with a warning and ask you to switch to **Manual**, where you explicitly choose the Coordinator and each role (or each Workflow stage). Users who want automatic model selection among models they actually have can add or replace `(agent_id, model)` profiles via `auto_route_profiles` in `config.json`. Swarm setup also offers a **Coordinator only** mode: you pick the Coordinator harness/model, while Breso deterministically auto-routes every member role and snapshots the result into the run. Workflow and Swarm setups can each be saved as a reusable default (**Save as default** / **Reset default to Auto**) in `config.json`; defaults are validated and applied only when creating new tasks, never to in-flight or resumed runs, and unavailable saved harnesses block the start with a prompt to re-select or return to Auto. The resolved or manual mapping is persisted with the run and enforced when members are created. The Coordinator only decomposes the goal and picks each member's role from the fixed catalog; Breso launches each member with the configured harness + model for that role and ignores Coordinator-supplied `--agent` / `--model` overrides; command-permission prompts from Coordinator or Workers surface as a **Needs approval to run a command** Team warning with member badge, toast, and OS notification. A Coordinator that ends without creating members needs attention instead of completing. Open a Team task to see the Workflow stepper + active-stage panel + handoff cards or the full-height Swarm Board + Members panels (with per-member **Open →**). Context between Harnesses is handed off via workspace/Git changes plus credential-filtered, bounded Brief/Handoff artifacts in Breso's app data dir — never by copying raw terminal scrollback. Workflow (blue **WF** tag, pipeline glyph, stage/handoff preview) and Swarm (amber **SW** tag, hub-and-spoke glyph, members/Board preview) are visually distinct in Mission Control cards, Waiting Inbox cards, and Needs You sidebar rows; attention notices stay visible even when preview rows are truncated; opening a waiting task from Needs You / Mission Control acknowledges it and clears its Needs You badge (new attention episodes surface again). Follow-up sends (`Breso send`, Board messages) are serialized per session, submit text and Enter separately with confirmation retries so an Idle Worker/Coordinator is actually woken instead of leaving a draft in its composer, and withhold automated input (with a visible notice) when an approval prompt or interactive dialog owns the input area; Team detail surfaces **Idle · prompt not submitted** warnings, Workflow completion provides **Open final handoff**, and Swarm Board `RESULT` posts are highlighted. Swarm closeout writes a durable `summary.md` (members, branches, decisions, Board results) via **Summary / Open Summary** and offers explicit per-branch **Merge** actions with merged state persisted; Teams interrupted by app restart automatically resume once from their saved stage, handoff, pending question, and Board state (manual Retry remains the fallback). A blocking decision gate (`Breso team ask --team <id> --author <who> --question <text> --choices "<A>|<B>"`) pauses the Team, surfaces in Needs You and Team detail, and wakes the target session with the user's chosen answer; automation and remote shells can answer with `Breso team answer --team <id> --answer <choice> [--question-id <id>]`. Merge conflicts during per-branch Merge abort safely (`git merge --abort`), leave the main checkout clean, and report the conflicting files in the error.
- **Cross-Harness Post-Turn Subagents**: Attach up to 8 reusable cross-harness subagents to any local non-Team, non-shell agent task (`Subagents…` in task right-click menu or topbar `Subagents` button). When a deterministic turn-end event fires (`Claude Code`, `Codex`, `Antigravity (agy)`, `OpenCode`, `Pi`), Breso writes a credential-filtered `brief.md`, runs supported CLIs in **native headless read-only mode** (`codex exec -o`, `claude -p --permission-mode plan`, `agy --print-timeout 0 -p`) with **zero hard wall-clock timeout** and real process-group cancellation, preserves full Markdown reports (previewable in one click via the unified file/diff modal), and returns a single aggregated feedback message to the main agent — guarded by a strict anti-loop limit (1 auto run per user turn). Sidebar displays a collapsed pill (`▸ N` / `▸ R/N` / `▸ N!` / `manual`) by default so dozens of projects stay compact.
- **Strict Per-Folder Session Resume**: Exact folder-scoped conversation matching for `Claude Code`, `Codex`, `Gemini CLI`, `Antigravity (agy)`, `OpenCode`, `Pi`, `GitHub Copilot CLI`, `Cursor CLI`, `Qwen Code`, `Cline CLI`, and `Kilo Code`; workspace-scoped `--continue` fallback for `Kilo Code` when local lookup is unavailable — never bleeding sessions across repositories.
- **Power-User Terminal Ergonomics**: Native CJK IME positioning, automatic **Match iTerm2** on macOS, Dark / Light UI modes + 8 terminal themes, scrollback search (`⌘F`), `⌘+Click` / `Ctrl+Click` opening for wrapped URLs and local files (including spaces & CJK paths), `Shift+Enter` soft newlines, SGR mouse reporting, and live **English / 简体中文** UI switching.

### 2. Zero-Server Mobile Remote Control
<a id="mobile-remote-control"></a>
- **1-Click Scan-and-Go**: Click the topbar smartphone icon to start an embedded pure-Rust HTTP + RFC 6455 WebSocket mobile PWA and scan the QR code from your phone over 4G/5G — no mobile app install, no third-party relay server, one-time pairing tickets hashed with SHA-256 into `HttpOnly` cookies.
- **Verified Public Reachability**: Uses OS built-in `ssh → localhost.run` by default with automatic `cloudflared --protocol http2` fallback, verifying `<public_url>/api/health` before displaying a live QR code and popping instant desktop alerts if a tunnel disconnects.
- **Power-User Stable Channels (`Settings → Mobile Remote`)**:
  - **Auto (Zero-Config)**: Ready out of the box, zero accounts.
  - **Tailscale**: Zero-server 24/7 private HTTPS via `tailscale serve` (auto-probed in Settings).
  - **Cloudflare Fixed Domain**: Free 24/7 custom domain using your own Cloudflare Zero Trust Tunnel Token (passed strictly via `TUNNEL_TOKEN` env var, never in argv).
  - **Custom Fixed Port**: Binds `127.0.0.1:<port>` (default `41900`) for **frp**, **ngrok**, **Caddy**, **Nginx**, or any reverse proxy.

### 3. Zero-Server Remote SSH & Optional Git Worktree
- **First-Class SSH Projects**: Connect to Linux dev boxes, GPU servers, or jump hosts alongside local folders using local OpenSSH & `~/.ssh/config` — zero remote server binary uploaded. Supports `.pem` identity files, OS **Keychain / Windows Credential Manager** password storage via `SSH_ASKPASS`, remote CLI agent auto-detection, `ControlMaster` multiplexing, optional `tmux`, reverse proxy (`-R`) hot-switching, and on-demand remote Git Diff & file preview.
- **Optional Git Worktree Isolation (OFF by default)**: Opt in per task to isolate parallel local Git tasks into dedicated branches & directories (`~/.config/breso/worktrees/`), or enable it globally in Settings; non-Git folders run directly in the project directory.
- **Per-Task Companion Shell (`⌘⇧\` / `Ctrl+Shift+J`)** & **Agent-native CLI Control Plane** (`Breso list | new | send | broadcast | ack | events | wait | tail | focus | team post`, `--json`, and `Breso --skill` for an agent-facing guide over authenticated loopback IPC).

### 4. Orthogonal Right Drawer (`Changes` / `Links` / `Files`)
- **`Changes`**: Session-scoped file changes across Git repos and non-Git folders, Red/Green Unified Diff, and a transparent **Quick Commit / Push / Branch / Stash / PR** bar with per-file checkboxes and 1-click **Fix in Agent →** on hook failure.
- **`Links`**: Pinned **Dev Server** & **Output / Preview** URLs plus referenced URLs, filterable by category or domain.
- **`Files` & Built-in Previews**: Lazy directory tree, syntax-highlighted code viewer, formatted Markdown & JSON pretty preview, and a zero-config local loopback static server for 1-click browser previews of `.html` / `.svg` outputs.

### 5. Deterministic 3-Layer Status & Hot-Switchable Proxy Router
- **3-Layer Agent Status**: Combines terminal protocols (`OSC 7501` / `OSC 9;4`, including answering feature-detection queries so Pi, Antigravity (agy) and OpenCode emit native status), cross-platform self-invoked loopback hooks (`Breso --emit-hook` for Claude Code & Codex — zero dotfiles modified), OS foreground process inspection, and noise-filtered output tracking.
- **Per-Session Hot Proxy Router**: Embedded async Tokio HTTP/CONNECT + SOCKS5 loopback router supporting zero-restart hot switching across `Direct`, `OS System Proxy` (`scutil --proxy` / WinHTTP), and custom profiles with `.pem` CA certs and AI endpoint latency probes.
- **External Terminal Handoff**: 1-click handoff to iTerm2, Terminal.app, Ghostty, Windows Terminal, PowerShell, WSL, or a custom command template.

---

## Platform Support

| Platform | GPU Backend | Shells Supported | Status |
|---|---|---|---|
| **macOS 11+ (Apple Silicon & Intel)** | Metal | `zsh`, `bash`, `fish` | Primary (tested & bundled as `.dmg`) |
| **Windows 10 / 11 (x64)** | DirectX 11 | **PowerShell 7 (`pwsh`)**, **Windows PowerShell 5.1**, **`cmd.exe`**, **WSL2 distros** | Supported (CI tested & bundled as `.zip`) |
| **Linux (X11 / Wayland)** | Vulkan | `zsh`, `bash`, `fish` | CI verified (community tested) |

---

## Keyboard Shortcuts

| Action | macOS | Windows / Linux |
|---|---|---|
| Quick Switcher (`attention > running > idle`) | `⌘P` | `Ctrl+Shift+P` |
| Toggle Mission Control / return to previous fleet view | `⌘⇧M` | `Ctrl+Shift+M` |
| Jump to next task waiting for attention | `⌘⇧A` | `Ctrl+Shift+A` |
| Mission Control: move focus between cards | `↑`/`↓` or `j`/`k` | `↑`/`↓` or `j`/`k` |
| Mission Control: Peek at focused card | `Space` | `Space` |
| Mission Control: open focused card in terminal | `Enter` | `Enter` |
| Mission Control: select focused card for Broadcast | `x` or `Shift`/`⌘`-click | `x` or `Shift`/`Ctrl`-click |
| Mission Control: Broadcast to selected live agents | `b` | `b` |
| Mission Control: dismiss focused card's Attention | `d` | `d` |
| Mission Control: toggle grouping (by status / by project) | `s` | `s` |
| New task in active project | `⌘T` | `Ctrl+Shift+T` |
| Toggle per-task Companion Shell | `⌘⇧\` | `Ctrl+Shift+J` |
| Find in active terminal scrollback | `⌘F` | `Ctrl+Shift+F` |
| Toggle left project sidebar | `⌘B` | `Ctrl+Shift+B` |
| Toggle right `Changes / Links / Files` drawer | `⌘\` | `Ctrl+Shift+\` |
| Jump directly to visible task 1–9 | `⌘1` – `⌘9` | `Alt+1` – `Alt+9` |
| Previous / Next visible task | `⌘[` / `⌘]` | `Ctrl+Shift+[` / `Ctrl+Shift+]` |
| Copy / Paste in terminal | `⌘C` / `⌘V` | `Ctrl+Shift+C` / `Ctrl+Shift+V` *(preserves `Ctrl+C`)* |
| Clear terminal screen & scrollback | `⌘K` | `Ctrl+Shift+K` |
| Increase / decrease / reset font size | `⌘+` / `⌘-` / `⌘0` | `Ctrl++` / `Ctrl+-` / `Ctrl+0` |
| Close active task | `⌘W` | `Ctrl+Shift+W` |
| Open Settings | `⌘,` | `Ctrl+,` |
| Soft newline inside coding agents | `Shift+Enter` | `Shift+Enter` |
| Open URL or local file path | `⌘+Click` | `Ctrl+Click` |

---

## Custom Agents (`Settings → Agents` or `config.json`)

Add any CLI agent without recompiling — either in **Settings → Agents** or by editing `config.json` (`~/.config/breso/config.json` on macOS/Linux, `%APPDATA%\breso\config.json` on Windows):

```json
{
  "id": "goose",
  "name": "Goose",
  "command": "goose",
  "args": ["session"],
  "resume_args": ["session", "--resume"],
  "badge": "goose",
  "accent_color": "#38bdf8",
  "hook_kind": "none",
  "builtin": false
}
```

Supported `hook_kind` values: `"claude_settings"`, `"codex_notify"`, `"osc_only"`, `"none"`.

---

<details>
<summary><strong>Architecture &amp; Project Layout</strong></summary>

```text
src/
├── main.rs                    # GPUI entry point, --emit-hook & IPC fast-paths, window lifecycle
├── themes.rs                  # Dynamic Match iTerm2 (macOS) + 8 curated themes & mono/Nerd fonts
├── core/
│   ├── platform/              # Unified OS boundary (mod.rs, unix.rs, windows.rs)
│   ├── models.rs              # Versioned config, declarative AgentPreset, Project, RemoteControlConfig
│   ├── config_store.rs        # Atomic owner-only JSON config + corrupt-file recovery
│   ├── task_store.rs          # Versioned task persistence + line-safe colored ANSI snapshots
│   ├── post_turn.rs           # Cross-harness post-turn subagent persistence, anti-loop gate & brief redaction
│   ├── team.rs                # Workflow/Swarm orchestration, routing, decision gates & summary closeout
│   ├── env_probe.rs           # PATH/proxy/agent probe + macOS/Windows system proxy detection
│   ├── iterm_profile.rs       # Read-only macOS iTerm2 default profile font/palette reader
│   ├── artifacts.rs           # PTY link/file extractor, Dev Server detection, Git/FS activity & Diff
│   ├── local_preview.rs       # Loopback HTTP static preview server for HTML/SVG artifacts
│   ├── proxy_router.rs        # Async Tokio HTTP/CONNECT + SOCKS5 hot-switchable loopback router
│   ├── hook_server.rs         # Loopback POST-only token-authenticated hook server + sync emitter
│   ├── ipc_server.rs          # Authenticated local CLI control plane (`Breso list|new|send|tail|focus`)
│   ├── session_manager.rs     # alacritty_terminal + portable-pty engine, broadcast output, watcher
│   ├── pty_protocol.rs        # OSC 0/2/7/7501/9;4 parsers, BEL state machine & activity filter
│   ├── pty_shell.rs           # Zsh/Fish/PowerShell/cmd/WSL2 & SSH bootstrap + folder session resume
│   ├── remote_ssh.rs          # ~/.ssh/config parser, ControlMaster, SSH_ASKPASS & remote Git/Files
│   ├── qr_code.rs             # Pure-Rust ISO/IEC 18004 QR encoder for mobile pairing
│   ├── remote_control.rs      # Pure-Rust HTTP/WS mobile PWA server + public tunnels & pairing
│   ├── remote_pwa.html        # Embedded mobile-first PWA remote console
│   ├── git_ops.rs             # Transparent Git status, stage, commit, push, stash, branch & gh PR
│   ├── git_worktree.rs        # Isolated local Git worktree lifecycle
│   ├── git_info.rs            # Subprocess-free .git/HEAD branch reader
│   ├── notifications.rs       # Deduplicated native desktop attention notifications
│   └── external_terminal.rs   # iTerm2/Terminal/Ghostty/Windows Terminal/PowerShell/WSL handoff
└── ui/
    ├── mod.rs                 # Dark / Light ThemeChrome, semantic agent glyphs & Windows CSD
    ├── icons.rs               # Pure GPUI vector icon library
    ├── workspace.rs           # Workspace state, shortcuts, polling loops & IPC/remote dispatch
    ├── terminal_view.rs       # Event-driven GPU terminal canvas, IME, search, mouse & path clicking
    ├── text_input.rs          # Native GPUI TextInput with OS shortcuts & IME cursor anchoring
    ├── sidebar.rs             # High-density project/task tree, pinning, groups, folding & drag-drop
    ├── subagents.rs           # Cross-harness post-turn subagents modal, fan-out lifecycle & sidebar pills
    ├── teams.rs               # Workflow stepper, Swarm Board/Members panels & decision gate controls
    ├── mission_control.rs     # Grouped Mission Control lanes, agent reactors & Waiting Inbox
    ├── topbar.rs              # Breadcrumb, Attention Queue, hot Proxy, Mobile status & tool capsule
    ├── right_panel.rs         # Orthogonal Changes / Links / Files drawer & Git action bar
    ├── code_highlight.rs      # Syntax highlighter, Markdown block parser & JSON pretty formatter
    └── modals.rs              # New Task, Quick Switcher, SSH Host, Remote Control, Settings & Diff
```

</details>

---

## Security & Zero-Telemetry Audit

See [SECURITY.md](SECURITY.md) for Breso's local-only threat model, `Breso --emit-hook` loopback authentication, opt-in mobile QR pairing authorization, and how to audit zero telemetry yourself in 10 seconds.

## Verification & Testing

```bash
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Related Projects by [Fulcrel](https://github.com/fulcrel)

- **[Vettia](https://github.com/fulcrel/vettia)** — Self-hosted AI-era technical screening platform where candidates code locally with any IDE & AI.
- **[Mindskill](https://github.com/fulcrel/mindskill)** — Auditable, testable persona compiler that distills writings and chats into portable Agent Skills.
- **[Pacer](https://github.com/fulcrel/pacer)** — Self-hosted autonomous AI teammate for team chat & meetings.
- **[Tenon](https://github.com/fulcrel/tenon)** — Local-first desktop workspace for long-form writing with structured workflows and local Ollama AI.

## Contributing & License

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) before opening a PR.

Licensed under the [MIT License](LICENSE). Brand marks and third-party attributions are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
