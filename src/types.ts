export type ProxyMode =
  | { type: "inherit_shell" }
  | { type: "sync_system" }
  | { type: "direct" }
  | { type: "custom"; profile_id: string };

export interface ProxyProfile {
  id: string;
  name: string;
  upstream_url: string;
  ca_cert_path?: string | null;
  no_proxy_extra: string[];
}

export type LaunchMode = "fresh" | "continue_last" | "pick_history";

export interface AgentPreset {
  id: string;
  name: string;
  command: string;
  args: string[];
  resume_args: string[];
  pick_args?: string[];
  popularity_rank: number;
  install_command?: string | null;
  docs_url?: string | null;
  default_proxy_mode?: ProxyMode | null;
  custom_env: Record<string, string>;
  builtin: boolean;
}

export interface Project {
  id: string;
  name: string;
  path: string;
  default_agent_id?: string | null;
  proxy_override?: ProxyMode | null;
  created_at: number;
  collapsed?: boolean;
  pinned?: boolean;
  group_id?: string | null;
}

export interface ProjectGroup {
  id: string;
  name: string;
  collapsed: boolean;
}

export interface ProjectLayoutPatch {
  id: string;
  collapsed: boolean;
  pinned: boolean;
  group_id: string | null;
}

export type SidebarDensity = "compact" | "comfortable";

export type ExternalTerminalKind =
  | "iterm2"
  | "terminal_app"
  | "ghostty"
  | "custom";

export interface TerminalConfig {
  default_external: ExternalTerminalKind;
  custom_command_template?: string | null;
}

export interface AppConfig {
  projects: Project[];
  project_groups?: ProjectGroup[];
  agents: AgentPreset[];
  proxy_profiles: ProxyProfile[];
  default_proxy_mode: ProxyMode;
  no_proxy_rules: string[];
  terminal_config: TerminalConfig;
  terminal_theme: string;
  sidebar_density?: SidebarDensity;
}

export interface SystemProxyInfo {
  http_enabled: boolean;
  http_url?: string | null;
  https_enabled: boolean;
  https_url?: string | null;
  socks_enabled: boolean;
  socks_url?: string | null;
  pac_enabled?: boolean;
  pac_url?: string | null;
  exceptions: string[];
}

export interface ShellProxyInfo {
  http_proxy?: string | null;
  https_proxy?: string | null;
  all_proxy?: string | null;
  no_proxy?: string | null;
}

export interface DetectedAgent {
  id: string;
  available: boolean;
  resolved_path?: string | null;
}

export interface DetectedEnvironment {
  shell: string;
  shell_path_env: string;
  shell_proxies: ShellProxyInfo;
  system_proxy: SystemProxyInfo;
  recommended_mode: ProxyMode;
  installed_terminals: ExternalTerminalKind[];
  detected_agents: DetectedAgent[];
}

export type RuntimeKind = "builtin_pty" | "external_terminal" | "acp";

export type SessionStatus =
  | "starting"
  | "running"
  | "idle"
  | "attention"
  | "stopped"
  | "exited";

export interface SessionInfo {
  id: string;
  project_id: string;
  agent_id: string;
  agent_name: string;
  title: string;
  custom_title: boolean;
  cwd: string;
  git_branch?: string | null;
  runtime: RuntimeKind;
  status: SessionStatus;
  is_live: boolean;
  proxy_mode: ProxyMode;
  local_proxy_port?: number | null;
  router_wired: boolean;
  created_at: number;
}

export interface SwitchProxyResponse {
  session: SessionInfo;
  hot_switched: boolean;
  note?: string | null;
}

export interface ProxyProbeResult {
  target: string;
  reachable: boolean;
  latency_ms?: number | null;
  error?: string | null;
}

export interface BootstrapPayload {
  config: AppConfig;
  env: DetectedEnvironment;
  sessions: SessionInfo[];
  git_branches: Record<string, string>;
}

export interface PtyOutputPayload {
  session_id: string;
  data_b64: string;
}

export interface SessionStatusPayload {
  session_id: string;
  status: SessionStatus;
}

export interface SessionTitlePayload {
  session_id: string;
  title: string;
}

export interface SessionMetaPayload {
  session_id: string;
  cwd: string;
  git_branch?: string | null;
  agent_id: string;
  agent_name: string;
  title: string;
}

export function proxyModeKey(mode: ProxyMode): string {
  if (mode.type === "custom") {
    return `custom:${mode.profile_id}`;
  }
  return mode.type;
}

export function parseProxyModeKey(key: string): ProxyMode {
  if (key.startsWith("custom:")) {
    return { type: "custom", profile_id: key.slice("custom:".length) };
  }
  if (key === "sync_system") return { type: "sync_system" };
  if (key === "direct") return { type: "direct" };
  return { type: "inherit_shell" };
}

export function getActiveSystemProxyAddr(
  systemProxy?: SystemProxyInfo
): string | null {
  if (!systemProxy) return null;
  if (systemProxy.https_enabled && systemProxy.https_url) {
    return systemProxy.https_url;
  }
  if (systemProxy.http_enabled && systemProxy.http_url) {
    return systemProxy.http_url;
  }
  if (systemProxy.socks_enabled && systemProxy.socks_url) {
    return systemProxy.socks_url;
  }
  return null;
}

export function formatProxyModeLabel(
  mode: ProxyMode,
  profiles: ProxyProfile[],
  systemProxy?: SystemProxyInfo
): string {
  switch (mode.type) {
    case "inherit_shell":
      return "Follow Terminal";
    case "sync_system": {
      const addr = getActiveSystemProxyAddr(systemProxy);
      return addr ? `System (${addr.replace(/^https?:\/\//, "")})` : "System Proxy";
    }
    case "direct":
      return "Direct";
    case "custom": {
      const found = profiles.find((p) => p.id === mode.profile_id);
      return found ? found.name : "Custom";
    }
  }
}

export function formatStatusTooltip(status: SessionStatus): string {
  switch (status) {
    case "starting":
      return "Starting...";
    case "running":
      return "Working";
    case "idle":
      return "Idle";
    case "attention":
      return "Needs your attention";
    case "stopped":
      return "Paused (click to resume)";
    case "exited":
      return "Exited";
  }
}

export function shortAgentLabel(agentId: string, fallbackName: string): string {
  switch (agentId) {
    case "claude":
      return "Claude";
    case "codex":
      return "Codex";
    case "gemini":
      return "Gemini";
    case "agy":
      return "agy";
    case "opencode":
      return "OpenCode";
    case "aider":
      return "Aider";
    case "shell":
      return "Shell";
    default:
      return fallbackName;
  }
}

export function formatRelativeCwd(
  sessionCwd: string,
  projectPath?: string | null
): string | null {
  const normSess = sessionCwd.replace(/\/+$/, "");
  const normProj = (projectPath ?? "").replace(/\/+$/, "");
  if (!normSess || normSess === normProj) return null;
  if (normProj && normSess.startsWith(normProj + "/")) {
    return normSess.slice(normProj.length + 1);
  }
  const parts = normSess.split("/").filter(Boolean);
  if (parts.length <= 2) return normSess;
  return `…/${parts.slice(-2).join("/")}`;
}

export function formatTerminalLabel(kind: ExternalTerminalKind): string {
  switch (kind) {
    case "iterm2":
      return "iTerm2";
    case "terminal_app":
      return "Terminal";
    case "ghostty":
      return "Ghostty";
    case "custom":
      return "Custom Terminal";
  }
}
