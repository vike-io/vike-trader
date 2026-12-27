//! The link to the holder: the folder's socket and lock, the ticks and bounds, `ToHold`, the 16-byte frames.

use std::fs::File;
use std::io::{self, IoSlice, IoSliceMut, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};

/// The holder's socket in a journal folder. Not `journal-*.vjl`: no segment scanner, the archive or the support
/// bundle reads it.
pub(crate) const STAGE_SOCK: &str = "stage.sock";
/// The file the holder `flock`s: one holder per folder.
pub(crate) const STAGE_LOCK: &str = "stage.lock";
/// How often `vjl-hold` releases what the write thread has left and looks at the link.
pub(super) const HOLD_TICK: Duration = Duration::from_millis(100);
/// A call to the holder that takes longer is its death.
pub(super) const LINK_TIMEOUT: Duration = Duration::from_secs(1);
/// How long `vjl-hold` waits for a holder it spawned to answer.
pub(super) const SPAWN_WAIT: Duration = Duration::from_secs(1);
/// After a holder did not come up, how long before `vjl-hold` tries again: never a spawn per tick.
pub(super) const RESPAWN_AFTER: Duration = Duration::from_secs(5);
/// The drain's patience with the holder (a boot that refuses is retried by its supervisor).
pub(super) const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// While the holder holds stages and has no client, how often it checks that its socket's path is still its own.
pub(super) const PATH_CHECK: Duration = Duration::from_secs(5);
/// A holder that holds nothing waits this long for its first client, then exits.
pub(super) const FIRST_CLIENT_WAIT: Duration = Duration::from_secs(10);
/// The longest socket path `sun_path` takes (108 bytes with its NUL): a longer journal folder runs unheld.
pub(super) const SUN_PATH_MAX: usize = 107;
/// A write thread behind this long while orders ride its held stage is said (once per ride): the write thread's
/// own slow step (`crate::handoff`'s `SLOW_STEP`) is the same quarter of a second.
pub(super) const RIDE_SAID_AFTER: Duration = Duration::from_millis(250);

/// What the core hands `vjl-hold`, in order.
pub(super) enum ToHold {
    /// The memfd of the stage of segment ordinal `ordinal`.
    Hold { ordinal: u64, fd: File },
    /// The journal stops; `drained`: the working files hold everything (release all), else keep all held.
    Stop { drained: bool },
}

pub(super) const HOLD: u32 = 1;
pub(super) const HELD: u32 = 2;
pub(super) const RELEASE: u32 = 3;
pub(super) const RELEASED: u32 = 4;
pub(super) const LIST: u32 = 5;
pub(super) const COUNT: u32 = 6;
pub(super) const ITEM: u32 = 7;
/// One message: `op u32` LE, four bytes of pad, `arg u64` LE.
const FRAME: usize = 16;

/// Send one frame, with `fd` riding its first byte.
pub(super) fn send_frame(
    sock: &UnixStream,
    op: u32,
    arg: u64,
    fd: Option<BorrowedFd<'_>>,
) -> io::Result<()> {
    let mut b = [0u8; FRAME];
    b[0..4].copy_from_slice(&op.to_le_bytes());
    b[8..16].copy_from_slice(&arg.to_le_bytes());
    let fds: Vec<BorrowedFd<'_>> = fd.into_iter().collect();
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !fds.is_empty() && !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the descriptor does not fit its control message",
        ));
    }
    let sent = sendmsg(sock, &[IoSlice::new(&b)], &mut control, SendFlags::NOSIGNAL)?;
    // the descriptor went with the first byte; a short send's rest is plain bytes
    (&*sock).write_all(&b[sent..])
}

/// Receive one frame and the descriptor it carried, if any. `None` at a clean end of the stream.
pub(super) fn recv_frame(sock: &UnixStream) -> io::Result<Option<(u32, u64, Option<OwnedFd>)>> {
    let mut b = [0u8; FRAME];
    let (mut got, mut fd) = (0, None);
    while got < FRAME {
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let msg = recvmsg(
            sock,
            &mut [IoSliceMut::new(&mut b[got..])],
            &mut control,
            RecvFlags::CMSG_CLOEXEC,
        )?;
        for m in control.drain() {
            if let RecvAncillaryMessage::ScmRights(fds) = m {
                for f in fds {
                    // one per frame; a second is closed here
                    if fd.is_none() {
                        fd = Some(f);
                    }
                }
            }
        }
        if msg.bytes == 0 {
            return if got == 0 {
                Ok(None)
            } else {
                Err(io::Error::new(io::ErrorKind::UnexpectedEof, "a frame cut short"))
            };
        }
        got += msg.bytes;
    }
    let op = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    Ok(Some((op, u64::from_le_bytes(b[8..16].try_into().unwrap_or_default()), fd)))
}

fn protocol(what: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// A client's link to the holder of one folder.
pub(crate) struct Link(UnixStream);

impl Link {
    pub(crate) fn connect(sock: &Path, timeout: Duration) -> io::Result<Self> {
        let s = UnixStream::connect(sock)?;
        s.set_read_timeout(Some(timeout))?;
        s.set_write_timeout(Some(timeout))?;
        Ok(Self(s))
    }

    fn ask(&self, op: u32, arg: u64, fd: Option<BorrowedFd<'_>>, answer: u32) -> io::Result<u64> {
        send_frame(&self.0, op, arg, fd)?;
        match recv_frame(&self.0)? {
            Some((got, arg, _)) if got == answer => Ok(arg),
            Some((got, ..)) => Err(protocol(format!("the holder answered {got}, not {answer}"))),
            None => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the holder went away")),
        }
    }

    /// Hold `stage`'s memfd; the holder's id for it.
    pub(crate) fn hold(&self, stage: &File) -> io::Result<u64> {
        self.ask(HOLD, 0, Some(stage.as_fd()), HELD)
    }

    pub(crate) fn release(&self, id: u64) -> io::Result<()> {
        match self.ask(RELEASE, id, None, RELEASED)? {
            got if got == id => Ok(()),
            got => Err(protocol(format!("the holder released {got}, not {id}"))),
        }
    }

    /// Every stage the holder keeps, with its id.
    pub(crate) fn list(&self) -> io::Result<Vec<(u64, File)>> {
        let n = self.ask(LIST, 0, None, COUNT)?;
        (0..n)
            .map(|_| match recv_frame(&self.0)? {
                Some((ITEM, id, Some(fd))) => Ok((id, File::from(fd))),
                other => Err(protocol(format!(
                    "the holder listed {:?}, not an item with its descriptor",
                    other.map(|(op, ..)| op)
                ))),
            })
            .collect()
    }

    /// The holder's pid (`SO_PEERCRED`).
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn peer_pid(&self) -> io::Result<u32> {
        Ok(rustix::net::sockopt::socket_peercred(&self.0)?.pid.as_raw_pid().unsigned_abs())
    }

    /// Whether the holder is still there: no EOF, no error, nothing it should not have sent. Never waits.
    pub(super) fn alive(&self) -> bool {
        let mut b = [0u8; 1];
        matches!(
            rustix::net::recv(&self.0, &mut b[..], RecvFlags::PEEK | RecvFlags::DONTWAIT),
            Err(rustix::io::Errno::AGAIN)
        )
    }
}
