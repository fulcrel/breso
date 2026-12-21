#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod core;
mod themes;
mod ui;

// Re-export core modules at crate root so all backend modules & unit tests resolve seamlessly
pub(crate) use core::{
    artifacts, config_store, credential_guard, env_probe, external_terminal, git_info, git_ops,
    git_worktree, hook_server, ipc_server, iterm_profile, local_preview, models, notifications,
    platform, proxy_router, pty_protocol, pty_shell, qr_code, remote_control, remote_ssh, routing,
    session_manager, task_store, team,
};

#[cfg(target_os = "macos")]
use gpui::SystemMenuType;
use gpui::{
    actions, point, prelude::*, px, size, App, Bounds, Focusable, KeyBinding, Menu, MenuItem,
    TitlebarOptions, WindowBounds, WindowOptions,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use ui::workspace::{BresoWorkspace, OpenSettings};

actions!(breso, [Quit]);

pub(crate) fn apply_app_menus(lang: models::UiLanguage, cx: &mut App) {
    let settings_lbl = lang.t("Settings…", "设置…");
    let quit_lbl = lang.t("Quit Breso", "退出 Breso");
    #[cfg(target_os = "macos")]
    {
        let services_lbl = lang.t("Services", "服务");
        cx.set_menus(vec![Menu {
            name: "Breso".into(),
            items: vec![
                MenuItem::action(settings_lbl, OpenSettings),
                MenuItem::separator(),
                MenuItem::os_submenu(services_lbl, SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action(quit_lbl, Quit),
            ],
            disabled: false,
        }]);
    }
    #[cfg(not(target_os = "macos"))]
    cx.set_menus(vec![Menu {
        name: "Breso".into(),
        items: vec![
            MenuItem::action(settings_lbl, OpenSettings),
            MenuItem::separator(),
            MenuItem::action(quit_lbl, Quit),
        ],
        disabled: false,
    }]);
}

struct StderrLogger;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }
    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("[Breso][{}] {}", record.level(), record.args());
        }
    }
    fn flush(&self) {}
}

static LOGGER: StderrLogger = StderrLogger;

fn main() {
    let cli_args: Vec<String> = std::env::args().collect();

    // Fast-path 1: OpenSSH `SSH_ASKPASS` responder (<5ms exit, zero GUI init).
    // Invoked directly by OpenSSH when `use_keychain_password` is enabled on an SSH project;
    // retrieves the password strictly from macOS Keychain / Windows Credential Manager.
    if let Some(code) = remote_ssh::maybe_handle_ssh_askpass(&cli_args) {
        std::process::exit(code);
    }

    // Fast-path 2: self-invoked hook emitter (`Breso --emit-hook ...`): runs synchronously in <5ms
    // with zero GPUI/Tokio startup so Claude/Codex hooks work identically on macOS, Windows, and Linux.
    if cli_args.get(1).map(String::as_str) == Some("--emit-hook") {
        let code = hook_server::emit_hook_from_cli(&cli_args[2..]);
        std::process::exit(code);
    }

    // Fast-path 3: local CLI control plane (`Breso list|new|send|tail|focus`) (<5ms exit, zero GUI init).
    if let Some(code) = ipc_server::maybe_handle_cli_subcommand(&cli_args) {
        std::process::exit(code);
    }

    // Isolated synthetic fleet showcase: no config/tasks/IPC/Hook/proxy/IM/PTY are created.
    if cli_args.get(1).map(String::as_str) == Some("--demo") {
        ui::demo_app::run_demo_app();
        return;
    }

    let _ = log::set_logger(&LOGGER).map(|()| log::set_max_level(log::LevelFilter::Warn));

    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed initializing Breso tokio runtime"),
    );
    let sessions = Arc::new(session_manager::SessionManager::new());
    let proxy_manager = Arc::new(proxy_router::ProxyRouterManager::new());
    let (ipc_server, ipc_rx) = match ipc_server::IpcServer::start() {
        Ok((srv, rx)) => (Some(Arc::new(srv)), Some(rx)),
        Err(e) => {
            log::warn!("IPC server disabled: {e}");
            (None, None)
        }
    };
    let ipc_rx_slot = Arc::new(std::sync::Mutex::new(ipc_rx));
    let shutdown_done = Arc::new(AtomicBool::new(false));

    let run_shutdown_once = {
        let sessions = Arc::clone(&sessions);
        let proxy_manager = Arc::clone(&proxy_manager);
        let runtime = Arc::clone(&runtime);
        let shutdown_done = Arc::clone(&shutdown_done);
        let ipc_server = ipc_server.clone();
        Arc::new(move || {
            if shutdown_done.swap(true, Ordering::AcqRel) {
                return;
            }
            if let Some(ref srv) = ipc_server {
                srv.shutdown();
            }
            sessions.save_all_snapshots_and_shutdown();
            let pm = Arc::clone(&proxy_manager);
            runtime.block_on(async move {
                pm.shutdown_all().await;
            });
        })
    };

    let app = gpui_platform::application();
    app.on_reopen(|cx: &mut App| {
        cx.activate(true);
    });
    app.run(move |cx: &mut App| {
        cx.activate(true);
        #[cfg(target_os = "macos")]
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-,", OpenSettings, None),
        ]);
        #[cfg(not(target_os = "macos"))]
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-q", Quit, None),
            KeyBinding::new("ctrl-,", OpenSettings, None),
        ]);

        let shutdown_for_action = Arc::clone(&run_shutdown_once);
        cx.on_action(move |_: &Quit, cx: &mut App| {
            shutdown_for_action();
            cx.quit();
        });

        let shutdown_for_quit = Arc::clone(&run_shutdown_once);
        cx.on_app_quit(move |_cx| {
            let shutdown = Arc::clone(&shutdown_for_quit);
            async move {
                shutdown();
            }
        })
        .detach();

        let initial_lang = config_store::load_config().language;
        apply_app_menus(initial_lang, cx);

        let bounds = Bounds::centered(None, size(px(1240.0), px(800.0)), cx);
        let rt = Arc::clone(&runtime);
        let sess = Arc::clone(&sessions);
        let pm = Arc::clone(&proxy_manager);
        let ipc_rx_for_win = Arc::clone(&ipc_rx_slot);
        let shutdown_for_close = Arc::clone(&run_shutdown_once);

        let titlebar = TitlebarOptions {
            title: Some("Breso".into()),
            appears_transparent: true,
            traffic_light_position: if cfg!(target_os = "macos") {
                Some(point(px(12.0), px(14.0)))
            } else {
                None
            },
        };

        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(760.0), px(500.0))),
                titlebar: Some(titlebar),
                focus: true,
                show: true,
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title("Breso");
                // macOS: clicking the red close button hides the app while keeping agents alive
                // (Dock icon restores instantly; ⌘Q exits cleanly).
                // Windows/Linux: no Dock exists, so closing the window exits cleanly without leaving zombies.
                window.on_window_should_close(cx, move |_window, cx| {
                    if cfg!(target_os = "macos") {
                        cx.hide();
                        false
                    } else {
                        shutdown_for_close();
                        cx.quit();
                        true
                    }
                });
                let installed_fonts = window.text_system().all_font_names();
                let rx_opt = ipc_rx_for_win
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                let ws = cx.new(|cx| {
                    BresoWorkspace::new(rt, sess, pm, installed_fonts, rx_opt, window, cx)
                });
                let fh = ws.read(cx).terminal_view.read(cx).focus_handle(cx);
                fh.focus(window, cx);
                ws
            },
        )
        .detach_and_log_err(cx);
    });
}
