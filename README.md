<p align="center">
  <img src="assets/icons/icon.png" width="84" height="84" alt="Breso icon" />
</p>

<h1 align="center">Breso</h1>

<p align="center">
  <strong>Native GPU desktop workspace for parallel CLI coding agents — zero Electron, zero telemetry.</strong><br/>
  Run <code>Claude Code</code>, <code>Codex</code>, <code>Gemini CLI</code>, <code>Antigravity (agy)</code>, <code>OpenCode</code>, <code>Aider</code>, custom CLIs, and native shells side by side — built in pure Rust with <strong>GPUI</strong> + <strong>alacritty_terminal</strong>.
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

## Why Breso?

Running 5–10 parallel CLI coding agents across repositories in raw terminal tabs quickly turns into tab soup: you lose track of which agent is running, which is waiting for approval, which Git branch or SSH box each tab is on, and proxy rules drift between desktop VPN/Clash tools and subshells. Heavyweight agent IDEs ship large Electron/WebView runtimes, lag on CJK IME input, force worktree workflows, or require cloud accounts.

**Breso** is a single-process pure-Rust native GPU workspace engineered for high-density multi-agent workflows:

| Capability | Breso | Raw Terminal (`iTerm2` / `WT` / `tmux`) | Electron / WebView Agent IDEs |
|---|---|---|---|
| **Runtime & Idle CPU** | Pure Rust + GPUI (`Metal` / `DX11` / `Vulkan`), **0 Hz idle** | Native | Electron / Chromium / WebView |
| **Multi-Repo Agent Awareness** | Built-in status dots, Mission Control, Attention Queue, `Changes` / `Links` / `Files` drawer | Manual tab titles / tmux scripts | Built-in (heavier footprint) |
| **Remote SSH Hosts** | Zero-server native SSH projects (`~/.ssh/config`, Keychain/CredMan, optional `tmux`) | Manual SSH tabs | Often installs remote agent daemon |
| **Mobile Remote Control** | Outbound IM Bots (**Telegram, Feishu/Lark, Discord, Generic Webhook**) — zero public ports, native push & voice | Third-party relay needed | Cloud-account dependent or none |
| **Per-Session Hot Proxy Switch** | Embedded local HTTP/CONNECT + SOCKS5 router (no restart) | Manual env exports + restart | Global or none |
| **CJK IME & Dotfiles** | Native OS IME, non-invasive shell bootstrap | Native | Often lags or modifies dotfiles |
| **Telemetry & Cloud Account** | **Strictly zero** | Zero | Often opt-out or account-gated |

---

## Quick Start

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
- **Mission Control & Waiting Inbox**: Switch between focused terminal mode, a visual grid of all active tasks, and a dedicated **Waiting Inbox** (`⌘⇧A` / `Ctrl+Shift+A`) so no blocked agent approval goes unnoticed.
- **Strict Per-Folder Session Resume**: Automatically matches folder-scoped conversation history for `Claude Code`, `Codex`, `Gemini CLI`, `Antigravity (agy)`, and `OpenCode` — never bleeding sessions across repositories.
- **Power-User Terminal Ergonomics**: Native CJK IME positioning, automatic **Match iTerm2** on macOS, 4 desktop UI skins (`Carbon`, `Warm Obsidian`, `Vibrant Studio`, `Swiss Paper`) + 8 terminal themes, scrollback search (`⌘F`), `⌘+Click` / `Ctrl+Click` opening for wrapped URLs and local files (including spaces & CJK paths), `Shift+Enter` soft newlines, SGR mouse reporting, and live **English / 简体中文** UI switching.

### 2. Zero-Port Mobile Remote Control via Native IM Bots
<a id="mobile-remote-control"></a>
- **4 Outbound Channels — Zero Public Ports, Zero Tunnels, Zero Servers**: Control running desktop agents from **Telegram**, **Feishu / Lark (Outbound Long-Connection WS)**, **Discord**, or **Generic Webhook** (WeCom / DingTalk / Feishu / custom JSON) (`Settings → Mobile Remote`). Every connection is initiated strictly outbound from your desktop — no public IP, no port forwarding, no flaky tunnel links.
- **Native Lock-Screen Alerts & Interactive Approvals**: When any agent pauses for approval (`Attention`), Breso extracts a clean `alacritty_terminal` rendered screen frame (zero raw TUI spinner noise) and pushes it to your phone — with native inline buttons on Telegram/Discord and native **Feishu Interactive Cards**.
- **Full Mobile Command Set + Voice Input**: Pair securely in 10 seconds with a one-time 6-digit `/pair <CODE>`, then chat or dictate via your IM app's native voice input:
  - `/list` & `/use <idx>` — inspect all desktop/SSH tasks and switch active session
  - `/projects` & `/new <project> [agent] [prompt]` — launch a brand-new coding task remotely
  - `/tail [n]` & `/diff` — read clean rendered output or workspace Git changes & diff summary
  - `/yes` `/no` `/enter` `/esc` `/stop` — 1-tap approvals & interrupts, plus optional macOS `caffeinate -i` sleep prevention while bots are active.
  - See the full step-by-step setup guide in **[docs/IM_REMOTE_SETUP.md](docs/IM_REMOTE_SETUP.md)** (also built directly into `Settings → Mobile Remote`).

### 3. Zero-Server Remote SSH & Optional Git Worktree
- **First-Class SSH Projects**: Connect to Linux dev boxes, GPU servers, or jump hosts alongside local folders using local OpenSSH & `~/.ssh/config` — zero remote server binary uploaded. Supports `.pem` identity files, OS **Keychain / Windows Credential Manager** password storage via `SSH_ASKPASS`, remote CLI agent auto-detection, `ControlMaster` multiplexing, optional `tmux`, reverse proxy (`-R`) hot-switching, and on-demand remote Git Diff & file preview.
- **Optional Git Worktree Isolation**: Isolate parallel local Git tasks into dedicated branches & directories (`~/.config/breso/worktrees/`) with per-task and global default toggles.
- **Per-Task Companion Shell (`⌘⇧\` / `Ctrl+Shift+J`)** & **Local CLI Control Plane** (`Breso list | new | send | tail | focus` over authenticated loopback IPC).

### 4. Orthogonal Right Drawer (`Changes` / `Links` / `Files`)
- **`Changes`**: Session-scoped file changes across Git repos and non-Git folders, Red/Green Unified Diff, and a transparent **Quick Commit / Push / Branch / Stash / PR** bar with per-file checkboxes and 1-click **Fix in Agent →** on hook failure.
- **`Links`**: Pinned **Dev Server** & **Output / Preview** URLs plus referenced URLs, filterable by category or domain.
- **`Files` & Built-in Previews**: Lazy directory tree, syntax-highlighted code viewer, formatted Markdown & JSON pretty preview, and a zero-config local loopback static server for 1-click browser previews of `.html` / `.svg` outputs.

### 5. Deterministic 3-Layer Status & Hot-Switchable Proxy Router
- **3-Layer Agent Status**: Combines terminal protocols (`OSC 7501` / `OSC 9;4`), cross-platform self-invoked loopback hooks (`Breso --emit-hook` for Claude Code & Codex — zero dotfiles modified), OS foreground process inspection, and noise-filtered output tracking.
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
| Jump to next task waiting for attention | `⌘⇧A` | `Ctrl+Shift+A` |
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

Add any CLI agent without recompiling — either in **Settings → Agents** or by editing `config.json` (`~/.config/breso/config.json` on macOS/Linux, `%APPDATA%\Breso\config.json` on Windows):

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
│   ├── im_bot.rs              # Outbound zero-port IM bots (Telegram/Feishu/Discord/Generic Webhook)
│   ├── git_ops.rs             # Transparent Git status, stage, commit, push, stash, branch & gh PR
│   ├── git_worktree.rs        # Isolated local Git worktree lifecycle
│   ├── git_info.rs            # Subprocess-free .git/HEAD branch reader
│   ├── notifications.rs       # Deduplicated native desktop attention notifications
│   └── external_terminal.rs   # iTerm2/Terminal/Ghostty/Windows Terminal/PowerShell/WSL handoff
└── ui/
    ├── mod.rs                 # 4 desktop ThemeChrome skins, semantic agent glyphs & Windows CSD
    ├── icons.rs               # Pure GPUI vector icon library
    ├── workspace.rs           # Workspace state, shortcuts, polling loops & IPC/remote dispatch
    ├── terminal_view.rs       # Event-driven GPU terminal canvas, IME, search, mouse & path clicking
    ├── text_input.rs          # Native GPUI TextInput with OS shortcuts & IME cursor anchoring
    ├── sidebar.rs             # High-density project/task tree, pinning, groups, folding & drag-drop
    ├── mission_control.rs     # Visual multi-agent Mission Control grid & Waiting Inbox
    ├── topbar.rs              # Breadcrumb, Attention Queue, hot Proxy, Mobile status & tool capsule
    ├── right_panel.rs         # Orthogonal Changes / Links / Files drawer & Git action bar
    ├── code_highlight.rs      # Syntax highlighter, Markdown block parser & JSON pretty formatter
    └── modals.rs              # New Task, Quick Switcher, SSH Host, IM Remote Quick Panel, Settings & Diff
```

</details>

---

## Security & Zero-Telemetry Audit

See [SECURITY.md](SECURITY.md) for Breso's local-only threat model, `Breso --emit-hook` loopback authentication, opt-in zero-port IM Bot `/pair` authorization, and how to audit zero telemetry yourself in 10 seconds.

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

Licensed under the [MIT License](LICENSE).
