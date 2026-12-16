use crate::models::{RemoteAccessMode, RemoteTransportKind};
use crate::platform;
use crate::qr_code::{encode_qr, QrMatrix};
use crate::remote_control::{RemoteServerPhase, RemoteStatusHint};
use crate::ui::icons::{icon, IconKind};
use crate::ui::modals::{preview_action_btn, preview_seg_btn};
use crate::ui::palette;
use crate::ui::workspace::BresoWorkspace;
use gpui::{
    canvas, div, fill, point, prelude::*, px, rgba, size, Bounds, ClipboardItem, Context,
    FontWeight, IntoElement, MouseButton, Pixels,
};

impl BresoWorkspace {
    /// Apple/WeChat-inspired single-step Scan-and-Go Phone Control card:
    /// opens directly into a crisp centered QR code with zero network jargon or mode matrices.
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
        let status_hint = snap
            .as_ref()
            .map(|s| s.status_hint)
            .unwrap_or(RemoteStatusHint::ConnectingTunnel);
        let paired_devices = snap
            .as_ref()
            .map(|s| s.paired_devices.clone())
            .unwrap_or_else(|| rc_cfg.paired_devices.clone());
        let connected_ids = snap
            .as_ref()
            .map(|s| s.connected_device_ids.clone())
            .unwrap_or_default();

        let (dot_color, badge_text) = match &phase {
            RemoteServerPhase::Running => {
                if !connected_ids.is_empty() {
                    let lbl = if lang.is_zh() {
                        format!("{} 台手机已连接", connected_ids.len())
                    } else {
                        format!("{} phone online", connected_ids.len())
                    };
                    (palette::status_running(), lbl)
                } else {
                    (
                        palette::status_running(),
                        lang.t("Ready to scan", "等待扫码").to_string(),
                    )
                }
            }
            RemoteServerPhase::Starting => (
                palette::diff_amber(),
                lang.t("Connecting…", "准备中…").to_string(),
            ),
            RemoteServerPhase::Error(_) => (
                palette::status_danger(),
                lang.t("Unavailable", "连接失败").to_string(),
            ),
            RemoteServerPhase::Stopped => (chrome.text_muted, lang.t("Off", "已关闭").to_string()),
        };

        // Main center hero stage: ONLY the QR code (or clean loading / off state)
        let hero = match &phase {
            RemoteServerPhase::Running => {
                let s = snap.as_ref();
                let qr_payload = s
                    .and_then(|x| x.pairing_url.clone().or_else(|| x.public_url.clone()))
                    .unwrap_or_default();
                let short_code = s.and_then(|x| x.short_code.clone());
                let link_copy = qr_payload.clone();

                let subtitle = match status_hint {
                    RemoteStatusHint::LiveLanFallback => lang.t(
                        "Same Wi-Fi ready (public tunnel unreachable on this network)",
                        "手机连同一 Wi-Fi 扫一扫即用（当前网络暂无法建立公网隧道）",
                    ),
                    RemoteStatusHint::LiveLanOnly => lang.t(
                        "Scan with phone camera on the same Wi-Fi network",
                        "手机连同一 Wi-Fi，用相机或微信扫一扫即连",
                    ),
                    _ => lang.t(
                        "Scan with phone camera — works on 4G/5G & Wi-Fi, no app needed",
                        "手机相机 / 微信直接扫，无需装 App，4G/5G 与 Wi-Fi 通用",
                    ),
                };

                let mut box_el = div()
                    .w_full()
                    .py_4()
                    .px_4()
                    .rounded(px(14.0))
                    .bg(chrome.app_bg)
                    .border_1()
                    .border_color(chrome.border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3();

                if let Ok(matrix) = encode_qr(&qr_payload) {
                    box_el = box_el.child(
                        div()
                            .p_2p5()
                            .rounded(px(14.0))
                            .bg(rgba(0xffffffff))
                            .shadow_md()
                            .child(render_qr_canvas(matrix, 196.0)),
                    );
                }

                box_el = box_el.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(chrome.text_secondary)
                        .child(subtitle),
                );

                if let Some(code) = short_code {
                    box_el = box_el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .px_2p5()
                            .py(px(3.0))
                            .rounded(px(99.0))
                            .bg(chrome.surface)
                            .border_1()
                            .border_color(chrome.border)
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(chrome.text_muted)
                                    .child(lang.t("Code", "配对码")),
                            )
                            .child(
                                div()
                                    .font_family(self.font_family.clone())
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(chrome.text_primary)
                                    .child(code),
                            ),
                    );
                }

                box_el
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .pt_0p5()
                            .child(
                                div()
                                    .px_3p5()
                                    .py_1p5()
                                    .rounded(px(8.0))
                                    .bg(chrome.cta_bg)
                                    .shadow_sm()
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(chrome.cta_fg)
                                    .hover(|s| s.opacity(0.90))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _w, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                link_copy.clone(),
                                            ));
                                            let msg =
                                                this.t("Scan link copied", "已复制手机访问链接");
                                            this.set_toast(msg, false, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(lang.t("Copy Link", "复制链接")),
                            )
                            .child(preview_action_btn(
                                lang.t("Refresh QR", "刷新二维码"),
                                false,
                                chrome,
                                cx.listener(|this, _, _w, cx| {
                                    if let Some(ref rc) = this.remote_control {
                                        rc.refresh_pairing_code();
                                        let msg = this
                                            .t("Fresh QR code generated", "已生成新的扫码二维码")
                                            .to_string();
                                        this.set_toast(msg, false, cx);
                                    }
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )),
                    )
                    .into_any_element()
            }
            RemoteServerPhase::Starting => {
                let (title_msg, sub_msg) = match status_hint {
                    RemoteStatusHint::DownloadingTunnel => (
                        lang.t(
                            "Setting up secure 4G/5G channel…",
                            "首次自动准备 4G/5G 安全通道…",
                        ),
                        lang.t(
                            "One-time setup, takes a few seconds. QR code will appear automatically.",
                            "仅首次需要几秒钟，完成后将自动弹出二维码。",
                        ),
                    ),
                    _ => (
                        lang.t("Generating QR code…", "正在生成专属二维码…"),
                        lang.t(
                            "Establishing encrypted connection, usually 2–4 seconds.",
                            "正在建立加密连接，通常只需 2–4 秒。",
                        ),
                    ),
                };
                div()
                    .w_full()
                    .py_8()
                    .px_5()
                    .rounded(px(14.0))
                    .bg(chrome.app_bg)
                    .border_1()
                    .border_color(chrome.border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(icon(IconKind::Smartphone, 28.0, chrome.accent))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.text_primary)
                            .child(title_msg),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(chrome.text_muted)
                            .child(sub_msg),
                    )
                    .into_any_element()
            }
            RemoteServerPhase::Error(err_msg) => div()
                .w_full()
                .py_6()
                .px_5()
                .rounded(px(14.0))
                .bg(rgba(0xef444414))
                .border_1()
                .border_color(rgba(0xef444444))
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette::status_danger())
                        .child(err_msg.clone()),
                )
                .child(
                    div()
                        .px_3p5()
                        .py_1p5()
                        .rounded(px(8.0))
                        .bg(chrome.cta_bg)
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome.cta_fg)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.stop_remote_control(cx);
                                this.start_remote_control(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Retry", "重试")),
                )
                .into_any_element(),
            RemoteServerPhase::Stopped => div()
                .w_full()
                .py_8()
                .px_5()
                .rounded(px(14.0))
                .bg(chrome.app_bg)
                .border_1()
                .border_color(chrome.border)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .child(icon(IconKind::Smartphone, 28.0, chrome.text_muted))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome.text_primary)
                        .child(lang.t("Phone Control is Off", "手机远程操控已关闭")),
                )
                .child(
                    div()
                        .px_4()
                        .py_1p5()
                        .rounded(px(8.0))
                        .bg(chrome.cta_bg)
                        .shadow_sm()
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome.cta_fg)
                        .hover(|s| s.opacity(0.90))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.start_remote_control(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Generate QR Code", "开启并生成二维码")),
                )
                .into_any_element(),
        };

        // Compact paired-device list (hidden completely when no phones are paired -> zero visual noise)
        let devices_section = if paired_devices.is_empty() {
            None
        } else {
            let mut list = div().w_full().flex().flex_col().gap_1().child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_0p5()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.text_muted)
                            .child(lang.t("Paired Phones", "已配对手机")),
                    )
                    .when(paired_devices.len() > 1, |d| {
                        d.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(palette::status_danger())
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.revoke_all_paired_devices(cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(lang.t("Revoke All", "全部断开")),
                        )
                    }),
            );

            for dev in paired_devices.into_iter().take(4) {
                let online = connected_ids.contains(&dev.id);
                let is_full = dev.access_mode == RemoteAccessMode::FullControl;
                let id_toggle = dev.id.clone();
                let id_revoke = dev.id.clone();
                let next_mode = if is_full {
                    RemoteAccessMode::ReadOnly
                } else {
                    RemoteAccessMode::FullControl
                };
                list = list.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(8.0))
                        .bg(chrome.surface)
                        .border_1()
                        .border_color(if online {
                            chrome.accent_border
                        } else {
                            chrome.border
                        })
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
                                .child(div().w(px(6.5)).h(px(6.5)).rounded_full().bg(if online {
                                    palette::status_running()
                                } else {
                                    chrome.text_muted
                                }))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(chrome.text_primary)
                                        .truncate()
                                        .child(dev.name),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(preview_action_btn(
                                    if is_full {
                                        lang.t("Control", "可操控")
                                    } else {
                                        lang.t("Read-Only", "仅只读")
                                    },
                                    false,
                                    chrome,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.set_paired_device_mode(&id_toggle, next_mode, cx);
                                        cx.stop_propagation();
                                    }),
                                ))
                                .child(
                                    div()
                                        .px_2()
                                        .py(px(3.0))
                                        .rounded(px(5.5))
                                        .cursor_pointer()
                                        .text_size(px(10.5))
                                        .text_color(palette::status_danger())
                                        .hover(|s| s.bg(rgba(0xef444422)))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _w, cx| {
                                                this.revoke_paired_device(&id_revoke, cx);
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(lang.t("Remove", "移除")),
                                ),
                        ),
                );
            }
            Some(list)
        };

        // Optional collapsed drawer for power users (hidden by default so 99% of users only see QR)
        let is_lan_only = rc_cfg.preferred_transport == RemoteTransportKind::LanDirect;
        let options_drawer = self.remote_options_expanded.then(|| {
            div()
                .w_full()
                .p_2p5()
                .rounded(px(10.0))
                .bg(chrome.surface)
                .border_1()
                .border_color(chrome.border)
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(chrome.text_secondary)
                                .child(lang.t("Default permission", "新扫码默认权限")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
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
                                        this.set_remote_default_access_mode(
                                            RemoteAccessMode::ReadOnly,
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }),
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(chrome.text_secondary)
                                .child(lang.t("Network scope", "连接范围")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(preview_seg_btn(
                                    lang.t("Auto (4G/5G)", "自动 (4G/5G)"),
                                    !is_lan_only,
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
                                    lang.t("Wi-Fi Only", "仅同 Wi-Fi"),
                                    is_lan_only,
                                    chrome,
                                    cx.listener(|this, _, window, cx| {
                                        this.set_remote_transport(
                                            RemoteTransportKind::LanDirect,
                                            window,
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }),
                                )),
                        ),
                )
                .when(platform::IS_MACOS, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(chrome.text_secondary)
                                    .child(lang.t("Keep Mac awake", "连接期间防休眠")),
                            )
                            .child(preview_seg_btn(
                                if rc_cfg.prevent_sleep_while_active {
                                    lang.t("On", "已开启")
                                } else {
                                    lang.t("Off", "已关闭")
                                },
                                rc_cfg.prevent_sleep_while_active,
                                chrome,
                                cx.listener(|this, _, _w, cx| {
                                    this.toggle_remote_prevent_sleep(cx);
                                    cx.stop_propagation();
                                }),
                            )),
                    )
                })
        });

        div()
            .w(px(410.0))
            .max_w(max_w)
            .max_h(max_h)
            .p_4()
            .rounded(px(16.0))
            .bg(chrome.surface_raised)
            .border_1()
            .border_color(chrome.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(
                // Minimal Header
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconKind::Smartphone, 15.5, chrome.accent))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(chrome.text_primary)
                                    .child(lang.t("Phone Control", "手机扫码操控")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(px(99.0))
                                    .bg(chrome.surface)
                                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color))
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(chrome.text_secondary)
                                            .child(badge_text),
                                    ),
                            ),
                    )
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
                            .hover(|s| s.bg(chrome.surface_hover).text_color(chrome.text_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("✕"),
                    ),
            )
            .child(hero)
            .when_some(devices_section, |d, el| d.child(el))
            .when_some(options_drawer, |d, el| d.child(el))
            .child(
                // Minimal Footer: Stop Remote (left) + Collapsed Options toggle (right)
                div()
                    .pt_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(if is_active {
                        div()
                            .px_2p5()
                            .py_1()
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette::status_danger())
                            .hover(|s| s.bg(rgba(0xef444420)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _w, cx| {
                                    this.stop_remote_control(cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("Turn Off", "关闭远程"))
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    })
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(chrome.text_muted)
                            .hover(|s| s.bg(chrome.surface_hover).text_color(chrome.text_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _w, cx| {
                                    this.remote_options_expanded = !this.remote_options_expanded;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(if self.remote_options_expanded {
                                lang.t("Options ▴", "选项 ▴")
                            } else {
                                lang.t("Options ▾", "选项 ▾")
                            }),
                    ),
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
