//! The gatewayhub's refusals, declared once (`vike_errors::error_enum!`) in the crate the daemon and every reader
//! of its wire link:
//! - [`RefusalGatewayhub`], the ones a CLIENT decides on, sent as the refusal frame
//!   (`vike_hub_protocol::refusal::HubRefusal`, [`crate::proto::Response::Refused`]) to a client that said it reads one;
//! - [`RefusalGatewayhubTrade`], the daemon's own answers to a trade lease's open and its adapter start, which the
//!   tradehub SHOWS as the account's NOT RUNNING reason. Their frames (`Response::TradeRefused`, `Response::Error`,
//!   `AdapterReply::NotRunning`) have no id slot, so the text they carry is the refusal's `rendered()`
//!   (`error [<id>]: <text>`): every reader, an older tradehub too, shows the id with no change. Code decides on the
//!   frame's `block_word` (`vike_model::ArmingBlock`), never on this text;
//! - [`RefusalGatewayhubKeyWrite`], the daemon's refusal of a key-material write the tradehub forwards (row 1.3),
//!   sent as the refusal frame; the tradehub shows it, decides nothing on it.

use std::io;

use vike_hub_protocol::refusal::HubRefusal;
use vike_market_stream::opener::StreamOpenCapped;
use vike_model::{AccountTier, Venue};

vike_errors::error_enum! {
    /// A gatewayhub refusal a client decides on.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalGatewayhub with ids RefusalGatewayhubId {
        /// `DataOpen` met the daemon's cap of stream sessions (`crates/vike-gatewayhub/src/server/stream.rs`): a
        /// CAP, which only an operator mends. A datahub's broker and a tradehub read it as such
        /// (`vike_data::DataClientError::Cap` on every subscribe of that session) and never restart on it.
        StreamSessionsFull { cap: usize } => "gatewayhub.stream.sessions_full":
            "gatewayhub: already serving {cap} stream sessions (the daemon's cap): raise the cap or close a \
             session",
    }
}

vike_errors::error_enum! {
    /// The daemon's own refusal of a trade lease's open or of its adapter start (the module doc). A `subject` names
    /// the venue, and the account's label when it has one. A bridge's own words (a start the lane refused) are not
    /// here: they cross byte for byte.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalGatewayhubTrade with ids RefusalGatewayhubTradeId {
        /// The daemon is stopping: the open is answered with an error, and the client asks again.
        Stopping => "gatewayhub.trade.stopping": "gatewayhub: the daemon is stopping",
        /// This build carries no trade adapter for the venue (`served` is the `trade_venue=` list it advertises).
        NoAdapter { venue: Venue, served: String } => "gatewayhub.trade.no_adapter":
            "gatewayhub: no trade adapter for `{venue}` in this build (trade_venue= advertises: [{served}])",
        /// The open names an account label that does not parse.
        BadAccountLabel { error: String } => "gatewayhub.trade.bad_account_label":
            "gatewayhub: a bad account label: {error}",
        /// A paper account runs the simulator in the tradehub and never opens a lease.
        PaperTier => "gatewayhub.trade.paper_tier":
            "gatewayhub: a paper account runs the simulator and opens no trade lease",
        /// The account table could not be read (a locked or unopenable store): the account was not judged, and
        /// the client asks again.
        AccountTableUnread { subject: String } => "gatewayhub.trade.account_table_unread":
            "gatewayhub: the account table could not be read just now, so {subject} was not judged; open again \
             when the settings database reads",
        /// The account table says the account does not run; `block` is its `ArmingBlock::as_str`.
        DoesNotRun { subject: String, block: &'static str } => "gatewayhub.trade.does_not_run":
            "gatewayhub: {subject} does not run: {block}",
        /// The account table's tier is not the tier the client opened the lease at.
        TierMismatch { subject: String, tier: AccountTier, opened: AccountTier }
            => "gatewayhub.trade.tier_mismatch":
               "gatewayhub: the account table says {subject} runs at {tier:?} and the client opened it at \
                {opened:?}; refused",
        /// The venue session the daemon supervises is down and being re-established: the client asks again.
        VenueSessionDown { venue: Venue, why: String } => "gatewayhub.trade.venue_session_down":
            "gatewayhub: the {venue} venue session is down ({why}); the daemon is re-establishing it, open again \
             when it is back",
        /// The account's running adapter runs at another tier than the open asks.
        AdapterAtOtherTier { subject: String, running: AccountTier, opened: AccountTier }
            => "gatewayhub.trade.adapter_at_other_tier":
               "gatewayhub: the adapter for {subject} runs at {running:?}; it cannot be opened at {opened:?} until \
                its holder detaches",
        /// The daemon's cap of trade leases is met.
        LeasesFull { cap: usize } => "gatewayhub.trade.leases_full":
            "gatewayhub: already serving {cap} trade leases (the daemon's cap)",
        /// A live account needs the one-live-process lock, which lives in the project's state directory.
        LiveLockWithoutStateDirectory => "gatewayhub.trade.live_lock_without_state_directory":
            "gatewayhub: a live account needs the live-account lock and no project state directory is resolved; \
             refused",
        /// The mount or a declared leg is written another way than the venue's one spelling (`why` is
        /// `vike_catalog::respelled_symbol`'s words).
        SymbolRespelled { why: String } => "gatewayhub.trade.symbol_respelled": "gatewayhub: {why}",
        /// The venue session does not answer yet (`why`, the lane's words): the start is PARKED and the daemon
        /// starts it the moment the venue answers.
        StartParked { why: String, venue: Venue } => "gatewayhub.trade.start_parked":
            "{why}: the gatewayhub starts the {venue} session by itself the moment it answers, with no restart, and \
             sends nothing to the venue before",
        // The order records a trade lease publishes on its own (the daemon's lease and dispatch, this crate's link and
        // ledger): each literal is the sentence the record always carried, so its `error`, the `checked_error()`,
        // renders back to it byte for byte. A constant other crates match is its variant's `template()`.
        /// An order on an arm mounted with every order held (`vike_gatewayhub`'s `trade::adapters::orders_held`).
        OrdersHeld => outcome NotSent, "gatewayhub.trade.orders_held":
            "orders held: this venue's arm is mounted with every order refused (its order path at this tier is not \
             proven); nothing was sent",
        /// The command the venue adapter was handling when it failed: a submit may have reached the venue.
        AdapterFailed => outcome OutcomeUnknown, "gatewayhub.trade.adapter_failed":
            "gatewayhub: the venue adapter failed while handling this command (an order it was submitting may have \
             reached the venue; reconcile finds it)",
        /// A command for an account no venue adapter is running for.
        NoAdapterRunning => outcome NotSent, "gatewayhub.trade.no_adapter_running":
            "gatewayhub: no venue adapter is running for this account",
        /// A command whose adapter's dispatch thread is gone.
        AdapterGone => outcome NotSent, "gatewayhub.trade.adapter_gone":
            "gatewayhub: the venue adapter's dispatch thread is unavailable",
        /// A command while the supervised venue session is down and the daemon brings it back (`why`: why the link
        /// was called lost; `vike_gatewayhub`'s `trade::session::link::VenueLinkSupervisorState::Down`).
        LinkDown { venue: Venue, why: String } => outcome NotSent, "gatewayhub.trade.link_down":
            "gatewayhub: the {venue} venue session is down ({why}); the daemon is re-establishing it and this command \
             was NOT sent",
        /// A command after the rows said stop and the daemon gave the venue session up (`why`: what the rows said).
        LinkGaveUp { venue: Venue, why: String } => outcome NotSent, "gatewayhub.trade.link_gave_up":
            "gatewayhub: the {venue} venue session was lost and the daemon is not re-establishing it ({why}); this \
             command was NOT sent",
        /// An order verb on a session HELD because its adapter was rebuilt while `count` orders (`order_client_ids`,
        /// up to ten) were resting or in flight; `lane` is the venue's word in capitals.
        SessionHeld { venue: Venue, count: String, order_client_ids: String, lane: String } => outcome NotSent,
            "gatewayhub.trade.session_held":
            "gatewayhub: the {venue} venue session was rebuilt after a loss while {count} order(s) were resting or in \
             flight ({order_client_ids}); the rebuilt adapter cannot cancel, modify or follow them, so it takes no \
             order verb: {lane} session rebuilt; resting orders from before the outage are not manageable until the \
             bridge learns open orders; reconcile/operator action needed. This command was NOT sent",
        /// An order verb on a session HELD because its bridge never said it learned the venue's open orders, `secs`
        /// seconds after it started; `lane` is the venue's word in capitals.
        SessionUnlearned { venue: Venue, secs: u64, lane: String } => outcome NotSent,
            "gatewayhub.trade.session_unlearned":
            "gatewayhub: the {venue} bridge has not reported that it learned the venue's open orders {secs} s after \
             it started (its learning failed or is stuck: the {venue} error lines in the journal say why), so the \
             session takes no order verb: {lane} session not learned; operator action needed (clear foreign or stale \
             orders at the venue, then restart the gatewayhub to rebuild the session). This command was NOT sent",
        /// A submit the venue's order budget refused before the adapter (`vike_gatewayhub`'s
        /// `trade::dispatch::BUDGET_REFUSED_REASON`).
        BudgetExhausted => outcome NotSent, "gatewayhub.trade.budget_exhausted":
            "gatewayhub: the venue's order budget is exhausted",
        /// An order on a symbol whose grid the venue changed and the engine has not taken yet (decision 0337's
        /// rule 4: `vike_gatewayhub`'s `trade::adapters::grid_watch`): the datahub has not recorded the change, or
        /// the cells moved to it before the engine; the order is off the new grid (`why`), so it is refused before the
        /// adapter, never truncated onto either grid.
        GridMoved { venue: Venue, symbol: String, why: String } => outcome NotSent,
            "gatewayhub.trade.grid_moved":
            "gatewayhub: {venue} changed the grid of {symbol} and the engine has not taken it yet; the order {why}, \
             so nothing was sent",
        /// An order naming another venue or account than its lease; `subject` names the lease's account.
        OrderIdentityConflict { subject: String } => outcome NotSent, "gatewayhub.trade.order_identity_conflict":
            "gatewayhub: the order names another venue or account than this lease ({subject})",
        /// A submit that never left the client: the link was down, or the write failed.
        NeverSentSubmit => outcome NotSent, "gatewayhub.trade.never_sent_submit":
            "gatewayhub trade link down: the order was never sent to the gatewayhub",
        /// A submit the gatewayhub's watermark proves it never read.
        NeverReceivedSubmit => outcome NotSent, "gatewayhub.trade.never_received_submit":
            "gatewayhub trade link lost before the gatewayhub read the order: it was never executed",
        /// A submit whose frame alone exceeds the lease's up ceiling.
        TooLargeSubmit => outcome NotSent, "gatewayhub.trade.too_large_submit":
            "gatewayhub trade frame too large: the order exceeds the lease's frame ceiling and was never sent",
        /// A cancel that was not sent (the order, if live, is still resting).
        NeverSentCancel => outcome NotSent, "gatewayhub.trade.never_sent_cancel":
            "gatewayhub trade link down: the cancel was never sent; the order, if live, is still resting",
        /// A cancel the gatewayhub's watermark proves it never read.
        NeverReceivedCancel => outcome NotSent, "gatewayhub.trade.never_received_cancel":
            "gatewayhub trade link lost before the gatewayhub read the cancel; the order, if live, is still resting",
        /// A modify that was not sent (the order keeps its terms).
        NeverSentModify => outcome NotSent, "gatewayhub.trade.never_sent_modify":
            "gatewayhub trade link down: the modify was never sent; the order keeps its terms",
        /// A modify the gatewayhub's watermark proves it never read.
        NeverReceivedModify => outcome NotSent, "gatewayhub.trade.never_received_modify":
            "gatewayhub trade link lost before the gatewayhub read the modify; the order keeps its terms",
        /// A routine cancel Written to a gatewayhub that restarted before acknowledging it.
        OutcomeUnknownCancel => outcome OutcomeUnknown, "gatewayhub.trade.outcome_unknown_cancel":
            "gatewayhub restarted before acknowledging the cancel: its outcome is unknown and it was not sent again; \
             the order, if live, is still resting",
        /// A modify Written to a gatewayhub that restarted before acknowledging it.
        OutcomeUnknownModify => outcome OutcomeUnknown, "gatewayhub.trade.outcome_unknown_modify":
            "gatewayhub restarted before acknowledging the modify: its outcome is unknown and it was not sent again; \
             the order may keep its old terms",
        /// A HELD cancel the link gave up on (the lease is closed for good).
        LeaseClosedCancel => outcome NotSent, "gatewayhub.trade.lease_closed_cancel":
            "gatewayhub trade lease closed: the cancel was never sent; the order, if live, is still resting",
        /// A submit made on a lease that is closed for good.
        LeaseClosedSubmit => outcome NotSent, "gatewayhub.trade.lease_closed_submit":
            "gatewayhub trade lease closed (see the tradehub log): the order was never sent",
        /// A modify made on a lease that is closed for good.
        LeaseClosedModify => outcome NotSent, "gatewayhub.trade.lease_closed_modify":
            "gatewayhub trade lease closed (see the tradehub log): the modify was never sent; the order keeps its \
             terms",
        /// A submit carrying a number that cannot cross the wire.
        NonFiniteSubmit => outcome NotSent, "gatewayhub.trade.non_finite_submit":
            "gatewayhub trade: the order carries a non-finite number (NaN or infinity) and was never sent",
        /// A modify carrying a number that cannot cross the wire.
        NonFiniteModify => outcome NotSent, "gatewayhub.trade.non_finite_modify":
            "gatewayhub trade: the modify carries a non-finite number (NaN or infinity) and was never sent; the \
             order keeps its terms",
        /// An order carrying an attributes-wave term, on a daemon that did not advertise it reads them.
        OrderAttributesUnadvertised => outcome NotSent, "gatewayhub.trade.order_attributes_unadvertised":
            "the gatewayhub of this account predates the attributes wave's order terms \
             (`gateway_trade_order_attributes` not advertised): it would drop them and send a plain order, so \
             nothing was sent",
        /// A command made after the link thread ended, on a lease closed for good; `why` is the close's words.
        LinkClosed { addr: String, why: String } => outcome NotSent, "gatewayhub.trade.link_closed":
            "gatewayhub {addr}: trade lease closed: {why}",
        /// A command made after the link thread ended, with no close recorded.
        LinkUnavailable { addr: String } => outcome NotSent, "gatewayhub.trade.link_unavailable":
            "gatewayhub {addr}: trade link unavailable",
        /// A bridge's SYNTHETIC cancel answering the cancel of an UNKNOWN submit: it cannot tell "cancelled" from "too
        /// late, already filled, not found" there.
        SyntheticCancel => outcome OutcomeUnknown, "gatewayhub.trade.synthetic_cancel":
            "gatewayhub trade: the bridge answered the cancel of an UNKNOWN submit with its own synthetic cancel (no \
             venue time), which also means \"too late / already filled / not found\"; the order is NOT treated as \
             cancelled until the venue's own word, the lookup or reconcile says so",
    }
}

vike_errors::error_enum! {
    /// The daemon's refusal of a key-material write the tradehub forwards (`crate::proto::Request::CredentialWrite`,
    /// `crate::proto::Request::RegisterInvite`; row 1.3), sent as the refusal frame. Nothing was written on any of
    /// them, and none quotes a value.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalGatewayhubKeyWrite with ids RefusalGatewayhubKeyWriteId {
        /// This daemon resolved no settings directory for its trade lane, so it holds no store to write into.
        NoKeyStore => "gatewayhub.key_write.no_key_store":
            "gatewayhub: this daemon resolved no settings directory for its trade lane, so it writes no key: \
             nothing was written",
        /// A `CredentialWrite` on a name the tradehub's wire may not set
        /// (`vike_venues::credential_keys::is_settable_credential_key`).
        NameNotSettable { key: String } => "gatewayhub.key_write.name_not_settable":
            "gatewayhub: '{key}' is not a name the tradehub's wire may set (a data-provider key or a venue's \
             attribution code), so nothing was written",
        /// A `RegisterInvite` whose shapes the tradehub's door should have refused; `what` names the field.
        RegistrationMalformed { what: &'static str } => "gatewayhub.key_write.registration_malformed":
            "gatewayhub: the registration's {what} is malformed, so nothing was written",
        /// A `CredentialWrite` on a box with no credential store, which this daemon never creates; `remedy` is the
        /// store's creation remedy.
        NoCredentialStore { remedy: &'static str } => "gatewayhub.key_write.no_credential_store":
            "gatewayhub: this box has no credential store, and nothing here will create one: on the box, {remedy}, \
             then retry",
        /// The store refused or could not answer; `why` is its words, safe to print by construction (a key NAME, a
        /// path, a reason, never a value).
        StoreRefused { why: String } => "gatewayhub.key_write.store_refused": "{why}",
    }
}

impl From<RefusalGatewayhubKeyWrite> for HubRefusal {
    fn from(refusal: RefusalGatewayhubKeyWrite) -> Self {
        HubRefusal::new(refusal.id().word(), &refusal).with_error(refusal.checked_error())
    }
}

impl From<RefusalGatewayhub> for HubRefusal {
    fn from(refusal: RefusalGatewayhub) -> Self {
        HubRefusal::new(refusal.id().word(), &refusal).with_error(refusal.checked_error())
    }
}

/// The [`crate::proto::Response::Error`] text a client that does not read the frame is answered for `refusal`: a
/// cap carries the words an older engine classes a cap by (`vike_market_stream::legacy`), every other refusal its
/// text.
#[must_use]
pub fn older_text(refusal: HubRefusal) -> String {
    match RefusalGatewayhubId::from_number(vike_hub_protocol::catalog_id::number_of(&refusal.id)) {
        Some(RefusalGatewayhubId::StreamSessionsFull) => {
            vike_market_stream::legacy::older_cap_text(&refusal.text)
        }
        None => refusal.text,
    }
}

/// The error a refused `DataOpen` is, decided by the frame's id: the session cap is a [`StreamOpenCapped`] (the
/// stream engine then answers every subscribe with a cap), any other refusal its text. Either reads
/// `error [<id>]: <text>` (`vike_utility::errors::render_refusal`): the id is shown, never decided on.
#[must_use]
pub fn open_refused(refusal: HubRefusal) -> io::Error {
    let shown = vike_utility::errors::render_refusal(&refusal.id, &refusal.text);
    match RefusalGatewayhubId::from_number(vike_hub_protocol::catalog_id::number_of(&refusal.id)) {
        Some(RefusalGatewayhubId::StreamSessionsFull) => io::Error::other(StreamOpenCapped(shown)),
        None => io::Error::other(shown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The session cap is a cap by its id**: an open refused by it is a `StreamOpenCapped`, an older client is
    /// answered words its engine classes as a cap, and a frame whose id this build does not know is its text alone.
    #[test]
    fn the_session_cap_is_a_cap_by_its_id_for_every_reader() {
        let frame = HubRefusal::from(RefusalGatewayhub::StreamSessionsFull { cap: 3 });
        assert_eq!(frame.id, "gatewayhub.stream.sessions_full");
        let open = open_refused(frame.clone());
        assert!(open.get_ref().is_some_and(|e| e.is::<StreamOpenCapped>()), "{open}");
        assert_eq!(
            open.to_string(),
            format!("error [gatewayhub.stream.sessions_full]: {}", frame.text)
        );
        assert!(older_text(frame.clone()).starts_with(&frame.text));
        assert_ne!(older_text(frame.clone()), frame.text, "an older reader is told it is a cap");
        let unknown = HubRefusal::new("gatewayhub.newer", "words");
        assert!(
            open_refused(unknown.clone()).get_ref().is_some_and(|e| !e.is::<StreamOpenCapped>())
        );
        assert_eq!(older_text(unknown), "words");
    }

    /// **A trade refusal is shown under its id, its words unchanged after it**: what the daemon puts in a frame with
    /// no id slot is the rendered text.
    #[test]
    fn a_trade_refusal_renders_its_id_before_its_unchanged_words() {
        let refusal = RefusalGatewayhubTrade::TierMismatch {
            subject: "bybit account `main`".into(),
            tier: AccountTier::Demo,
            opened: AccountTier::Live,
        };
        assert_eq!(refusal.id(), RefusalGatewayhubTradeId::TierMismatch);
        assert_eq!(
            refusal.rendered(),
            "error [gatewayhub.trade.tier_mismatch]: gatewayhub: the account table says bybit account `main` runs \
             at Demo and the client opened it at Live; refused"
        );
        let parked =
            RefusalGatewayhubTrade::StartParked { why: "ibkr: refused".into(), venue: Venue::Ibkr };
        assert!(
            parked.to_string().starts_with("ibkr: refused: the gatewayhub starts the ibkr session")
        );
    }

    /// **Every order record a lease publishes renders back to its words** (decision 0319): each variant built at the
    /// edges its holes take has a `checked_error()`, and its `Display` is the sentence the record always carried, so
    /// its event states that `error` alone, with no words (SPEC_NO_TEXT §5).
    #[test]
    fn every_lease_order_refusal_renders_back_to_its_words() {
        let renders = |r: &RefusalGatewayhubTrade| {
            let code = r.checked_error();
            assert!(code.is_some(), "{r:?} does not render back to {:?}", r.to_string());
            code
        };
        for (r, words) in [
            (
                RefusalGatewayhubTrade::NeverSentSubmit,
                "gatewayhub trade link down: the order was never sent to the gatewayhub",
            ),
            (
                RefusalGatewayhubTrade::NeverReceivedSubmit,
                "gatewayhub trade link lost before the gatewayhub read the order: it was never executed",
            ),
            (
                RefusalGatewayhubTrade::TooLargeSubmit,
                "gatewayhub trade frame too large: the order exceeds the lease's frame ceiling and was never sent",
            ),
            (
                RefusalGatewayhubTrade::NeverSentCancel,
                "gatewayhub trade link down: the cancel was never sent; the order, if live, is still resting",
            ),
            (
                RefusalGatewayhubTrade::NeverReceivedCancel,
                "gatewayhub trade link lost before the gatewayhub read the cancel; the order, if live, is still \
                 resting",
            ),
            (
                RefusalGatewayhubTrade::NeverSentModify,
                "gatewayhub trade link down: the modify was never sent; the order keeps its terms",
            ),
            (
                RefusalGatewayhubTrade::NeverReceivedModify,
                "gatewayhub trade link lost before the gatewayhub read the modify; the order keeps its terms",
            ),
            (
                RefusalGatewayhubTrade::OutcomeUnknownCancel,
                "gatewayhub restarted before acknowledging the cancel: its outcome is unknown and it was not sent \
                 again; the order, if live, is still resting",
            ),
            (
                RefusalGatewayhubTrade::OutcomeUnknownModify,
                "gatewayhub restarted before acknowledging the modify: its outcome is unknown and it was not sent \
                 again; the order may keep its old terms",
            ),
            (
                RefusalGatewayhubTrade::LeaseClosedCancel,
                "gatewayhub trade lease closed: the cancel was never sent; the order, if live, is still resting",
            ),
            (
                RefusalGatewayhubTrade::LeaseClosedSubmit,
                "gatewayhub trade lease closed (see the tradehub log): the order was never sent",
            ),
            (
                RefusalGatewayhubTrade::LeaseClosedModify,
                "gatewayhub trade lease closed (see the tradehub log): the modify was never sent; the order keeps \
                 its terms",
            ),
            (
                RefusalGatewayhubTrade::NonFiniteSubmit,
                "gatewayhub trade: the order carries a non-finite number (NaN or infinity) and was never sent",
            ),
            (
                RefusalGatewayhubTrade::NonFiniteModify,
                "gatewayhub trade: the modify carries a non-finite number (NaN or infinity) and was never sent; the \
                 order keeps its terms",
            ),
        ] {
            renders(&r);
            assert_eq!(r.to_string(), words);
        }
        for (r, words) in [
            (
                RefusalGatewayhubTrade::OrdersHeld,
                "orders held: this venue's arm is mounted with every order refused (its order path at this tier is \
                 not proven); nothing was sent",
            ),
            (
                RefusalGatewayhubTrade::AdapterFailed,
                "gatewayhub: the venue adapter failed while handling this command (an order it was submitting may \
                 have reached the venue; reconcile finds it)",
            ),
            (
                RefusalGatewayhubTrade::NoAdapterRunning,
                "gatewayhub: no venue adapter is running for this account",
            ),
            (
                RefusalGatewayhubTrade::AdapterGone,
                "gatewayhub: the venue adapter's dispatch thread is unavailable",
            ),
            (
                RefusalGatewayhubTrade::BudgetExhausted,
                "gatewayhub: the venue's order budget is exhausted",
            ),
            (
                RefusalGatewayhubTrade::OrderAttributesUnadvertised,
                "the gatewayhub of this account predates the attributes wave's order terms \
                 (`gateway_trade_order_attributes` not advertised): it would drop them and send a plain order, so \
                 nothing was sent",
            ),
            (
                RefusalGatewayhubTrade::SyntheticCancel,
                "gatewayhub trade: the bridge answered the cancel of an UNKNOWN submit with its own synthetic cancel \
                 (no venue time), which also means \"too late / already filled / not found\"; the order is NOT \
                 treated as cancelled until the venue's own word, the lookup or reconcile says so",
            ),
        ] {
            renders(&r);
            assert_eq!(r.to_string(), words);
        }
        for text in ["", "127.0.0.1:7400", "bybit account `main`", "ЖЁЛТЫЙ {x} \"q\"\n"] {
            let conflict = RefusalGatewayhubTrade::OrderIdentityConflict { subject: text.into() };
            renders(&conflict);
            assert_eq!(
                conflict.to_string(),
                format!(
                    "gatewayhub: the order names another venue or account than this lease ({text})"
                )
            );
            let closed = RefusalGatewayhubTrade::LinkClosed { addr: text.into(), why: text.into() };
            renders(&closed);
            assert_eq!(
                closed.to_string(),
                format!("gatewayhub {text}: trade lease closed: {text}")
            );
            let down = RefusalGatewayhubTrade::LinkUnavailable { addr: text.into() };
            renders(&down);
            assert_eq!(down.to_string(), format!("gatewayhub {text}: trade link unavailable"));
            let respelled = RefusalGatewayhubTrade::SymbolRespelled { why: text.into() };
            renders(&respelled);
            assert_eq!(respelled.to_string(), format!("gatewayhub: {text}"));
        }
        use vike_utility::errors::FailureOutcome;
        assert_eq!(
            RefusalGatewayhubTradeId::AdapterFailed.failure_outcome(),
            FailureOutcome::OutcomeUnknown
        );
        assert_eq!(
            RefusalGatewayhubTradeId::SyntheticCancel.failure_outcome(),
            FailureOutcome::OutcomeUnknown
        );
        assert_eq!(
            RefusalGatewayhubTradeId::NeverSentSubmit.failure_outcome(),
            FailureOutcome::NotSent
        );
        assert_eq!(
            RefusalGatewayhubTradeId::BudgetExhausted.failure_outcome(),
            FailureOutcome::NotSent
        );
    }
}
