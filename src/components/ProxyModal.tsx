import { useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  Activity,
  Check,
  CheckCircle2,
  FolderOpen,
  Palette,
  Pencil,
  Plus,
  RefreshCw,
  Settings,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import {
  deleteProxyProfile,
  probeProxyMode,
  refreshEnvironment,
  saveAppConfig,
  saveProxyProfile,
} from "../api";
import { TERMINAL_THEMES } from "../themes";
import type {
  AppConfig,
  DetectedEnvironment,
  ExternalTerminalKind,
  ProxyMode,
  ProxyProbeResult,
  ProxyProfile,
} from "../types";
import {
  formatTerminalLabel,
  getActiveSystemProxyAddr,
  parseProxyModeKey,
  proxyModeKey,
} from "../types";

interface ProxyModalProps {
  config: AppConfig;
  env: DetectedEnvironment;
  onConfigChange: (cfg: AppConfig) => void;
  onEnvChange: (env: DetectedEnvironment) => void;
  onSaved: (message: string) => void;
  onClose: () => void;
}

export function ProxyModal({
  config,
  env,
  onConfigChange,
  onEnvChange,
  onSaved,
  onClose,
}: ProxyModalProps) {
  const [editingProfileId, setEditingProfileId] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [upstreamUrl, setUpstreamUrl] = useState("http://127.0.0.1:7897");
  const [caCertPath, setCaCertPath] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [savedIndicator, setSavedIndicator] = useState(false);
  const [saving, setSaving] = useState(false);
  const [noProxyText, setNoProxyText] = useState(
    config.no_proxy_rules.join(", ")
  );
  const [customTermTpl, setCustomTermTpl] = useState(
    config.terminal_config.custom_command_template ?? ""
  );
  const [probing, setProbing] = useState(false);
  const [probeMode, setProbeMode] = useState<ProxyMode>(
    config.default_proxy_mode
  );
  const [probeResults, setProbeResults] = useState<ProxyProbeResult[] | null>(
    null
  );
  const [refreshing, setRefreshing] = useState(false);

  const bodyRef = useRef<HTMLDivElement | null>(null);

  // Close modal cleanly with Escape
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onClose]);

  const flashSaved = () => {
    setSavedIndicator(true);
    window.setTimeout(() => setSavedIndicator(false), 1800);
  };

  const showError = (msg: string) => {
    setError(msg);
    bodyRef.current?.scrollTo({ top: 0, behavior: "smooth" });
  };

  const handleSelectTheme = async (themeId: string) => {
    setError(null);
    try {
      const updated = await saveAppConfig({
        ...config,
        terminal_theme: themeId,
      });
      onConfigChange(updated);
      flashSaved();
    } catch (err) {
      showError(String(err));
    }
  };

  const handleAddOrUpdateProfile = async () => {
    setError(null);
    if (!name.trim()) {
      showError("Please enter a profile name (e.g. Clash, US-Node, Corp).");
      return;
    }
    const existing = editingProfileId
      ? config.proxy_profiles.find((p) => p.id === editingProfileId)
      : undefined;
    const profile: ProxyProfile = {
      id: editingProfileId ?? `prof-${Date.now()}`,
      name: name.trim(),
      upstream_url: upstreamUrl.trim(),
      ca_cert_path: caCertPath.trim() ? caCertPath.trim() : null,
      no_proxy_extra: existing?.no_proxy_extra ?? [],
    };
    try {
      const updated = await saveProxyProfile(profile);
      onConfigChange(updated);
      setEditingProfileId(null);
      setName("");
      setUpstreamUrl("http://127.0.0.1:7897");
      setCaCertPath("");
      flashSaved();
    } catch (err) {
      showError(String(err));
    }
  };

  const handleStartEditProfile = (p: ProxyProfile) => {
    setEditingProfileId(p.id);
    setName(p.name);
    setUpstreamUrl(p.upstream_url);
    setCaCertPath(p.ca_cert_path ?? "");
    setError(null);
  };

  const handleCancelEditProfile = () => {
    setEditingProfileId(null);
    setName("");
    setUpstreamUrl("http://127.0.0.1:7897");
    setCaCertPath("");
    setError(null);
  };

  const handlePickCaCert = async () => {
    try {
      const selected = await open({
        directory: false,
        multiple: false,
        title: "Select Custom CA Certificate (.pem / .crt)",
        filters: [{ name: "Certificates", extensions: ["pem", "crt", "cer"] }],
      });
      if (selected && !Array.isArray(selected)) {
        setCaCertPath(selected);
      }
    } catch {
      // ignore dialog cancellation
    }
  };

  const handleDeleteProfile = async (profileId: string) => {
    setError(null);
    try {
      const updated = await deleteProxyProfile(profileId);
      onConfigChange(updated);
      if (editingProfileId === profileId) {
        handleCancelEditProfile();
      }
      if (probeMode.type === "custom" && probeMode.profile_id === profileId) {
        setProbeMode(updated.default_proxy_mode);
      }
      flashSaved();
    } catch (err) {
      showError(String(err));
    }
  };

  const persistTextFields = async (baseConfig: AppConfig): Promise<AppConfig> => {
    const rules = noProxyText
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    const tpl = customTermTpl.trim() ? customTermTpl.trim() : null;
    const sameRules =
      rules.length === baseConfig.no_proxy_rules.length &&
      rules.every((r, i) => r === baseConfig.no_proxy_rules[i]);
    const sameTpl =
      (baseConfig.terminal_config.custom_command_template ?? null) === tpl;
    if (sameRules && sameTpl) return baseConfig;
    const updated = await saveAppConfig({
      ...baseConfig,
      no_proxy_rules: rules,
      terminal_config: {
        ...baseConfig.terminal_config,
        custom_command_template: tpl,
      },
    });
    onConfigChange(updated);
    flashSaved();
    return updated;
  };

  const handleSaveAndClose = async () => {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      let latestConfig = config;

      // If the user filled out a custom proxy name but clicked Save directly, persist it too
      if (name.trim()) {
        const existing = editingProfileId
          ? config.proxy_profiles.find((p) => p.id === editingProfileId)
          : undefined;
        const profile: ProxyProfile = {
          id: editingProfileId ?? `prof-${Date.now()}`,
          name: name.trim(),
          upstream_url: upstreamUrl.trim(),
          ca_cert_path: caCertPath.trim() ? caCertPath.trim() : null,
          no_proxy_extra: existing?.no_proxy_extra ?? [],
        };
        latestConfig = await saveProxyProfile(profile);
        setEditingProfileId(null);
        setName("");
        setCaCertPath("");
      }

      const rules = noProxyText
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);

      const updated = await saveAppConfig({
        ...latestConfig,
        no_proxy_rules: rules,
        terminal_config: {
          ...latestConfig.terminal_config,
          custom_command_template: customTermTpl.trim()
            ? customTermTpl.trim()
            : null,
        },
      });
      onConfigChange(updated);
      onSaved("Settings saved");
      onClose();
    } catch (err) {
      showError(String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleSetDefaultProxy = async (key: string) => {
    setError(null);
    const mode = parseProxyModeKey(key);
    try {
      const updated = await saveAppConfig({
        ...config,
        default_proxy_mode: mode,
      });
      onConfigChange(updated);
      flashSaved();
    } catch (err) {
      showError(String(err));
    }
  };

  const handleSetDefaultTerminal = async (term: ExternalTerminalKind) => {
    setError(null);
    try {
      const updated = await saveAppConfig({
        ...config,
        terminal_config: {
          ...config.terminal_config,
          default_external: term,
        },
      });
      onConfigChange(updated);
      flashSaved();
    } catch (err) {
      showError(String(err));
    }
  };

  const handleProbe = async () => {
    setProbing(true);
    setError(null);
    try {
      const results = await probeProxyMode(probeMode);
      setProbeResults(results);
    } catch (err) {
      showError(String(err));
    } finally {
      setProbing(false);
    }
  };

  const handleRefreshEnv = async () => {
    setRefreshing(true);
    try {
      const fresh = await refreshEnvironment();
      onEnvChange(fresh);
    } finally {
      setRefreshing(false);
    }
  };

  const sysAddr = getActiveSystemProxyAddr(env.system_proxy);
  const shellAddr =
    env.shell_proxies.https_proxy ||
    env.shell_proxies.http_proxy ||
    env.shell_proxies.all_proxy;

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-panel" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div className="modal-title">
            <Settings size={15} />
            <span>Settings</span>
            {savedIndicator && (
              <span className="saved-pill">
                <Check size={11} />
                <span>Saved</span>
              </span>
            )}
          </div>
          <button className="icon-btn" onClick={onClose} title="Close (Esc)">
            <X size={16} />
          </button>
        </div>

        <div className="modal-body" ref={bodyRef}>
          {error && <div className="error-banner">{error}</div>}

          {/* Section 1: Terminal Theme */}
          <section className="settings-section">
            <div className="section-head">
              <h3 className="section-title-icon">
                <Palette size={13} />
                <span>Terminal Theme</span>
              </h3>
            </div>
            <div className="theme-grid">
              {TERMINAL_THEMES.map((preset) => {
                const selected = config.terminal_theme === preset.id;
                return (
                  <button
                    key={preset.id}
                    className={`theme-card ${selected ? "selected" : ""}`}
                    onClick={() => void handleSelectTheme(preset.id)}
                  >
                    <div className="theme-swatches">
                      {preset.previewSwatches.map((hex, idx) => (
                        <span
                          key={idx}
                          className="swatch-dot"
                          style={{ backgroundColor: hex }}
                        />
                      ))}
                    </div>
                    <span className="theme-name">{preset.name}</span>
                  </button>
                );
              })}
            </div>
          </section>

          {/* Section 2: Network Proxy */}
          <section className="settings-section">
            <div className="section-head">
              <h3>Default Network Proxy</h3>
              <button
                className="ghost-btn"
                onClick={handleRefreshEnv}
                disabled={refreshing}
              >
                <RefreshCw size={12} className={refreshing ? "spin" : ""} />
                <span>Re-detect</span>
              </button>
            </div>
            <p className="hint-text">
              Detected on this Mac — macOS System Proxy:{" "}
              <code>{sysAddr ?? (env.system_proxy.pac_enabled ? "PAC Auto-Config" : "Off")}</code> · Shell Env Proxy:{" "}
              <code>{shellAddr ?? "Not set"}</code>
            </p>
            {env.system_proxy.pac_enabled && !sysAddr && (
              <p className="hint-text pac-notice">
                PAC script detected
                {env.system_proxy.pac_url ? ` (${env.system_proxy.pac_url})` : ""}.
                Breso bridges explicit HTTP/SOCKS5 proxies — use{" "}
                <strong>Follow Terminal</strong> or add a{" "}
                <strong>Custom Proxy</strong> profile below.
              </p>
            )}
            <div className="field-row">
              <label>Default Proxy for New Tasks</label>
              <select
                value={proxyModeKey(config.default_proxy_mode)}
                onChange={(e) => void handleSetDefaultProxy(e.target.value)}
              >
                <option value="inherit_shell">
                  Follow Terminal (keep ~/.zshrc or TUN untouched)
                </option>
                <option value="sync_system">
                  System Proxy {sysAddr ? `(${sysAddr})` : "(currently off)"}
                </option>
                <option value="direct">
                  Direct (disable proxy for new tasks)
                </option>
                {config.proxy_profiles.map((p) => (
                  <option key={p.id} value={`custom:${p.id}`}>
                    {p.name} ({p.upstream_url})
                  </option>
                ))}
              </select>
            </div>

            <div className="profile-list">
              {config.proxy_profiles.map((p) => (
                <div
                  key={p.id}
                  className={`profile-item ${editingProfileId === p.id ? "editing" : ""}`}
                >
                  <div>
                    <div className="profile-name">{p.name}</div>
                    <div className="profile-url">
                      {p.upstream_url}
                      {p.ca_cert_path ? ` · CA: ${p.ca_cert_path}` : ""}
                    </div>
                  </div>
                  <div className="profile-item-actions">
                    <button
                      className="icon-btn"
                      onClick={() => handleStartEditProfile(p)}
                      title="Edit profile"
                    >
                      <Pencil size={13} />
                    </button>
                    <button
                      className="icon-btn danger"
                      onClick={() => void handleDeleteProfile(p.id)}
                      title="Delete profile"
                    >
                      <Trash2 size={14} />
                    </button>
                  </div>
                </div>
              ))}
            </div>

            <div className="add-profile-grid">
              <input
                type="text"
                placeholder="Custom proxy name (e.g. Clash JP)"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
              <input
                type="text"
                placeholder="http://127.0.0.1:7897 or socks5://127.0.0.1:1080"
                value={upstreamUrl}
                onChange={(e) => setUpstreamUrl(e.target.value)}
              />
              <div className="ca-input-wrap">
                <input
                  type="text"
                  placeholder="Optional CA .pem path (enterprise proxy)"
                  value={caCertPath}
                  onChange={(e) => setCaCertPath(e.target.value)}
                />
                <button
                  type="button"
                  className="icon-btn"
                  title="Browse .pem file"
                  onClick={() => void handlePickCaCert()}
                >
                  <FolderOpen size={14} />
                </button>
              </div>
              <div className="profile-form-btns">
                <button
                  className="secondary-btn"
                  onClick={() => void handleAddOrUpdateProfile()}
                >
                  {editingProfileId ? <Check size={14} /> : <Plus size={14} />}
                  <span>
                    {editingProfileId ? "Update Proxy" : "Add Custom Proxy"}
                  </span>
                </button>
                {editingProfileId && (
                  <button
                    className="ghost-btn"
                    onClick={handleCancelEditProfile}
                  >
                    Cancel
                  </button>
                )}
              </div>
            </div>

            <div className="field-row">
              <label>
                NO_PROXY Bypass Rules (127.0.0.1 &amp; localhost are always
                bypassed)
              </label>
              <input
                type="text"
                value={noProxyText}
                onChange={(e) => setNoProxyText(e.target.value)}
                onBlur={() => void persistTextFields(config)}
                placeholder="localhost, 127.0.0.1, ::1, .local, .internal.corp"
              />
            </div>

            <div className="probe-row">
              <select
                value={proxyModeKey(probeMode)}
                onChange={(e) =>
                  setProbeMode(parseProxyModeKey(e.target.value))
                }
              >
                <option value="inherit_shell">
                  Follow Terminal ({shellAddr ?? "Direct / TUN"})
                </option>
                <option value="sync_system">
                  System Proxy {sysAddr ? `(${sysAddr})` : "(Off)"}
                </option>
                <option value="direct">Direct</option>
                {config.proxy_profiles.map((p) => (
                  <option key={p.id} value={`custom:${p.id}`}>
                    {p.name} ({p.upstream_url})
                  </option>
                ))}
              </select>
              <button
                className="secondary-btn"
                onClick={() => void handleProbe()}
                disabled={probing}
              >
                <Activity size={14} />
                <span>{probing ? "Testing..." : "Test AI Endpoints"}</span>
              </button>
            </div>
            {probeResults && (
              <div className="probe-results">
                {probeResults.map((r) => (
                  <div key={r.target} className="probe-item">
                    {r.reachable ? (
                      <CheckCircle2 size={14} className="ok-icon" />
                    ) : (
                      <XCircle size={14} className="err-icon" />
                    )}
                    <span className="probe-target">{r.target}</span>
                    <span className="probe-meta">
                      {r.reachable
                        ? `${r.latency_ms} ms`
                        : r.error || "Unreachable"}
                    </span>
                  </div>
                ))}
              </div>
            )}
          </section>

          {/* Section 3: External Terminal */}
          <section className="settings-section">
            <h3>External Terminal</h3>
            <div className="field-row">
              <label>Preferred Local Terminal</label>
              <select
                value={config.terminal_config.default_external}
                onChange={(e) =>
                  void handleSetDefaultTerminal(
                    e.target.value as ExternalTerminalKind
                  )
                }
              >
                {env.installed_terminals.map((t) => (
                  <option key={t} value={t}>
                    {formatTerminalLabel(t)}
                  </option>
                ))}
              </select>
            </div>
            <div className="field-row">
              <label>
                Custom Terminal Command (optional, supports{" "}
                <code>{"{cwd}"}</code> &amp; <code>{"{command}"}</code>)
              </label>
              <input
                type="text"
                value={customTermTpl}
                onChange={(e) => setCustomTermTpl(e.target.value)}
                onBlur={() => void persistTextFields(config)}
                placeholder="e.g. wezterm start --cwd {cwd} -- /bin/zsh -ilc {command}"
              />
            </div>
          </section>
        </div>

        <div className="modal-footer">
          <button className="secondary-btn" onClick={onClose} disabled={saving}>
            Close
          </button>
          <button
            className="primary-btn"
            onClick={() => void handleSaveAndClose()}
            disabled={saving}
          >
            {saving ? "Saving..." : "Save & Close"}
          </button>
        </div>
      </div>
    </div>
  );
}
