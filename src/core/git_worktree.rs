use crate::platform;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeInfo {
    pub repo_root: String,
    pub worktree_path: String,
    pub branch: String,
}

fn git_cmd() -> Command {
    platform::background_command("git")
}

/// Fast check for whether `dir` is inside a Git working tree.
pub fn is_git_repo(dir: &Path) -> bool {
    if !dir.exists() {
        return false;
    }
    let Ok(out) = git_cmd()
        .args([
            "-C",
            &dir.to_string_lossy(),
            "rev-parse",
            "--is-inside-work-tree",
        ])
        .output()
    else {
        return false;
    };
    out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "true"
}

/// Resolves the canonical Git repository root for `dir`.
pub fn resolve_git_toplevel(dir: &Path) -> Result<PathBuf, String> {
    let out = git_cmd()
        .args(["-C", &dir.to_string_lossy(), "rev-parse", "--show-toplevel"])
        .output()
        .map_err(|e| format!("Failed to invoke git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Not a Git repository".to_string()
        } else {
            err
        });
    }
    let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if root.is_empty() {
        return Err("Could not determine Git repository root".to_string());
    }
    Ok(PathBuf::from(root))
}

fn sanitize_slug(raw: &str, fallback: &str) -> String {
    let mut slug = String::with_capacity(raw.len().min(32));
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= 28 {
            break;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Creates an isolated Git worktree stored under `<breso_config_root>/worktrees/<repo>/<slug>-<short>`
/// on a dedicated branch `breso/<slug>-<short>`, keeping the main repository completely clean.
pub fn create_task_worktree(project_path: &str, title_hint: &str) -> Result<WorktreeInfo, String> {
    create_task_worktree_in_base(
        project_path,
        title_hint,
        &platform::config_root_dir().join("worktrees"),
    )
}

pub(crate) fn create_task_worktree_in_base(
    project_path: &str,
    title_hint: &str,
    worktrees_base: &Path,
) -> Result<WorktreeInfo, String> {
    let toplevel = resolve_git_toplevel(Path::new(project_path))?;
    let toplevel_str = toplevel.to_string_lossy().to_string();

    // Ensure repository has at least one commit (HEAD must resolve for worktree add)
    let head_check = git_cmd()
        .args(["-C", &toplevel_str, "rev-parse", "--verify", "HEAD"])
        .output()
        .map_err(|e| format!("Failed checking git HEAD: {e}"))?;
    if !head_check.status.success() {
        return Err(
            "Git repository has no commits yet — make an initial commit before isolating in a worktree."
                .to_string(),
        );
    }

    let repo_name = toplevel
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("repo");
    let repo_slug = sanitize_slug(repo_name, "repo");
    let task_slug = sanitize_slug(title_hint, "task");
    let suffix = &uuid::Uuid::new_v4().simple().to_string()[..6];

    let dir_name = format!("{task_slug}-{suffix}");
    let branch = format!("breso/{dir_name}");
    let repo_wt_root = worktrees_base.join(&repo_slug);
    std::fs::create_dir_all(&repo_wt_root)
        .map_err(|e| format!("Failed creating worktree root directory: {e}"))?;
    let wt_path = repo_wt_root.join(&dir_name);
    let wt_path_str = wt_path.to_string_lossy().to_string();

    let out = git_cmd()
        .args([
            "-C",
            &toplevel_str,
            "worktree",
            "add",
            "-b",
            &branch,
            &wt_path_str,
            "HEAD",
        ])
        .output()
        .map_err(|e| format!("Failed running git worktree add: {e}"))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "git worktree add failed".to_string()
        } else {
            stderr
        });
    }

    Ok(WorktreeInfo {
        repo_root: toplevel_str,
        worktree_path: wt_path_str,
        branch,
    })
}

/// Checks if a worktree has uncommitted or untracked changes.
pub fn worktree_is_dirty(worktree_path: &str) -> bool {
    let p = Path::new(worktree_path);
    if !p.exists() {
        return false;
    }
    let Ok(out) = git_cmd()
        .args(["-C", worktree_path, "status", "--porcelain"])
        .output()
    else {
        return false;
    };
    out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty()
}

/// Removes a task's Git worktree cleanly and prunes stale worktree admin metadata.
pub fn remove_task_worktree(
    repo_root_hint: &str,
    worktree_path: &str,
    force: bool,
) -> Result<(), String> {
    let repo_root = resolve_git_toplevel(Path::new(repo_root_hint))
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| repo_root_hint.to_string());

    let mut args = vec!["-C", &repo_root, "worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(worktree_path);

    let out = git_cmd()
        .args(&args)
        .output()
        .map_err(|e| format!("Failed running git worktree remove: {e}"))?;

    if !out.status.success() {
        // If directory was already deleted externally, prune cleanly instead of failing
        if !Path::new(worktree_path).exists() {
            let _ = git_cmd()
                .args(["-C", &repo_root, "worktree", "prune"])
                .output();
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "git worktree remove failed".to_string()
        } else {
            stderr
        });
    }

    let _ = git_cmd()
        .args(["-C", &repo_root, "worktree", "prune"])
        .output();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_detects_dirty_and_removes_git_worktree() {
        let base = std::env::temp_dir().join(format!("breso-wt-test-{}", uuid::Uuid::new_v4()));
        let repo = base.join("demo-repo");
        let wt_base = base.join("worktrees");
        std::fs::create_dir_all(&repo).unwrap();

        let run = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init"]);
        run(&["config", "user.email", "test@breso.dev"]);
        run(&["config", "user.name", "Breso Test"]);
        std::fs::write(repo.join("README.md"), "# Demo\n").unwrap();
        run(&["add", "README.md"]);
        run(&["commit", "-m", "init"]);

        assert!(is_git_repo(&repo));

        let info = create_task_worktree_in_base(&repo.to_string_lossy(), "Fix Auth Bug!", &wt_base)
            .expect("create worktree");
        assert!(info.branch.starts_with("breso/fix-auth-bug-"));
        assert!(Path::new(&info.worktree_path).join("README.md").exists());
        assert!(!worktree_is_dirty(&info.worktree_path));

        // Modifying a file in the worktree marks only the worktree dirty, not the main repo
        std::fs::write(Path::new(&info.worktree_path).join("scratch.txt"), "hi").unwrap();
        assert!(worktree_is_dirty(&info.worktree_path));
        assert!(!worktree_is_dirty(&repo.to_string_lossy()));

        remove_task_worktree(&repo.to_string_lossy(), &info.worktree_path, true)
            .expect("remove worktree");
        assert!(!Path::new(&info.worktree_path).exists());

        let _ = std::fs::remove_dir_all(&base);
    }
}
