//! One window, many tabs: opening a file while Floppa Notepad is already running
//! sends it to the open window (over a local-only connection) instead of starting a second copy.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn port_file() -> PathBuf {
    crate::settings::config_dir().join("instance.port")
}

/// Tries to hand the files to a running copy. Returns true if one took them.
pub fn send_to_running(files: &[PathBuf]) -> bool {
    let Ok(s) = std::fs::read_to_string(port_file()) else { return false };
    let mut parts = s.trim().splitn(2, ' ');
    let (Some(port), Some(token)) = (parts.next().and_then(|p| p.parse::<u16>().ok()), parts.next()) else { return false };
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut c) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) else { return false };
    let _ = c.set_read_timeout(Some(Duration::from_millis(1500)));
    let mut msg = format!("FLOPPA {token}\n");
    for f in files {
        let abs = std::fs::canonicalize(f).unwrap_or_else(|_| std::env::current_dir().map(|d| d.join(f)).unwrap_or(f.clone()));
        let mut s = abs.display().to_string();
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            s = rest.to_string();
        }
        msg.push_str(&s);
        msg.push('\n');
    }
    msg.push_str("END\n");
    if c.write_all(msg.as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    BufReader::new(c).read_line(&mut reply).is_ok() && reply.trim() == "OK"
}

/// Listens for files from other launches. Received paths go into `inbox`; `wake` is called after.
pub fn listen(inbox: Arc<Mutex<Vec<PathBuf>>>, wake: impl Fn() + Send + 'static) {
    let Ok(l) = TcpListener::bind(("127.0.0.1", 0)) else { return };
    let Ok(addr) = l.local_addr() else { return };
    // a random token so other programs can't push file names into the editor
    let token = format!("{:x}{:x}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    let _ = std::fs::create_dir_all(crate::settings::config_dir());
    let _ = std::fs::write(port_file(), format!("{} {}", addr.port(), token));
    std::thread::spawn(move || {
        for conn in l.incoming().flatten() {
            let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
            let mut r = BufReader::new(match conn.try_clone() { Ok(c) => c, Err(_) => continue });
            let mut first = String::new();
            if r.read_line(&mut first).is_err() || first.trim() != format!("FLOPPA {token}") {
                continue;
            }
            let mut files = Vec::new();
            loop {
                let mut line = String::new();
                match r.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let t = line.trim_end_matches(['\r', '\n']);
                        if t == "END" {
                            break;
                        }
                        files.push(PathBuf::from(t));
                    }
                }
            }
            let mut c = conn;
            let _ = c.write_all(b"OK\n");
            inbox.lock().unwrap().push(PathBuf::from("::focus"));
            inbox.lock().unwrap().extend(files);
            wake();
        }
    });
}

pub fn clear() {
    let _ = std::fs::remove_file(port_file());
}
