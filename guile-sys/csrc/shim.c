/* Functions over the macros of libguile.h, so Rust can call them.
   Everything here runs on the Scheme thread only. */
#include <gc/gc.h>
#include <libguile.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

SCM hs_nil(void) { return SCM_EOL; }
SCM hs_true(void) { return SCM_BOOL_T; }
SCM hs_false(void) { return SCM_BOOL_F; }
SCM hs_unspecified(void) { return SCM_UNSPECIFIED; }

SCM hs_integer(int64_t n) { return scm_from_int64(n); }
int64_t hs_integer_value(SCM x) { return scm_to_int64(x); }
SCM hs_flonum(double d) { return scm_from_double(d); }
double hs_real_value(SCM x) { return scm_to_double(x); }
SCM hs_char(uint32_t c) { return SCM_MAKE_CHAR(c); }
uint32_t hs_char_value(SCM x) { return SCM_CHAR(x); }

/* An exact integer that fits in 64 bits. */
int hs_is_integer(SCM x) { return scm_is_exact_integer(x) && scm_is_signed_integer(x, INT64_MIN, INT64_MAX); }
int hs_is_real(SCM x) { return scm_is_real(x); }
int hs_is_char(SCM x) { return SCM_CHARP(x); }
int hs_is_null(SCM x) { return scm_is_null(x); }
int hs_is_false(SCM x) { return scm_is_false(x); }
int hs_is_true(SCM x) { return scm_is_eq(x, SCM_BOOL_T); }
int hs_is_pair(SCM x) { return scm_is_pair(x); }
int hs_is_string(SCM x) { return scm_is_string(x); }
int hs_is_symbol(SCM x) { return scm_is_symbol(x); }
int hs_is_vector(SCM x) { return scm_is_vector(x); }
int hs_is_procedure(SCM x) { return scm_is_true(scm_procedure_p(x)); }
int hs_eq(SCM a, SCM b) { return scm_is_eq(a, b); }

SCM hs_cons(SCM a, SCM d) { return scm_cons(a, d); }
SCM hs_car(SCM x) { return SCM_CAR(x); }
SCM hs_cdr(SCM x) { return SCM_CDR(x); }

SCM hs_make_vector(size_t n, SCM fill) { return scm_c_make_vector(n, fill); }
size_t hs_vector_length(SCM x) { return scm_c_vector_length(x); }
SCM hs_vector_ref(SCM x, size_t i) { return scm_c_vector_ref(x, i); }
void hs_vector_set(SCM x, size_t i, SCM v) { scm_c_vector_set_x(x, i, v); }

SCM hs_bytevector(const uint8_t *data, size_t n) {
  SCM bv = scm_c_make_bytevector(n);
  memcpy(SCM_BYTEVECTOR_CONTENTS(bv), data, n);
  return bv;
}

SCM hs_string_utf8(const char *s, size_t n) { return scm_from_utf8_stringn(s, n); }
/* A malloc'ed UTF-8 copy of string X; free it with hs_free. */
char *hs_string_to_utf8(SCM x, size_t *n) { return scm_to_utf8_stringn(x, n); }
void hs_free(void *p) { free(p); }
SCM hs_symbol(const char *s, size_t n) { return scm_from_utf8_symboln(s, n); }
SCM hs_symbol_to_string(SCM x) { return scm_symbol_to_string(x); }

/* The value of top-level NAME in the current module, or #f if unbound. */
SCM hs_lookup(const char *name) {
  SCM var = scm_module_variable(scm_current_module(), scm_from_utf8_symbol(name));
  if (scm_is_false(var) || scm_is_false(scm_variable_bound_p(var))) return SCM_BOOL_F;
  return scm_variable_ref(var);
}
void hs_protect(SCM x) { scm_gc_protect_object(x); }

SCM hs_call1(SCM p, SCM a) { return scm_call_1(p, a); }
SCM hs_call2(SCM p, SCM a, SCM b) { return scm_call_2(p, a, b); }

void hs_define_gsubr(const char *name, int nargs, void *fn) {
  scm_c_define_gsubr(name, nargs, 0, 0, (scm_t_subr)fn);
}

/* Which libraries' static data the collector scans for roots: Hubert's own
   and Guile's (libguile, its extensions, libgc), not the others. Libraries
   such as Vulkan's drivers are loaded and unloaded by the UI thread, which
   the collector does not stop; scanning one while it is unmapped crashed
   Hubert when a collection ran during startup. No Scheme object lives in
   their data. */
static int hs_static_roots(const char *name, void *start, size_t size) {
  (void)start;
  (void)size;
  return name == NULL || name[0] == '\0' || strstr(name, "guile") != NULL ||
         strstr(name, "libgc") != NULL;
}

/* gc.h declares this only with GC_THREADS, which would also redirect
   pthread_create here. */
GC_API void GC_CALL GC_set_markers_count(unsigned);

void hs_init(void) {
  GC_register_has_static_roots_callback(hs_static_roots);
  /* libgc starts a marker thread per core. Hubert's heap is small: on 12
     cores, 12 markers saved 4% of a collection-heavy loop over 2. Two
     unless GC_MARKERS (or GC_NPROCS) says otherwise. */
  if (getenv("GC_MARKERS") == NULL && getenv("GC_NPROCS") == NULL)
    GC_set_markers_count(2);
  scm_init_guile();
}
SCM hs_eval_string(const char *src) { return scm_c_eval_string(src); }
