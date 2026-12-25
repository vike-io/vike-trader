//! A scripted venue that HOLDS BACK its answer to one kind of request after the session's first, for the tests of the
//! exec actor's own non-blocking reads (`crate::transport::connection::live_grids`'s grid read, a `ProtoOASymbolByIdReq`
//! after the handshake's; `tests/offline/execution_close.rs`'s positions read, a `ProtoOAReconcileReq` after the
//! connect's seed).
//!
//! Every request is answered by `serve::script_reply` at once, as any fake does, except a request of the held type
//! after the first: its answer waits until the test releases it ([`AnswerHold::release`]) and then echoes the request's
//! envelope id, as the venue does. The serve loop reads with a short timeout so it can write the released answer between
//! two requests without a second writer on the socket. One connection is served.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::transport::connection::stream::EofStream;
use crate::transport::framing::{self, FrameReader};
use crate::transport::proto::ProtoMessage;

use super::fake::AccountsScript;
use super::serve::script_reply;

/// The test's hand on the venue: the held answer goes out when released.
pub struct AnswerHold {
    release: Sender<()>,
}

impl AnswerHold {
    /// Write the held answer now (and answer every later request of the held type at once).
    pub fn release(&self) {
        let _ = self.release.send(());
    }
}

/// Serve the first connection on `listener` as the module doc says, holding requests of payload type `held`.
pub(super) fn spawn_answer_hold(
    listener: TcpListener,
    seen: Arc<Mutex<Vec<u32>>>,
    held: u32,
) -> AnswerHold {
    let (release, released) = mpsc::channel();
    thread::Builder::new()
        .name("fake-ctrader-answer-hold".into())
        .spawn(move || {
            if let Ok((stream, _peer)) = listener.accept() {
                serve_answer_hold(stream, &seen, held, &released);
            }
        })
        .expect("spawn fake ctrader-answer-hold");
    AnswerHold { release }
}

fn serve_answer_hold(
    stream: TcpStream,
    seen: &Mutex<Vec<u32>>,
    held_type: u32,
    released: &Receiver<()>,
) {
    stream.set_read_timeout(Some(Duration::from_millis(50))).ok();
    let mut writer = stream.try_clone().expect("clone fake stream");
    let (eof_stream, eof) = EofStream::new(stream);
    let mut reader = FrameReader::new(eof_stream);
    let mut answer = |msg: &ProtoMessage, message_id: &str| -> bool {
        script_reply(msg, AccountsScript::OneDemo, false).into_iter().all(|(reply_type, body)| {
            let frame = framing::encode(reply_type, &body, message_id);
            writer.write_all(&frame).is_ok() && writer.flush().is_ok()
        })
    };
    let (mut asked, mut held, mut open) = (0_u32, None::<ProtoMessage>, false);
    loop {
        if !open && released.try_recv().is_ok() {
            open = true;
        }
        if open && let Some(msg) = held.take() {
            let echoed = msg.client_msg_id.clone().unwrap_or_default();
            if !answer(&msg, &echoed) {
                return;
            }
        }
        match reader.next_frame() {
            Ok(Some(msg)) => {
                seen.lock().expect("seen lock").push(msg.payload_type);
                if msg.payload_type == held_type {
                    asked += 1;
                    if asked > 1 && !open {
                        held = Some(msg);
                        continue;
                    }
                }
                if !answer(&msg, "srv") {
                    return;
                }
            }
            Ok(None) => {
                if eof.load(Ordering::SeqCst) {
                    return;
                }
            }
            Err(_) => return,
        }
    }
}
