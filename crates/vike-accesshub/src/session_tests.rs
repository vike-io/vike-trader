//! A session's bounds without a network: its pipe takes [`PIPE_LINES`] lines its server has not read and no more, and
//! its user's place lives exactly as long as its server's thread.

use std::time::Duration;

use super::*;
use crate::door::PerUser;

/// **A server that reads nothing fills its pipe, then every line is refused and nothing more is queued**: a request
/// past the bound is answered `Full` and leaves no waiter behind; the session holds its user's one place until its
/// server's thread ends, and gives it back then.
#[test]
fn a_stalled_servers_pipe_takes_its_bound_and_its_users_place_ends_with_its_thread() {
    let users = PerUser::new(1, 1);
    let hold = users.enter("alice").expect("alice's one place");
    let (end, ended) = mpsc::channel::<()>();
    let caller = Caller { sub: "alice".to_string(), tariff: None };
    let session = Session::serving(caller, hold, move |_reader, _writer| {
        let _ = ended.recv(); // reads no line until the test lets it end
        Ok(())
    })
    .expect("a session");

    for n in 0..PIPE_LINES {
        assert!(session.send(b"{}\n".to_vec()).is_ok(), "line {n} fits in the pipe");
    }
    assert!(matches!(session.send(b"{}\n".to_vec()), Err(Unsent::Full)), "the pipe is full");
    assert!(matches!(session.request("7", b"{}\n".to_vec()), Sent::Full), "so is a request");
    assert!(lock(&session.waiters).by_id.is_empty(), "the refused request left no waiter");
    assert!(users.enter("alice").is_none(), "the running server holds alice's place");

    drop(end);
    let until = Instant::now() + Duration::from_secs(10);
    while users.enter("alice").is_none() {
        assert!(Instant::now() < until, "the ended server's thread never gave alice's place back");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(session.send(b"{}\n".to_vec()), Err(Unsent::Gone)), "its server ended");
}
