import type { Project, SessionInfo } from "./types.ts";

export const DEFAULT_VISIBLE_IDLE_TASKS = 3;

export function isActiveTaskStatus(status: SessionInfo["status"]): boolean {
  return status === "running" || status === "attention";
}

export function aggregateIndicatorStatus(
  sessions: SessionInfo[]
): "attention" | "running" | null {
  if (sessions.some((s) => s.status === "attention")) return "attention";
  if (sessions.some((s) => s.status === "running")) return "running";
  return null;
}

export interface PartitionedTasks {
  visible: SessionInfo[];
  hidden: SessionInfo[];
}

/**
 * Codex-style zero-maintenance task folding:
 * - Always keeps active (running/attention) tasks and the currently selected task visible.
 * - Keeps up to `maxIdleVisible` leading non-active tasks visible in the user's manual order.
 * - Collapses remaining trailing idle/stopped tasks into a single `Show N more` row.
 */
export function partitionProjectTasks(
  sessions: SessionInfo[],
  activeSessionId: string | null,
  expandedAll: boolean,
  isFiltering: boolean,
  maxIdleVisible = DEFAULT_VISIBLE_IDLE_TASKS
): PartitionedTasks {
  if (expandedAll || isFiltering || sessions.length <= maxIdleVisible) {
    return { visible: sessions, hidden: [] };
  }

  const visible: SessionInfo[] = [];
  const hidden: SessionInfo[] = [];
  let idleCount = 0;

  for (const sess of sessions) {
    const keepAlways =
      isActiveTaskStatus(sess.status) || sess.id === activeSessionId;
    if (keepAlways) {
      visible.push(sess);
    } else if (idleCount < maxIdleVisible) {
      visible.push(sess);
      idleCount += 1;
    } else {
      hidden.push(sess);
    }
  }

  return { visible, hidden };
}

export interface ProjectReorderAnchor {
  projectId: string;
  position: "before" | "after";
}

/**
 * Pure manual reorder of projects across pinned, top-level, and custom groups.
 */
export function reorderProjectsList(
  projects: Project[],
  draggedId: string,
  targetGroupId: string | null,
  anchor?: ProjectReorderAnchor,
  targetPinned?: boolean
): Project[] {
  const dragged = projects.find((p) => p.id === draggedId);
  if (!dragged) return projects;
  if (anchor && anchor.projectId === draggedId) return projects;

  const anchorProj = anchor
    ? projects.find((p) => p.id === anchor.projectId)
    : undefined;
  const resolvedPinned =
    targetPinned !== undefined
      ? targetPinned
      : targetGroupId !== null
        ? false
        : anchorProj
          ? Boolean(anchorProj.pinned)
          : Boolean(dragged.pinned);

  const updatedDragged: Project = {
    ...dragged,
    pinned: resolvedPinned,
    group_id: resolvedPinned ? null : targetGroupId,
  };
  const remaining = projects.filter((p) => p.id !== draggedId);

  if (anchor) {
    const idx = remaining.findIndex((p) => p.id === anchor.projectId);
    if (idx !== -1) {
      const insertAt = anchor.position === "after" ? idx + 1 : idx;
      const next = [...remaining];
      next.splice(insertAt, 0, updatedDragged);
      return next;
    }
  }

  // No specific anchor: place at the end of the target bucket's slice
  let lastInBucket = -1;
  for (let i = 0; i < remaining.length; i += 1) {
    const p = remaining[i];
    const sameBucket = resolvedPinned
      ? Boolean(p.pinned)
      : !p.pinned && (p.group_id ?? null) === targetGroupId;
    if (sameBucket) {
      lastInBucket = i;
    }
  }
  const next = [...remaining];
  if (lastInBucket !== -1) {
    next.splice(lastInBucket + 1, 0, updatedDragged);
  } else if (resolvedPinned) {
    next.unshift(updatedDragged);
  } else {
    next.push(updatedDragged);
  }
  return next;
}

/**
 * Move a project one step up or down within its current visual bucket (pinned, ungrouped, or group).
 */
export function moveProjectByStep(
  projects: Project[],
  projectId: string,
  direction: "up" | "down"
): Project[] {
  const target = projects.find((p) => p.id === projectId);
  if (!target) return projects;
  const targetPinned = Boolean(target.pinned);
  const targetGroup = targetPinned ? null : (target.group_id ?? null);

  const bucketIndices: number[] = [];
  projects.forEach((p, idx) => {
    const sameBucket = targetPinned
      ? Boolean(p.pinned)
      : !p.pinned && (p.group_id ?? null) === targetGroup;
    if (sameBucket) bucketIndices.push(idx);
  });

  const posInBucket = bucketIndices.findIndex(
    (idx) => projects[idx].id === projectId
  );
  if (posInBucket === -1) return projects;
  const swapPos = direction === "up" ? posInBucket - 1 : posInBucket + 1;
  if (swapPos < 0 || swapPos >= bucketIndices.length) return projects;

  const a = bucketIndices[posInBucket];
  const b = bucketIndices[swapPos];
  const next = [...projects];
  [next[a], next[b]] = [next[b], next[a]];
  return next;
}

export interface FilteredProjectEntry {
  project: Project;
  sessions: SessionInfo[];
}

export function filterProjectEntries(
  projects: Project[],
  sessions: SessionInfo[],
  gitBranches: Record<string, string>,
  query: string,
  activeOnly: boolean
): FilteredProjectEntry[] {
  const q = query.trim().toLowerCase();
  const result: FilteredProjectEntry[] = [];

  for (const project of projects) {
    const projSessions = sessions.filter((s) => s.project_id === project.id);
    const branch = (gitBranches[project.id] ?? "").toLowerCase();
    const projectMatchesQuery =
      !q ||
      project.name.toLowerCase().includes(q) ||
      project.path.toLowerCase().includes(q) ||
      branch.includes(q);

    let matchedSessions = projSessions;
    if (activeOnly) {
      matchedSessions = matchedSessions.filter((s) =>
        isActiveTaskStatus(s.status)
      );
    }
    if (q) {
      const sessionMatches = matchedSessions.filter(
        (s) =>
          s.title.toLowerCase().includes(q) ||
          s.agent_name.toLowerCase().includes(q) ||
          (s.git_branch ?? "").toLowerCase().includes(q) ||
          s.cwd.toLowerCase().includes(q)
      );
      if (!projectMatchesQuery) {
        matchedSessions = sessionMatches;
      } else if (activeOnly) {
        // Keep active sessions for matching project
        matchedSessions = matchedSessions;
      }
    }

    if (activeOnly) {
      if (matchedSessions.length > 0) {
        result.push({ project, sessions: matchedSessions });
      }
    } else if (q) {
      if (projectMatchesQuery || matchedSessions.length > 0) {
        result.push({ project, sessions: matchedSessions });
      }
    } else {
      result.push({ project, sessions: projSessions });
    }
  }

  return result;
}
