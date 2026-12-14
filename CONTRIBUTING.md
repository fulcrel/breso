# Contributing to Breso

Thank you for your interest in contributing to **Breso**!

## Design Principles

Before submitting a feature or PR, please keep Breso's core principles in mind:

1. **Lightweight & Native GPU First**: Breso is a pure-Rust GPUI + `alacritty_terminal` desktop workspace. Avoid adding WebView/Electron dependencies, forced workflows (mandatory git worktrees, embedded browsers, bloated IDE panels), or cloud sync.
2. **Strict Zero Telemetry**: Never add analytics, crash reporting, update pings, or background network calls. Network connections may only be initiated directly by user action (e.g., running an agent or clicking *Test AI Endpoints*).
3. **Never Touch External CLI Credentials**: Do not read, parse, or copy auth/token files belonging to external CLIs (such as `~/.claude.json`, `~/.codex/auth.json`, or browser cookies).
4. **Cross-Platform Hygiene**: Put OS-specific logic inside `src/core/platform/` (`unix.rs` / `windows.rs`). Never introduce POSIX-only assumptions (`/bin/sh`, `/usr/bin/curl`, `as_raw_fd()`) or unsafe shell interpolation (`cmd /C start`) into shared modules.
5. **Native Terminal First**: Respect the user's shell environment (`~/.zshrc`, `$PROFILE`, `PATH`, aliases, and UTF-8 locale) without mutating their dotfiles.

## Local Development

Prerequisites:
- **macOS**: Rust 1.88+ stable toolchain + Xcode Command Line Tools.
- **Windows**: Rust 1.88+ stable toolchain (`x86_64-pc-windows-msvc`) + Visual Studio Build Tools (C++ workload / Windows 10+ SDK).
- **Linux**: Rust 1.88+ stable toolchain + `libxkbcommon`, `libxcb`, `libwayland`, `libvulkan`, `libfontconfig`, `libfreetype` dev packages.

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

Use the [Bug Report](.github/ISSUE_TEMPLATE/bug_report.yml) template and include:
- OS & architecture (`macOS arm64/x64`, `Windows 10/11 x64`, `Linux`)
- Shell (`zsh` / `bash` / `fish` / `pwsh` / `powershell` / `cmd` / `WSL2`) and CLI agent(s)
- Proxy mode (`Follow Terminal`, `System Proxy`, `Direct`, or `Custom`)
- Steps to reproduce (never share personal API tokens or proxy passwords)
