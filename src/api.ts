import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AppConfig,
  BootstrapPayload,
  DetectedEnvironment,
  ExternalTerminalKind,
  LaunchMode,
  Project,
  ProjectGroup,
  ProjectLayoutPatch,
  ProxyMode,
  ProxyProbeResult,
  ProxyProfile,
  PtyOutputPayload,
  SessionInfo,
  SessionMetaPayload,
  SessionStatusPayload,
  SessionTitlePayload,
  SidebarDensity,
  SwitchProxyResponse,
} from "./types";

export async function getBootstrap(): Promise<BootstrapPayload> {
  return invoke<BootstrapPayload>("get_bootstrap");
}

export async function refreshEnvironment(): Promise<DetectedEnvironment> {
  return invoke<DetectedEnvironment>("refresh_environment");
}

export async function getProjectBranch(path: string): Promise<string | null> {
  return invoke<string | null>("get_project_branch", { path });
}

export async function addProject(path: string): Promise<Project> {
  return invoke<Project>("add_project", { path });
}

export async function removeProject(projectId: string): Promise<void> {
  return invoke("remove_project", { projectId });
}

export async function saveProxyProfile(
  profile: ProxyProfile
): Promise<AppConfig> {
  return invoke<AppConfig>("save_proxy_profile", { profile });
}

export async function deleteProxyProfile(
  profileId: string
): Promise<AppConfig> {
  return invoke<AppConfig>("delete_proxy_profile", { profileId });
}

export async function saveSidebarLayout(params: {
  projects: ProjectLayoutPatch[];
  projectGroups: ProjectGroup[];
  sidebarDensity?: SidebarDensity;
}): Promise<AppConfig> {
  return invoke<AppConfig>("save_sidebar_layout", {
    projects: params.projects,
    projectGroups: params.projectGroups,
    sidebarDensity: params.sidebarDensity ?? null,
  });
}

export async function saveAppConfig(config: AppConfig): Promise<AppConfig> {
  return invoke<AppConfig>("save_app_config", { config });
}

export async function createSession(params: {
  projectId: string;
  agentId: string;
  title?: string;
  initialCommand?: string;
  launchMode?: LaunchMode;
  proxyMode?: ProxyMode;
  cols?: number;
  rows?: number;
}): Promise<SessionInfo> {
  return invoke<SessionInfo>("create_session", {
    projectId: params.projectId,
    agentId: params.agentId,
    title: params.title ?? null,
    initialCommand: params.initialCommand ?? null,
    launchMode: params.launchMode ?? null,
    proxyMode: params.proxyMode ?? null,
    cols: params.cols ?? null,
    rows: params.rows ?? null,
  });
}

export async function resumeSession(params: {
  sessionId: string;
  continueConversation: boolean;
  cols?: number;
  rows?: number;
}): Promise<SessionInfo> {
  return invoke<SessionInfo>("resume_session", {
    sessionId: params.sessionId,
    continueConversation: params.continueConversation,
    cols: params.cols ?? null,
    rows: params.rows ?? null,
  });
}

export async function getSessionSnapshot(
  sessionId: string
): Promise<string | null> {
  return invoke<string | null>("get_session_snapshot", { sessionId });
}

export async function syncLiveSessionView(
  sessionId: string
): Promise<string | null> {
  return invoke<string | null>("sync_live_session_view", { sessionId });
}

export async function saveSessionSnapshot(
  sessionId: string,
  content: string
): Promise<void> {
  return invoke("save_session_snapshot", { sessionId, content });
}

export async function reorderTasks(orderedIds: string[]): Promise<void> {
  return invoke("reorder_tasks", { orderedIds });
}

export async function moveTaskToProject(params: {
  sessionId: string;
  targetProjectId: string;
  orderedIds?: string[];
}): Promise<SessionInfo> {
  return invoke<SessionInfo>("move_task_to_project", {
    sessionId: params.sessionId,
    targetProjectId: params.targetProjectId,
    orderedIds: params.orderedIds ?? null,
  });
}

export async function renameSession(
  sessionId: string,
  title: string
): Promise<SessionInfo> {
  return invoke<SessionInfo>("rename_session", { sessionId, title });
}

export async function writeSessionInput(
  sessionId: string,
  data: string
): Promise<void> {
  return invoke("write_session_input", { sessionId, data });
}

export async function resizeSession(
  sessionId: string,
  cols: number,
  rows: number
): Promise<void> {
  return invoke("resize_session", { sessionId, cols, rows });
}

export async function clearSessionAttention(sessionId: string): Promise<void> {
  return invoke("clear_session_attention", { sessionId });
}

export async function closeSession(sessionId: string): Promise<void> {
  return invoke("close_session", { sessionId });
}

export async function switchSessionProxy(
  sessionId: string,
  proxyMode: ProxyMode
): Promise<SwitchProxyResponse> {
  return invoke<SwitchProxyResponse>("switch_session_proxy", {
    sessionId,
    proxyMode,
  });
}

export async function probeProxyMode(
  proxyMode: ProxyMode
): Promise<ProxyProbeResult[]> {
  return invoke<ProxyProbeResult[]>("probe_proxy_mode", { proxyMode });
}

export async function openInExternalTerminal(params: {
  projectId: string;
  agentId: string;
  terminal: ExternalTerminalKind;
  proxyMode: ProxyMode;
  cwd?: string;
}): Promise<void> {
  return invoke("open_in_external_terminal", {
    projectId: params.projectId,
    agentId: params.agentId,
    terminal: params.terminal,
    proxyMode: params.proxyMode,
    cwd: params.cwd ?? null,
  });
}

export async function openExternalUrl(url: string): Promise<void> {
  return invoke("open_external_url", { url });
}

export async function onPtyOutput(
  handler: (payload: PtyOutputPayload) => void
): Promise<UnlistenFn> {
  return listen<PtyOutputPayload>("pty-output", (e) => handler(e.payload));
}

export async function onSessionStatus(
  handler: (payload: SessionStatusPayload) => void
): Promise<UnlistenFn> {
  return listen<SessionStatusPayload>("session-status", (e) =>
    handler(e.payload)
  );
}

export async function onSessionTitle(
  handler: (payload: SessionTitlePayload) => void
): Promise<UnlistenFn> {
  return listen<SessionTitlePayload>("session-title", (e) =>
    handler(e.payload)
  );
}

export async function onSessionMeta(
  handler: (payload: SessionMetaPayload) => void
): Promise<UnlistenFn> {
  return listen<SessionMetaPayload>("session-meta", (e) => handler(e.payload));
}

export async function onEnvUpdated(
  handler: (env: DetectedEnvironment) => void
): Promise<UnlistenFn> {
  return listen<DetectedEnvironment>("env-updated", (e) => handler(e.payload));
}
