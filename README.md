<p align="center">
  <img src="assets/icons/icon.png" width="88" height="88" alt="Breso icon" />
</p>

<h1 align="center">Breso</h1>

<p align="center">
  <strong>Lightweight, zero-telemetry 120Hz native GPU desktop workspace for CLI coding agents.</strong><br/>
  Manage <code>Claude Code</code>, <code>Codex</code>, <code>Gemini CLI</code>, <code>Antigravity (agy)</code>, <code>OpenCode</code>, <code>Aider</code>, and <code>Shell</code> across projects — built in pure Rust with <strong>GPUI</strong> + <strong>alacritty_terminal</strong>, zero Electron, zero WebView.
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License" /></a>
  <img src="https://img.shields.io/badge/platform-macOS%2011%2B%20(Win%2FLinux%20ready)-black.svg" alt="macOS 11+" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI%20%2B%20Metal-38bdf8.svg" alt="Rust + GPUI + Metal" />
  <img src="https://img.shields.io/badge/telemetry-zero-4ade80.svg" alt="Zero Telemetry" />
</p>

---

## Why Breso?

Running 3–10 parallel CLI coding agents across repositories in raw terminal tabs quickly turns into tab soup: you lose track of which agent is working, which is waiting for approval, which branch/subdir each tab is in, and proxy configs drift between desktop apps and subshells. Heavyweight agent IDEs ship large Electron/WebView runtimes, lag on CJK IME input, force Git worktree workflows, or collect telemetry.

**Breso** is a single-process pure-Rust native GPU workspace focused on the essential 20% you use every hour:

- **Native 120Hz Metal GPU Terminal (`GPUI` + `alacritty_terminal`)**:
  - Zero WebView, zero IPC/base64 terminal bridge — PTY bytes stream directly into `alacritty_terminal` and render on macOS Metal + CoreText at 120Hz.
  - Native macOS `NSTextInputClient` IME support for flawless Chinese/Japanese/Korean input and punctuation (zero dead-key drops).
  - Full terminal power features: automatic **Match iTerm2** profile sync (reads local iTerm2 default font, spacing & ANSI palette read-only) + 8 curated themes (`iTerm2 Dark (OMZ)`, `iTerm2 Classic Black`, `One Dark`, `Tokyo Night`, `Catppuccin Mocha`, `Dracula`, `Solarized Dark`, `GitHub Dark`), built-in `⌘F` scrollback search with match highlighting, `⌘+Click` HTTP/HTTPS URL opening (including soft-wrapped URLs), Kitty keyboard protocol & `Shift+Enter` soft newline, proper SGR mouse wheel reporting (never hijacks agent prompt history), right-click context menu, `⌘±/0` zoom, double/triple-click selection, sanitized bracketed paste, and a floating scroll-to-bottom control.
- **Orthogonal Right-Hand Workspace Drawer (`⌘\`) — Zero Duplication across Git & Non-Git Folders**:
  - **`Changes`**: Unified `This Session` view (files created/edited during the session across Git repos, `.gitignore` outputs, non-Git directories, and explicit `file://` agent artifacts) plus collapsed-by-default `Other Git Changes` / `Recent in Folder`. Clicking Git files opens a built-in **Red/Green Unified Git Diff** viewer with 1-click switch to full file preview; hidden tool/IDE/cache folders and lockfiles are filtered out automatically.
  - **`Links`**: Dedicated full-height URL workspace with pinned **Output & Preview** links (Feishu/Lark docs, PR/MR, `localhost`, preview deployments) and up to 200 **Referenced URLs**, sortable by recent or domain with 1-click open & copy.
  - **`Files`**: Lazy directory tree with quick filtering, built-in syntax-clean file preview, and Finder reveal.
- **One High-Density Window for Dozens of Repos & 10+ Parallel Agents**:
  - Compact/comfortable sidebar density, instant search filter, `Active (N)` filter pill, **Pin to Top**, custom collapsible project groups, Codex-style `▸ N more` idle task folding, and drag-and-drop reordering for both projects and tasks.
  - Auto-detects installed agents in a single login-shell probe, orders by popularity, and offers official install commands with one-click Shell install.
  - **Continue where you left off**: Defaults to **Continue Last** (`--continue`, `resume --last`, `--resume latest`), plus **Pick History** or **New Session**.
- **Deterministic 3-Layer Agent Status Awareness**:
  - **Status dots** (green = running, cyan = finished or waiting for your input, dim = idle):
    1. Native terminal protocols (`OSC 7501` & `OSC 9;4`) + ephemeral session-scoped loopback hooks (`Claude Code --settings` & `Codex -c notify=...`, zero dotfiles modified).
    2. Pure OS foreground process group inspection (`tcgetpgrp`) for `Shell` tabs.
    3. Noise-filtered output tracking fallback (ignores typing echo, resize redraws, and cursor blinks).
  - Real-time per-task **Git branch** (subprocess-free `.git/HEAD` reader supporting worktrees & submodules), real-time **`cwd`** tracking (`OSC 7`), and ANSI-safe prompt/OSC title extraction.
- **Desktop + Terminal-Aware Local Proxy Router & 1-Click Terminal Handoff**:
  - Probes both macOS System Proxy (`scutil --proxy`, with live 8s background sync and PAC notice) and login shell proxy variables.
  - Embedded async Rust HTTP/CONNECT + RFC 1928 SOCKS5 proxy router with loopback & `NO_PROXY` enforcement, live zero-restart hot switching, custom CA certificates (`.pem`), and on-demand AI endpoint latency diagnostics.
  - One-click handoff to **iTerm2**, **Terminal.app**, **Ghostty**, or any custom terminal command — passing live `cwd` and the real upstream proxy URL.
- **Strict Zero Telemetry & Zero Credential Snooping**:
  - Zero analytics, zero crash reporters, zero update pings, and never reads external CLI credential files (`~/.claude.json`, `~/.codex/auth.json`, etc.).
  - Task order (`~/.config/breso/tasks.json`), config (`~/.config/breso/config.json`), and ANSI snapshots (`~/.config/breso/snapshots/<id>.log`) are saved atomically with `0700`/`0600` permissions.

---

## Install (macOS)

> **Platform Status**: Native macOS 11+ (Apple Silicon & Intel). Built on GPUI (`Metal` on macOS, `DirectX 11` on Windows, `Vulkan` on Linux) + `portable-pty` for straightforward cross-platform expansion.

### Option 1: Download Release DMG
1. Download the `.dmg` for your architecture from **GitHub Releases** (`aarch64` for Apple Silicon, `x86_64` for Intel) and drag **Breso.app** into `/Applications`.
2. **Unsigned Alpha Build Note**: Until Apple Developer notarization is enabled, clear macOS Gatekeeper quarantine once in Terminal:
   ```bash
   xattr -cr /Applications/Breso.app
   ```

### Option 2: Build from Source

Prerequisites: **Rust stable toolchain** and **Xcode Command Line Tools** (zero Node.js / pnpm / Electron needed).

```bash
git clone https://github.com/fulcrel/breso.git
cd breso

# Run directly in development mode
cargo run

# Build production macOS Breso.app & DMG
bash scripts/bundle_macos.sh
```

---

## Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `⌘P` | Quick Switcher across tasks (`attention > running > idle`) & projects |
| `⌘T` | New task in current project |
| `⌘F` | Find in active terminal scrollback (`Enter` / `Esc`) |
| `⌘B` | Toggle left project sidebar |
| `⌘\` | Toggle right `Changes` / `Links` / `Files` drawer |
| `⌘1` – `⌘9` | Jump directly to task 1–9 |
| `⌘[` / `⌘]` | Previous / Next task |
| `⌘=` / `⌘-` / `⌘0` | Increase / decrease / reset terminal font size |
| `⌘K` | Clear active terminal screen & scrollback |
| `⌘W` | Close active task (confirms if agent is actively working) |
| `⌘,` | Open Settings (Themes, Fonts, Proxy Profiles, External Terminal) |
| `⌘Q` | Save all terminal snapshots, terminate PTY process trees, and quit |
| `Shift+Enter` | Insert soft newline inside coding agents |
| `⌘+Click` | Open HTTP/HTTPS URL in default browser |

---

## Architecture

```text
src/
├── main.rs                    # Native GPUI entry point, macOS menu bar, hide-on-close & clean quit hook
├── themes.rs                  # Dynamic Match iTerm2 + 8 curated terminal themes & ANSI color resolver
├── core/
│   ├── models.rs              # Project, ProjectGroup, SessionInfo, PersistedTask, AgentPreset, ProxyMode
│   ├── config_store.rs        # Atomic 0600 JSON persistence (~/.config/breso/config.json) + corrupt backup
│   ├── task_store.rs          # Atomic 0600 task order & ANSI snapshots (~/.config/breso/tasks.json)
│   ├── env_probe.rs           # Single login-shell PATH/proxy/agent probe + macOS scutil & PAC parser
│   ├── iterm_profile.rs       # Read-only macOS iTerm2 default profile font/palette reader
│   ├── artifacts.rs           # Real-time PTY link/file extractor, noise-filtered Git/FS watcher & Diff reader
│   ├── proxy_router.rs        # Async Tokio HTTP/CONNECT + RFC 1928 SOCKS5 router + loopback NO_PROXY guard
│   ├── hook_server.rs         # Ephemeral loopback (127.0.0.1:0) token-authenticated lifecycle hook receiver
│   ├── session_manager.rs     # alacritty_terminal + portable-pty engine, 3-layer status & ANSI snapshots
│   ├── pty_protocol.rs        # OSC 0/2/7/7501/9;4 parsers, BEL state machine, ANSI input & activity tracker
│   ├── pty_shell.rs           # Non-invasive 0600 ZDOTDIR wrapper, ephemeral Claude/Codex hooks, fg matcher
│   ├── external_terminal.rs   # iTerm2 / Terminal.app / Ghostty / custom terminal launcher
│   └── git_info.rs            # Subprocess-free .git/HEAD branch reader (standard repos & worktrees)
└── ui/
    ├── mod.rs                 # Dark-slate native UI chrome tokens & semantic accent colors
    ├── icons.rs               # Pure GPUI PathBuilder Retina vector icon library
    ├── workspace.rs           # Central workspace coordinator, global shortcuts, 8s proxy sync, drag-drop
    ├── terminal_view.rs       # 120Hz GPUI Metal canvas, NSTextInputClient IME, ⌘F search, SGR wheel, ⌘+Click URLs
    ├── text_input.rs          # Native single-line GPUI TextInput with macOS IME & clipboard
    ├── sidebar.rs             # High-density tree, Pin-to-Top, groups, idle folding, drag-drop & menus
    ├── topbar.rs              # Active breadcrumb, live hot-switch Proxy dropdown, External Terminal handoff
    ├── right_panel.rs         # Orthogonal Changes / Links / Files drawer with session scoping
    └── modals.rs              # New Task launcher, ⌘P Quick Switcher, Settings, File Preview & Red/Green Git Diff
```

---

## Verification & Testing

```bash
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

---

## Security & Privacy

See [SECURITY.md](SECURITY.md) for Breso's local-only security model, `0700`/`0600` file permissions, loopback-only proxy & hook architecture, and vulnerability reporting process.

## Contributing

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a PR.

## License

[MIT](LICENSE)
