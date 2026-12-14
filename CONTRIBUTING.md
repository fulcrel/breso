# Contributing to Breso

Thank you for your interest in contributing to **Breso**!

## Design Principles

Before submitting a feature or PR, please keep Breso's core principles in mind:

1. **Lightweight & Native GPU First**: Breso is a pure-Rust GPUI + `alacritty_terminal` desktop workspace. Avoid adding WebView/Electron dependencies, forced workflows (mandatory git worktrees, embedded browsers, bloated IDE panels), or cloud sync.
2. **Strict Zero Telemetry**: Never add analytics, crash reporting, update pings, or background network calls. Network connections may only be initiated directly by user action (e.g., running an agent or clicking *Test AI Endpoints*).
3. **Never Touch External CLI Credentials**: Do not read, parse, or copy auth/token files belonging to external CLIs (such as `~/.claude.json`, `~/.codex/auth.json`, or browser cookies).
4. **Native Terminal First**: Respect the user's shell environment (`~/.zshrc`, `PATH`, aliases, and UTF-8 locale) without mutating their dotfiles.

## Local Development

Prerequisites: **Rust stable toolchain** and **Xcode Command Line Tools**.

```bash
cargo run
```

## Verification Checklist

All pull requests should pass these checks locally before review:

```bash
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Reporting Bugs

Please include:
- macOS version and shell (`zsh` / `bash` / `fish`)
- Which CLI agent(s) are involved (`agy`, `claude`, `codex`, `gemini`, `opencode`, `aider`, `shell`)
- Proxy mode (`Follow Terminal`, `System Proxy`, `Direct`, or `Custom`)
- Steps to reproduce (without sharing any personal tokens or proxy passwords)
