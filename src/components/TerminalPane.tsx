import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { ArrowDown, ChevronDown, ChevronUp, Search, X } from "lucide-react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import "@xterm/xterm/css/xterm.css";
import {
  openExternalUrl,
  resizeSession,
  saveSessionSnapshot,
  writeSessionInput,
} from "../api";
import { ImeRecoveryTracker } from "../imeRecovery";
import { serializeTerminalSnapshot } from "../terminalSnapshot";
import { findBufferMatches, type SearchMatch } from "../terminalSearch";
import { getTerminalTheme } from "../themes";

export interface TerminalPaneHandle {
  write: (bytes: Uint8Array) => void;
  reset: () => void;
  flushSnapshot: () => void;
  scrollToBottom: () => void;
  fitAndResize: (forceResize?: boolean) => void;
  openSearch: () => void;
  getCellMetrics: () => { width: number; height: number } | null;
}

interface TerminalPaneProps {
  sessionId: string;
  active: boolean;
  isLive: boolean;
  themeId: string;
  fontSize: number;
  resumingOverlayVisible?: boolean;
  registerPane: (sessionId: string, handle: TerminalPaneHandle) => () => void;
  onWakeInput?: (data: string) => void;
}

function isBlockingFocusActive(): boolean {
  if (document.querySelector(".modal-backdrop")) return true;
  const activeEl = document.activeElement as HTMLElement | null;
  if (!activeEl) return false;
  if (activeEl.classList.contains("xterm-helper-textarea")) return false;
  return (
    activeEl.tagName === "INPUT" ||
    activeEl.tagName === "TEXTAREA" ||
    activeEl.tagName === "SELECT" ||
    activeEl.isContentEditable
  );
}

export function TerminalPane({
  sessionId,
  active,
  isLive,
  themeId,
  fontSize,
  resumingOverlayVisible = false,
  registerPane,
  onWakeInput,
}: TerminalPaneProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const lastSizeRef = useRef<{ cols: number; rows: number }>({
    cols: 0,
    rows: 0,
  });
  const initialThemeRef = useRef(themeId);
  const initialFontSizeRef = useRef(fontSize);
  const activeRef = useRef(active);
  const isLiveRef = useRef(isLive);
  const onWakeInputRef = useRef(onWakeInput);
  const lastSavedSnapRef = useRef<string>("");
  const dirtySnapRef = useRef<boolean>(false);
  const syncFitRef = useRef<((forceRepaint?: boolean, forceResize?: boolean) => void) | null>(
    null
  );
  const activeTheme = getTerminalTheme(themeId);

  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [matches, setMatches] = useState<SearchMatch[]>([]);
  const [matchIdx, setMatchIdx] = useState(0);
  const [scrolledUp, setScrolledUp] = useState(false);
  const [hoveredLink, setHoveredLink] = useState<{
    uri: string;
    x: number;
    y: number;
  } | null>(null);

  useEffect(() => {
    activeRef.current = active;
  }, [active]);

  useEffect(() => {
    onWakeInputRef.current = onWakeInput;
  }, [onWakeInput]);

  const highlightMatch = useCallback((m: SearchMatch | undefined) => {
    const term = termRef.current;
    if (!term) return;
    if (!m) {
      term.clearSelection();
      return;
    }
    const targetTop = Math.max(0, m.line - Math.floor(term.rows / 3));
    term.scrollToLine(targetTop);
    term.select(m.col, m.line, m.cellLength);
  }, []);

  const runSearch = useCallback(
    (query: string) => {
      const term = termRef.current;
      const trimmed = query.trim();
      if (!term || !trimmed) {
        setMatches([]);
        setMatchIdx(0);
        term?.clearSelection();
        return;
      }
      const buf = term.buffer.active;
      const found = findBufferMatches(
        buf.length,
        (y) => buf.getLine(y),
        trimmed,
        500
      );
      setMatches(found);
      if (found.length > 0) {
        const latestIdx = found.length - 1;
        setMatchIdx(latestIdx);
        highlightMatch(found[latestIdx]);
      } else {
        setMatchIdx(0);
        term.clearSelection();
      }
    },
    [highlightMatch]
  );

  const stepSearch = useCallback(
    (delta: number) => {
      if (matches.length === 0) return;
      const next = (matchIdx + delta + matches.length) % matches.length;
      setMatchIdx(next);
      highlightMatch(matches[next]);
    },
    [matches, matchIdx, highlightMatch]
  );

  const closeSearch = useCallback(() => {
    setSearchOpen(false);
    setSearchQuery("");
    setMatches([]);
    setMatchIdx(0);
    termRef.current?.clearSelection();
    termRef.current?.focus();
  }, []);

  useEffect(() => {
    if (searchOpen) {
      const id = requestAnimationFrame(() => searchInputRef.current?.select());
      return () => cancelAnimationFrame(id);
    }
  }, [searchOpen]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    // Estimate initial cols/rows from container so xterm opens close to target geometry
    // (minimizing DomRenderer's 80-col default letter-spacing drift before first fit).
    const approxCharW = initialFontSizeRef.current * 0.6;
    const approxLineH = initialFontSizeRef.current * 1.15;
    const initCols =
      container.clientWidth > 100
        ? Math.max(20, Math.floor((container.clientWidth - 10) / approxCharW))
        : 110;
    const initRows =
      container.clientHeight > 100
        ? Math.max(10, Math.floor(container.clientHeight / approxLineH))
        : 32;

    const handleOpenLink = (event: MouseEvent, uri: string) => {
      if (event.metaKey) {
        setHoveredLink(null);
        void openExternalUrl(uri);
      }
    };
    const handleLinkHover = (event: MouseEvent, uri: string) => {
      const x = Math.min(event.clientX + 12, window.innerWidth - 340);
      const y = Math.max(12, event.clientY - 34);
      setHoveredLink({ uri, x: Math.max(12, x), y });
    };
    const handleLinkLeave = () => {
      setHoveredLink(null);
    };

    // Use xterm's DOM renderer with authentic macOS `ui-monospace` (SF Mono) metrics:
    // avoids WKWebView WebGL context loss on background/sleep while eliminating
    // proportional fallback font drift in OffscreenCanvas vs DOM WidthCache.
    const term = new Terminal({
      cols: initCols,
      rows: initRows,
      cursorBlink: isLiveRef.current,
      cursorStyle: "bar",
      fontFamily: "ui-monospace, Menlo, Monaco, monospace",
      fontSize: initialFontSizeRef.current,
      lineHeight: 1.15,
      letterSpacing: 0,
      scrollback: 6000,
      macOptionIsMeta: true,
      macOptionClickForcesSelection: true,
      allowProposedApi: true,
      // Custom OSC 8 hyperlink handler: bypasses xterm's default window.confirm() popup,
      // enforces Cmd+Click, and delegates to Rust open_external_url (HTTP/HTTPS-only).
      linkHandler: {
        activate: handleOpenLink,
        hover: handleLinkHover,
        leave: handleLinkLeave,
        allowNonHttpProtocols: false,
      },
      theme: getTerminalTheme(initialThemeRef.current).theme,
    });

    const fitAddon = new FitAddon();
    // Require Cmd+Click to open links so plain click-to-focus or drag-selection never opens URLs
    const webLinks = new WebLinksAddon(handleOpenLink, {
      hover: handleLinkHover,
      leave: handleLinkLeave,
    });
    const unicode11 = new Unicode11Addon();

    term.loadAddon(fitAddon);
    term.loadAddon(webLinks);
    term.loadAddon(unicode11);
    term.unicode.activeVersion = "11";

    term.open(container);

    // Track scroll position on BOTH buffer scrolls AND direct mouse-wheel/trackpad viewport scrolls
    const updateScrollIndicator = () => {
      const buf = term.buffer.active;
      const isUp = buf.type === "normal" && buf.baseY - buf.viewportY > 2;
      setScrolledUp(isUp);
    };
    const scrollDisposable = term.onScroll(updateScrollIndicator);
    const viewportEl = container.querySelector(".xterm-viewport") as HTMLElement | null;
    viewportEl?.addEventListener("scroll", updateScrollIndicator, { passive: true });

    term.attachCustomKeyEventHandler((ev) => {
      // Never interfere with CJK / dead-key IME composition
      if (ev.isComposing || ev.keyCode === 229) {
        return true;
      }

      // Shift+Enter inserts a soft newline in coding agents (agy, Claude Code, Codex)
      if (
        ev.shiftKey &&
        !ev.metaKey &&
        !ev.ctrlKey &&
        !ev.altKey &&
        ev.key === "Enter"
      ) {
        ev.preventDefault();
        if (ev.type === "keydown" && isLiveRef.current) {
          term.scrollToBottom();
          void writeSessionInput(sessionId, "\x1b\r");
        }
        return false;
      }

      if (ev.metaKey && !ev.ctrlKey && !ev.altKey) {
        const k = ev.key.toLowerCase();

        // Cmd+C: copy selection when text is selected; only clear selection if clipboard write succeeds
        if (k === "c" && term.hasSelection()) {
          ev.preventDefault();
          if (ev.type === "keydown") {
            const selected = term.getSelection();
            if (selected && navigator.clipboard?.writeText) {
              void navigator.clipboard.writeText(selected).then(
                () => term.clearSelection(),
                () => {
                  // Keep selection intact if clipboard permission failed
                }
              );
            }
          }
          return false;
        }

        // Cmd+A: select all terminal buffer text instead of empty helper textarea
        if (k === "a") {
          ev.preventDefault();
          if (ev.type === "keydown") {
            term.selectAll();
          }
          return false;
        }

        // Cmd+F: open built-in terminal search bar
        if (k === "f") {
          ev.preventDefault();
          if (ev.type === "keydown") {
            setSearchOpen(true);
            requestAnimationFrame(() => searchInputRef.current?.select());
          }
          return false;
        }

        // Cmd+K: clear scrollback & visible screen cleanly
        if (k === "k") {
          ev.preventDefault();
          if (ev.type === "keydown") {
            term.clear();
            if (isLiveRef.current) {
              void writeSessionInput(sessionId, "\x0c");
            }
            setScrolledUp(false);
          }
          return false;
        }

        // iTerm2-style macOS line editing shortcuts
        if (ev.key === "Backspace" && isLiveRef.current) {
          ev.preventDefault();
          if (ev.type === "keydown") {
            term.scrollToBottom();
            void writeSessionInput(sessionId, "\x15");
          }
          return false;
        }
        if (ev.key === "ArrowLeft" && isLiveRef.current) {
          ev.preventDefault();
          if (ev.type === "keydown") {
            term.scrollToBottom();
            void writeSessionInput(sessionId, "\x01");
          }
          return false;
        }
        if (ev.key === "ArrowRight" && isLiveRef.current) {
          ev.preventDefault();
          if (ev.type === "keydown") {
            term.scrollToBottom();
            void writeSessionInput(sessionId, "\x05");
          }
          return false;
        }

        // Let global Breso shortcuts bubble up to App.tsx cleanly
        if (
          k === "p" ||
          k === "w" ||
          k === "t" ||
          k === "," ||
          k === "[" ||
          k === "]" ||
          k === "=" ||
          k === "+" ||
          k === "-" ||
          k === "0" ||
          k === "b" ||
          (k >= "1" && k <= "9")
        ) {
          return false;
        }
      }
      return true;
    });

    termRef.current = term;
    fitRef.current = fitAddon;

    const flushSnapshot = () => {
      if (!isLiveRef.current || !dirtySnapRef.current) return;
      try {
        const snap = serializeTerminalSnapshot(term, 180);
        dirtySnapRef.current = false;
        if (snap && snap !== lastSavedSnapRef.current) {
          lastSavedSnapRef.current = snap;
          void saveSessionSnapshot(sessionId, snap);
        }
      } catch {
        // ignore transient serialization errors
      }
    };

    const getCellMetrics = (): { width: number; height: number } | null => {
      const screen = container.querySelector(".xterm-screen") as HTMLElement | null;
      if (!screen || term.cols <= 0 || term.rows <= 0) return null;
      const rect = screen.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return null;
      return {
        width: rect.width / term.cols,
        height: rect.height / term.rows,
      };
    };

    const syncFit = (forceRepaint = false, forceResize = false) => {
      if (!container.offsetWidth || !container.offsetHeight) return;
      try {
        const proposed = fitAddon.proposeDimensions();
        if (!proposed || proposed.cols < 2 || proposed.rows < 2) {
          return;
        }
        const prevCols = term.cols;
        fitAddon.fit();
        const cols = term.cols;
        const rows = term.rows;
        // Work around xterm 5.5 DomRenderer.handleResize() not refreshing _setDefaultSpacing()
        // when cols changes from its initial value: nudge letterSpacing if cols shifted.
        if (cols !== prevCols) {
          const cur = term.options.letterSpacing ?? 0;
          term.options.letterSpacing = cur + 0.001;
          term.options.letterSpacing = cur;
        }
        if (
          isLiveRef.current &&
          cols > 0 &&
          rows > 0 &&
          (forceResize ||
            cols !== lastSizeRef.current.cols ||
            rows !== lastSizeRef.current.rows)
        ) {
          lastSizeRef.current = { cols, rows };
          void resizeSession(sessionId, cols, rows);
        }
        if (forceRepaint && rows > 0) {
          term.refresh(0, rows - 1);
        }
        updateScrollIndicator();
      } catch {
        // Ignore transient layout states
      }
    };
    syncFitRef.current = syncFit;

    // Fit synchronously BEFORE registerPane flushes any early buffered PTY bytes into xterm
    syncFit(false, true);

    const dispatchTerminalInput = (data: string) => {
      if (isLiveRef.current) {
        void writeSessionInput(sessionId, data);
      } else if (data && !data.startsWith("\x1b")) {
        // Ignore control bytes like Ctrl+C / Backspace when stopped/exited; allow Enter or printable text
        const code = data.charCodeAt(0);
        if (data === "\r" || (code >= 0x20 && code !== 0x7f)) {
          onWakeInputRef.current?.(data);
        }
      }
    };

    const imeTracker = new ImeRecoveryTracker();
    const imeTimers = new Set<number>();
    let currentStroke = { strokeId: 0, baselineSeq: 0 };
    let isTextareaComposing = false;
    let compStroke = { strokeId: 0, baselineSeq: 0 };
    let lastKeydownAt = 0;

    const dataDisposable = term.onData((data) => {
      imeTracker.recordXtermEmit(data);
      dispatchTerminalInput(data);
    });

    const helperTextarea = term.textarea;
    const onTextareaKeydown = () => {
      lastKeydownAt = performance.now();
      currentStroke = imeTracker.beginKeystroke();
    };
    const onTextareaCompStart = () => {
      isTextareaComposing = true;
      compStroke =
        performance.now() - lastKeydownAt < 80
          ? currentStroke
          : imeTracker.beginKeystroke();
    };
    const onTextareaCompEnd = (ev: CompositionEvent) => {
      isTextareaComposing = false;
      const committed = ev.data ?? "";
      const stroke = compStroke;
      const capturedAt = performance.now();
      const tid = window.setTimeout(() => {
        imeTimers.delete(tid);
        if (
          committed &&
          !isTextareaComposing &&
          imeTracker.shouldRecover(stroke.strokeId, stroke.baselineSeq, committed)
        ) {
          term.scrollToBottom();
          dispatchTerminalInput(committed);
        }
        // Keep helper textarea clean after idle composition end so stale text
        // never breaks xterm's next diff check on WKWebView.
        if (
          helperTextarea &&
          !isTextareaComposing &&
          helperTextarea.value.length > 0 &&
          lastKeydownAt <= capturedAt
        ) {
          helperTextarea.value = "";
        }
      }, 28);
      imeTimers.add(tid);
    };
    const onTextareaInput = (ev: Event) => {
      const ie = ev as InputEvent;
      if (
        ie.inputType !== "insertText" ||
        ie.isComposing ||
        isTextareaComposing ||
        !ie.data
      ) {
        return;
      }
      const text = ie.data;
      const stroke =
        performance.now() - lastKeydownAt < 120
          ? currentStroke
          : imeTracker.beginKeystroke();
      const capturedAt = performance.now();
      const tid = window.setTimeout(() => {
        imeTimers.delete(tid);
        if (
          !isTextareaComposing &&
          imeTracker.shouldRecover(stroke.strokeId, stroke.baselineSeq, text)
        ) {
          term.scrollToBottom();
          dispatchTerminalInput(text);
          if (
            helperTextarea &&
            !isTextareaComposing &&
            lastKeydownAt <= capturedAt &&
            helperTextarea.value.endsWith(text)
          ) {
            helperTextarea.value = "";
          }
        }
      }, 24);
      imeTimers.add(tid);
    };

    helperTextarea?.addEventListener("keydown", onTextareaKeydown, true);
    helperTextarea?.addEventListener("compositionstart", onTextareaCompStart);
    helperTextarea?.addEventListener("compositionend", onTextareaCompEnd);
    helperTextarea?.addEventListener("input", onTextareaInput);

    const unregister = registerPane(sessionId, {
      write: (bytes) => {
        dirtySnapRef.current = true;
        term.write(bytes, updateScrollIndicator);
      },
      reset: () => {
        term.reset();
        setScrolledUp(false);
        dirtySnapRef.current = false;
        lastSavedSnapRef.current = "";
        lastSizeRef.current = { cols: 0, rows: 0 };
      },
      flushSnapshot,
      scrollToBottom: () => {
        term.scrollToBottom();
        setScrolledUp(false);
      },
      fitAndResize: (forceResize = true) => {
        syncFit(true, forceResize);
      },
      openSearch: () => {
        setSearchOpen(true);
        requestAnimationFrame(() => searchInputRef.current?.select());
      },
      getCellMetrics,
    });

    let resizeTimer: number | undefined;
    let rafId: number | undefined;
    let fontReadyCancelled = false;

    const observer = new ResizeObserver(() => {
      window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(() => {
        if (rafId) cancelAnimationFrame(rafId);
        rafId = requestAnimationFrame(() => syncFit(false, false));
      }, 40);
    });
    observer.observe(container);

    // Re-measure & refit once web/system fonts settle
    if (document.fonts?.ready) {
      void document.fonts.ready.then(() => {
        if (!fontReadyCancelled) {
          syncFit(true, false);
        }
      });
    }

    // Re-measure & refit when dragging window across displays with different DPI (1x <-> 2x Retina)
    let dprQuery: MediaQueryList | null = null;
    const attachDprWatcher = () => {
      dprQuery?.removeEventListener("change", handleDprChange);
      if (typeof window.matchMedia === "function") {
        dprQuery = window.matchMedia(
          `(resolution: ${window.devicePixelRatio || 1}dppx)`
        );
        dprQuery.addEventListener("change", handleDprChange);
      }
    };
    const handleDprChange = () => {
      attachDprWatcher();
      if (rafId) cancelAnimationFrame(rafId);
      rafId = requestAnimationFrame(() => syncFit(true, false));
    };
    attachDprWatcher();

    // Repaint cleanly whenever the macOS window wakes from background / sleep / unminimize
    const handleWakeRepaint = () => {
      if (document.visibilityState === "hidden") {
        flushSnapshot();
        return;
      }
      if (!activeRef.current) return;
      if (rafId) cancelAnimationFrame(rafId);
      rafId = requestAnimationFrame(() => {
        syncFit(true, false);
        if (isLiveRef.current && !isBlockingFocusActive()) {
          term.focus();
        }
      });
    };

    window.addEventListener("focus", handleWakeRepaint);
    window.addEventListener("pageshow", handleWakeRepaint);
    document.addEventListener("visibilitychange", handleWakeRepaint);

    // Periodically persist a clean serialized screen snapshot only when output changed
    const snapInterval = window.setInterval(flushSnapshot, 4000);

    // Final post-layout settle fit
    rafId = requestAnimationFrame(() => {
      syncFit(true, false);
      if (activeRef.current && !isBlockingFocusActive()) {
        term.focus();
      }
    });

    return () => {
      fontReadyCancelled = true;
      flushSnapshot();
      if (rafId) cancelAnimationFrame(rafId);
      window.clearInterval(snapInterval);
      window.clearTimeout(resizeTimer);
      for (const tid of imeTimers) {
        window.clearTimeout(tid);
      }
      imeTimers.clear();
      helperTextarea?.removeEventListener("keydown", onTextareaKeydown, true);
      helperTextarea?.removeEventListener("compositionstart", onTextareaCompStart);
      helperTextarea?.removeEventListener("compositionend", onTextareaCompEnd);
      helperTextarea?.removeEventListener("input", onTextareaInput);
      dprQuery?.removeEventListener("change", handleDprChange);
      window.removeEventListener("focus", handleWakeRepaint);
      window.removeEventListener("pageshow", handleWakeRepaint);
      document.removeEventListener("visibilitychange", handleWakeRepaint);
      viewportEl?.removeEventListener("scroll", updateScrollIndicator);
      unregister();
      observer.disconnect();
      scrollDisposable.dispose();
      dataDisposable.dispose();
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
      syncFitRef.current = null;
    };
  }, [sessionId, registerPane]);

  // Refit, repaint, and focus when switching to this pane; flush snapshot when leaving it
  useEffect(() => {
    const term = termRef.current;

    if (!active) {
      if (term && isLiveRef.current && dirtySnapRef.current) {
        try {
          const snap = serializeTerminalSnapshot(term, 180);
          dirtySnapRef.current = false;
          if (snap && snap !== lastSavedSnapRef.current) {
            lastSavedSnapRef.current = snap;
            void saveSessionSnapshot(sessionId, snap);
          }
        } catch {
          // ignore
        }
      }
      return;
    }

    const timer = requestAnimationFrame(() => {
      syncFitRef.current?.(true, false);
      if (!isBlockingFocusActive()) {
        termRef.current?.focus();
      }
    });
    return () => cancelAnimationFrame(timer);
  }, [active, sessionId]);

  // Sync cursor state and PTY dimensions when a restored/exited session resumes live
  useEffect(() => {
    const prevLive = isLiveRef.current;
    isLiveRef.current = isLive;
    const term = termRef.current;
    if (term) {
      term.options.cursorBlink = isLive;
    }
    if (!prevLive && isLive) {
      const timer = requestAnimationFrame(() => {
        syncFitRef.current?.(true, true);
        if (activeRef.current && !isBlockingFocusActive()) {
          termRef.current?.focus();
        }
      });
      return () => cancelAnimationFrame(timer);
    }
  }, [isLive, sessionId]);

  // Live-update terminal palette whenever user switches theme in Settings
  useEffect(() => {
    const term = termRef.current;
    if (term) {
      term.options.theme = getTerminalTheme(themeId).theme;
      if (term.rows > 0) {
        term.refresh(0, term.rows - 1);
      }
    }
  }, [themeId]);

  // Live-update terminal font size on Cmd+= / Cmd+- / Cmd+0 zoom
  useEffect(() => {
    const term = termRef.current;
    if (!term || term.options.fontSize === fontSize) return;
    term.options.fontSize = fontSize;
    const timer = requestAnimationFrame(() => {
      syncFitRef.current?.(true, true);
    });
    return () => cancelAnimationFrame(timer);
  }, [fontSize, sessionId]);

  const paneStyle = {
    backgroundColor: activeTheme.theme.background,
    "--term-bg": activeTheme.theme.background ?? "#1e2127",
    "--term-fg": activeTheme.theme.foreground ?? "#abb2bf",
  } as CSSProperties;

  return (
    <div
      className={`terminal-pane ${active ? "pane-active" : "pane-hidden"}`}
      aria-hidden={!active}
      style={paneStyle}
    >
      {searchOpen && active && (
        <div
          className="terminal-search-bar"
          onClick={(e) => e.stopPropagation()}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              closeSearch();
            }
          }}
        >
          <Search size={13} className="muted-icon" />
          <input
            ref={searchInputRef}
            type="text"
            placeholder="Find in terminal..."
            value={searchQuery}
            onChange={(e) => {
              setSearchQuery(e.target.value);
              runSearch(e.target.value);
            }}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                closeSearch();
              } else if (e.key === "Enter") {
                e.preventDefault();
                stepSearch(e.shiftKey ? -1 : 1);
              }
            }}
          />
          <span className="search-count">
            {searchQuery.trim()
              ? matches.length > 0
                ? `${matchIdx + 1}/${matches.length}`
                : "0/0"
              : ""}
          </span>
          <button
            className="icon-btn"
            title="Previous match (⇧↵)"
            disabled={matches.length === 0}
            onClick={() => stepSearch(-1)}
          >
            <ChevronUp size={13} />
          </button>
          <button
            className="icon-btn"
            title="Next match (↵)"
            disabled={matches.length === 0}
            onClick={() => stepSearch(1)}
          >
            <ChevronDown size={13} />
          </button>
          <button className="icon-btn" title="Close (Esc)" onClick={closeSearch}>
            <X size={13} />
          </button>
        </div>
      )}

      <div ref={containerRef} className="terminal-host" />

      {hoveredLink && active && (
        <div
          className="terminal-link-tooltip"
          style={{ left: hoveredLink.x, top: hoveredLink.y }}
        >
          <span className="link-tooltip-kbd">⌘+Click</span>
          <span className="link-tooltip-uri">{hoveredLink.uri}</span>
        </div>
      )}

      {scrolledUp && active && (
        <button
          className={`scroll-bottom-chip ${resumingOverlayVisible ? "offset-above-pill" : ""}`}
          title="Jump to latest output"
          onClick={() => {
            termRef.current?.scrollToBottom();
            setScrolledUp(false);
            termRef.current?.focus();
          }}
        >
          <ArrowDown size={12} />
          <span>Latest</span>
        </button>
      )}
    </div>
  );
}
