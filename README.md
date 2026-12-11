<p align="center">
  <img src="src-tauri/icons/icon.png" width="88" height="88" alt="Breso icon" />
</p>

<h1 align="center">Breso</h1>

<p align="center">
  <strong>Lightweight, zero-telemetry single-window macOS workspace for CLI coding agents.</strong><br/>
  Manage <code>Claude Code</code>, <code>Codex</code>, <code>Gemini CLI</code>, <code>Antigravity (agy)</code>, <code>OpenCode</code>, <code>Aider</code>, and <code>Shell</code> across projects — with real PTYs, one-click terminal handoff, seamless session resume, and desktop+terminal-aware local proxy routing.
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License" /></a>
  <img src="https://img.shields.io/badge/platform-macOS%2011%2B-black.svg" alt="macOS 11+" />
  <img src="https://img.shields.io/badge/built%20with-Tauri%20v2%20%2B%20Rust%20%2B%20React%2019-38bdf8.svg" alt="Tauri v2 + Rust + React 19" />
  <img src="https://img.shields.io/badge/telemetry-zero-4ade80.svg" alt="Zero Telemetry" />
</p>

<p align="center">
  <img src="docs/screenshot-workspace.png" alt="Breso Workspace" width="880" />
</p>

---

## Why Breso?

Running 3–8 parallel CLI coding agents across repositories in raw terminal tabs quickly turns into tab soup: you lose track of which agent is still working, which one is waiting for approval, which branch/subdir each tab is in, and proxy configs drift between desktop apps and subshells. On the other hand, heavyweight agent IDEs often ship large Electron bundles, force Git worktree workflows, lag behind official CLI features, or collect telemetry.

**Breso** stays focused on the essential 20% you use every hour:

- **One clean native window for all projects & tasks**:
  - Group local repositories in a resizable, collapsible (`⌘B`) sidebar and run multiple concurrent tasks per repo across any installed CLI agent.
  - Auto-detects installed agents via a single login-shell probe, orders by popularity, and provides official install commands + one-click Shell install for missing CLIs.
  - **Continue where you left off — even from iTerm2 / Terminal**: Opening a folder defaults to **Continue Last** (`--continue`, `resume --last`, `--resume latest`, auto-falling back to a fresh session if none exists), plus one-click **Pick** native history selection (`claude --resume`, `codex resume`) or **New Session**.
  - Built for dozens of repos & 10+ parallel agents: compact single-line density (toggleable to 2-line), instant sidebar filter & active-only toggle, drag-and-drop reordering for both projects and tasks, collapsible project groups (e.g., `Inactive`), automatic `N more` folding for trailing idle tasks, and lazy-mounted `xterm.js` panes.
- **Deterministic live terminal awareness**:
  - **3-layer activity status dots** (pulsing green = working, blue = finished or waiting for your input, dim = idle):
    1. Native terminal protocols (`OSC 7501` & `OSC 9;4`) and ephemeral session-scoped loopback hooks (`Claude Code --settings` & `Codex -c notify=...`, using only macOS `/bin/sh` + `/usr/bin/curl` — zero dotfiles mutated).
    2. Pure OS foreground process group tracking (`tcgetpgrp`) for `Shell` tabs.
    3. Noise-filtered output tracking fallback (ignores typing echo, resize redraws, and cursor blinks).
  - Real-time per-task **Git branch** (subprocess-free `.git/HEAD` reader supporting worktrees & submodules), real-time **`cwd`** tracking (`OSC 7`), and ANSI-safe prompt/OSC title extraction.
- **Zero-click persistence & native macOS lifecycle**:
  - Persists task order (`~/.config/breso/tasks.json`) and colored terminal snapshots (`~/.config/breso/snapshots/<id>.log`) atomically with `0700`/`0600` permissions and corrupt-JSON backup protection.
  - Closing the window (`×`) hides Breso while keeping all agents alive (`Cmd+Tab` or Dock click brings it right back); `⌘Q` saves snapshots, cleanly terminates process trees (reaping children so zero zombies remain), and exits.
- **Real built-in terminal + 1-click local terminal handoff**:
  - Built-in xterm.js terminal with 6 curated color themes, `⌘F` CJK-aware search, `Shift+Enter` soft newline, `Option+Drag` force-selection inside TUI mouse mode, `⌘+Click` links, `⌘±/0` zoom, and `Latest ↓` scroll jump.
  - One-click handoff to **iTerm2**, **Terminal.app**, **Ghostty**, or any custom terminal command — passing the active task's live `cwd` and real upstream proxy URL so external terminals stay independent even after Breso closes.
- **Desktop + Terminal-aware Proxy Router**:
  - Probes both macOS System Proxy (`scutil --proxy`, including live background updates when toggling Clash/Surge and PAC detection notices) and login shell proxy variables (`HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY`).
  - Preserves shell aliases in **Follow Terminal** mode while cleanly isolating **System Proxy**, **Direct**, and **Custom** profiles via a per-session `0600` `ZDOTDIR` wrapper.
  - Embedded async Rust HTTP/CONNECT + RFC 1928 SOCKS5 proxy router with loopback & `NO_PROXY` enforcement at the forwarding layer, zero-restart live hot switching, custom CA certificates (`.pem`), and on-demand AI endpoint diagnostics.
- **Strict Zero Telemetry & Zero Credential Snooping**:
  - No analytics, no crash reporters, no update pings, and never reads external CLI credential files (`~/.claude.json`, `~/.codex/auth.json`, etc.).

<details>
<summary><strong>Preview: Unified Settings (Themes, Custom Proxies, Diagnostics & External Terminal)</strong></summary>
<br/>
<p align="center">
  <img src="docs/screenshot-settings.png" alt="Breso Settings" width="760" />
</p>
</details>

---

## Install (macOS)

> **Platform Status**: Native macOS 11+ (Apple Silicon & Intel). Linux and Windows support are on the roadmap.

### Option 1: Download Release DMG
1. Download the `.dmg` for your architecture from **GitHub Releases** (`aarch64` for Apple Silicon, `x86_64` for Intel) and drag **Breso.app** into `/Applications`.
2. **Unsigned Alpha Build Note**: Until Apple Developer notarization is enabled, macOS Gatekeeper may warn that Breso cannot be verified. Clear the quarantine flag once in Terminal:
   ```bash
   xattr -cr /Applications/Breso.app
   ```

### Option 2: Build from Source

Prerequisites: **Node.js 22+**, **pnpm 11+**, **Rust stable toolchain**, and **Xcode Command Line Tools**.

```bash
git clone https://github.com/<your-org>/breso.git
cd breso
pnpm install

# Run in development mode
pnpm tauri dev

# Build production macOS .app and .dmg
pnpm tauri build
```

---

## Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `⌘P` | Quick switch across projects and tasks |
| `⌘T` | New task in current project |
| `⌘F` | Find in active terminal (CJK-aware, newest first) |
| `⌘B` | Toggle sidebar visibility |
| `⌘1` – `⌘9` | Jump directly to task 1–9 |
| `⌘[` / `⌘]` | Previous / Next task |
| `⌘=` / `⌘-` / `⌘0` | Increase / decrease / reset terminal font size |
| `⌘K` | Clear active terminal screen & scrollback |
| `⌘W` | Close active task (confirms if agent is actively working) |
| `⌘,` | Open Settings |
| `Shift+Enter` | Insert soft newline inside coding agents |
| `Option+Drag` | Force text selection when an agent TUI enables mouse tracking |
| `⌘+Click` | Open URL in default browser |

---

## Architecture

```text
src-tauri/src/
├── lib.rs               # Tauri v2 commands, macOS menu/window lifecycle, system-proxy watcher
├── models.rs            # Project, SessionInfo, PersistedTask, AgentPreset, ProxyMode, LaunchMode
├── config_store.rs      # Atomic 0600 JSON persistence (~/.config/breso/config.json) + corrupt backup
├── task_store.rs        # Atomic 0600 task order & snapshots (~/.config/breso/tasks.json)
├── env_probe.rs         # Single login-shell PATH/proxy/agent probe + macOS scutil & PAC parser
├── proxy_router.rs      # Async Tokio HTTP/CONNECT + RFC 1928 SOCKS5 router + loopback NO_PROXY guard
├── hook_server.rs       # Ephemeral loopback (127.0.0.1:0) token-authenticated lifecycle hook receiver
├── pty_manager.rs       # portable-pty lifecycle, per-session locks, process-tree SIGTERM/SIGKILL reaping
├── pty_protocol.rs      # OSC 0/2/7/7501/9;4 parsers, BEL state machine, ANSI input & activity tracker
├── pty_shell.rs         # Non-invasive ZDOTDIR wrapper, ephemeral Claude/Codex hooks, fg agent matcher
├── external_terminal.rs # iTerm2 / Terminal.app / Ghostty / custom terminal launcher
└── git_info.rs          # Subprocess-free .git/HEAD branch reader (standard repos & worktrees)

src/
├── App.tsx              # Top-level workspace state, Tauri event subscriptions & keyboard orchestration
├── components/
│   ├── Sidebar.tsx      # Resizable project tree, drag-drop reordering, status indicators
│   ├── Topbar.tsx       # Drag bar, breadcrumb, live proxy switcher, external terminal split button
│   ├── TerminalPane.tsx # xterm.js terminal (Unicode 11, DPR watcher, CJK search, wake repaint)
│   ├── EmptyStage.tsx   # Project launch card with Continue Last / Pick / New Session controls
│   ├── TaskOverlays.tsx # Fixed popovers, right-click context menu & confirmation dialogs
│   ├── ProxyModal.tsx   # Unified Settings (themes, custom proxies, CA certs, endpoint diagnostics)
│   ├── QuickSwitcher.tsx# ⌘P fuzzy switcher
│   ├── InstallAgentModal.tsx
│   └── ErrorBoundary.tsx
├── terminalSearch.ts    # Pure bottom-up CJK/wide-char cell-column search engine
├── terminalSnapshot.ts  # Zero-dependency ANSI screen serializer preserving soft wraps
└── themes.ts            # 6 built-in terminal color palettes
```

---

## Verification & Testing

```bash
# TypeScript typecheck + Vite production build
pnpm build

# Frontend unit tests (Node built-in test runner, zero extra deps)
pnpm test

# Rust formatting, clippy (zero warnings), and unit tests
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
```

---

## Security & Privacy

See [SECURITY.md](SECURITY.md) for Breso's local-only security model, `0700`/`0600` file permissions, loopback-only proxy & hook architecture, and vulnerability reporting process.

## Contributing

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a PR.

## License

[MIT](LICENSE)
