use crate::ui::palette;
use gpui::{
    div, fill, point, prelude::*, px, size, App, Bounds, ClipboardItem, Context, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, PaintQuad, Pixels, Point, Render, ShapedLine,
    SharedString, Style, TextRun, UTF16Selection, Window,
};
use std::ops::Range;

type TextChangeCallback = Box<dyn Fn(&str, &mut Window, &mut App) + 'static>;
type EscapeCallback = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// Lightweight native GPUI single-line text input with full macOS NSTextInputClient IME support.
pub struct TextInput {
    focus_handle: FocusHandle,
    content: String,
    placeholder: SharedString,
    cursor: usize, // byte offset in `content`
    marked_range: Option<Range<usize>>,
    selected_all: bool,
    font_size: f32,
    on_change: Option<TextChangeCallback>,
    on_submit: Option<TextChangeCallback>,
    on_escape: Option<EscapeCallback>,
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: String::new(),
            placeholder: placeholder.into(),
            cursor: 0,
            marked_range: None,
            selected_all: false,
            font_size: 12.5,
            on_change: None,
            on_submit: None,
            on_escape: None,
        }
    }

    pub fn with_font_size(mut self, size: f32) -> Self {
        self.font_size = size;
        self
    }

    pub fn on_change(mut self, cb: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Box::new(cb));
        self
    }

    pub fn on_submit(mut self, cb: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
        self.on_submit = Some(Box::new(cb));
        self
    }

    pub fn on_escape(mut self, cb: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_escape = Some(Box::new(cb));
        self
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.content = text.into();
        self.cursor = self.content.len();
        self.marked_range = None;
        self.selected_all = false;
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.content.clear();
        self.cursor = 0;
        self.marked_range = None;
        self.selected_all = false;
        cx.notify();
    }

    fn emit_change(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cb) = &self.on_change {
            let snapshot = self.content.clone();
            cb(&snapshot, window, cx);
        }
    }

    fn utf16_to_byte_offset(&self, utf16_offset: usize) -> usize {
        let mut u16_pos = 0usize;
        for (byte_idx, ch) in self.content.char_indices() {
            if u16_pos >= utf16_offset {
                return byte_idx;
            }
            u16_pos += ch.len_utf16();
        }
        self.content.len()
    }

    fn byte_to_utf16_offset(&self, byte_offset: usize) -> usize {
        let clamped = byte_offset.min(self.content.len());
        self.content[..clamped].encode_utf16().count()
    }

    fn prev_char_boundary(&self, pos: usize) -> usize {
        if pos == 0 {
            return 0;
        }
        let mut p = pos.min(self.content.len()) - 1;
        while p > 0 && !self.content.is_char_boundary(p) {
            p -= 1;
        }
        p
    }

    fn next_char_boundary(&self, pos: usize) -> usize {
        if pos >= self.content.len() {
            return self.content.len();
        }
        let mut p = pos + 1;
        while p < self.content.len() && !self.content.is_char_boundary(p) {
            p += 1;
        }
        p
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.marked_range.is_some() {
            return;
        }
        let ks = &event.keystroke;
        let cmd = ks.modifiers.platform;
        let key = ks.key.as_str();

        if cmd && !ks.modifiers.control && !ks.modifiers.alt {
            match key {
                "a" => {
                    self.selected_all = !self.content.is_empty();
                    self.cursor = self.content.len();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "c" => {
                    if !self.content.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(self.content.clone()));
                    }
                    cx.stop_propagation();
                    return;
                }
                "x" => {
                    if !self.content.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(self.content.clone()));
                        self.content.clear();
                        self.cursor = 0;
                        self.selected_all = false;
                        self.emit_change(window, cx);
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        let single_line = text.replace(['\r', '\n'], " ");
                        self.replace_text_in_range(None, &single_line, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    if self.selected_all {
                        self.content.clear();
                        self.cursor = 0;
                        self.selected_all = false;
                    } else if self.cursor > 0 {
                        self.content.drain(..self.cursor);
                        self.cursor = 0;
                    }
                    self.emit_change(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "left" => {
                    self.cursor = 0;
                    self.selected_all = false;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    self.cursor = self.content.len();
                    self.selected_all = false;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            }
        }

        match key {
            "enter" => {
                if let Some(cb) = &self.on_submit {
                    let snapshot = self.content.clone();
                    cb(&snapshot, window, cx);
                    cx.stop_propagation();
                }
            }
            "escape" => {
                if let Some(cb) = &self.on_escape {
                    cb(window, cx);
                    cx.stop_propagation();
                }
            }
            "backspace" => {
                if self.selected_all {
                    self.content.clear();
                    self.cursor = 0;
                    self.selected_all = false;
                    self.emit_change(window, cx);
                } else if self.cursor > 0 {
                    let prev = self.prev_char_boundary(self.cursor);
                    self.content.drain(prev..self.cursor);
                    self.cursor = prev;
                    self.emit_change(window, cx);
                }
                cx.notify();
                cx.stop_propagation();
            }
            "delete" => {
                if self.selected_all {
                    self.content.clear();
                    self.cursor = 0;
                    self.selected_all = false;
                    self.emit_change(window, cx);
                } else if self.cursor < self.content.len() {
                    let next = self.next_char_boundary(self.cursor);
                    self.content.drain(self.cursor..next);
                    self.emit_change(window, cx);
                }
                cx.notify();
                cx.stop_propagation();
            }
            "left" => {
                self.selected_all = false;
                self.cursor = self.prev_char_boundary(self.cursor);
                cx.notify();
                cx.stop_propagation();
            }
            "right" => {
                self.selected_all = false;
                self.cursor = self.next_char_boundary(self.cursor);
                cx.notify();
                cx.stop_propagation();
            }
            "home" => {
                self.selected_all = false;
                self.cursor = 0;
                cx.notify();
                cx.stop_propagation();
            }
            "end" => {
                self.selected_all = false;
                self.cursor = self.content.len();
                cx.notify();
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let start = self.utf16_to_byte_offset(range.start);
        let end = self.utf16_to_byte_offset(range.end);
        *adjusted_range = Some(self.byte_to_utf16_offset(start)..self.byte_to_utf16_offset(end));
        Some(self.content[start..end].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.selected_all {
            let end = self.byte_to_utf16_offset(self.content.len());
            Some(UTF16Selection {
                range: 0..end,
                reversed: false,
            })
        } else {
            let pos = self.byte_to_utf16_offset(self.cursor);
            Some(UTF16Selection {
                range: pos..pos,
                reversed: false,
            })
        }
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|r| self.byte_to_utf16_offset(r.start)..self.byte_to_utf16_offset(r.end))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clean = text.replace(['\r', '\n'], "");
        let byte_range = if let Some(r) = range {
            self.utf16_to_byte_offset(r.start)..self.utf16_to_byte_offset(r.end)
        } else if let Some(marked) = self.marked_range.take() {
            marked
        } else if self.selected_all {
            self.selected_all = false;
            0..self.content.len()
        } else {
            self.cursor..self.cursor
        };
        let start = byte_range.start.min(self.content.len());
        let end = byte_range.end.min(self.content.len()).max(start);
        self.content.replace_range(start..end, &clean);
        self.cursor = start + clean.len();
        self.marked_range = None;
        self.emit_change(window, cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let byte_range = if let Some(r) = range {
            self.utf16_to_byte_offset(r.start)..self.utf16_to_byte_offset(r.end)
        } else if let Some(marked) = self.marked_range.take() {
            marked
        } else if self.selected_all {
            self.selected_all = false;
            0..self.content.len()
        } else {
            self.cursor..self.cursor
        };
        let start = byte_range.start.min(self.content.len());
        let end = byte_range.end.min(self.content.len()).max(start);
        self.content.replace_range(start..end, new_text);
        if new_text.is_empty() {
            self.marked_range = None;
            self.cursor = start;
        } else {
            self.marked_range = Some(start..(start + new_text.len()));
            self.cursor = if let Some(sel) = new_selected_range {
                let rel_bytes = new_text
                    .char_indices()
                    .scan(0usize, |u16_acc, (b, c)| {
                        let cur = *u16_acc;
                        *u16_acc += c.len_utf16();
                        Some((cur, b))
                    })
                    .find(|(u, _)| *u >= sel.end)
                    .map(|(_, b)| b)
                    .unwrap_or(new_text.len());
                start + rel_bytes
            } else {
                start + new_text.len()
            };
        }
        self.emit_change(window, cx);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(Bounds::new(
            point(
                element_bounds.origin.x + px(8.0),
                element_bounds.origin.y + px(2.0),
            ),
            size(px(2.0), element_bounds.size.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.byte_to_utf16_offset(self.cursor))
    }
}

struct TextInputLineElement {
    entity: Entity<TextInput>,
    content: String,
    placeholder: SharedString,
    cursor: usize,
    marked_range: Option<Range<usize>>,
    selected_all: bool,
    focused: bool,
    font_size: f32,
}

struct TextInputLayoutState {
    shaped: Option<ShapedLine>,
    cursor_x: Pixels,
    show_placeholder: bool,
}

impl gpui::Element for TextInputLineElement {
    type RequestLayoutState = ();
    type PrepaintState = TextInputLayoutState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = gpui::relative(1.0).into();
        style.size.height = px(self.font_size + 6.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let style = window.text_style();
        let font = style.font();
        let font_size = px(self.font_size);
        let show_placeholder = self.content.is_empty();
        let display = if show_placeholder {
            self.placeholder.clone()
        } else {
            SharedString::from(self.content.clone())
        };
        let color = if show_placeholder {
            palette::text_muted().into()
        } else {
            palette::text_primary().into()
        };
        let run = TextRun {
            len: display.len(),
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = if display.is_empty() {
            None
        } else {
            Some(
                window
                    .text_system()
                    .shape_line(display, font_size, &[run], None),
            )
        };
        let cursor_x = if show_placeholder {
            px(0.0)
        } else if let Some(ref s) = shaped {
            s.x_for_index(self.cursor.min(self.content.len()))
        } else {
            px(0.0)
        };
        TextInputLayoutState {
            shaped,
            cursor_x,
            show_placeholder,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.entity.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.entity.clone()),
            cx,
        );

        let line_height = px(self.font_size + 6.0);
        if self.selected_all && !self.content.is_empty() {
            if let Some(ref s) = prepaint.shaped {
                window.paint_quad(fill(
                    Bounds::new(
                        bounds.origin,
                        size(s.width.min(bounds.size.width), line_height),
                    ),
                    palette::accent_soft(),
                ));
            }
        }

        if let Some(ref s) = prepaint.shaped {
            let _ = s.paint(
                bounds.origin,
                line_height,
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
        }

        if let Some(ref marked) = self.marked_range {
            if let Some(ref s) = prepaint.shaped {
                let x0 = s.x_for_index(marked.start.min(self.content.len()));
                let x1 = s.x_for_index(marked.end.min(self.content.len()));
                window.paint_quad(fill(
                    Bounds::new(
                        point(
                            bounds.origin.x + x0,
                            bounds.origin.y + line_height - px(1.5),
                        ),
                        size((x1 - x0).max(px(4.0)), px(1.5)),
                    ),
                    palette::accent(),
                ));
            }
        }

        if self.focused {
            let cx_pos = if prepaint.show_placeholder {
                px(0.0)
            } else {
                prepaint.cursor_x.min(bounds.size.width - px(2.0))
            };
            window.paint_quad(PaintQuad {
                bounds: Bounds::new(
                    point(bounds.origin.x + cx_pos, bounds.origin.y + px(2.0)),
                    size(px(1.5), line_height - px(4.0)),
                ),
                corner_radii: Default::default(),
                background: palette::accent().into(),
                border_widths: Default::default(),
                border_color: gpui::transparent_black(),
                border_style: Default::default(),
            });
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let border_col = if focused {
            palette::accent_border()
        } else {
            palette::border()
        };
        div()
            .flex()
            .items_center()
            .w_full()
            .overflow_hidden()
            .px_2()
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(palette::app_bg())
            .border_1()
            .border_color(border_col)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseDownEvent, window, cx| {
                    this.focus_handle.focus(window, cx);
                    this.selected_all = false;
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .child(TextInputLineElement {
                entity: cx.entity(),
                content: self.content.clone(),
                placeholder: self.placeholder.clone(),
                cursor: self.cursor,
                marked_range: self.marked_range.clone(),
                selected_all: self.selected_all,
                focused,
                font_size: self.font_size,
            })
    }
}
