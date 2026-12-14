use crate::platform;
use std::process::Command;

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

/// Formats a transparent 1-line preview of the exact Git commit command that will run.
pub fn preview_commit_command(file_count: usize, message: &str) -> String {
    let msg_preview = if message.trim().is_empty() {
        "<message>"
    } else {
        message.trim()
    };
    let escaped = msg_preview.replace('"', "\\\"");
    if file_count == 0 {
        format!("git commit -m \"{escaped}\"")
    } else if file_count == 1 {
        format!("git add <1 file> && git commit -m \"{escaped}\"")
    } else {
        format!("git add <{file_count} files> && git commit -m \"{escaped}\"")
    }
}

/// Stages ONLY the explicitly selected `rel_paths` (never blind `git add -A`) and creates a commit.
pub fn git_commit_selected(cwd: &str, rel_paths: &[String], message: &str) -> GitCmdOutput {
    let trimmed_msg = message.trim();
    let cmd_preview = preview_commit_command(rel_paths.len(), trimmed_msg);
    if trimmed_msg.is_empty() {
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
    if rel_paths.is_empty() {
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

    let mut add = bg_cmd("git");
    add.args(["-C", cwd, "add", "--"]);
    for p in rel_paths {
        add.arg(p);
    }
    let add_out = match add.output() {
        Ok(o) => o,
        Err(e) => {
            return GitCmdOutput {
                command_display: cmd_preview,
                success: false,
                exit_code: -1,
                stdout: String::new(),
                stderr: format!("Failed to invoke git add: {e}"),
                commit_sha: None,
                pr_url: None,
            };
        }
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

    let commit_out = match bg_cmd("git")
        .args(["-C", cwd, "commit", "-m", trimmed_msg])
        .output()
    {
        Ok(o) => o,
        Err(e) => {
            return GitCmdOutput {
                command_display: cmd_preview,
                success: false,
                exit_code: -1,
                stdout: String::new(),
                stderr: format!("Failed to invoke git commit: {e}"),
                commit_sha: None,
                pr_url: None,
            };
        }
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

/// Pushes current branch with `-u origin HEAD`.
pub fn git_push_current(cwd: &str) -> GitCmdOutput {
    let command_display = "git push -u origin HEAD".to_string();
    let out = match bg_cmd("git")
        .args(["-C", cwd, "push", "-u", "origin", "HEAD"])
        .output()
    {
        Ok(o) => o,
        Err(e) => {
            return GitCmdOutput {
                command_display,
                success: false,
                exit_code: -1,
                stdout: String::new(),
                stderr: format!("Failed to invoke git push: {e}"),
                commit_sha: None,
                pr_url: None,
            };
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
            return GitCmdOutput {
                command_display,
                success: false,
                exit_code: -1,
                stdout: String::new(),
                stderr: format!(
                    "Failed to run `gh` CLI ({e}). Install GitHub CLI (`brew install gh`) and run `gh auth login`."
                ),
                commit_sha: None,
                pr_url: None,
            };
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

    #[test]
    fn commits_only_selected_files_and_leaves_unselected_unstaged() {
        let dir = std::env::temp_dir().join(format!("breso-gitops-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cwd = dir.to_string_lossy().to_string();

        let run = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        run(&["init"]);
        run(&["config", "user.email", "test@breso.dev"]);
        run(&["config", "user.name", "Breso Test"]);
        std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
        std::fs::write(dir.join("b.txt"), "secret\n").unwrap();

        let res = git_commit_selected(&cwd, &["a.txt".to_string()], "feat: add a");
        assert!(res.success, "commit failed: {}", res.stderr);
        assert!(res.commit_sha.is_some());
        assert!(res.command_display.contains("git add <1 file>"));

        // Verify b.txt is still untracked (not accidentally staged by git add -A)
        let st = Command::new("git")
            .args(["-C", &cwd, "status", "--porcelain"])
            .output()
            .unwrap();
        let st_str = String::from_utf8_lossy(&st.stdout);
        assert!(st_str.contains("?? b.txt"));
        assert!(!st_str.contains("a.txt"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_empty_message_with_clear_error() {
        let res = git_commit_selected("/tmp", &["a.txt".to_string()], "   ");
        assert!(!res.success);
        assert!(res.stderr.contains("empty"));
    }
}
