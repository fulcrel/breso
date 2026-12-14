<p align="center">
  <img src="assets/icons/icon.png" width="88" height="88" alt="Breso icon" />
</p>

<h1 align="center">Breso</h1>

<p align="center">
  <strong>Lightweight, zero-telemetry native GPU desktop workspace for parallel CLI coding agents.</strong><br/>
  Run <code>Claude Code</code>, <code>Codex</code>, <code>Gemini CLI</code>, <code>Antigravity (agy)</code>, <code>OpenCode</code>, <code>Aider</code>, custom CLIs, and native shells side by side — built in pure Rust with <strong>GPUI</strong> + <strong>alacritty_terminal</strong>. Zero Electron. Zero WebView.
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License" /></a>
  <a href=".github/workflows/ci.yml"><img src="https://github.com/fulcrel/breso/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%2010%2F11-38bdf8.svg" alt="macOS & Windows" />
  <img src="https://img.shields.io/badge/telemetry-zero-4ade80.svg" alt="Zero Telemetry" />
</p>

---

## Why Breso?

Running 5–10 parallel CLI coding agents across repositories in raw terminal tabs quickly becomes tab soup: you lose track of which agent is working, which is waiting for approval, which branch each tab is on, and proxy settings drift between desktop VPN/Clash tools and subshells. Heavyweight agent IDEs ship huge Electron/WebView runtimes, lag on CJK IME input, force worktree workflows, or phone home with telemetry.

**Breso** is a single-process pure-Rust native GPU workspace built for high-density multi-agent work:

- **Event-Driven Native GPU Terminal (`GPUI` + `alacritty_terminal`)**:
  - Zero WebView, zero IPC bridge — PTY bytes feed straight into `alacritty_terminal` and render on **Metal** (macOS), **DirectX 11** (Windows), or **Vulkan** (Linux), with **0 Hz idle CPU** when terminals are quiet.
  - Native OS IME support (macOS `NSTextInputClient` + Windows TSF candidate positioning) for crisp CJK input and punctuation.
  - Power-user terminal ergonomics: automatic **Match iTerm2** sync on macOS + 8 curated themes (`iTerm2 Dark (OMZ)`, `iTerm2 Classic Black`, `One Dark`, `Tokyo Night`, `Catppuccin Mocha`, `Dracula`, `Solarized Dark`, `GitHub Dark`), scrollback search (`⌘F` / `Ctrl+Shift+F`), clickable wrapped URLs (`⌘+Click` / `Ctrl+Click`), `Shift+Enter` soft newlines, `Alt+<key>` forwarding, SGR mouse press/drag/wheel reporting, DECSCUSR cursor shapes, right-click context menu, font zoom, and sanitized bracketed paste.
- **Built for Dozens of Repos & 10+ Parallel Agents (Local & Zero-Server Remote SSH)**:
  - Compact/comfortable sidebar density, instant filter, `Active (N)` toggle, **Pin to Top**, collapsible project groups, automatic idle-task folding, drag-and-drop project & task reordering, and an **Attention Queue** (`N waiting` pill + `⌘⇧A` / `Ctrl+Shift+A`) to jump straight to agents waiting for your reply.
  - **Zero-Server Remote SSH Projects**: Connect directly to Linux dev boxes, GPU machines, or jump hosts as first-class sidebar projects alongside local folders — powered by your local OpenSSH & `~/.ssh/config` with zero remote server binary uploaded. Supports `~/.ssh/config` 1-click host pills, optional `.pem` / key `IdentityFile` (`-i`), optional password storage strictly inside **macOS Keychain / Windows Credential Manager** (answered via OpenSSH `SSH_ASKPASS`, never saved in `config.json`), automatic remote CLI agent detection & 1-click remote install, `ControlMaster` multiplexing, optional `tmux` keep-alive, reverse proxy (`-R`) live hot-switching, and on-demand remote Git Diff & file preview.
  - **Optional Git Worktree Isolation**: Isolate parallel local Git tasks into dedicated branches & directories (`~/.config/breso/worktrees/`) with a per-task toggle and a global default switch in **Settings → Terminal & Shell**, plus Keep / Remove Worktree prompts on close.
  - **In-Task Companion Shell (`⌘⇧\` / `Ctrl+Shift+J`)**: Toggle a lightweight bottom split shell bound to the active task's exact worktree, SSH host, and proxy route without cluttering the sidebar.
  - **Local CLI Control Plane**: Script or delegate across agents from any terminal using `Breso list | new | send | tail | focus` over an authenticated local loopback IPC endpoint (`$BRESO_BIN` & `$BRESO_SESSION_ID` injected automatically).
  - **Instant Wake & Fast-Browse Snapshots**: Clicking a task in the sidebar (or Quick Switcher / `⌘1..9`) shows its saved ANSI snapshot immediately and resumes seamlessly with zero extra click; rapid keyboard cycling (`⌘[` / `⌘]`) previews dormant snapshots without mass-spawning PTYs or SSH connections, waking on click or keypress.
  - **Desktop Notifications & Bilingual UI**: Native OS desktop notifications when background agents wait for input, plus instant live **English (Default) / 简体中文** UI switching in **Settings → Appearance**.
  - **Declarative Custom Agents**: configure any CLI tool directly in **Settings → Agents** or `config.json` (command, args, resume args, hook mode, hide/show presets) — no recompile required.
- **Orthogonal Right-Hand Drawer (`Changes` / `Links` / `Files`)**:
  - **`Changes`**: Unified `This Session` view (files created/edited in the session across Git repos, `.gitignore` outputs, non-Git folders, and `file://` agent artifacts) plus collapsed-by-default `Other Git Changes` / `Recent in Folder`, built-in **Red/Green Unified Diff**, and a transparent 3-state **Quick Commit / Push / PR** bar (explicit per-file checkboxes, live command preview, collapsible output, and 1-click **Fix in Agent →** on hook failure).
  - **`Links`**: Pinned **Output & Preview** links (PR/MR, docs, `localhost`, preview URLs) + up to 200 **Referenced URLs**, sortable by recent or domain with 1-click open & copy.
  - **`Files`**: Lazy directory tree with quick filter, built-in preview, and 1-click reveal in Finder / File Explorer.
- **Deterministic 3-Layer Agent Status Awareness**:
  1. Native terminal protocols (`OSC 7501` / `OSC 9;4`) + cross-platform self-invoked loopback hooks (`Breso --emit-hook` for `Claude Code --settings` and `Codex -c notify=...`, zero dotfiles modified, zero `curl` dependency).
  2. OS foreground process detection (`process_group_leader` on Unix, Toolhelp32 process tree inspection on Windows) for interactive shell tabs.
  3. Noise-filtered output tracking fallback (ignores keystroke echo, resize redraws, and cursor blinks).
- **Per-Session Hot-Switchable Proxy Router & External Terminal Handoff**:
  - Probes OS System Proxy (**macOS `scutil --proxy`** & **Windows WinHTTP/WinINet** with `ProxyOverride` rules) plus shell proxy variables.
  - Embedded async Tokio HTTP/CONNECT + RFC 1928 SOCKS5 proxy router on loopback (`127.0.0.1:0`) supporting zero-restart hot switching across `Direct`, `System Proxy`, and custom profiles, plus custom `.pem` CA certificates and on-demand AI endpoint latency probes.
  - 1-click handoff to **iTerm2**, **Terminal.app**, **Ghostty** (macOS) or **Windows Terminal (`wt.exe`)**, **PowerShell**, **WSL** (Windows), or a custom template.

---

## How Breso Compares

| | Breso | Raw Terminal (iTerm2 / WT / tmux) | Electron / WebView Agent IDEs |
|---|---|---|---|
| **Runtime** | Pure Rust + GPUI (`Metal` / `DX11`) | Native | Electron / Chromium / WebView |
| **Multi-Repo Agent Awareness** | Built-in status dots, Attention Queue, branch, `Changes`/`Links` drawer | Manual tab titles / tmux scripts | Built-in (heavier workflow) |
| **Per-Session Hot Proxy Switch** | Embedded local HTTP/SOCKS5 router | Manual env exports + restart | Global or none |
| **CJK IME & Shell Dotfiles** | Native IME, non-invasive shell bootstrap | Native | Often lags or alters shell env |
| **Telemetry & Cloud Account** | **Strictly zero** | Zero | Often opt-out / account-gated |

---

## Platform Support

| Platform | GPU Backend | Shells Supported | Status |
|---|---|---|---|
| **macOS 11+ (Apple Silicon & Intel)** | Metal | `zsh`, `bash`, `fish` | Primary (tested & bundled as `.dmg`) |
| **Windows 10 / 11 (x64)** | DirectX 11 | **PowerShell 7 (`pwsh`)**, **Windows PowerShell 5.1**, **`cmd.exe`**, **WSL2 distros** | Supported (built & tested in Windows CI; portable `.zip`) |
| **Linux (X11 / Wayland)** | Vulkan | `zsh`, `bash`, `fish` | Build-verified in CI (community tested) |

---

## Install

### macOS
1. Download `Breso_<version>_aarch64.dmg` (Apple Silicon) or `Breso_<version>_x86_64.dmg` (Intel) from **GitHub Releases** and drag **Breso.app** into `/Applications`.
2. **Unsigned Build Note**: Clear macOS Gatekeeper quarantine once:
   ```bash
   xattr -cr /Applications/Breso.app
   ```

### Windows 10 / 11
1. Download `Breso_<version>_x86_64_windows.zip` from **GitHub Releases**, extract, and run `Breso.exe`.
2. Select your preferred shell (**PowerShell 7**, **Windows PowerShell**, **Command Prompt**, or any installed **WSL2** distribution) under **Settings → Terminal & Shell**.
3. **Unsigned Build Note**: If Windows SmartScreen prompts on first launch, click **More info → Run anyway** (or build directly from source below).

### Build from Source

Prerequisites: **Rust 1.88+ stable toolchain** (plus Xcode CLT on macOS, or Visual Studio C++ Build Tools / Windows 10+ SDK on Windows). Zero Node.js or Electron required.

```bash
git clone https://github.com/fulcrel/breso.git
cd breso

# Run in development mode
cargo run

# Build macOS Breso.app & DMG
bash scripts/bundle_macos.sh
```

```powershell
# Build Windows portable ZIP
.\scripts\bundle_windows.ps1
```

---

## Keyboard Shortcuts

| Action | macOS | Windows / Linux |
|---|---|---|
| Quick Switcher (`attention > running > idle`) | `⌘P` | `Ctrl+Shift+P` |
| Jump to next task waiting for attention | `⌘⇧A` | `Ctrl+Shift+A` |
| New task in active project | `⌘T` | `Ctrl+Shift+T` |
| Find in active terminal scrollback | `⌘F` | `Ctrl+Shift+F` |
| Toggle left project sidebar | `⌘B` | `Ctrl+Shift+B` |
| Toggle right `Changes / Links / Files` drawer | `⌘\` | `Ctrl+Shift+\` |
| Jump directly to visible task 1–9 | `⌘1` – `⌘9` | `Alt+1` – `Alt+9` |
| Previous / Next visible task | `⌘[` / `⌘]` | `Ctrl+Shift+[` / `Ctrl+Shift+]` |
| Copy / Paste in terminal | `⌘C` / `⌘V` | `Ctrl+Shift+C` / `Ctrl+Shift+V` *(preserves `Ctrl+C` SIGINT)* |
| Clear terminal screen & scrollback | `⌘K` | `Ctrl+Shift+K` |
| Increase / decrease / reset font size | `⌘+` / `⌘-` / `⌘0` | `Ctrl++` / `Ctrl+-` / `Ctrl+0` |
| Close active task | `⌘W` | `Ctrl+Shift+W` |
| Open Settings | `⌘,` | `Ctrl+,` |
| Soft newline inside coding agents | `Shift+Enter` | `Shift+Enter` |
| Open URL in default browser | `⌘+Click` | `Ctrl+Click` |

---

## Custom Agents (`Settings → Agents` or `config.json`)

Add any CLI agent without touching Rust code — either via **Settings → Agents** or by editing `config.json` (`~/.config/breso/config.json` on macOS/Linux, `%APPDATA%\Breso\config.json` on Windows):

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

## Architecture

```text
src/
├── main.rs                    # GPUI entry point, --emit-hook fast-path, cross-platform window lifecycle
├── themes.rs                  # Dynamic Match iTerm2 (macOS) + 8 curated themes & OS font fallbacks
├── core/
│   ├── platform/              # Unified OS boundary (mod.rs, unix.rs, windows.rs)
│   ├── models.rs              # Schema v2 config, declarative AgentPreset, Project, ProxyMode
│   ├── config_store.rs        # Atomic private JSON config + non-destructive corrupt-file recovery
│   ├── task_store.rs          # Versioned task persistence + line-safe colored ANSI snapshots
│   ├── env_probe.rs           # Minimal PATH/proxy/agent probe + macOS/Windows system proxy detection
│   ├── iterm_profile.rs       # Read-only macOS iTerm2 default profile font/palette reader
│   ├── artifacts.rs           # Cached PTY link/file extractor, noise-filtered Git/FS watcher & Diff reader
│   ├── proxy_router.rs        # Async Tokio HTTP/CONNECT + SOCKS5 router, Windows ProxyOverride & cancellation
│   ├── hook_server.rs         # Loopback POST-only token-authenticated hook server + sync CLI emitter
│   ├── session_manager.rs     # alacritty_terminal + portable-pty engine, lock-free writer, shared watcher
│   ├── pty_protocol.rs        # OSC 0/2/7/7501/9;4 parsers, BEL state machine & activity filter
│   ├── pty_shell.rs           # Zsh/Fish/PowerShell/cmd/WSL2 & SSH bootstrap + agent hooks
│   ├── remote_ssh.rs          # Read-only ~/.ssh/config parser, ControlMaster & on-demand remote Git/Files
│   ├── external_terminal.rs   # iTerm2/Terminal/Ghostty/Windows Terminal/PowerShell/WSL handoff
│   └── git_info.rs            # Subprocess-free .git/HEAD branch reader (standard repos & worktrees)
└── ui/
    ├── mod.rs                 # Theme chrome tokens, semantic agent colors & Windows CSD caption controls
    ├── icons.rs               # Pure GPUI PathBuilder vector icon library
    ├── workspace.rs           # Workspace state, cross-platform shortcuts, independent background loops
    ├── terminal_view.rs       # Event-driven GPU terminal canvas, IME, search, mouse & URL detection
    ├── text_input.rs          # Native GPUI TextInput with OS shortcuts & exact IME cursor anchoring
    ├── sidebar.rs             # High-density project/task tree, pinning, groups, folding & drag-drop
    ├── topbar.rs              # Breadcrumb, Attention Queue pill, hot-switch Proxy & External Terminal menus
    ├── right_panel.rs         # Orthogonal Changes / Links / Files drawer
    └── modals.rs              # New Task launcher, Quick Switcher, Settings (incl. Agents), Preview & Diff
```

---

## Security & Zero-Telemetry Audit

See [SECURITY.md](SECURITY.md) for Breso's full local-only threat model, `Breso --emit-hook` loopback security, non-auth `agy` folder cache disclosure, and how to audit zero telemetry yourself in 10 seconds.

## Verification & Testing

```bash
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Contributing

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) before opening a PR.

## License

[MIT](LICENSE)
