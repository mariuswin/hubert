/* Functions over the macros of scheme.h, so Rust can call them.
   Everything here runs on the Scheme thread only. */
#include "scheme.h"

ptr hs_nil(void) { return Snil; }
ptr hs_true(void) { return Strue; }
ptr hs_false(void) { return Sfalse; }
ptr hs_void(void) { return Svoid; }
ptr hs_eof(void) { return Seof_object; }

ptr hs_fixnum(iptr n) { return Sfixnum(n); }
iptr hs_fixnum_value(ptr x) { return Sfixnum_value(x); }
ptr hs_integer(iptr n) { return Sinteger64(n); }
iptr hs_integer_value(ptr x) { return Sinteger64_value(x); }
ptr hs_flonum(double d) { return Sflonum(d); }
double hs_flonum_value(ptr x) { return Sflonum_value(x); }
ptr hs_char(unsigned int c) { return Schar(c); }
unsigned int hs_char_value(ptr x) { return Schar_value(x); }

int hs_is_fixnum(ptr x) { return Sfixnump(x); }
int hs_is_integer(ptr x) { return Sfixnump(x) || Sbignump(x); }
int hs_is_flonum(ptr x) { return Sflonump(x); }
int hs_is_char(ptr x) { return Scharp(x); }
int hs_is_null(ptr x) { return Snullp(x); }
int hs_is_false(ptr x) { return x == Sfalse; }
int hs_is_true(ptr x) { return x == Strue; }
int hs_is_pair(ptr x) { return Spairp(x); }
int hs_is_string(ptr x) { return Sstringp(x); }
int hs_is_symbol(ptr x) { return Ssymbolp(x); }
int hs_is_vector(ptr x) { return Svectorp(x); }
int hs_is_bytevector(ptr x) { return Sbytevectorp(x); }
int hs_is_procedure(ptr x) { return Sprocedurep(x); }

ptr hs_cons(ptr a, ptr d) { return Scons(a, d); }
ptr hs_car(ptr x) { return Scar(x); }
ptr hs_cdr(ptr x) { return Scdr(x); }

ptr hs_make_vector(iptr n, ptr fill) { return Smake_vector(n, fill); }
iptr hs_vector_length(ptr x) { return Svector_length(x); }
ptr hs_vector_ref(ptr x, iptr i) { return Svector_ref(x, i); }
void hs_vector_set(ptr x, iptr i, ptr v) { Svector_set(x, i, v); }

ptr hs_make_bytevector(iptr n) { return Smake_bytevector(n, 0); }
iptr hs_bytevector_length(ptr x) { return Sbytevector_length(x); }
unsigned char *hs_bytevector_data(ptr x) { return Sbytevector_data(x); }

ptr hs_string_utf8(const char *s, iptr n) { return Sstring_utf8(s, n); }
iptr hs_string_length(ptr x) { return Sstring_length(x); }
unsigned int hs_string_ref(ptr x, iptr i) { return Sstring_ref(x, i); }
ptr hs_symbol(const char *s) { return Sstring_to_symbol(s); }
ptr hs_symbol_to_string(ptr x) { return Ssymbol_to_string(x); }

ptr hs_top_level_value(ptr sym) { return Stop_level_value(sym); }
void hs_set_top_level_value(ptr sym, ptr v) { Sset_top_level_value(sym, v); }
void hs_lock(ptr x) { Slock_object(x); }
void hs_unlock(ptr x) { Sunlock_object(x); }
void hs_foreign_symbol(const char *name, void *addr) { Sforeign_symbol(name, addr); }

ptr hs_call0(ptr p) { return Scall0(p); }
ptr hs_call1(ptr p, ptr a) { return Scall1(p, a); }
ptr hs_call2(ptr p, ptr a, ptr b) { return Scall2(p, a, b); }
ptr hs_call3(ptr p, ptr a, ptr b, ptr c) { return Scall3(p, a, b, c); }

void hs_init(void) { Sscheme_init(0); }
void hs_register_boot_bytes(const char *name, void *data, iptr len) {
  Sregister_boot_file_bytes(name, data, len);
}
void hs_build_heap(void) { Sbuild_heap(0, 0); }
void hs_deinit(void) { Sscheme_deinit(); }
