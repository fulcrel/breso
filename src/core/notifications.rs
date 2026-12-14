#[cfg(not(target_os = "macos"))]
use crate::platform;
use std::process::Command;

/// Sends a native OS desktop notification without any heavy runtime dependency.
/// - macOS: uses `terminal-notifier` if present (enabling click-to-focus exact session via `Breso focus <id>`),
///   otherwise falls back cleanly to built-in `osascript` `display notification`.
/// - Windows: PowerShell WinRT Toast notification (hidden window, zero console flash).
/// - Linux: `notify-send`.
pub fn send_desktop_notification(
    title: &str,
    subtitle: &str,
    body: &str,
    focus_session_id: Option<&str>,
) {
    let title = title.to_string();
    let subtitle = subtitle.to_string();
    let body = body.to_string();
    let sid = focus_session_id.map(str::to_string);

    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            if let Some(ref session_id) = sid {
                if let Ok(exe) = std::env::current_exe() {
                    let exec_cmd = format!(
                        "'{}' focus '{}'",
                        exe.to_string_lossy().replace('\'', "'\\''"),
                        session_id.replace('\'', "'\\''")
                    );
                    let tn = Command::new("terminal-notifier")
                        .args([
                            "-title",
                            &title,
                            "-subtitle",
                            &subtitle,
                            "-message",
                            &body,
                            "-sound",
                            "Glass",
                            "-group",
                            &format!("breso-{session_id}"),
                            "-execute",
                            &exec_cmd,
                        ])
                        .output();
                    if tn.is_ok_and(|o| o.status.success()) {
                        return;
                    }
                }
            }
            let script = build_macos_notification_script(&title, &subtitle, &body);
            let _ = Command::new("/usr/bin/osascript")
                .args(["-e", &script])
                .output();
        }

        #[cfg(target_os = "windows")]
        {
            let _ = sid;
            let ps = build_windows_toast_script(&title, &subtitle, &body);
            let mut cmd = platform::background_command("powershell.exe");
            let _ = cmd
                .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
                .output();
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _ = sid;
            let full_body = if subtitle.is_empty() {
                body
            } else {
                format!("{subtitle}\n{body}")
            };
            let mut cmd = platform::background_command("notify-send");
            let _ = cmd.args([&title, &full_body]).output();
        }
    });
}

pub(crate) fn escape_applescript_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], " ")
}

pub(crate) fn build_macos_notification_script(title: &str, subtitle: &str, body: &str) -> String {
    let t = escape_applescript_string(title);
    let sub = escape_applescript_string(subtitle);
    let b = escape_applescript_string(body);
    if sub.is_empty() {
        format!("display notification \"{b}\" with title \"{t}\" sound name \"Glass\"")
    } else {
        format!(
            "display notification \"{b}\" with title \"{t}\" subtitle \"{sub}\" sound name \"Glass\""
        )
    }
}

#[allow(dead_code)]
pub(crate) fn escape_xml_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
        .replace(['\r', '\n'], " ")
}

#[allow(dead_code)]
pub(crate) fn build_windows_toast_script(title: &str, subtitle: &str, body: &str) -> String {
    let header = if subtitle.is_empty() {
        escape_xml_text(title)
    } else {
        format!("{} · {}", escape_xml_text(title), escape_xml_text(subtitle))
    };
    let msg = escape_xml_text(body);
    format!(
        "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
         $xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
         $xml.LoadXml('<toast><visual><binding template=\"ToastText02\"><text id=\"1\">{header}</text><text id=\"2\">{msg}</text></binding></visual></toast>'); \
         $toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
         [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Breso').Show($toast)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_applescript_and_windows_toast_payloads_safely() {
        let mac = build_macos_notification_script("Breso", "proj \"api\"", "Line1\nLine2 \\ done");
        assert!(mac.contains("display notification \"Line1 Line2 \\\\ done\""));
        assert!(mac.contains("subtitle \"proj \\\"api\\\"\""));

        let win = build_windows_toast_script("Breso", "a&b", "x < y > z");
        assert!(win.contains("Breso · a&amp;b"));
        assert!(win.contains("x &lt; y &gt; z"));
    }
}
