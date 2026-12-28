use crate::routing::HarnessProfile;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProxyMode {
    /// Keep user's interactive shell proxy environment untouched (ideal for TUN or existing .zshrc)
    #[default]
    InheritShell,
    /// Bridge macOS System Proxy (scutil --proxy) into terminal CLI via local HTTP router
    SyncSystem,
    /// Explicitly unset proxy env vars after .zshrc and route direct
    Direct,
    /// Route via built-in local HTTP proxy router to a named custom profile (hot-switchable)
    Custom { profile_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyProfile {
    pub id: String,
    pub name: String,
    /// e.g. "http://127.0.0.1:7897", "socks5://127.0.0.1:1080", or "direct"
    pub upstream_url: String,
    /// Optional custom CA certificate (.pem) path for enterprise TLS proxies
    pub ca_cert_path: Option<String>,
    /// Additional NO_PROXY hosts/domains for this profile
    #[serde(default)]
    pub no_proxy_extra: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentHookKind {
    #[default]
    None,
    ClaudeSettings,
    CodexNotify,
    OscOnly,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentPreset {
    pub id: String,
    pub name: String,
    /// Executable command, empty string for plain interactive shell
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Verified CLI arguments for resuming/continuing the most recent conversation in this cwd
    #[serde(default)]
    pub resume_args: Vec<String>,
    /// Short badge label displayed in sidebar rows (defaults to `id` / `command`)
    #[serde(default)]
    pub badge: Option<String>,
    /// Optional hex accent color (e.g. `#d97757`) for custom agent pills
    #[serde(default)]
    pub accent_color: Option<String>,
    /// Deterministic lifecycle hook integration strategy
    #[serde(default)]
    pub hook_kind: AgentHookKind,
    /// Hide from default New Task picker without losing config
    #[serde(default)]
    pub hidden: bool,
    /// Lower number = higher popularity in picker ordering
    #[serde(default = "default_popularity_rank")]
    pub popularity_rank: u16,
    /// Official install command shown when binary is not found on the machine
    #[serde(default)]
    pub install_command: Option<String>,
    /// Official install/docs URL for reference
    #[serde(default)]
    pub docs_url: Option<String>,
    /// Optional per-agent proxy mode override
    pub default_proxy_mode: Option<ProxyMode>,
    /// Optional custom environment variables (e.g., ANTHROPIC_BASE_URL)
    #[serde(default)]
    pub custom_env: HashMap<String, String>,
    #[serde(default)]
    pub builtin: bool,
}

impl AgentPreset {
    #[allow(dead_code)]
    pub fn display_badge(&self) -> String {
        if let Some(ref b) = self.badge {
            let trimmed = b.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if self.id == "shell" {
            return crate::platform::default_shell_short_label().to_string();
        }
        let base = if !self.command.trim().is_empty() {
            self.command.trim()
        } else {
            self.id.as_str()
        };
        let short = base
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(base)
            .trim_end_matches(".exe")
            .trim_end_matches(".cmd");
        if short.len() > 10 {
            short[..10].to_string()
        } else {
            short.to_string()
        }
    }
}

fn default_popularity_rank() -> u16 {
    100
}

fn default_true() -> bool {
    true
}

/// Execution location for a project/session (`Local` directory or zero-server `Ssh` host).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkspaceTarget {
    #[default]
    Local,
    Ssh {
        /// SSH host alias from `~/.ssh/config` or `[user@]hostname`
        host: String,
        /// Optional SSH port override (omitted when using `~/.ssh/config`)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
        /// Remote working directory (e.g. `~/code/api` or `/srv/app`)
        #[serde(default)]
        remote_path: String,
        /// Optional path to private key / certificate file (`ssh -i <path>`); only path is stored, never key contents
        #[serde(default, skip_serializing_if = "Option::is_none")]
        identity_file: Option<String>,
        /// True when password is stored securely in OS Keychain / Windows Credential Manager (never in config.json)
        #[serde(default)]
        use_keychain_password: bool,
        /// Auto-attach/create remote `tmux` session when `tmux` is installed on the host
        #[serde(default = "default_true")]
        use_tmux: bool,
        /// Forward Breso's local ProxyRouter over `ssh -R` when proxy mode is System/Custom/Direct
        #[serde(default = "default_true")]
        forward_proxy: bool,
    },
}

impl WorkspaceTarget {
    pub fn is_ssh(&self) -> bool {
        matches!(self, Self::Ssh { .. })
    }

    pub fn ssh_host(&self) -> Option<&str> {
        match self {
            Self::Ssh { host, .. } => Some(host.as_str()),
            Self::Local => None,
        }
    }

    /// Deterministic OS Keychain / Credential Manager account identifier for this SSH host.
    pub fn keychain_account(&self) -> Option<String> {
        match self {
            Self::Ssh { host, port, .. } => Some(format!("ssh:{}:{}", host, port.unwrap_or(22))),
            Self::Local => None,
        }
    }

    pub fn same_endpoint(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local, Self::Local) => true,
            (
                Self::Ssh {
                    host: h1,
                    port: p1,
                    remote_path: r1,
                    ..
                },
                Self::Ssh {
                    host: h2,
                    port: p2,
                    remote_path: r2,
                    ..
                },
            ) => h1 == h2 && p1 == p2 && r1 == r2,
            _ => false,
        }
    }

    pub fn display_location(&self, fallback_path: &str) -> String {
        match self {
            Self::Local => fallback_path.to_string(),
            Self::Ssh {
                host, remote_path, ..
            } => {
                let p = if remote_path.trim().is_empty() {
                    "~"
                } else {
                    remote_path.trim()
                };
                format!("{host}:{p}")
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub target: WorkspaceTarget,
    pub default_agent_id: Option<String>,
    pub proxy_override: Option<ProxyMode>,
    pub created_at: u64,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub group_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExternalTerminalKind {
    Iterm2,
    TerminalApp,
    Ghostty,
    WindowsTerminal,
    PowerShell,
    Wsl,
    #[serde(other)]
    Custom,
}

impl Default for ExternalTerminalKind {
    fn default() -> Self {
        if cfg!(target_os = "macos") {
            Self::Iterm2
        } else if cfg!(target_os = "windows") {
            Self::WindowsTerminal
        } else {
            Self::Custom
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TerminalConfig {
    #[serde(default)]
    pub default_external: ExternalTerminalKind,
    /// Template for custom external terminal, supports {cwd} and {command}
    pub custom_command_template: Option<String>,
}

pub const CURRENT_CONFIG_SCHEMA_VERSION: u32 = 4;

fn default_schema_version() -> u32 {
    CURRENT_CONFIG_SCHEMA_VERSION
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UiLanguage {
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-CN", alias = "zh", alias = "zh_CN")]
    ZhCn,
}

impl UiLanguage {
    pub fn is_zh(self) -> bool {
        matches!(self, Self::ZhCn)
    }

    pub fn t<'a>(self, en: &'a str, zh: &'a str) -> &'a str {
        match self {
            Self::En => en,
            Self::ZhCn => zh,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum AppSkin {
    /// Default dark chrome (obsidian carbon + emerald accent)
    #[default]
    Carbon,
    /// Light daylight chrome (crisp ivory + deep ink)
    SwissPaper,
}

impl AppSkin {
    pub const ALL: &'static [AppSkin] = &[AppSkin::Carbon, AppSkin::SwissPaper];

    pub fn display_name(self, is_zh: bool) -> &'static str {
        match (self, is_zh) {
            (AppSkin::Carbon, false) => "Dark",
            (AppSkin::Carbon, true) => "深色",
            (AppSkin::SwissPaper, false) => "Light",
            (AppSkin::SwissPaper, true) => "浅色",
        }
    }

    pub fn tagline(self, is_zh: bool) -> &'static str {
        match (self, is_zh) {
            (AppSkin::Carbon, false) => "Obsidian + Emerald",
            (AppSkin::Carbon, true) => "碳黑 · 翡翠绿",
            (AppSkin::SwissPaper, false) => "Daylight Ivory",
            (AppSkin::SwissPaper, true) => "浅色 · 纸白",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAccessMode {
    #[default]
    FullControl,
    ReadOnly,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RemoteTransportKind {
    /// Zero-config public HTTPS tunnel (`localhost.run` via OS SSH, fallback `cloudflared`)
    #[default]
    CloudflareTunnel,
    /// WireGuard E2EE HTTPS via local Tailscale (`tailscale serve` or 100.x IP)
    Tailscale,
    /// Persistent 24/7 fixed-domain Cloudflare Named Tunnel (user's own Tunnel Token)
    CloudflareNamed,
    /// Legacy same-Wi-Fi LAN value (kept for config backwards compatibility; treated as Auto)
    LanDirect,
    /// Fixed local port + user-supplied public URL (frp / ngrok / Caddy / Nginx / reverse proxy)
    CustomUrl,
}

pub const DEFAULT_REMOTE_FIXED_PORT: u16 = 41900;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PairedMobileDevice {
    pub id: String,
    pub name: String,
    /// Hex-encoded SHA-256 hash of the 256-bit device bearer token (plaintext is NEVER stored)
    pub token_hash: String,
    #[serde(default)]
    pub access_mode: RemoteAccessMode,
    pub created_at: u64,
    #[serde(default)]
    pub last_seen_at: u64,
    #[serde(default)]
    pub last_ip: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteControlConfig {
    #[serde(default)]
    pub preferred_transport: RemoteTransportKind,
    #[serde(default)]
    pub custom_public_url: Option<String>,
    /// Fixed loopback port (`127.0.0.1:<port>`) used by `CustomUrl` and `CloudflareNamed`
    /// so frp / ngrok / Caddy / Nginx / Cloudflare Zero Trust can target a stable local upstream.
    #[serde(default)]
    pub custom_local_port: Option<u16>,
    /// Cloudflare Zero Trust Named Tunnel token (stored in owner-only private config.json;
    /// passed strictly via `TUNNEL_TOKEN` environment variable, NEVER in argv or logs).
    #[serde(default)]
    pub cloudflare_tunnel_token: Option<String>,
    /// Optional SSH destination (`user@host[:port]`) for a Breso-managed reverse tunnel (`ssh -R`)
    /// under `CustomUrl` mode, eliminating external tunnel scripts.
    #[serde(default)]
    pub custom_ssh_host: Option<String>,
    /// Optional SSH private key path for the managed `CustomUrl` reverse tunnel.
    #[serde(default)]
    pub custom_ssh_identity: Option<String>,
    /// Optional remote loopback port on the VPS (`127.0.0.1:<port>`). Defaults to local port.
    #[serde(default)]
    pub custom_ssh_remote_port: Option<u16>,
    /// When true, authenticates the managed SSH reverse tunnel using the OS Keychain /
    /// Credential Manager password via Breso's built-in `SSH_ASKPASS` helper.
    #[serde(default)]
    pub custom_ssh_use_keychain: bool,
    #[serde(default)]
    pub default_access_mode: RemoteAccessMode,
    #[serde(default = "default_true")]
    pub prevent_sleep_while_active: bool,
    #[serde(default)]
    pub paired_devices: Vec<PairedMobileDevice>,
}

impl RemoteControlConfig {
    /// Returns the effective fixed loopback port for `CustomUrl` / `CloudflareNamed` (default `41900`).
    pub fn effective_fixed_local_port(&self) -> u16 {
        self.custom_local_port
            .filter(|&p| p >= 1024)
            .unwrap_or(DEFAULT_REMOTE_FIXED_PORT)
    }

    /// Returns the effective remote loopback port on the VPS (defaults to `effective_fixed_local_port`).
    pub fn effective_custom_ssh_remote_port(&self) -> u16 {
        self.custom_ssh_remote_port
            .filter(|&p| p >= 1024)
            .unwrap_or_else(|| self.effective_fixed_local_port())
    }
}

impl Default for RemoteControlConfig {
    fn default() -> Self {
        Self {
            preferred_transport: RemoteTransportKind::CloudflareTunnel,
            custom_public_url: None,
            custom_local_port: None,
            cloudflare_tunnel_token: None,
            custom_ssh_host: None,
            custom_ssh_identity: None,
            custom_ssh_remote_port: None,
            custom_ssh_use_keychain: false,
            default_access_mode: RemoteAccessMode::FullControl,
            prevent_sleep_while_active: true,
            paired_devices: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub language: UiLanguage,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub project_groups: Vec<ProjectGroup>,
    #[serde(default)]
    pub agents: Vec<AgentPreset>,
    #[serde(default)]
    pub proxy_profiles: Vec<ProxyProfile>,
    #[serde(default)]
    pub default_proxy_mode: ProxyMode,
    #[serde(default = "default_no_proxy_rules")]
    pub no_proxy_rules: Vec<String>,
    #[serde(default)]
    pub terminal_config: TerminalConfig,
    /// Optional shell override (e.g. `pwsh.exe`, `powershell.exe`, `cmd.exe`, `wsl:Ubuntu`, `/bin/zsh`)
    #[serde(default)]
    pub default_shell_override: Option<String>,
    /// Overall desktop UI mode (Dark / Light)
    #[serde(default)]
    pub app_skin: AppSkin,
    #[serde(default = "default_terminal_theme")]
    pub terminal_theme: String,
    #[serde(default)]
    pub terminal_font_family: Option<String>,
    #[serde(default)]
    pub terminal_font_size: Option<f32>,
    #[serde(default)]
    pub terminal_line_spacing: Option<f32>,
    #[serde(default = "default_sidebar_density")]
    pub sidebar_density: String,
    /// Global default for isolating new local Git tasks in a dedicated Git worktree
    #[serde(default)]
    pub default_git_worktree: bool,
    /// Send native OS desktop notifications when background tasks need attention
    #[serde(default = "default_true")]
    pub desktop_notifications: bool,
    /// Mobile remote control configuration (paired devices store SHA-256 token hashes only)
    #[serde(default)]
    pub remote_control: RemoteControlConfig,
    /// User overrides/additions for automatic Harness/model routing profiles.
    /// Match on `(agent_id, model)`; `enabled: false` disables a built-in profile.
    #[serde(default)]
    pub auto_route_profiles: Vec<HarnessProfile>,
    /// Saved default setup for new Workflow tasks.
    #[serde(default)]
    pub workflow_defaults: crate::team::WorkflowDefaults,
    /// Saved default setup for new Swarm tasks.
    #[serde(default)]
    pub swarm_defaults: crate::team::SwarmDefaults,
}

pub fn default_terminal_theme() -> String {
    if cfg!(target_os = "macos") {
        "match-iterm2".to_string()
    } else {
        "iterm-dark".to_string()
    }
}

pub fn default_sidebar_density() -> String {
    "compact".to_string()
}

pub fn default_no_proxy_rules() -> Vec<String> {
    vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "::1".to_string(),
        ".local".to_string(),
    ]
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_CONFIG_SCHEMA_VERSION,
            language: UiLanguage::En,
            projects: Vec::new(),
            project_groups: Vec::new(),
            agents: default_agent_presets(),
            proxy_profiles: Vec::new(),
            default_proxy_mode: ProxyMode::InheritShell,
            no_proxy_rules: default_no_proxy_rules(),
            terminal_config: TerminalConfig::default(),
            default_shell_override: None,
            app_skin: AppSkin::Carbon,
            terminal_theme: default_terminal_theme(),
            terminal_font_family: None,
            terminal_font_size: None,
            terminal_line_spacing: None,
            sidebar_density: default_sidebar_density(),
            default_git_worktree: false,
            desktop_notifications: true,
            remote_control: RemoteControlConfig::default(),
            auto_route_profiles: Vec::new(),
            workflow_defaults: crate::team::WorkflowDefaults::default(),
            swarm_defaults: crate::team::SwarmDefaults::default(),
        }
    }
}

pub fn default_agent_presets() -> Vec<AgentPreset> {
    let claude_install = if cfg!(target_os = "windows") {
        "irm https://claude.ai/install.ps1 | iex"
    } else {
        "curl -fsSL https://claude.ai/install.sh | bash"
    };
    let codex_install = if cfg!(target_os = "windows") {
        "npm install -g @openai/codex"
    } else {
        "curl -fsSL https://chatgpt.com/codex/install.sh | sh"
    };
    let opencode_install = if cfg!(target_os = "windows") {
        "npm install -g opencode-ai"
    } else {
        "curl -fsSL https://opencode.ai/v2/install | bash"
    };
    let pi_install = if cfg!(target_os = "windows") {
        "powershell -c \"irm https://pi.dev/install.ps1 | iex\""
    } else {
        "curl -fsSL https://pi.dev/install.sh | sh"
    };
    let amp_install = if cfg!(target_os = "windows") {
        "powershell -c \"irm https://ampcode.com/install.ps1 | iex\""
    } else {
        "curl -fsSL https://ampcode.com/install.sh | bash"
    };
    let cursor_install = (!cfg!(target_os = "windows"))
        .then(|| "curl -fsSL https://cursor.com/install | bash".to_string());

    vec![
        AgentPreset {
            id: "claude".to_string(),
            name: "Claude Code".to_string(),
            command: "claude".to_string(),
            args: Vec::new(),
            resume_args: vec!["--continue".to_string()],
            badge: Some("claude".to_string()),
            accent_color: Some("#d97757".to_string()),
            hook_kind: AgentHookKind::ClaudeSettings,
            hidden: false,
            popularity_rank: 1,
            install_command: Some(claude_install.to_string()),
            docs_url: Some("https://docs.anthropic.com/en/docs/claude-code".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "codex".to_string(),
            name: "Codex".to_string(),
            command: "codex".to_string(),
            args: Vec::new(),
            resume_args: vec!["resume".to_string(), "--last".to_string()],
            badge: Some("codex".to_string()),
            // Official OpenAI/Codex mark is monochrome; follows active Dark/Light theme.
            accent_color: None,
            hook_kind: AgentHookKind::CodexNotify,
            hidden: false,
            popularity_rank: 2,
            install_command: Some(codex_install.to_string()),
            docs_url: Some("https://github.com/openai/codex".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "gemini".to_string(),
            name: "Gemini CLI".to_string(),
            command: "gemini".to_string(),
            args: Vec::new(),
            resume_args: vec!["--resume".to_string(), "latest".to_string()],
            badge: Some("gemini".to_string()),
            accent_color: Some("#4285f4".to_string()),
            hook_kind: AgentHookKind::OscOnly,
            hidden: false,
            popularity_rank: 3,
            install_command: Some("npm install -g @google/gemini-cli".to_string()),
            docs_url: Some("https://github.com/google-gemini/gemini-cli".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "agy".to_string(),
            name: "Antigravity (agy)".to_string(),
            command: "agy".to_string(),
            args: Vec::new(),
            resume_args: vec!["--continue".to_string()],
            badge: Some("agy".to_string()),
            accent_color: Some("#60a5fa".to_string()),
            // Antigravity emits OSC 7501 working/blocked/done/error once Breso answers its query.
            hook_kind: AgentHookKind::OscOnly,
            hidden: false,
            popularity_rank: 4,
            install_command: None,
            docs_url: Some("https://antigravity.google/docs/getting-started".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "opencode".to_string(),
            name: "OpenCode".to_string(),
            command: "opencode".to_string(),
            args: Vec::new(),
            resume_args: vec!["--continue".to_string()],
            badge: Some("opencode".to_string()),
            // Official OpenCode mark is monochrome; follows active Dark/Light theme.
            accent_color: None,
            // OpenCode reports OSC 7501 working/blocked and idle/done after the capability reply.
            hook_kind: AgentHookKind::OscOnly,
            hidden: false,
            popularity_rank: 5,
            install_command: Some(opencode_install.to_string()),
            docs_url: Some("https://opencode.ai".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "pi".to_string(),
            name: "Pi".to_string(),
            command: "pi".to_string(),
            args: Vec::new(),
            resume_args: vec!["--continue".to_string()],
            badge: Some("pi".to_string()),
            accent_color: Some("#f09082".to_string()),
            // Pi reports OSC 7501 working/blocked/done/error/idle once Breso answers its query.
            hook_kind: AgentHookKind::OscOnly,
            hidden: false,
            popularity_rank: 6,
            install_command: Some(pi_install.to_string()),
            docs_url: Some("https://pi.dev".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "copilot".to_string(),
            name: "GitHub Copilot CLI".to_string(),
            command: "copilot".to_string(),
            args: Vec::new(),
            // `--continue` can fall back to the globally most recent session; exact folder
            // sessions are resolved from session-state and launched with `--resume=<id>`.
            resume_args: Vec::new(),
            badge: Some("copilot".to_string()),
            // Official GitHub Copilot mark is monochrome; follows active Dark/Light theme.
            accent_color: None,
            hook_kind: AgentHookKind::None,
            hidden: false,
            popularity_rank: 7,
            install_command: Some("npm install -g @github/copilot".to_string()),
            docs_url: Some("https://github.com/github/copilot-cli".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "cursor".to_string(),
            name: "Cursor CLI".to_string(),
            command: "cursor-agent".to_string(),
            args: Vec::new(),
            // Local chats are resolved exactly per folder via `--resume <chatId>`; `--resume -1`
            // resumes the latest local chat for the cwd when the exact lookup is unavailable.
            resume_args: vec!["--resume".to_string(), "-1".to_string()],
            badge: Some("cursor".to_string()),
            // Official Cursor mark is monochrome; follows active Dark/Light theme.
            accent_color: None,
            hook_kind: AgentHookKind::None,
            hidden: false,
            popularity_rank: 8,
            install_command: cursor_install,
            docs_url: Some("https://cursor.com/cli".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "qwen".to_string(),
            name: "Qwen Code".to_string(),
            command: "qwen".to_string(),
            args: Vec::new(),
            // Exact folder sessions are resolved from JSONL headers (`--resume <id>`).
            resume_args: vec!["--continue".to_string()],
            badge: Some("qwen".to_string()),
            accent_color: Some("#615ced".to_string()),
            hook_kind: AgentHookKind::None,
            hidden: false,
            popularity_rank: 9,
            install_command: Some("npm install -g @qwen-code/qwen-code".to_string()),
            docs_url: Some("https://github.com/QwenLM/qwen-code".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "amp".to_string(),
            name: "Amp".to_string(),
            command: "amp".to_string(),
            args: Vec::new(),
            // Verified from installed `amp` help: `amp threads continue` opens the interactive
            // thread picker. `amp last` errors when this checkout has no previous thread, so
            // Breso does not force it for automatic resume and never cross-resumes folders.
            resume_args: Vec::new(),
            badge: Some("amp".to_string()),
            accent_color: Some("#ff6b35".to_string()),
            hook_kind: AgentHookKind::None,
            hidden: false,
            popularity_rank: 10,
            install_command: Some(amp_install.to_string()),
            docs_url: Some("https://ampcode.com/docs".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "cline".to_string(),
            name: "Cline CLI".to_string(),
            command: "cline".to_string(),
            args: Vec::new(),
            // Cline has no `--continue`; exact folder sessions are resolved via SQLite and
            // launched with `--id <session-id>` (empty preset args -> fresh when none matches).
            resume_args: Vec::new(),
            badge: Some("cline".to_string()),
            accent_color: Some("#14b8a6".to_string()),
            hook_kind: AgentHookKind::None,
            hidden: false,
            popularity_rank: 11,
            install_command: Some("npm install -g cline".to_string()),
            docs_url: Some("https://docs.cline.bot/cli/cli-reference".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "kilo".to_string(),
            name: "Kilo Code".to_string(),
            command: "kilo".to_string(),
            args: Vec::new(),
            // Exact folder sessions are resolved from `kilo.db` (`--session <id>`); `--continue`
            // is the remote/fallback path documented to resume the current workspace session.
            resume_args: vec!["--continue".to_string()],
            badge: Some("kilo".to_string()),
            // Official Kilo Code mark is monochrome; follows active Dark/Light theme.
            accent_color: None,
            hook_kind: AgentHookKind::None,
            hidden: false,
            popularity_rank: 12,
            install_command: Some("npm install -g @kilocode/cli".to_string()),
            docs_url: Some("https://kilo.ai/docs/code-with-ai/platforms/cli".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "shell".to_string(),
            name: "Shell".to_string(),
            command: String::new(),
            args: Vec::new(),
            resume_args: Vec::new(),
            badge: None,
            accent_color: Some("#4ade80".to_string()),
            hook_kind: AgentHookKind::None,
            hidden: false,
            popularity_rank: 99,
            install_command: None,
            docs_url: None,
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SystemProxyInfo {
    pub http_enabled: bool,
    pub http_url: Option<String>,
    pub https_enabled: bool,
    pub https_url: Option<String>,
    pub socks_enabled: bool,
    pub socks_url: Option<String>,
    #[serde(default)]
    pub pac_enabled: bool,
    #[serde(default)]
    pub pac_url: Option<String>,
    pub exceptions: Vec<String>,
}

impl SystemProxyInfo {
    /// Returns the preferred upstream URL from macOS System Proxy settings.
    pub fn primary_upstream(&self) -> Option<String> {
        if self.https_enabled {
            if let Some(url) = &self.https_url {
                return Some(url.clone());
            }
        }
        if self.http_enabled {
            if let Some(url) = &self.http_url {
                return Some(url.clone());
            }
        }
        if self.socks_enabled {
            if let Some(url) = &self.socks_url {
                return Some(url.clone());
            }
        }
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ShellProxyInfo {
    pub http_proxy: Option<String>,
    pub https_proxy: Option<String>,
    pub all_proxy: Option<String>,
    pub no_proxy: Option<String>,
}

impl ShellProxyInfo {
    pub fn has_any(&self) -> bool {
        self.http_proxy.is_some() || self.https_proxy.is_some() || self.all_proxy.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedAgent {
    pub id: String,
    pub available: bool,
    pub resolved_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedEnvironment {
    pub shell: String,
    #[serde(default)]
    pub available_shells: Vec<(String, String)>,
    pub shell_path_env: String,
    pub shell_proxies: ShellProxyInfo,
    pub system_proxy: SystemProxyInfo,
    pub recommended_mode: ProxyMode,
    pub installed_terminals: Vec<ExternalTerminalKind>,
    pub detected_agents: Vec<DetectedAgent>,
    /// Non-secret locally discovered model IDs & official CLI aliases per agent harness id.
    #[serde(default)]
    pub discovered_models: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LaunchMode {
    /// Start a brand-new session
    #[default]
    Fresh,
    /// Continue the most recent conversation in this directory (auto-falls back to fresh if none exists)
    ContinueLast,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeKind {
    BuiltinPty,
    ExternalTerminal,
    // Reserved for future structured protocol views (e.g. ACP) without refactoring core Session ownership
    #[allow(dead_code)]
    Acp,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Starting,
    Running,
    Idle,
    Attention,
    Stopped,
    Exited,
}

/// Why a session entered `SessionStatus::Attention` (runtime only, never persisted).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AttentionKind {
    /// Agent is blocked on a confirmation or question (deterministic Attention signal).
    Approval,
    /// Agent finished a turn and is waiting for the next instruction (done signal).
    TurnFinished,
    /// Heuristic detection without a deterministic hook (BEL / silence decay).
    Heuristic,
}

/// Short-lived runtime metrics for the fleet UI; never serialized into tasks.json or SessionInfo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionDigest {
    pub last_output_at_ms: Option<u64>,
    pub status_since_ms: u64,
    pub attention_kind: Option<AttentionKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    pub project_id: String,
    pub agent_id: String,
    pub agent_name: String,
    pub title: String,
    /// True once user explicitly named/renamed this task (stops auto-title overwrite)
    pub custom_title: bool,
    pub cwd: String,
    #[serde(default)]
    pub target: WorkspaceTarget,
    /// When set, this task runs inside an isolated Git worktree directory
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// Dedicated Git branch created for this task's worktree
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    /// Optional non-owning pinned working directory override preserved across restarts
    /// without granting worktree deletion ownership.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_cwd: Option<String>,
    pub git_branch: Option<String>,
    pub runtime: RuntimeKind,
    pub status: SessionStatus,
    pub proxy_mode: ProxyMode,
    pub local_proxy_port: Option<u16>,
    /// True when the child shell is wired to Breso's local proxy router and supports zero-restart hot switching
    pub router_wired: bool,
    /// True when a live PTY process is currently attached to this task
    pub is_live: bool,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedTask {
    pub id: String,
    pub project_id: String,
    pub agent_id: String,
    pub agent_name: String,
    pub title: String,
    #[serde(default)]
    pub custom_title: bool,
    pub cwd: String,
    #[serde(default)]
    pub target: WorkspaceTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_cwd: Option<String>,
    #[serde(default)]
    pub proxy_mode: ProxyMode,
    pub created_at: u64,
    pub last_active_at: u64,
}

impl PersistedTask {
    pub fn from_session(info: &SessionInfo, now: u64) -> Self {
        Self {
            id: info.id.clone(),
            project_id: info.project_id.clone(),
            agent_id: info.agent_id.clone(),
            agent_name: info.agent_name.clone(),
            title: info.title.clone(),
            custom_title: info.custom_title,
            cwd: info.cwd.clone(),
            target: info.target.clone(),
            worktree_path: info.worktree_path.clone(),
            worktree_branch: info.worktree_branch.clone(),
            pinned_cwd: info.pinned_cwd.clone(),
            proxy_mode: info.proxy_mode.clone(),
            created_at: info.created_at,
            last_active_at: now,
        }
    }

    pub fn to_stopped_session_info(&self) -> SessionInfo {
        SessionInfo {
            id: self.id.clone(),
            project_id: self.project_id.clone(),
            agent_id: self.agent_id.clone(),
            agent_name: self.agent_name.clone(),
            title: self.title.clone(),
            custom_title: self.custom_title,
            cwd: self.cwd.clone(),
            target: self.target.clone(),
            worktree_path: self.worktree_path.clone(),
            worktree_branch: self.worktree_branch.clone(),
            pinned_cwd: self.pinned_cwd.clone(),
            git_branch: if self.target.is_ssh() {
                None
            } else {
                crate::git_info::read_git_branch(&self.cwd)
            },
            runtime: RuntimeKind::BuiltinPty,
            status: SessionStatus::Stopped,
            proxy_mode: self.proxy_mode.clone(),
            local_proxy_port: None,
            router_wired: false,
            is_live: false,
            created_at: self.created_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyProbeResult {
    pub target: String,
    pub reachable: bool,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}
