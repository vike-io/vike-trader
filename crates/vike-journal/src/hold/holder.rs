//! The holder process: one per journal folder, serving its own user's clients one at a time, holding descriptors only.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};

use super::link::{
    COUNT, FIRST_CLIENT_WAIT, HELD, HOLD, ITEM, LIST, PATH_CHECK, RELEASE, RELEASED, STAGE_LOCK,
    STAGE_SOCK, recv_frame, send_frame,
};
use crate::stage::{CTRL, StageCtrl};

/// Whether a client of uid `peer` may talk to a holder of uid `own`: only its own user's.
pub(crate) fn peer_allowed(peer: rustix::process::Uid, own: rustix::process::Uid) -> bool {
    peer == own
}

/// The socket file's identity, to tell it from another at the same path.
fn identity(sock: &Path) -> Option<(u64, u64)> {
    std::fs::symlink_metadata(sock).ok().map(|m| (m.dev(), m.ino()))
}

/// The holder's body: its exit status (0: done, or another holder serves the folder; 1: a failure, said).
pub(crate) fn serve(dir: &Path) -> u8 {
    let lock = match OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(STAGE_LOCK))
    {
        Ok(f) => f,
        Err(e) => {
            tracing::error!(error = %e, dir = %dir.display(), "journal stage holder: no lock file");
            return 1;
        }
    };
    match lock.try_lock() {
        Ok(()) => {}
        // another holder serves this folder
        Err(TryLockError::WouldBlock) => return 0,
        Err(TryLockError::Error(e)) => {
            tracing::error!(error = %e, dir = %dir.display(), "journal stage holder: the lock refused");
            return 1;
        }
    }
    let sock = dir.join(STAGE_SOCK);
    match UnixStream::connect(&sock) {
        Ok(_) => return 0,
        // a dead socket file: a holder that was killed
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
            let _ = std::fs::remove_file(&sock);
        }
        Err(_) => {}
    }
    let listener = match UnixListener::bind(&sock).and_then(|l| {
        l.set_nonblocking(true)?;
        Ok(l)
    }) {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(error = %e, socket = %sock.display(), "journal stage holder: cannot listen");
            return 1;
        }
    };
    let me = identity(&sock);
    let own = rustix::process::getuid();
    let mut held: BTreeMap<u64, OwnedFd> = BTreeMap::new();
    let mut next_id = 1;
    let (started, mut served, mut checked) = (Instant::now(), false, Instant::now());
    loop {
        match listener.accept() {
            Ok((client, _)) => {
                let peer = rustix::net::sockopt::socket_peercred(&client).map(|c| c.uid);
                if !peer.is_ok_and(|uid| peer_allowed(uid, own)) {
                    tracing::error!(peer = ?peer, "journal stage holder: refused a client of another user");
                    continue;
                }
                served = true;
                if client.set_nonblocking(false).is_ok() {
                    serve_client(&client, &mut held, &mut next_id);
                }
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => tracing::error!(error = %e, "journal stage holder: accept failed"),
        }
        if held.is_empty() && (served || started.elapsed() >= FIRST_CLIENT_WAIT) {
            break;
        }
        if !held.is_empty() && checked.elapsed() >= PATH_CHECK {
            checked = Instant::now();
            if identity(&sock) != me {
                tracing::error!(socket = %sock.display(), segments = ?held_segments(&held), "journal stage \
                    holder: its socket is gone from the journal folder (moved or deleted by hand); the stages \
                    it held are dropped, with the frames their working files lack");
                return 1;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // still this holder's: a holder on its way out leaves no dead socket behind
    if identity(&sock) == me {
        let _ = std::fs::remove_file(&sock);
    }
    drop(listener);
    let _ = lock.unlock();
    0
}

/// The segment index each held stage names (its control page), for the ERROR that drops them.
fn held_segments(held: &BTreeMap<u64, OwnedFd>) -> Vec<Option<u64>> {
    held.values()
        .map(|fd| {
            let mut b = [0u8; CTRL];
            File::from(fd.try_clone().ok()?).read_exact_at(&mut b, 0).ok()?;
            StageCtrl::parse(&b).map(|c| c.index)
        })
        .collect()
}

/// Serve one client until it goes away (or breaks the protocol).
fn serve_client(client: &UnixStream, held: &mut BTreeMap<u64, OwnedFd>, next_id: &mut u64) {
    loop {
        let (op, arg, fd) = match recv_frame(client) {
            Ok(Some(frame)) => frame,
            Ok(None) => return,
            Err(e) => {
                tracing::error!(error = %e, "journal stage holder: a client's frame did not read");
                return;
            }
        };
        let answered = match (op, fd) {
            (HOLD, Some(fd)) => {
                let id = *next_id;
                *next_id += 1;
                held.insert(id, fd);
                send_frame(client, HELD, id, None)
            }
            (RELEASE, None) => {
                held.remove(&arg);
                send_frame(client, RELEASED, arg, None)
            }
            (LIST, None) => send_frame(client, COUNT, held.len() as u64, None).and_then(|()| {
                held.iter().try_for_each(|(id, fd)| send_frame(client, ITEM, *id, Some(fd.as_fd())))
            }),
            (op, _) => {
                tracing::error!(op, "journal stage holder: a client sent what it does not speak");
                return;
            }
        };
        if answered.is_err() {
            return;
        }
    }
}
