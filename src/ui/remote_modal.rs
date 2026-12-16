use crate::models::{RemoteAccessMode, RemoteTransportKind};
use crate::platform;
use crate::qr_code::{encode_qr, QrMatrix};
use crate::remote_control::RemoteServerPhase;
use crate::ui::icons::{icon, IconKind};
use crate::ui::modals::{preview_action_btn, preview_seg_btn};
use crate::ui::palette;
use crate::ui::workspace::BresoWorkspace;
use gpui::{
    canvas, div, fill, point, prelude::*, px, rgba, size, Bounds, ClipboardItem, Context,
    FontWeight, IntoElement, MouseButton, Pixels,
};

impl BresoWorkspace {
    pub(crate) fn render_remote_control_modal(
        &self,
        max_w: Pixels,
        max_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let chrome = self.chrome();
        let rc_cfg = &self.config.remote_control;
        let snap = self.remote_control.as_ref().map(|r| r.snapshot());
        let is_active = self.remote_control.is_some();
        let phase = snap
            .as_ref()
            .map(|s| s.phase.clone())
            .unwrap_or(RemoteServerPhase::Stopped);
        let transport = rc_cfg.preferred_transport;
        let paired_devices = snap
            .as_ref()
            .map(|s| s.paired_devices.clone())
            .unwrap_or_else(|| rc_cfg.paired_devices.clone());
        let connected_ids = snap
            .as_ref()
            .map(|s| s.connected_device_ids.clone())
            .unwrap_or_default();

        let (status_lbl, status_fg, status_bg) = match &phase {
            RemoteServerPhase::Running => (
                if !connected_ids.is_empty() {
                    if lang.is_zh() {
                        format!("运行中 · {} 台手机在线", connected_ids.len())
                    } else {
                        format!("Live · {} phone online", connected_ids.len())
                    }
                } else {
                    lang.t("Live · Ready to scan", "运行中 · 等待扫码配对")
                        .to_string()
                },
                palette::status_running(),
                rgba(0x22c55e22),
            ),
            RemoteServerPhase::Starting => (
                lang.t("Establishing tunnel…", "正在建立加密隧道…")
                    .to_string(),
                palette::diff_amber(),
                rgba(0xf59e0b22),
            ),
            RemoteServerPhase::Error(_) => (
                lang.t("Needs setup", "需要配置").to_string(),
                palette::status_danger(),
                rgba(0xef444422),
            ),
            RemoteServerPhase::Stopped => (
                lang.t("Off · Local only", "已关闭 · 仅本机运行")
                    .to_string(),
                chrome.text_muted,
                chrome.surface,
            ),
        };

        // Left column: transport selector + controls + QR code card
        let mut left_col = div().flex_1().min_w_0().flex().flex_col().gap_3().child(
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome.text_secondary)
                        .child(lang.t("Connection Mode", "连接方式（无需自备服务器）")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1p5()
                        .child(preview_seg_btn(
                            lang.t("4G/5G Tunnel", "4G/5G 隧道"),
                            transport == RemoteTransportKind::CloudflareTunnel,
                            chrome,
                            cx.listener(|this, _, window, cx| {
                                this.set_remote_transport(
                                    RemoteTransportKind::CloudflareTunnel,
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ))
                        .child(preview_seg_btn(
                            "Tailscale",
                            transport == RemoteTransportKind::Tailscale,
                            chrome,
                            cx.listener(|this, _, window, cx| {
                                this.set_remote_transport(
                                    RemoteTransportKind::Tailscale,
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ))
                        .child(preview_seg_btn(
                            lang.t("Wi-Fi LAN", "局域网 Wi-Fi"),
                            transport == RemoteTransportKind::LanDirect,
                            chrome,
                            cx.listener(|this, _, window, cx| {
                                this.set_remote_transport(
                                    RemoteTransportKind::LanDirect,
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ))
                        .child(preview_seg_btn(
                            lang.t("Custom URL", "自定义反代"),
                            transport == RemoteTransportKind::CustomUrl,
                            chrome,
                            cx.listener(|this, _, window, cx| {
                                this.set_remote_transport(
                                    RemoteTransportKind::CustomUrl,
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        )),
                ),
        );

        // Transport readiness hint or Custom URL input
        match transport {
            RemoteTransportKind::CloudflareTunnel => {
                if self.remote_tools.cloudflared_path.is_some() {
                    left_col = left_col.child(
                        div()
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(7.0))
                            .bg(chrome.surface)
                            .border_1()
                            .border_color(chrome.border)
                            .text_size(px(11.0))
                            .text_color(chrome.text_secondary)
                            .child(lang.t(
                                "✓ cloudflared detected — phone needs zero apps, works over 4G/5G HTTPS.",
                                "✓ 已检测到 cloudflared — 手机无需装 App，4G/5G 扫码即连（自动 HTTPS）。",
                            )),
                    );
                } else {
                    let install_cmd = if cfg!(target_os = "macos") {
                        "brew install cloudflared"
                    } else if cfg!(target_os = "windows") {
                        "winget install Cloudflare.cloudflared"
                    } else {
                        "curl -L https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-amd64 -o ~/.local/bin/cloudflared && chmod +x ~/.local/bin/cloudflared"
                    };
                    let cmd_copy = install_cmd.to_string();
                    left_col = left_col.child(
                        div()
                            .p_2p5()
                            .rounded(px(8.0))
                            .bg(rgba(0xf59e0b16))
                            .border_1()
                            .border_color(rgba(0xf59e0b44))
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::diff_amber())
                                    .child(lang.t(
                                        "Install cloudflared once for zero-server 4G/5G access:",
                                        "需先安装一次 cloudflared（免费零服务器 4G/5G 穿透）：",
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .bg(chrome.app_bg)
                                    .child(
                                        div()
                                            .font_family(self.font_family.clone())
                                            .text_size(px(11.0))
                                            .text_color(chrome.text_primary)
                                            .truncate()
                                            .child(install_cmd),
                                    )
                                    .child(preview_action_btn(
                                        lang.t("Copy", "复制"),
                                        false,
                                        chrome,
                                        cx.listener(move |this, _, _w, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                cmd_copy.clone(),
                                            ));
                                            let msg =
                                                this.t("Install command copied", "已复制安装命令");
                                            this.set_toast(msg, false, cx);
                                            cx.stop_propagation();
                                        }),
                                    )),
                            ),
                    );
                }
            }
            RemoteTransportKind::Tailscale => {
                let ts_msg = if let Some(ref dns) = self.remote_tools.tailscale_dns_name {
                    format!("✓ Tailscale ready: https://{dns}")
                } else if let Some(ref ip) = self.remote_tools.tailscale_ip {
                    format!("✓ Tailscale IP detected: {ip}")
                } else {
                    lang.t(
                        "Tailscale not detected or not logged in on this computer.",
                        "未检测到已登录的 Tailscale（可切回「4G/5G 隧道」免安装手机 App）。",
                    )
                    .to_string()
                };
                left_col = left_col.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(7.0))
                        .bg(chrome.surface)
                        .border_1()
                        .border_color(chrome.border)
                        .text_size(px(11.0))
                        .text_color(chrome.text_secondary)
                        .child(ts_msg),
                );
            }
            RemoteTransportKind::LanDirect => {
                let ip = self.remote_tools.lan_ip.as_deref().unwrap_or("127.0.0.1");
                left_col = left_col.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(7.0))
                        .bg(chrome.surface)
                        .border_1()
                        .border_color(chrome.border)
                        .text_size(px(11.0))
                        .text_color(chrome.text_secondary)
                        .child(if lang.is_zh() {
                            format!("局域网 IP: {ip}（仅限同一 Wi-Fi 下使用）")
                        } else {
                            format!("LAN IP: {ip} (same Wi-Fi network only)")
                        }),
                );
            }
            RemoteTransportKind::CustomUrl => {
                left_col = left_col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .rounded(px(7.0))
                                .bg(chrome.surface)
                                .border_1()
                                .border_color(chrome.border_strong)
                                .px_1()
                                .child(self.remote_custom_url_input.clone()),
                        )
                        .when_some(snap.as_ref(), |d, s| {
                            d.child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(chrome.text_muted)
                                    .child(format!(
                                        "Local upstream: http://127.0.0.1:{}",
                                        s.local_port
                                    )),
                            )
                        }),
                );
            }
        }

        // Security & Sleep quick toggles
        left_col = left_col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_2p5()
                .py_2()
                .rounded(px(8.0))
                .bg(chrome.surface)
                .border_1()
                .border_color(chrome.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(chrome.text_secondary)
                                .child(lang.t("New device:", "新设备权限:")),
                        )
                        .child(preview_seg_btn(
                            lang.t("Control", "可操控"),
                            rc_cfg.default_access_mode == RemoteAccessMode::FullControl,
                            chrome,
                            cx.listener(|this, _, _w, cx| {
                                this.set_remote_default_access_mode(
                                    RemoteAccessMode::FullControl,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ))
                        .child(preview_seg_btn(
                            lang.t("Read-Only", "只读"),
                            rc_cfg.default_access_mode == RemoteAccessMode::ReadOnly,
                            chrome,
                            cx.listener(|this, _, _w, cx| {
                                this.set_remote_default_access_mode(RemoteAccessMode::ReadOnly, cx);
                                cx.stop_propagation();
                            }),
                        )),
                )
                .when(platform::IS_MACOS, |d| {
                    d.child(preview_seg_btn(
                        if rc_cfg.prevent_sleep_while_active {
                            lang.t("☕ Keep Awake", "☕ 防休眠开")
                        } else {
                            lang.t("Sleep OK", "允许休眠")
                        },
                        rc_cfg.prevent_sleep_while_active,
                        chrome,
                        cx.listener(|this, _, _w, cx| {
                            this.toggle_remote_prevent_sleep(cx);
                            cx.stop_propagation();
                        }),
                    ))
                }),
        );

        // Live QR Code / Starting / Error / Stopped body panel
        match &phase {
            RemoteServerPhase::Running => {
                if let Some(ref s) = snap {
                    let qr_payload = s
                        .pairing_url
                        .clone()
                        .or_else(|| s.public_url.clone())
                        .unwrap_or_default();
                    let pub_url = s.public_url.clone().unwrap_or_default();
                    let url_copy = pub_url.clone();
                    let pair_url_copy = qr_payload.clone();
                    let short_code = s.short_code.clone();

                    let mut qr_card = div()
                        .p_3()
                        .rounded(px(10.0))
                        .bg(chrome.app_bg)
                        .border_1()
                        .border_color(chrome.border)
                        .flex()
                        .items_center()
                        .gap_4();

                    if let Ok(matrix) = encode_qr(&qr_payload) {
                        qr_card = qr_card.child(
                            div()
                                .flex_shrink_0()
                                .p_2()
                                .rounded(px(10.0))
                                .bg(rgba(0xffffffff))
                                .child(render_qr_canvas(matrix, 168.0)),
                        );
                    }

                    let mut meta_col = div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(chrome.text_primary)
                                .child(lang.t(
                                    "Scan with Phone Camera / Safari",
                                    "手机相机 / Safari / 微信扫码即连",
                                )),
                        )
                        .child(
                            div()
                                .px_2()
                                .py_1()
                                .rounded(px(6.0))
                                .bg(chrome.surface)
                                .border_1()
                                .border_color(chrome.border)
                                .font_family(self.font_family.clone())
                                .text_size(px(10.5))
                                .text_color(palette::link_blue())
                                .truncate()
                                .child(pub_url),
                        );

                    if let Some(code) = short_code {
                        meta_col = meta_col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(chrome.text_muted)
                                        .child(lang.t("One-time code:", "一次性配对码:")),
                                )
                                .child(
                                    div()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .bg(chrome.accent_soft)
                                        .border_1()
                                        .border_color(chrome.accent_border)
                                        .font_family(self.font_family.clone())
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(chrome.accent)
                                        .child(code),
                                ),
                        );
                    } else {
                        meta_col = meta_col.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(palette::diff_amber())
                                .child(lang.t(
                                    "Pairing code used or expired — click Refresh QR to pair another phone.",
                                    "配对码已使用或过期 — 点「刷新二维码」可配对新手机。",
                                )),
                        );
                    }

                    meta_col = meta_col.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .pt_1()
                            .child(preview_action_btn(
                                lang.t("Copy Pair Link", "复制配对链接"),
                                true,
                                chrome,
                                cx.listener(move |this, _, _w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        pair_url_copy.clone(),
                                    ));
                                    let msg = this.t("Pairing URL copied", "已复制配对链接");
                                    this.set_toast(msg, false, cx);
                                    cx.stop_propagation();
                                }),
                            ))
                            .child(preview_action_btn(
                                lang.t("Copy URL", "复制地址"),
                                false,
                                chrome,
                                cx.listener(move |this, _, _w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        url_copy.clone(),
                                    ));
                                    let msg = this.t("URL copied", "已复制访问地址");
                                    this.set_toast(msg, false, cx);
                                    cx.stop_propagation();
                                }),
                            ))
                            .child(preview_action_btn(
                                lang.t("Refresh QR", "刷新二维码"),
                                false,
                                chrome,
                                cx.listener(|this, _, _w, cx| {
                                    if let Some(ref rc) = this.remote_control {
                                        rc.refresh_pairing_code();
                                        let msg = this
                                            .t(
                                                "Fresh 5-min QR code generated",
                                                "已生成新的 5 分钟一次性二维码",
                                            )
                                            .to_string();
                                        this.set_toast(msg, false, cx);
                                    }
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )),
                    );

                    qr_card = qr_card.child(meta_col);
                    left_col = left_col.child(qr_card);
                }
            }
            RemoteServerPhase::Starting => {
                left_col = left_col.child(
                    div()
                        .p_5()
                        .rounded(px(10.0))
                        .bg(chrome.app_bg)
                        .border_1()
                        .border_color(chrome.border)
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette::diff_amber())
                                .child(lang.t(
                                    "Starting encrypted tunnel…",
                                    "正在建立加密隧道，通常需要 2–5 秒…",
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(chrome.text_muted)
                                .child(lang.t(
                                "QR code will appear automatically once the HTTPS URL is ready.",
                                "拿到 HTTPS 公网地址后将自动生成二维码。",
                            )),
                        ),
                );
            }
            RemoteServerPhase::Error(err_msg) => {
                left_col = left_col.child(
                    div()
                        .p_3p5()
                        .rounded(px(10.0))
                        .bg(rgba(0xef444418))
                        .border_1()
                        .border_color(rgba(0xef444444))
                        .text_size(px(11.5))
                        .text_color(palette::status_danger())
                        .child(err_msg.clone()),
                );
            }
            RemoteServerPhase::Stopped => {
                left_col = left_col.child(
                    div()
                        .p_5()
                        .rounded(px(10.0))
                        .bg(chrome.app_bg)
                        .border_1()
                        .border_color(chrome.border)
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(icon(IconKind::Smartphone, 26.0, chrome.text_muted))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(chrome.text_primary)
                                .child(lang.t(
                                    "Remote Control is OFF by default",
                                    "远程操控默认关闭（安全起见按需开启）",
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(chrome.text_muted)
                                .child(lang.t(
                                    "Click Start above to generate a one-time QR code for your phone.",
                                    "点击右上角「开启远程控制」即可生成一次性扫码链接，支持 4G/5G 直接操作。",
                                )),
                        ),
                );
            }
        }

        // Right column: Paired Devices & Security Audit
        let mut dev_list = div()
            .id("remote-devices-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1p5();

        if paired_devices.is_empty() {
            dev_list = dev_list.child(
                div()
                    .p_4()
                    .rounded(px(8.0))
                    .bg(chrome.app_bg)
                    .border_1()
                    .border_color(chrome.border)
                    .text_size(px(11.5))
                    .text_color(chrome.text_muted)
                    .child(lang.t(
                        "No paired phones yet. Devices you authorize appear here with instant revoke control.",
                        "暂无已配对手机。扫码配对后可在此查看在线状态、切换只读/操控权限或一键吊销。",
                    )),
            );
        } else {
            for dev in paired_devices {
                let online = connected_ids.contains(&dev.id);
                let is_full = dev.access_mode == RemoteAccessMode::FullControl;
                let id_toggle = dev.id.clone();
                let id_revoke = dev.id.clone();
                let next_mode = if is_full {
                    RemoteAccessMode::ReadOnly
                } else {
                    RemoteAccessMode::FullControl
                };
                dev_list = dev_list.child(
                    div()
                        .p_2p5()
                        .rounded(px(8.0))
                        .bg(chrome.app_bg)
                        .border_1()
                        .border_color(if online {
                            chrome.accent_border
                        } else {
                            chrome.border
                        })
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .w(px(7.0))
                                                .h(px(7.0))
                                                .rounded(px(99.0))
                                                .bg(if online {
                                                    palette::status_running()
                                                } else {
                                                    chrome.text_muted
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(chrome.text_primary)
                                                .truncate()
                                                .child(dev.name.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(if online {
                                            palette::status_running()
                                        } else {
                                            chrome.text_muted
                                        })
                                        .child(if online {
                                            lang.t("Online", "在线")
                                        } else {
                                            lang.t("Offline", "离线")
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(chrome.text_muted)
                                        .truncate()
                                        .child(if dev.last_ip.is_empty() {
                                            "—".to_string()
                                        } else {
                                            dev.last_ip.clone()
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(preview_action_btn(
                                            if is_full {
                                                lang.t("Full Control", "完全操控")
                                            } else {
                                                lang.t("Read-Only", "仅只读")
                                            },
                                            false,
                                            chrome,
                                            cx.listener(move |this, _, _w, cx| {
                                                this.set_paired_device_mode(
                                                    &id_toggle, next_mode, cx,
                                                );
                                                cx.stop_propagation();
                                            }),
                                        ))
                                        .child(
                                            div()
                                                .px_2()
                                                .py(px(3.5))
                                                .rounded(px(5.5))
                                                .cursor_pointer()
                                                .bg(rgba(0xef444420))
                                                .border_1()
                                                .border_color(rgba(0xef444450))
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(palette::status_danger())
                                                .hover(|s| s.bg(rgba(0xef444434)))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |this, _, _w, cx| {
                                                        this.revoke_paired_device(&id_revoke, cx);
                                                        cx.stop_propagation();
                                                    }),
                                                )
                                                .child(lang.t("Revoke", "吊销")),
                                        ),
                                ),
                        ),
                );
            }
        }

        let right_col = div()
            .w(px(268.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .pl_3()
            .border_l_1()
            .border_color(chrome.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.text_secondary)
                            .child(lang.t("Authorized Devices", "已授权手机设备")),
                    )
                    .when(!rc_cfg.paired_devices.is_empty(), |d| {
                        d.child(
                            div()
                                .px_1p5()
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .cursor_pointer()
                                .text_size(px(10.5))
                                .text_color(palette::status_danger())
                                .hover(|s| s.bg(rgba(0xef444420)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.revoke_all_paired_devices(cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(lang.t("Revoke All", "全部吊销")),
                        )
                    }),
            )
            .child(dev_list)
            .child(
                div()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(chrome.border)
                    .text_size(px(10.0))
                    .text_color(chrome.text_muted)
                    .child(lang.t(
                        "One-time 5-min QR · SHA-256 hashed tokens · Never resizes desktop PTY",
                        "5 分钟一次性二维码 · Token 仅存 SHA-256 哈希 · 绝不打乱桌面终端尺寸",
                    )),
            );

        div()
            .w(px(800.0))
            .max_w(max_w)
            .max_h(max_h)
            .p_4()
            .rounded(px(14.0))
            .bg(chrome.surface_raised)
            .border_1()
            .border_color(chrome.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3p5()
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(
                // Modal Header
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pb_2p5()
                    .border_b_1()
                    .border_color(chrome.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconKind::Smartphone, 16.0, chrome.accent))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(chrome.text_primary)
                                    .child(lang.t("Mobile Remote Control", "手机远程操控")),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(px(99.0))
                                    .bg(status_bg)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(status_fg)
                                    .child(status_lbl),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(if is_active {
                                div()
                                    .px_3()
                                    .py_1()
                                    .rounded(px(7.0))
                                    .cursor_pointer()
                                    .bg(rgba(0xef444424))
                                    .border_1()
                                    .border_color(rgba(0xef444466))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::status_danger())
                                    .hover(|s| s.bg(rgba(0xef444438)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _w, cx| {
                                            this.stop_remote_control(cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(lang.t("Stop Remote", "停止远程控制"))
                                    .into_any_element()
                            } else {
                                preview_action_btn(
                                    lang.t("Start Remote Control", "开启远程控制"),
                                    true,
                                    chrome,
                                    cx.listener(|this, _, window, cx| {
                                        this.start_remote_control(window, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .into_any_element()
                            })
                            .child(
                                div()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(chrome.text_muted)
                                    .hover(|s| {
                                        s.bg(chrome.surface_hover).text_color(chrome.text_primary)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.close_modal(window, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child("✕"),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .min_h(px(330.0))
                    .child(left_col)
                    .child(right_col),
            )
    }
}

/// Renders an ISO/IEC 18004 QR matrix directly on GPUI Metal/DX11/Vulkan as pixel-sharp quads.
fn render_qr_canvas(matrix: QrMatrix, box_px: f32) -> impl IntoElement {
    canvas(
        move |_bounds, _window, _cx| {},
        move |bounds, _, window, _cx| {
            let n = matrix.size;
            let quiet = 2usize;
            let total_mods = n + quiet * 2;
            let side = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
            let cell = (side / (total_mods as f32)).floor().max(2.0);
            let drawn = cell * (total_mods as f32);
            let ox = f32::from(bounds.origin.x) + ((side - drawn) * 0.5).floor();
            let oy = f32::from(bounds.origin.y) + ((side - drawn) * 0.5).floor();
            let dark = rgba(0x0b0e13ff);

            for y in 0..n {
                for x in 0..n {
                    if matrix.get(x, y) {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(
                                    px(ox + ((x + quiet) as f32) * cell),
                                    px(oy + ((y + quiet) as f32) * cell),
                                ),
                                size(px(cell), px(cell)),
                            ),
                            dark,
                        ));
                    }
                }
            }
        },
    )
    .w(px(box_px))
    .h(px(box_px))
}
