//! A running `claude` in chat mode: local, or on a server through `ssh` (the caller builds the
//! `Command`; the protocol is the same over the ssh pipes). Lines from stdout are parsed on a
//! reader thread and arrive as [`Event`]s on a channel: nothing polls (D8).

use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use serde_json::Value;

use crate::protocol::{self, Event, Image};

pub struct Session {
    /// Lines for the writer thread: a write never blocks the caller (the UI), even while ssh
    /// is still logging in or claude starting and the pipe is full.
    stdin: Mutex<std::sync::mpsc::Sender<String>>,
    child: Arc<Mutex<Child>>,
    next_id: AtomicU64,
}

/// Lines of `r`, decoded leniently: a line that isn't UTF-8 (a remote profile printing
/// Latin-1) must not stop the reader while the process keeps writing.
fn lossy_lines(r: impl io::Read) -> impl Iterator<Item = String> {
    let mut r = BufReader::new(r);
    std::iter::from_fn(move || {
        let mut buf = Vec::new();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                while matches!(buf.last(), Some(b'\n' | b'\r')) {
                    buf.pop();
                }
                Some(String::from_utf8_lossy(&buf).into_owned())
            }
        }
    })
}

impl Session {
    /// Start `cmd` (a `claude` with [`protocol::claude_args`], or `ssh … claude …`).
    pub fn start(mut cmd: Command) -> io::Result<(Session, UnboundedReceiver<Event>)> {
        platform::new_process_group(&mut cmd);
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let mut stdin = child.stdin.take().ok_or_else(|| io::Error::other("no stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| io::Error::other("no stdout"))?;
        let stderr = child.stderr.take().ok_or_else(|| io::Error::other("no stderr"))?;
        let child = Arc::new(Mutex::new(child));
        // stderr is drained on its own thread (a full pipe would block the process); its last
        // lines explain an unexpected exit (ssh couldn't log in, claude missing…).
        let tail: Arc<Mutex<VecDeque<String>>> = Default::default();
        let done = Arc::new(AtomicBool::new(false));
        {
            let (tail, done) = (tail.clone(), done.clone());
            std::thread::Builder::new().name("claude-chat-stderr".into()).spawn(move || {
                for line in lossy_lines(stderr) {
                    if line.trim().is_empty() {
                        continue;
                    }
                    if let Ok(mut t) = tail.lock() {
                        if t.len() == 8 {
                            t.pop_front();
                        }
                        t.push_back(line.chars().take(400).collect());
                    }
                }
                done.store(true, Ordering::Relaxed);
            })?;
        }
        let (lines, queue) = std::sync::mpsc::channel::<String>();
        std::thread::Builder::new().name("claude-chat-writer".into()).spawn(move || {
            for line in queue {
                if stdin.write_all(line.as_bytes()).and_then(|_| stdin.write_all(b"\n")).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        })?;
        let (tx, rx) = unbounded();
        let waiter = child.clone();
        std::thread::Builder::new().name("claude-chat-reader".into()).spawn(move || {
            for line in lossy_lines(stdout) {
                let ev = protocol::parse_line(&line);
                if ev != Event::Other && tx.unbounded_send(ev).is_err() {
                    return;
                }
            }
            // Give stderr and the exit code a moment; never wait on them for good (a leftover
            // child process may keep stderr open).
            let mut code = None;
            for _ in 0..20 {
                if code.is_none() {
                    code = waiter.lock().ok().and_then(|mut c| c.try_wait().ok().flatten()).map(|s| s.code().unwrap_or(-1));
                }
                if code.is_some() && done.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let text = tail.lock().map(|t| t.iter().cloned().collect::<Vec<_>>().join("\n")).unwrap_or_default();
            if !text.is_empty() {
                let _ = tx.unbounded_send(Event::Stderr(text));
            }
            let _ = tx.unbounded_send(Event::Closed(code));
        })?;
        let session = Session { stdin: Mutex::new(lines), child, next_id: AtomicU64::new(1) };
        let id = session.request_id();
        session.write(&protocol::initialize(&id))?;
        Ok((session, rx))
    }

    fn request_id(&self) -> String {
        format!("fragua-{}", self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    fn write(&self, line: &str) -> io::Result<()> {
        let w = self.stdin.lock().map_err(|_| io::Error::other("stdin lock"))?;
        w.send(line.to_string()).map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "claude closed"))
    }

    pub fn send(&self, text: &str, images: &[Image]) -> io::Result<()> {
        self.write(&protocol::user_message(text, images))
    }

    /// Stop the running turn (the session stays open).
    pub fn interrupt(&self) -> io::Result<()> {
        self.write(&protocol::interrupt(&self.request_id()))
    }

    pub fn set_model(&self, model: &str) -> io::Result<()> {
        self.write(&protocol::set_model(&self.request_id(), model))
    }

    pub fn set_permission_mode(&self, mode: &str) -> io::Result<()> {
        self.write(&protocol::set_permission_mode(&self.request_id(), mode))
    }

    pub fn answer_permission(&self, request_id: &str, allow: bool, input: &Value) -> io::Result<()> {
        self.write(&protocol::permission_reply(request_id, allow, input))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(mut c) = self.child.lock() {
            platform::kill_tree(c.id());
            let _ = c.wait();
        }
    }
}
