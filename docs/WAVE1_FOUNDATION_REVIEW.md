# Wave 1 Foundation — Review Record

Date: 2026-12-18
Scope: first slice of Wave 1 (bounded terminal preview, session digest / attention kind, explicit-attention semantics).

## Goal / Non-goals

- Goal: make Mission Control / future live wall read terminal tails in bounded time, expose runtime digest
  (last output, status since, attention kind) without touching persisted schemas, and stop clearing Attention
  merely because a user selected a task or refocused the window.
- Non-goals: UI redesign (MissionWall entity, Peek, Ops Wall), IM feature growth, launch refactor, Arena.

## Affected callers / branches

- `LiveTerminalSession::tail_plain_text` (used by `Breso tail` IPC and Mission Control card preview).
- `SessionManager::clear_attention` callers: workspace selection and window activation (removed), explicit
  dismiss / user input in terminal (kept: typing is a real response; `write_bytes` still clears Attention).
- Status writers: hook/OSC deterministic status, output-activity fallback, BEL heuristic, watcher silence decay,
  natural exit, stopped-session restore.
- No change to IPC/Hook auth, wire protocol, config, or `tasks.json` schema.

## Original design and constraints (verified in code)

- `tail_plain_text` (`src/core/session_manager.rs:730-756`) locked `term` and walked `topmost_line..=bottommost_line`
  (10,000-row live scrollback). Mission Control called it per card per render (`src/ui/mission_control.rs:515-519`).
- `SessionInfo` is serialized to IM/CLI and `PersistedTask` to `tasks.json`; runtime-only fields must not be added there.
- Window activation / `select_session_inner` called `clear_attention` (`src/ui/workspace.rs:929,1377`), so merely
  viewing an agent hid it from the Waiting Inbox.

## Chosen approach

- New GPUI-free module `src/core/preview.rs`: `capture_tail` reads only bottom rows upward (bounded scan budget),
  trims trailing blank rows and produces styled spans (`fg/bg/bold/dim/inverse`). `tail_plain_text` delegates to it.
- New `AttentionKind` (`Approval`, `TurnFinished`, `Heuristic`) and `SessionDigest` in `models.rs` (not persisted,
  not part of `SessionInfo`). `LiveTerminalSession` tracks `last_output_at_ms`, `status_since_ms`, `attention_kind`
  and notifies a shared `fleet_notify` on dirty/status changes for the upcoming live wall.
- Attention persists until the agent is actually responded to (terminal input / IM input) or explicitly dismissed
  (Mission Control `✓` / `d`, Peek dismiss button, or `Breso ack`).
- Keep old `ui_version` polling and all existing protocols for compatibility.

## Verification

- Unit tests: `src/core/preview.rs` (bounded tail, trailing blanks, styles, wide chars, max cols),
  `src/core/session_manager.rs` (digest transitions and attention kinds).
- `cargo fmt -- --check`, `cargo test` on macOS.

## Rollback

- Changes are additive except removing two `clear_attention` calls; revert the commit to restore prior behavior.
  No persisted data format changes.
---

## Addendum — Wave 1 remainder + Wave 2 core (2026-12-18)

- Mission Control: output-driven glyph gating, Attention arrival highlight, Needs You dock,
  stable card slots, keyboard navigation (↑/↓ j/k, Space Peek, Enter, Esc) and return-to-previous-view.
- `Breso --demo`: standalone `ui/demo_app.rs` + pure `core/demo.rs` timeline; no config/tasks/
  IPC/Hook/proxy/IM/PTY/network access; persistent DEMO marker.
- `Breso --skill`: static agent-facing control-plane guide (no IPC/GUI).
- PTY input origin (`User` / `Broadcast` / `Automation`) with `write_raw_pty_checked` backpressure
  errors; Broadcast never rewrites auto-titles or clears Attention.
- `core/broadcast.rs` + IPC `Breso broadcast --targets ... [--json]`: explicit live-target batch
  send with per-target outcome reporting and 32-target cap.
- `core/launch.rs` `PromptDispatcher`: deferred prompt injection after first output settles;
  IPC `new --prompt` and IM `/new` no longer pass prompts via `initial_command` (which skips
  agent startup and hook wiring).
- README / README_CN updated for positioning, `--demo`, `--skill`, Broadcast and fleet shortcuts.

---

## Addendum 2 — Wave 1 review fixes + control-plane completion (2026-12-18)

Wave 1 review findings addressed:

- **Fleet shortcuts vs. text inputs**: plain-key Mission Control shortcuts now run only when focus is on the
  workspace root/terminal view; switching fleet views moves focus to the root so shortcuts work immediately
  after `⌘⇧M` / rail clicks, and Peek arrow keys switch the peeked card.
- **Return view / Peek state**: mouse card/dock/Shell/Peek paths no longer set `view_mode` before
  `select_session`; `switch_view_mode` clears transient overlays and stale return targets; peek lookup falls
  back to all sessions so filter changes never leave a hidden stale overlay.
- **Explicit dismiss**: `dismiss_session_attention` (UI `✓`, `d`, Peek dismiss) and IPC/CLI `ack` clear
  Attention atomically via `acknowledge_attention` (Attention -> Idle only) and suppress repeat notifications
  for already-viewed waiting tasks; the UI no longer removes a viewed task from the notified set.
- **Transition consistency**: `transition_status` / `acknowledge_attention` update status, `status_since_ms`,
  `attention_kind` and the event log under one `info` lock; same-status Attention-kind changes return `true`
  and notify fleet watchers; `digest()` reads the consistent snapshot; user input uses the atomic ack.
- **Render clock & preview cost**: 5 Hz pulse runs only while a Running session produced output in the last
  1.5 s; fleet views add a 1 Hz clock for relative ages/fresh borders; `tail_styled` caches per
  `(dirty_gen, cols, rows, max_lines, max_cols)`; stopped sessions initialize `status_since_ms` from
  `last_active_at` and live cards label state age explicitly.
- **Preview edges**: trailing-blank scan budget 1024 rows, hidden cells skipped, deep indentation trimmed
  when column-capped with `…` overflow marker; tests for >512 blanks, indentation and hidden cells.
- **Stability / tokens / demo**: leftover live sessions sorted by `(created_at, id)`; `StatusTokens` keyed by
  `AppSkin` (not accent RGB thresholds) and used by stage glow/header chips; `--demo` binds Quit + app menus
  and quits on window close; demo timeline underflow guarded; `--demo` only matches argv[1].
- **Control plane**: in-memory bounded `core/events.rs` `FleetEventLog` (512 events) recorded on creation and
  status transitions; IPC/CLI `events [--since] [--session] [--json]`, `wait <target> [--until] [--timeout]`,
  `ack`, `--json` on send/tail, and Broadcast multi-select UI (`x` / modifier-click, `b`, modal with target
  chips, 32-target cap) in Mission Control.

Verification (final snapshot): `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`,
`cargo test` (119 passed, 0 failed, 1 ignored), `cargo build`; isolated `BRESO_CONFIG_DIR` E2E with real
sessions covering `new`, `broadcast`, `tail`, `send`, `events`, `wait`, `ack`; `Breso --demo` screenshot +
menu Quit verification.

Deferred (not in this slice): background worktree/PTY launch planner extraction, quit-confirmation guard on
non-macOS, Wave 3 Compare & Merge, release signing/notarization/Homebrew/video/GitHub metadata updates.

- Second review pass fixes: Broadcast modal never retargets to an unselected card when the selection went
  offline (and non-live cards cannot be selected); notified/IM sets only mark genuinely Attention sessions;
  Automation prompt injection marks the turn user-initiated so hookless agents still raise Attention;
  session restart resets digest/package cache and records the transition; `wait` default no longer matches
  the initial Idle spawn state; Peek `d` closes + dismisses, Space syncs focus, narrower padding; demo menu
  exposes only Quit Demo; demo last agent ends in Turn Finished; `events --session <unknown>` errors.

## Addendum 3 — Mission Control identity pass & calm motion (post-review)

Feedback that triggered this pass: running-agent treatment should feel bolder (original request), and after
seeing the first build the user corrected the direction — "flashing itself adds no value and is glaring;
OpenBot is cool because of many personalized Bot characters and friendly interaction." So the goal changed
from "more motion" to "stronger identity + calmer chrome".

- **Personalized Bot avatars** (`render_agent_avatar` in `src/ui/mission_control.rs`): each agent kind gets
  distinct headgear (Claude sunbeam ears, Codex single antenna, AGY twin antennae, Gemini sparkles, OpenCode
  headphones, Aider rabbit ears, Shell terminal cap, default dots), a brand totem emblem, dark visor, and a
  state-dependent face: Working = focused eyes + a small 3-bar equalizer mouth (the only moving element,
  driven by `pulse_tick`); Attention = wide eyes + `!` badge + static amber ring; Ready = happy arc eyes;
  Starting/Sleeping = dim dashes.
- **Calm static status chrome**: removed pulsing attention halos, scanner sweeps, and pulsing dots. Status is
  expressed by static 4px agent/status rails (`render_activity_rail`), static chip dots, static header live
  dot, border color, and preview highlight.
- **Structure / sorting / responsive layout**: urgency lanes (Needs You / Working / Ready / Sleeping) or
  per-project lanes (`s`), deterministic board order shared by render and `visible_mission_session_ids()`,
  responsive grid (min card 260px, 1–4 columns), top bar split into title row / subtitle / controls / tiles
  so it no longer collides with right-side controls at narrow stage widths; Preview well truncated by card
  width with `…`; Peek overlay matches card language and occludes the board.
- **Filters & friendly labels**: Needs You / Working stat tiles are one-click filters; Ready / Sleeping tiles
  are informational summaries (no misleading click target). Runtime labels (`working`, `waiting`, `ready`,
  `dormant`) with output age, `Open →` / `Wake →` primary actions, `✓ Done` only on Attention.
- **Event-driven animation**: 5 Hz fleet pulse only when Mission Control is visible, window active, filter is
  not Waiting, and at least one visible session is Running; terminal pulse only with recent output and active
  window; Waiting Inbox / background / idle stay at 0 Hz (1 Hz clock only when ages or attention need it).
- **Review pass fixes** (subagent a8ef0655ccafc06c2, read-only): narrow-width overflow math (`stage_width`
  no min 320, `mission_card_width` floor 0), animation gating, light-theme contrast (`readable_agent_surface`,
  `preview_highlight`), project Starting summary, preview span gaps/nowrap, keyboard focus fallback when a
  filter hides the focused session, Broadcast selection dropping hidden/offline targets and focus fallback,
  `s` disabled while Waiting Inbox is open, Peek footer wrap / 232px well / occlude, stat tile wording.
- **Docs / demo**: README + README_CN updated to describe Bot avatars, calm indicators, tile semantics and
  event-driven 0 Hz wording; `--demo` mirrors card layout, avatar, highlight and truncation.

Verification: `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (125 passed,
0 failed, 1 ignored), `cargo build`; screenshots checked for demo (dark), isolated real app narrow + wide
(project sort via `s`), light theme (SwissPaper), Peek overlay.

Not changed in this slice: Feishu/IM push card formatting and mobile strategy (pending user decision).

## Addendum 4 — Minimal Feishu push cards (mobile strategy step 1)

Decision: user chose the recommended path — keep Feishu as a minimal alert + one-tap approval channel
(not a full mobile cockpit), deferring the optional private-network mobile web console.

- **Unified minimal push card** (`build_feishu_push_card` in `src/core/im_bot.rs`): used for every
  proactive Feishu Attention push (approval and turn-finished). Stock Card 2.0 only — no custom style
  tokens, containers, or collapsible trace. Header always carries project (title), agent / branch
  (subtitle) and status tag (orange `等待审批` or green `任务完成`); body is task context (title + short
  dir), at most 3 cleaned summary lines (each <= 92 chars), optional approval buttons, and a short
  footer hint.
- **Clean summary** (`feishu_push_summary`): strips CLI glyphs (`● ⏺ ✦ ◆ ❯ › >`), markdown noise,
  decorative rules, shortcut/selector chrome; approvals take the last lines before the prompt with
  numbered choice lines removed (buttons carry the choices); completed turns take the first lines of
  the final answer after `split_agent_thinking_and_answer` (thinking/tool trace is not pushed).
- **One-tap approval only** (`feishu_push_approval_buttons`): at most two buttons — primary action
  plus first negative/deny action (default `同意 / 拒绝`); `停止`, `任务`, `Esc` and extra choices are
  removed from the card and remain available by replying text or opening Breso. Finished-turn pushes
  have no buttons and footer `回复此消息即可继续该任务`.
- **Readable fallback** (`feishu_push_plain_fallback`): if the interactive card is rejected, plain
  text carries `title · status`, subtitle, context, summary and footer instead of the old verbose
  card dump. Message id -> session mapping is still remembered for quote replies.
- **Unchanged**: interactive chat bubbles, `/list` task cards, callback ACK/in-place updates, Telegram
  / Discord / Webhook push rendering, and existing ignored live smoke test.

Verification: new unit tests cover summary cleaning/limits, approval button selection, minimal card
structure and plain fallback; full `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`,
`cargo test`, `cargo build`. No live Feishu message was sent from this slice.

## Addendum 5 — Product-position correction: geek / minimal, not mascots or motion

User correction: referencing OpenBot asked for its *design philosophy* (personalized identity + friendly
interaction), not literal many mascot avatars; Breso is a focused geek desktop console, and "cool" means
geek / minimal / distinctive / small thoughtful touches — not vivid colors, flashing, or bouncing. The
first identity pass stayed too ornate and its Working lane reordered cards as output arrived.

- **Removed mascots and motion**: bot faces / headgear / equalizer mouth, colored top rail, 96px
  watermark, filled status pills, colored lane boxes, bright filled CTA and shadow are gone. Mission
  Control no longer runs a 5 Hz animation loop (`fleet_animating` removed from `workspace.rs`);
  only the focused terminal still pulses on new output.
- **Agent Sigil** (`render_agent_sigil`): a 36px hairline square holding the agent's geometric totem
  glyph with a softened brand hue; Attention adds a small amber corner tell + amber hairline border.
  Cards use a 2px desaturated agent stripe and an inline monospace agent tag (`render_agent_pill`
  without pill chrome). No mascot characters.
- **Calm status language**: `render_status_chip` is now a static monospace token (5px square dot +
  label) with no filled background/border; only Attention uses an accent color (amber). Lane headers
  (`render_section_header`) are a status square + monospace title + zero-padded count (`08`) + hairline
  rule + muted caption; lane wrappers have no colored boxes. Filter tabs are underline tabs; stat tiles
  are flat hairline cells (Needs You / Working clickable, Ready / Sleeping informational).
- **Card / interaction polish**: fixed title height (34px) and fixed preview height (116px) keep every
  card the same size; preview header `› LABEL` in monospace; newest line marked `▸` with a quieter
  highlight; primary `Open →` / hover-invert outlined button; Shell flat; Done amber outline; unified
  1px borders (no border-width change on focus/selection).
- **Stable ordering (no reflow churn)**: removed `compare_recent_output` and `compare_status_since_desc`.
  Working sorts Running before Starting then creation order; Ready / Sleeping keep creation order;
  Needs You keeps approvals-before-finished + oldest-waiting-first; project lanes keep urgency order
  with creation-order ties. Cards no longer reshuffle as output timestamps advance. Demo mirrors this
  and the new visual language.
- **Layout math**: lane padding removed, so section width is `stage_width - 32` (demo `viewport - 32`);
  preview column estimate adjusted to `card_w - 64`.
- **Docs**: README + README_CN updated to describe the agent sigil / static token language and stable
  order; previous Bot avatar wording removed.

Verification: `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
(128 passed, 0 failed, 1 ignored), `cargo build`; screenshots checked for `--demo` (Working, Needs You,
Ready states), real app Mission Control after relaunch (empty state; live sessions were stopped by the
relaunch), and unit tests updated for stable order independent of output/status-age timestamps.

## Addendum 6 — Text cleanup pass (pending design alignment)

User feedback: explanatory copy is noise; clean it up, and align on necessary vs unnecessary
design elements before further visual changes.

Removed from Mission Control / Waiting Inbox / Peek / `--demo`:
- Header subtitle, full keyboard-shortcut sentence, `GROUP` group label, fleet count summary
  (duplicated tiles).
- Status lane captions / sorting descriptions and demo subtitle + header counts.
- Stat tile sublabels (`all clear`, `streaming now`, `idle`, `standing by`, `dormant sessions`).
- Empty-state explanatory paragraphs (title + action buttons remain).
- Long preview empty labels (`Terminal ready — no output yet` / `Click to wake this session`) and
  Peek empty sentence → short `no output`; Peek footer shortcut sentence removed.

Kept pending alignment: status token + preview label + footer state wording (duplicate status
signal), primary button color restoration, status-change reflow behavior, icon-first controls, and
copy in other screens (welcome, right panel, settings/modals).

Verification: `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
(128 passed, 0 failed, 1 ignored), `cargo build`.

## Addendum 7 — Default project lanes & priority waiting queue (agreed)

User agreed to the fixed project-lane design and priority triage rule.

- `MissionSort::Project` is now the default (`workspace.rs`), with tabs ordered By project → By
  status. Project lanes follow the configured project order (unknown projects appended
  alphabetically); tasks inside each project sort by creation order (`created_at`, `id`) only.
  Status/output/age changes never move or reorder a card in the default view.
- Status lanes remain available via `s` / tab with their existing stable within-lane ordering.
- `MissionFilter::Waiting` and Waiting Inbox always render one priority Needs You lane (approval
  before finished turns, oldest waiting first), regardless of the selected grouping.
- Updated board tests: fixed project order despite urgent project; creation-order stability within
  project; unknown-project fallback; Waiting filter priority queue under Project grouping.
- Text cleanup from Addendum 6 completed (header description/shortcut line/group label/fleet
  summary/lane captions/tile sublabels/empty-state paragraphs removed).
- Note: `--demo` still showcases status lanes; `README`/`README_CN` updated for the new default.

## Addendum 8 — Official monochrome agent logos + notices

User approved using official agent logos with color accent. Implemented:
- `src/ui/icons.rs` `agent_logo()` renders inline monochrome SVG marks from `lobehub/lobe-icons`
  (MIT) via GPUI's native SVG element, tinted with the agent accent: Claude Code, Codex,
  Antigravity (agy), Gemini CLI, OpenCode. Aider, Shell, and custom agents keep the geometric
  `agent_totem` fallback.
- Used by Mission Control sigils, inline agent tags, Peek, demo, and sidebar `living_agent_glyph`.
- Added `THIRD_PARTY_NOTICES.md` with the lobe-icons MIT license and a trademarks /
  non-affiliation statement; README/README_CN updated.
- No new dependencies or network assets at runtime: SVG path data is embedded as static strings.

## Addendum 9 — Status consolidation, accent action buttons, demo project lanes

Follow-up polish after the user asked why primary button color was removed and to keep
consolidating duplicate status signals:
- Mission Control cards now carry one status token (static dot + label + state age) in the
  preview header; removed the duplicate `LIVE OUTPUT` / `WAITING ON YOU` / preview titles and
  the footer state label. Footer holds only actions.
- Primary card actions (`Open →`, `Wake →`), Peek `Enter`, and the active Broadcast selection
  button use the theme accent fill (`chrome.accent` on `chrome.accent_fg`) so the primary
  action is visually distinct from flat `Shell` / outlined secondary actions. Amber-outline
  `✓ Done` stays limited to Attention cards.
- `--demo` now groups by fixed project lanes in first-appearance order (billing-api,
  web-console, infra, docs) to match Mission Control's default Project grouping, with the same
  consolidated status header and accent `Open` button; official logos and calm chrome unchanged.
- README / README_CN demo descriptions updated. Verified by full test suite, clippy, and a
  live `--demo` screenshot capture; no Feishu live send or online verification performed.

## Addendum 10 — Remove IM bots, restore QR/PWA mobile remote (public tunnel), text cleanup

User decision: remove IM integration completely for now; mobile control returns to QR-scan PWA
over the public internet (needed when away from the computer, not LAN-only).
- Deleted `src/core/im_bot.rs`, `docs/IM_REMOTE_SETUP.md`, all IM models/config persistence,
  UI settings/guide panel, topbar IM pill, workspace IM action handling, and the now-unused
  `reqwest` / `tokio-tungstenite` dependencies (Cargo.lock updated).
- Restored from commit `c290627^`: `src/core/remote_control.rs`, `src/core/qr_code.rs`,
  `src/core/remote_pwa.html`, `src/ui/remote_modal.rs`, the `RemoteControlConfig` /
  `RemoteTransportKind` / `PairedMobileDevice` models, workspace remote start/stop/pairing
  actions and `handle_remote_action`, topbar smartphone remote pill, `Settings → Mobile Remote`
  channel selection UI, and the old release-note line. Re-added `subscribe_output_notifier`
  and `current_output_seq` to `SessionManager`; restored config_store to pre-IM behavior.
- Wording in README / README_CN / SECURITY and demo timeline updated to QR/PWA remote.
- Non-Mission-Control text cleanup: removed welcome marketing tagline and verbose empty-state
  sentences, trimmed right-drawer empty states, removed new-task worktree prose, broadcast
  explanation, SSH modal subtitle, sleep-prevention blurb; shortened about/iTerm/remote channel
  descriptions and removed QR scan caption + tunnel-start subtext. Setup/error/actionable
  messages retained.
- Verified: `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
  (126 passed, 0 failed), `cargo build`. Live Feishu push test was performed before removal
  (two messages delivered, IDs `om_x100b7d7a101a5888c2f0341f6d734ed`,
  `om_x100b7d7a1028b8b4dea691464c784f4`). No live QR tunnel/phone scan was performed yet.

## Addendum 11 — Pi built-in support; retire Aider preset

User asked whether Pi is supported and why Aider was shown as a prompt.
- Added built-in `pi` preset (`src/core/models.rs`): command `pi`, `--continue` resume,
  `--resume` picker, native Pi logo from pi.dev/earendil-works/pi (MIT, added to
  `THIRD_PARTY_NOTICES.md`), accent `#f09082`, install command from pi.dev. Uses
  `AgentHookKind::OscOnly` because Pi natively emits OSC 7501 working/blocked/done/error/idle in TUI.
- Folder-scoped resume: `resolve_pi_exact_session_in` in `src/core/pty_shell.rs` scans
  `~/.pi/agent/sessions/*/*.jsonl` (or `$PI_CODING_AGENT_DIR/sessions`) reading only the first
  `session` header line (`id`, `cwd`) and returns `--session <id>` only for the exact normalized
  cwd; otherwise launches fresh. Unit test covers folder matching and malformed headers.
- Removed the built-in Aider preset (legacy 2025 default with no resume/hook integration).
  `ensure_defaults` prunes an untouched built-in Aider entry while preserving user-customized ones;
  builtin popularity ranks now sync with the current preset list.
- Updated prompt allowlist (`pi`), new-task resume preview, agent badge color, README/README_CN.
- Verified with cargo fmt/test (128 passed) and clippy/build before restart.


## Addendum 12 — Expand deep adaptation to OpenCode, Antigravity (agy) and native OSC 7501 agents

User asked to widen the deep-adaptation tier explicitly including OpenCode and Antigravity (agy).
- Root cause found in installed CLIs: Pi (`pi-tui`), Antigravity CLI (`AGY_CLI_OSC7501`) and
  OpenCode (`opentui` session control) all query the terminal with `ESC ] 7501 ; ? ST` before
  emitting OSC 7501 program status. Breso only parsed reports, never answered the query, so those
  agents silently stayed on heuristic status.
- `src/core/pty_protocol.rs`: added `OSC7501_CAPABILITY_REPLY` (`states=idle,working,done,blocked,
  error:kinds=permission,question,auth`) and `extract_osc7501_queries` (chunk-safe, ignores
  `state=...` reports), with unit test for split chunks/reply format.
- `src/core/session_manager.rs`: PTY reader now answers OSC 7501 queries via `write_raw_pty` (no
  activity/input side effects). `DeterministicStatus::Idle` after a user-initiated Running turn now
  maps to `Attention(TurnFinished)`, because OpenCode reports `state=idle` when returning to the
  prompt without always emitting `done`; startup/replay/blocked→idle and shell cases stay Idle.
  Added regression test.
- Deep integration status after change: Claude Code & Codex use injected loopback hooks; Pi,
  Antigravity (agy) and OpenCode now get deterministic OSC 7501 status (working / blocked /
  done-or-idle) via the capability responder plus strict folder-scoped exact resume (Pi session
  header, agy conversation DB/metadata, OpenCode SQLite `session` table), all with official logos.
  Gemini CLI keeps folder-scoped resume (`--resume latest` under verified `.project_root`) and
  heuristic activity status; its installed bundle has no OSC 7501/9;4 emitter and hooks require
  mutating user/project settings, so no dotfile/config mutation was added.
- Verified: `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`,
  `cargo build` (see final totals). No live GUI run of each agent TUI was automated; protocol
  compatibility was verified from installed client source/bundles and unit tests.

## Addendum 13 — Add built-in Qwen Code, Cursor CLI, Cline CLI, Kilo Code, GitHub Copilot CLI, Amp

User requested built-in support for Qwen Code, Amp, Cursor, Cline, Kilo Code and GitHub Copilot.
Research and decisions (recorded before implementation):

- New built-in presets (after existing `pi`): `copilot` (rank 7, `copilot`, `--continue` /
  `--resume`), `cursor` (rank 8, `cursor-agent`, `--resume -1` / `--resume`), `qwen` (rank 9,
  `qwen`, `--continue` / `--resume`), `amp` (rank 10, `amp`, `threads continue` picker, no automatic resume), `cline`
  (rank 11, `cline`, exact `--id <session-id>` resume only), `kilo` (rank 12, `kilo`,
  exact `--session <id>` with `--continue` fallback). Shell stays rank 99. Existing built-in ranks are unchanged.
- Qwen Code (`@qwen-code/qwen-code` 0.15.6 installed): sessions are JSONL files under the Qwen
  runtime root `~/.qwen/projects/*/chats/*.jsonl` (respecting `QWEN_RUNTIME_DIR`), with a header
  record containing `sessionId` and `cwd`. Exact resolver matches normalized cwd strictly and
  launches `--resume <id>`; no history launches fresh. Installed bundle checks showed no
  OSC 7501/9;4 emitter and hooks load only from the user settings file, so Breso does not mutate
  user config; status falls back to process/OSC heuristics.
- Cursor CLI (`cursor-agent` 2026.04.17 installed): `--resume [chatId]`, `--resume -1` (latest
  local chat for cwd) and `--resume` picker verified from local help and bundle. Local chats are
  stored under the Cursor config dir `~/.cursor/chats/<md5(path.resolve(cwd))>/<chatId>/store.db`
  (`CURSOR_CONFIG_DIR` / `XDG_CONFIG_HOME` respected). Exact resolver hashes the absolute cwd,
  picks newest chat with a non-empty `store.db`, and launches `--resume <chatId>`; otherwise
  launches fresh. PickHistory uses `--resume`. No hook injection (user `~/.cursor/hooks.json`
  untouched); status falls back to process/OSC heuristics.
- Cline CLI (`cline` 3.0.77, installed and verified): interactive TUI flags `--id <session-id>`,
  `--data-dir`, `--config`, `--hooks-dir`; no `--continue` flag. Isolated `CLINE_DATA_DIR`
  verification confirmed the CLI creates `<data-dir>/db/sessions.db` with the expected
  `sessions` schema and `is_subagent` column. Sessions DB is
  `~/.cline/data/db/sessions.db` (env override precedence `CLINE_DB_DATA_DIR`, then
  `CLINE_DATA_DIR/db`, then `CLINE_DIR/data/db`) with `sessions(session_id, cwd, workspace_root,
  is_subagent, started_at, ...)`. Exact resolver queries read-only via `sqlite3` for non-subagent
  sessions ordered newest first, matches `cwd` strictly (using `workspace_root` only when
  `cwd` is empty so it can never cross-match a different folder), and launches `--id <id>`;
  no match launches fresh. `--hooks-dir` currently sets `CLINE_HOOKS_DIR` but the
  bundled core hook search paths do not read that variable, so Breso does not rely on hook
  injection; status falls back to process/OSC heuristics (any native OSC emitted is still parsed).
- Kilo Code (`@kilocode/cli` 7.9.0, installed and verified): `kilo --help` confirms
  `-c, --continue` and `-s, --session <id>`; `kilo db path` reports
  `~/.local/share/kilo/kilo.db`; the `session` table has `id`, `directory`, `parent_id`,
  `time_updated`, `time_archived`. Exact resolver queries read-only via `sqlite3` for
  non-archived, non-subagent sessions ordered newest first, matches `directory` strictly, and
  launches `--session <id>`; `--continue` remains the remote/fallback path. No hook/config
  mutation; status falls back to process/OSC heuristics.
- GitHub Copilot CLI (`@github/copilot` 1.0.128, installed and verified): captured `--help`
  confirms `--resume [<value>]` and `--continue`; `copilot sessions list --local --json` runs
  without login (empty result verified in isolated `COPILOT_HOME`). Official CLI reference documents
  `--resume[=SESSION-ID]` (picker when bare, exact ID/prefix/name when given) and `--continue`,
  which falls back from repository+branch to repository, cwd, then globally most recent session.
  Because that fallback can cross folders, Breso does not use `--continue` for automatic resume.
  Current session layout (`~/.copilot/session-state/<session-id>/`, `COPILOT_HOME` override) has
  `events.jsonl` plus `workspace.yaml` with a `cwd:` field; scaffold-only folders have no
  transcript. Exact resolver requires `events.jsonl` and a strictly matching `workspace.yaml`
  `cwd`, picking newest by transcript mtime, and launches `--resume=<session-id>`; otherwise
  launches fresh. PickHistory uses bare `--resume`. No global hooks/config mutation.
- Amp (`@ampcode/cli`, installed and verified): `amp threads continue` defaults to the
  interactive thread picker (`pick_args = ["threads", "continue"]`). `amp last` and
  `amp threads continue --last` continue the last thread in the current checkout, but the
  installed binary reports "No previously used thread found in this checkout" when none exists,
  so `resume_args` stays empty to avoid failing fresh launches in new folders. No hook/config
  mutation; status falls back to process/OSC heuristics.
- Logos: embed official monochrome marks from `lobehub/lobe-icons` (MIT) for Qwen, Cursor,
  Cline, Kilo Code, GitHub Copilot and Amp; update `THIRD_PARTY_NOTICES.md`.
- Launch logic: local `ContinueLast` and wake now consult `resolve_agent_folder_resume` even
  when a preset's `resume_args` is empty (required for Cline's exact `--id` resume); remote SSH
  continues to use configured `resume_args` only when non-empty.
- Verification: installed `@github/copilot@1.0.128`, `cline@3.0.77`,
  `@kilocode/cli@7.9.0`, `@ampcode/cli@0.0.1797580839-g1c632f` globally and verified
  `--version` / `--help` plus resume/session subcommands (`copilot --resume`, `cline --id`,
  `kilo --session` / `kilo db path`, `amp threads continue`); verified Cline creates
  `CLINE_DATA_DIR/db/sessions.db` with the expected schema in an isolated temp dir. Also ran
  `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
  (136 passed, 0 failed), `cargo build`. No authenticated live agent turn was run (would require
  accounts/login); GUI detection was verified after restarting Breso.

## Addendum 14 — Prevent passwords / API keys from becoming session titles

Reported issue: when a CLI prompts for a password or API key, the entered value could be captured by
the auto-title path and displayed/persisted as the task title.

Root cause:
- `PromptInputCapture` buffered every Enter-submitted user input line and fed it to
  `summarize_prompt_to_title`; there was no secret-value pattern filter, no natural-language shape
  requirement, and no check of the terminal's current prompt. A typed API key or password passed the
  character-ratio check and was truncated into a title, then persisted via `task_store`.
- Terminal OSC 0/2 titles passed only through `sanitize_auto_title`, which also had no secret filter.

Fix:
- Add `src/core/credential_guard.rs` with pure helpers:
  - `contains_secret_value`: detects common provider key prefixes, CLI/env assignment patterns
    (`--api-key`, `API_KEY=`, `password:`, etc.), Bearer tokens, JWT/opaque mixed tokens, and
    values with keyword-prefixed assignments.
  - `looks_like_sensitive_prompt`: detects terminal/auth prompt lines asking for password, API key,
  token, secret, passphrase, credentials, device/verification/authorization codes, and OAuth
  callback-URL instructions (English and common Chinese phrasings) without flagging ordinary prose
  like "Why does password reset fail?".
  - `looks_like_natural_prompt`: input-derived titles require multi-word text or CJK, so single-token
    passwords/keys cannot become titles even without a recognized prompt.
  - `is_sensitive_auto_title` combines the first two.
- `pty_protocol.rs`: `summarize_prompt_to_title` and `sanitize_auto_title` reject sensitive values /
  prompts; input titles also require natural prompt shape. `PromptInputCapture` supports suppressing
  the current input line until Enter/Ctrl+C so a TUI redraw cannot hide the auth label mid-entry.
- `session_manager.rs`: on every user input before auto-titling, inspect the visible terminal tail
  (`tail_plain_text(16)`) with `looks_like_sensitive_prompt`; if an auth/secret prompt is visible,
  suppress the current input line in `PromptInputCapture` and skip auto-title so the secret is
  neither used nor buffered, even if the prompt scrolls/redraws before Enter.
- `task_store.rs`: non-custom titles that look like escape garbage or credential leaks are repaired to
  the agent name on load; `update_task_title` and `upsert_task` reject/sanitize non-custom secret
  titles. Explicit user renames remain untouched.
- Tests cover secret/assignment/prompt detection, natural-language gating, OSC title rejection,
  redraw-safe line suppression, session-level secret input suppression, and task-store repair of
  leaked titles. Prompt fixtures include real labels extracted from installed CLIs: Cline's
  `API Key` / `Enter API key...` password form, Copilot device-code (`Enter code:`), GitHub token
  prompts, and Amp's pasted OAuth callback URL instruction.
- Verification: `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test` (144 passed, 0 failed), `cargo build`. No live CLI login/account flow was executed;
  regression tests cover secret/assignment/prompt detection, single-token password rejection,
  screen-level auth prompt suppression in `write_input`, OSC title rejection, and task-store
  repair of previously persisted leaked titles. Existing non-custom titles matching secret
  patterns are reset to the agent name when tasks are loaded; user-renamed custom titles are
  preserved.


## Addendum 15 — Batch 1 release-blocking fixes & decision alignment (2026-12-22)

Decisions confirmed by user after independent dual verification (internal subagent + Orca Claude Code):
- **`LaunchMode::PickHistory` permanently removed**, including orphaned `AgentPreset.pick_args` (serde ignores legacy keys on load).
- **Hybrid Waiting acknowledgement rule**: opening a `TurnFinished` / `Heuristic` session clears its Waiting badge, while `Approval` prompts and non-completed Team runs stay sticky until responded to or completed; card `✓ Done`, Peek `Dismiss`, `d`, and `dismiss_session_attention` enforce the same rule.

Batch 1 fixes applied:
- Remote security & WebSocket: workspace-root scoping for `GetSessionDiff`/`GetSessionFile` (local + SSH `is_safe_remote_rel_path` / `read_remote_file_preview_scoped`), cancel-safe buffered `try_parse_ws_frame`, `WriteError` propagation.
- Persistence safety: safe backup/restore Windows `atomic_rename_with_retry`, `NotFound` vs I/O error guards in `config_store`/`task_store`/`team.rs`, mutex + unique temp files + error logging, and `custom_title` overwrite guard in `task_store::update_task_title`.
- Team / IPC / Git: Workflow Manual installed-harness validation, IPC `--team <prefix>` canonicalization & ambiguous-prefix error, pending-question preservation on spawn and Workflow retry, Workflow `stage_member(current_stage)` answer fallback, merge conflict toast preserving `Conflicting files:`, `normalize_swarm_role("docker")` fix, exact-before-synonym `reset_team_draft_inputs`, `git_commit_selected --only`, `-c core.quotepath=false`, and safe `git_discard_paths`.
- UX safety: OS-aware Welcome Bento shortcuts (`⌘P`/`⌘T` on macOS, `Ctrl+Shift+...` elsewhere) and `ConfirmRemoveProject` modal before deleting a project's tasks/SSH secret.
