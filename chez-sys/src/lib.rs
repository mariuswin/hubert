//! Raw bindings to Chez Scheme's embedding interface.
//!
//! `scheme.h` is mostly macros, so `csrc/shim.c` wraps each one used here
//! in a function. Nothing else in Hubert links Chez directly; the safe
//! layer is `hubert-chez`. Every function here may only be called on the
//! thread that ran [`hs_init`] (Hubert's Scheme thread).

#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_int, c_uchar, c_uint, c_void};

/// A Scheme object. Only valid while no garbage collection can move it:
/// during a foreign call from Scheme, or when locked with [`hs_lock`].
pub type ptr = *mut c_void;
pub type iptr = isize;

/// The boot files, embedded so the binary needs no Chez files at run time.
pub static PETITE_BOOT: &[u8] = include_bytes!(concat!(env!("HUBERT_CHEZ_DIR"), "/petite.boot"));
pub static SCHEME_BOOT: &[u8] = include_bytes!(concat!(env!("HUBERT_CHEZ_DIR"), "/scheme.boot"));

unsafe extern "C" {
    pub fn hs_nil() -> ptr;
    pub fn hs_true() -> ptr;
    pub fn hs_false() -> ptr;
    pub fn hs_void() -> ptr;
    pub fn hs_eof() -> ptr;

    pub fn hs_fixnum(n: iptr) -> ptr;
    pub fn hs_fixnum_value(x: ptr) -> iptr;
    pub fn hs_integer(n: iptr) -> ptr;
    pub fn hs_integer_value(x: ptr) -> iptr;
    pub fn hs_flonum(d: f64) -> ptr;
    pub fn hs_flonum_value(x: ptr) -> f64;
    pub fn hs_char(c: c_uint) -> ptr;
    pub fn hs_char_value(x: ptr) -> c_uint;

    pub fn hs_is_fixnum(x: ptr) -> c_int;
    pub fn hs_is_integer(x: ptr) -> c_int;
    pub fn hs_is_flonum(x: ptr) -> c_int;
    pub fn hs_is_char(x: ptr) -> c_int;
    pub fn hs_is_null(x: ptr) -> c_int;
    pub fn hs_is_false(x: ptr) -> c_int;
    pub fn hs_is_true(x: ptr) -> c_int;
    pub fn hs_is_pair(x: ptr) -> c_int;
    pub fn hs_is_string(x: ptr) -> c_int;
    pub fn hs_is_symbol(x: ptr) -> c_int;
    pub fn hs_is_vector(x: ptr) -> c_int;
    pub fn hs_is_bytevector(x: ptr) -> c_int;
    pub fn hs_is_procedure(x: ptr) -> c_int;

    pub fn hs_cons(a: ptr, d: ptr) -> ptr;
    pub fn hs_car(x: ptr) -> ptr;
    pub fn hs_cdr(x: ptr) -> ptr;

    pub fn hs_make_vector(n: iptr, fill: ptr) -> ptr;
    pub fn hs_vector_length(x: ptr) -> iptr;
    pub fn hs_vector_ref(x: ptr, i: iptr) -> ptr;
    pub fn hs_vector_set(x: ptr, i: iptr, v: ptr);

    pub fn hs_make_bytevector(n: iptr) -> ptr;
    pub fn hs_bytevector_length(x: ptr) -> iptr;
    pub fn hs_bytevector_data(x: ptr) -> *mut c_uchar;

    pub fn hs_string_utf8(s: *const c_char, n: iptr) -> ptr;
    pub fn hs_string_length(x: ptr) -> iptr;
    pub fn hs_string_ref(x: ptr, i: iptr) -> c_uint;
    pub fn hs_symbol(s: *const c_char) -> ptr;
    pub fn hs_symbol_to_string(x: ptr) -> ptr;

    pub fn hs_top_level_value(sym: ptr) -> ptr;
    pub fn hs_set_top_level_value(sym: ptr, v: ptr);
    pub fn hs_lock(x: ptr);
    pub fn hs_unlock(x: ptr);
    pub fn hs_foreign_symbol(name: *const c_char, addr: *mut c_void);

    pub fn hs_call0(p: ptr) -> ptr;
    pub fn hs_call1(p: ptr, a: ptr) -> ptr;
    pub fn hs_call2(p: ptr, a: ptr, b: ptr) -> ptr;
    pub fn hs_call3(p: ptr, a: ptr, b: ptr, c: ptr) -> ptr;

    pub fn hs_init();
    pub fn hs_register_boot_bytes(name: *const c_char, data: *mut c_void, len: iptr);
    pub fn hs_build_heap();
    pub fn hs_deinit();
}
