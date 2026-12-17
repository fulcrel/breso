# Security Policy

## Security & Privacy Guarantees

**Breso** is designed as a strictly local desktop utility with zero cloud dependencies:

- **Zero Telemetry**: Breso makes no outbound telemetry, analytics, crash-reporting, or update-check requests. Outbound TCP connections are initiated strictly by user-spawned PTY processes, on-demand when the user explicitly clicks **Test AI Endpoints**, or strictly to the official IM platform APIs explicitly enabled by the user in **Settings → Mobile Remote**.
- **No External CLI Credential Snooping**: Breso never reads, parses, or copies authentication/token files belonging to external CLIs (e.g. `~/.claude.json`, `~/.codex/auth.json`, SSH private keys, or browser cookies).
  - **Narrow non-auth metadata disclosures**:
    - For Antigravity (`agy`), Breso performs a read-only check of `~/.gemini/antigravity-cli/cache/last_conversations.json` (bounded to 2 MiB) solely to match directory paths so `agy --continue` does not resume a conversation from another repository.
    - For Remote SSH projects, Breso reads `~/.ssh/config` read-only solely to list `Host` aliases, `HostName`, `User`, and `Port` for 1-click selection. Optional private key (`-i`) settings store only the file path (never key contents). Optional SSH passwords are stored strictly inside the OS native vault (**macOS Keychain** / **Windows Credential Manager (DPAPI)** / **Linux libsecret**) — never in `config.json` — and answered via OpenSSH's `SSH_ASKPASS` (`Breso` fast-path rejecting host-key `(yes/no)` prompts).
- **Minimal Environment Probing**: On Unix, the startup login-shell probe exports only `PATH` and standard proxy variables (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, upper/lowercase) — never arbitrary shell secrets such as `*_API_KEY`.
- **Local-Only Proxy Router**: Per-session local HTTP/CONNECT + SOCKS5 proxy listeners bind strictly to loopback (`127.0.0.1:0`), enforce bounded connect/read timeouts and active tunnel limits, and force loopback (`127.0.0.1`, `localhost`, `::1`) and `NO_PROXY` / Windows `ProxyOverride` targets direct at the forwarding layer.
- **Opt-In Zero-Port Outbound IM Remote Control (`src/core/im_bot.rs`)**:
  - Disabled by default (`enabled: false` on all channels); opens **zero** public listening ports and requires no third-party relay server or public tunnel.
  - Only authorized IM sender IDs (`allowed_ids`) can issue commands or receive terminal snapshots. Binding a new account requires a per-launch, constant-time-verified 6-digit `/pair <CODE>` that automatically rotates upon successful pairing.
  - Bot tokens, App Secrets, and Webhook URLs are masked by default in Settings UI and stored in the OS native vault (**macOS Keychain** / **Windows Credential Manager (DPAPI)** / **Linux libsecret**) — never in plaintext `config.json` when the vault is available (with automatic fallback to owner-only `0600` `config.json` on headless systems) — and transmitted exclusively over TLS (`rustls`) to the official IM APIs configured by the user.
- **Hardened Loopback Hook Receiver (`Breso --emit-hook`)**:
  - Binds strictly to `127.0.0.1:0` and accepts `POST /hook` only (`GET` returns `405`).
  - Validates a loopback `Host` header to mitigate DNS-rebinding attacks.
  - Authenticates via a per-launch random token passed in the `X-Breso-Token` HTTP header sourced from the process environment (`BRESO_HOOK_TOKEN`) — never placed in URLs, shell arguments, or `ps` command lines.
- **Safe OS Process & Launcher Boundaries**:
  - Windows URL and file launching uses direct Win32 `ShellExecuteW` (`open` verb) rather than `cmd /C start`, preventing shell metacharacter command injection (`&`, `|`, `%VAR%`).
  - AppleScript handoff escapes backslashes, double quotes, and control characters (`\r`, `\n`, `\t`, NUL).
- **Restricted Local Storage**:
  - Config (`config.json`), task metadata (`tasks.json`), terminal snapshots (`snapshots/*.log`), and ephemeral per-session runtime files live inside user-private directories (`~/.config/breso/` on macOS/Linux, `%APPDATA%\Breso\` and `%LOCALAPPDATA%\Breso\` on Windows), created atomically with `0700`/`0600` permissions on Unix and never stored in world-accessible `/tmp`.
- **Pure Native GPU Rendering (Zero WebView)**: Breso renders directly via Rust GPUI (`Metal` on macOS, `DirectX 11` on Windows, `Vulkan` on Linux) with no embedded browser or WebView IPC bridge.

## Verify Zero Telemetry Yourself (10-Second Audit)

```bash
# Confirm no telemetry, analytics, or update endpoints exist in the codebase
grep -rnE "https?://" src/
```

Every URL literal in `src/` is either a proxy scheme prefix (`http://`, `socks5://`), official agent documentation/install URLs shown in UI, opt-in official IM Bot APIs in `src/core/im_bot.rs` (Telegram, Feishu/Lark, Discord — contacted only when explicitly enabled by the user), or unit test fixtures.

## Reporting a Vulnerability

If you discover a security issue (such as shell/AppleScript/Win32 command injection, proxy bypass, hook authentication bypass, or credential exposure), please **do not** open a public issue with exploit details.

Instead, report it privately via [GitHub Security Advisories](https://github.com/fulcrel/breso/security/advisories/new) so maintainers can coordinate a fix and release before public disclosure.
