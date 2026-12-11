use std::fs;
use std::path::Path;

/// Reads the current Git branch for `project_path` without spawning a subprocess
/// on standard repositories. Returns `None` if not a Git repo.
pub fn read_git_branch(project_path: &str) -> Option<String> {
    let mut current = Path::new(project_path);

    loop {
        let dot_git = current.join(".git");
        if dot_git.is_dir() {
            return parse_head_file(&dot_git.join("HEAD"));
        }
        if dot_git.is_file() {
            // Git worktree or submodule: `.git` contains `gitdir: <path>`
            let content = fs::read_to_string(&dot_git).ok()?;
            let gitdir_str = content.trim().strip_prefix("gitdir:")?.trim();
            let gitdir_path = if Path::new(gitdir_str).is_absolute() {
                Path::new(gitdir_str).to_path_buf()
            } else {
                current.join(gitdir_str)
            };
            return parse_head_file(&gitdir_path.join("HEAD"));
        }

        let parent = current.parent()?;
        current = parent;
    }
}

fn parse_head_file(head_path: &Path) -> Option<String> {
    let raw = fs::read_to_string(head_path).ok()?;
    let trimmed = raw.trim();
    if let Some(ref_name) = trimmed.strip_prefix("ref: refs/heads/") {
        Some(ref_name.to_string())
    } else if let Some(ref_name) = trimmed.strip_prefix("ref: ") {
        Some(ref_name.to_string())
    } else if trimmed.chars().count() >= 7 {
        Some(trimmed.chars().take(7).collect())
    } else {
        None
    }
}
