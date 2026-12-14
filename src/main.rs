mod core;
mod themes;
mod ui;

// Re-export core modules at crate root so all migrated backend modules & unit tests resolve seamlessly
pub(crate) use core::{
    artifacts, config_store, env_probe, external_terminal, git_info, hook_server, iterm_profile,
    models, proxy_router, pty_protocol, pty_shell, session_manager, task_store,
};

use gpui::{
    actions, point, prelude::*, px, size, App, Bounds, Focusable, KeyBinding, Menu, MenuItem,
    SystemMenuType, TitlebarOptions, WindowBounds, WindowOptions,
};
use std::sync::Arc;
use ui::workspace::{BresoWorkspace, OpenSettings};

actions!(breso, [Quit]);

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
    let _ = log::set_logger(&LOGGER).map(|()| log::set_max_level(log::LevelFilter::Warn));

    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed initializing Breso tokio runtime"),
    );
    let sessions = Arc::new(session_manager::SessionManager::new());
    let proxy_manager = Arc::new(proxy_router::ProxyRouterManager::new());

    let sessions_for_quit = Arc::clone(&sessions);
    let proxy_for_quit = Arc::clone(&proxy_manager);
    let rt_for_quit = Arc::clone(&runtime);

    let app = gpui_platform::application();
    app.on_reopen(|cx: &mut App| {
        cx.activate(true);
    });
    app.run(move |cx: &mut App| {
        cx.activate(true);
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-,", OpenSettings, None),
        ]);

        let sessions_q = Arc::clone(&sessions_for_quit);
        let proxy_q = Arc::clone(&proxy_for_quit);
        let rt_q = Arc::clone(&rt_for_quit);
        cx.on_action(move |_: &Quit, cx: &mut App| {
            sessions_q.save_all_snapshots_and_shutdown();
            let pm = Arc::clone(&proxy_q);
            rt_q.block_on(async move {
                pm.shutdown_all().await;
            });
            cx.quit();
        });

        let sessions_close = Arc::clone(&sessions_for_quit);
        let proxy_close = Arc::clone(&proxy_for_quit);
        let rt_close = Arc::clone(&rt_for_quit);
        cx.on_app_quit(move |_cx| {
            let s = Arc::clone(&sessions_close);
            let pm = Arc::clone(&proxy_close);
            let rt = Arc::clone(&rt_close);
            async move {
                s.save_all_snapshots_and_shutdown();
                rt.block_on(async move {
                    pm.shutdown_all().await;
                });
            }
        })
        .detach();

        cx.set_menus(vec![Menu {
            name: "Breso".into(),
            items: vec![
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Quit Breso", Quit),
            ],
            disabled: false,
        }]);

        let bounds = Bounds::centered(None, size(px(1240.0), px(800.0)), cx);
        let rt = Arc::clone(&runtime);
        let sess = Arc::clone(&sessions);
        let pm = Arc::clone(&proxy_manager);

        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(760.0), px(500.0))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Breso".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(12.0), px(14.0))),
                }),
                focus: true,
                show: true,
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title("Breso");
                // Clicking macOS red close button hides Breso while keeping running agents alive;
                // clicking the Dock icon restores the window instantly; ⌘Q shuts down cleanly.
                window.on_window_should_close(cx, |_window, cx| {
                    cx.hide();
                    false
                });
                let installed_fonts = window.text_system().all_font_names();
                let ws = cx.new(|cx| BresoWorkspace::new(rt, sess, pm, installed_fonts, cx));
                let fh = ws.read(cx).terminal_view.read(cx).focus_handle(cx);
                fh.focus(window, cx);
                ws
            },
        )
        .detach_and_log_err(cx);
    });
}
