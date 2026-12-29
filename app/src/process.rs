//! Child processes that Scheme starts and talks to in lines (the agent's
//! harness). Each line the child writes to stdout reaches Scheme as the
//! event `(hook process-output ID LINE)`; when it ends,
//! `(hook process-exit ID CODE)` follows (CODE is #f after a signal).
//! Scheme writes to the child's stdin with `(process-send ID TEXT)`.
//!
//! A JSON process (a language server) talks in JSON-RPC messages with
//! `Content-Length` headers instead: each message it writes reaches Scheme
//! as data (see `json.rs`) in the same event, and `send_json` frames what
//! Scheme sends.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hubert_guile::Value;

struct Proc {
    json: bool,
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
    /// `events` passes an event on to Scheme; false once Scheme is gone.
    pub fn start(
        &mut self,
        id: i64,
        argv: &[String],
        json: bool,
        events: impl Fn(Value) -> bool + Send + 'static,
    ) -> Result<(), String> {
        let (prog, rest) = argv.split_first().ok_or("no program given")?;
        self.stop(id);
        let mut child = Command::new(prog)
            .args(rest)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            // Its own process group, so `stop` ends what it started too
            // (a shell's commands), which would hold stdout open.
            .process_group(0)
            .spawn()
            .map_err(|e| format!("{prog}: {e}"))?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let stdin = child.stdin.take();
        let child = Arc::new(Mutex::new(child));
        let waiter = child.clone();
        std::thread::Builder::new()
            .name(format!("process {id}"))
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                if json {
                    while let Some(message) = read_message(&mut reader) {
                        if !events(hook("process-output", id, message)) {
                            return;
                        }
                    }
                } else {
                    for line in reader.lines() {
                        let Ok(line) = line else { break };
                        if !events(hook("process-output", id, Value::Str(line))) {
                            return;
                        }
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
                events(hook("process-exit", id, code));
            })
            .map_err(|e| e.to_string())?;
        self.procs.insert(id, Proc { json, stdin, child });
        Ok(())
    }

    /// Writes `text` to the stdin of process `id`.
    pub fn send(&mut self, id: i64, text: &str) -> Result<(), String> {
        let p = self.procs.get_mut(&id).ok_or_else(|| format!("no process {id}"))?;
        let stdin = p.stdin.as_mut().ok_or("stdin is closed")?;
        stdin.write_all(text.as_bytes()).and_then(|_| stdin.flush()).map_err(|e| e.to_string())
    }

    /// Writes `message` to the JSON process `id` as one framed JSON-RPC
    /// message.
    pub fn send_json(&mut self, id: i64, message: &Value) -> Result<(), String> {
        let p = self.procs.get_mut(&id).ok_or_else(|| format!("no process {id}"))?;
        if !p.json {
            return Err("not a JSON process".into());
        }
        let stdin = p.stdin.as_mut().ok_or("stdin is closed")?;
        let body = crate::json::from_value(message).to_string();
        write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len())
            .and_then(|_| stdin.flush())
            .map_err(|e| e.to_string())
    }

    /// Closes the stdin of process `id` and kills it with its process
    /// group.
    pub fn stop(&mut self, id: i64) {
        if let Some(mut p) = self.procs.remove(&id) {
            drop(p.stdin.take());
            let mut child = p.child.lock().unwrap();
            if let Ok(pid) = i32::try_from(child.id()) {
                // SAFETY: kill(2) with the group our own child leads.
                unsafe { libc::kill(-pid, libc::SIGKILL) };
            }
            let _ = child.kill();
        }
    }
}

/// One `Content-Length` framed message as Scheme data; None at the end.
/// A body that is not JSON comes as a string.
fn read_message(r: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            length = v.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length?];
    r.read_exact(&mut body).ok()?;
    Some(match serde_json::from_slice(&body) {
        Ok(j) => crate::json::to_value(&j),
        Err(_) => Value::Str(String::from_utf8_lossy(&body).into_owned()),
    })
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
    use std::sync::mpsc;

    fn recv(rx: &mpsc::Receiver<Value>) -> Value {
        rx.recv_timeout(Duration::from_secs(5)).expect("no event")
    }

    #[test]
    fn lines_go_both_ways() {
        let (tx, rx) = mpsc::channel();
        let mut ps = Processes::default();
        ps.start(7, &["cat".into()], false, move |v| tx.send(v).is_ok()).unwrap();
        ps.send(7, "hello\nworld\n").unwrap();
        assert_eq!(recv(&rx), hook("process-output", 7, Value::str("hello")));
        assert_eq!(recv(&rx), hook("process-output", 7, Value::str("world")));
        ps.stop(7);
        assert!(matches!(recv(&rx), Value::List(l) if l[1] == Value::sym("process-exit")));
        assert!(ps.send(7, "x").is_err());
    }

    #[test]
    fn stop_ends_what_a_shell_started() {
        // sleep keeps the shell's stdout open; the exit event comes only
        // once it is gone too.
        let (tx, rx) = mpsc::channel();
        let mut ps = Processes::default();
        ps.start(8, &["sh".into(), "-c".into(), "sleep 30; echo late".into()], false, move |v| tx.send(v).is_ok())
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        ps.stop(8);
        assert!(matches!(recv(&rx), Value::List(l) if l[1] == Value::sym("process-exit")));
    }

    #[test]
    fn json_messages_are_framed_both_ways() {
        // cat echoes the framed message back.
        let (tx, rx) = mpsc::channel();
        let mut ps = Processes::default();
        ps.start(9, &["cat".into()], true, move |v| tx.send(v).is_ok()).unwrap();
        let msg = Value::List(vec![
            Value::Dotted(vec![Value::sym("id")], Box::new(Value::Int(1))),
            Value::Dotted(vec![Value::sym("method")], Box::new(Value::str("über"))),
        ]);
        ps.send_json(9, &msg).unwrap();
        assert_eq!(recv(&rx), hook("process-output", 9, msg));
        assert!(ps.send(9, "x").is_ok() && ps.send_json(7, &Value::Nil).is_err());
        ps.stop(9);
    }

    #[test]
    fn a_missing_program_is_an_error() {
        assert!(Processes::default().start(1, &["/no/such/program".into()], false, |_| true).is_err());
    }
}
