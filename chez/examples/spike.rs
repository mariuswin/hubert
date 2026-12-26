//! Milestone 3 spike: boot time, call costs across the boundary, and a
//! file-browser-like workload. `cargo run --release -p hubert-chez --example spike`

use hubert_chez::{Runtime, boolean, fixnum, string, vector};
use std::ffi::c_void;
use std::time::Instant;

extern "C" fn noop(a: isize) -> isize {
    a + 1
}

/// What a `list-dir` primitive would return: a vector of
/// #(name size mtime dir?) built in Rust.
extern "C" fn fake_list_dir(n: isize) -> hubert_chez::ptr {
    let items: Vec<_> = (0..n)
        .map(|i| {
            vector(&[string(&format!("file-{i}.txt")), fixnum(i * 37), fixnum(1_700_000_000 + i), boolean(i % 7 == 0)])
        })
        .collect();
    vector(&items)
}

fn main() {
    let t = Instant::now();
    let rt = Runtime::init();
    println!("boot: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);

    rt.register("spike_noop", noop as *const c_void);
    rt.register("spike_list_dir", fake_list_dir as *const c_void);
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/spike");
    let t = Instant::now();
    rt.eval(&std::fs::read_to_string(format!("{dir}/prelude-chez.scm")).unwrap()).unwrap();
    rt.eval(
        r#"(define noop (foreign-procedure "spike_noop" (iptr) iptr))
           (define list-dir (foreign-procedure "spike_list_dir" (iptr) scheme-object))
           (define (id x) x)"#,
    )
    .unwrap();
    println!("define 2 foreign procedures: {:.2} ms", t.elapsed().as_secs_f64() * 1e3);

    // Scheme -> Rust.
    rt.eval(
        r#"(let ((t0 (now-ms)))
             (do ((i 0 (+ i 1))) ((= i 1000000)) (noop i))
             (display "Scheme->Rust call: ")
             (display (/ (round (* (- (now-ms) t0) 1000)) 1000.0))
             (display " ns") (newline))"#,
    )
    .unwrap();

    // Rust -> Scheme, through the guarded call.
    let f = rt.procedure("id").unwrap();
    let t = Instant::now();
    for i in 0..1_000_000 {
        unsafe { rt.call_raw(f, fixnum(i)) };
    }
    println!("Rust->Scheme guarded call: {:.0} ns", t.elapsed().as_secs_f64() * 1e9 / 1e6);

    rt.eval(
        r#"(let ((t0 (now-ms)))
             (do ((i 0 (+ i 1))) ((= i 20)) (list-dir 10000))
             (display "list-dir 10k entries Rust->Scheme: ")
             (display (/ (round (* (/ (- (now-ms) t0) 20) 1000)) 1000.0))
             (display " ms") (newline))"#,
    )
    .unwrap();

    let t = Instant::now();
    let src = std::fs::read_to_string(format!("{dir}/workload.scm")).unwrap();
    rt.eval(&src).unwrap();
    println!("workload incl. compile: {:.0} ms total", t.elapsed().as_secs_f64() * 1e3);
}
