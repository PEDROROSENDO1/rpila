//! Tells systemd that Pila is ready, when it runs as `pila.service`
//! (`resources/session/pila.service`, `Type=notify`): systemd reaches
//! `graphical-session.target`, and starts what hangs from it, once Pila has
//! exported its environment (`Pila::start_session`). The protocol is one
//! datagram, `READY=1`, to the socket `NOTIFY_SOCKET` names (a path, or an
//! abstract name written with a leading `@`), so there's no libsystemd.
//! Other service managers (dinit's `ready-notification = pipevar:NOTIFY_FD`,
//! s6's alike) hand Pila a descriptor instead, in `NOTIFY_FD`: a line,
//! `READY=1`, is written to it and it's closed. Without either (any other way
//! of starting Pila) it does nothing. What Pila starts inherits neither the
//! variables (`Pila::session_env`) nor the descriptor (`claim_notify_fd`).

use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::sync::{Mutex, Once};

use crate::sync::Locked;

use tracing::{info, warn};

/// The variable systemd sets for a `Type=notify` service.
pub const NOTIFY_SOCKET: &str = "NOTIFY_SOCKET";

/// The variable dinit (`pipevar:NOTIFY_FD`) sets: the number of a
/// descriptor Pila inherits, to write a line to once ready.
pub const NOTIFY_FD: &str = "NOTIFY_FD";

static READY: Once = Once::new();

/// `NOTIFY_FD`'s descriptor, from startup (`claim_notify_fd`) until `ready`.
static NOTIFY_PIPE: Mutex<Option<OwnedFd>> = Mutex::new(None);

/// Take the descriptor `NOTIFY_FD` names, at startup before Pila starts
/// anything: close-on-exec from now on, so that what Pila starts can't hold
/// it (or write to it), and written to by `ready`.
pub fn claim_notify_fd() {
    let Some(value) = std::env::var_os(NOTIFY_FD) else {
        return;
    };
    let Some(fd) = value.to_str().and_then(|v| v.parse::<RawFd>().ok()) else {
        warn!(?value, "NOTIFY_FD isn't a descriptor's number");
        return;
    };
    // Not stdin, stdout or stderr, which Pila keeps; an open one.
    // SAFETY: F_GETFD only reads the descriptor's flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if fd <= 2 || flags < 0 {
        warn!(fd, "NOTIFY_FD names no descriptor Pila can use");
        return;
    }
    // SAFETY: F_SETFD only sets the descriptor's flags.
    unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    // SAFETY: open (above), and Pila's alone from here: nothing else in it
    // uses this number.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    *NOTIFY_PIPE.locked() = Some(owned);
}

/// The address `NOTIFY_SOCKET`'s value names: a path, or with a leading `@`
/// an abstract name.
pub fn address(value: &str) -> std::io::Result<SocketAddr> {
    match value.strip_prefix('@') {
        Some(name) => {
            use std::os::linux::net::SocketAddrExt;
            SocketAddr::from_abstract_name(name)
        }
        None => SocketAddr::from_pathname(value),
    }
}

/// Send `READY=1`, the first time it's called. Never blocks (a full socket
/// or pipe loses the message, logged).
pub fn ready() {
    READY.call_once(|| {
        tell_notify_fd();
        let Some(value) = std::env::var_os(NOTIFY_SOCKET) else {
            return;
        };
        let sent = value
            .to_str()
            .ok_or_else(|| std::io::Error::other("not UTF-8"))
            .and_then(address)
            .and_then(|addr| {
                let socket = UnixDatagram::unbound()?;
                socket.set_nonblocking(true)?;
                socket.send_to_addr(b"READY=1", &addr)
            });
        match sent {
            Ok(_) => info!("told systemd the session is ready"),
            Err(err) => warn!(?err, ?value, "can't tell systemd the session is ready"),
        }
    });
}

/// `READY=1` and a newline to `NOTIFY_FD`'s descriptor, which is then
/// closed: the service manager reads a line.
fn tell_notify_fd() {
    let Some(fd) = NOTIFY_PIPE.locked().take() else {
        return;
    };
    // A pipe whose reader stopped reading mustn't block the event loop.
    let raw = fd.as_raw_fd();
    // SAFETY: F_GETFL/F_SETFL only read and set the file's status flags.
    unsafe {
        let flags = libc::fcntl(raw, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
    match std::fs::File::from(fd).write_all(b"READY=1\n") {
        Ok(()) => info!("told the service manager the session is ready (NOTIFY_FD)"),
        Err(err) => warn!(?err, "can't tell the service manager the session is ready"),
    }
}

#[cfg(test)]
mod tests {
    use super::address;

    #[test]
    fn notify_socket_is_a_path_or_an_abstract_name() {
        let path = address("/run/user/1000/systemd/notify").unwrap();
        assert_eq!(
            path.as_pathname(),
            Some(std::path::Path::new("/run/user/1000/systemd/notify"))
        );
        use std::os::linux::net::SocketAddrExt;
        let abstract_name = address("@/org/freedesktop/systemd1/notify/123").unwrap();
        assert_eq!(
            abstract_name.as_abstract_name(),
            Some(&b"/org/freedesktop/systemd1/notify/123"[..])
        );
        assert!(abstract_name.as_pathname().is_none());
    }
}
