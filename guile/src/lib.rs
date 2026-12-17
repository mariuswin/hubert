//! The Rust–Guile boundary (milestone 3).
//!
//! A thin safe layer over `hubert-guile-sys`: the Guile thread, the event
//! queue (Rust to Guile), primitives registered with `scm_c_define_gsubr`
//! (Guile to Rust), opaque integer handles for buffers, views and objects,
//! and panic catching at every exported function. Empty in milestone 1,
//! where commands and keymaps are hard-coded in `hubert-render`.
