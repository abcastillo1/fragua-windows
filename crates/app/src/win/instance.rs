//! One Fragua process per user on Windows, like VS Code: starting `fragua.exe` again (a
//! shortcut, the taskbar's "Nueva ventana" task, a file opened with Fragua) hands the request
//! to the running process, which opens a window, instead of starting a second app that would
//! share and overwrite the same state file.
//!
//! The running process listens on a loopback port. The port and a random token sit in
//! `instance` in the state folder, readable by this user only. A request is
//! `<token>\t<command>\n`: `new-window`, or `open\t<path>` (one per file).

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;

pub enum Request {
    NewWindow,
    Open(Vec<PathBuf>),
}

fn instance_file() -> PathBuf {
    workspace_state::state_dir().join("instance")
}

/// Hand `paths` (or a new window when empty) to the running Fragua. True when it took them;
/// false when none is running (start normally).
pub fn forward(paths: &[PathBuf]) -> bool {
    let Ok(text) = std::fs::read_to_string(instance_file()) else { return false };
    let mut parts = text.split_whitespace();
    let (Some(port), Some(token)) = (parts.next().and_then(|p| p.parse::<u16>().ok()), parts.next()) else { return false };
    let Ok(mut s) = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_millis(500)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let mut msg = String::new();
    if paths.is_empty() {
        msg.push_str(&format!("{token}\tnew-window\n"));
    } else {
        for p in paths {
            // Absolute: the running instance has another working directory.
            let p = std::path::absolute(p).unwrap_or_else(|_| p.clone());
            msg.push_str(&format!("{token}\topen\t{}\n", p.display()));
        }
    }
    msg.push_str(&format!("{token}\tend\n"));
    if s.write_all(msg.as_bytes()).is_err() {
        return false;
    }
    // The running process answers "ok" once it has the request.
    let mut reply = String::new();
    BufReader::new(&s).read_line(&mut reply).is_ok() && reply.trim() == "ok"
}

/// Accept requests from later launches (on a background thread); each arrives on `tx`.
pub fn serve(tx: UnboundedSender<Request>) {
    let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) else { return };
    let Ok(port) = listener.local_addr().map(|a| a.port()) else { return };
    let mut raw = [0u8; 16];
    if platform::random_bytes(&mut raw).is_err() {
        return;
    }
    let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let written = platform::create_private_file(&instance_file()).and_then(|mut f| f.write_all(format!("{port} {token}\n").as_bytes()));
    if written.is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("fragua-instance".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let mut paths = Vec::new();
            let mut new_window = false;
            let mut ok = false;
            for line in BufReader::new(&stream).lines() {
                let Ok(line) = line else { break };
                let mut f = line.splitn(3, '\t');
                if f.next() != Some(token.as_str()) {
                    break; // not ours
                }
                match (f.next(), f.next()) {
                    (Some("new-window"), _) => new_window = true,
                    (Some("open"), Some(p)) => paths.push(PathBuf::from(p)),
                    (Some("end"), _) => {
                        ok = true;
                        break;
                    }
                    _ => break,
                }
            }
            if !ok {
                continue;
            }
            let req = if paths.is_empty() || new_window { Request::NewWindow } else { Request::Open(paths) };
            if tx.unbounded_send(req).is_err() {
                return;
            }
            let mut w = &stream;
            let _ = w.write_all(b"ok\n");
        }
    });
}
