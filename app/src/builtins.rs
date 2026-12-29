//! Built-in commands: the names Scheme declares with `define-builtin`,
//! mapped to the GPUI actions that carry them out. An action goes to the
//! focused element. The file browser has no built-ins: its commands are
//! Scheme (`scheme/hubert/files.scm`).

use gpui::Action;
use hubert_render::editor as e;

use crate::{picker as p, workspace as w};

/// The action for built-in command `name`.
pub fn action(name: &str) -> Option<Box<dyn Action>> {
    let a: Box<dyn Action> = match name {
        "move-left" => Box::new(e::MoveLeft),
        "move-right" => Box::new(e::MoveRight),
        "move-up" => Box::new(e::MoveUp),
        "move-down" => Box::new(e::MoveDown),
        "select-left" => Box::new(e::SelectLeft),
        "select-right" => Box::new(e::SelectRight),
        "select-up" => Box::new(e::SelectUp),
        "select-down" => Box::new(e::SelectDown),
        "move-word-left" => Box::new(e::MoveWordLeft),
        "move-word-right" => Box::new(e::MoveWordRight),
        "select-word-left" => Box::new(e::SelectWordLeft),
        "select-word-right" => Box::new(e::SelectWordRight),
        "move-line-start" => Box::new(e::MoveLineStart),
        "move-line-end" => Box::new(e::MoveLineEnd),
        "select-line-start" => Box::new(e::SelectLineStart),
        "select-line-end" => Box::new(e::SelectLineEnd),
        "move-doc-start" => Box::new(e::MoveDocStart),
        "move-doc-end" => Box::new(e::MoveDocEnd),
        "select-doc-start" => Box::new(e::SelectDocStart),
        "select-doc-end" => Box::new(e::SelectDocEnd),
        "page-up" => Box::new(e::PageUp),
        "page-down" => Box::new(e::PageDown),
        "select-page-up" => Box::new(e::SelectPageUp),
        "select-page-down" => Box::new(e::SelectPageDown),
        "select-all" => Box::new(e::SelectAll),
        "delete-backward" => Box::new(e::Backspace),
        "delete-forward" => Box::new(e::Delete),
        "newline" => Box::new(e::Newline),
        "indent" => Box::new(e::Tab),
        "copy" => Box::new(e::Copy),
        "cut" => Box::new(e::Cut),
        "paste" => Box::new(e::Paste),
        "undo" => Box::new(e::Undo),
        "redo" => Box::new(e::Redo),
        "fill-paragraph" => Box::new(e::FillParagraph),
        "delete-word-backward" => Box::new(e::DeleteWordBackward),
        "delete-word-forward" => Box::new(e::DeleteWordForward),
        "delete-to-line-start" => Box::new(e::DeleteToLineStart),
        "delete-to-line-end" => Box::new(e::DeleteToLineEnd),
        "delete-line" => Box::new(e::DeleteLine),
        "open-line-below" => Box::new(e::OpenLineBelow),
        "open-line-above" => Box::new(e::OpenLineAbove),
        "outdent" => Box::new(e::Outdent),
        "move-lines-up" => Box::new(e::MoveLinesUp),
        "move-lines-down" => Box::new(e::MoveLinesDown),
        "duplicate-lines-up" => Box::new(e::DuplicateLinesUp),
        "duplicate-lines-down" => Box::new(e::DuplicateLinesDown),
        "select-line" => Box::new(e::SelectLine),
        "collapse-selection" => Box::new(e::CollapseSelection),

        "save" => Box::new(w::Save),
        "save-as" => Box::new(w::SaveAs),
        "open-dialog" => Box::new(w::OpenDialog),
        "close-buffer" => Box::new(w::CloseBuffer),
        "quit" => Box::new(w::Quit),
        "toggle-wrap" => Box::new(w::ToggleWrap),

        "picker-next" => Box::new(p::SelectNext),
        "picker-previous" => Box::new(p::SelectPrev),
        "picker-page-down" => Box::new(p::PageNext),
        "picker-page-up" => Box::new(p::PagePrev),
        "picker-accept" => Box::new(p::Accept),
        "picker-accept-input" => Box::new(p::AcceptInput),
        "picker-cancel" => Box::new(p::Cancel),
        "picker-toggle-fuzzy" => Box::new(p::ToggleFuzzy),
        "picker-preview" => Box::new(p::Preview),

        _ => return None,
    };
    Some(a)
}

/// Every built-in name, for checking Scheme's declarations.
pub const NAMES: &[&str] = &[
    "move-left",
    "move-right",
    "move-up",
    "move-down",
    "select-left",
    "select-right",
    "select-up",
    "select-down",
    "move-word-left",
    "move-word-right",
    "select-word-left",
    "select-word-right",
    "move-line-start",
    "move-line-end",
    "select-line-start",
    "select-line-end",
    "move-doc-start",
    "move-doc-end",
    "select-doc-start",
    "select-doc-end",
    "page-up",
    "page-down",
    "select-page-up",
    "select-page-down",
    "select-all",
    "delete-backward",
    "delete-forward",
    "newline",
    "indent",
    "copy",
    "cut",
    "paste",
    "undo",
    "redo",
    "fill-paragraph",
    "delete-word-backward",
    "delete-word-forward",
    "delete-to-line-start",
    "delete-to-line-end",
    "delete-line",
    "open-line-below",
    "open-line-above",
    "outdent",
    "move-lines-up",
    "move-lines-down",
    "duplicate-lines-up",
    "duplicate-lines-down",
    "select-line",
    "collapse-selection",
    "save",
    "save-as",
    "open-dialog",
    "close-buffer",
    "quit",
    "toggle-wrap",
    "picker-next",
    "picker-previous",
    "picker-page-down",
    "picker-page-up",
    "picker-accept",
    "picker-accept-input",
    "picker-cancel",
    "picker-toggle-fuzzy",
    "picker-preview",
];

#[cfg(test)]
mod tests {
    #[test]
    fn every_name_has_an_action() {
        for n in super::NAMES {
            assert!(super::action(n).is_some(), "{n}");
        }
    }
}
