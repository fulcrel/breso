# Security Policy

## Security & Privacy Guarantees

**Breso** is designed as a strictly local desktop utility with zero cloud dependencies:

- **Zero Telemetry**: Breso makes no outbound telemetry, analytics, crash-reporting, or update-check requests. Outbound TCP connections are initiated strictly by user-spawned PTY processes, on-demand when the user explicitly clicks **Test AI Endpoints**, or on-demand when the user explicitly enables the opt-in mobile QR remote (public tunnel / Tailscale / custom URL) in the remote control modal or **Settings → Mobile Remote**.
- **No External CLI Credential Snooping**: Breso never reads, parses, or copies authentication/token files belonging to external CLIs (e.g. `~/.claude.json`, `~/.codex/auth.json`, SSH private keys, or browser cookies).
  - **Narrow non-auth metadata disclosures**:
    - For Antigravity (`agy`), Breso performs a read-only check of `~/.gemini/antigravity-cli/cache/last_conversations.json` (bounded to 2 MiB) solely to match directory paths so `agy --continue` does not resume a conversation from another repository.
    - For Model dropdown suggestions in Team setup, Breso performs a read-only scan of non-credential CLI config/cache files (`~/.codex/models_cache.json`, `~/.codex/config.toml` `model`/`review_model` keys, `~/.claude/settings.json` `model` key, `~/.gemini/settings.json` `model` key, and `~/.config/opencode/opencode.json` `model`/`small_model` keys) and retains only the model identifier strings in memory.
    - For Remote SSH projects, Breso reads `~/.ssh/config` read-only solely to list `Host` aliases, `HostName`, `User`, and `Port` for 1-click selection. Optional private key (`-i`) settings store only the file path (never key contents). Optional SSH passwords are stored strictly inside the OS native vault (**macOS Keychain** / **Windows Credential Manager (DPAPI)** / **Linux libsecret**) — never in `config.json` — and answered via OpenSSH's `SSH_ASKPASS` (`Breso` fast-path rejecting host-key `(yes/no)` prompts).
- **Minimal Environment Probing**: On Unix, the startup login-shell probe exports only `PATH` and standard proxy variables (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, upper/lowercase) — never arbitrary shell secrets such as `*_API_KEY`.
- **Local-Only Proxy Router**: Per-session local HTTP/CONNECT + SOCKS5 proxy listeners bind strictly to loopback (`127.0.0.1:0`), enforce bounded connect/read timeouts and active tunnel limits, and force loopback (`127.0.0.1`, `localhost`, `::1`) and `NO_PROXY` / Windows `ProxyOverride` targets direct at the forwarding layer.
- **Opt-In Mobile QR Remote Control (`src/core/remote_control.rs`)**:
  - Disabled by default; the local listener binds strictly to loopback (`127.0.0.1`) and is only exposed publicly when the user explicitly opens the QR modal or enables a tunnel/channel.
  - A phone must complete a one-time 256-bit pairing ticket (5-minute TTL, limited failed attempts, SHA-256 hash stored and delivered via `HttpOnly` cookie); only paired devices can stream frames or send input, and paired devices can be revoked at any time.
  - Cloudflare Named Tunnel tokens are passed strictly through the `TUNNEL_TOKEN` environment variable and never written to argv or logs; remote traffic is encrypted by the user-selected HTTPS tunnel (localhost.run via OS SSH / cloudflared / Tailscale).
- **Hardened Loopback Hook Receiver (`Breso --emit-hook`)**:
  - Binds strictly to `127.0.0.1:0` and accepts `POST /hook` only (`GET` returns `405`).
  - Validates a loopback `Host` header to mitigate DNS-rebinding attacks.
  - Authenticates via a per-launch random token passed in the `X-Breso-Token` HTTP header sourced from the process environment (`BRESO_HOOK_TOKEN`) — never placed in URLs or local shell arguments (`ps` command lines) for local sessions. (Note: SSH remote sessions currently bootstrap `BRESO_HOOK_TOKEN` and agent `custom_env` via the OpenSSH remote command string so interactive password/2FA auth is not disrupted.)
- **Safe OS Process & Launcher Boundaries**:
  - Windows URL and file launching uses direct Win32 `ShellExecuteW` (`open` verb) rather than `cmd /C start`, preventing shell metacharacter command injection (`&`, `|`, `%VAR%`).
  - AppleScript handoff escapes backslashes, double quotes, and control characters (`\r`, `\n`, `\t`, NUL).
- **Restricted Local Storage**:
  - Config (`config.json`), task metadata (`tasks.json`), team state (`teams.json`), terminal snapshots (`snapshots/*.log`), and ephemeral per-session runtime files live inside user-private directories (`~/.config/breso/` on macOS/Linux, `%APPDATA%\breso\` and `%LOCALAPPDATA%\breso\` on Windows), created atomically with `0700`/`0600` permissions on Unix and never stored in world-accessible `/tmp`.
- **Pure Native GPU Rendering (Zero WebView)**: Breso renders directly via Rust GPUI (`Metal` on macOS, `DirectX 11` on Windows, `Vulkan` on Linux) with no embedded browser or WebView IPC bridge.

## Verify Zero Telemetry Yourself (10-Second Audit)

```bash
# Confirm no telemetry, analytics, or update endpoints exist in the codebase
grep -rnE "https?://" src/
```

Every URL literal in `src/` is either a proxy scheme prefix (`http://`, `socks5://`), official agent documentation/install URLs shown in UI, opt-in mobile remote tunnel endpoints in `src/core/remote_control.rs` (contacted only when the user explicitly enables the QR remote/tunnel), or unit test fixtures.

## Reporting a Vulnerability

If you discover a security issue (such as shell/AppleScript/Win32 command injection, proxy bypass, hook authentication bypass, or credential exposure), please **do not** open a public issue with exploit details.

Instead, report it privately via [GitHub Security Advisories](https://github.com/fulcrel/breso/security/advisories/new) so maintainers can coordinate a fix and release before public disclosure.
