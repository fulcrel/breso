## Summary

- What changed and why?

## Platform Impact

- [ ] macOS (`aarch64` / `x86_64`)
- [ ] Windows (`PowerShell` / `cmd.exe` / `WSL2` / UI chrome)
- [ ] Linux

## Verification

- [ ] `cargo fmt -- --check`
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] `cargo test`
- [ ] Verified no telemetry, no external CLI auth/credential reads, and no shell/AppleScript/Win32 command injection introduced
