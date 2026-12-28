use crate::platform;
use percent_encoding::percent_decode_str;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_CAPTURED_LINKS: usize = 200;
const MAX_CAPTURED_FILES: usize = 150;
const MAX_GIT_CHANGES: usize = 200;
const MAX_PREVIEW_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkCategory {
    /// High-signal deliverable / preview / PR / doc links (Feishu, PR/MR, localhost, preview deployments, docs)
    Output,
    /// General cited / reference URLs
    Reference,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedLink {
    pub url: String,
    pub host: String,
    pub path_summary: String,
    pub category: LinkCategory,
    pub seen_count: u32,
    pub last_seen_seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedFile {
    pub path: String,
    pub display: String,
    pub filename: String,
    pub dir_part: String,
    pub mtime_secs: u64,
    pub last_seen_seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChangeKind {
    Added,
    Modified,
    Renamed,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitFileChange {
    pub status: String,
    pub kind: ChangeKind,
    pub rel_path: String,
    pub filename: String,
    pub dir_part: String,
    pub abs_path: String,
    pub mtime_secs: u64,
}

#[derive(Clone, Debug)]
pub struct DirEntryInfo {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

#[derive(Clone, Debug)]
pub struct FilePreview {
    pub path: String,
    pub name: String,
    pub content: String,
    pub truncated: bool,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceFileActivity {
    pub is_git_repo: bool,
    /// Clean Git working-tree changes (UTF-8, noise filtered; includes deletions for Code Review)
    pub git_changes: Vec<GitFileChange>,
    /// Files created or modified on disk at/after `session_started_at` (works in BOTH Git & non-Git folders)
    pub session_fs_files: Vec<GitFileChange>,
    /// Recently modified clean files in the folder (graceful fallback in `Changes` when `!is_git_repo`)
    pub recent_folder_files: Vec<GitFileChange>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    Header,
    Hunk,
    Added,
    Removed,
    Context,
}

#[derive(Clone, Debug)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct FileDiffPreview {
    pub name: String,
    pub rel_path: String,
    pub abs_path: String,
    pub kind: ChangeKind,
    pub additions: usize,
    pub deletions: usize,
    pub lines: Vec<DiffLine>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SessionArtifactsSnapshot {
    pub links: Vec<CapturedLink>,
    pub mentioned_files: Vec<CapturedFile>,
}

/// Real-time extractor that inspects raw PTY output chunks (stripping ANSI escapes)
/// to collect deliverable/reference links and verified local files (including `file://` URIs).
#[derive(Default)]
pub struct SessionArtifactTracker {
    carry: String,
    carry_scanned_bytes: usize,
    seq: u64,
    links: Vec<CapturedLink>,
    link_set: HashSet<String>,
    files: Vec<CapturedFile>,
    file_set: HashSet<String>,
    cached_cwd_key: String,
    cached_cwd_canon: PathBuf,
    /// Short-lived cache avoiding repeated `stat` + `canonicalize` calls on hot PTY streams.
    stat_cache: HashMap<PathBuf, Option<(PathBuf, u64)>>,
}

impl SessionArtifactTracker {
    pub fn snapshot(&self) -> SessionArtifactsSnapshot {
        SessionArtifactsSnapshot {
            links: self.links.clone(),
            mentioned_files: self.files.clone(),
        }
    }

    pub fn count(&self) -> usize {
        self.links.len() + self.files.len()
    }

    fn cwd_canon(&mut self, cwd: &str) -> PathBuf {
        if self.cached_cwd_key != cwd {
            self.cached_cwd_key = cwd.to_string();
            self.cached_cwd_canon =
                platform::canonicalize_clean(Path::new(cwd)).unwrap_or_else(|_| PathBuf::from(cwd));
            self.stat_cache.clear();
        }
        self.cached_cwd_canon.clone()
    }

    /// Ingest raw PTY bytes; returns `true` if any new link or file was discovered.
    pub fn ingest(&mut self, chunk: &[u8], cwd: &str) -> bool {
        let mut changed = false;

        // 1) Extract OSC 8 hyperlinks directly (`\x1b]8;params;URI(\x07|\x1b\\)`), lossy-safe for split UTF-8
        let lossy_raw = String::from_utf8_lossy(chunk);
        for uri in extract_osc8_uris(&lossy_raw) {
            if let Some(local_path) = parse_file_uri(&uri) {
                if self.record_verified_file(&local_path, cwd, true) {
                    changed = true;
                }
            } else if self.record_link(&uri) {
                changed = true;
            }
        }

        // 2) Strip ANSI control sequences into plain text, advancing a cursor to avoid O(N^2) rescans
        let stripped = strip_ansi_lossy(chunk);
        self.carry.push_str(&stripped);

        let process_upto = self.carry.rfind(['\n', '\r']).map(|i| i + 1).unwrap_or(0);
        if process_upto > 0 {
            let scan_start = self.carry_scanned_bytes.min(process_upto);
            let complete: String = self.carry.drain(..process_upto).collect();
            self.carry_scanned_bytes = 0;
            if scan_start < complete.len() && self.scan_plain_text(&complete[scan_start..], cwd) {
                changed = true;
            }
        } else if self.carry.len() > self.carry_scanned_bytes + 24 {
            let unscanned = &self.carry[self.carry_scanned_bytes..];
            if let Some((rel_ws, ch)) = unscanned
                .char_indices()
                .rev()
                .find(|(_, c)| c.is_whitespace())
            {
                let end = self.carry_scanned_bytes + rel_ws + ch.len_utf8();
                let slice = self.carry[self.carry_scanned_bytes..end].to_string();
                self.carry_scanned_bytes = end;
                if self.scan_plain_text(&slice, cwd) {
                    changed = true;
                }
            }
        }

        if self.carry.len() > 2048 {
            let cut = self.carry.len() - 512;
            let mut safe = cut;
            while safe < self.carry.len() && !self.carry.is_char_boundary(safe) {
                safe += 1;
            }
            self.carry.drain(..safe);
            self.carry_scanned_bytes = self.carry_scanned_bytes.saturating_sub(safe);
        }

        changed
    }

    fn scan_plain_text(&mut self, text: &str, cwd: &str) -> bool {
        let mut changed = false;
        let cwd_path = Path::new(cwd);

        // 1) Scheme-based extraction catches URLs & file:// URIs embedded in Markdown `[label](url)`,
        //    CJK sentences (`链接：https://...，请看`), `key=https://...`, and TUI box borders (`│url│`).
        for (_s, _e, url) in extract_urls_from_text(text) {
            if is_safe_http_url(&url) {
                if self.record_link(&url) {
                    changed = true;
                }
            } else if url.starts_with("file://") || url.starts_with("FILE://") {
                if let Some(local_path) = parse_file_uri(&url) {
                    if self.record_verified_file(&local_path, cwd, true) {
                        changed = true;
                    }
                }
            }
        }

        // 2) Token scan for bare local file paths (relative or absolute, with optional :line:col)
        for raw_token in text.split_whitespace() {
            let token = clean_token_edges(raw_token);
            if token.len() < 4
                || is_safe_http_url(token)
                || token.starts_with("file://")
                || token.starts_with("FILE://")
            {
                continue;
            }

            let path_candidate = strip_line_col_suffix(token);
            if looks_like_local_file_path(path_candidate) {
                let candidate_path = if is_absolute_path_str(path_candidate) {
                    PathBuf::from(path_candidate)
                } else {
                    cwd_path.join(path_candidate)
                };
                if self.record_verified_file(&candidate_path, cwd, false) {
                    changed = true;
                }
            }
        }
        changed
    }

    fn record_verified_file(
        &mut self,
        candidate_path: &Path,
        cwd: &str,
        explicit_file_uri: bool,
    ) -> bool {
        if self.stat_cache.len() > 512 {
            self.stat_cache.clear();
        }
        let cached = if let Some(entry) = self.stat_cache.get(candidate_path) {
            entry.clone()
        } else {
            let resolved = fs::metadata(candidate_path).ok().and_then(|meta| {
                if !meta.is_file() {
                    return None;
                }
                let abs_buf = platform::canonicalize_clean(candidate_path)
                    .unwrap_or_else(|_| candidate_path.to_path_buf());
                let mtime_secs = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                Some((abs_buf, mtime_secs))
            });
            self.stat_cache
                .insert(candidate_path.to_path_buf(), resolved.clone());
            resolved
        };
        let Some((abs_buf, mtime_secs)) = cached else {
            return false;
        };
        let abs = abs_buf.to_string_lossy().to_string();

        let cwd_canon = self.cwd_canon(cwd);
        let rel_inside_cwd = abs_buf
            .strip_prefix(&cwd_canon)
            .ok()
            .map(|p| p.to_string_lossy().to_string())
            .filter(|s| !s.is_empty());

        if !explicit_file_uri {
            let Some(ref rel) = rel_inside_cwd else {
                return false;
            };
            if is_noise_workspace_path(rel) {
                return false;
            }
        } else if is_noise_filename(
            abs_buf
                .file_name()
                .map(|n| n.to_string_lossy())
                .as_deref()
                .unwrap_or(""),
        ) {
            return false;
        }

        let display = rel_inside_cwd.unwrap_or_else(|| {
            abs_buf
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| abs.clone())
        });
        self.record_file(abs, display, mtime_secs)
    }

    pub fn clear_links(&mut self) {
        self.links.clear();
        self.link_set.clear();
    }

    fn record_link(&mut self, raw_url: &str) -> bool {
        let url = clean_url_edges(raw_url);
        if !is_safe_http_url(&url) || url.len() < 11 {
            return false;
        }
        // Ignore Breso's internal loopback hook receiver
        if url.starts_with("http://127.0.0.1:") && url.contains("/hook?") {
            return false;
        }
        let (host, path_summary) = parse_host_and_path(&url);
        if is_noise_url(&host, &url) {
            return false;
        }
        self.seq = self.seq.saturating_add(1);
        let seq = self.seq;

        if !self.link_set.insert(url.clone()) {
            if let Some(pos) = self.links.iter().position(|l| l.url == url) {
                let mut item = self.links.remove(pos);
                item.seen_count = item.seen_count.saturating_add(1);
                item.last_seen_seq = seq;
                self.links.insert(0, item);
                return pos > 0;
            }
            return false;
        }

        let category = classify_link(&url, &host);
        self.links.insert(
            0,
            CapturedLink {
                url,
                host,
                path_summary,
                category,
                seen_count: 1,
                last_seen_seq: seq,
            },
        );
        if self.links.len() > MAX_CAPTURED_LINKS {
            if let Some(old) = self.links.pop() {
                self.link_set.remove(&old.url);
            }
        }
        true
    }

    fn record_file(&mut self, abs: String, display: String, mtime_secs: u64) -> bool {
        self.seq = self.seq.saturating_add(1);
        let seq = self.seq;
        let (filename, dir_part) = split_filename_and_dir(&display);

        if !self.file_set.insert(abs.clone()) {
            if let Some(pos) = self.files.iter().position(|f| f.path == abs) {
                let mut item = self.files.remove(pos);
                item.mtime_secs = mtime_secs;
                item.last_seen_seq = seq;
                self.files.insert(0, item);
                return pos > 0;
            }
            return false;
        }
        self.files.insert(
            0,
            CapturedFile {
                path: abs,
                display,
                filename,
                dir_part,
                mtime_secs,
                last_seen_seq: seq,
            },
        );
        if self.files.len() > MAX_CAPTURED_FILES {
            if let Some(old) = self.files.pop() {
                self.file_set.remove(&old.path);
            }
        }
        true
    }
}

/// Filters out boilerplate XML/schema/namespace URLs commonly printed in build logs or SVG/plist outputs.
pub fn is_noise_url(host: &str, url: &str) -> bool {
    let h = host.to_ascii_lowercase();
    let u = url.to_ascii_lowercase();
    h == "www.w3.org"
        || h == "w3.org"
        || h == "json-schema.org"
        || h == "schemas.microsoft.com"
        || h == "schemas.openxmlformats.org"
        || h == "schemas.xmlsoap.org"
        || h == "purl.org"
        || h == "www.apple.com" && u.contains("/dtds/")
}

fn host_without_port(host: &str) -> String {
    let trimmed = host.trim().to_ascii_lowercase();
    if let Some(bracketed) = trimmed.strip_prefix('[') {
        if let Some((ip, _)) = bracketed.split_once(']') {
            return ip.to_string();
        }
    }
    if let Some((h, port)) = trimmed.rsplit_once(':') {
        if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
            return h.to_string();
        }
    }
    trimmed
}

/// Returns true for local development server hosts (`localhost:3000`, `127.0.0.1:5173`, `0.0.0.0:8080`, `[::1]:3000`, `*.local`).
pub fn is_local_dev_server_host(host: &str) -> bool {
    let h = host_without_port(host);
    h == "localhost"
        || h == "127.0.0.1"
        || h == "0.0.0.0"
        || h == "::1"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
}

/// Classifies URLs into high-signal Deliverable/Output links (docs, PR/MR, local/preview apps)
/// vs general reference citations.
pub fn classify_link(url: &str, host: &str) -> LinkCategory {
    let h = host_without_port(host);
    let u = url.to_ascii_lowercase();

    // Local dev servers / preview deployments
    if is_local_dev_server_host(&h)
        || h.ends_with(".vercel.app")
        || h.ends_with(".netlify.app")
        || h.ends_with(".pages.dev")
        || h.ends_with(".aiforce.cloud")
        || h.ends_with(".ngrok.io")
        || h.ends_with(".ngrok-free.app")
        || h.ends_with(".trycloudflare.com")
    {
        return LinkCategory::Output;
    }

    // Collaborative docs / specs / spreadsheets / whiteboards / slides
    if h.contains("feishu.cn")
        || h.contains("larkoffice.com")
        || h.contains("larksuite.com")
        || h.contains("notion.so")
        || h.contains("notion.site")
        || h.contains("docs.google.com")
        || h.contains("figma.com")
        || h.contains("linear.app")
        || h.contains("yuque.com")
    {
        return LinkCategory::Output;
    }

    // Code review / PR / MR / Issue / Release artifacts
    if u.contains("/pull/")
        || u.contains("/merge_requests/")
        || u.contains("/commit/")
        || u.contains("/issues/")
        || u.contains("/releases/")
        || u.contains("/actions/runs/")
    {
        return LinkCategory::Output;
    }

    LinkCategory::Reference
}

fn parse_host_and_path(url: &str) -> (String, String) {
    if let Ok(parsed) = url::Url::parse(url) {
        let host = match parsed.port() {
            Some(port) => format!("{}:{port}", parsed.host_str().unwrap_or("link")),
            None => parsed.host_str().unwrap_or("link").to_string(),
        };
        let path = parsed.path().trim_end_matches('/');
        let summary = if path.is_empty() || path == "/" {
            parsed.query().map(|q| format!("?{q}")).unwrap_or_default()
        } else {
            path.to_string()
        };
        (host, summary)
    } else {
        ("link".to_string(), url.to_string())
    }
}

pub fn parse_file_uri(raw: &str) -> Option<PathBuf> {
    let trimmed = clean_url_edges(raw);
    let without_anchor = trimmed.split(['#', '?']).next().unwrap_or(&trimmed);
    if let Some(norm) = platform::normalize_file_uri_path(without_anchor, cfg!(windows)) {
        return Some(PathBuf::from(norm));
    }
    let rest = without_anchor.strip_prefix("file://")?;
    let without_host = rest.strip_prefix("localhost").unwrap_or(rest);
    if !without_host.starts_with('/') {
        return None;
    }
    let decoded = percent_decode_str(without_host).decode_utf8_lossy();
    Some(PathBuf::from(decoded.as_ref()))
}

fn is_absolute_path_str(s: &str) -> bool {
    s.starts_with('/')
        || (s.len() >= 3
            && s.as_bytes()[0].is_ascii_alphabetic()
            && s.as_bytes()[1] == b':'
            && (s.as_bytes()[2] == b'\\' || s.as_bytes()[2] == b'/'))
}

pub fn is_safe_http_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.starts_with("http://") || trimmed.starts_with("https://")
}

pub fn clean_url_edges(raw: &str) -> String {
    let mut s = raw
        .trim()
        .trim_start_matches([
            '(', '[', '{', '<', '"', '\'', '`', '（', '【', '《', '「', '『',
        ])
        .to_string();
    while let Some(last) = s.chars().last() {
        let should_strip = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | '`' | '>' | '，' | '。' | '；'
            | '：' | '！' | '？' | '、' | '）' | '】' | '》' | '」' | '』' => true,
            ')' => s.matches(')').count() > s.matches('(').count(),
            ']' => s.matches(']').count() > s.matches('[').count(),
            '}' => s.matches('}').count() > s.matches('{').count(),
            _ => false,
        };
        if should_strip {
            s.pop();
        } else {
            break;
        }
    }
    s
}

/// Returns `true` for characters that can legitimately appear inside an unquoted URL/URI body.
/// Stops at whitespace, quotes, angle brackets, CJK full-width punctuation, and TUI box-drawing borders.
pub fn is_url_body_char(c: char) -> bool {
    if c.is_whitespace() || c.is_control() {
        return false;
    }
    if matches!(
        c,
        '"' | '\''
            | '<'
            | '>'
            | '`'
            | '，'
            | '。'
            | '；'
            | '：'
            | '！'
            | '？'
            | '、'
            | '（'
            | '）'
            | '【'
            | '】'
            | '《'
            | '》'
            | '「'
            | '」'
            | '『'
            | '』'
            | '“'
            | '”'
            | '‘'
            | '’'
    ) {
        return false;
    }
    // Stop at Unicode box-drawing (`U+2500..=U+257F`) and block elements (`U+2580..=U+259F`) used by TUI panels
    let code = c as u32;
    !(0x2500..=0x259F).contains(&code)
}

/// Extract all `https://`, `http://`, and `file://` spans (`(byte_start, byte_end, cleaned_url)`)
/// from arbitrary text — including Markdown `[label](url)`, CJK prose, `key=url`, and TUI box frames.
pub fn extract_urls_from_text(text: &str) -> Vec<(usize, usize, String)> {
    let mut results = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &text[i..];
        let scheme_len = if rest.starts_with("https://") {
            8
        } else if rest.starts_with("http://") || rest.starts_with("file://") {
            7
        } else {
            // Advance by one UTF-8 character
            let ch_len = rest.chars().next().map_or(1, char::len_utf8);
            i += ch_len;
            continue;
        };

        let mut end = i + scheme_len;
        for (rel_idx, ch) in text[i + scheme_len..].char_indices() {
            if !is_url_body_char(ch) {
                break;
            }
            end = i + scheme_len + rel_idx + ch.len_utf8();
        }

        let raw_slice = &text[i..end];
        let cleaned = clean_url_edges(raw_slice);
        let clean_end = i + cleaned.len();
        if cleaned.len() > scheme_len + 2 {
            results.push((i, clean_end, cleaned));
        }
        i = end.max(i + scheme_len);
    }
    results
}

fn clean_token_edges(raw: &str) -> &str {
    raw.trim_matches(|c: char| {
        matches!(
            c,
            '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | '`' | ',' | ';' | '*'
        )
    })
}

fn strip_line_col_suffix(token: &str) -> &str {
    let mut s = token;
    for _ in 0..2 {
        if let Some((prefix, tail)) = s.rsplit_once(':') {
            if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
                s = prefix;
                continue;
            }
        }
        break;
    }
    s
}

fn looks_like_local_file_path(s: &str) -> bool {
    if s.len() < 3 || s.len() > 260 || s.contains("://") || s.contains('\0') {
        return false;
    }
    if s.starts_with('-') {
        return false;
    }
    let has_slash = s.contains('/') || s.contains('\\');
    let has_ext = s
        .rsplit_once('.')
        .map(|(stem, ext)| {
            !stem.is_empty()
                && (1..=8).contains(&ext.len())
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
        })
        .unwrap_or(false);
    has_slash || has_ext
}

fn extract_osc8_uris(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(pos) = rest.find("\x1b]8;") {
        let after = &rest[pos + 4..];
        let Some(semi) = after.find(';') else {
            break;
        };
        let uri_start = &after[semi + 1..];
        let end_idx = uri_start
            .find('\x07')
            .into_iter()
            .chain(uri_start.find("\x1b\\"))
            .min();
        let Some(end) = end_idx else {
            break;
        };
        let uri = uri_start[..end].trim();
        if is_safe_http_url(uri) || uri.starts_with("file://") {
            out.push(uri.to_string());
        }
        rest = &uri_start[end + 1..];
    }
    out
}

pub fn strip_ansi_lossy(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    let mut prev_esc = false;
                    for c in chars.by_ref() {
                        if c == '\x07' || (prev_esc && c == '\\') {
                            break;
                        }
                        prev_esc = c == '\x1b';
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else if !ch.is_control() || ch == '\n' || ch == '\r' || ch == '\t' {
            out.push(ch);
        }
    }
    out
}

fn split_filename_and_dir(rel: &str) -> (String, String) {
    match rel.rsplit_once(['/', '\\']) {
        Some((dir, name)) => (name.to_string(), dir.replace('\\', "/")),
        None => (rel.to_string(), String::new()),
    }
}

/// Returns `true` for hidden tool/IDE/cache directories, lockfiles, and build/temp artifacts
/// that should never pollute the user-facing Outputs panel.
pub fn is_noise_workspace_path(rel_path: &str) -> bool {
    const NOISE_DIRS: &[&str] = &[
        "node_modules",
        "target",
        "dist",
        "build",
        "out",
        "coverage",
        "__pycache__",
        "vendor",
        "Pods",
        "DerivedData",
    ];
    let normalized = rel_path.replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return true;
    }
    for (idx, part) in parts.iter().enumerate() {
        let is_last = idx + 1 == parts.len();
        // Skip ALL dot-directories (.qoder/, .helixharness/, .pnpm-store/, .claude/, .next/, etc.)
        if !is_last && part.starts_with('.') {
            return true;
        }
        if !is_last && NOISE_DIRS.contains(part) {
            return true;
        }
        if is_last {
            if part.starts_with('.') {
                return true;
            }
            if is_noise_filename(part) {
                return true;
            }
        }
    }
    false
}

fn is_noise_filename(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".ds_store"
            | "thumbs.db"
            | "cargo.lock"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "bun.lock"
            | "bun.lockb"
            | "poetry.lock"
            | "uv.lock"
            | "composer.lock"
            | "gemfile.lock"
            | "go.sum"
            | "flake.lock"
    ) {
        return true;
    }
    const NOISE_EXTS: &[&str] = &[
        ".lock", ".pid", ".swp", ".swo", ".tmp", ".temp", ".bak", ".orig", ".pyc", ".pyo",
        ".class", ".o", ".a", ".so", ".dylib", ".dll", ".exe", ".db", ".db-wal", ".db-shm",
        ".sqlite", ".sqlite3", ".log",
    ];
    NOISE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

/// Reads both Git working-tree state (when inside a Git repo) and session-scoped filesystem writes
/// (working seamlessly in Git repos, `.gitignore`d output folders, and non-Git directories alike).
pub fn read_workspace_file_activity(cwd: &str, session_started_at: u64) -> WorkspaceFileActivity {
    let cwd_path = Path::new(cwd);
    if !cwd_path.is_dir() {
        return WorkspaceFileActivity::default();
    }

    let git_output = platform::background_command("git")
        .args([
            "-C",
            cwd,
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain",
            "-uall",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success());

    let Some(output) = git_output else {
        // Non-Git directory: single bounded scan feeds both Session Files and Recently Modified fallback
        let recent_folder_files = scan_recent_workspace_files(cwd_path, None, 80);
        let session_fs_files = if session_started_at > 0 {
            recent_folder_files
                .iter()
                .filter(|f| f.mtime_secs >= session_started_at)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        return WorkspaceFileActivity {
            is_git_repo: false,
            git_changes: Vec::new(),
            session_fs_files,
            recent_folder_files,
        };
    };

    let root = platform::background_command("git")
        .args(["-C", cwd, "rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| cwd_path.to_path_buf());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut git_changes = Vec::new();
    for line in stdout.lines() {
        if line.len() < 4 {
            continue;
        }
        let code = line[..2].trim().to_string();
        let status = if code.is_empty() {
            "M".to_string()
        } else {
            code
        };
        let kind = match status.as_str() {
            "??" | "A" | "AM" => ChangeKind::Added,
            "D" | "AD" | "DD" => ChangeKind::Deleted,
            "R" | "RM" => ChangeKind::Renamed,
            _ => ChangeKind::Modified,
        };

        let raw_path = line[3..].trim();
        let rel = raw_path
            .rsplit_once(" -> ")
            .map(|(_, dst)| dst)
            .unwrap_or(raw_path)
            .trim_matches('"')
            .to_string();

        if is_noise_workspace_path(&rel) {
            continue;
        }

        let abs_path_buf = root.join(&rel);
        let mtime_secs = if kind == ChangeKind::Deleted {
            0
        } else {
            let Ok(meta) = fs::metadata(&abs_path_buf) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            meta.modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0)
        };
        let abs = platform::canonicalize_clean(&abs_path_buf)
            .unwrap_or(abs_path_buf)
            .to_string_lossy()
            .to_string();
        let (filename, dir_part) = split_filename_and_dir(&rel);
        git_changes.push(GitFileChange {
            status,
            kind,
            rel_path: rel,
            filename,
            dir_part,
            abs_path: abs,
            mtime_secs,
        });
    }

    // Sort BEFORE truncating so newest generated/modified files are never dropped by alphabetical order
    git_changes.sort_by(|a, b| {
        b.mtime_secs
            .cmp(&a.mtime_secs)
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    git_changes.truncate(MAX_GIT_CHANGES);

    // Build session_fs_files from (1) live session git changes (excluding Deleted) +
    // (2) bounded shallow FS scan so gitignored generated outputs (reports/images) are also captured
    let mut session_fs_files: Vec<GitFileChange> = Vec::new();
    let mut seen_abs: HashSet<String> = HashSet::new();
    if session_started_at > 0 {
        for ch in &git_changes {
            if ch.kind != ChangeKind::Deleted
                && ch.mtime_secs >= session_started_at
                && seen_abs.insert(ch.abs_path.clone())
            {
                session_fs_files.push(ch.clone());
            }
        }
        for fs_file in scan_recent_workspace_files(cwd_path, Some(session_started_at), 60) {
            if seen_abs.insert(fs_file.abs_path.clone()) {
                session_fs_files.push(fs_file);
            }
        }
        session_fs_files.sort_by(|a, b| {
            b.mtime_secs
                .cmp(&a.mtime_secs)
                .then_with(|| a.kind.cmp(&b.kind))
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
    }

    WorkspaceFileActivity {
        is_git_repo: true,
        git_changes,
        session_fs_files,
        recent_folder_files: Vec::new(),
    }
}

/// Produces a clean, syntax-categorized Unified Diff for a changed file in a Git repository.
/// For newly untracked files (which `git diff HEAD` does not cover), synthesizes an all-added green diff.
pub fn read_git_file_diff(
    cwd: &str,
    rel_path: &str,
    abs_path: &str,
    kind: ChangeKind,
) -> Result<FileDiffPreview, String> {
    const MAX_DIFF_LINES: usize = 1200;
    let name = Path::new(rel_path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| rel_path.to_string());

    let try_git_diff = |args: &[&str]| -> Option<String> {
        let out = platform::background_command("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if text.trim().is_empty() {
            None
        } else {
            Some(text)
        }
    };

    let raw_diff = try_git_diff(&[
        "-C",
        cwd,
        "-c",
        "core.quotepath=false",
        "diff",
        "--no-color",
        "HEAD",
        "--",
        rel_path,
    ])
    .or_else(|| {
        try_git_diff(&[
            "-C",
            cwd,
            "-c",
            "core.quotepath=false",
            "diff",
            "--no-color",
            "--cached",
            "--",
            rel_path,
        ])
    })
    .or_else(|| {
        try_git_diff(&[
            "-C",
            cwd,
            "-c",
            "core.quotepath=false",
            "diff",
            "--no-color",
            "--",
            rel_path,
        ])
    });

    if let Some(diff_text) = raw_diff {
        let mut lines = Vec::new();
        let mut additions = 0usize;
        let mut deletions = 0usize;
        let mut truncated = false;
        for raw_line in diff_text.lines() {
            if lines.len() >= MAX_DIFF_LINES {
                truncated = true;
                break;
            }
            let line_kind = if raw_line.starts_with("@@") {
                DiffLineKind::Hunk
            } else if raw_line.starts_with("diff --git")
                || raw_line.starts_with("index ")
                || raw_line.starts_with("--- ")
                || raw_line.starts_with("+++ ")
                || raw_line.starts_with("new file")
                || raw_line.starts_with("deleted file")
                || raw_line.starts_with("rename ")
                || raw_line.starts_with("similarity ")
                || raw_line.starts_with("Binary files")
            {
                DiffLineKind::Header
            } else if raw_line.starts_with('+') {
                additions += 1;
                DiffLineKind::Added
            } else if raw_line.starts_with('-') {
                deletions += 1;
                DiffLineKind::Removed
            } else {
                DiffLineKind::Context
            };
            lines.push(DiffLine {
                kind: line_kind,
                text: raw_line.to_string(),
            });
        }
        return Ok(FileDiffPreview {
            name,
            rel_path: rel_path.to_string(),
            abs_path: abs_path.to_string(),
            kind,
            additions,
            deletions,
            lines,
            truncated,
        });
    }

    // Untracked / brand new file: synthesize an all-green added diff from file content.
    // Enforce workspace boundary so callers (including mobile remote control) cannot read outside `cwd`.
    if kind != ChangeKind::Deleted {
        let canon_cwd = platform::canonicalize_clean(Path::new(cwd))
            .map_err(|_| "Invalid workspace path".to_string())?;
        let candidate = if !abs_path.is_empty() {
            Path::new(abs_path).to_path_buf()
        } else {
            Path::new(cwd).join(rel_path)
        };
        let canon_target = platform::canonicalize_clean(&candidate)
            .map_err(|_| "Access restricted to workspace files".to_string())?;
        if !canon_target.starts_with(&canon_cwd) {
            return Err("Access restricted to workspace files".to_string());
        }
        let preview = read_file_preview(&canon_target)?;
        let mut lines = vec![
            DiffLine {
                kind: DiffLineKind::Header,
                text: format!("new file: {rel_path}"),
            },
            DiffLine {
                kind: DiffLineKind::Hunk,
                text: format!("@@ -0,0 +1,{} @@", preview.content.lines().count()),
            },
        ];
        let mut additions = 0usize;
        let mut truncated = preview.truncated;
        for l in preview.content.lines() {
            if lines.len() >= MAX_DIFF_LINES {
                truncated = true;
                break;
            }
            additions += 1;
            lines.push(DiffLine {
                kind: DiffLineKind::Added,
                text: format!("+{l}"),
            });
        }
        return Ok(FileDiffPreview {
            name,
            rel_path: rel_path.to_string(),
            abs_path: abs_path.to_string(),
            kind,
            additions,
            deletions: 0,
            lines,
            truncated,
        });
    }

    Err("No diff available for this file".to_string())
}

/// Bounded shallow scan for clean recently modified files (supports both session-scoped and folder-wide fallback).
fn scan_recent_workspace_files(
    root: &Path,
    since_secs: Option<u64>,
    limit: usize,
) -> Vec<GitFileChange> {
    if since_secs == Some(0) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut visited = 0usize;
    scan_dir_recent(root, root, since_secs, 0, &mut visited, &mut out);
    out.sort_by(|a, b| {
        b.mtime_secs
            .cmp(&a.mtime_secs)
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    out.truncate(limit);
    out
}

fn scan_dir_recent(
    root: &Path,
    dir: &Path,
    since_secs: Option<u64>,
    depth: usize,
    visited: &mut usize,
    out: &mut Vec<GitFileChange>,
) {
    if depth > 3 || *visited >= 600 || out.len() >= 180 {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        *visited += 1;
        if *visited >= 600 || out.len() >= 180 {
            break;
        }
        let path = entry.path();
        let Ok(rel_path) = path.strip_prefix(root) else {
            continue;
        };
        let rel = rel_path.to_string_lossy().to_string();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.')
                || matches!(
                    name.as_str(),
                    "node_modules" | "target" | "dist" | "build" | "__pycache__" | "vendor"
                )
            {
                continue;
            }
            scan_dir_recent(root, &path, since_secs, depth + 1, visited, out);
        } else if ft.is_file() {
            if is_noise_workspace_path(&rel) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let mtime_secs = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if since_secs.is_none_or(|s| mtime_secs >= s) {
                let (filename, dir_part) = split_filename_and_dir(&rel);
                out.push(GitFileChange {
                    status: "M".to_string(),
                    kind: ChangeKind::Modified,
                    rel_path: rel,
                    filename,
                    dir_part,
                    abs_path: path
                        .canonicalize()
                        .unwrap_or(path)
                        .to_string_lossy()
                        .to_string(),
                    mtime_secs,
                });
            }
        }
    }
}

#[allow(dead_code)]
pub fn format_relative_age(mtime_secs: u64) -> String {
    if mtime_secs == 0 {
        return String::new();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let diff = now.saturating_sub(mtime_secs);
    if diff < 60 {
        "now".to_string()
    } else if diff < 3600 {
        format!("{}m", diff / 60)
    } else if diff < 86_400 {
        format!("{}h", diff / 3600)
    } else {
        format!("{}d", diff / 86_400)
    }
}

pub fn list_directory(path: &Path) -> Vec<DirEntryInfo> {
    const IGNORED: &[&str] = &[
        ".git",
        "node_modules",
        "target",
        "dist",
        "build",
        ".next",
        ".DS_Store",
        "__pycache__",
        ".venv",
    ];
    let Ok(rd) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if IGNORED.contains(&name.as_str()) {
            continue;
        }
        let p = entry.path();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        entries.push(DirEntryInfo {
            name,
            path: p.to_string_lossy().to_string(),
            is_dir,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries.truncate(200);
    entries
}

pub fn read_file_preview(path: &Path) -> Result<FilePreview, String> {
    let meta = fs::metadata(path).map_err(|e| format!("Cannot read file: {e}"))?;
    if !meta.is_file() {
        return Err("Not a regular file".to_string());
    }
    let total_bytes = meta.len();
    let file = File::open(path).map_err(|e| format!("Failed opening file: {e}"))?;
    let mut raw = Vec::with_capacity((total_bytes as usize).min(MAX_PREVIEW_BYTES + 1));
    file.take((MAX_PREVIEW_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|e| format!("Failed reading file: {e}"))?;
    let truncated = raw.len() > MAX_PREVIEW_BYTES || total_bytes as usize > MAX_PREVIEW_BYTES;
    let slice = if raw.len() > MAX_PREVIEW_BYTES {
        &raw[..MAX_PREVIEW_BYTES]
    } else {
        &raw
    };
    if slice.contains(&0) {
        return Err("Binary file preview not supported (use Open Externally)".to_string());
    }
    let content = String::from_utf8_lossy(slice).into_owned();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string());
    Ok(FilePreview {
        path: path.to_string_lossy().to_string(),
        name,
        content,
        truncated,
        total_bytes,
    })
}

pub fn open_url_in_browser(url: &str) {
    if !is_safe_http_url(url) {
        return;
    }
    platform::open_url_in_browser(url);
}

pub fn open_path_in_system(path: &str) {
    platform::open_path_in_system(path);
}

pub fn reveal_in_finder(path: &str) {
    platform::reveal_in_file_manager(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_links_classifies_outputs_and_resolves_file_uris() {
        let dir = std::env::temp_dir().join(format!("breso-art-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("src")).unwrap();
        let file = dir.join("src/demo.rs");
        fs::write(&file, "fn main() {}\n").unwrap();
        let report = dir.join("report.md");
        fs::write(&report, "# Report\n").unwrap();

        let report_uri = if cfg!(windows) {
            format!("file:///{}", report.to_string_lossy().replace('\\', "/"))
        } else {
            format!("file://{}", report.to_string_lossy())
        };
        let mut tracker = SessionArtifactTracker::default();
        let sample = format!(
            "\x1b[32mUpdated\x1b[0m src/demo.rs:12 and PR (https://github.com/breso/breso/pull/1) and doc https://my.feishu.cn/docx/abc123\r\n\
             See also https://docs.rs/gpui and {report_uri}#L1-L5\r\n",
        );
        let changed = tracker.ingest(sample.as_bytes(), &dir.to_string_lossy());
        assert!(changed);

        let snap = tracker.snapshot();
        assert_eq!(snap.links.len(), 3);
        let pr = snap
            .links
            .iter()
            .find(|l| l.url.contains("/pull/1"))
            .unwrap();
        assert_eq!(pr.category, LinkCategory::Output);
        let feishu = snap
            .links
            .iter()
            .find(|l| l.host.contains("feishu.cn"))
            .unwrap();
        assert_eq!(feishu.category, LinkCategory::Output);
        let docs = snap.links.iter().find(|l| l.host == "docs.rs").unwrap();
        assert_eq!(docs.category, LinkCategory::Reference);

        assert_eq!(snap.mentioned_files.len(), 2);
        assert!(snap
            .mentioned_files
            .iter()
            .any(|f| f.filename == "report.md"));
        assert!(snap.mentioned_files.iter().any(|f| f.filename == "demo.rs"));

        // Internal hook URLs must never pollute the user's links list
        let hook_noise = b"http://127.0.0.1:45512/hook?sid=abc&state=working\n";
        assert!(!tracker.ingest(hook_noise, &dir.to_string_lossy()));

        // Hidden tool/IDE/cache/lock files must be filtered out as noise
        assert!(is_noise_workspace_path(
            ".qoder/repowiki/knowledge/zh/技术栈.md"
        ));
        assert!(is_noise_workspace_path(
            ".helixharness/telemetry-v2/ledger.lock"
        ));
        assert!(is_noise_workspace_path(".pnpm-store/v11/index.db"));
        assert!(is_noise_workspace_path("pnpm-lock.yaml"));
        assert!(is_noise_workspace_path("draft/.presentation-decision.json"));
        assert!(!is_noise_workspace_path("src/pages/HomePage.tsx"));
        assert!(!is_noise_workspace_path("docs/架构设计.md"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn lists_directory_sorted_and_ignores_build_artifacts() {
        let dir = std::env::temp_dir().join(format!("breso-tree-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::create_dir_all(dir.join("node_modules")).unwrap();
        fs::write(dir.join("README.md"), "# hi").unwrap();

        let items = list_directory(&dir);
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["src", "README.md"]);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn synthesizes_added_diff_for_new_file_and_detects_non_git_recent_files() {
        let dir = std::env::temp_dir().join(format!("breso-diff-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let note = dir.join("design.md");
        fs::write(&note, "# Title\nLine two\n").unwrap();

        let act = read_workspace_file_activity(&dir.to_string_lossy(), 1);
        assert!(!act.is_git_repo);
        assert!(act.git_changes.is_empty());
        assert_eq!(act.session_fs_files.len(), 1);
        assert_eq!(act.recent_folder_files.len(), 1);

        let diff = read_git_file_diff(
            &dir.to_string_lossy(),
            "design.md",
            &note.to_string_lossy(),
            ChangeKind::Added,
        )
        .expect("synthesizes added diff");
        assert_eq!(diff.additions, 2);
        assert_eq!(diff.deletions, 0);
        assert!(diff
            .lines
            .iter()
            .any(|l| l.kind == DiffLineKind::Added && l.text == "+# Title"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn filters_boilerplate_schema_urls_while_preserving_real_links() {
        let mut tracker = SessionArtifactTracker::default();
        tracker.ingest(
            b"xmlns=http://www.w3.org/2000/svg http://www.apple.com/DTDs/PropertyList-1.0.dtd https://json-schema.org/draft/2020-12/schema https://github.com/fulcrel/breso/pull/9\n",
            "/tmp",
        );
        let snap = tracker.snapshot();
        assert_eq!(snap.links.len(), 1);
        assert_eq!(snap.links[0].url, "https://github.com/fulcrel/breso/pull/9");
        tracker.clear_links();
        assert!(tracker.snapshot().links.is_empty());
    }

    #[test]
    fn extracts_embedded_markdown_cjk_and_tui_urls() {
        let mut tracker = SessionArtifactTracker::default();
        tracker.ingest(
            "请看[文档](https://github.com/fulcrel/breso/issues/1)，以及│https://iam.piaoquantv.com/docs?q=1│和(https://en.wikipedia.org/wiki/Rust_(programming_language)).\n"
                .as_bytes(),
            "/tmp",
        );
        let urls: Vec<String> = tracker
            .snapshot()
            .links
            .into_iter()
            .map(|l| l.url)
            .collect();
        assert!(urls.contains(&"https://github.com/fulcrel/breso/issues/1".to_string()));
        assert!(urls.contains(&"https://iam.piaoquantv.com/docs?q=1".to_string()));
        assert!(
            urls.contains(&"https://en.wikipedia.org/wiki/Rust_(programming_language)".to_string())
        );
    }

    #[test]
    fn detects_and_classifies_local_dev_server_hosts_with_ports() {
        assert!(is_local_dev_server_host("localhost:3000"));
        assert!(is_local_dev_server_host("127.0.0.1:5173"));
        assert!(is_local_dev_server_host("0.0.0.0:8080"));
        assert!(is_local_dev_server_host("[::1]:3000"));
        assert!(is_local_dev_server_host("app.local:8443"));
        assert!(!is_local_dev_server_host("docs.rs"));
        assert_eq!(
            classify_link("http://localhost:3000/dashboard", "localhost:3000"),
            LinkCategory::Output
        );
        assert_eq!(
            classify_link("http://127.0.0.1:5173", "127.0.0.1:5173"),
            LinkCategory::Output
        );
    }

    #[test]
    fn read_git_file_diff_blocks_untracked_abs_path_outside_workspace() {
        let base = std::env::temp_dir().join(format!("breso-diff-scope-{}", uuid::Uuid::new_v4()));
        let repo = base.join("repo");
        let outside = base.join("secret.txt");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(&outside, "SECRET").unwrap();

        let err = read_git_file_diff(
            repo.to_str().unwrap(),
            "secret.txt",
            outside.to_str().unwrap(),
            ChangeKind::Added,
        )
        .unwrap_err();
        assert!(err.contains("workspace"), "unexpected error: {err}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ingest_handles_multibyte_unicode_whitespace_without_panicking() {
        let mut tracker = SessionArtifactTracker::default();
        // No newline/CR and > 24 bytes so the partial-line scanner hits `rfind(is_whitespace)`.
        for ws in ["\u{00a0}", "\u{202f}", "\u{3000}"] {
            let chunk = format!("prefix-token-without-newline-123456{ws}tail");
            let _ = tracker.ingest(chunk.as_bytes(), "/tmp");
            let _ = tracker.ingest(b"more-bytes-to-force-rescan\n", "/tmp");
        }
    }
}
