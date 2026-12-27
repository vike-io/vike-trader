//! The preview-token store: what a preview was issued for, single use, expiring, and bound to it.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use vike_tradehub_client::wire::CommandWire;

use super::PREVIEW_WINDOW;
#[cfg(doc)]
use super::Server;
#[cfg(doc)]
use vike_client::verbs;

/// WHAT a preview was issued FOR.
///
/// ⚠ It became an enum when the surface grew a write that is not a node command. `delete_series`
/// removes stored history through a datahub; there is no `CommandWire` for it and there must not
/// be — `vike_client::verbs`'s vocabulary is the trade REPL's and the MCP surface's ONE construction
/// site for NODE commands, and widening it to carry a store operation would put a verb in it that
/// the REPL has no business spelling.
///
/// The alternative — a second token store beside [`PendingPreviews`] — was rejected for the reason
/// that module's doc gives about the roster: two stores means two windows, two single-use rules and
/// two binding compares, and the day they disagree is the day a token confirms something it did not
/// preview.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum PreviewIntent {
    /// A node command — orders and node lifecycle alike, through `vike_client::verbs`.
    Node(Box<CommandWire>),
    /// A stored-series DELETION, through a datahub. See [`DeleteIntent`].
    Delete(DeleteIntent),
    /// A strategy file SAVED into the backtest daemon's folder. See [`SaveIntent`].
    Save(SaveIntent),
    /// A file of the user's home SAVED or DELETED through the backtest daemon's file service. See [`HomeIntent`].
    Home(HomeIntent),
}

/// The `save_home_file` and `delete_home_file` tools' intent: WHICH path, WHICH text (by its sha256; `None` for a
/// delete), and what the home held there when the preview read it.
///
/// ⚠ `held` is part of the intent, as [`SaveIntent`]'s `before`: the confirm reads again and acts on nothing when the
/// home no longer holds what the preview showed. `None` is a preview that could not read it: its token fires on
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HomeIntent {
    pub(super) path: String,
    pub(super) sha256: Option<String>,
    pub(super) held: Option<Held>,
}

/// What the user's home holds at a path, as a home-file preview read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Held {
    /// Nothing there: a save creates it. An empty folder reads so too (the daemon lists a missing folder as an empty
    /// one), which neither write touches: a delete removes a file or a run, and a save never writes over a folder.
    Nothing,
    /// A file there, its text's sha256 and size.
    Text { sha256: String, bytes: usize },
    /// What a read does not answer: a folder that lists entries (`bytes` `None`: a saved run's, for one) or a file
    /// bigger than a read answers (`bytes` its size, as the read's refusal names it).
    Unread { bytes: Option<u64> },
}

/// The `save_strategy_file` tool's intent: WHICH file, WHICH text (by its sha256), and what the daemon's folder held
/// at that file when the preview read it.
///
/// ⚠ `before` is part of the intent, so a token writes only over what its preview SHOWED: the confirm reads the
/// folder again and refuses a file someone saved since (the desktop's Studio edits the same folder). `None` is a
/// preview that could not read the folder, and its token fires on nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SaveIntent {
    pub(super) file: String,
    pub(super) sha256: String,
    pub(super) before: Option<Before>,
}

/// What the backtest daemon's strategies/ folder holds at a save's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Before {
    /// No file there: the save creates it.
    Absent,
    /// A file there, its text's sha256 and size: the save replaces it whole.
    Text { sha256: String, bytes: usize },
}

/// The `delete_series` tool's intent: WHICH series, and under WHICH provenance assertion.
///
/// ⚠ `produced_by` is part of the INTENT and not a side condition, so a token previewed under one
/// assertion cannot confirm a delete under another — which is the whole point of binding a token to
/// what it previewed, applied to the one argument that decides what actually goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DeleteIntent {
    pub(super) kind: String,
    pub(super) venue: String,
    pub(super) symbol: Option<String>,
    pub(super) group: Option<String>,
    pub(super) interval: Option<String>,
    pub(super) produced_by: String,
}

/// A preview that was issued and not yet consumed by a confirming call.
pub(super) struct PendingPreview {
    pub(super) intent: PreviewIntent,
    pub(super) issued: Instant,
    /// **The node's ACCOUNT-SET digest as it stood when this preview was taken.**
    ///
    /// A confirm compares the node's CURRENT value against this one and refuses on a difference:
    /// a preview describes a routing decision, and a routing decision made against a set that has
    /// since changed describes a node that no longer exists. `Some(0)` when the node published
    /// none — an older node, or one with no accounts — and two `Some(0)`s compare equal, which is
    /// the pre-field behaviour exactly.
    ///
    /// ⚠ **`None` means the node could not be ASKED, and it is a different fact from any answer
    /// it could have given.** This was a `u64` that folded a failed read into `0`, and the fold
    /// was not merely imprecise — it made the guard's verdict depend on WHEN visibility was lost
    /// rather than on whether the set moved. See [`Server::node_accounts_epoch`].
    pub(super) accounts_epoch: Option<u64>,
}

/// The bounded preview-token store — single use, expiring, and BOUND to the command it previewed.
///
/// ⚠ **THE TOKEN IS NOT A SECRET, and does not need to be.** This is a stdio server: the only party
/// that can send it a request is the agent already holding both ends of the pipe, so there is no
/// third party to withhold it from (behind a door the store is one user's, [`PreviewTokens`]). What a token proves is that a preview HAPPENED FOR THIS EXACT
/// COMMAND — it encodes a sequence, not an authorization. Guessing a token before any preview finds
/// an empty store; guessing a live one to confirm a DIFFERENT command fails the binding compare in
/// [`Server::call_tool`]. That is the whole property, and a counter delivers it.
///
/// ⚠ The store is bounded by pruning on every issue, not by a cap: an agent that previews without
/// ever confirming would otherwise grow it for the life of the process.
#[derive(Default)]
pub(super) struct PendingPreviews {
    pub(super) by_token: std::collections::BTreeMap<String, PendingPreview>,
    pub(super) next: u64,
}

/// Do two commands express the SAME INTENT — everything the agent specified, ignoring the
/// `order_client_id`?
///
/// ⚠ The id MUST be excluded, and finding out why is what the first version of this gate got wrong:
/// [`verbs::fill_order_client_id`] mints a fresh id on EVERY call, so a preview and its confirm can
/// never carry the same one and an exact compare rejected every confirm — `submit_order` would have
/// been permanently unusable through this surface.
///
/// Excluding it costs nothing, because the confirming call does not execute the command it rebuilt:
/// it executes the STORED one. So the id that reaches the venue is the id the preview displayed and
/// the node dry-ran, which is a stronger property than comparing it would have been.
pub(super) fn same_intent(a: &PreviewIntent, b: &PreviewIntent) -> bool {
    fn without_id(c: &PreviewIntent) -> PreviewIntent {
        let mut c = c.clone();
        if let PreviewIntent::Node(cmd) = &mut c {
            match cmd.as_mut() {
                CommandWire::Submit(o) => o.order_client_id = String::new(),
                // An order list's legs are minted the same way, one id each, so each is excluded the same way.
                CommandWire::OrderList(l) => {
                    l.legs.iter_mut().for_each(|leg| leg.order_client_id = None);
                }
                // A combo's one id is minted the same way, so it is excluded the same way.
                CommandWire::Combo(c) => c.order_client_id = None,
                _ => {}
            }
        }
        c
    }
    // ⚠ A DELETE intent is compared WHOLE — there is no minted field to exclude, and every one of
    // its parts changes what goes: the four identity dimensions AND the provenance assertion.
    without_id(a) == without_id(b)
}

/// **A session's preview tokens, behind a handle**: the [`PendingPreviews`] its previews issue into and its confirms
/// take from. A session owns its own (the stdio server, the desktop's chat). A door hands ONE to every session of
/// one user (`Server::sharing_previews`), because a client that keeps no MCP session gets a new session per call
/// there, and a confirm in a session that never saw its preview found an empty store: no save could be confirmed.
///
/// ⚠ Never one handle for two users: a token is no secret ([`PendingPreviews`]), so the store being the user's own
/// is the only thing between one user's token and another's confirm.
#[derive(Clone, Default)]
pub struct PreviewTokens(Arc<Mutex<PendingPreviews>>);

impl PreviewTokens {
    pub(super) fn lock(&self) -> MutexGuard<'_, PendingPreviews> {
        vike_utility::mutex::lock(&self.0)
    }

    /// [`PendingPreviews::issue`].
    pub(super) fn issue(&self, intent: PreviewIntent, accounts_epoch: Option<u64>) -> String {
        self.lock().issue(intent, accounts_epoch)
    }

    /// [`PendingPreviews::take`].
    pub(super) fn take(&self, token: &str) -> Option<PendingPreview> {
        self.lock().take(token)
    }

    /// No token here can still be confirmed (none issued, or each past its window): a door drops the handle.
    pub fn idle(&self) -> bool {
        self.lock().by_token.values().all(|p| p.issued.elapsed() > PREVIEW_WINDOW)
    }
}

impl PendingPreviews {
    /// Mint a token for `intent` and remember the binding.
    pub(super) fn issue(&mut self, intent: PreviewIntent, accounts_epoch: Option<u64>) -> String {
        self.by_token.retain(|_, p| p.issued.elapsed() <= PREVIEW_WINDOW);
        self.next += 1;
        let token = format!("pv-{}", self.next);
        self.by_token.insert(
            token.clone(),
            PendingPreview { intent, issued: Instant::now(), accounts_epoch },
        );
        token
    }

    /// Consume a token. REMOVES before the caller executes, which is what makes it single-use even
    /// against a duplicated call. An EXPIRED entry is still returned and consumed — the caller
    /// reports the expiry distinctly, exactly as `PendingConfirms::take` does.
    pub(super) fn take(&mut self, token: &str) -> Option<PendingPreview> {
        self.by_token.remove(token)
    }
}
