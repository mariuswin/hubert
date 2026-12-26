//! Raw bindings to the C shim over libguile (csrc/shim.c). The safe layer
//! is `hubert-guile`. Every function here may only be called on the thread
//! that called [`hs_init`].

#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_int, c_void};

/// A Scheme object (`SCM`). Guile's collector scans the Scheme thread's
/// stack and registers, so values held there stay alive; values kept
/// anywhere else (the heap, other threads) must be protected.
pub type ptr = *mut c_void;

unsafe extern "C" {
    pub fn hs_nil() -> ptr;
    pub fn hs_true() -> ptr;
    pub fn hs_false() -> ptr;
    pub fn hs_unspecified() -> ptr;

    pub fn hs_integer(n: i64) -> ptr;
    pub fn hs_integer_value(x: ptr) -> i64;
    pub fn hs_flonum(d: f64) -> ptr;
    pub fn hs_real_value(x: ptr) -> f64;
    pub fn hs_char(c: u32) -> ptr;
    pub fn hs_char_value(x: ptr) -> u32;

    pub fn hs_is_integer(x: ptr) -> c_int;
    pub fn hs_is_real(x: ptr) -> c_int;
    pub fn hs_is_char(x: ptr) -> c_int;
    pub fn hs_is_null(x: ptr) -> c_int;
    pub fn hs_is_false(x: ptr) -> c_int;
    pub fn hs_is_true(x: ptr) -> c_int;
    pub fn hs_is_pair(x: ptr) -> c_int;
    pub fn hs_is_string(x: ptr) -> c_int;
    pub fn hs_is_symbol(x: ptr) -> c_int;
    pub fn hs_is_vector(x: ptr) -> c_int;
    pub fn hs_is_procedure(x: ptr) -> c_int;
    pub fn hs_eq(a: ptr, b: ptr) -> c_int;

    pub fn hs_cons(a: ptr, d: ptr) -> ptr;
    pub fn hs_car(x: ptr) -> ptr;
    pub fn hs_cdr(x: ptr) -> ptr;

    pub fn hs_make_vector(n: usize, fill: ptr) -> ptr;
    pub fn hs_vector_length(x: ptr) -> usize;
    pub fn hs_vector_ref(x: ptr, i: usize) -> ptr;
    pub fn hs_vector_set(x: ptr, i: usize, v: ptr);

    pub fn hs_bytevector(data: *const u8, n: usize) -> ptr;

    pub fn hs_string_utf8(s: *const c_char, n: usize) -> ptr;
    pub fn hs_string_to_utf8(x: ptr, n: *mut usize) -> *mut c_char;
    pub fn hs_free(p: *mut c_void);
    pub fn hs_symbol(s: *const c_char, n: usize) -> ptr;
    pub fn hs_symbol_to_string(x: ptr) -> ptr;

    pub fn hs_lookup(name: *const c_char) -> ptr;
    pub fn hs_protect(x: ptr);

    pub fn hs_call1(p: ptr, a: ptr) -> ptr;
    pub fn hs_call2(p: ptr, a: ptr, b: ptr) -> ptr;

    pub fn hs_define_gsubr(name: *const c_char, nargs: c_int, f: *const c_void);

    pub fn hs_init();
    pub fn hs_eval_string(src: *const c_char) -> ptr;
}
