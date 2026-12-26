//! **The pass check: the ONE seam the door asks whose a request is.** Every `/mcp` request carries a pass in
//! `Authorization: Bearer`; [`PassCheck::caller`] says whose it is, or the door answers 401. A pass in the address
//! (`/mcp/<pass>`) is no pass: only a local pass rode there, and the door takes none (decision 0320's amendment of
//! 2026-12-13). The door runs row 10.3's `vike_hub_protocol::pass::LiveJudge`, rebuilt when
//! the settings store commits (`crate::accesshub_cli`'s `live_judge`), so a pass whose key left
//! `config.accesshub_pass_issuers` is refused from the next request. A `/v1/ws` connection's pass is its first message
//! ([`PassCheck::ws_pass`]), checked under that route's shorter life; the door then admits it once
//! (`vike_hub_protocol::pass::ReplayLog`, `crate::ws`). A page's device confirmation carries one more
//! ([`PassCheck::device_pass`], `crate::device`), which alone may name a device key and a code.

use std::time::{SystemTime, UNIX_EPOCH};

use vike_hub_protocol::pass::{Caller, LiveJudge, MCP_PATH, Pass, RefusalPass, Route};

/// Whose pass a request carries.
pub trait PassCheck: Send + Sync {
    /// Whether the check holds a key to verify a pass with: a public door does not start without one.
    fn has_keys(&self) -> bool;

    /// The caller the pass of a request to `path` names: on `/mcp` the `Authorization` header's value
    /// (`authorization`), on `/mcp/<pass>` none. `None`: the request is refused 401 and reaches no session.
    fn caller(&self, authorization: Option<&str>, path: &str) -> Option<Caller>;

    /// The pass a `/v1/ws` connection's first message carries, checked for that route (a life of at most
    /// `vike_hub_protocol::pass::WS_LIFETIME_S`); the door admits it once after this.
    ///
    /// # Errors
    /// The rule it breaks.
    fn ws_pass(&self, pass: &str) -> Result<Pass, RefusalPass>;

    /// The pass a page's `/v1/device/confirm` carries, checked for that route (row 11.3: its `dev` and `user_code`
    /// required, a life of at most `vike_hub_protocol::pass::WS_LIFETIME_S`); the door admits it once after this. A
    /// check that serves no confirmation refuses every one.
    ///
    /// # Errors
    /// The rule it breaks.
    fn device_pass(&self, _pass: &str) -> Result<Pass, RefusalPass> {
        Err(RefusalPass::Signature)
    }
}

/// The door's clock, in Unix seconds: what every pass check is judged at.
pub(crate) fn now_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
}

impl PassCheck for LiveJudge {
    fn has_keys(&self) -> bool {
        self.current().has_keys()
    }

    fn caller(&self, authorization: Option<&str>, path: &str) -> Option<Caller> {
        if path != MCP_PATH {
            return None;
        }
        let checked = self.current().bearer(authorization, now_s());
        // The refusal's words name a rule and a key id, never the pass.
        checked
            .map_err(|refusal| tracing::debug!("accesshub: a pass refused: {}", refusal.rendered()))
            .ok()
            .map(|pass| pass.caller)
    }

    fn ws_pass(&self, pass: &str) -> Result<Pass, RefusalPass> {
        self.current().check(pass, Route::Ws, now_s())
    }

    fn device_pass(&self, pass: &str) -> Result<Pass, RefusalPass> {
        self.current().check(pass, Route::DeviceConfirm, now_s())
    }
}
