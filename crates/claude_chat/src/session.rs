//! A running `claude` in chat mode: local, or on a server through `ssh` (the caller builds the
//! `Command`; the protocol is the same over the ssh pipes). Lines from stdout are parsed on a
//! reader thread and arrive as [`Event`]s on a channel: nothing polls (D8).

use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use serde_json::Value;

use crate::protocol::{self, Event, Image};

pub struct Session {
    stdin: Mutex<ChildStdin>,
    child: Mutex<Child>,
    next_id: AtomicU64,
}

impl Session {
    /// Start `cmd` (a `claude` with [`protocol::claude_args`], or `ssh … claude …`).
    pub fn start(mut cmd: Command) -> io::Result<(Session, UnboundedReceiver<Event>)> {
        platform::new_process_group(&mut cmd);
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| io::Error::other("no stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| io::Error::other("no stdout"))?;
        let stderr = child.stderr.take().ok_or_else(|| io::Error::other("no stderr"))?;
        // stderr is drained on its own thread (a full pipe would block the process); its last
        // lines explain an unexpected exit (ssh couldn't log in, claude missing…).
        let tail = std::thread::Builder::new().name("claude-chat-stderr".into()).spawn(move || {
            let mut last: std::collections::VecDeque<String> = Default::default();
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                if last.len() == 8 {
                    last.pop_front();
                }
                last.push_back(line.chars().take(400).collect());
            }
            last.into_iter().collect::<Vec<_>>().join("\n")
        })?;
        let (tx, rx) = unbounded();
        std::thread::Builder::new().name("claude-chat-reader".into()).spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let ev = protocol::parse_line(&line);
                if ev != Event::Other && tx.unbounded_send(ev).is_err() {
                    return;
                }
            }
            if let Ok(text) = tail.join()
                && !text.is_empty()
            {
                let _ = tx.unbounded_send(Event::Stderr(text));
            }
            let _ = tx.unbounded_send(Event::Closed(None));
        })?;
        let session = Session { stdin: Mutex::new(stdin), child: Mutex::new(child), next_id: AtomicU64::new(1) };
        let id = session.request_id();
        session.write(&protocol::initialize(&id))?;
        Ok((session, rx))
    }

    fn request_id(&self) -> String {
        format!("fragua-{}", self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    fn write(&self, line: &str) -> io::Result<()> {
        let mut w = self.stdin.lock().map_err(|_| io::Error::other("stdin lock"))?;
        w.write_all(line.as_bytes())?;
        w.write_all(b"\n")?;
        w.flush()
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
