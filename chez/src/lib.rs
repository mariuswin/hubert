//! The Rust–Scheme boundary over Chez Scheme.
//!
//! [`Runtime::init`] boots Chez from the boot files embedded in
//! `hubert-chez-sys` on the calling thread, which from then on is the only
//! thread allowed to touch Scheme. Scheme calls Rust through
//! `foreign-procedure` on symbols registered with [`Runtime::register`];
//! Rust calls Scheme only through [`Runtime::eval`] and [`Runtime::call_raw`],
//! which run inside a guard so no Scheme exception escapes into C.

use hubert_chez_sys as sys;
use std::ffi::{CString, c_void};

mod value;

pub use sys::ptr;
pub use value::Value;

/// The embedded Chez runtime. Not `Send`: it belongs to the thread that
/// created it.
pub struct Runtime {
    safe_eval: ptr,
    safe_call: ptr,
    _not_send: std::marker::PhantomData<*mut ()>,
}

/// Defined right after boot. Every Rust-to-Scheme call goes through one of
/// these, so errors come back as `(error . message)` instead of reaching
/// Chez's reset handler.
const BOOTSTRAP: &str = r#"
(begin
  (define (hubert-condition->string c)
    (call-with-string-output-port
      (lambda (p)
        (if (condition? c) (display-condition c p) (write c p)))))
  (define (hubert-safe-eval src)
    (call/cc
      (lambda (k)
        (with-exception-handler
          (lambda (c) (k (cons 'error (hubert-condition->string c))))
          (lambda ()
            (let ((port (open-string-input-port src)))
              (let loop ((v (void)))
                (let ((form (read port)))
                  (if (eof-object? form)
                      (cons 'ok v)
                      (loop (eval form)))))))))))
  (define (hubert-safe-call f arg)
    (call/cc
      (lambda (k)
        (with-exception-handler
          (lambda (c) (k (cons 'error (hubert-condition->string c))))
          (lambda () (cons 'ok (f arg))))))))
"#;

impl Runtime {
    /// Boots Chez on the current thread. Call once per process.
    pub fn init() -> Runtime {
        unsafe {
            sys::hs_init();
            for (name, bytes) in [("petite", sys::PETITE_BOOT), ("scheme", sys::SCHEME_BOOT)] {
                let name = CString::new(name).unwrap();
                // Chez reads the bytes during Sbuild_heap and keeps no reference.
                sys::hs_register_boot_bytes(name.as_ptr(), bytes.as_ptr() as *mut c_void, bytes.len() as isize);
            }
            sys::hs_build_heap();
            let eval = sys::hs_top_level_value(sym("eval"));
            let read = sys::hs_top_level_value(sym("read"));
            let open = sys::hs_top_level_value(sym("open-string-input-port"));
            let src = string(BOOTSTRAP);
            let port = sys::hs_call1(open, src);
            sys::hs_call1(eval, sys::hs_call1(read, port));
            let safe_eval = sys::hs_top_level_value(sym("hubert-safe-eval"));
            let safe_call = sys::hs_top_level_value(sym("hubert-safe-call"));
            // Procedures can move during collection; locked objects do not.
            sys::hs_lock(safe_eval);
            sys::hs_lock(safe_call);
            Runtime { safe_eval, safe_call, _not_send: std::marker::PhantomData }
        }
    }

    /// Makes a Rust `extern "C"` function available to
    /// `(foreign-procedure "name" (...) ...)`.
    pub fn register(&self, name: &str, addr: *const c_void) {
        let name = CString::new(name).unwrap();
        unsafe { sys::hs_foreign_symbol(name.as_ptr(), addr as *mut c_void) }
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
            if sys::hs_car(r) == sym("ok") { Ok(Value::from_scheme(v)) } else { Err(to_string(v).unwrap_or_default()) }
        }
    }

    /// Calls Scheme procedure `f` with one argument, guarded. `f` must be a
    /// locked procedure; the result is returned raw (`(ok . v)` or
    /// `(error . msg)`), valid until Scheme runs again.
    ///
    /// # Safety
    /// `f` must be a live, locked Scheme procedure.
    pub unsafe fn call_raw(&self, f: ptr, arg: ptr) -> ptr {
        unsafe { sys::hs_call2(self.safe_call, f, arg) }
    }

    /// Looks up a top-level procedure and locks it so Rust may keep it.
    pub fn procedure(&self, name: &str) -> Option<ptr> {
        unsafe {
            let f = sys::hs_top_level_value(sym(name));
            if sys::hs_is_procedure(f) == 0 {
                return None;
            }
            sys::hs_lock(f);
            Some(f)
        }
    }
}

/// An interned symbol.
pub fn sym(name: &str) -> ptr {
    let name = CString::new(name).unwrap();
    unsafe { sys::hs_symbol(name.as_ptr()) }
}

/// A fresh Scheme string from UTF-8.
pub fn string(s: &str) -> ptr {
    unsafe { sys::hs_string_utf8(s.as_ptr() as *const _, s.len() as isize) }
}

pub fn fixnum(n: isize) -> ptr {
    unsafe { sys::hs_fixnum(n) }
}

pub fn boolean(b: bool) -> ptr {
    unsafe { if b { sys::hs_true() } else { sys::hs_false() } }
}

pub fn nil() -> ptr {
    unsafe { sys::hs_nil() }
}

/// Builds a vector from `items`. Safe to use inside a foreign call: Chez
/// does not collect while C code runs.
pub fn vector(items: &[ptr]) -> ptr {
    unsafe {
        let v = sys::hs_make_vector(items.len() as isize, sys::hs_false());
        for (i, &x) in items.iter().enumerate() {
            sys::hs_vector_set(v, i as isize, x);
        }
        v
    }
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
        let n = sys::hs_string_length(x);
        let mut s = String::with_capacity(n as usize);
        for i in 0..n {
            s.push(char::from_u32(sys::hs_string_ref(x, i)).unwrap_or('\u{fffd}'));
        }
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
    unsafe {
        let f = sys::hs_top_level_value(sym("hubert-condition->string"));
        to_string(sys::hs_call1(f, x)).unwrap_or_default()
    }
}

unsafe fn unwrap_result(r: ptr) -> Result<String, String> {
    unsafe {
        let tag = sys::hs_car(r);
        let v = sys::hs_cdr(r);
        if tag == sym("ok") { Ok(write_to_string(v)) } else { Err(to_string(v).unwrap_or_default()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn add(a: isize, b: isize) -> isize {
        a + b
    }

    #[test]
    fn boots_evaluates_and_calls_rust() {
        let rt = Runtime::init();
        assert_eq!(rt.eval("(+ 1 2)").unwrap(), "3");
        assert_eq!(rt.eval("\"héllo\"").unwrap(), "héllo");
        assert!(rt.eval("(car '())").unwrap_err().contains("car"));
        rt.register("test_add", add as *const c_void);
        rt.eval("(define add (foreign-procedure \"test_add\" (iptr iptr) iptr))").unwrap();
        assert_eq!(rt.eval("(add 40 2)").unwrap(), "42");
        // Still usable after an error.
        assert_eq!(rt.eval("(add 1 1)").unwrap(), "2");

        // Values round-trip.
        let v = Value::List(vec![
            Value::sym("prompt"),
            Value::Dotted(vec![Value::sym("mode")], Box::new(Value::sym("fuzzy"))),
            Value::Vector(vec![Value::Int(1 << 40), Value::Float(1.5), Value::Char('é'), Value::Bool(false)]),
            Value::str("ünï"),
            Value::Nil,
        ]);
        assert_eq!(unsafe { Value::from_scheme(v.to_scheme()) }, v);
        rt.eval("(define (echo x) x)").unwrap();
        let alist = rt.eval_value("'((prompt . \"File\") (sources (walk \"/tmp\" files)) (n . 3))").unwrap();
        assert_eq!(alist.get_str("prompt").as_deref(), Some("File"));
        assert_eq!(alist.get_int("n"), Some(3));
        assert_eq!(alist.get("sources").unwrap().items().len(), 3);
        assert_eq!(alist.get_list("sources").unwrap().len(), 1);
    }
}
