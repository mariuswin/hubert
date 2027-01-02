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
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use hubert_guile::Value;

struct Proc {
    json: bool,
    stdin: Option<Input>,
    write_timeout: Duration,
    // Clear under the lock when reaped: a late stop must not signal a reused pid.
    child: Arc<Mutex<Option<Child>>>,
}

// Start a writer only for children we actually send to. One FIFO for both
// protocols, with a byte budget including the frame currently being written.
const INPUT_BYTES: usize = 8 << 20;
const INPUT_SLOTS: usize = 64;

enum Input {
    Idle(ChildStdin),
    Active(mpsc::SyncSender<(usize, Frame)>, Arc<AtomicUsize>),
}

enum Frame {
    Text(String),
    Json(Value),
}

// Charge for the queued tree before cloning it. Only the writer converts
// it to JSON, including escaping, computing Content-Length and framing.
fn json_cost(value: &Value) -> usize {
    let extra = match value {
        Value::Str(s) | Value::Sym(s) => s.len(),
        Value::List(items) | Value::Vector(items) => items.iter().map(json_cost).sum(),
        Value::Dotted(items, tail) => items.iter().map(json_cost).sum::<usize>() + json_cost(tail),
        _ => 0,
    };
    size_of::<Value>() + extra
}

impl Proc {
    fn enqueue(&mut self, cost: usize, frame: impl FnOnce() -> Frame) -> Result<(), String> {
        if cost > INPUT_BYTES {
            return Err("stdin frame exceeds 8 MiB".into());
        }
        if self.child.lock().unwrap().is_none() {
            return Err("stdin is closed".into());
        }
        if matches!(self.stdin, Some(Input::Idle(_))) {
            let Some(Input::Idle(pipe)) = self.stdin.take() else { unreachable!() };
            let (tx, rx) = mpsc::sync_channel(INPUT_SLOTS);
            let pending = Arc::new(AtomicUsize::new(0));
            let budget = pending.clone();
            let child = self.child.clone();
            let timeout = self.write_timeout;
            std::thread::Builder::new()
                .name("process stdin".into())
                .spawn(move || {
                    write_input(pipe, rx, budget, child.clone(), timeout);
                    // A broken stdin cannot deliver the queued requests.
                    // End this protocol session so callers get an exit hook.
                    if let Some(process) = child.lock().unwrap().as_mut() {
                        kill_group(process);
                    }
                })
                .map_err(|e| e.to_string())?;
            self.stdin = Some(Input::Active(tx, pending));
        }
        let Some(Input::Active(tx, pending)) = &self.stdin else { return Err("stdin is closed".into()) };
        if Arc::strong_count(pending) == 1 {
            return Err("stdin is closed".into());
        }
        // Only this thread adds bytes; the writer can only free space.
        if pending.load(Ordering::Relaxed) + cost > INPUT_BYTES {
            return Err("stdin queue full".into());
        }
        pending.fetch_add(cost, Ordering::Relaxed);
        tx.try_send((cost, frame())).map_err(|e| {
            pending.fetch_sub(cost, Ordering::Relaxed);
            match e {
                mpsc::TrySendError::Full(_) => "stdin queue full".into(),
                mpsc::TrySendError::Disconnected(_) => "stdin is closed".into(),
            }
        })
    }
}

fn write_input(
    mut pipe: ChildStdin,
    rx: mpsc::Receiver<(usize, Frame)>,
    pending: Arc<AtomicUsize>,
    child: Arc<Mutex<Option<Child>>>,
    timeout: Duration,
) {
    // Even an inherited read end outside the process group must not strand
    // this worker on stop. Only the producer and writer own the budget.
    let fd = pipe.as_raw_fd();
    // SAFETY: pipe owns this fd throughout; preserve other status flags.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return;
        }
    }
    let alive = || Arc::strong_count(&pending) == 2 && child.lock().unwrap().is_some();
    while alive() {
        let (cost, frame) = match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(frame) => frame,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => return,
        };
        let frame = match frame {
            Frame::Text(text) => text,
            Frame::Json(message) => {
                let body = crate::json::from_value(&message).to_string();
                format!("Content-Length: {}\r\n\r\n{body}", body.len())
            }
        };
        let mut bytes = frame.as_bytes();
        let mut progress = std::time::Instant::now();
        while !bytes.is_empty() {
            if !alive() {
                return;
            }
            match pipe.write(bytes) {
                Ok(0) => return,
                Ok(n) => {
                    bytes = &bytes[n..];
                    progress = std::time::Instant::now();
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if progress.elapsed() >= timeout {
                        return;
                    }
                    let mut out = libc::pollfd { fd, events: libc::POLLOUT, revents: 0 };
                    // SAFETY: one live descriptor. Retry the write after a wakeup,
                    // checking cancellation at least every 50 ms.
                    if unsafe { libc::poll(&mut out, 1, 50) } < 0
                        && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
                    {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
        pending.fetch_sub(cost, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct Processes {
    procs: HashMap<i64, Proc>,
}

fn hook(name: &str, id: i64, arg: Value) -> Value {
    Value::List(vec![Value::sym("hook"), Value::sym(name), Value::Int(id), arg])
}

fn kill_group(child: &mut Child) {
    if let Ok(pid) = i32::try_from(child.id()) {
        // SAFETY: kill(2) with the group our own child leads.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let _ = child.kill();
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
        let stdin = child.stdin.take().map(Input::Idle);
        let child = Arc::new(Mutex::new(Some(child)));
        let waiter = child.clone();
        std::thread::Builder::new()
            .name(format!("process {id}"))
            .spawn(move || {
                // No exit hook can be delivered if Scheme is gone. Still
                // stop and reap on this worker, outside the UI's lock.
                let disconnected = || {
                    let mut child = waiter.lock().unwrap().take().unwrap();
                    kill_group(&mut child);
                    let _ = child.wait();
                };
                let mut reader = BufReader::new(stdout);
                if json {
                    while let Some(message) = read_message(&mut reader) {
                        if !events(hook("process-output", id, message)) {
                            return disconnected();
                        }
                    }
                } else {
                    for line in reader.lines() {
                        let Ok(line) = line else { break };
                        if !events(hook("process-output", id, Value::Str(line))) {
                            return disconnected();
                        }
                    }
                }
                // Poll, so `stop` never waits for the lock while the child
                // keeps running with its stdout closed.
                let code = loop {
                    let mut slot = waiter.lock().unwrap();
                    match slot.as_mut().unwrap().try_wait() {
                        Ok(Some(status)) => {
                            *slot = None;
                            break status.code().map_or(Value::Bool(false), |c| Value::Int(c.into()));
                        }
                        Ok(None) => {}
                        Err(_) => {
                            *slot = None;
                            break Value::Bool(false);
                        }
                    }
                    drop(slot);
                    std::thread::sleep(Duration::from_millis(50));
                };
                events(hook("process-exit", id, code));
            })
            .map_err(|e| {
                // No waiter was created. Do not lose the only child handle.
                if let Some(mut process) = child.lock().unwrap().take() {
                    kill_group(&mut process);
                    let _ = process.wait();
                }
                e.to_string()
            })?;
        self.procs.insert(id, Proc { json, stdin, child, write_timeout: Duration::from_secs(30) });
        Ok(())
    }

    /// Success means queued, not delivered. A failed writer disconnects the queue.
    pub fn send(&mut self, id: i64, text: &str) -> Result<(), String> {
        self.procs
            .get_mut(&id)
            .ok_or_else(|| format!("no process {id}"))?
            .enqueue(text.len(), || Frame::Text(text.to_owned()))
    }

    /// Queue the header and body together or reject the entire message.
    pub fn send_json(&mut self, id: i64, message: &Value) -> Result<(), String> {
        let p = self.procs.get_mut(&id).ok_or_else(|| format!("no process {id}"))?;
        if !p.json {
            return Err("not a JSON process".into());
        }
        p.enqueue(json_cost(message), || Frame::Json(message.clone()))
    }

    /// Closes the stdin of process `id` and kills it with its process
    /// group.
    pub fn stop(&mut self, id: i64) {
        if let Some(mut p) = self.procs.remove(&id) {
            drop(p.stdin.take());
            let mut slot = p.child.lock().unwrap();
            let Some(child) = slot.as_mut() else { return };
            kill_group(child);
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
    fn stalled_child_does_not_block_events_and_is_reaped_before_exit_hook() {
        let mut ps = Processes::default();
        let (tx, rx) = mpsc::channel();
        let other = tx.clone();
        ps.start(-1, &["sleep".into(), "30".into()], false, move |v| tx.send(v).is_ok()).unwrap();
        let child = ps.procs[&-1].child.clone();
        let pid = child.lock().unwrap().as_ref().unwrap().id() as i32;
        ps.start(-2, &["true".into()], false, move |v| other.send(v).is_ok()).unwrap();
        assert_eq!(recv(&rx), hook("process-exit", -2, Value::Int(0)));
        assert!(ps.procs[&-2].child.lock().unwrap().is_none());
        ps.stop(-2);
        ps.stop(-1);
        assert_eq!(recv(&rx), hook("process-exit", -1, Value::Bool(false)));
        assert_reaped(pid);
    }

    fn assert_reaped(pid: i32) {
        // SAFETY: wait only for this test's child, without a status buffer.
        assert_eq!(unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) }, -1);
        assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
    }

    #[test]
    fn stop_ends_what_a_shell_started() {
        // A TERM-resistant descendant holds stdout open. Wait for its
        // handshake rather than racing the fork with a fixed delay.
        let (tx, rx) = mpsc::channel();
        let mut ps = Processes::default();
        let script = "(trap '' TERM; echo ready; exec sleep 10) & wait";
        ps.start(-1, &["sh".into(), "-c".into(), script.into()], false, move |v| tx.send(v).is_ok()).unwrap();
        assert_eq!(recv(&rx), hook("process-output", -1, Value::str("ready")));
        ps.stop(-1);
        assert_eq!(recv(&rx), hook("process-exit", -1, Value::Bool(false)));
    }

    #[test]
    fn lost_receiver_still_reaps_child() {
        let (tx, rx) = mpsc::channel();
        let mut ps = Processes::default();
        ps.start(-1, &["cat".into()], false, move |v| {
            tx.send(v).unwrap();
            false
        })
        .unwrap();
        let pid = ps.procs[&-1].child.lock().unwrap().as_ref().unwrap().id() as i32;
        ps.send(-1, "ready\n").unwrap();
        assert_eq!(recv(&rx), hook("process-output", -1, Value::str("ready")));
        // The worker drops the sender on return.
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Err(mpsc::RecvTimeoutError::Disconnected));
        assert_reaped(pid);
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
    fn unresponsive_reader_times_out_and_is_reaped() {
        let mut ps = Processes::default();
        let (tx, rx) = mpsc::channel();
        ps.start(1, &["sleep".into(), "5".into()], true, move |v| tx.send(v).is_ok()).unwrap();
        let proc = ps.procs.get_mut(&1).unwrap();
        proc.write_timeout = Duration::from_millis(100);
        let pid = proc.child.lock().unwrap().as_ref().unwrap().id() as i32;
        ps.send_json(1, &Value::Str("x".repeat(2 << 20))).unwrap();
        assert_eq!(recv(&rx), hook("process-exit", 1, Value::Bool(false)));
        assert_reaped(pid);
    }

    #[test]
    fn stalled_stdin_is_bounded_and_stoppable() {
        let mut ps = Processes::default();
        let (tx, rx) = mpsc::channel();
        // A finite sleep bounds the regression even with the old blocking write.
        ps.start(1, &["sleep".into(), "3".into()], true, move |v| tx.send(v).is_ok()).unwrap();
        let text = "x".repeat(INPUT_BYTES / 2 + 1);
        let start = std::time::Instant::now();
        ps.send(1, &text).unwrap();
        assert_eq!(ps.send(1, &text).unwrap_err(), "stdin queue full");
        let rejected = (0..=INPUT_SLOTS).find_map(|_| ps.send_json(1, &Value::Nil).err());
        assert_eq!(rejected.as_deref(), Some("stdin queue full"));
        let Some(Input::Active(_, pending)) = &ps.procs[&1].stdin else { panic!() };
        let writer = Arc::downgrade(pending);
        ps.stop(1);
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(recv(&rx), hook("process-exit", 1, Value::Bool(false)));
        while writer.strong_count() != 0 {
            assert!(start.elapsed() < Duration::from_secs(2), "writer still running");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn raw_and_json_share_one_fifo_across_partial_writes() {
        let mut ps = Processes::default();
        let (tx, rx) = mpsc::channel();
        ps.start(1, &["cat".into()], true, move |v| tx.send(v).is_ok()).unwrap();
        let big = Value::str("ü".repeat(128 * 1024));
        ps.send_json(1, &big).unwrap();
        ps.send(1, "Content-Length: 1\r\n\r\n2").unwrap();
        ps.send_json(1, &Value::Int(3)).unwrap();
        for msg in [big, Value::Int(2), Value::Int(3)] {
            assert_eq!(recv(&rx), hook("process-output", 1, msg));
        }
    }

    #[test]
    fn a_missing_program_is_an_error() {
        assert!(Processes::default().start(1, &["/no/such/program".into()], false, |_| true).is_err());
    }
}
