//! A keyboard-usable replacement for GPUI's fallback prompt, which on
//! Linux is mouse-only. Enter picks the highlighted button, Tab and the
//! arrow keys move the highlight, Escape picks the last (cancel) button.

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, PromptButton, PromptHandle, PromptLevel,
    PromptResponse, RenderablePromptHandle, Window, div, prelude::*, px, rgb, rgba,
};

pub struct KeyboardPrompt {
    message: String,
    detail: Option<String>,
    buttons: Vec<PromptButton>,
    selected: usize,
    focus: FocusHandle,
}

impl EventEmitter<PromptResponse> for KeyboardPrompt {}

impl Focusable for KeyboardPrompt {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

pub fn build(
    _level: PromptLevel,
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
        selected: 0,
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
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for KeyboardPrompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let buttons = self.buttons.iter().enumerate().map(|(ix, b)| {
            let selected = ix == self.selected;
            div()
                .id(ix)
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if selected { rgb(0x0b5cd5) } else { rgb(0xbbbbbb) })
                .when(selected, |d| d.bg(rgba(0x0b5cd520)))
                .cursor_pointer()
                .child(b.label().clone())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(PromptResponse(ix))))
        });
        div().absolute().size_full().flex().items_center().justify_center().bg(rgba(0x00000040)).child(
            div()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::key_down))
                .w(px(360.))
                .p_4()
                .gap_2()
                .flex()
                .flex_col()
                .bg(rgb(0xffffff))
                .rounded_lg()
                .shadow_lg()
                .child(div().text_color(rgb(0x1f2328)).child(self.message.clone()))
                .children(self.detail.clone().map(|d| div().text_sm().text_color(rgb(0x555555)).child(d)))
                .child(div().flex().flex_row().justify_end().gap_2().mt_2().children(buttons))
                .child(
                    div().text_xs().text_color(rgb(0x888888)).child("Enter: choose   Tab/arrows: move   Esc: cancel"),
                ),
        )
    }
}
