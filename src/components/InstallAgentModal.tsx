import { useEffect, useState } from "react";
import { Check, Copy, Download, ExternalLink, RefreshCw, Terminal, X } from "lucide-react";
import { openExternalUrl } from "../api";
import type { AgentPreset } from "../types";

interface InstallAgentModalProps {
  agent: AgentPreset;
  onRunInShell: (installCommand: string, agentName: string) => void;
  onRedetect: () => Promise<void>;
  onClose: () => void;
}

export function InstallAgentModal({
  agent,
  onRunInShell,
  onRedetect,
  onClose,
}: InstallAgentModalProps) {
  const [copied, setCopied] = useState(false);
  const [rescanning, setRescanning] = useState(false);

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

  const handleCopy = async () => {
    if (!agent.install_command) return;
    try {
      await navigator.clipboard.writeText(agent.install_command);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // ignore clipboard errors
    }
  };

  const handleRescan = async () => {
    setRescanning(true);
    try {
      await onRedetect();
    } finally {
      setRescanning(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="install-modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div className="modal-title">
            <Download size={15} />
            <span>Install {agent.name}</span>
          </div>
          <button className="icon-btn" onClick={onClose} title="Close">
            <X size={15} />
          </button>
        </div>

        <div className="install-body">
          <p className="hint-text">
            <code>{agent.command}</code> was not found in your login shell{" "}
            <code>PATH</code>. Install it locally to launch it directly inside
            Breso:
          </p>

          {agent.install_command ? (
            <div className="install-cmd-box">
              <code>{agent.install_command}</code>
              <button
                className="icon-btn"
                onClick={handleCopy}
                title="Copy command"
              >
                {copied ? <Check size={14} className="ok-icon" /> : <Copy size={14} />}
              </button>
            </div>
          ) : (
            <div className="install-cmd-box">
              <span>
                Please follow the official installation guide for{" "}
                <strong>{agent.name}</strong>.
              </span>
            </div>
          )}

          {agent.docs_url && (
            <p className="install-docs">
              Docs:{" "}
              <button
                type="button"
                className="docs-link-btn"
                onClick={() => void openExternalUrl(agent.docs_url!)}
              >
                <code>{agent.docs_url}</code>
                <ExternalLink size={11} />
              </button>
            </p>
          )}

          <div className="install-actions">
            <button
              className="secondary-btn"
              onClick={handleRescan}
              disabled={rescanning}
            >
              <RefreshCw size={13} className={rescanning ? "spin" : ""} />
              <span>{rescanning ? "Scanning..." : "Re-detect"}</span>
            </button>
            {agent.install_command && (
              <button
                className="primary-btn"
                onClick={() => {
                  onRunInShell(agent.install_command!, agent.name);
                  onClose();
                }}
              >
                <Terminal size={13} />
                <span>Run Install in Shell</span>
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
