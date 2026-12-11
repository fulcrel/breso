import test from "node:test";
import assert from "node:assert/strict";
import { ImeRecoveryTracker } from "../src/imeRecovery.ts";
import {
  filterProjectEntries,
  moveProjectByStep,
  partitionProjectTasks,
  reorderProjectsList,
} from "../src/sidebarLayout.ts";
import { findBufferMatches, type LineLike } from "../src/terminalSearch.ts";
import { serializeTerminalSnapshot } from "../src/terminalSnapshot.ts";
import {
  formatProxyModeLabel,
  formatRelativeCwd,
  formatStatusTooltip,
  getActiveSystemProxyAddr,
  parseProxyModeKey,
  proxyModeKey,
} from "../src/types.ts";

interface MockCell {
  ch: string;
  width: number;
  fgMode?: "default" | "palette" | "rgb";
  fg?: number;
  bgMode?: "default" | "palette" | "rgb";
  bg?: number;
  bold?: boolean;
  strikethrough?: boolean;
}

function makeLine(chars: Array<{ ch: string; width?: number }>, isWrapped = false): LineLike & { isWrapped: boolean } {
  const cells: MockCell[] = [];
  for (const item of chars) {
    const w = item.width ?? 1;
    cells.push({ ch: item.ch, width: w });
    if (w === 2) {
      cells.push({ ch: "", width: 0 });
    }
  }
  return {
    isWrapped,
    length: cells.length,
    getCell(x: number) {
      const c = cells[x];
      if (!c) return undefined;
      return {
        getWidth: () => c.width,
        getChars: () => c.ch,
        isFgDefault: () => (c.fgMode ?? "default") === "default",
        isFgRGB: () => c.fgMode === "rgb",
        isFgPalette: () => c.fgMode === "palette",
        getFgColor: () => c.fg ?? 0,
        isBgDefault: () => (c.bgMode ?? "default") === "default",
        isBgRGB: () => c.bgMode === "rgb",
        isBgPalette: () => c.bgMode === "palette",
        getBgColor: () => c.bg ?? 0,
        isBold: () => Boolean(c.bold),
        isDim: () => false,
        isItalic: () => false,
        isUnderline: () => false,
        isInverse: () => false,
        isInvisible: () => false,
        isStrikethrough: () => Boolean(c.strikethrough),
      };
    },
  };
}

function fromAscii(str: string, isWrapped = false) {
  return makeLine([...str].map((ch) => ({ ch, width: 1 })), isWrapped);
}

test("findBufferMatches maps CJK wide chars to exact xterm cell columns", () => {
  // "中文" occupies cols 0..3 (4 cells), " " is col 4, "breso" starts at col 5 with cellLength 5
  const line = makeLine([
    { ch: "中", width: 2 },
    { ch: "文", width: 2 },
    { ch: " ", width: 1 },
    { ch: "b", width: 1 },
    { ch: "r", width: 1 },
    { ch: "e", width: 1 },
    { ch: "s", width: 1 },
    { ch: "o", width: 1 },
  ]);
  const matches = findBufferMatches(1, () => line, "breso");
  assert.equal(matches.length, 1);
  assert.deepEqual(matches[0], { line: 0, col: 5, cellLength: 5 });

  // Searching the CJK token itself spans 4 terminal cells starting at col 0
  const cjk = findBufferMatches(1, () => line, "中文");
  assert.deepEqual(cjk, [{ line: 0, col: 0, cellLength: 4 }]);
});

test("findBufferMatches scans bottom-up so maxMatches captures newest output", () => {
  const lines = Array.from({ length: 10 }, (_, i) => fromAscii(`hit line ${i}`));
  const matches = findBufferMatches(lines.length, (y) => lines[y], "hit", 3);
  assert.equal(matches.length, 3);
  assert.deepEqual(
    matches.map((m) => m.line),
    [7, 8, 9]
  );
});

test("serializeTerminalSnapshot merges soft-wrapped lines and filters only Breso banners", () => {
  const lines = [
    fromAscii("\u200BStarting Claude Code..."),
    fromAscii("Starting dev server..."),
    fromAscii("hello "),
    fromAscii("wrapped-world", true),
    fromAscii("─── Session restored ───"),
    fromAscii("─── Session restored ───"),
    fromAscii("ready > "),
  ];
  const fakeTerm = {
    buffer: {
      active: {
        length: lines.length,
        getNullCell: () => undefined,
        getLine: (y: number) => lines[y],
      },
    },
  };

  const snap = serializeTerminalSnapshot(fakeTerm as never, 100);
  assert.ok(!snap.includes("Starting Claude Code"), "Should strip Breso sentinel banner");
  assert.ok(snap.includes("Starting dev server..."), "Must preserve real user/agent output");
  assert.ok(snap.includes("hello wrapped-world\r\n"), "Must merge soft-wrapped lines");
  assert.equal(
    snap.split("─── Session restored ───").length - 1,
    1,
    "Should deduplicate consecutive restore dividers"
  );
});

test("proxy helpers respect enabled flags and roundtrip mode keys", () => {
  assert.equal(
    getActiveSystemProxyAddr({
      http_enabled: false,
      http_url: "http://127.0.0.1:7897",
      https_enabled: false,
      https_url: "http://127.0.0.1:7897",
      socks_enabled: false,
      socks_url: null,
      exceptions: [],
    }),
    null
  );
  assert.equal(
    getActiveSystemProxyAddr({
      http_enabled: false,
      http_url: null,
      https_enabled: true,
      https_url: "http://127.0.0.1:7897",
      socks_enabled: false,
      socks_url: null,
      exceptions: [],
    }),
    "http://127.0.0.1:7897"
  );

  const custom = { type: "custom" as const, profile_id: "prof-1" };
  assert.deepEqual(parseProxyModeKey(proxyModeKey(custom)), custom);
  assert.equal(
    formatProxyModeLabel(custom, [
      { id: "prof-1", name: "Clash JP", upstream_url: "http://127.0.0.1:7897", no_proxy_extra: [] },
    ]),
    "Clash JP"
  );
  assert.equal(formatRelativeCwd("/repo/packages/api", "/repo"), "packages/api");
  assert.equal(formatRelativeCwd("/repo", "/repo"), null);
  assert.equal(formatStatusTooltip("attention"), "Needs your attention");
});

function makeMockSession(
  id: string,
  projectId: string,
  status: "running" | "attention" | "idle" | "stopped" = "idle",
  title = `Task ${id}`
) {
  return {
    id,
    project_id: projectId,
    agent_id: "claude",
    agent_name: "Claude Code",
    title,
    custom_title: false,
    cwd: `/repo/${projectId}`,
    git_branch: "main",
    runtime: "builtin_pty" as const,
    status,
    is_live: status === "running" || status === "attention" || status === "idle",
    proxy_mode: { type: "inherit_shell" as const },
    local_proxy_port: null,
    router_wired: false,
    created_at: 1700000000,
  };
}

test("partitionProjectTasks keeps active/selected + top 3 idle tasks and folds trailing idle tasks", () => {
  const sessions = [
    makeMockSession("s1", "p1", "idle"),
    makeMockSession("s2", "p1", "idle"),
    makeMockSession("s3", "p1", "running"),
    makeMockSession("s4", "p1", "idle"),
    makeMockSession("s5", "p1", "stopped"),
    makeMockSession("s6", "p1", "attention"),
    makeMockSession("s7", "p1", "idle"),
  ];

  const { visible, hidden } = partitionProjectTasks(sessions, "s7", false, false);
  // Visible: s1, s2, s4 (first 3 idle), s3 (running), s6 (attention), s7 (active selection)
  assert.deepEqual(
    visible.map((s) => s.id),
    ["s1", "s2", "s3", "s4", "s6", "s7"]
  );
  // Hidden: s5 (4th idle/stopped, not selected)
  assert.deepEqual(
    hidden.map((s) => s.id),
    ["s5"]
  );

  // Expanded or filtering shows everything
  assert.equal(partitionProjectTasks(sessions, null, true, false).hidden.length, 0);
  assert.equal(partitionProjectTasks(sessions, null, false, true).hidden.length, 0);
});

test("reorderProjectsList supports manual ordering and moving projects across groups", () => {
  const projects = [
    { id: "p1", name: "a", path: "/a", created_at: 1, collapsed: false, group_id: null },
    { id: "p2", name: "b", path: "/b", created_at: 2, collapsed: false, group_id: null },
    { id: "p3", name: "c", path: "/c", created_at: 3, collapsed: false, group_id: "g1" },
  ];

  const movedToGroup = reorderProjectsList(projects, "p1", "g1", {
    projectId: "p3",
    position: "before",
  });
  assert.deepEqual(
    movedToGroup.map((p) => `${p.id}:${p.group_id ?? "-"}`),
    ["p2:-", "p1:g1", "p3:g1"]
  );

  const movedBackTop = reorderProjectsList(movedToGroup, "p3", null, {
    projectId: "p2",
    position: "before",
  });
  assert.deepEqual(
    movedBackTop.map((p) => `${p.id}:${p.group_id ?? "-"}`),
    ["p3:-", "p2:-", "p1:g1"]
  );

  // Pinning / stepping within bucket
  const steppedDown = moveProjectByStep(movedBackTop, "p3", "down");
  assert.deepEqual(
    steppedDown.map((p) => p.id),
    ["p2", "p3", "p1"]
  );
  const pinnedDrag = reorderProjectsList(steppedDown, "p1", null, undefined, true);
  assert.equal(pinnedDrag[0].id, "p1");
  assert.equal(pinnedDrag[0].pinned, true);
  assert.equal(pinnedDrag[0].group_id, null);
});

test("filterProjectEntries filters by query across names/tasks and supports activeOnly", () => {
  const projects = [
    { id: "p1", name: "api-gateway", path: "/code/api-gateway", created_at: 1 },
    { id: "p2", name: "legacy-cli", path: "/code/legacy-cli", created_at: 2, group_id: "g-old" },
  ];
  const sessions = [
    makeMockSession("s1", "p1", "running", "Fix OAuth"),
    makeMockSession("s2", "p1", "idle", "Update README"),
    makeMockSession("s3", "p2", "stopped", "Migrate lint"),
  ];

  const activeOnly = filterProjectEntries(projects, sessions, { p1: "feat/oauth" }, "", true);
  assert.equal(activeOnly.length, 1);
  assert.deepEqual(
    activeOnly[0].sessions.map((s) => s.id),
    ["s1"]
  );

  const byTaskQuery = filterProjectEntries(projects, sessions, {}, "migrate", false);
  assert.equal(byTaskQuery.length, 1);
  assert.equal(byTaskQuery[0].project.id, "p2");
});

test("ImeRecoveryTracker recovers dropped macOS IME punctuation without duplicating xterm emits", () => {
  const tracker = new ImeRecoveryTracker();

  // Case 1: xterm drops first Chinese comma `，`
  const s1 = tracker.beginKeystroke();
  assert.equal(tracker.shouldRecover(s1.strokeId, s1.baselineSeq, "，"), true);
  // Same keystroke firing both input + compositionend must never double-send
  assert.equal(tracker.shouldRecover(s1.strokeId, s1.baselineSeq, "，"), false);

  // Case 2: Rapid second comma `，` also dropped by xterm must STILL recover
  const s2 = tracker.beginKeystroke();
  assert.equal(tracker.shouldRecover(s2.strokeId, s2.baselineSeq, "，"), true);

  // Case 3: Normal Chinese composition where xterm emits `你好` must NOT duplicate
  const s3 = tracker.beginKeystroke();
  tracker.recordXtermEmit("你好");
  assert.equal(tracker.shouldRecover(s3.strokeId, s3.baselineSeq, "你好"), false);
});
