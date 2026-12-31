//! Hubert text core.
//!
//! Buffers are ropes with one selection set and an undo history, all from
//! helix-core. Every command is a mode-agnostic primitive (move, extend,
//! insert, delete, replace) that acts on every range of the selection.
//!
//! Nothing here knows about pixels: vertical motion by x-position lives in
//! the layout engine (`hubert-render`), which hands the core finished
//! character positions through [`Buffer::set_heads`].

mod buffer;
pub mod fill;
pub mod io;
pub mod style;
pub mod syntax;
pub mod table;
pub mod terminal;

pub use buffer::{
    Buffer, EditKind, LineEdit, Mark, Proposal, Severity, Snapshot, TextEdit, line_end as buffer_line_end,
};
pub use helix_core;
pub use helix_core::{Range, Rope, RopeSlice, Selection};
