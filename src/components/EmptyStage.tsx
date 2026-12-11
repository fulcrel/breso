import { Download, FolderPlus, History, Plus } from "lucide-react";
import type { AgentPreset, LaunchMode, Project } from "../types";

interface EmptyStageProps {
  activeProject: Project | null;
  launchMode: LaunchMode;
  installedAgents: AgentPreset[];
  missingAgents: AgentPreset[];
  onSetLaunchMode: (mode: LaunchMode) => void;
  onPickAgent: (
    projectId: string,
    agent: AgentPreset,
    modeOverride?: LaunchMode
  ) => void;
  onAddProject: () => void;
}

export function EmptyStage({
  activeProject,
  launchMode,
  installedAgents,
  missingAgents,
  onSetLaunchMode,
  onPickAgent,
  onAddProject,
}: EmptyStageProps) {
  return (
    <div className="empty-stage">
      <div className="empty-card">
        <h2>
          {activeProject
            ? activeProject.name
            : "Breso — One Window for All Coding Agents"}
        </h2>
        <p>
          {activeProject
            ? activeProject.path
            : "Add a local project folder to run multiple tasks across Claude Code, Codex, Gemini CLI, agy, or Shell in one window."}
        </p>

        {activeProject ? (
          <>
            <div className="empty-launch-mode">
              <div
                className="launch-mode-toggle"
                role="group"
                aria-label="Session launch mode"
              >
                <button
                  type="button"
                  className={`launch-mode-btn ${launchMode === "continue_last" ? "active" : ""}`}
                  onClick={() => onSetLaunchMode("continue_last")}
                >
                  <History size={12} />
                  <span>Continue Last</span>
                </button>
                <button
                  type="button"
                  className={`launch-mode-btn ${launchMode === "fresh" ? "active" : ""}`}
                  onClick={() => onSetLaunchMode("fresh")}
                >
                  <Plus size={12} />
                  <span>New Session</span>
                </button>
              </div>
              <span className="launch-mode-hint">
                {launchMode === "continue_last"
                  ? "Resumes your latest conversation in this folder (including prior terminal/iTerm2 sessions), or starts fresh if none exists."
                  : "Starts a brand-new conversation in this folder."}
              </span>
            </div>

            <div className="empty-group-label">Installed on this Mac</div>
            <div className="launch-grid">
              {installedAgents.map((agent) => {
                const canPickHistory = (agent.pick_args?.length ?? 0) > 0;
                return (
                  <div key={agent.id} className="launch-btn-group">
                    <button
                      className="launch-btn"
                      onClick={() => onPickAgent(activeProject.id, agent)}
                    >
                      <span className="avail-dot" />
                      <span>{agent.name}</span>
                    </button>
                    {canPickHistory && (
                      <button
                        type="button"
                        className="launch-pick-btn"
                        title={`Choose from past ${agent.name} sessions`}
                        onClick={() =>
                          onPickAgent(activeProject.id, agent, "pick_history")
                        }
                      >
                        <History size={12} />
                      </button>
                    )}
                  </div>
                );
              })}
            </div>

            {missingAgents.length > 0 && (
              <>
                <div className="empty-group-label">
                  Not Installed (click for install command)
                </div>
                <div className="launch-grid">
                  {missingAgents.map((agent) => (
                    <button
                      key={agent.id}
                      className="launch-btn muted"
                      onClick={() => onPickAgent(activeProject.id, agent)}
                    >
                      <Download size={13} className="muted-icon" />
                      <span>{agent.name}</span>
                      <span className="install-pill">Install</span>
                    </button>
                  ))}
                </div>
              </>
            )}
          </>
        ) : (
          <button className="primary-btn" onClick={onAddProject}>
            <FolderPlus size={15} />
            <span>Add Project Folder</span>
          </button>
        )}

        <div className="shortcut-hints">
          <span>
            <kbd>⌘P</kbd> Quick switch
          </span>
          <span>
            <kbd>⌘F</kbd> Find
          </span>
          <span>
            <kbd>⌘B</kbd> Sidebar
          </span>
          <span>
            <kbd>⌘W</kbd> Close task
          </span>
        </div>
      </div>
    </div>
  );
}
