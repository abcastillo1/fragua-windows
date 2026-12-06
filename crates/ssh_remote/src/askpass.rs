//! Password logins for background connections. `ssh` asks through `SSH_ASKPASS`, which points
//! to Fragua's own executable: started that way (it finds [`TOKEN_ENV`] in its environment) it
//! runs [`client_main`] instead of the app, fetches the answer from the running Fragua over a
//! loopback socket guarded by a one-time random token, prints it and exits.
//!
//! The password stays in Fragua's memory: it is not in any environment variable, argument or
//! file, the socket only accepts 127.0.0.1, it answers once (a second prompt, i.e. a wrong
//! password, gets nothing so ssh fails and the user is asked again), and it closes after a
//! minute either way.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use crate::connection::Auth;

pub const TOKEN_ENV: &str = "FRAGUA_ASKPASS_TOKEN";
pub const PORT_ENV: &str = "FRAGUA_ASKPASS_PORT";
const LIFETIME: Duration = Duration::from_secs(60);

/// Serve `secret` once to the helper and return the [`Auth`] that makes ssh use it.
pub fn serve(secret: String) -> std::io::Result<Auth> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let mut raw = [0u8; 24];
    platform::random_bytes(&mut raw)?;
    let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let expected = token.clone();
    listener.set_nonblocking(true)?;
    std::thread::Builder::new().name("ssh-askpass".into()).spawn(move || {
        let start = Instant::now();
        while start.elapsed() < LIFETIME {
            match listener.accept() {
                Ok((stream, _)) => {
                    if answer(stream, &expected, &secret) {
                        return; // answered once: done
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => return,
            }
        }
    })?;
    let program = std::env::current_exe()?;
    Ok(Auth::Askpass { program, env: vec![(TOKEN_ENV.into(), token), (PORT_ENV.into(), port.to_string())] })
}

/// One helper request: "<token>\n" → "<secret>\n". True when it was answered.
fn answer(stream: TcpStream, token: &str, secret: &str) -> bool {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut line = String::new();
    let mut reader = BufReader::new(&stream);
    if reader.read_line(&mut line).is_err() || line.trim_end() != token {
        return false;
    }
    let mut w = &stream;
    w.write_all(secret.as_bytes()).and_then(|_| w.write_all(b"\n")).is_ok()
}

/// Run as the askpass helper (`ssh` started us with the prompt as argument). Exit code for
/// the process: 0 with the secret on stdout, 1 when there is none (ssh then fails).
pub fn client_main() -> i32 {
    let (Ok(token), Ok(port)) = (std::env::var(TOKEN_ENV), std::env::var(PORT_ENV)) else { return 1 };
    let Ok(port) = port.parse::<u16>() else { return 1 };
    let Ok(mut s) = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(3)) else { return 1 };
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    if s.write_all(format!("{token}\n").as_bytes()).is_err() {
        return 1;
    }
    let mut secret = String::new();
    if BufReader::new(&s).read_line(&mut secret).unwrap_or(0) == 0 {
        return 1;
    }
    let mut out = std::io::stdout();
    if out.write_all(secret.as_bytes()).and_then(|_| out.flush()).is_err() {
        return 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_once_and_only_with_the_token() {
        let Auth::Askpass { env, .. } = serve("s3cret".into()).unwrap() else { panic!() };
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap();
        let port: u16 = get(PORT_ENV).parse().unwrap();
        let ask = |token: &str| {
            let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            s.write_all(format!("{token}\n").as_bytes()).unwrap();
            let mut line = String::new();
            let _ = BufReader::new(&s).read_line(&mut line);
            line
        };
        assert_eq!(ask("wrong"), "");
        assert_eq!(ask(&get(TOKEN_ENV)), "s3cret\n");
        // Answered: the next prompt (a wrong password) gets nothing.
        let again = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_millis(500));
        if let Ok(mut s) = again {
            let _ = s.write_all(format!("{}\n", get(TOKEN_ENV)).as_bytes());
            let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
            let mut line = String::new();
            let _ = BufReader::new(&s).read_line(&mut line);
            assert_eq!(line, "");
        }
    }
}
