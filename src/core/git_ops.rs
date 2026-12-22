use crate::artifacts::ChangeKind;
use crate::platform;
use std::path::{Component, Path};
use std::process::Command;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitRepoStatus {
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    pub has_upstream: bool,
    pub stash_count: u32,
    pub staged_paths: Vec<String>,
    pub branches: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GitCmdOutput {
    pub command_display: String,
    pub success: bool,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub commit_sha: Option<String>,
    pub pr_url: Option<String>,
}

impl GitCmdOutput {
    pub fn combined_log(&self) -> String {
        let out = self.stdout.trim();
        let err = self.stderr.trim();
        match (out.is_empty(), err.is_empty()) {
            (true, true) => String::new(),
            (false, true) => out.to_string(),
            (true, false) => err.to_string(),
            (false, false) => format!("{out}\n{err}"),
        }
    }
}

fn bg_cmd(program: &str) -> Command {
    platform::background_command(program)
}

fn cmd_err(command_display: String, msg: String) -> GitCmdOutput {
    GitCmdOutput {
        command_display,
        success: false,
        exit_code: -1,
        stdout: String::new(),
        stderr: msg,
        commit_sha: None,
        pr_url: None,
    }
}

/// Fast local-only Git status query (zero network calls): reads current branch,
/// ahead/behind counts against upstream, currently staged paths, stash count, and local branches.
pub fn read_git_repo_status(cwd: &str) -> GitRepoStatus {
    let mut st = GitRepoStatus::default();

    // 1) Branch + ahead/behind + staged files in a single `git status --porcelain=v1 -b` call
    if let Ok(out) = bg_cmd("git")
        .args([
            "-C",
            cwd,
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "-b",
            "-uall",
        ])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for (idx, line) in text.lines().enumerate() {
                if idx == 0 && line.starts_with("## ") {
                    parse_porcelain_branch_header(&line[3..], &mut st);
                    continue;
                }
                if line.len() >= 4 {
                    let index_code = line.as_bytes()[0];
                    if !matches!(index_code, b' ' | b'?' | b'!') {
                        let raw_path = line[3..].trim();
                        let rel = raw_path
                            .rsplit_once(" -> ")
                            .map(|(_, dst)| dst)
                            .unwrap_or(raw_path)
                            .trim_matches('"')
                            .to_string();
                        if !rel.is_empty() {
                            st.staged_paths.push(rel);
                        }
                    }
                }
            }
        }
    }

    // 2) Stash count
    if let Ok(out) = bg_cmd("git").args(["-C", cwd, "stash", "list"]).output() {
        if out.status.success() {
            st.stash_count = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count() as u32;
        }
    }

    // 3) Local branches (capped at 40, current branch included)
    if let Ok(out) = bg_cmd("git")
        .args([
            "-C",
            cwd,
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)",
            "refs/heads",
        ])
        .output()
    {
        if out.status.success() {
            st.branches = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .take(40)
                .map(str::to_string)
                .collect();
        }
    }

    st
}

fn parse_porcelain_branch_header(header: &str, st: &mut GitRepoStatus) {
    let trimmed = header.trim();
    if let Some(rest) = trimmed.strip_prefix("No commits yet on ") {
        st.branch = rest.trim().to_string();
        return;
    }
    if let Some((left, bracket_part)) = trimmed.split_once(" [") {
        let bracket = bracket_part.trim_end_matches(']');
        for part in bracket.split(',') {
            let p = part.trim();
            if let Some(n) = p.strip_prefix("ahead ") {
                st.ahead = n.trim().parse().unwrap_or(0);
            } else if let Some(n) = p.strip_prefix("behind ") {
                st.behind = n.trim().parse().unwrap_or(0);
            }
        }
        if let Some((local, _remote)) = left.split_once("...") {
            st.branch = local.trim().to_string();
            st.has_upstream = true;
        } else {
            st.branch = left.trim().to_string();
        }
    } else if let Some((local, _remote)) = trimmed.split_once("...") {
        st.branch = local.trim().to_string();
        st.has_upstream = true;
    } else {
        st.branch = trimmed.to_string();
    }
}

/// Formats a transparent 1-line preview of the exact Git commit command that will run.
pub fn preview_commit_command(file_count: usize, message: &str, amend: bool) -> String {
    let msg_preview = if message.trim().is_empty() {
        if amend {
            ""
        } else {
            "<message>"
        }
    } else {
        message.trim()
    };
    let escaped = msg_preview.replace('"', "\\\"");
    let commit_part = if amend {
        if escaped.is_empty() {
            "git commit --amend --no-edit".to_string()
        } else {
            format!("git commit --amend -m \"{escaped}\"")
        }
    } else {
        format!("git commit -m \"{escaped}\"")
    };

    if file_count == 0 {
        commit_part
    } else if file_count == 1 {
        format!("git add <1 file> && {commit_part}")
    } else {
        format!("git add <{file_count} files> && {commit_part}")
    }
}

/// Stages ONLY the explicitly selected `rel_paths` (never blind `git add -A`) and creates a commit
/// (or amends `HEAD` when `amend == true`).
pub fn git_commit_selected(
    cwd: &str,
    rel_paths: &[String],
    message: &str,
    amend: bool,
) -> GitCmdOutput {
    let trimmed_msg = message.trim();
    let cmd_preview = preview_commit_command(rel_paths.len(), trimmed_msg, amend);
    if !amend && trimmed_msg.is_empty() {
        return GitCmdOutput {
            command_display: cmd_preview,
            success: false,
            exit_code: 1,
            stdout: String::new(),
            stderr: "Commit message cannot be empty.".to_string(),
            commit_sha: None,
            pr_url: None,
        };
    }
    if !amend && rel_paths.is_empty() {
        return GitCmdOutput {
            command_display: cmd_preview,
            success: false,
            exit_code: 1,
            stdout: String::new(),
            stderr: "Select at least one file to commit.".to_string(),
            commit_sha: None,
            pr_url: None,
        };
    }

    if !rel_paths.is_empty() {
        let mut add = bg_cmd("git");
        add.args(["-C", cwd, "add", "--"]);
        for p in rel_paths {
            add.arg(p);
        }
        let add_out = match add.output() {
            Ok(o) => o,
            Err(e) => return cmd_err(cmd_preview, format!("Failed to invoke git add: {e}")),
        };
        if !add_out.status.success() {
            return GitCmdOutput {
                command_display: cmd_preview,
                success: false,
                exit_code: add_out.status.code().unwrap_or(1),
                stdout: String::from_utf8_lossy(&add_out.stdout).to_string(),
                stderr: String::from_utf8_lossy(&add_out.stderr).to_string(),
                commit_sha: None,
                pr_url: None,
            };
        }
    }

    let mut commit = bg_cmd("git");
    commit.args(["-C", cwd, "commit"]);
    if !rel_paths.is_empty() {
        commit.arg("--only");
    }
    if amend {
        commit.arg("--amend");
        if trimmed_msg.is_empty() {
            commit.arg("--no-edit");
        } else {
            commit.args(["-m", trimmed_msg]);
        }
    } else {
        commit.args(["-m", trimmed_msg]);
    }
    if !rel_paths.is_empty() {
        commit.arg("--");
        for p in rel_paths {
            commit.arg(p);
        }
    }

    let commit_out = match commit.output() {
        Ok(o) => o,
        Err(e) => return cmd_err(cmd_preview, format!("Failed to invoke git commit: {e}")),
    };

    let stdout = String::from_utf8_lossy(&commit_out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&commit_out.stderr).to_string();
    let success = commit_out.status.success();
    let commit_sha = if success {
        bg_cmd("git")
            .args(["-C", cwd, "rev-parse", "--short", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    GitCmdOutput {
        command_display: cmd_preview,
        success,
        exit_code: commit_out
            .status
            .code()
            .unwrap_or(if success { 0 } else { 1 }),
        stdout,
        stderr,
        commit_sha,
        pr_url: None,
    }
}

/// Safely pulls upstream updates (`git pull --rebase --autostash`).
pub fn git_pull_rebase(cwd: &str) -> GitCmdOutput {
    let command_display = "git pull --rebase --autostash".to_string();
    let out = match bg_cmd("git")
        .args(["-C", cwd, "pull", "--rebase", "--autostash"])
        .output()
    {
        Ok(o) => o,
        Err(e) => return cmd_err(command_display, format!("Failed to invoke git pull: {e}")),
    };
    let success = out.status.success();
    GitCmdOutput {
        command_display,
        success,
        exit_code: out.status.code().unwrap_or(if success { 0 } else { 1 }),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        commit_sha: None,
        pr_url: None,
    }
}

/// Pushes current branch with `-u origin HEAD`.
pub fn git_push_current(cwd: &str) -> GitCmdOutput {
    let command_display = "git push -u origin HEAD".to_string();
    let out = match bg_cmd("git")
        .args(["-C", cwd, "push", "-u", "origin", "HEAD"])
        .output()
    {
        Ok(o) => o,
        Err(e) => return cmd_err(command_display, format!("Failed to invoke git push: {e}")),
    };
    let success = out.status.success();
    GitCmdOutput {
        command_display,
        success,
        exit_code: out.status.code().unwrap_or(if success { 0 } else { 1 }),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        commit_sha: None,
        pr_url: None,
    }
}

fn is_safe_relative_repo_path(rel: &str) -> bool {
    let p = Path::new(rel);
    if rel.is_empty() || p.is_absolute() {
        return false;
    }
    p.components().all(|c| {
        !matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    })
}

/// Discards local changes for the selected paths:
/// - Tracked modified/deleted/renamed files: `git restore --staged --worktree -- <paths>` (or `git checkout HEAD --`)
/// - Untracked/newly added files: unstages if needed and removes the file safely inside `cwd`.
pub fn git_discard_paths(cwd: &str, items: &[(String, ChangeKind)]) -> GitCmdOutput {
    let command_display = if items.len() == 1 {
        format!("git discard -- {}", items[0].0)
    } else {
        format!("git discard -- <{} files>", items.len())
    };
    if items.is_empty() {
        return cmd_err(command_display, "No files selected to discard.".to_string());
    }

    let mut tracked_paths: Vec<String> = Vec::new();
    let mut remove_paths: Vec<String> = Vec::new();

    for (rel, _kind) in items {
        if !is_safe_relative_repo_path(rel) {
            return cmd_err(
                command_display,
                format!("Refusing unsafe path outside repository: {rel}"),
            );
        }
        // Distinguish "not in HEAD" (exit 128 on missing path, or unborn HEAD) from git invocation/lock errors
        // so we never delete a tracked file when git itself fails.
        let cat_out = match bg_cmd("git")
            .args(["-C", cwd, "cat-file", "-e", &format!("HEAD:{rel}")])
            .output()
        {
            Ok(o) => o,
            Err(e) => {
                return cmd_err(
                    command_display,
                    format!("Failed to inspect HEAD for {rel}: {e}"),
                );
            }
        };
        if cat_out.status.success() {
            tracked_paths.push(rel.clone());
        } else {
            let cat_err = String::from_utf8_lossy(&cat_out.stderr);
            let missing_from_head = cat_err.contains("not in 'HEAD'")
                || cat_err.contains("does not exist in 'HEAD'")
                || cat_err.contains("invalid object name 'HEAD'")
                || cat_err.contains("Not a valid object name HEAD");
            if !missing_from_head {
                let ls_out = bg_cmd("git")
                    .args(["-C", cwd, "ls-files", "--error-unmatch", "--", rel])
                    .output();
                let is_tracked_in_index = ls_out.as_ref().is_ok_and(|o| o.status.success());
                if is_tracked_in_index {
                    let detail = if cat_err.trim().is_empty() {
                        format!("Refusing to delete tracked file {rel} because HEAD lookup failed")
                    } else {
                        format!("Refusing to delete tracked file {rel}: {}", cat_err.trim())
                    };
                    return cmd_err(command_display, detail);
                }
            }
            remove_paths.push(rel.clone());
        }
    }

    let mut logs: Vec<String> = Vec::new();

    if !tracked_paths.is_empty() {
        let mut restore = bg_cmd("git");
        restore.args(["-C", cwd, "checkout", "HEAD", "--"]);
        for p in &tracked_paths {
            restore.arg(p);
        }
        let out = match restore.output() {
            Ok(o) => o,
            Err(e) => return cmd_err(command_display, format!("Failed to run git checkout: {e}")),
        };
        if !out.status.success() {
            return GitCmdOutput {
                command_display,
                success: false,
                exit_code: out.status.code().unwrap_or(1),
                stdout: String::from_utf8_lossy(&out.stdout).to_string(),
                stderr: String::from_utf8_lossy(&out.stderr).to_string(),
                commit_sha: None,
                pr_url: None,
            };
        }
        logs.push(format!("Restored {} tracked file(s)", tracked_paths.len()));
    }

    if !remove_paths.is_empty() {
        // First unstage any newly staged files (`git rm --cached --ignore-unmatch -- ...`)
        let mut unstage = bg_cmd("git");
        unstage.args(["-C", cwd, "rm", "--cached", "-f", "--ignore-unmatch", "--"]);
        for p in &remove_paths {
            unstage.arg(p);
        }
        let _ = unstage.output();

        let root = Path::new(cwd);
        for rel in &remove_paths {
            let full = root.join(rel);
            if full.is_dir() {
                if let Err(e) = std::fs::remove_dir_all(&full) {
                    return cmd_err(
                        command_display,
                        format!("Failed to remove directory {rel}: {e}"),
                    );
                }
            } else if full.exists() {
                if let Err(e) = std::fs::remove_file(&full) {
                    return cmd_err(command_display, format!("Failed to remove file {rel}: {e}"));
                }
            }
        }
        logs.push(format!("Removed {} untracked file(s)", remove_paths.len()));
    }

    GitCmdOutput {
        command_display,
        success: true,
        exit_code: 0,
        stdout: logs.join("\n"),
        stderr: String::new(),
        commit_sha: None,
        pr_url: None,
    }
}

/// Stashes local changes including untracked files (`git stash push -u`).
pub fn git_stash_push(cwd: &str, message_opt: Option<&str>) -> GitCmdOutput {
    let mut cmd = bg_cmd("git");
    cmd.args(["-C", cwd, "stash", "push", "-u"]);
    let command_display = if let Some(msg) = message_opt.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.args(["-m", msg]);
        format!("git stash push -u -m \"{}\"", msg.replace('"', "\\\""))
    } else {
        "git stash push -u".to_string()
    };
    let out = match cmd.output() {
        Ok(o) => o,
        Err(e) => return cmd_err(command_display, format!("Failed to invoke git stash: {e}")),
    };
    let success = out.status.success();
    GitCmdOutput {
        command_display,
        success,
        exit_code: out.status.code().unwrap_or(if success { 0 } else { 1 }),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        commit_sha: None,
        pr_url: None,
    }
}

/// Applies and drops the top stash entry (`git stash pop`).
pub fn git_stash_pop(cwd: &str) -> GitCmdOutput {
    let command_display = "git stash pop".to_string();
    let out = match bg_cmd("git").args(["-C", cwd, "stash", "pop"]).output() {
        Ok(o) => o,
        Err(e) => {
            return cmd_err(
                command_display,
                format!("Failed to invoke git stash pop: {e}"),
            )
        }
    };
    let success = out.status.success();
    GitCmdOutput {
        command_display,
        success,
        exit_code: out.status.code().unwrap_or(if success { 0 } else { 1 }),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        commit_sha: None,
        pr_url: None,
    }
}

/// Switches to an existing local branch (`git checkout <branch>`).
pub fn git_switch_branch(cwd: &str, branch: &str) -> GitCmdOutput {
    let branch = branch.trim();
    let command_display = format!("git checkout {branch}");
    if branch.is_empty() || branch.starts_with('-') {
        return cmd_err(command_display, "Invalid branch name.".to_string());
    }
    let out = match bg_cmd("git").args(["-C", cwd, "checkout", branch]).output() {
        Ok(o) => o,
        Err(e) => {
            return cmd_err(
                command_display,
                format!("Failed to invoke git checkout: {e}"),
            )
        }
    };
    let success = out.status.success();
    GitCmdOutput {
        command_display,
        success,
        exit_code: out.status.code().unwrap_or(if success { 0 } else { 1 }),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        commit_sha: None,
        pr_url: None,
    }
}

/// Creates and switches to a new branch (`git checkout -b <branch>`).
pub fn git_create_branch(cwd: &str, branch: &str) -> GitCmdOutput {
    let branch = branch.trim();
    let command_display = format!("git checkout -b {branch}");
    if branch.is_empty() || branch.starts_with('-') || branch.contains(char::is_whitespace) {
        return cmd_err(
            command_display,
            "Branch name cannot be empty or contain spaces.".to_string(),
        );
    }
    let out = match bg_cmd("git")
        .args(["-C", cwd, "checkout", "-b", branch])
        .output()
    {
        Ok(o) => o,
        Err(e) => {
            return cmd_err(
                command_display,
                format!("Failed to invoke git checkout -b: {e}"),
            )
        }
    };
    let success = out.status.success();
    GitCmdOutput {
        command_display,
        success,
        exit_code: out.status.code().unwrap_or(if success { 0 } else { 1 }),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        commit_sha: None,
        pr_url: None,
    }
}

/// Safely merges a task worktree branch back into the main repository checkout.
/// Refuses to merge if the main repository currently has uncommitted changes so user work is never clobbered.
pub fn git_merge_worktree_to_main(repo_root: &str, wt_branch: &str) -> GitCmdOutput {
    let command_display = format!("git -C <repo> merge --no-ff {wt_branch}");
    if wt_branch.trim().is_empty() || wt_branch.starts_with('-') {
        return cmd_err(command_display, "Invalid worktree branch name.".to_string());
    }
    // Safety guard: ensure main checkout has no dirty working tree
    if let Ok(st) = bg_cmd("git")
        .args(["-C", repo_root, "status", "--porcelain"])
        .output()
    {
        if !String::from_utf8_lossy(&st.stdout).trim().is_empty() {
            return GitCmdOutput {
                command_display,
                success: false,
                exit_code: 1,
                stdout: String::new(),
                stderr: "Main repository has uncommitted changes. Commit or stash them in the main repo before merging this worktree.".to_string(),
                commit_sha: None,
                pr_url: None,
            };
        }
    }

    let out = match bg_cmd("git")
        .args(["-C", repo_root, "merge", "--no-ff", wt_branch])
        .output()
    {
        Ok(o) => o,
        Err(e) => return cmd_err(command_display, format!("Failed to invoke git merge: {e}")),
    };
    let success = out.status.success();
    let commit_sha = if success {
        bg_cmd("git")
            .args(["-C", repo_root, "rev-parse", "--short", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };
    let mut stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !success {
        let conflicts = bg_cmd("git")
            .args(["-C", repo_root, "diff", "--name-only", "--diff-filter=U"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let merge_head_exists = bg_cmd("git")
            .args(["-C", repo_root, "rev-parse", "-q", "--verify", "MERGE_HEAD"])
            .output()
            .ok()
            .is_some_and(|o| o.status.success());
        if merge_head_exists {
            let _ = bg_cmd("git")
                .args(["-C", repo_root, "merge", "--abort"])
                .output();
            if !conflicts.is_empty() {
                stderr.push_str(&format!("\nConflicting files: {conflicts}"));
            }
            stderr.push_str(
                "\nMerge conflict detected; Breso aborted the merge and left the main checkout clean. Resolve conflicts manually before retrying.",
            );
        }
    }

    GitCmdOutput {
        command_display,
        success,
        exit_code: out.status.code().unwrap_or(if success { 0 } else { 1 }),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr,
        commit_sha,
        pr_url: None,
    }
}

/// Creates a GitHub Pull Request using local `gh` CLI (`gh pr create --fill`).
pub fn gh_create_pr(cwd: &str, title_opt: Option<&str>) -> GitCmdOutput {
    let mut cmd = bg_cmd("gh");
    cmd.current_dir(cwd).args(["pr", "create", "--fill"]);
    let command_display = if let Some(t) = title_opt.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.args(["--title", t]);
        format!("gh pr create --fill --title \"{}\"", t.replace('"', "\\\""))
    } else {
        "gh pr create --fill".to_string()
    };

    let out = match cmd.output() {
        Ok(o) => o,
        Err(e) => {
            return cmd_err(
                command_display,
                format!(
                    "Failed to run `gh` CLI ({e}). Install GitHub CLI (`brew install gh`) and run `gh auth login`."
                ),
            );
        }
    };

    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let success = out.status.success();
    let pr_url = extract_first_https_url(&stdout).or_else(|| extract_first_https_url(&stderr));

    GitCmdOutput {
        command_display,
        success,
        exit_code: out.status.code().unwrap_or(if success { 0 } else { 1 }),
        stdout,
        stderr,
        commit_sha: None,
        pr_url,
    }
}

fn extract_first_https_url(text: &str) -> Option<String> {
    for tok in text.split_whitespace() {
        if tok.starts_with("https://") || tok.starts_with("http://") {
            return Some(tok.trim_end_matches(['.', ',', ')']).to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_temp_git_repo() -> (std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("breso-gitops-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cwd = dir.to_string_lossy().to_string();
        let run = |args: &[&str]| {
            let out = Command::new("git")
                .args(["-C", &cwd])
                .args(args)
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
        run(&["config", "user.email", "dev@breso.dev"]);
        run(&["config", "user.name", "Breso Dev"]);
        std::fs::write(dir.join("init.txt"), "base\n").unwrap();
        run(&["add", "init.txt"]);
        run(&["commit", "-m", "init"]);
        (dir, cwd)
    }

    #[test]
    fn commits_only_selected_files_and_supports_amend() {
        let (dir, cwd) = init_temp_git_repo();

        std::fs::write(dir.join("keep.txt"), "one\n").unwrap();
        std::fs::write(dir.join("skip.txt"), "two\n").unwrap();

        let res = git_commit_selected(&cwd, &["keep.txt".to_string()], "feat: add keep", false);
        assert!(res.success, "commit failed: {}", res.combined_log());
        assert!(res.commit_sha.is_some());

        let status = Command::new("git")
            .args(["-C", &cwd, "status", "--porcelain"])
            .output()
            .unwrap();
        let st = String::from_utf8_lossy(&status.stdout);
        assert!(!st.contains("keep.txt"));
        assert!(st.contains("skip.txt"));

        // Amend previous commit to also include skip.txt
        let amend = git_commit_selected(&cwd, &["skip.txt".to_string()], "feat: add both", true);
        assert!(amend.success, "amend failed: {}", amend.combined_log());
        let st2 = Command::new("git")
            .args(["-C", &cwd, "status", "--porcelain"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&st2.stdout).trim().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discards_tracked_and_untracked_files_and_rejects_traversal() {
        let (dir, cwd) = init_temp_git_repo();

        // Modify tracked file and create untracked file
        std::fs::write(dir.join("init.txt"), "corrupted by agent\n").unwrap();
        std::fs::write(dir.join("junk.tmp"), "unwanted\n").unwrap();

        // Reject path traversal
        let bad = git_discard_paths(&cwd, &[("../escape.txt".to_string(), ChangeKind::Added)]);
        assert!(!bad.success);

        let res = git_discard_paths(
            &cwd,
            &[
                ("init.txt".to_string(), ChangeKind::Modified),
                ("junk.tmp".to_string(), ChangeKind::Added),
            ],
        );
        assert!(res.success, "discard failed: {}", res.combined_log());
        assert_eq!(
            std::fs::read_to_string(dir.join("init.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "base\n"
        );
        assert!(!dir.join("junk.tmp").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_repo_status_stashes_switches_branches_and_merges_worktree() {
        let (dir, cwd) = init_temp_git_repo();

        // Stage a file and verify read_git_repo_status reports it
        std::fs::write(dir.join("staged.txt"), "hello\n").unwrap();
        Command::new("git")
            .args(["-C", &cwd, "add", "staged.txt"])
            .output()
            .unwrap();
        let st = read_git_repo_status(&cwd);
        assert!(!st.branch.is_empty());
        assert!(st.staged_paths.iter().any(|p| p == "staged.txt"));

        // Stash push + status count + pop
        let sp = git_stash_push(&cwd, Some("wip"));
        assert!(sp.success, "stash push failed: {}", sp.combined_log());
        assert_eq!(read_git_repo_status(&cwd).stash_count, 1);
        let pop = git_stash_pop(&cwd);
        assert!(pop.success, "stash pop failed: {}", pop.combined_log());
        assert_eq!(read_git_repo_status(&cwd).stash_count, 0);

        // Commit staged.txt on a feature branch, switch back to original, and merge
        let orig_branch = read_git_repo_status(&cwd).branch;
        let br = git_create_branch(&cwd, "feat/wt-test");
        assert!(br.success, "create branch failed: {}", br.combined_log());
        let c = git_commit_selected(&cwd, &["staged.txt".to_string()], "feat: wt", false);
        assert!(c.success);
        let sw = git_switch_branch(&cwd, &orig_branch);
        assert!(sw.success);

        // Dirty main repo refuses merge
        std::fs::write(dir.join("dirty.txt"), "x").unwrap();
        let blocked = git_merge_worktree_to_main(&cwd, "feat/wt-test");
        assert!(!blocked.success);
        let _ = std::fs::remove_file(dir.join("dirty.txt"));

        // Clean main repo merges cleanly
        let merged = git_merge_worktree_to_main(&cwd, "feat/wt-test");
        assert!(merged.success, "merge failed: {}", merged.combined_log());
        assert!(dir.join("staged.txt").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_conflict_is_aborted_and_reports_conflicting_files() {
        let (dir, cwd) = init_temp_git_repo();
        let run = |args: &[&str]| {
            let out = Command::new("git")
                .args(["-C", &cwd])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        // Create a conflicting branch from the initial commit.
        run(&["checkout", "-b", "feat/conflict"]);
        std::fs::write(dir.join("init.txt"), "branch change\n").unwrap();
        run(&["add", "init.txt"]);
        run(&["commit", "-m", "branch change"]);
        run(&["checkout", "-"]);
        std::fs::write(dir.join("init.txt"), "main change\n").unwrap();
        run(&["add", "init.txt"]);
        run(&["commit", "-m", "main change"]);

        let merged = git_merge_worktree_to_main(&cwd, "feat/conflict");
        assert!(!merged.success);
        assert!(
            merged.stderr.contains("Conflicting files: init.txt"),
            "stderr should name conflict: {}",
            merged.stderr
        );
        assert!(
            merged.stderr.contains("aborted the merge"),
            "stderr should explain abort: {}",
            merged.stderr
        );
        // Merge must not be left in progress and main checkout must be clean.
        let merge_head = Command::new("git")
            .args(["-C", &cwd, "rev-parse", "-q", "--verify", "MERGE_HEAD"])
            .output()
            .unwrap();
        assert!(!merge_head.status.success(), "MERGE_HEAD should be gone");
        let status = Command::new("git")
            .args(["-C", &cwd, "status", "--porcelain"])
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&status.stdout).trim().is_empty(),
            "main checkout should be clean after aborted merge"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_porcelain_ahead_behind_header_and_rejects_empty_message() {
        let mut st = GitRepoStatus::default();
        parse_porcelain_branch_header("feat/api...origin/feat/api [ahead 3, behind 1]", &mut st);
        assert_eq!(st.branch, "feat/api");
        assert!(st.has_upstream);
        assert_eq!(st.ahead, 3);
        assert_eq!(st.behind, 1);

        let res = git_commit_selected("/tmp", &["a.rs".to_string()], "   ", false);
        assert!(!res.success);
        assert!(res.stderr.contains("empty"));
    }
}
