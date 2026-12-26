//! Off Linux there is no memfd, no seal and no shared futex: the types exist so their users compile unchanged, and none
//! can be made ([`RingShmHost::create`] refuses), so every method past it is unreachable (each type holds an
//! [`Infallible`]) and every spawn takes its pipe.

use std::convert::Infallible;
use std::fs::File;
use std::io;

use crate::{Recv, RingShmFault, SlotKind, Wait};

/// The hub's end: never made off Linux.
pub struct RingShmHost(Infallible);

impl RingShmHost {
    /// Refused: no shared ring off Linux.
    ///
    /// # Errors
    /// Always ([`io::ErrorKind::Unsupported`]).
    pub fn create() -> io::Result<RingShmHost> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no shared ring off Linux"))
    }

    #[must_use]
    pub fn file(&self) -> &File {
        match self.0 {}
    }

    #[must_use]
    pub fn split(self) -> (RingShmWriter, RingShmReader, RingShmWake) {
        match self.0 {}
    }
}

/// The child's end: never made off Linux.
pub struct RingShmChild(Infallible);

impl RingShmChild {
    /// Refused: no shared ring off Linux.
    ///
    /// # Errors
    /// Always ([`io::ErrorKind::Unsupported`]).
    pub fn attach(_region: &File) -> io::Result<RingShmChild> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no shared ring off Linux"))
    }

    #[must_use]
    pub fn split(self) -> (RingShmReader, RingShmWriter) {
        match self.0 {}
    }

    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn raw_cells(&self) -> &[std::sync::atomic::AtomicU32] {
        match self.0 {}
    }
}

/// A producer half: never made off Linux.
pub struct RingShmWriter(Infallible);

impl RingShmWriter {
    /// # Errors
    /// Never reached.
    pub fn send(&mut self, _kind: SlotKind, _payload: &[u8]) -> Result<(), RingShmFault> {
        match self.0 {}
    }
}

/// A consumer half: never made off Linux.
pub struct RingShmReader(Infallible);

impl RingShmReader {
    #[must_use]
    pub fn pending(&self) -> bool {
        match self.0 {}
    }

    /// # Errors
    /// Never reached.
    pub fn recv(&mut self, _out: &mut Vec<u8>, _wait: &Wait) -> Result<Recv, RingShmFault> {
        match self.0 {}
    }
}

/// The host's waker: never made off Linux.
#[derive(Clone)]
pub struct RingShmWake(Infallible);

impl RingShmWake {
    pub fn wake(&self) {
        match self.0 {}
    }
}
