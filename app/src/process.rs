//! Child processes that Scheme starts and talks to in lines (the agent's
//! harness). Each line the child writes to stdout reaches Scheme as the
//! event `(hook process-output ID LINE)`; when it ends,
//! `(hook process-exit ID CODE)` follows (CODE is #f after a signal).
//! Scheme writes to the child's stdin with `(process-send ID TEXT)`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use hubert_guile::Value;

struct Proc {
    stdin: Option<ChildStdin>,
    child: Arc<Mutex<Child>>,
}

#[derive(Default)]
pub struct Processes {
    procs: HashMap<i64, Proc>,
}

fn hook(name: &str, id: i64, arg: Value) -> Value {
    Value::List(vec![Value::sym("hook"), Value::sym(name), Value::Int(id), arg])
}

impl Processes {
    /// Starts `argv` under `id` (stopping an earlier process with that id).
    pub fn start(&mut self, id: i64, argv: &[String], events: mpsc::Sender<Value>) -> Result<(), String> {
        let (prog, rest) = argv.split_first().ok_or("no program given")?;
        self.stop(id);
        let mut child = Command::new(prog)
            .args(rest)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("{prog}: {e}"))?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let stdin = child.stdin.take();
        let child = Arc::new(Mutex::new(child));
        let waiter = child.clone();
        std::thread::Builder::new()
            .name(format!("process {id}"))
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if events.send(hook("process-output", id, Value::Str(line))).is_err() {
                        return;
                    }
                }
                // Poll, so `stop` never waits for the lock while the child
                // keeps running with its stdout closed.
                let code = loop {
                    match waiter.lock().unwrap().try_wait() {
                        Ok(Some(status)) => break status.code().map_or(Value::Bool(false), |c| Value::Int(c.into())),
                        Ok(None) => {}
                        Err(_) => break Value::Bool(false),
                    }
                    std::thread::sleep(Duration::from_millis(50));
                };
                let _ = events.send(hook("process-exit", id, code));
            })
            .map_err(|e| e.to_string())?;
        self.procs.insert(id, Proc { stdin, child });
        Ok(())
    }

    /// Writes `text` to the stdin of process `id`.
    pub fn send(&mut self, id: i64, text: &str) -> Result<(), String> {
        let p = self.procs.get_mut(&id).ok_or_else(|| format!("no process {id}"))?;
        let stdin = p.stdin.as_mut().ok_or("stdin is closed")?;
        stdin.write_all(text.as_bytes()).and_then(|_| stdin.flush()).map_err(|e| e.to_string())
    }

    /// Closes the stdin of process `id` and kills it.
    pub fn stop(&mut self, id: i64) {
        if let Some(mut p) = self.procs.remove(&id) {
            drop(p.stdin.take());
            let _ = p.child.lock().unwrap().kill();
        }
    }
}

impl Drop for Processes {
    fn drop(&mut self) {
        let ids: Vec<i64> = self.procs.keys().copied().collect();
        for id in ids {
            self.stop(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recv(rx: &mpsc::Receiver<Value>) -> Value {
        rx.recv_timeout(Duration::from_secs(5)).expect("no event")
    }

    #[test]
    fn lines_go_both_ways() {
        let (tx, rx) = mpsc::channel();
        let mut ps = Processes::default();
        ps.start(7, &["cat".into()], tx).unwrap();
        ps.send(7, "hello\nworld\n").unwrap();
        assert_eq!(recv(&rx), hook("process-output", 7, Value::str("hello")));
        assert_eq!(recv(&rx), hook("process-output", 7, Value::str("world")));
        ps.stop(7);
        assert!(matches!(recv(&rx), Value::List(l) if l[1] == Value::sym("process-exit")));
        assert!(ps.send(7, "x").is_err());
    }

    #[test]
    fn a_missing_program_is_an_error() {
        let (tx, _rx) = mpsc::channel();
        assert!(Processes::default().start(1, &["/no/such/program".into()], tx).is_err());
    }
}
