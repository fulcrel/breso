# Security Policy

## Security & Privacy Guarantees

Breso is designed as a strictly local desktop utility:

- **Zero Telemetry**: Breso makes no outbound telemetry, analytics, or update-check requests.
- **No External Credential Inspection**: Breso never reads external CLI authentication files or tokens.
- **Local-Only Proxy Router**: Per-session local HTTP proxy listeners bind strictly to loopback (`127.0.0.1:0`), enforce bounded read/connect timeouts, and force loopback (`127.0.0.1`, `localhost`, `::1`) and `NO_PROXY` targets direct at the forwarding layer.
- **Restricted Local Storage**: Configuration (`~/.config/breso/config.json`), task metadata (`tasks.json`), and terminal snapshots (`snapshots/*.log`) are written atomically with `0700` directory / `0600` file permissions on Unix.
- **Pure Native GPU Rendering (Zero WebView)**: Breso renders directly via Rust GPUI + Metal with no embedded browser, no WebView IPC bridge, and no remote web assets.
- **Authenticated Loopback Hook Receiver**: Ephemeral per-session agent status hooks bind strictly to `127.0.0.1:0` and require a per-launch random bearer token.

## Reporting a Vulnerability

If you discover a security issue (such as shell/AppleScript injection, proxy routing bypass, or credential exposure), please **do not** open a public issue with exploit details.

Instead, report it privately via GitHub Security Advisories on the repository so maintainers can coordinate a fix and release before public disclosure.
