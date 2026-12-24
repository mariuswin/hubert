//! Hubert layout engine and GPUI editor element.
//!
//! - [`layout`]: proportional line layout, pixel tab stops, pixel soft wrap,
//!   hit-testing by x. Generic over a [`layout::TextShaper`].
//! - [`height_index`]: sum tree of line heights (y <-> line).
//! - [`view`]: scroll anchor, shaped-line cache, viewport-only layout,
//!   autoscroll and vertical motion with a goal x.
//! - [`gpui_shaper`] and [`element`]: the GPUI adapter and the custom
//!   editor element that paints the visible lines.

pub mod editor;
pub mod element;
pub mod gpui_shaper;
pub mod height_index;
pub mod layout;
pub mod theme;
pub mod view;
