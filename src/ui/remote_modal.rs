use crate::qr_code::{encode_qr, QrMatrix};
use crate::remote_control::{RemoteErrorKind, RemoteServerPhase, RemoteStatusHint};
use crate::ui::icons::{icon, IconKind};
use crate::ui::modals::preview_action_btn;
use crate::ui::palette;
use crate::ui::workspace::BresoWorkspace;
use gpui::{
    canvas, div, fill, point, prelude::*, px, rgba, size, Bounds, ClipboardItem, Context,
    FontWeight, IntoElement, MouseButton, Pixels,
};

impl BresoWorkspace {
    /// Single-path, zero-config Scan-and-Go Phone Control card:
    /// always establishes a public encrypted tunnel with full interactive control — scan and go.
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
                        format!("{} 台手机在线", connected_ids.len())
                    } else {
                        format!("{} online", connected_ids.len())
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
                lang.t("Connecting…", "连接中…").to_string(),
            ),
            RemoteServerPhase::Error { kind, .. } => (
                palette::status_danger(),
                match kind {
                    RemoteErrorKind::Disconnected => lang.t("Disconnected", "已断开").to_string(),
                    RemoteErrorKind::ConfigRequired => lang.t("Needs Setup", "待配置").to_string(),
                    _ => lang.t("Failed", "连接失败").to_string(),
                },
            ),
            RemoteServerPhase::Stopped => (chrome.text_muted, lang.t("Off", "已关闭").to_string()),
        };

        let hero = match &phase {
            RemoteServerPhase::Running => {
                let s = snap.as_ref();
                let qr_payload = s
                    .and_then(|x| x.pairing_url.clone().or_else(|| x.public_url.clone()))
                    .unwrap_or_default();
                let short_code = s.and_then(|x| x.short_code.clone());
                let link_copy = qr_payload.clone();

                let mut box_el = div()
                    .w_full()
                    .py_5()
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
                            .child(render_qr_canvas(matrix, 200.0)),
                    );
                }

                box_el = box_el.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(chrome.text_secondary)
                        .child(lang.t(
                            "Scan with your phone to control remotely",
                            "手机扫一扫，直接远程查看与输入",
                        )),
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
                            .pt_1()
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
                                                this.t("Remote link copied", "已复制远程访问链接");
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
                                            .t("Fresh QR code generated", "已刷新扫码二维码")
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
                        lang.t("Preparing remote connection…", "首次自动准备远程通道…"),
                        lang.t(
                            "One-time setup, takes a few seconds.",
                            "仅首次需要几秒钟，完成后自动生成二维码。",
                        ),
                    ),
                    RemoteStatusHint::VerifyingReachability => (
                        lang.t("Verifying public reachability…", "正在验证公网连通性…"),
                        lang.t(
                            "Checking tunnel health before showing QR code.",
                            "确认手机端可直接访问后再展示二维码。",
                        ),
                    ),
                    _ => (
                        lang.t("Generating QR code…", "正在生成扫码二维码…"),
                        lang.t(
                            "Establishing encrypted connection…",
                            "正在建立公网加密连接，通常只需 2–4 秒。",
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
            RemoteServerPhase::Error { kind, detail } => {
                let summary_msg = match kind {
                    RemoteErrorKind::RateLimited => lang.t(
                        "Free public tunnel is temporarily rate-limited on this IP. Retry or switch to a stable channel.",
                        "当前网络的免费公网隧道触发了上游限流，请稍后重试，或切换至稳定通道（Tailscale / Cloudflare / 自定义端口）。",
                    ),
                    RemoteErrorKind::NetworkBlocked => lang.t(
                        "Public tunnel could not be reached from the internet. Check network/firewall or switch to a stable channel.",
                        "内置公网隧道当前无法连通，请检查网络/防火墙后重试，或切换至更稳定的连接通道。",
                    ),
                    RemoteErrorKind::Disconnected => lang.t(
                        "Remote tunnel disconnected. Click Retry to reconnect with a fresh QR code.",
                        "远程隧道已断开，点击重试即可重新建立连接。",
                    ),
                    RemoteErrorKind::ConfigRequired => lang.t(
                        "The selected stable remote channel needs configuration before connecting.",
                        "当前选用的稳定远程通道尚未完成配置，请前往「设置 → 手机远程」检查。",
                    ),
                    RemoteErrorKind::SetupFailed => lang.t(
                        "Failed initializing remote tunnel component. Retry or choose another channel in Settings.",
                        "远程隧道组件初始化失败，请重试或在设置中切换其他通道。",
                    ),
                };
                let diag_line = detail.clone();
                div()
                    .w_full()
                    .py_5()
                    .px_4()
                    .rounded(px(14.0))
                    .bg(rgba(0xef444414))
                    .border_1()
                    .border_color(rgba(0xef444444))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2p5()
                    .child(
                        div()
                            .w_full()
                            .text_size(px(12.0))
                            .text_color(palette::status_danger())
                            .child(summary_msg),
                    )
                    .when(!diag_line.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .px_2p5()
                                .py_1()
                                .rounded(px(6.0))
                                .bg(chrome.surface)
                                .border_1()
                                .border_color(chrome.border)
                                .font_family(self.font_family.clone())
                                .text_size(px(10.0))
                                .text_color(chrome.text_muted)
                                .truncate()
                                .child(diag_line),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .pt_1()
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
                                    .hover(|s| s.opacity(0.90))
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
                            .child(preview_action_btn(
                                lang.t("Switch Channel…", "切换稳定通道…"),
                                false,
                                chrome,
                                cx.listener(|this, _, _w, cx| {
                                    this.open_remote_settings(cx);
                                    cx.stop_propagation();
                                }),
                            )),
                    )
                    .into_any_element()
            }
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

        // Compact paired phone rows (only shown when at least 1 phone is paired)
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
                            .child(lang.t("Connected Phones", "已配对手机")),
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
                                .child(lang.t("Disconnect All", "全部断开")),
                        )
                    }),
            );

            for dev in paired_devices.into_iter().take(4) {
                let online = connected_ids.contains(&dev.id);
                let id_revoke = dev.id.clone();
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
                );
            }
            Some(list)
        };

        div()
            .w(px(364.0))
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
            .when(is_active, |d| {
                d.child(
                    div().pt_0p5().flex().justify_center().child(
                        div()
                            .px_3()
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
                            .child(lang.t("Turn Off Phone Control", "关闭远程操控")),
                    ),
                )
            })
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
