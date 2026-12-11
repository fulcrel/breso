import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Loader2, Play, RotateCcw } from "lucide-react";
import {
  addProject,
  clearSessionAttention,
  closeSession,
  createSession,
  getBootstrap,
  getProjectBranch,
  getSessionSnapshot,
  moveTaskToProject,
  onEnvUpdated,
  onPtyOutput,
  onSessionMeta,
  onSessionStatus,
  onSessionTitle,
  openInExternalTerminal,
  refreshEnvironment,
  removeProject,
  renameSession,
  reorderTasks,
  resumeSession,
  saveSidebarLayout,
  switchSessionProxy,
  syncLiveSessionView,
  writeSessionInput,
} from "./api";
import { EmptyStage } from "./components/EmptyStage";
import { InstallAgentModal } from "./components/InstallAgentModal";
import { ProxyModal } from "./components/ProxyModal";
import { QuickSwitcher } from "./components/QuickSwitcher";
import { Sidebar, type DropTargetState } from "./components/Sidebar";
import {
  AgentPickerPopover,
  ConfirmDialogModal,
  ProjectContextMenu,
  RemoveProjectPopover,
  TaskContextMenu,
  type ConfirmDialogState,
} from "./components/TaskOverlays";
import {
  TerminalPane,
  type TerminalPaneHandle,
} from "./components/TerminalPane";
import { Topbar } from "./components/Topbar";
import {
  isActiveTaskStatus,
  moveProjectByStep,
  reorderProjectsList,
} from "./sidebarLayout";
import type {
  AgentPreset,
  AppConfig,
  DetectedEnvironment,
  ExternalTerminalKind,
  LaunchMode,
  Project,
  ProjectGroup,
  SessionInfo,
  SidebarDensity,
} from "./types";
import {
  formatProxyModeLabel,
  formatTerminalLabel,
  parseProxyModeKey,
} from "./types";

function decodeBase64ToBytes(b64: string): Uint8Array {
  const binary = atob(b64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

export function App() {
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [env, setEnv] = useState<DetectedEnvironment | null>(null);
  const [sessions, setSessions] = useState<SessionInfo[]>([]);
  const [gitBranches, setGitBranches] = useState<Record<string, string>>({});
  const [activeSessionId, setActiveSessionId] = useState<string | null>(null);
  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(
    null
  );
  const [mountedSessionIds, setMountedSessionIds] = useState<
    Record<string, boolean>
  >({});
  const [openMenuAnchor, setOpenMenuAnchor] = useState<{
    projectId: string;
    top: number;
    left: number;
  } | null>(null);
  const [draftTaskTitle, setDraftTaskTitle] = useState("");
  const [launchMode, setLaunchMode] = useState<LaunchMode>("continue_last");
  const [editingSessionId, setEditingSessionId] = useState<string | null>(null);
  const [editingTitle, setEditingTitle] = useState("");
  const [installModalAgent, setInstallModalAgent] =
    useState<AgentPreset | null>(null);
  const [installTargetProjectId, setInstallTargetProjectId] = useState<
    string | null
  >(null);
  const [showSettingsModal, setShowSettingsModal] = useState(false);
  const [showQuickSwitcher, setShowQuickSwitcher] = useState(false);
  const [resumingIds, setResumingIds] = useState<Record<string, boolean>>({});
  const [pendingProxyRestartIds, setPendingProxyRestartIds] = useState<
    Record<string, boolean>
  >({});
  const [draggingSessionId, setDraggingSessionId] = useState<string | null>(
    null
  );
  const [draggingProjectId, setDraggingProjectId] = useState<string | null>(
    null
  );
  const [dropTarget, setDropTarget] = useState<DropTargetState>(null);
  const [contextMenu, setContextMenu] = useState<{
    sessionId: string;
    x: number;
    y: number;
  } | null>(null);
  const [projectContextMenu, setProjectContextMenu] = useState<{
    projectId: string;
    x: number;
    y: number;
  } | null>(null);
  const [confirmRemoveAnchor, setConfirmRemoveAnchor] = useState<{
    projectId: string;
    top: number;
    left: number;
  } | null>(null);
  const [confirmDialog, setConfirmDialog] =
    useState<ConfirmDialogState | null>(null);
  const [openTerminalMenu, setOpenTerminalMenu] = useState(false);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [sidebarWidth, setSidebarWidth] = useState<number>(() => {
    try {
      const saved = Number(window.localStorage.getItem("breso.sidebarWidth"));
      if (saved >= 200 && saved <= 400) return saved;
    } catch {
      // ignore
    }
    return 252;
  });
  const [fontSize, setFontSize] = useState<number>(() => {
    try {
      const saved = Number(window.localStorage.getItem("breso.fontSize"));
      if (saved >= 10 && saved <= 22) return saved;
    } catch {
      // ignore
    }
    return 13;
  });
  const [toast, setToast] = useState<{
    message: string;
    actionLabel?: string;
    onAction?: () => void;
  } | null>(null);

  const panesRef = useRef<Map<string, TerminalPaneHandle>>(new Map());
  const pendingBuffersRef = useRef<Map<string, Uint8Array[]>>(new Map());
  const loadedSnapshotsRef = useRef<Set<string>>(new Set());
  const autoResumedRef = useRef<Set<string>>(new Set());
  const continuedPairRef = useRef<Set<string>>(new Set());
  const resetOnFirstOutputRef = useRef<Set<string>>(new Set());
  const dividerOnFirstOutputRef = useRef<Set<string>>(new Set());
  const receivedLiveOutputRef = useRef<Set<string>>(new Set());
  const pendingInputRef = useRef<Map<string, string>>(new Map());
  const resumingSetRef = useRef<Set<string>>(new Set());
  const activeSessionRef = useRef<string | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const modalOpenRef = useRef<boolean>(false);

  useEffect(() => {
    modalOpenRef.current =
      showSettingsModal ||
      showQuickSwitcher ||
      Boolean(installModalAgent) ||
      Boolean(confirmDialog);
  }, [showSettingsModal, showQuickSwitcher, installModalAgent, confirmDialog]);

  useEffect(() => {
    try {
      window.localStorage.setItem("breso.sidebarWidth", String(sidebarWidth));
    } catch {
      // ignore
    }
  }, [sidebarWidth]);

  useEffect(() => {
    try {
      window.localStorage.setItem("breso.fontSize", String(fontSize));
    } catch {
      // ignore
    }
  }, [fontSize]);

  useEffect(() => {
    activeSessionRef.current = activeSessionId;
  }, [activeSessionId]);

  const showToast = useCallback(
    (
      message: string,
      action?: { label: string; onClick: () => void }
    ) => {
      setToast({
        message,
        actionLabel: action?.label,
        onAction: action?.onClick,
      });
    },
    []
  );

  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), 4200);
    return () => clearTimeout(t);
  }, [toast]);

  // Bootstrap config, detected environment, and existing sessions
  useEffect(() => {
    void (async () => {
      try {
        const data = await getBootstrap();
        setConfig(data.config);
        setEnv(data.env);
        setSessions(data.sessions);
        setGitBranches(data.git_branches);
        if (data.sessions.length > 0) {
          setActiveSessionId(data.sessions[0].id);
          setSelectedProjectId(data.sessions[0].project_id);
        } else if (data.config.projects.length > 0) {
          setSelectedProjectId(data.config.projects[0].id);
        }
      } catch (err) {
        showToast(`Failed to initialize Breso: ${String(err)}`);
      }
    })();
  }, [showToast]);

  // Subscribe to PTY output, status, title, metadata, and background system-proxy updates
  useEffect(() => {
    let unlistenOut: (() => void) | undefined;
    let unlistenStatus: (() => void) | undefined;
    let unlistenTitle: (() => void) | undefined;
    let unlistenMeta: (() => void) | undefined;
    let unlistenEnv: (() => void) | undefined;

    void onPtyOutput(({ session_id, data_b64 }) => {
      const bytes = decodeBase64ToBytes(data_b64);
      receivedLiveOutputRef.current.add(session_id);
      const pane = panesRef.current.get(session_id);

      if (resetOnFirstOutputRef.current.delete(session_id)) {
        pane?.reset();
        pendingBuffersRef.current.delete(session_id);
      } else if (dividerOnFirstOutputRef.current.delete(session_id)) {
        const divider = new TextEncoder().encode(
          "\r\n\x1b[2m─── Session restored ───\x1b[0m\r\n"
        );
        if (pane) {
          pane.write(divider);
        } else {
          const queue = pendingBuffersRef.current.get(session_id) ?? [];
          queue.push(divider);
          pendingBuffersRef.current.set(session_id, queue);
        }
      }

      if (resumingSetRef.current.has(session_id)) {
        resumingSetRef.current.delete(session_id);
        setResumingIds((prev) => {
          if (!prev[session_id]) return prev;
          const next = { ...prev };
          delete next[session_id];
          return next;
        });
      }

      if (pane) {
        pane.write(bytes);
      } else {
        const queue = pendingBuffersRef.current.get(session_id) ?? [];
        queue.push(bytes);
        pendingBuffersRef.current.set(session_id, queue);
      }
    }).then((fn) => {
      unlistenOut = fn;
    });

    void onSessionStatus(({ session_id, status }) => {
      if (status === "attention" && activeSessionRef.current === session_id) {
        void clearSessionAttention(session_id);
      }
      setSessions((prev) =>
        prev.map((s) => {
          if (s.id !== session_id) return s;
          const nextStatus =
            status === "attention" && activeSessionRef.current === session_id
              ? "idle"
              : status;
          return {
            ...s,
            status: nextStatus,
            is_live: status === "exited" ? false : s.is_live,
          };
        })
      );
    }).then((fn) => {
      unlistenStatus = fn;
    });

    void onSessionTitle(({ session_id, title }) => {
      setSessions((prev) =>
        prev.map((s) => (s.id === session_id ? { ...s, title } : s))
      );
    }).then((fn) => {
      unlistenTitle = fn;
    });

    void onSessionMeta(
      ({ session_id, cwd, git_branch, agent_id, agent_name, title }) => {
        setSessions((prev) =>
          prev.map((s) =>
            s.id === session_id
              ? { ...s, cwd, git_branch, agent_id, agent_name, title }
              : s
          )
        );
      }
    ).then((fn) => {
      unlistenMeta = fn;
    });

    void onEnvUpdated((freshEnv) => {
      setEnv(freshEnv);
    }).then((fn) => {
      unlistenEnv = fn;
    });

    return () => {
      unlistenOut?.();
      unlistenStatus?.();
      unlistenTitle?.();
      unlistenMeta?.();
      unlistenEnv?.();
    };
  }, []);

  const registerPane = useCallback(
    (sessionId: string, handle: TerminalPaneHandle) => {
      panesRef.current.set(sessionId, handle);
      const pending = pendingBuffersRef.current.get(sessionId);
      if (pending && pending.length > 0) {
        for (const chunk of pending) {
          handle.write(chunk);
        }
        pendingBuffersRef.current.delete(sessionId);
      }
      return () => {
        panesRef.current.delete(sessionId);
      };
    },
    []
  );

  // Flush clean snapshots for all live panes right before page/window unloads
  useEffect(() => {
    const flushAll = () => {
      panesRef.current.forEach((pane) => pane.flushSnapshot());
    };
    window.addEventListener("beforeunload", flushAll);
    window.addEventListener("pagehide", flushAll);
    return () => {
      window.removeEventListener("beforeunload", flushAll);
      window.removeEventListener("pagehide", flushAll);
    };
  }, []);

  const shortcutCtxRef = useRef<{
    closeActive: () => void;
    openNewTask: () => void;
    selectByIndex: (idx: number) => void;
    stepSession: (delta: number) => void;
  }>({
    closeActive: () => {},
    openNewTask: () => {},
    selectByIndex: () => {},
    stepSession: () => {},
  });

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && confirmDialog) {
        e.preventDefault();
        setConfirmDialog(null);
        return;
      }
      if (!e.metaKey || e.ctrlKey || e.altKey) return;
      const k = e.key.toLowerCase();

      if (modalOpenRef.current) {
        if (k === "p" && showQuickSwitcher) {
          e.preventDefault();
          setShowQuickSwitcher(false);
        } else if (k === "," && showSettingsModal) {
          e.preventDefault();
          setShowSettingsModal(false);
        }
        return;
      }

      if (k === "p") {
        e.preventDefault();
        setShowQuickSwitcher(true);
      } else if (k === "f" && activeSessionRef.current) {
        e.preventDefault();
        panesRef.current.get(activeSessionRef.current)?.openSearch();
      } else if (k === "b") {
        e.preventDefault();
        setSidebarCollapsed((v) => !v);
      } else if (k === "w" && activeSessionRef.current) {
        e.preventDefault();
        shortcutCtxRef.current.closeActive();
      } else if (k === "t") {
        e.preventDefault();
        shortcutCtxRef.current.openNewTask();
      } else if (k === ",") {
        e.preventDefault();
        setShowSettingsModal(true);
      } else if (k === "[") {
        e.preventDefault();
        shortcutCtxRef.current.stepSession(-1);
      } else if (k === "]") {
        e.preventDefault();
        shortcutCtxRef.current.stepSession(1);
      } else if (k === "=" || k === "+") {
        e.preventDefault();
        setFontSize((sz) => {
          const next = Math.min(22, sz + 1);
          showToast(`Font size: ${next}px`);
          return next;
        });
      } else if (k === "-") {
        e.preventDefault();
        setFontSize((sz) => {
          const next = Math.max(10, sz - 1);
          showToast(`Font size: ${next}px`);
          return next;
        });
      } else if (k === "0") {
        e.preventDefault();
        setFontSize(13);
        showToast("Font size reset (13px)");
      } else if (k >= "1" && k <= "9") {
        const el = e.target as HTMLElement | null;
        const isXtermInput = el?.classList.contains("xterm-helper-textarea");
        if (
          el &&
          !isXtermInput &&
          (el.tagName === "INPUT" ||
            el.tagName === "TEXTAREA" ||
            el.tagName === "SELECT")
        ) {
          return;
        }
        e.preventDefault();
        shortcutCtxRef.current.selectByIndex(Number(k) - 1);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [showToast, confirmDialog, showQuickSwitcher, showSettingsModal]);

  // Close popovers & context menus on outside click / Escape
  useEffect(() => {
    if (
      !openMenuAnchor &&
      !contextMenu &&
      !projectContextMenu &&
      !openTerminalMenu &&
      !confirmRemoveAnchor
    ) {
      return;
    }
    const onClick = () => {
      setOpenMenuAnchor(null);
      setDraftTaskTitle("");
      setContextMenu(null);
      setProjectContextMenu(null);
      setOpenTerminalMenu(false);
      setConfirmRemoveAnchor(null);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOpenMenuAnchor(null);
        setDraftTaskTitle("");
        setContextMenu(null);
        setProjectContextMenu(null);
        setOpenTerminalMenu(false);
        setConfirmRemoveAnchor(null);
      }
    };
    window.addEventListener("click", onClick);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("click", onClick);
      window.removeEventListener("keydown", onKey);
    };
  }, [
    openMenuAnchor,
    contextMenu,
    projectContextMenu,
    openTerminalMenu,
    confirmRemoveAnchor,
  ]);

  // Mark active session as mounted so lazy TerminalPane stays warm once visited
  useEffect(() => {
    if (!activeSessionId) return;
    setMountedSessionIds((prev) =>
      prev[activeSessionId] ? prev : { ...prev, [activeSessionId]: true }
    );
  }, [activeSessionId]);

  const activeSession = useMemo(
    () => sessions.find((s) => s.id === activeSessionId) ?? null,
    [sessions, activeSessionId]
  );

  const resumeSessionHandlerRef = useRef<
    (
      sessionId: string,
      continueConversation: boolean,
      opts?: { seamless?: boolean; initialInput?: string }
    ) => void
  >(() => {});

  // Seamless desktop-like restore when selecting saved (stopped) or reloaded live sessions
  useEffect(() => {
    if (!activeSession || !config) return;
    const sid = activeSession.id;

    if (
      activeSession.is_live &&
      activeSession.status !== "stopped" &&
      activeSession.status !== "exited" &&
      !receivedLiveOutputRef.current.has(sid) &&
      !loadedSnapshotsRef.current.has(sid)
    ) {
      loadedSnapshotsRef.current.add(sid);
      void syncLiveSessionView(sid).then((b64) => {
        if (!b64 || receivedLiveOutputRef.current.has(sid)) return;
        const bytes = decodeBase64ToBytes(b64);
        const pane = panesRef.current.get(sid);
        if (pane) {
          pane.write(bytes);
          pane.scrollToBottom();
        } else {
          const queue = pendingBuffersRef.current.get(sid) ?? [];
          queue.push(bytes);
          pendingBuffersRef.current.set(sid, queue);
        }
      });
      return;
    }

    if (activeSession.status !== "stopped") return;

    if (!loadedSnapshotsRef.current.has(sid)) {
      loadedSnapshotsRef.current.add(sid);
      void getSessionSnapshot(sid).then((b64) => {
        if (receivedLiveOutputRef.current.has(sid)) return;
        const bytes = b64
          ? decodeBase64ToBytes(b64)
          : new TextEncoder().encode(
              `\x1b[2m\u200BResuming ${activeSession.agent_name}...\x1b[0m\r\n`
            );
        const pane = panesRef.current.get(sid);
        if (pane) {
          pane.write(bytes);
          pane.scrollToBottom();
        } else {
          const queue = pendingBuffersRef.current.get(sid) ?? [];
          queue.push(bytes);
          pendingBuffersRef.current.set(sid, queue);
        }
      });
    }

    if (!autoResumedRef.current.has(sid)) {
      autoResumedRef.current.add(sid);
      const preset = config.agents.find((a) => a.id === activeSession.agent_id);
      const supportsContinue = (preset?.resume_args?.length ?? 0) > 0;
      const pairKey = `${activeSession.project_id}:${activeSession.agent_id}`;
      if (supportsContinue && continuedPairRef.current.has(pairKey)) {
        showToast(
          `Another tab already resumed ${activeSession.agent_name} in this project. Viewing saved history.`,
          {
            label: "Start Fresh",
            onClick: () => {
              resumingSetRef.current.delete(sid);
              void handleResumeSession(sid, false, { seamless: false });
            },
          }
        );
        return;
      }
      if (supportsContinue) {
        continuedPairRef.current.add(pairKey);
      }
      resumeSessionHandlerRef.current(sid, supportsContinue, { seamless: true });
    }
  }, [activeSession, config, showToast]);

  const activeProject: Project | null = useMemo(() => {
    if (!config) return null;
    const pid = activeSession?.project_id ?? selectedProjectId;
    return config.projects.find((p) => p.id === pid) ?? null;
  }, [config, activeSession, selectedProjectId]);

  useEffect(() => {
    if (!activeProject) return;
    void getProjectBranch(activeProject.path).then((branch) => {
      if (branch) {
        setGitBranches((prev) =>
          prev[activeProject.id] === branch
            ? prev
            : { ...prev, [activeProject.id]: branch }
        );
      }
    });
  }, [activeProject, activeSessionId]);

  const availableAgentsMap = useMemo(() => {
    const map = new Map<string, { available: boolean; path?: string | null }>();
    if (!env) return map;
    for (const a of env.detected_agents) {
      map.set(a.id, { available: a.available, path: a.resolved_path });
    }
    return map;
  }, [env]);

  const { installedAgents, missingAgents } = useMemo(() => {
    if (!config)
      return {
        installedAgents: [] as AgentPreset[],
        missingAgents: [] as AgentPreset[],
      };
    const sorted = [...config.agents].sort(
      (a, b) => (a.popularity_rank ?? 100) - (b.popularity_rank ?? 100)
    );
    const installed: AgentPreset[] = [];
    const missing: AgentPreset[] = [];
    for (const agent of sorted) {
      const info = availableAgentsMap.get(agent.id);
      if (!info || info.available) {
        installed.push(agent);
      } else {
        missing.push(agent);
      }
    }
    return { installedAgents: installed, missingAgents: missing };
  }, [config, availableAgentsMap]);

  const measureStageGeometry = () => {
    let cols = 110;
    let rows = 32;
    const stage = stageRef.current;
    if (stage && stage.clientWidth > 100 && stage.clientHeight > 100) {
      let cellW = fontSize * 0.6;
      let cellH = fontSize * 1.15;
      for (const pane of panesRef.current.values()) {
        const m = pane.getCellMetrics();
        if (m && m.width > 3 && m.height > 6) {
          cellW = m.width;
          cellH = m.height;
          break;
        }
      }
      const resumeBar = stage.querySelector(".resume-bar") as HTMLElement | null;
      const barH = resumeBar ? resumeBar.offsetHeight : 0;
      const availW = Math.max(200, stage.clientWidth - 24);
      const availH = Math.max(120, stage.clientHeight - 12 - barH);
      cols = Math.max(40, Math.floor(availW / cellW));
      rows = Math.max(12, Math.floor(availH / cellH));
    }
    return { cols, rows };
  };

  const handleAddProject = async () => {
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Add Project Folder",
      });
      if (!selected || Array.isArray(selected)) return;
      const project = await addProject(selected);
      setConfig((prev) => {
        if (!prev) return prev;
        if (prev.projects.some((p) => p.id === project.id)) return prev;
        return { ...prev, projects: [...prev.projects, project] };
      });
      setSelectedProjectId(project.id);
      setActiveSessionId(null);
      setLaunchMode("continue_last");
      const branch = await getProjectBranch(project.path);
      if (branch) {
        setGitBranches((prev) => ({ ...prev, [project.id]: branch }));
      }
    } catch (err) {
      showToast(`Failed to add project: ${String(err)}`);
    }
  };

  const handleRemoveProject = async (projectId: string) => {
    try {
      await removeProject(projectId);
      setConfig((prev) =>
        prev
          ? {
              ...prev,
              projects: prev.projects.filter((p) => p.id !== projectId),
            }
          : prev
      );
      setSessions((prev) => {
        const removed = prev.filter((s) => s.project_id === projectId);
        for (const r of removed) {
          pendingBuffersRef.current.delete(r.id);
          loadedSnapshotsRef.current.delete(r.id);
        }
        const remaining = prev.filter((s) => s.project_id !== projectId);
        if (activeSession?.project_id === projectId) {
          setActiveSessionId(
            remaining.length > 0 ? remaining[remaining.length - 1].id : null
          );
        }
        return remaining;
      });
      if (selectedProjectId === projectId) {
        setSelectedProjectId(null);
      }
    } catch (err) {
      showToast(`Failed to remove project: ${String(err)}`);
    }
  };

  const handleCreateSession = async (
    projectId: string,
    agentId: string,
    opts?: {
      title?: string;
      initialCommand?: string;
      launchMode?: LaunchMode;
    }
  ) => {
    setOpenMenuAnchor(null);
    const customTitle = opts?.title ?? draftTaskTitle.trim();
    setDraftTaskTitle("");

    const { cols, rows } = measureStageGeometry();
    try {
      const info = await createSession({
        projectId,
        agentId,
        title: customTitle || undefined,
        initialCommand: opts?.initialCommand,
        launchMode: opts?.launchMode,
        cols,
        rows,
      });
      setSessions((prev) => [...prev, info]);
      setActiveSessionId(info.id);
      setSelectedProjectId(projectId);
      handleExpandProjectIfCollapsed(projectId);
    } catch (err) {
      showToast(`Failed to start task: ${String(err)}`);
    }
  };

  const handlePickAgent = (
    projectId: string,
    agent: AgentPreset,
    modeOverride?: LaunchMode
  ) => {
    const info = availableAgentsMap.get(agent.id);
    if (info && !info.available) {
      setOpenMenuAnchor(null);
      setDraftTaskTitle("");
      setInstallTargetProjectId(projectId);
      setInstallModalAgent(agent);
      return;
    }
    const effectiveMode =
      modeOverride ?? (agent.resume_args.length > 0 ? launchMode : "fresh");
    void handleCreateSession(projectId, agent.id, {
      launchMode: effectiveMode,
    });
  };

  const handleStartRename = (sess: SessionInfo) => {
    setEditingSessionId(sess.id);
    setEditingTitle(sess.title);
  };

  const handleCommitRename = async (sessionId: string) => {
    const next = editingTitle.trim();
    setEditingSessionId(null);
    if (!next) return;
    try {
      const updated = await renameSession(sessionId, next);
      setSessions((prev) =>
        prev.map((s) => (s.id === updated.id ? updated : s))
      );
    } catch (err) {
      showToast(`Rename failed: ${String(err)}`);
    }
  };

  const handleSelectSession = (sessionId: string) => {
    setActiveSessionId(sessionId);
    const sess = sessions.find((s) => s.id === sessionId);
    if (sess) {
      setSelectedProjectId(sess.project_id);
      if (sess.status === "attention") {
        void clearSessionAttention(sessionId);
      }
    }
  };

  const handleCloseSession = async (sessionId: string) => {
    try {
      await closeSession(sessionId);
      pendingBuffersRef.current.delete(sessionId);
      loadedSnapshotsRef.current.delete(sessionId);
      setMountedSessionIds((prev) => {
        if (!prev[sessionId]) return prev;
        const next = { ...prev };
        delete next[sessionId];
        return next;
      });
      autoResumedRef.current.delete(sessionId);
      resetOnFirstOutputRef.current.delete(sessionId);
      dividerOnFirstOutputRef.current.delete(sessionId);
      receivedLiveOutputRef.current.delete(sessionId);
      pendingInputRef.current.delete(sessionId);
      resumingSetRef.current.delete(sessionId);
      setPendingProxyRestartIds((prev) => {
        if (!prev[sessionId]) return prev;
        const next = { ...prev };
        delete next[sessionId];
        return next;
      });
      setSessions((prev) => {
        const remaining = prev.filter((s) => s.id !== sessionId);
        if (activeSessionRef.current === sessionId) {
          setActiveSessionId(
            remaining.length > 0 ? remaining[remaining.length - 1].id : null
          );
        }
        return remaining;
      });
    } catch (err) {
      showToast(`Failed to close task: ${String(err)}`);
    }
  };

  const orderedSessions = useMemo(() => {
    if (!config) return sessions;
    const list: SessionInfo[] = [];
    for (const p of config.projects) {
      for (const s of sessions) {
        if (s.project_id === p.id) list.push(s);
      }
    }
    return list;
  }, [config, sessions]);

  const requestCloseSession = (sessionId: string) => {
    const target = sessions.find((s) => s.id === sessionId);
    if (target && target.is_live && target.status === "running") {
      setConfirmDialog({
        title: `Close running task "${target.title}"?`,
        description: `${target.agent_name} is currently working in this terminal. Closing will terminate its process and remove the task.`,
        confirmLabel: "Close Task",
        onConfirm: () => {
          setConfirmDialog(null);
          void handleCloseSession(sessionId);
        },
      });
      return;
    }
    void handleCloseSession(sessionId);
  };

  const openNewTaskMenuForProject = (
    projectId: string,
    anchorRect?: DOMRect | null
  ) => {
    setConfirmRemoveAnchor(null);
    setContextMenu(null);
    setDraftTaskTitle("");
    const hasTasksInProject = sessions.some((s) => s.project_id === projectId);
    setLaunchMode(hasTasksInProject ? "fresh" : "continue_last");
    handleExpandProjectIfCollapsed(projectId);
    const top = anchorRect
      ? Math.min(anchorRect.bottom + 6, Math.max(48, window.innerHeight - 360))
      : 92;
    const left = anchorRect
      ? Math.min(anchorRect.left, Math.max(12, window.innerWidth - 260))
      : Math.min(sidebarWidth - 20, window.innerWidth - 260);
    setOpenMenuAnchor((cur) =>
      cur?.projectId === projectId ? null : { projectId, top, left }
    );
  };

  shortcutCtxRef.current = {
    closeActive: () => {
      if (activeSessionRef.current) {
        requestCloseSession(activeSessionRef.current);
      }
    },
    openNewTask: () => {
      const pid = activeProject?.id ?? config?.projects[0]?.id ?? null;
      if (pid) {
        openNewTaskMenuForProject(pid, null);
      } else {
        void handleAddProject();
      }
    },
    selectByIndex: (idx: number) => {
      const target = orderedSessions[idx];
      if (target) handleSelectSession(target.id);
    },
    stepSession: (delta: number) => {
      if (orderedSessions.length === 0) return;
      const curIdx = orderedSessions.findIndex((s) => s.id === activeSessionId);
      const nextIdx =
        curIdx < 0
          ? 0
          : (curIdx + delta + orderedSessions.length) % orderedSessions.length;
      handleSelectSession(orderedSessions[nextIdx].id);
    },
  };

  const handleResumeSession = async (
    sessionId: string,
    continueConversation: boolean,
    opts?: { seamless?: boolean; initialInput?: string }
  ) => {
    if (resumingSetRef.current.has(sessionId)) return;
    resumingSetRef.current.add(sessionId);
    setResumingIds((prev) => ({ ...prev, [sessionId]: true }));

    if (opts?.initialInput) {
      const existing = pendingInputRef.current.get(sessionId) ?? "";
      pendingInputRef.current.set(sessionId, existing + opts.initialInput);
    }

    try {
      const target = sessions.find((s) => s.id === sessionId);
      const pane = panesRef.current.get(sessionId);
      const isShell = target?.agent_id === "shell";
      receivedLiveOutputRef.current.delete(sessionId);

      if (opts?.seamless) {
        if (isShell) {
          dividerOnFirstOutputRef.current.add(sessionId);
          resetOnFirstOutputRef.current.delete(sessionId);
        } else {
          resetOnFirstOutputRef.current.add(sessionId);
          dividerOnFirstOutputRef.current.delete(sessionId);
        }
      } else {
        resetOnFirstOutputRef.current.delete(sessionId);
        dividerOnFirstOutputRef.current.delete(sessionId);
        pane?.reset();
        if (pane && target && !isShell) {
          const label = continueConversation
            ? `Resuming ${target.agent_name}...`
            : `Starting ${target.agent_name}...`;
          pane.write(new TextEncoder().encode(`\x1b[2m\u200B${label}\x1b[0m\r\n`));
        }
        pendingBuffersRef.current.delete(sessionId);
      }

      const { cols, rows } = measureStageGeometry();
      const updated = await resumeSession({
        sessionId,
        continueConversation,
        cols,
        rows,
      });
      setPendingProxyRestartIds((prev) => {
        if (!prev[updated.id]) return prev;
        const next = { ...prev };
        delete next[updated.id];
        return next;
      });
      setSessions((prev) =>
        prev.map((s) => (s.id === updated.id ? updated : s))
      );

      requestAnimationFrame(() => {
        panesRef.current.get(updated.id)?.fitAndResize(true);
      });

      const queuedInput = pendingInputRef.current.get(sessionId);
      if (queuedInput) {
        pendingInputRef.current.delete(sessionId);
        void writeSessionInput(sessionId, queuedInput);
      }
    } catch (err) {
      resumingSetRef.current.delete(sessionId);
      resetOnFirstOutputRef.current.delete(sessionId);
      dividerOnFirstOutputRef.current.delete(sessionId);
      setResumingIds((prev) => {
        const next = { ...prev };
        delete next[sessionId];
        return next;
      });
      showToast(`Failed to resume task: ${String(err)}`);
    } finally {
      window.setTimeout(() => {
        if (resumingSetRef.current.delete(sessionId)) {
          setResumingIds((prev) => {
            if (!prev[sessionId]) return prev;
            const next = { ...prev };
            delete next[sessionId];
            return next;
          });
        }
      }, 12000);
    }
  };

  resumeSessionHandlerRef.current = (sid, cont, opts) => {
    void handleResumeSession(sid, cont, opts);
  };

  const handleWakeInput = (
    sess: SessionInfo,
    canContinue: boolean,
    data: string
  ) => {
    if (resumingSetRef.current.has(sess.id)) {
      if (data !== "\r") {
        const existing = pendingInputRef.current.get(sess.id) ?? "";
        pendingInputRef.current.set(sess.id, existing + data);
      }
      return;
    }
    if (sess.status === "exited" && data !== "\r") {
      return;
    }
    const forward = data === "\r" ? undefined : data;
    void handleResumeSession(sess.id, canContinue, {
      seamless: sess.status === "stopped",
      initialInput: forward,
    });
  };

  const handleRefreshDisplay = async (sessionId: string) => {
    const pane = panesRef.current.get(sessionId);
    pane?.fitAndResize(true);
    try {
      await syncLiveSessionView(sessionId);
    } catch {
      // ignore if stopped
    }
    showToast("Terminal display refreshed");
  };

  const handleRebuildSession = (sessionId: string) => {
    resumingSetRef.current.delete(sessionId);
    void handleResumeSession(sessionId, false, { seamless: false });
  };

  const requestRestartFresh = (sess: SessionInfo) => {
    if (sess.is_live && sess.status !== "exited") {
      setConfirmDialog({
        title: `Restart "${sess.title}" as a fresh session?`,
        description: `This will terminate the currently running ${sess.agent_name} process, clear the terminal history, and start a brand-new conversation.`,
        confirmLabel: "Restart Fresh",
        onConfirm: () => {
          setConfirmDialog(null);
          handleRebuildSession(sess.id);
        },
      });
      return;
    }
    handleRebuildSession(sess.id);
  };

  const handleMoveSessionToProject = async (
    sessionId: string,
    targetProjectId: string,
    anchor?: { sessionId: string; position: "before" | "after" }
  ) => {
    const source = sessions.find((s) => s.id === sessionId);
    if (!source) return;
    const sameProject = source.project_id === targetProjectId;
    if (anchor && anchor.sessionId === sessionId) return;

    const nextList = [...sessions];
    const fromIdx = nextList.findIndex((s) => s.id === sessionId);
    if (fromIdx < 0) return;
    const [moved] = nextList.splice(fromIdx, 1);
    const updatedItem: SessionInfo = { ...moved, project_id: targetProjectId };

    if (anchor) {
      const targetIdx = nextList.findIndex((s) => s.id === anchor.sessionId);
      if (targetIdx >= 0) {
        const insertAt = anchor.position === "after" ? targetIdx + 1 : targetIdx;
        nextList.splice(insertAt, 0, updatedItem);
      } else {
        nextList.push(updatedItem);
      }
    } else {
      nextList.push(updatedItem);
    }

    const orderedIds = nextList.map((s) => s.id);
    const unchanged =
      sameProject && orderedIds.every((id, idx) => sessions[idx]?.id === id);
    if (unchanged) return;

    setSessions(nextList);
    handleExpandProjectIfCollapsed(targetProjectId);
    if (activeSessionId === sessionId) {
      setSelectedProjectId(targetProjectId);
    }

    try {
      if (sameProject) {
        await reorderTasks(orderedIds);
      } else {
        await moveTaskToProject({
          sessionId,
          targetProjectId,
          orderedIds,
        });
        const targetProj = config?.projects.find(
          (p) => p.id === targetProjectId
        );
        if (targetProj) {
          showToast(
            `Moved "${source.title}" → ${targetProj.name} (terminal cwd unchanged)`
          );
        }
      }
    } catch (err) {
      showToast(`Failed to move task: ${String(err)}`);
    }
  };

  const handleSwitchProxy = async (key: string) => {
    if (!activeSession) return;
    if (key === "__configure__") {
      setShowSettingsModal(true);
      return;
    }
    const mode = parseProxyModeKey(key);
    try {
      const res = await switchSessionProxy(activeSession.id, mode);
      setSessions((prev) =>
        prev.map((s) => (s.id === res.session.id ? res.session : s))
      );
      if (res.hot_switched) {
        setPendingProxyRestartIds((prev) => {
          if (!prev[res.session.id]) return prev;
          const next = { ...prev };
          delete next[res.session.id];
          return next;
        });
        showToast(
          `Proxy switched live → ${formatProxyModeLabel(
            mode,
            config?.proxy_profiles ?? [],
            env?.system_proxy
          )}`
        );
      } else if (res.note) {
        const sid = res.session.id;
        const canRestart = res.session.is_live;
        if (canRestart) {
          setPendingProxyRestartIds((prev) => ({ ...prev, [sid]: true }));
        }
        showToast(
          res.note,
          canRestart
            ? {
                label: "Restart Now",
                onClick: () => {
                  const preset = config?.agents.find(
                    (a) => a.id === res.session.agent_id
                  );
                  const canContinue = (preset?.resume_args?.length ?? 0) > 0;
                  resumingSetRef.current.delete(sid);
                  void handleResumeSession(sid, canContinue, {
                    seamless: false,
                  });
                },
              }
            : undefined
        );
      }
    } catch (err) {
      showToast(`Proxy switch failed: ${String(err)}`);
    }
  };

  const handleOpenExternal = async (terminal: ExternalTerminalKind) => {
    if (!activeProject || !config) return;
    setOpenTerminalMenu(false);
    const fallbackAgent = installedAgents[0]?.id ?? "shell";
    const agentId =
      activeSession?.agent_id ?? activeProject.default_agent_id ?? fallbackAgent;
    const proxyMode =
      activeSession?.proxy_mode ??
      activeProject.proxy_override ??
      config.default_proxy_mode;
    const cwd = activeSession?.cwd ?? activeProject.path;
    try {
      await openInExternalTerminal({
        projectId: activeProject.id,
        agentId,
        terminal,
        proxyMode,
        cwd,
      });
      showToast(
        `Opened ${activeProject.name} (${agentId}) in ${formatTerminalLabel(
          terminal
        )}`
      );
    } catch (err) {
      showToast(`Failed opening terminal: ${String(err)}`);
    }
  };

  const handleStartSidebarResize = (e: React.MouseEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const startW = sidebarWidth;
    const onMove = (ev: MouseEvent) => {
      const next = Math.max(200, Math.min(400, startW + (ev.clientX - startX)));
      setSidebarWidth(next);
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const persistSidebarLayout = (
    nextProjects: Project[],
    nextGroups: ProjectGroup[],
    nextDensity?: SidebarDensity
  ) => {
    const density = nextDensity ?? config?.sidebar_density ?? "compact";
    setConfig((prev) =>
      prev
        ? {
            ...prev,
            projects: nextProjects,
            project_groups: nextGroups,
            sidebar_density: density,
          }
        : prev
    );
    void saveSidebarLayout({
      projects: nextProjects.map((p) => ({
        id: p.id,
        collapsed: Boolean(p.collapsed),
        pinned: Boolean(p.pinned),
        group_id: p.pinned ? null : (p.group_id ?? null),
      })),
      projectGroups: nextGroups,
      sidebarDensity: density,
    }).catch((err) => {
      showToast(`Failed to save sidebar layout: ${String(err)}`);
    });
  };

  const handleToggleDensity = () => {
    if (!config) return;
    const nextDensity: SidebarDensity =
      (config.sidebar_density ?? "compact") === "compact"
        ? "comfortable"
        : "compact";
    persistSidebarLayout(
      config.projects,
      config.project_groups ?? [],
      nextDensity
    );
  };

  const handleToggleProjectCollapse = (projectId: string) => {
    if (!config) return;
    const nextProjects = config.projects.map((p) =>
      p.id === projectId ? { ...p, collapsed: !p.collapsed } : p
    );
    persistSidebarLayout(nextProjects, config.project_groups ?? []);
  };

  const handleToggleProjectPin = (projectId: string) => {
    if (!config) return;
    const target = config.projects.find((p) => p.id === projectId);
    if (!target) return;
    const nextPinned = !target.pinned;
    const nextProjects = reorderProjectsList(
      config.projects,
      projectId,
      null,
      undefined,
      nextPinned
    );
    persistSidebarLayout(nextProjects, config.project_groups ?? []);
  };

  const handleExpandProjectIfCollapsed = (projectId: string) => {
    if (!config) return;
    const target = config.projects.find((p) => p.id === projectId);
    if (!target?.collapsed) return;
    const nextProjects = config.projects.map((p) =>
      p.id === projectId ? { ...p, collapsed: false } : p
    );
    persistSidebarLayout(nextProjects, config.project_groups ?? []);
  };

  const handleCollapseIdleOrAllProjects = () => {
    if (!config) return;
    const hasActiveInProject = (pid: string) =>
      sessions.some((s) => s.project_id === pid && isActiveTaskStatus(s.status));
    const hasExpandedIdle = config.projects.some(
      (p) => !p.collapsed && !hasActiveInProject(p.id)
    );
    const hasAnyExpanded = config.projects.some((p) => !p.collapsed);

    let nextProjects: Project[];
    if (hasExpandedIdle) {
      // Smart fold: collapse all projects without running/attention tasks
      nextProjects = config.projects.map((p) => ({
        ...p,
        collapsed: hasActiveInProject(p.id) ? Boolean(p.collapsed) : true,
      }));
    } else if (hasAnyExpanded) {
      nextProjects = config.projects.map((p) => ({ ...p, collapsed: true }));
    } else {
      nextProjects = config.projects.map((p) => ({ ...p, collapsed: false }));
    }
    persistSidebarLayout(nextProjects, config.project_groups ?? []);
  };

  const handleMoveProject = (
    projectId: string,
    targetGroupId: string | null,
    anchor?: { projectId: string; position: "before" | "after" },
    targetPinned?: boolean
  ) => {
    if (!config) return;
    const nextProjects = reorderProjectsList(
      config.projects,
      projectId,
      targetGroupId,
      anchor,
      targetPinned
    );
    persistSidebarLayout(nextProjects, config.project_groups ?? []);
  };

  const handleMoveProjectStep = (
    projectId: string,
    direction: "up" | "down"
  ) => {
    if (!config) return;
    const nextProjects = moveProjectByStep(
      config.projects,
      projectId,
      direction
    );
    if (nextProjects !== config.projects) {
      persistSidebarLayout(nextProjects, config.project_groups ?? []);
    }
  };

  const handleMoveProjectToTop = (projectId: string) => {
    if (!config) return;
    const target = config.projects.find((p) => p.id === projectId);
    if (!target) return;
    const isPinned = Boolean(target.pinned);
    const gid = isPinned ? null : (target.group_id ?? null);
    const firstInSameBucket = config.projects.find((p) => {
      if (p.id === projectId) return false;
      return isPinned
        ? Boolean(p.pinned)
        : !p.pinned && (p.group_id ?? null) === gid;
    });
    if (!firstInSameBucket) return;
    handleMoveProject(
      projectId,
      gid,
      {
        projectId: firstInSameBucket.id,
        position: "before",
      },
      isPinned
    );
  };

  const handleCreateGroup = (name: string, initialProjectId?: string) => {
    if (!config) return;
    const trimmed = name.trim();
    if (!trimmed) return;
    const newGroup: ProjectGroup = {
      id: `grp-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      name: trimmed,
      collapsed: false,
    };
    const nextGroups = [...(config.project_groups ?? []), newGroup];
    const nextProjects = initialProjectId
      ? config.projects.map((p) =>
          p.id === initialProjectId ? { ...p, group_id: newGroup.id } : p
        )
      : config.projects;
    persistSidebarLayout(nextProjects, nextGroups);
  };

  const handleRenameGroup = (groupId: string, name: string) => {
    if (!config) return;
    const trimmed = name.trim();
    if (!trimmed) return;
    const nextGroups = (config.project_groups ?? []).map((g) =>
      g.id === groupId ? { ...g, name: trimmed } : g
    );
    persistSidebarLayout(config.projects, nextGroups);
  };

  const handleToggleGroupCollapse = (groupId: string) => {
    if (!config) return;
    const nextGroups = (config.project_groups ?? []).map((g) =>
      g.id === groupId ? { ...g, collapsed: !g.collapsed } : g
    );
    persistSidebarLayout(config.projects, nextGroups);
  };

  const handleDeleteGroup = (groupId: string) => {
    if (!config) return;
    const nextGroups = (config.project_groups ?? []).filter(
      (g) => g.id !== groupId
    );
    const nextProjects = config.projects.map((p) =>
      p.group_id === groupId ? { ...p, group_id: null } : p
    );
    persistSidebarLayout(nextProjects, nextGroups);
  };

  if (!config || !env) {
    return (
      <div className="loading-screen">
        <span>Loading Breso...</span>
      </div>
    );
  }

  const removeConfirmProject = confirmRemoveAnchor
    ? config.projects.find((p) => p.id === confirmRemoveAnchor.projectId) ?? null
    : null;
  const contextTargetSess = contextMenu
    ? sessions.find((s) => s.id === contextMenu.sessionId) ?? null
    : null;
  const contextTargetProject = projectContextMenu
    ? config.projects.find((p) => p.id === projectContextMenu.projectId) ?? null
    : null;
  const sidebarDensity: SidebarDensity = config.sidebar_density ?? "compact";

  return (
    <div className="app-shell">
      {!sidebarCollapsed && (
        <Sidebar
          width={sidebarWidth}
          config={config}
          env={env}
          sessions={sessions}
          gitBranches={gitBranches}
          activeProject={activeProject}
          activeSession={activeSession}
          activeSessionId={activeSessionId}
          density={sidebarDensity}
          editingSessionId={editingSessionId}
          editingTitle={editingTitle}
          draggingSessionId={draggingSessionId}
          draggingProjectId={draggingProjectId}
          dropTarget={dropTarget}
          onOpenQuickSwitcher={() => setShowQuickSwitcher(true)}
          onCollapseSidebar={() => setSidebarCollapsed(true)}
          onAddProject={() => void handleAddProject()}
          onOpenSettings={() => setShowSettingsModal(true)}
          onStartResize={handleStartSidebarResize}
          onToggleDensity={handleToggleDensity}
          onCollapseIdleOrAllProjects={handleCollapseIdleOrAllProjects}
          onToggleProjectCollapse={handleToggleProjectCollapse}
          onToggleProjectPin={handleToggleProjectPin}
          onCreateGroup={(name) => handleCreateGroup(name)}
          onRenameGroup={handleRenameGroup}
          onToggleGroupCollapse={handleToggleGroupCollapse}
          onDeleteGroup={handleDeleteGroup}
          onClickProjectRow={(project, projectSessions, e) => {
            setSelectedProjectId(project.id);
            handleExpandProjectIfCollapsed(project.id);
            if (projectSessions.length > 0) {
              if (activeSession?.project_id !== project.id) {
                handleSelectSession(projectSessions[0].id);
              }
            } else if (activeSession) {
              e.stopPropagation();
              openNewTaskMenuForProject(
                project.id,
                e.currentTarget.getBoundingClientRect()
              );
            } else {
              setActiveSessionId(null);
            }
          }}
          onOpenNewTaskMenu={(pid, rect) =>
            openNewTaskMenuForProject(pid, rect)
          }
          onOpenRemoveProjectConfirm={(pid, rect) => {
            setOpenMenuAnchor(null);
            setContextMenu(null);
            setProjectContextMenu(null);
            setConfirmRemoveAnchor({
              projectId: pid,
              top: Math.min(
                rect.bottom + 6,
                Math.max(48, window.innerHeight - 130)
              ),
              left: Math.min(
                rect.left - 180,
                Math.max(12, window.innerWidth - 240)
              ),
            });
          }}
          onOpenProjectContextMenu={(pid, x, y) => {
            setOpenMenuAnchor(null);
            setConfirmRemoveAnchor(null);
            setContextMenu(null);
            setProjectContextMenu({ projectId: pid, x, y });
          }}
          onSelectSession={handleSelectSession}
          onStartRename={handleStartRename}
          onEditingTitleChange={setEditingTitle}
          onCommitRename={(sid) => void handleCommitRename(sid)}
          onCancelRename={() => setEditingSessionId(null)}
          onRequestCloseSession={requestCloseSession}
          onOpenContextMenu={(sid, x, y) => {
            setOpenMenuAnchor(null);
            setConfirmRemoveAnchor(null);
            setProjectContextMenu(null);
            setContextMenu({ sessionId: sid, x, y });
          }}
          onDragStartSession={(sid) => {
            setDraggingProjectId(null);
            setDraggingSessionId(sid);
          }}
          onDragEndSession={() => {
            setDraggingSessionId(null);
            setDropTarget(null);
          }}
          onDragStartProject={(pid) => {
            setDraggingSessionId(null);
            setDraggingProjectId(pid);
          }}
          onDragEndProject={() => {
            setDraggingProjectId(null);
            setDropTarget(null);
          }}
          onSetDropTarget={setDropTarget}
          onMoveSession={(sid, targetPid, anchor) =>
            void handleMoveSessionToProject(sid, targetPid, anchor)
          }
          onMoveProject={handleMoveProject}
        />
      )}

      <main className="main-area">
        <Topbar
          sidebarCollapsed={sidebarCollapsed}
          config={config}
          env={env}
          activeProject={activeProject}
          activeSession={activeSession}
          gitBranches={gitBranches}
          needsProxyRestart={Boolean(
            activeSession && pendingProxyRestartIds[activeSession.id]
          )}
          openTerminalMenu={openTerminalMenu}
          onExpandSidebar={() => setSidebarCollapsed(false)}
          onSwitchProxy={(key) => void handleSwitchProxy(key)}
          onRestartForProxy={(sess) => {
            const preset = config.agents.find((a) => a.id === sess.agent_id);
            const canContinue = (preset?.resume_args?.length ?? 0) > 0;
            resumingSetRef.current.delete(sess.id);
            void handleResumeSession(sess.id, canContinue, { seamless: false });
          }}
          onToggleTerminalMenu={() => setOpenTerminalMenu((v) => !v)}
          onOpenExternal={(t) => void handleOpenExternal(t)}
        />

        <div className="workspace-stage" ref={stageRef}>
          {sessions.length > 0 && (
            <div
              className={`terminal-stack ${activeSession ? "" : "stack-hidden"}`}
              aria-hidden={!activeSession}
            >
              {sessions.map((sess) => {
                // Lazy-mount xterm.js: only mount live sessions, active session, or
                // sessions explicitly opened during this run so 50+ projects stay lean.
                const shouldMount =
                  sess.is_live ||
                  sess.id === activeSessionId ||
                  Boolean(mountedSessionIds[sess.id]);
                if (!shouldMount) return null;
                const preset = config.agents.find(
                  (a) => a.id === sess.agent_id
                );
                const canContinue = (preset?.resume_args?.length ?? 0) > 0;
                return (
                  <TerminalPane
                    key={sess.id}
                    sessionId={sess.id}
                    active={sess.id === activeSessionId}
                    isLive={sess.is_live && sess.status !== "exited"}
                    themeId={config.terminal_theme}
                    fontSize={fontSize}
                    resumingOverlayVisible={Boolean(resumingIds[sess.id])}
                    registerPane={registerPane}
                    onWakeInput={(data) =>
                      handleWakeInput(sess, canContinue, data)
                    }
                  />
                );
              })}
            </div>
          )}

          {activeSession && resumingIds[activeSession.id] && (
            <div className="resuming-pill">
              <Loader2 size={12} className="spin" />
              <span>Resuming {activeSession.agent_name}...</span>
              <button
                className="pill-link-btn"
                onClick={() => {
                  resumingSetRef.current.delete(activeSession.id);
                  void handleResumeSession(activeSession.id, false, {
                    seamless: false,
                  });
                }}
              >
                Start Fresh
              </button>
            </div>
          )}

          {activeSession &&
            activeSession.status === "exited" &&
            !resumingIds[activeSession.id] &&
            (() => {
              const preset = config.agents.find(
                (a) => a.id === activeSession.agent_id
              );
              const canContinue = (preset?.resume_args?.length ?? 0) > 0;
              return (
                <div className="resume-bar">
                  <div className="resume-bar-info">
                    <span className="status-dot status-exited" />
                    <span className="resume-bar-text">
                      Task exited · Press Enter or click to restart
                    </span>
                  </div>
                  <div className="resume-bar-actions">
                    {canContinue ? (
                      <>
                        <button
                          className="primary-btn compact"
                          onClick={() =>
                            void handleResumeSession(activeSession.id, true, {
                              seamless: false,
                            })
                          }
                        >
                          <Play size={12} />
                          <span>Resume Conversation</span>
                        </button>
                        <button
                          className="secondary-btn compact"
                          onClick={() =>
                            void handleResumeSession(activeSession.id, false, {
                              seamless: false,
                            })
                          }
                        >
                          <RotateCcw size={12} />
                          <span>Start Fresh</span>
                        </button>
                      </>
                    ) : (
                      <button
                        className="primary-btn compact"
                        onClick={() =>
                          void handleResumeSession(activeSession.id, false, {
                            seamless: false,
                          })
                        }
                      >
                        <RotateCcw size={12} />
                        <span>Restart Session</span>
                      </button>
                    )}
                  </div>
                </div>
              );
            })()}

          {!activeSession && (
            <EmptyStage
              activeProject={activeProject}
              launchMode={launchMode}
              installedAgents={installedAgents}
              missingAgents={missingAgents}
              onSetLaunchMode={setLaunchMode}
              onPickAgent={handlePickAgent}
              onAddProject={() => void handleAddProject()}
            />
          )}
        </div>
      </main>

      {showSettingsModal && (
        <ProxyModal
          config={config}
          env={env}
          onConfigChange={setConfig}
          onEnvChange={setEnv}
          onSaved={showToast}
          onClose={() => setShowSettingsModal(false)}
        />
      )}

      {installModalAgent && (
        <InstallAgentModal
          agent={installModalAgent}
          onRunInShell={(installCommand, agentName) => {
            const targetPid =
              installTargetProjectId ??
              activeProject?.id ??
              config.projects[0]?.id;
            if (!targetPid) {
              showToast("Add a project folder first to run install in shell.");
              return;
            }
            void handleCreateSession(targetPid, "shell", {
              title: `Install ${agentName}`,
              initialCommand: installCommand,
            });
          }}
          onRedetect={async () => {
            const fresh = await refreshEnvironment();
            setEnv(fresh);
            const found = fresh.detected_agents.find(
              (a) => a.id === installModalAgent.id && a.available
            );
            if (found) {
              showToast(
                `${installModalAgent.name} detected at ${found.resolved_path}!`
              );
              setInstallModalAgent(null);
            } else {
              showToast(`${installModalAgent.name} is still not found in PATH.`);
            }
          }}
          onClose={() => setInstallModalAgent(null)}
        />
      )}

      {showQuickSwitcher && (
        <QuickSwitcher
          projects={config.projects}
          sessions={sessions}
          onSelectSession={handleSelectSession}
          onLaunchProject={(pid) => {
            const fallback = installedAgents[0]?.id ?? "shell";
            void handleCreateSession(pid, fallback, {
              launchMode: "continue_last",
            });
          }}
          onClose={() => setShowQuickSwitcher(false)}
        />
      )}

      {openMenuAnchor && (
        <AgentPickerPopover
          anchor={openMenuAnchor}
          draftTaskTitle={draftTaskTitle}
          launchMode={launchMode}
          installedAgents={installedAgents}
          missingAgents={missingAgents}
          availableAgentsMap={availableAgentsMap}
          onDraftTitleChange={setDraftTaskTitle}
          onSetLaunchMode={setLaunchMode}
          onPickAgent={handlePickAgent}
          onClose={() => {
            setOpenMenuAnchor(null);
            setDraftTaskTitle("");
          }}
        />
      )}

      {confirmRemoveAnchor && removeConfirmProject && (
        <RemoveProjectPopover
          project={removeConfirmProject}
          taskCount={
            sessions.filter((s) => s.project_id === removeConfirmProject.id)
              .length
          }
          top={confirmRemoveAnchor.top}
          left={confirmRemoveAnchor.left}
          onCancel={() => setConfirmRemoveAnchor(null)}
          onConfirm={() => {
            const pid = removeConfirmProject.id;
            setConfirmRemoveAnchor(null);
            void handleRemoveProject(pid);
          }}
        />
      )}

      {confirmDialog && (
        <ConfirmDialogModal
          dialog={confirmDialog}
          onCancel={() => setConfirmDialog(null)}
        />
      )}

      {contextMenu && contextTargetSess && (
        <TaskContextMenu
          session={contextTargetSess}
          x={contextMenu.x}
          y={contextMenu.y}
          canContinue={
            (config.agents.find((a) => a.id === contextTargetSess.agent_id)
              ?.resume_args?.length ?? 0) > 0
          }
          otherProjects={config.projects.filter(
            (p) => p.id !== contextTargetSess.project_id
          )}
          onRefreshDisplay={() => {
            setContextMenu(null);
            void handleRefreshDisplay(contextTargetSess.id);
          }}
          onResumeConversation={() => {
            setContextMenu(null);
            resumingSetRef.current.delete(contextTargetSess.id);
            void handleResumeSession(contextTargetSess.id, true, {
              seamless: false,
            });
          }}
          onRename={() => {
            setContextMenu(null);
            handleStartRename(contextTargetSess);
          }}
          onMoveToProject={(pid) => {
            setContextMenu(null);
            void handleMoveSessionToProject(contextTargetSess.id, pid);
          }}
          onRestartFresh={() => {
            setContextMenu(null);
            requestRestartFresh(contextTargetSess);
          }}
          onCloseTask={() => {
            setContextMenu(null);
            requestCloseSession(contextTargetSess.id);
          }}
        />
      )}

      {projectContextMenu && contextTargetProject && (
        <ProjectContextMenu
          project={contextTargetProject}
          x={projectContextMenu.x}
          y={projectContextMenu.y}
          isCollapsed={Boolean(contextTargetProject.collapsed)}
          groups={config.project_groups ?? []}
          onNewTask={() => {
            const pid = contextTargetProject.id;
            const { x, y } = projectContextMenu;
            setProjectContextMenu(null);
            openNewTaskMenuForProject(pid, new DOMRect(x, y, 0, 0));
          }}
          onTogglePin={() => {
            const pid = contextTargetProject.id;
            setProjectContextMenu(null);
            handleToggleProjectPin(pid);
          }}
          onToggleCollapse={() => {
            const pid = contextTargetProject.id;
            setProjectContextMenu(null);
            handleToggleProjectCollapse(pid);
          }}
          onMoveUp={() => {
            const pid = contextTargetProject.id;
            setProjectContextMenu(null);
            handleMoveProjectStep(pid, "up");
          }}
          onMoveDown={() => {
            const pid = contextTargetProject.id;
            setProjectContextMenu(null);
            handleMoveProjectStep(pid, "down");
          }}
          onMoveToTop={() => {
            const pid = contextTargetProject.id;
            setProjectContextMenu(null);
            handleMoveProjectToTop(pid);
          }}
          onMoveToGroup={(gid) => {
            const pid = contextTargetProject.id;
            setProjectContextMenu(null);
            handleMoveProject(pid, gid, undefined, false);
          }}
          onCreateGroupWithProject={(groupName) => {
            const pid = contextTargetProject.id;
            setProjectContextMenu(null);
            handleCreateGroup(groupName, pid);
          }}
          onRemoveProject={() => {
            const pid = contextTargetProject.id;
            const { x, y } = projectContextMenu;
            setProjectContextMenu(null);
            setConfirmRemoveAnchor({
              projectId: pid,
              top: Math.min(y + 6, Math.max(48, window.innerHeight - 130)),
              left: Math.min(x, Math.max(12, window.innerWidth - 240)),
            });
          }}
        />
      )}

      {toast && (
        <div className="toast">
          <span>{toast.message}</span>
          {toast.actionLabel && toast.onAction && (
            <button
              className="toast-action-btn"
              onClick={() => {
                const fn = toast.onAction;
                setToast(null);
                fn?.();
              }}
            >
              {toast.actionLabel}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
export default App;
