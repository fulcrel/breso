import {
  ChevronDown,
  ExternalLink,
  Folder,
  GitBranch,
  Globe,
  PanelLeftOpen,
} from "lucide-react";
import type {
  AppConfig,
  DetectedEnvironment,
  ExternalTerminalKind,
  Project,
  SessionInfo,
} from "../types";
import {
  formatProxyModeLabel,
  formatRelativeCwd,
  formatTerminalLabel,
  proxyModeKey,
} from "../types";

interface TopbarProps {
  sidebarCollapsed: boolean;
  config: AppConfig;
  env: DetectedEnvironment;
  activeProject: Project | null;
  activeSession: SessionInfo | null;
  gitBranches: Record<string, string>;
  needsProxyRestart: boolean;
  openTerminalMenu: boolean;
  onExpandSidebar: () => void;
  onSwitchProxy: (key: string) => void;
  onRestartForProxy: (sess: SessionInfo) => void;
  onToggleTerminalMenu: () => void;
  onOpenExternal: (terminal: ExternalTerminalKind) => void;
}

export function Topbar({
  sidebarCollapsed,
  config,
  env,
  activeProject,
  activeSession,
  gitBranches,
  needsProxyRestart,
  openTerminalMenu,
  onExpandSidebar,
  onSwitchProxy,
  onRestartForProxy,
  onToggleTerminalMenu,
  onOpenExternal,
}: TopbarProps) {
  const hasCustomTpl = Boolean(
    config.terminal_config.custom_command_template?.trim()
  );
  const visibleTerminals = env.installed_terminals.filter(
    (t) => t !== "custom" || hasCustomTpl
  );
  const preferred = visibleTerminals.includes(
    config.terminal_config.default_external
  )
    ? config.terminal_config.default_external
    : (visibleTerminals[0] ?? "iterm2");
  const otherTerminals = visibleTerminals.filter((t) => t !== preferred);
  const relCwd =
    activeSession && activeProject
      ? formatRelativeCwd(activeSession.cwd, activeProject.path)
      : null;

  return (
    <header
      className={`topbar ${sidebarCollapsed ? "topbar-with-traffic-lights" : ""}`}
      data-tauri-drag-region
    >
      <div className="topbar-left" data-tauri-drag-region>
        {sidebarCollapsed && (
          <button
            className="icon-btn"
            title="Show Sidebar (⌘B)"
            onClick={onExpandSidebar}
          >
            <PanelLeftOpen size={14} />
          </button>
        )}
        {activeProject ? (
          <>
            <span className="topbar-project" data-tauri-drag-region>
              {activeProject.name}
            </span>
            {(activeSession?.git_branch ?? gitBranches[activeProject.id]) && (
              <span className="topbar-branch" data-tauri-drag-region>
                <GitBranch size={11} />
                {activeSession?.git_branch ?? gitBranches[activeProject.id]}
              </span>
            )}
            {activeSession && relCwd && (
              <span
                className="topbar-cwd"
                title={activeSession.cwd}
                data-tauri-drag-region
              >
                <Folder size={11} />
                {relCwd}
              </span>
            )}
            {activeSession && (
              <span
                className="topbar-agent-pill"
                title={`${activeSession.agent_name} — ${activeSession.title}`}
                data-tauri-drag-region
              >
                {activeSession.title}
              </span>
            )}
          </>
        ) : (
          <span className="topbar-placeholder" data-tauri-drag-region>
            Select or add a project
          </span>
        )}
      </div>

      <div className="topbar-right">
        {activeSession && (
          <div
            className={`topbar-control ${needsProxyRestart ? "needs-restart" : ""}`}
            title={
              needsProxyRestart
                ? "Proxy changed — restart task to apply"
                : activeSession.router_wired
                  ? "Proxy for this task (live hot-switchable)"
                  : "Proxy for this task"
            }
          >
            <span className="control-label">
              <Globe size={12} />
              <span>Proxy</span>
            </span>
            <select
              className="topbar-select"
              aria-label="Current Task Network Proxy"
              value={proxyModeKey(activeSession.proxy_mode)}
              onChange={(e) => onSwitchProxy(e.target.value)}
            >
              <option value="inherit_shell">Follow Terminal</option>
              <option value="sync_system">
                {formatProxyModeLabel(
                  { type: "sync_system" },
                  config.proxy_profiles,
                  env.system_proxy
                )}
              </option>
              <option value="direct">Direct</option>
              {config.proxy_profiles.map((p) => (
                <option key={p.id} value={`custom:${p.id}`}>
                  {p.name}
                </option>
              ))}
              <option value="__configure__">Proxy Settings...</option>
            </select>
            {needsProxyRestart && (
              <button
                className="proxy-restart-chip"
                title="Restart task to apply the new proxy setting"
                onClick={() => onRestartForProxy(activeSession)}
              >
                Restart
              </button>
            )}
          </div>
        )}

        {activeProject && (
          <div className="split-btn-wrap">
            <button
              className="split-btn-main"
              title={`Open ${activeSession?.cwd ?? activeProject.path} in ${formatTerminalLabel(preferred)}`}
              onClick={() => onOpenExternal(preferred)}
            >
              <ExternalLink size={12} />
              <span>{formatTerminalLabel(preferred)}</span>
            </button>
            {otherTerminals.length > 0 && (
              <button
                className="split-btn-caret"
                aria-label="Choose another local terminal"
                title="Open in another local terminal"
                onClick={(e) => {
                  e.stopPropagation();
                  onToggleTerminalMenu();
                }}
              >
                <ChevronDown size={12} />
              </button>
            )}
            {openTerminalMenu && (
              <div
                className="terminal-dropdown"
                onClick={(e) => e.stopPropagation()}
              >
                {visibleTerminals.map((t) => (
                  <button
                    key={t}
                    className="context-menu-item"
                    onClick={() => onOpenExternal(t)}
                  >
                    <ExternalLink size={12} />
                    <span>{formatTerminalLabel(t)}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        )}
      </div>
    </header>
  );
}
