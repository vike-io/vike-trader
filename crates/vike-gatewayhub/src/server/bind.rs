//! The bind guard: this daemon listens on loopback or it does not listen.
//!
//! The handshake is PLAINTEXT and authenticates the CONNECTION, not each frame
//! (`vike_hub_protocol::auth`'s "What this does NOT buy"), and this daemon holds venue credentials and,
//! in a later wave, places orders. So where the datahub offers an opt-in for a non-loopback bind
//! (`vike_datahub_client::bind`), this daemon offers NONE: a non-loopback address is refused outright,
//! there is no allow-public flag, and a box that wants a remote reader reaches the loopback port over
//! an SSH tunnel. The classification of an address is `vike_hub_protocol::bind::bind_exposure`'s (a
//! hostname resolving to a loopback and a LAN address is exposed on the LAN, and the wildcards are
//! public); the DECISION over it is this module's, and it has one arm.
//!
//! [`bind_loopback`] is how a root opens the listener, and `crate::server::accept::serve` checks the
//! listener it is handed again ([`check_listener`]), so a root that bound some other way cannot serve
//! on a public socket by passing it in. The daemon's boot refuses its `config.gatewayhub_addr` row
//! through the same [`resolve_loopback`] (`crate::gatewayhub_cli`'s bind guard), so there is ONE
//! rule and one [`BindRefusal`].
//!
//! # The second arm: the project's unix socket (decision 0025's amendment of 2026-11-27)
//!
//! Beside the loopback port, on a platform that has them, the daemon ALSO listens on a unix domain socket,
//! [`bind_unix`]: `<state_dir>/gatewayhub.sock` (`vike_gatewayhub_client::client::GATEWAYHUB_SOCKET_FILE`), mode 0600. It
//! is not a network listener: no address reaches it, only a process of the app user that can open the project's
//! state directory, which is narrower than loopback TCP (any local user), and the same keyed handshake stands in
//! front of it. It is automatic, with no row: the tradehub of the same project dials it first and TCP when it
//! cannot. A socket it cannot make (no state directory, a path the platform's limit refuses, another process
//! listening on it, a file there that is not a socket) is a WARNING and the daemon serves TCP alone, never a refusal
//! to start. A stale socket a crashed run left is replaced only when nothing answers on it, and the clean stop
//! removes the file, only while it is still this daemon's own.

use std::fmt;
use std::io;
use std::net::{SocketAddr, TcpListener, ToSocketAddrs};
#[cfg(unix)]
use std::os::unix::net::UnixListener;
#[cfg(unix)]
use std::path::{Path, PathBuf};

use vike_hub_protocol::bind::{BindExposure, bind_exposure};

/// Why the guard refused.
#[derive(Debug)]
pub enum BindRefusal {
    /// The address (or one of the addresses its name resolves to) is reachable off-box.
    NotLoopback(SocketAddr),
    /// The address resolved to nothing, or did not parse.
    Unresolvable(String),
    /// The address is loopback and the OS refused the bind.
    Io(io::Error),
}

impl fmt::Display for BindRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BindRefusal::NotLoopback(addr) => write!(
                f,
                "vike-gatewayhub: refusing to listen on {addr}: it is reachable off this box. The \
                 gateway binds LOOPBACK ONLY (a plaintext handshake in front of venue credentials); \
                 there is no flag that allows another address. Reach it through an SSH tunnel to \
                 the loopback port"
            ),
            BindRefusal::Unresolvable(why) => write!(f, "vike-gatewayhub: cannot bind: {why}"),
            BindRefusal::Io(e) => write!(f, "vike-gatewayhub: cannot bind: {e}"),
        }
    }
}

impl std::error::Error for BindRefusal {}

impl From<BindRefusal> for io::Error {
    fn from(refusal: BindRefusal) -> Self {
        match refusal {
            BindRefusal::Io(e) => e,
            BindRefusal::NotLoopback(_) => {
                io::Error::new(io::ErrorKind::PermissionDenied, refusal.to_string())
            }
            BindRefusal::Unresolvable(_) => {
                io::Error::new(io::ErrorKind::InvalidInput, refusal.to_string())
            }
        }
    }
}

/// The guard's one decision over a RESOLVED address set.
pub fn check_loopback(resolved: &[SocketAddr]) -> Result<(), BindRefusal> {
    match bind_exposure(resolved) {
        BindExposure::Loopback => Ok(()),
        BindExposure::Public(addr) => Err(BindRefusal::NotLoopback(addr)),
        BindExposure::Unresolvable => {
            Err(BindRefusal::Unresolvable("the address resolved to nothing".to_string()))
        }
    }
}

/// Resolve `addr` the way `TcpListener::bind` does (`to_socket_addrs`) and accept it only when EVERY
/// resolved address is loopback: the loopback targets, or the refusal with its reason. A name that
/// resolves to a loopback AND a LAN address is refused: the strictest answer is the true one.
pub fn resolve_loopback(addr: &str) -> Result<Vec<SocketAddr>, BindRefusal> {
    let resolved: Vec<SocketAddr> = addr
        .to_socket_addrs()
        .map_err(|e| BindRefusal::Unresolvable(format!("`{addr}` does not resolve: {e}")))?
        .collect();
    check_loopback(&resolved)?;
    Ok(resolved)
}

/// Resolve `addr`, refuse anything but loopback, and bind exactly the addresses that were checked.
pub fn bind_loopback(addr: &str) -> Result<TcpListener, BindRefusal> {
    TcpListener::bind(resolve_loopback(addr)?.as_slice()).map_err(BindRefusal::Io)
}

/// The same decision over a listener somebody else bound.
pub fn check_listener(listener: &TcpListener) -> Result<(), BindRefusal> {
    let local = listener.local_addr().map_err(BindRefusal::Io)?;
    check_loopback(&[local])
}

/// The unix socket the daemon listens on beside its port (the module doc's second arm): the listener, and the
/// file's identity, so the stop removes the file only while it is still this one ([`Drop`]).
#[cfg(unix)]
#[derive(Debug)]
pub struct UnixSocketListener {
    listener: UnixListener,
    path: PathBuf,
    /// `(device, inode)` of the socket file as bound.
    id: (u64, u64),
}

#[cfg(unix)]
impl UnixSocketListener {
    /// The socket's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The listener.
    pub fn listener(&self) -> &UnixListener {
        &self.listener
    }
}

#[cfg(unix)]
impl Drop for UnixSocketListener {
    fn drop(&mut self) {
        // Only this daemon's own file: a newer daemon may have replaced it after this one's listener went quiet.
        if file_id(&self.path).ok() == Some(self.id) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(unix)]
fn file_id(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path)?;
    Ok((meta.dev(), meta.ino()))
}

/// Listen on `<state_dir>/gatewayhub.sock`, owner-only (the module doc's second arm). A socket already there is
/// replaced only when nothing answers on it (a crashed run's); a live one, or a file that is not a socket, is
/// left as it is and refused, as is a symlink at the path. Every `Err` means "serve TCP alone", in its words.
#[cfg(unix)]
pub fn bind_unix(state_dir: &Path) -> io::Result<UnixSocketListener> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    let path = vike_paths::state_path::write_path(
        Some(state_dir),
        vike_gatewayhub_client::client::GATEWAYHUB_SOCKET_FILE,
    )?;
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_socket() => {
            match vike_hub_protocol::stream::connect_unix_bounded(&path) {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        format!("another process already listens on {}", path.display()),
                    ));
                }
                // A crashed run's socket: refused, nothing listens on it.
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(&path)?;
                }
                // Anything else (a listener too busy to answer, a permission): not provably stale, so not ours.
                Err(e) => {
                    return Err(io::Error::new(
                        e.kind(),
                        format!("{} did not answer ({e}); it is left as it is", path.display()),
                    ));
                }
            }
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} exists and is not a socket; it is left as it is", path.display()),
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(&path)?;
    let owned = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .and_then(|()| file_id(&path));
    match owned {
        Ok(id) => Ok(UnixSocketListener { listener, path, id }),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(e)
        }
    }
}

#[cfg(test)]
#[path = "bind_tests.rs"]
mod bind_tests;
