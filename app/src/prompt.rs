//! A keyboard-usable replacement for GPUI's fallback prompt, which on
//! Linux is mouse-only. Enter picks the highlighted button, Tab and the
//! arrow keys move the highlight, Escape picks the last (cancel) button.
//! At level `Critical` that button is highlighted first. A long detail
//! scrolls (wheel, Page Up and Down).

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, PromptButton, PromptHandle, PromptLevel,
    PromptResponse, RenderablePromptHandle, ScrollHandle, Window, div, prelude::*, px,
};

use hubert_render::gpui_shaper::hsla;

use crate::workspace::CurrentTheme;

pub struct KeyboardPrompt {
    message: String,
    detail: Option<String>,
    buttons: Vec<PromptButton>,
    selected: usize,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl EventEmitter<PromptResponse> for KeyboardPrompt {}

impl Focusable for KeyboardPrompt {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

pub fn build(
    level: PromptLevel,
    message: &str,
    detail: Option<&str>,
    buttons: &[PromptButton],
    handle: PromptHandle,
    window: &mut Window,
    cx: &mut App,
) -> RenderablePromptHandle {
    let view = cx.new(|cx| KeyboardPrompt {
        message: message.to_string(),
        detail: detail.map(str::to_string),
        buttons: buttons.to_vec(),
        selected: if matches!(level, PromptLevel::Critical) { buttons.len().saturating_sub(1) } else { 0 },
        scroll: ScrollHandle::new(),
        focus: cx.focus_handle(),
    });
    handle.with_view(view, window, cx)
}

impl KeyboardPrompt {
    fn key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.buttons.len().max(1);
        match ev.keystroke.key.as_str() {
            "enter" | "space" => cx.emit(PromptResponse(self.selected)),
            "escape" => cx.emit(PromptResponse(n - 1)),
            "tab" | "down" | "right" if !ev.keystroke.modifiers.shift => self.selected = (self.selected + 1) % n,
            "tab" | "up" | "left" => self.selected = (self.selected + n - 1) % n,
            key @ ("pageup" | "pagedown") => {
                let page = self.scroll.bounds().size.height * 0.9;
                let max = self.scroll.max_offset().y;
                let mut at = self.scroll.offset();
                at.y = (at.y + if key == "pageup" { page } else { -page }).clamp(-max, px(0.));
                self.scroll.set_offset(at);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for KeyboardPrompt {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.try_global::<CurrentTheme>().map(|t| t.0.clone());
        let ui = theme.as_ref().map(|t| t.ui).unwrap_or_default();
        let buttons = self.buttons.iter().enumerate().map(|(ix, b)| {
            let selected = ix == self.selected;
            div()
                .id(ix)
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if selected { hsla(ui.accent) } else { hsla(ui.border) })
                .when(selected, |d| d.bg(hsla(ui.selected)))
                .cursor_pointer()
                .child(b.label().clone())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(PromptResponse(ix))))
        });
        div().absolute().size_full().flex().items_center().justify_center().bg(hsla(ui.overlay)).child(
            div()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::key_down))
                .w(px(480.))
                .p_4()
                .gap_2()
                .flex()
                .flex_col()
                .bg(hsla(ui.panel))
                .border_1()
                .border_color(hsla(ui.border))
                .rounded_lg()
                .shadow_lg()
                .child(div().text_color(hsla(ui.panel_text)).child(self.message.clone()))
                .children(self.detail.clone().map(|d| {
                    div()
                        .id("detail")
                        .max_h(window.viewport_size().height * 0.6)
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .text_sm()
                        .text_color(hsla(ui.title))
                        .child(d)
                }))
                .child(div().flex().flex_row().flex_wrap().justify_end().gap_2().mt_2().children(buttons))
                .child(
                    div().text_xs().text_color(hsla(ui.dimmed)).child("Enter: choose   Tab/arrows: move   Esc: cancel"),
                ),
        )
    }
}
