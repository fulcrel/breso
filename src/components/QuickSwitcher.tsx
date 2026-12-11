import { useEffect, useMemo, useRef, useState } from "react";
import { Folder, Search, Terminal } from "lucide-react";
import type { Project, SessionInfo } from "../types";

interface QuickSwitcherProps {
  projects: Project[];
  sessions: SessionInfo[];
  onSelectSession: (sessionId: string) => void;
  onLaunchProject: (projectId: string) => void;
  onClose: () => void;
}

interface SwitchItem {
  key: string;
  kind: "session" | "project";
  title: string;
  subtitle: string;
  status?: string;
  action: () => void;
}

export function QuickSwitcher({
  projects,
  sessions,
  onSelectSession,
  onLaunchProject,
  onClose,
}: QuickSwitcherProps) {
  const [query, setQuery] = useState("");
  const [selectedIdx, setSelectedIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const items = useMemo<SwitchItem[]>(() => {
    const projectMap = new Map(projects.map((p) => [p.id, p]));
    const list: SwitchItem[] = [];

    const statusPriority = (status: SessionInfo["status"]) =>
      status === "attention" ? 0 : status === "running" ? 1 : 2;
    const sortedSessions = [...sessions].sort(
      (a, b) => statusPriority(a.status) - statusPriority(b.status)
    );

    for (const s of sortedSessions) {
      const proj = projectMap.get(s.project_id);
      list.push({
        key: `sess-${s.id}`,
        kind: "session",
        title: `${proj?.name ?? "Project"} · ${s.title}`,
        subtitle: s.cwd,
        status: s.status,
        action: () => onSelectSession(s.id),
      });
    }

    for (const p of projects) {
      list.push({
        key: `proj-${p.id}`,
        kind: "project",
        title: `Open ${p.name} (Continue Last)`,
        subtitle: p.path,
        action: () => onLaunchProject(p.id),
      });
    }

    const q = query.trim().toLowerCase();
    if (!q) return list;
    return list.filter(
      (i) =>
        i.title.toLowerCase().includes(q) ||
        i.subtitle.toLowerCase().includes(q)
    );
  }, [projects, sessions, query, onSelectSession, onLaunchProject]);

  useEffect(() => {
    setSelectedIdx(0);
  }, [query]);

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      setSelectedIdx((i) => (items.length ? (i + 1) % items.length : 0));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setSelectedIdx((i) =>
        items.length ? (i - 1 + items.length) % items.length : 0
      );
    } else if (e.key === "Enter" && items[selectedIdx]) {
      e.preventDefault();
      items[selectedIdx].action();
      onClose();
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="switcher-panel"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={handleKeyDown}
      >
        <div className="switcher-input-row">
          <Search size={15} className="muted-icon" />
          <input
            ref={inputRef}
            type="text"
            placeholder="Switch project or running session..."
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <kbd>ESC</kbd>
        </div>
        <div className="switcher-list">
          {items.length === 0 ? (
            <div className="switcher-empty">No matching projects or sessions</div>
          ) : (
            items.map((item, idx) => (
              <button
                key={item.key}
                className={`switcher-item ${idx === selectedIdx ? "selected" : ""}`}
                onMouseEnter={() => setSelectedIdx(idx)}
                onClick={() => {
                  item.action();
                  onClose();
                }}
              >
                {item.kind === "session" ? (
                  <Terminal size={14} className="muted-icon" />
                ) : (
                  <Folder size={14} className="muted-icon" />
                )}
                <div className="switcher-item-text">
                  <div className="switcher-item-title">{item.title}</div>
                  <div className="switcher-item-sub">{item.subtitle}</div>
                </div>
                {item.status && (
                  <span className={`status-dot status-${item.status}`} />
                )}
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
