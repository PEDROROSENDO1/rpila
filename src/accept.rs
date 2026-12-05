//! Taking connections on a listening socket (Wayland's, the IPC's) when Pila
//! is out of file descriptors.
//!
//! `accept` then fails and leaves the connection pending, so a level-triggered
//! source wakes for it again at once, forever. A spare descriptor, kept open
//! for this alone, is given up to take that connection and close it (the
//! client is turned away), then taken again: the socket goes quiet with no
//! timer. Failures are logged on the 1st, 2nd, 4th, ... time.

use std::os::fd::OwnedFd;

use tracing::warn;

pub struct Spare {
    fd: Option<OwnedFd>,
    /// Connections turned away so far, for the log.
    refused: u64,
    /// What the socket is for, in the log: "a Wayland client".
    what: &'static str,
}

impl Spare {
    pub fn new(what: &'static str) -> Self {
        Self {
            fd: open_spare(),
            refused: 0,
            what,
        }
    }

    /// After `accept` failed with `err`: whether the accept loop goes on.
    /// Out of descriptors, the spare one is given up to call `accept` once
    /// more (`Ok(true)` if it took a connection, which is then closed), and
    /// opened again. Linux fails `accept` that way before it looks for a
    /// connection, so there may be none: then the loop ends.
    pub fn failed(
        &mut self,
        err: &std::io::Error,
        accept: impl FnOnce() -> std::io::Result<bool>,
    ) -> bool {
        let out_of_fds = matches!(err.raw_os_error(), Some(libc::EMFILE) | Some(libc::ENFILE));
        if !out_of_fds {
            // A connection that went away before it was taken: the next.
            if err.kind() == std::io::ErrorKind::ConnectionAborted {
                return true;
            }
            warn!(%err, what = self.what, "accept failed");
            return false;
        }
        // Without a spare (it couldn't be opened), a connection stays
        // pending; nothing more can be done without descriptors.
        let Some(spare) = self.fd.take() else {
            self.fd = open_spare();
            self.turned_away(err);
            return false;
        };
        drop(spare);
        let taken = accept();
        self.fd = open_spare();
        match taken {
            Ok(true) => {
                self.turned_away(err);
                true
            }
            Ok(false) => false,
            Err(err) => {
                if err.kind() != std::io::ErrorKind::WouldBlock {
                    warn!(%err, what = self.what, "accept failed");
                }
                false
            }
        }
    }

    /// A connection closed for lack of descriptors: logged on the 1st, 2nd,
    /// 4th, ... time. Also for one taken whose setup then ran out of them.
    pub fn turned_away(&mut self, err: &std::io::Error) {
        self.refused += 1;
        if self.refused.is_power_of_two() {
            warn!(
                %err,
                refused = self.refused,
                "out of file descriptors: {} was turned away", self.what
            );
        }
    }
}

fn open_spare() -> Option<OwnedFd> {
    std::fs::File::open("/dev/null").ok().map(OwnedFd::from)
}
