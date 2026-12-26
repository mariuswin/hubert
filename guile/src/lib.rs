//! The Rust–Scheme boundary over Guile 3.
//!
//! [`Runtime::init`] starts Guile on the calling thread, which from then on
//! is the only thread allowed to touch Scheme. Scheme calls Rust through
//! procedures defined with [`Runtime::register`]; Rust calls Scheme only
//! through [`Runtime::eval`], [`Runtime::load`], [`Runtime::load_compiled`]
//! and [`Runtime::call_raw`], which run inside a handler so no Scheme
//! exception escapes into Rust frames.

use hubert_guile_sys as sys;
use std::ffi::{CString, c_void};

mod value;

pub use sys::ptr;
pub use value::Value;

/// The embedded Guile runtime. Not `Send`: it belongs to the thread that
/// created it.
pub struct Runtime {
    safe_eval: ptr,
    safe_call: ptr,
    load: ptr,
    load_compiled: ptr,
    _not_send: std::marker::PhantomData<*mut ()>,
}

/// Defined right after start-up, in the `(guile-user)` module where all of
/// Hubert's Scheme lives. Every Rust-to-Scheme call goes through one of
/// these, so errors come back as `(error . message)`.
const BOOTSTRAP: &str = r#"
(begin
  (define (hubert-condition->string c)
    (string-trim-right
      (call-with-output-string
        (lambda (p)
          (if (exception? c)
              (print-exception p #f (exception-kind c) (exception-args c))
              (write c p))))))
  (define (hubert-guard thunk)
    (with-exception-handler
      (lambda (c) (cons 'error (hubert-condition->string c)))
      (lambda () (cons 'ok (thunk)))
      #:unwind? #t))
  (define (hubert-safe-eval src)
    (hubert-guard
      (lambda ()
        (let ((port (open-input-string src)))
          (let loop ((v *unspecified*))
            (let ((form (read port)))
              (if (eof-object? form) v (loop (primitive-eval form)))))))))
  (define (hubert-safe-call f arg) (hubert-guard (lambda () (f arg))))
  (define (hubert-load path) (hubert-guard (lambda () (primitive-load path))))
  (define (hubert-load-compiled bv)
    (hubert-guard (lambda () (((@ (system vm loader) load-thunk-from-memory) bv))))))
"#;

impl Runtime {
    /// Starts Guile on the current thread. Call once per process.
    pub fn init() -> Runtime {
        unsafe {
            sys::hs_init();
            let src = CString::new(BOOTSTRAP).unwrap();
            sys::hs_eval_string(src.as_ptr());
            let get = |name: &str| {
                let f = lookup(name).expect("bootstrap procedure missing");
                // Rust keeps these where the collector does not look.
                sys::hs_protect(f);
                f
            };
            Runtime {
                safe_eval: get("hubert-safe-eval"),
                safe_call: get("hubert-safe-call"),
                load: get("hubert-load"),
                load_compiled: get("hubert-load-compiled"),
                _not_send: std::marker::PhantomData,
            }
        }
    }

    /// Defines Scheme procedure `name`, taking `nargs` arguments, as Rust
    /// function `f`.
    ///
    /// # Safety
    /// `f` must be an `extern "C" fn(ptr, ...) -> ptr` with `nargs`
    /// arguments that does not unwind.
    pub unsafe fn register(&self, name: &str, nargs: i32, f: *const c_void) {
        let name = CString::new(name).unwrap();
        unsafe { sys::hs_define_gsubr(name.as_ptr(), nargs, f) }
    }

    /// Reads and evaluates every form in `src`; returns the last value
    /// written as a string, or the error message.
    pub fn eval(&self, src: &str) -> Result<String, String> {
        unsafe { unwrap_result(sys::hs_call1(self.safe_eval, string(src))) }
    }

    /// Like [`Runtime::eval`] but returns the last value as data.
    pub fn eval_value(&self, src: &str) -> Result<Value, String> {
        unsafe {
            let r = sys::hs_call1(self.safe_eval, string(src));
            let v = sys::hs_cdr(r);
            if is_ok(r) { Ok(Value::from_scheme(v)) } else { Err(to_string(v).unwrap_or_default()) }
        }
    }

    /// Loads a source file with `primitive-load`: evaluated form by form,
    /// not compiled. (Guile's auto-compilation cache is not invalidated
    /// when macros the file uses change, so it is not used.)
    pub fn load(&self, path: &str) -> Result<(), String> {
        unsafe { unwrap_result(sys::hs_call1(self.load, string(path))).map(|_| ()) }
    }

    /// Runs compiled code: the bytes of a `.go` file from `guild compile`.
    pub fn load_compiled(&self, go: &[u8]) -> Result<(), String> {
        unsafe {
            unwrap_result(sys::hs_call1(self.load_compiled, sys::hs_bytevector(go.as_ptr(), go.len()))).map(|_| ())
        }
    }

    /// Calls Scheme procedure `f` with one argument, guarded. The result is
    /// returned raw (`(ok . v)` or `(error . msg)`).
    ///
    /// # Safety
    /// `f` must be a live, protected Scheme procedure.
    pub unsafe fn call_raw(&self, f: ptr, arg: ptr) -> ptr {
        unsafe { sys::hs_call2(self.safe_call, f, arg) }
    }

    /// Looks up a top-level procedure and protects it so Rust may keep it.
    pub fn procedure(&self, name: &str) -> Option<ptr> {
        let f = lookup(name)?;
        unsafe {
            if sys::hs_is_procedure(f) == 0 {
                return None;
            }
            sys::hs_protect(f);
        }
        Some(f)
    }
}

/// The value of a top-level variable in the current module.
fn lookup(name: &str) -> Option<ptr> {
    let name = CString::new(name).unwrap();
    let v = unsafe { sys::hs_lookup(name.as_ptr()) };
    if unsafe { sys::hs_is_false(v) } != 0 { None } else { Some(v) }
}

/// An interned symbol.
pub fn sym(name: &str) -> ptr {
    unsafe { sys::hs_symbol(name.as_ptr() as *const _, name.len()) }
}

/// A fresh Scheme string from UTF-8.
pub fn string(s: &str) -> ptr {
    unsafe { sys::hs_string_utf8(s.as_ptr() as *const _, s.len()) }
}

pub fn integer(n: i64) -> ptr {
    unsafe { sys::hs_integer(n) }
}

pub fn boolean(b: bool) -> ptr {
    unsafe { if b { sys::hs_true() } else { sys::hs_false() } }
}

pub fn nil() -> ptr {
    unsafe { sys::hs_nil() }
}

/// The unspecified value, for procedures that return nothing.
pub fn unspecified() -> ptr {
    unsafe { sys::hs_unspecified() }
}

/// Copies a Scheme string to Rust. `None` if `x` is not a string.
///
/// # Safety
/// As for [`Value::from_scheme`].
pub unsafe fn to_string(x: ptr) -> Option<String> {
    unsafe {
        if sys::hs_is_string(x) == 0 {
            return None;
        }
        let mut n = 0;
        let p = sys::hs_string_to_utf8(x, &mut n);
        let s = String::from_utf8_lossy(std::slice::from_raw_parts(p as *const u8, n)).into_owned();
        sys::hs_free(p as *mut c_void);
        Some(s)
    }
}

/// Writes any Scheme value with `write`, for messages and tests.
///
/// # Safety
/// As for [`Value::from_scheme`].
pub unsafe fn write_to_string(x: ptr) -> String {
    if let Some(s) = unsafe { to_string(x) } {
        return s;
    }
    let f = lookup("hubert-condition->string").expect("bootstrap procedure missing");
    unsafe { to_string(sys::hs_call1(f, x)).unwrap_or_default() }
}

unsafe fn is_ok(r: ptr) -> bool {
    unsafe { sys::hs_eq(sys::hs_car(r), sym("ok")) != 0 }
}

unsafe fn unwrap_result(r: ptr) -> Result<String, String> {
    unsafe {
        let v = sys::hs_cdr(r);
        if is_ok(r) { Ok(write_to_string(v)) } else { Err(to_string(v).unwrap_or_default()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn add(a: ptr, b: ptr) -> ptr {
        let n = |x| unsafe { Value::from_scheme(x) }.as_int().unwrap_or(0);
        Value::Int(n(a) + n(b)).to_scheme()
    }

    #[test]
    fn starts_evaluates_and_calls_rust() {
        let rt = Runtime::init();
        assert_eq!(rt.eval("(+ 1 2)").unwrap(), "3");
        assert_eq!(rt.eval("\"héllo\"").unwrap(), "héllo");
        assert!(rt.eval("(car '())").unwrap_err().contains("car"));
        unsafe { rt.register("test-add", 2, add as *const c_void) };
        assert_eq!(rt.eval("(test-add 40 2)").unwrap(), "42");
        // Still usable after an error.
        assert!(rt.eval("(test-add 1)").is_err());
        assert_eq!(rt.eval("(test-add 1 1)").unwrap(), "2");

        // Values round-trip.
        let v = Value::List(vec![
            Value::sym("prompt"),
            Value::Dotted(vec![Value::sym("mode")], Box::new(Value::sym("fuzzy"))),
            Value::Vector(vec![Value::Int(1 << 40), Value::Float(1.5), Value::Char('é'), Value::Bool(false)]),
            Value::str("ünï"),
            Value::Nil,
        ]);
        assert_eq!(unsafe { Value::from_scheme(v.to_scheme()) }, v);
        assert_eq!(rt.eval_value("(/ 1 2)").unwrap(), Value::Float(0.5));
        let alist = rt.eval_value("'((prompt . \"File\") (sources (walk \"/tmp\" files)) (n . 3))").unwrap();
        assert_eq!(alist.get_str("prompt").as_deref(), Some("File"));
        assert_eq!(alist.get_int("n"), Some(3));
        assert_eq!(alist.get("sources").unwrap().items().len(), 3);
        assert_eq!(alist.get_list("sources").unwrap().len(), 1);

        // Procedures kept by Rust and called guarded.
        rt.eval("(define (twice x) (* 2 x))").unwrap();
        let f = rt.procedure("twice").unwrap();
        let r = unsafe { Value::from_scheme(rt.call_raw(f, integer(21))) };
        assert_eq!(r, Value::Dotted(vec![Value::sym("ok")], Box::new(Value::Int(42))));
        assert!(rt.procedure("no-such-thing").is_none());
    }
}
