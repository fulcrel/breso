# Contributing to Breso

Thank you for your interest in contributing to **Breso**!

## Design Principles

Before submitting a feature or PR, please keep Breso's core principles in mind:

1. **Lightweight & Focused**: Breso manages projects, CLI agent sessions, local terminal handoff, and proxy routing in one fast native window. Avoid adding forced workflows (mandatory git worktrees, embedded browsers, bloated IDE panels, or cloud sync).
2. **Strict Zero Telemetry**: Never add analytics, crash reporting, update pings, or background network calls. Network connections may only be initiated directly by user action (e.g., running an agent or clicking *Test AI Endpoints*).
3. **Never Touch External CLI Credentials**: Do not read, parse, or copy auth/token files belonging to external CLIs (such as `~/.claude.json`, `~/.codex/auth.json`, or browser cookies).
4. **Native Terminal First**: Respect the user's shell environment (`~/.zshrc`, `PATH`, aliases, and UTF-8 locale) without mutating their dotfiles.

## Local Development

```bash
pnpm install
pnpm tauri dev
```

## Verification Checklist

All pull requests should pass these checks locally before review:

```bash
# Frontend TypeScript check, unit tests & production build
pnpm test
pnpm build

# Rust formatting, clippy (zero warnings) & unit tests
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
```

## Reporting Bugs

Please include:
- macOS version and shell (`zsh` / `bash` / `fish`)
- Which CLI agent(s) are involved (`agy`, `claude`, `codex`, `gemini`, `opencode`, `aider`, `shell`)
- Proxy mode (`Follow Terminal`, `System Proxy`, `Direct`, or `Custom`)
- Steps to reproduce (without sharing any personal tokens or proxy passwords)
