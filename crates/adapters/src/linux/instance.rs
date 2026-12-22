//! Keeps one copy per data folder. A second start brings up the first one's window.
//!
//! The name is an abstract socket: it belongs to the running process alone and disappears with it,
//! so a crash can't leave a stale lock behind.

use std::hash::{Hash, Hasher};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::Path;
use std::sync::Mutex;
use vitals_core::ports::TrayCommand;

static LISTENER: Mutex<Option<UnixListener>> = Mutex::new(None);

fn address(data_dir: &Path) -> Option<SocketAddr> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    data_dir.hash(&mut h);
    let name = format!("vitals-{}-{:016x}", unsafe { libc::getuid() }, h.finish());
    SocketAddr::from_abstract_name(name).ok()
}

pub fn claim(data_dir: &Path) -> bool {
    let Some(address) = address(data_dir) else { return true };
    match UnixListener::bind_addr(&address) {
        Ok(l) => {
            *LISTENER.lock().unwrap() = Some(l);
            true
        }
        // Connecting is the whole message.
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            UnixStream::connect_addr(&address).is_err()
        }
        Err(_) => true,
    }
}

/// Passes on every later start as a request to show the window.
pub fn listen(send: async_channel::Sender<TrayCommand>) {
    let Some(listener) = LISTENER.lock().unwrap().take() else { return };
    let wait = move || {
        for caller in listener.incoming() {
            // Accepting can fail for a while when out of file handles. Don't spin then.
            if caller.is_err() {
                std::thread::sleep(std::time::Duration::from_secs(1));
            } else if send.send_blocking(TrayCommand::Show).is_err() {
                return;
            }
        }
    };
    let _ = std::thread::Builder::new().name("instance".into()).spawn(wait);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_second_copy_calls_the_first() {
        let dir = std::env::temp_dir().join(format!("vitals-instance-{}", std::process::id()));
        assert!(claim(&dir));
        let (send, commands) = async_channel::unbounded();
        listen(send);
        assert!(!claim(&dir), "the name is taken");
        assert_eq!(commands.recv_blocking(), Ok(TrayCommand::Show));
    }
}
