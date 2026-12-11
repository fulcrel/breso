import {
  ArrowDown,
  ArrowUp,
  ArrowUpToLine,
  ChevronDown,
  ChevronRight,
  Download,
  FolderInput,
  FolderPlus,
  History,
  Pencil,
  Pin,
  PinOff,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Trash2,
  X,
} from "lucide-react";
import type {
  AgentPreset,
  LaunchMode,
  Project,
  ProjectGroup,
  SessionInfo,
} from "../types";

export interface ConfirmDialogState {
  title: string;
  description: string;
  confirmLabel: string;
  onConfirm: () => void;
}

interface AgentPickerPopoverProps {
  anchor: { projectId: string; top: number; left: number };
  draftTaskTitle: string;
  launchMode: LaunchMode;
  installedAgents: AgentPreset[];
  missingAgents: AgentPreset[];
  availableAgentsMap: Map<string, { available: boolean; path?: string | null }>;
  onDraftTitleChange: (val: string) => void;
  onSetLaunchMode: (mode: LaunchMode) => void;
  onPickAgent: (
    projectId: string,
    agent: AgentPreset,
    modeOverride?: LaunchMode
  ) => void;
  onClose: () => void;
}

export function AgentPickerPopover({
  anchor,
  draftTaskTitle,
  launchMode,
  installedAgents,
  missingAgents,
  availableAgentsMap,
  onDraftTitleChange,
  onSetLaunchMode,
  onPickAgent,
  onClose,
}: AgentPickerPopoverProps) {
  return (
    <div
      className="agent-popover fixed-popover"
      style={{ top: anchor.top, left: anchor.left }}
      onClick={(e) => e.stopPropagation()}
    >
      <div className="popover-task-input">
        <input
          type="text"
          autoFocus
          placeholder="Task name (optional, Enter to start)..."
          value={draftTaskTitle}
          onChange={(e) => onDraftTitleChange(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              onClose();
            } else if (e.key === "Enter" && installedAgents.length > 0) {
              e.preventDefault();
              onPickAgent(anchor.projectId, installedAgents[0]);
            }
          }}
        />
      </div>

      <div
        className="launch-mode-toggle"
        role="group"
        aria-label="Session launch mode"
      >
        <button
          type="button"
          className={`launch-mode-btn ${launchMode === "continue_last" ? "active" : ""}`}
          title="Resume the most recent conversation in this folder (including prior terminal sessions); starts fresh if none exists"
          onClick={() => onSetLaunchMode("continue_last")}
        >
          <History size={11} />
          <span>Continue Last</span>
        </button>
        <button
          type="button"
          className={`launch-mode-btn ${launchMode === "fresh" ? "active" : ""}`}
          title="Always start a brand-new conversation"
          onClick={() => onSetLaunchMode("fresh")}
        >
          <Plus size={11} />
          <span>New Session</span>
        </button>
      </div>

      <div className="popover-group-label">INSTALLED</div>
      {installedAgents.map((agent) => {
        const canPickHistory = (agent.pick_args?.length ?? 0) > 0;
        return (
          <div key={agent.id} className="popover-item-row">
            <button
              className="popover-item"
              title={availableAgentsMap.get(agent.id)?.path ?? agent.command}
              onClick={() => onPickAgent(anchor.projectId, agent)}
            >
              <span className="avail-dot" />
              <span className="popover-agent-name">{agent.name}</span>
            </button>
            {canPickHistory && (
              <button
                type="button"
                className="pick-history-btn"
                title={`Pick a past ${agent.name} conversation in this folder`}
                onClick={() =>
                  onPickAgent(anchor.projectId, agent, "pick_history")
                }
              >
                Pick
              </button>
            )}
          </div>
        );
      })}

      {missingAgents.length > 0 && (
        <>
          <div className="popover-divider" />
          <div className="popover-group-label">NOT INSTALLED</div>
          {missingAgents.map((agent) => (
            <button
              key={agent.id}
              className="popover-item muted"
              onClick={() => onPickAgent(anchor.projectId, agent)}
            >
              <Download size={12} className="muted-icon" />
              <span className="popover-agent-name">{agent.name}</span>
              <span className="install-pill">Install</span>
            </button>
          ))}
        </>
      )}
    </div>
  );
}

interface RemoveProjectPopoverProps {
  project: Project;
  taskCount: number;
  top: number;
  left: number;
  onCancel: () => void;
  onConfirm: () => void;
}

export function RemoveProjectPopover({
  project,
  taskCount,
  top,
  left,
  onCancel,
  onConfirm,
}: RemoveProjectPopoverProps) {
  return (
    <div
      className="confirm-popover fixed-popover"
      style={{ top, left }}
      onClick={(e) => e.stopPropagation()}
    >
      <p>
        Remove <strong>{project.name}</strong>
        {taskCount > 0
          ? ` and close ${taskCount} task${taskCount > 1 ? "s" : ""}`
          : ""}
        ?
      </p>
      <div className="confirm-popover-actions">
        <button className="secondary-btn compact" onClick={onCancel}>
          Cancel
        </button>
        <button className="danger-btn compact" onClick={onConfirm}>
          Remove
        </button>
      </div>
    </div>
  );
}

interface ConfirmDialogModalProps {
  dialog: ConfirmDialogState;
  onCancel: () => void;
}

export function ConfirmDialogModal({
  dialog,
  onCancel,
}: ConfirmDialogModalProps) {
  return (
    <div className="modal-backdrop" onClick={onCancel}>
      <div className="confirm-modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div className="modal-title">
            <span>{dialog.title}</span>
          </div>
          <button className="icon-btn" onClick={onCancel} title="Cancel (Esc)">
            <X size={15} />
          </button>
        </div>
        <div className="confirm-modal-body">
          <p>{dialog.description}</p>
        </div>
        <div className="modal-footer">
          <button className="secondary-btn" onClick={onCancel}>
            Cancel
          </button>
          <button className="danger-btn" onClick={dialog.onConfirm}>
            {dialog.confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

interface TaskContextMenuProps {
  session: SessionInfo;
  x: number;
  y: number;
  canContinue: boolean;
  otherProjects: Project[];
  onRefreshDisplay: () => void;
  onResumeConversation: () => void;
  onRename: () => void;
  onMoveToProject: (projectId: string) => void;
  onRestartFresh: () => void;
  onCloseTask: () => void;
}

export function TaskContextMenu({
  session,
  x,
  y,
  canContinue,
  otherProjects,
  onRefreshDisplay,
  onResumeConversation,
  onRename,
  onMoveToProject,
  onRestartFresh,
  onCloseTask,
}: TaskContextMenuProps) {
  return (
    <div
      className="context-menu"
      style={{ left: x, top: y }}
      onClick={(e) => e.stopPropagation()}
    >
      {session.is_live && (
        <button className="context-menu-item" onClick={onRefreshDisplay}>
          <RefreshCw size={13} />
          <span>Refresh Display</span>
        </button>
      )}
      {canContinue && (
        <button className="context-menu-item" onClick={onResumeConversation}>
          <Play size={13} />
          <span>Resume Conversation</span>
        </button>
      )}
      <button className="context-menu-item" onClick={onRename}>
        <Pencil size={13} />
        <span>Rename</span>
      </button>
      {otherProjects.length > 0 && (
        <>
          <div className="context-menu-divider" />
          <div className="context-menu-label">MOVE TO PROJECT</div>
          {otherProjects.map((p) => (
            <button
              key={p.id}
              className="context-menu-item"
              onClick={() => onMoveToProject(p.id)}
            >
              <FolderInput size={13} />
              <span>{p.name}</span>
            </button>
          ))}
        </>
      )}
      <div className="context-menu-divider" />
      <button className="context-menu-item danger" onClick={onRestartFresh}>
        <RotateCcw size={13} />
        <span>Restart Fresh</span>
      </button>
      <button className="context-menu-item danger" onClick={onCloseTask}>
        <X size={13} />
        <span>Close Task</span>
      </button>
    </div>
  );
}

interface ProjectContextMenuProps {
  project: Project;
  x: number;
  y: number;
  isCollapsed: boolean;
  groups: ProjectGroup[];
  onNewTask: () => void;
  onTogglePin: () => void;
  onToggleCollapse: () => void;
  onMoveUp: () => void;
  onMoveDown: () => void;
  onMoveToTop: () => void;
  onMoveToGroup: (groupId: string | null) => void;
  onCreateGroupWithProject: (groupName: string) => void;
  onRemoveProject: () => void;
}

export function ProjectContextMenu({
  project,
  x,
  y,
  isCollapsed,
  groups,
  onNewTask,
  onTogglePin,
  onToggleCollapse,
  onMoveUp,
  onMoveDown,
  onMoveToTop,
  onMoveToGroup,
  onCreateGroupWithProject,
  onRemoveProject,
}: ProjectContextMenuProps) {
  const currentGroupId = project.group_id ?? null;

  return (
    <div
      className="context-menu"
      style={{ left: x, top: y }}
      onClick={(e) => e.stopPropagation()}
    >
      <button className="context-menu-item" onClick={onNewTask}>
        <Plus size={13} />
        <span>New Task…</span>
      </button>
      <button className="context-menu-item" onClick={onTogglePin}>
        {project.pinned ? <PinOff size={13} /> : <Pin size={13} />}
        <span>{project.pinned ? "Unpin from Top" : "Pin to Top"}</span>
      </button>
      <button className="context-menu-item" onClick={onToggleCollapse}>
        {isCollapsed ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
        <span>{isCollapsed ? "Expand Project" : "Collapse Project"}</span>
      </button>

      <div className="context-menu-divider" />
      <div className="context-menu-label">ORDER</div>
      <button className="context-menu-item" onClick={onMoveUp}>
        <ArrowUp size={13} />
        <span>Move Up</span>
      </button>
      <button className="context-menu-item" onClick={onMoveDown}>
        <ArrowDown size={13} />
        <span>Move Down</span>
      </button>
      <button className="context-menu-item" onClick={onMoveToTop}>
        <ArrowUpToLine size={13} />
        <span>Move to Top</span>
      </button>

      <div className="context-menu-divider" />
      <div className="context-menu-label">GROUP</div>
      {currentGroupId !== null && (
        <button
          className="context-menu-item"
          onClick={() => onMoveToGroup(null)}
        >
          <FolderInput size={13} />
          <span>Top Level (No Group)</span>
        </button>
      )}
      {groups
        .filter((g) => g.id !== currentGroupId)
        .map((g) => (
          <button
            key={g.id}
            className="context-menu-item"
            onClick={() => onMoveToGroup(g.id)}
          >
            <FolderInput size={13} />
            <span>Move to {g.name}</span>
          </button>
        ))}
      <button
        className="context-menu-item"
        onClick={() =>
          onCreateGroupWithProject(
            groups.some((g) => g.name.toLowerCase() === "inactive")
              ? `Group ${groups.length + 1}`
              : "Inactive"
          )
        }
      >
        <FolderPlus size={13} />
        <span>
          {groups.some((g) => g.name.toLowerCase() === "inactive")
            ? "Move to New Group…"
            : 'Move to "Inactive" Group'}
        </span>
      </button>

      <div className="context-menu-divider" />
      <button className="context-menu-item danger" onClick={onRemoveProject}>
        <Trash2 size={13} />
        <span>Remove Project…</span>
      </button>
    </div>
  );
}
