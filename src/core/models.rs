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
    /// Verified CLI arguments that open the CLI's native interactive session picker (e.g. `claude --resume`, `codex resume`)
    #[serde(default)]
    pub pick_args: Vec<String>,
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

fn default_popularity_rank() -> u16 {
    100
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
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

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectLayoutPatch {
    pub id: String,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub group_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExternalTerminalKind {
    #[default]
    Iterm2,
    TerminalApp,
    Ghostty,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalConfig {
    #[serde(default)]
    pub default_external: ExternalTerminalKind,
    /// Template for custom external terminal, supports {cwd} and {command}
    pub custom_command_template: Option<String>,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            default_external: ExternalTerminalKind::Iterm2,
            custom_command_template: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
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
}

pub fn default_terminal_theme() -> String {
    "match-iterm2".to_string()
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
            projects: Vec::new(),
            project_groups: Vec::new(),
            agents: default_agent_presets(),
            proxy_profiles: Vec::new(),
            default_proxy_mode: ProxyMode::InheritShell,
            no_proxy_rules: default_no_proxy_rules(),
            terminal_config: TerminalConfig::default(),
            terminal_theme: default_terminal_theme(),
            terminal_font_family: None,
            terminal_font_size: None,
            terminal_line_spacing: None,
            sidebar_density: default_sidebar_density(),
        }
    }
}

pub fn default_agent_presets() -> Vec<AgentPreset> {
    vec![
        AgentPreset {
            id: "claude".to_string(),
            name: "Claude Code".to_string(),
            command: "claude".to_string(),
            args: Vec::new(),
            resume_args: vec!["--continue".to_string()],
            pick_args: vec!["--resume".to_string()],
            popularity_rank: 1,
            install_command: Some("curl -fsSL https://claude.ai/install.sh | bash".to_string()),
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
            pick_args: vec!["resume".to_string()],
            popularity_rank: 2,
            install_command: Some(
                "curl -fsSL https://chatgpt.com/codex/install.sh | sh".to_string(),
            ),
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
            pick_args: Vec::new(),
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
            pick_args: Vec::new(),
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
            pick_args: Vec::new(),
            popularity_rank: 5,
            install_command: Some("curl -fsSL https://opencode.ai/v2/install | bash".to_string()),
            docs_url: Some("https://opencode.ai".to_string()),
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        },
        AgentPreset {
            id: "aider".to_string(),
            name: "Aider".to_string(),
            command: "aider".to_string(),
            args: Vec::new(),
            resume_args: Vec::new(),
            pick_args: Vec::new(),
            popularity_rank: 6,
            install_command: Some("uv tool install aider-chat".to_string()),
            docs_url: Some("https://aider.chat".to_string()),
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
            pick_args: Vec::new(),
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
    pub shell_path_env: String,
    pub shell_proxies: ShellProxyInfo,
    pub system_proxy: SystemProxyInfo,
    pub recommended_mode: ProxyMode,
    pub installed_terminals: Vec<ExternalTerminalKind>,
    pub detected_agents: Vec<DetectedAgent>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LaunchMode {
    /// Start a brand-new session
    #[default]
    Fresh,
    /// Continue the most recent conversation in this directory (auto-falls back to fresh if none exists)
    ContinueLast,
    /// Open the agent CLI's native interactive history picker
    PickHistory,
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
            git_branch: crate::git_info::read_git_branch(&self.cwd),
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

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwitchProxyResponse {
    pub session: SessionInfo,
    /// True if the running CLI picks up the change immediately on its next request
    pub hot_switched: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyProbeResult {
    pub target: String,
    pub reachable: bool,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}
