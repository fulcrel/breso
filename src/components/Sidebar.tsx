import { useMemo, useState } from "react";
import type React from "react";
import {
  Activity,
  AlignJustify,
  ChevronDown,
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  Folder,
  FolderOpen,
  FolderPlus,
  Folders,
  GitBranch,
  PanelLeftClose,
  Pencil,
  Pin,
  Plus,
  Rows2,
  Search,
  Settings,
  ShieldCheck,
  Trash2,
  X,
} from "lucide-react";
import {
  aggregateIndicatorStatus,
  filterProjectEntries,
  isActiveTaskStatus,
  partitionProjectTasks,
} from "../sidebarLayout";
import type {
  AppConfig,
  DetectedEnvironment,
  Project,
  ProjectGroup,
  SessionInfo,
  SidebarDensity,
} from "../types";
import {
  formatProxyModeLabel,
  formatRelativeCwd,
  formatStatusTooltip,
  shortAgentLabel,
} from "../types";

export type DropTargetState =
  | { kind: "task"; sessionId: string; position: "before" | "after" }
  | { kind: "project"; projectId: string }
  | {
      kind: "project-order";
      projectId: string;
      groupId: string | null;
      position: "before" | "after";
    }
  | { kind: "group"; groupId: string | null }
  | null;

interface SidebarProps {
  width: number;
  config: AppConfig;
  env: DetectedEnvironment;
  sessions: SessionInfo[];
  gitBranches: Record<string, string>;
  activeProject: Project | null;
  activeSession: SessionInfo | null;
  activeSessionId: string | null;
  density: SidebarDensity;
  editingSessionId: string | null;
  editingTitle: string;
  draggingSessionId: string | null;
  draggingProjectId: string | null;
  dropTarget: DropTargetState;
  onOpenQuickSwitcher: () => void;
  onCollapseSidebar: () => void;
  onAddProject: () => void;
  onOpenSettings: () => void;
  onStartResize: (e: React.MouseEvent) => void;
  onToggleDensity: () => void;
  onCollapseIdleOrAllProjects: () => void;
  onToggleProjectCollapse: (projectId: string) => void;
  onToggleProjectPin: (projectId: string) => void;
  onCreateGroup: (name: string) => void;
  onRenameGroup: (groupId: string, name: string) => void;
  onToggleGroupCollapse: (groupId: string) => void;
  onDeleteGroup: (groupId: string) => void;
  onClickProjectRow: (
    project: Project,
    projectSessions: SessionInfo[],
    e: React.MouseEvent<HTMLDivElement>
  ) => void;
  onOpenNewTaskMenu: (projectId: string, rect: DOMRect) => void;
  onOpenRemoveProjectConfirm: (projectId: string, rect: DOMRect) => void;
  onOpenProjectContextMenu: (projectId: string, x: number, y: number) => void;
  onSelectSession: (sessionId: string) => void;
  onStartRename: (sess: SessionInfo) => void;
  onEditingTitleChange: (val: string) => void;
  onCommitRename: (sessionId: string) => void;
  onCancelRename: () => void;
  onRequestCloseSession: (sessionId: string) => void;
  onOpenContextMenu: (sessionId: string, x: number, y: number) => void;
  onDragStartSession: (sessionId: string) => void;
  onDragEndSession: () => void;
  onDragStartProject: (projectId: string) => void;
  onDragEndProject: () => void;
  onSetDropTarget: React.Dispatch<React.SetStateAction<DropTargetState>>;
  onMoveSession: (
    sessionId: string,
    targetProjectId: string,
    anchor?: { sessionId: string; position: "before" | "after" }
  ) => void;
  onMoveProject: (
    projectId: string,
    targetGroupId: string | null,
    anchor?: { projectId: string; position: "before" | "after" },
    targetPinned?: boolean
  ) => void;
}

export function Sidebar({
  width,
  config,
  env,
  sessions,
  gitBranches,
  activeProject,
  activeSessionId,
  density,
  editingSessionId,
  editingTitle,
  draggingSessionId,
  draggingProjectId,
  dropTarget,
  onOpenQuickSwitcher,
  onCollapseSidebar,
  onAddProject,
  onOpenSettings,
  onStartResize,
  onToggleDensity,
  onCollapseIdleOrAllProjects,
  onToggleProjectCollapse,
  onToggleProjectPin,
  onCreateGroup,
  onRenameGroup,
  onToggleGroupCollapse,
  onDeleteGroup,
  onClickProjectRow,
  onOpenNewTaskMenu,
  onOpenRemoveProjectConfirm,
  onOpenProjectContextMenu,
  onSelectSession,
  onStartRename,
  onEditingTitleChange,
  onCommitRename,
  onCancelRename,
  onRequestCloseSession,
  onOpenContextMenu,
  onDragStartSession,
  onDragEndSession,
  onDragStartProject,
  onDragEndProject,
  onSetDropTarget,
  onMoveSession,
  onMoveProject,
}: SidebarProps) {
  const [filterQuery, setFilterQuery] = useState("");
  const [activeOnly, setActiveOnly] = useState(false);
  const [expandedTaskProjects, setExpandedTaskProjects] = useState<
    Record<string, boolean>
  >({});
  const [creatingGroup, setCreatingGroup] = useState(false);
  const [newGroupName, setNewGroupName] = useState("");
  const [editingGroupId, setEditingGroupId] = useState<string | null>(null);
  const [editingGroupName, setEditingGroupName] = useState("");

  const groups: ProjectGroup[] = config.project_groups ?? [];
  const isFiltering = filterQuery.trim().length > 0 || activeOnly;
  const activeTaskCount = useMemo(
    () => sessions.filter((s) => isActiveTaskStatus(s.status)).length,
    [sessions]
  );

  const filteredEntries = useMemo(
    () =>
      filterProjectEntries(
        config.projects,
        sessions,
        gitBranches,
        filterQuery,
        activeOnly
      ),
    [config.projects, sessions, gitBranches, filterQuery, activeOnly]
  );

  const validGroupIds = useMemo(
    () => new Set(groups.map((g) => g.id)),
    [groups]
  );

  const pinnedEntries = useMemo(
    () => filteredEntries.filter((e) => Boolean(e.project.pinned)),
    [filteredEntries]
  );

  const ungroupedEntries = useMemo(
    () =>
      filteredEntries.filter(
        (e) =>
          !e.project.pinned &&
          (!e.project.group_id || !validGroupIds.has(e.project.group_id))
      ),
    [filteredEntries, validGroupIds]
  );

  const anyExpandedProject = useMemo(
    () => config.projects.some((p) => !p.collapsed),
    [config.projects]
  );

  const commitNewGroup = () => {
    const trimmed = newGroupName.trim();
    setCreatingGroup(false);
    setNewGroupName("");
    if (trimmed) {
      onCreateGroup(trimmed);
    }
  };

  const commitGroupRename = (groupId: string) => {
    const trimmed = editingGroupName.trim();
    setEditingGroupId(null);
    if (trimmed) {
      onRenameGroup(groupId, trimmed);
    }
  };

  const renderProjectGroupBlock = (
    project: Project,
    projectSessions: SessionInfo[],
    groupId: string | null,
    isPinnedBucket = false
  ) => {
    const isCollapsed = !isFiltering && Boolean(project.collapsed);
    const isSelected = activeProject?.id === project.id;
    const projectBranch = gitBranches[project.id];
    const isProjectTaskDrop =
      dropTarget?.kind === "project" && dropTarget.projectId === project.id;
    const projectOrderDrop =
      dropTarget?.kind === "project-order" &&
      dropTarget.projectId === project.id &&
      draggingProjectId !== project.id
        ? dropTarget.position
        : null;
    const collapsedIndicatorStatus = isCollapsed
      ? aggregateIndicatorStatus(projectSessions)
      : null;

    const expandedAllTasks = Boolean(expandedTaskProjects[project.id]);
    const { visible: visibleSessions, hidden: hiddenSessions } =
      partitionProjectTasks(
        projectSessions,
        activeSessionId,
        expandedAllTasks,
        isFiltering
      );

    const hasVisibleTasks = !isCollapsed && projectSessions.length > 0;

    return (
      <div
        key={project.id}
        className={`project-group ${hasVisibleTasks ? "has-open-tasks" : ""} ${
          isSelected ? "is-selected-project" : ""
        }`}
      >
        <div
          draggable
          onDragStart={(e) => {
            if (draggingSessionId) return;
            onDragStartProject(project.id);
            e.dataTransfer.effectAllowed = "move";
            e.dataTransfer.setData("text/plain", `project:${project.id}`);
          }}
          onDragEnd={onDragEndProject}
          className={`project-row ${isSelected ? "selected" : ""} ${
            isCollapsed ? "collapsed" : "expanded"
          } ${isProjectTaskDrop ? "drop-target" : ""} ${
            draggingProjectId === project.id ? "dragging" : ""
          } ${projectOrderDrop === "before" ? "drop-before" : ""} ${
            projectOrderDrop === "after" ? "drop-after" : ""
          }`}
          onDragOver={(e) => {
            if (draggingSessionId) {
              e.preventDefault();
              e.dataTransfer.dropEffect = "move";
              onSetDropTarget({ kind: "project", projectId: project.id });
            } else if (draggingProjectId && draggingProjectId !== project.id) {
              e.preventDefault();
              e.dataTransfer.dropEffect = "move";
              const rect = e.currentTarget.getBoundingClientRect();
              const pos: "before" | "after" =
                e.clientY >= rect.top + rect.height / 2 ? "after" : "before";
              onSetDropTarget({
                kind: "project-order",
                projectId: project.id,
                groupId,
                position: pos,
              });
            }
          }}
          onDragLeave={(e) => {
            if (
              e.relatedTarget &&
              e.currentTarget.contains(e.relatedTarget as Node)
            ) {
              return;
            }
            onSetDropTarget((cur) =>
              (cur?.kind === "project" && cur.projectId === project.id) ||
              (cur?.kind === "project-order" && cur.projectId === project.id)
                ? null
                : cur
            );
          }}
          onDrop={(e) => {
            e.preventDefault();
            const raw = e.dataTransfer.getData("text/plain");
            if (draggingSessionId || raw.startsWith("task:")) {
              const dragged =
                draggingSessionId || raw.replace(/^task:/, "");
              onDragEndSession();
              if (dragged) {
                onMoveSession(dragged, project.id);
              }
            } else if (draggingProjectId || raw.startsWith("project:")) {
              const draggedProj =
                draggingProjectId || raw.replace(/^project:/, "");
              const rect = e.currentTarget.getBoundingClientRect();
              const pos: "before" | "after" =
                e.clientY >= rect.top + rect.height / 2 ? "after" : "before";
              onDragEndProject();
              if (draggedProj && draggedProj !== project.id) {
                onMoveProject(
                  draggedProj,
                  isPinnedBucket ? null : groupId,
                  {
                    projectId: project.id,
                    position: pos,
                  },
                  isPinnedBucket
                );
              }
            }
          }}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
            onOpenProjectContextMenu(
              project.id,
              Math.min(e.clientX, window.innerWidth - 230),
              Math.min(e.clientY, window.innerHeight - 280)
            );
          }}
          onClick={(e) => onClickProjectRow(project, projectSessions, e)}
        >
          <button
            className="chevron-btn"
            onClick={(e) => {
              e.stopPropagation();
              onToggleProjectCollapse(project.id);
            }}
            title={isCollapsed ? "Expand project" : "Collapse project"}
          >
            {isCollapsed ? (
              <ChevronRight size={12} />
            ) : (
              <ChevronDown size={12} />
            )}
          </button>
          <div
            className="project-meta"
            title={`${project.path}${projectBranch ? ` (${projectBranch})` : ""} · Drag to reorder or right-click for groups`}
          >
            {isCollapsed ? (
              <Folder size={13} className="project-folder-icon" />
            ) : (
              <FolderOpen size={13} className="project-folder-icon open" />
            )}
            <span className="project-name">{project.name}</span>
            {collapsedIndicatorStatus && (
              <span
                className={`status-dot status-${collapsedIndicatorStatus}`}
                title={formatStatusTooltip(collapsedIndicatorStatus)}
              />
            )}
          </div>
          <div className="project-actions">
            {projectSessions.length > 0 && (
              <span className="task-count-badge">{projectSessions.length}</span>
            )}
            <button
              className={`icon-btn pin-btn ${
                project.pinned ? "is-pinned" : "subtle hover-only"
              }`}
              title={
                project.pinned
                  ? "Unpin from top"
                  : "Pin frequently used project to top"
              }
              onClick={(e) => {
                e.stopPropagation();
                onToggleProjectPin(project.id);
              }}
            >
              <Pin size={11} />
            </button>
            <button
              className="icon-btn always-visible"
              title="New task in this project (⌘T)"
              onClick={(e) => {
                e.stopPropagation();
                onOpenNewTaskMenu(
                  project.id,
                  e.currentTarget.getBoundingClientRect()
                );
              }}
            >
              <Plus size={12} />
            </button>
            <button
              className="icon-btn subtle danger hover-only"
              title="Remove project"
              onClick={(e) => {
                e.stopPropagation();
                onOpenRemoveProjectConfirm(
                  project.id,
                  e.currentTarget.getBoundingClientRect()
                );
              }}
            >
              <Trash2 size={11} />
            </button>
          </div>
        </div>

        {!isCollapsed && (
          <div className="session-list">
            {visibleSessions.map((sess) => {
              const isEditing = editingSessionId === sess.id;
              const agentShort = shortAgentLabel(
                sess.agent_id,
                sess.agent_name
              );
              const taskBranch = sess.git_branch ?? projectBranch;
              const relCwd = formatRelativeCwd(sess.cwd, project.path);
              const proxyBadge =
                sess.proxy_mode.type === "direct"
                  ? "Direct"
                  : sess.proxy_mode.type === "custom"
                    ? formatProxyModeLabel(
                        sess.proxy_mode,
                        config.proxy_profiles,
                        env.system_proxy
                      )
                    : null;
              const dropPosition =
                dropTarget?.kind === "task" &&
                dropTarget.sessionId === sess.id &&
                draggingSessionId !== sess.id
                  ? dropTarget.position
                  : null;
              const tooltipParts = [
                sess.title,
                agentShort,
                taskBranch,
                sess.cwd,
                proxyBadge,
              ].filter(Boolean);

              return (
                <div
                  key={sess.id}
                  draggable={!isEditing}
                  onDragStart={(e) => {
                    e.stopPropagation();
                    onDragStartSession(sess.id);
                    e.dataTransfer.effectAllowed = "move";
                    e.dataTransfer.setData("text/plain", `task:${sess.id}`);
                  }}
                  onDragEnd={onDragEndSession}
                  onDragOver={(e) => {
                    if (
                      !draggingSessionId ||
                      draggingSessionId === sess.id
                    ) {
                      return;
                    }
                    e.preventDefault();
                    e.dataTransfer.dropEffect = "move";
                    const rect = e.currentTarget.getBoundingClientRect();
                    const pos: "before" | "after" =
                      e.clientY >= rect.top + rect.height / 2
                        ? "after"
                        : "before";
                    onSetDropTarget({
                      kind: "task",
                      sessionId: sess.id,
                      position: pos,
                    });
                  }}
                  onDragLeave={(e) => {
                    if (
                      e.relatedTarget &&
                      e.currentTarget.contains(e.relatedTarget as Node)
                    ) {
                      return;
                    }
                    onSetDropTarget((cur) =>
                      cur?.kind === "task" && cur.sessionId === sess.id
                        ? null
                        : cur
                    );
                  }}
                  onDrop={(e) => {
                    e.preventDefault();
                    const raw = e.dataTransfer.getData("text/plain");
                    const dragged =
                      draggingSessionId ||
                      (raw.startsWith("task:") ? raw.slice(5) : raw);
                    const rect = e.currentTarget.getBoundingClientRect();
                    const pos: "before" | "after" =
                      e.clientY >= rect.top + rect.height / 2
                        ? "after"
                        : "before";
                    onDragEndSession();
                    if (dragged && dragged !== sess.id) {
                      onMoveSession(dragged, project.id, {
                        sessionId: sess.id,
                        position: pos,
                      });
                    }
                  }}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    onOpenContextMenu(
                      sess.id,
                      Math.min(e.clientX, window.innerWidth - 220),
                      Math.min(e.clientY, window.innerHeight - 260)
                    );
                  }}
                  className={`task-row ${
                    activeSessionId === sess.id ? "active" : ""
                  } ${isActiveTaskStatus(sess.status) ? "is-live-signal" : ""} ${
                    draggingSessionId === sess.id ? "dragging" : ""
                  } ${dropPosition === "before" ? "drop-before" : ""} ${
                    dropPosition === "after" ? "drop-after" : ""
                  }`}
                  onClick={() => onSelectSession(sess.id)}
                  onDoubleClick={(e) => {
                    e.stopPropagation();
                    onStartRename(sess);
                  }}
                >
                  <div className="task-row-top">
                    <span
                      className={`status-dot status-${sess.status}`}
                      title={formatStatusTooltip(sess.status)}
                    />
                    {isEditing ? (
                      <input
                        className="inline-rename-input"
                        autoFocus
                        value={editingTitle}
                        onClick={(e) => e.stopPropagation()}
                        onChange={(e) => onEditingTitleChange(e.target.value)}
                        onBlur={() => onCommitRename(sess.id)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            onCommitRename(sess.id);
                          } else if (e.key === "Escape") {
                            onCancelRename();
                          }
                        }}
                      />
                    ) : (
                      <span
                        className="task-title"
                        title={`${tooltipParts.join(" · ")} (drag to reorder/move, right-click for actions)`}
                      >
                        {sess.title}
                      </span>
                    )}
                    {!isEditing && density === "compact" && (
                      <span className="task-compact-tag">{agentShort}</span>
                    )}
                    {!isEditing && (
                      <div className="task-row-actions">
                        <button
                          className="icon-btn subtle session-action"
                          title="Rename task"
                          onClick={(e) => {
                            e.stopPropagation();
                            onStartRename(sess);
                          }}
                        >
                          <Pencil size={11} />
                        </button>
                        <button
                          className="icon-btn subtle session-action"
                          title="Close task (⌘W)"
                          onClick={(e) => {
                            e.stopPropagation();
                            onRequestCloseSession(sess.id);
                          }}
                        >
                          <X size={12} />
                        </button>
                      </div>
                    )}
                  </div>

                  {density === "comfortable" && (
                    <div className="task-row-meta">
                      <span className="meta-agent">{agentShort}</span>
                      {taskBranch && (
                        <>
                          <span className="meta-sep">·</span>
                          <span className="meta-branch">
                            <GitBranch size={9} />
                            {taskBranch}
                          </span>
                        </>
                      )}
                      {relCwd && (
                        <>
                          <span className="meta-sep">·</span>
                          <span className="meta-cwd" title={sess.cwd}>
                            {relCwd}
                          </span>
                        </>
                      )}
                      {proxyBadge && (
                        <>
                          <span className="meta-sep">·</span>
                          <span className="meta-proxy">{proxyBadge}</span>
                        </>
                      )}
                    </div>
                  )}
                </div>
              );
            })}

            {hiddenSessions.length > 0 && (
              <button
                className="task-more-toggle"
                onClick={(e) => {
                  e.stopPropagation();
                  setExpandedTaskProjects((prev) => ({
                    ...prev,
                    [project.id]: true,
                  }));
                }}
                title="Show folded idle tasks in this project"
              >
                <ChevronRight size={11} />
                <span>{hiddenSessions.length} more</span>
              </button>
            )}
            {expandedAllTasks &&
              !isFiltering &&
              projectSessions.length > 3 &&
              hiddenSessions.length === 0 && (
                <button
                  className="task-more-toggle"
                  onClick={(e) => {
                    e.stopPropagation();
                    setExpandedTaskProjects((prev) => ({
                      ...prev,
                      [project.id]: false,
                    }));
                  }}
                >
                  <ChevronDown size={11} />
                  <span>Show less</span>
                </button>
              )}
          </div>
        )}
      </div>
    );
  };

  return (
    <aside
      className={`sidebar density-${density}`}
      style={{ width: `${width}px`, minWidth: `${width}px` }}
    >
      <div className="sidebar-dragbar" data-tauri-drag-region>
        <div className="sidebar-drag-spacer" data-tauri-drag-region />
        <div className="sidebar-header-actions">
          <button
            className="icon-btn"
            title="Add Project Folder"
            onClick={onAddProject}
          >
            <FolderPlus size={14} />
          </button>
          <button
            className="icon-btn"
            title="Quick Switch (⌘P)"
            onClick={onOpenQuickSwitcher}
          >
            <Search size={14} />
          </button>
          <button
            className="icon-btn"
            title="Hide Sidebar (⌘B)"
            onClick={onCollapseSidebar}
          >
            <PanelLeftClose size={14} />
          </button>
        </div>
      </div>

      {config.projects.length > 0 && (
        <div className="sidebar-toolbar">
          <div className="sidebar-filter-box">
            <Search size={11} className="muted-icon" />
            <input
              type="text"
              className="sidebar-filter-input"
              placeholder="Filter..."
              value={filterQuery}
              onChange={(e) => setFilterQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  setFilterQuery("");
                  e.currentTarget.blur();
                }
              }}
            />
            {filterQuery && (
              <button
                className="filter-clear-btn"
                onClick={() => setFilterQuery("")}
                title="Clear filter"
              >
                <X size={10} />
              </button>
            )}
          </div>

          <button
            className={`toolbar-icon-btn ${activeOnly ? "active" : ""}`}
            onClick={() => setActiveOnly((v) => !v)}
            title={
              activeOnly
                ? "Showing active tasks only (click for all)"
                : `Show active tasks only (${activeTaskCount})`
            }
          >
            <Activity size={12} />
            {activeTaskCount > 0 && (
              <span className="toolbar-badge">{activeTaskCount}</span>
            )}
          </button>
          <button
            className="toolbar-icon-btn"
            onClick={onToggleDensity}
            title={
              density === "compact"
                ? "Switch to Comfortable (2-line) view"
                : "Switch to Compact (1-line) view"
            }
          >
            {density === "compact" ? (
              <Rows2 size={12} />
            ) : (
              <AlignJustify size={12} />
            )}
          </button>
          <button
            className="toolbar-icon-btn"
            onClick={onCollapseIdleOrAllProjects}
            title={
              anyExpandedProject
                ? "Collapse idle / all projects"
                : "Expand all projects"
            }
          >
            {anyExpandedProject ? (
              <ChevronsDownUp size={12} />
            ) : (
              <ChevronsUpDown size={12} />
            )}
          </button>
          <button
            className="toolbar-icon-btn"
            onClick={() => {
              setCreatingGroup(true);
              setNewGroupName(
                groups.some((g) => g.name.toLowerCase() === "inactive")
                  ? ""
                  : "Inactive"
              );
            }}
            title="New project group (e.g. Inactive, Work)"
          >
            <Folders size={12} />
          </button>
        </div>
      )}

      <div className="project-list">
        {config.projects.length === 0 ? (
          <div className="sidebar-empty">
            <p>No projects added yet.</p>
            <button className="primary-btn full" onClick={onAddProject}>
              <FolderPlus size={14} />
              <span>Add Project Folder</span>
            </button>
          </div>
        ) : (
          <>
            {pinnedEntries.length > 0 && (
              <>
                {pinnedEntries.map(({ project, sessions: projSessions }) =>
                  renderProjectGroupBlock(project, projSessions, null, true)
                )}
                {(ungroupedEntries.length > 0 || groups.length > 0) && (
                  <div className="pinned-divider" />
                )}
              </>
            )}

            {ungroupedEntries.length > 0 ? (
              ungroupedEntries.map(({ project, sessions: projSessions }) =>
                renderProjectGroupBlock(project, projSessions, null, false)
              )
            ) : groups.length > 0 && !isFiltering && draggingProjectId ? (
              <div
                className={`ungrouped-drop-zone ${
                  dropTarget?.kind === "group" && dropTarget.groupId === null
                    ? "drop-target"
                    : ""
                }`}
                onDragOver={(e) => {
                  if (!draggingProjectId) return;
                  e.preventDefault();
                  e.dataTransfer.dropEffect = "move";
                  onSetDropTarget({ kind: "group", groupId: null });
                }}
                onDragLeave={() =>
                  onSetDropTarget((cur) =>
                    cur?.kind === "group" && cur.groupId === null ? null : cur
                  )
                }
                onDrop={(e) => {
                  e.preventDefault();
                  const raw = e.dataTransfer.getData("text/plain");
                  const draggedProj =
                    draggingProjectId || raw.replace(/^project:/, "");
                  onDragEndProject();
                  if (draggedProj) {
                    onMoveProject(draggedProj, null);
                  }
                }}
              >
                Drop here for top-level projects
              </div>
            ) : null}

            {groups.map((group) => {
              const groupEntries = filteredEntries.filter(
                (e) => !e.project.pinned && e.project.group_id === group.id
              );
              if (isFiltering && groupEntries.length === 0) {
                return null;
              }
              const groupAllSessions = sessions.filter((s) =>
                config.projects.some(
                  (p) =>
                    p.id === s.project_id &&
                    !p.pinned &&
                    p.group_id === group.id
                )
              );
              const totalProjectsInGroup = config.projects.filter(
                (p) => !p.pinned && p.group_id === group.id
              ).length;
              const groupCollapsed = !isFiltering && group.collapsed;
              const groupIndicator = groupCollapsed
                ? aggregateIndicatorStatus(groupAllSessions)
                : null;
              const isGroupDrop =
                dropTarget?.kind === "group" && dropTarget.groupId === group.id;

              return (
                <div key={group.id} className="project-section">
                  <div
                    className={`project-section-header ${
                      isGroupDrop ? "drop-target" : ""
                    }`}
                    onClick={() => onToggleGroupCollapse(group.id)}
                    onDragOver={(e) => {
                      if (!draggingProjectId) return;
                      e.preventDefault();
                      e.dataTransfer.dropEffect = "move";
                      onSetDropTarget({ kind: "group", groupId: group.id });
                    }}
                    onDragLeave={(e) => {
                      if (
                        e.relatedTarget &&
                        e.currentTarget.contains(e.relatedTarget as Node)
                      ) {
                        return;
                      }
                      onSetDropTarget((cur) =>
                        cur?.kind === "group" && cur.groupId === group.id
                          ? null
                          : cur
                      );
                    }}
                    onDrop={(e) => {
                      e.preventDefault();
                      const raw = e.dataTransfer.getData("text/plain");
                      const draggedProj =
                        draggingProjectId || raw.replace(/^project:/, "");
                      onDragEndProject();
                      if (draggedProj) {
                        onMoveProject(draggedProj, group.id, undefined, false);
                      }
                    }}
                  >
                    <span className="section-chevron">
                      {groupCollapsed ? (
                        <ChevronRight size={11} />
                      ) : (
                        <ChevronDown size={11} />
                      )}
                    </span>
                    {editingGroupId === group.id ? (
                      <input
                        className="inline-rename-input section-rename-input"
                        autoFocus
                        value={editingGroupName}
                        onClick={(e) => e.stopPropagation()}
                        onChange={(e) => setEditingGroupName(e.target.value)}
                        onBlur={() => commitGroupRename(group.id)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            commitGroupRename(group.id);
                          } else if (e.key === "Escape") {
                            setEditingGroupId(null);
                          }
                        }}
                      />
                    ) : (
                      <span
                        className="project-section-name"
                        onDoubleClick={(e) => {
                          e.stopPropagation();
                          setEditingGroupId(group.id);
                          setEditingGroupName(group.name);
                        }}
                      >
                        {group.name}
                      </span>
                    )}
                    {groupIndicator && (
                      <span
                        className={`status-dot status-${groupIndicator}`}
                        title={formatStatusTooltip(groupIndicator)}
                      />
                    )}
                    <span className="section-count-pill">
                      {totalProjectsInGroup}
                    </span>
                    {editingGroupId !== group.id && (
                      <div className="section-header-actions">
                        <button
                          className="icon-btn subtle hover-only"
                          title="Rename group"
                          onClick={(e) => {
                            e.stopPropagation();
                            setEditingGroupId(group.id);
                            setEditingGroupName(group.name);
                          }}
                        >
                          <Pencil size={10} />
                        </button>
                        <button
                          className="icon-btn subtle danger hover-only"
                          title="Delete group (projects stay at top level)"
                          onClick={(e) => {
                            e.stopPropagation();
                            onDeleteGroup(group.id);
                          }}
                        >
                          <Trash2 size={10} />
                        </button>
                      </div>
                    )}
                  </div>

                  {!groupCollapsed && (
                    <div className="project-section-body">
                      {groupEntries.length === 0 ? (
                        <div className="section-empty-hint">
                          Drag projects here
                        </div>
                      ) : (
                        groupEntries.map(({ project, sessions: projSessions }) =>
                          renderProjectGroupBlock(
                            project,
                            projSessions,
                            group.id
                          )
                        )
                      )}
                    </div>
                  )}
                </div>
              );
            })}

            {creatingGroup && (
              <div className="new-group-inline">
                <Folders size={12} className="muted-icon" />
                <input
                  className="inline-rename-input"
                  autoFocus
                  placeholder="Group name (e.g. Inactive)..."
                  value={newGroupName}
                  onChange={(e) => setNewGroupName(e.target.value)}
                  onBlur={commitNewGroup}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      commitNewGroup();
                    } else if (e.key === "Escape") {
                      setCreatingGroup(false);
                      setNewGroupName("");
                    }
                  }}
                />
              </div>
            )}

            {isFiltering && filteredEntries.length === 0 && (
              <div className="sidebar-filter-empty">
                <p>
                  {activeOnly && !filterQuery.trim()
                    ? "No running or waiting tasks"
                    : "No matching projects or tasks"}
                </p>
                <button
                  className="secondary-btn compact"
                  onClick={() => {
                    setFilterQuery("");
                    setActiveOnly(false);
                  }}
                >
                  Clear filter
                </button>
              </div>
            )}
          </>
        )}
      </div>

      <div className="sidebar-footer">
        <button
          className="footer-settings-btn"
          onClick={onOpenSettings}
          title="Theme, Proxy & Terminal Settings (⌘,)"
        >
          <Settings size={13} />
          <span>Settings</span>
        </button>
        <div className="zero-telemetry-badge" title="Strict zero telemetry">
          <ShieldCheck size={11} />
          <span>Zero Telemetry</span>
        </div>
      </div>
      <div
        className="sidebar-resizer"
        onMouseDown={onStartResize}
        title="Drag to resize sidebar"
      />
    </aside>
  );
}
