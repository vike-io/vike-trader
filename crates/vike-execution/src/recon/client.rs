//! The venue-facing report seam (`ReconcileClient`). Impure (REST I/O) in real venues;
//! `ReconcileClientFake` is the offline test double. `run_pass` composes fetch → diff → resolve so a
//! golden fixture and the live `ReconcileManager` exercise the identical path.
//!
//! A failed BALANCE read and a failed MASS-STATUS read are typed ([`ReconcileFetchError`]) because a caller decides
//! on them, by the [`FailureOutcome`] and never by the text: the startup credential probe tells a refused key from a
//! venue that said "not now", and the reconcile manager skips a pass that was never attempted
//! ([`FailureOutcome::NotSent`]: the gatewayhub's NOT READY) instead of counting a failed fetch. The three per-kind
//! reads stay `String`: nothing decides on them alone (the default [`ReconcileClient::fetch_mass_status`] carries
//! their words as an unclassified failure).

use vike_model::{CommissionSchedule, FillReport, OrderStatusReport, PositionStatusReport};
use vike_utility::errors::FailureOutcome;

use super::diff::diff;
use super::journal_view::ReconcileJournalView;
use super::resolve::{PitFn, ReconcileAdoptContext, resolve};
use super::types::{ReconcileLocalView, ReconcilePassOutcome, ReconcilePolicy};

/// An atomic, point-in-time bundle of all three reconcile report kinds (the mass-status
/// snapshot). A venue whose API exposes a genuine single-call snapshot can
/// override [`ReconcileClient::fetch_mass_status`] to return orders + positions + fills read together,
/// giving the pass cross-report consistency (no per-report skew from three separate round-trips).
/// The DEFAULT trait impl composes the three separate fetches.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReconcileMassStatus {
    pub orders: Vec<OrderStatusReport>,
    pub positions: Vec<PositionStatusReport>,
    pub fills: Vec<FillReport>,
}

/// **A failed venue read, typed for the caller that decides on it**: `outcome` is what the failure means, set by
/// the bridge from ITS OWN classification (its typed error's kind, the venue's code table first), and `text` the
/// words a person reads. For a read, `Refused` is the venue's final no (a refused key, a request
/// it will never answer) and every other word is "no verdict yet, a later ask may pass".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileFetchError {
    pub outcome: FailureOutcome,
    pub text: String,
}

impl ReconcileFetchError {
    #[must_use]
    pub fn new(outcome: FailureOutcome, text: impl Into<String>) -> Self {
        Self { outcome, text: text.into() }
    }

    /// A failure the read holds only as TEXT, which no code classified: `Refused`, the posture of an unrecognized
    /// venue code (`vike_bridge_core::transport::ErrorKind::Unknown` is terminal), so a reader keeps the strict
    /// verdict.
    #[must_use]
    pub fn unclassified(text: impl Into<String>) -> Self {
        Self::new(FailureOutcome::Refused, text)
    }
}

impl std::fmt::Display for ReconcileFetchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.text)
    }
}

impl std::error::Error for ReconcileFetchError {}

/// Blocking REST report fetch. Called on the reconcile thread, never the fold thread.
pub trait ReconcileClient: Send {
    fn fetch_order_status_reports(&self, since: i64) -> Result<Vec<OrderStatusReport>, String>;
    fn fetch_fill_reports(&self, since: i64) -> Result<Vec<FillReport>, String>;
    fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String>;

    /// Absolute account balance/cash truth (venue quote currency). Default `Ok(None)` = venue
    /// doesn't surface it / not wired — keeps the trait back-compatible and any un-wired client inert.
    fn fetch_balance(&self) -> Result<Option<f64>, ReconcileFetchError> {
        Ok(None)
    }

    /// The venue's live account-actual commission schedule (commission model 3/5) — the maker/taker rate the
    /// account is really charged (deribit: the mounted instrument's rate), fetched over the same
    /// signed transport. Default `Ok(None)` = not wired for this venue → the caller keeps the
    /// static [`vike_venues::commission_schedule_for`] default (fail-soft). Overridden by
    /// binance/bybit/okx/deribit; the enrichment hook (`vike_tradehub_core::resolve_commission_schedule`) prefers
    /// a live `Some` over the static default.
    fn fetch_commission_rates(&self) -> Result<Option<CommissionSchedule>, String> {
        Ok(None)
    }

    /// **WHICH ACCOUNT this client's key trades, as the VENUE names it** — the answer
    /// `vike_secrets::AccountRow::venue_account_id` is for, and the one thing the credential store
    /// cannot supply for a venue whose key is an opaque HMAC string.
    ///
    /// Default `Ok(None)` = not wired for this venue, exactly like [`Self::fetch_commission_rates`] above.
    /// A bridge's `BookIdentityRule::Undeterminable` row says only that *an authenticated call*
    /// could answer; this is that call, once a venue has one.
    ///
    /// # ⚠ THE ONE VALUE ON THIS TRAIT THAT MAY BE CACHED, and the rule is IMMUTABILITY
    ///
    /// An account's id does not change for the life of a key. A balance changes every second and a
    /// commission schedule changes when a tariff does — so those two hit the network on EVERY call, and
    /// must keep doing so:
    ///
    /// * [`Self::fetch_balance`] is what the startup preflight probes with, and it is how a REFUSED
    ///   or EXPIRED key is discovered (a bybit key answering *Your api key has expired* degraded
    ///   that venue to paper). Caching it would silently retire that check;
    /// * [`Self::fetch_commission_rates`] feeds a live commission schedule that a tariff change moves.
    ///
    /// # ⚠ …and a cache cannot answer before the first fetch
    ///
    /// By design: **whichever call pulls the venue's account body first populates it**. On binance
    /// that body is `/api/v3/account` — already fetched by `fetch_balance` at every startup
    /// preflight and by `fetch_commission_rates` at every live mount — so recording the account costs NO
    /// extra request. On okx nothing fetches `/api/v5/account/config` at all, so the first call
    /// here is a genuinely new request and the cache saves only the repeats.
    ///
    /// The cache lives as long as the CLIENT, which is rebuilt at every mount: a session sees one
    /// fetch at most, and every restart re-asks — which is what keeps an expired key discoverable.
    fn fetch_account_identity(&self) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// **Tell this client the account's engine admitted `symbol`** (decision 0173), so the next
    /// pass reads that symbol's orders, positions and fills too, not only the one the client was
    /// built on. `symbol` is in the ENGINE's spelling (binance and aster `.P` for the perpetual
    /// lane; bybit the bare symbol).
    ///
    /// **DEFAULT no-op**: a venue whose reports already span the whole account (or one this
    /// feature has not reached) has nothing to learn, and its passes read exactly what they read
    /// before. A client that overrides it keeps an append-only, bounded list (the bridges' shared
    /// `vike_bridge_core::reconcile_admitted::ReconcileAdmittedSymbols`) behind `&self` and ignores a symbol it cannot hold (another
    /// lane's spelling, the mounted symbol, a 17th). Idempotent, and it never fetches: it may be
    /// called from a thread that must not wait on a venue.
    ///
    /// ⚠ A client that overrides it must read each admitted symbol with the request shape it
    /// already uses for the mounted one, and fail the WHOLE fetch when any read fails: the restore
    /// planner reads an order a successful report lacks as gone.
    fn admit_symbol(&self, symbol: &str) {
        let _ = symbol;
    }

    /// **Tell this client the engine GAVE `symbol` BACK** (`Engine::unadmit_symbol`, decision 0205): the
    /// next pass stops reading it and its place in the bounded list is free for the next admission. The twin of
    /// [`Self::admit_symbol`], in the same spelling, with the same properties: **DEFAULT no-op**, idempotent,
    /// never fetches, may be called from a thread that must not wait on a venue; a symbol the client never held
    /// is ignored.
    ///
    /// ⚠ Forwarded by hand, like `admit_symbol`: a wrapper that omits it inherits the no-op, and the released
    /// slot stays taken in the client, so the NEXT symbol the engine admits is the one nothing reads (the
    /// list is full, `ReconcileAdmittedSymbols::admit` refuses a 17th) and a restart then holds its resting orders.
    fn forget_symbol(&self, symbol: &str) {
        let _ = symbol;
    }

    /// **The lease that asked the last read has ended, and another one is asking now** (a link flap, a restart of
    /// the tradehub alone, a takeover): a reply to the old lease may never have been folded, so nothing this client
    /// holds until "the node finished with that read" will be confirmed. The gatewayhub's reconcile worker calls it
    /// ahead of the new lease's first read (`crates/vike-gatewayhub/src/trade/recon.rs`'s module doc). The client
    /// itself outlives the lease and cannot see a connection.
    ///
    /// **DEFAULT no-op**: a client that keeps no read cursor has nothing to give up. Idempotent, and it never
    /// fetches. OANDA's fill floor is the one override (`crates/bridges/oanda/src/reconcile/mod.rs`'s `FillRead`).
    fn lease_ended(&self) {}

    /// **The admitted symbols this client has been told about**, in the engine's spelling: the ones its
    /// next fetch reads (beyond the mounted symbol). The manager stamps each pass with it
    /// (`crate::ReconcileReports::admitted_symbols`), because the restore planner reads an order a
    /// successful report lacks as gone, and may only do so for a symbol the report spans.
    ///
    /// **DEFAULT `None`** = this client keeps no such list (its reports span what the engine serves, or
    /// the venue admits no symbol on demand): the restore step then judges the engine's symbols as it
    /// always did. `Some` is a CLAIM and an empty list is one ("told nothing"): an implementation
    /// answers only with symbols its fetch really reads, including after the daemon behind it was
    /// replaced, and never blocks (it is read twice per pass, around the fetch).
    fn admitted_symbols(&self) -> Option<Vec<String>> {
        None
    }

    /// **Does this client's open-order read LIST the venue's trigger orders** (stop, stop-limit,
    /// take-profit, and the conditional/algo orders some venues keep on a read of their own)? The
    /// KIND twin of [`Self::admitted_symbols`] (decision 0174 is the symbol claim): the restore
    /// planner reads an order a successful report lacks as absent, and for a symbol it can check the
    /// pass's scope, but for a KIND it cannot tell "not resting" from "resting where this client does
    /// not look" (okx keeps a stop on `orders-algo-pending`, a read apart from `orders-pending`).
    ///
    /// **DEFAULT `false`** = no claim, the safe side: `plan_restore` does not declare a restored
    /// order of a trigger kind absent on this client's silence, it HOLDS it. `true` is a CLAIM that
    /// the open-order read lists every trigger kind the venue's `submit` can place as a resting
    /// order, and it is made only where code proves it: the bridge conformance harness
    /// (`crates/vike-bridge-core/tests/bridge_conformance.rs`'s resting-kind row) parses a venue row
    /// of each such kind through the bridge's own parser and demands a live report carrying the order client id.
    /// Static: it fetches nothing and never blocks.
    fn lists_trigger_orders(&self) -> bool {
        false
    }

    /// A single atomic snapshot of orders + positions + fills as of `since`. The DEFAULT impl
    /// COMPOSES the three existing fetches in the order the driver runs them (orders → fills →
    /// positions), so a venue with no atomic endpoint returns the same reports, and the first fetch
    /// error short-circuits with the same words a separate fetch would have surfaced, as an
    /// unclassified failure ([`ReconcileFetchError::unclassified`]: a failed fetch, never a skipped pass). A venue
    /// with a real point-in-time bulk endpoint MAY override this; no current venue does (the gatewayhub's client
    /// overrides it with the same composition, to keep its NOT READY typed). Never change the compose order — it
    /// is what makes the default provably equivalent to separate fetches.
    fn fetch_mass_status(&self, since: i64) -> Result<ReconcileMassStatus, ReconcileFetchError> {
        let orders =
            self.fetch_order_status_reports(since).map_err(ReconcileFetchError::unclassified)?;
        let fills = self.fetch_fill_reports(since).map_err(ReconcileFetchError::unclassified)?;
        let positions =
            self.fetch_position_status_reports().map_err(ReconcileFetchError::unclassified)?;
        Ok(ReconcileMassStatus { orders, positions, fills })
    }
}

/// One reconcile pass: fetch all three report kinds, diff against local (+ optional journal
/// three-way cross-check), resolve per policy. `generate_missing_orders` becomes [`resolve`]'s
/// [`ReconcileAdoptContext`], built HERE because this composition point holds both halves it needs (this
/// pass's fill reports + the local seen-trade-id set); `false` passes `None`. `client`'s reports are keyed in
/// `local`'s registry's table.
pub fn run_pass(
    client: &dyn ReconcileClient,
    since: i64,
    local: &ReconcileLocalView,
    journal: Option<&ReconcileJournalView>,
    policy: &ReconcilePolicy,
    pit: Option<PitFn>,
    generate_missing_orders: bool,
) -> Result<ReconcilePassOutcome, String> {
    let orders = client.fetch_order_status_reports(since)?;
    let fills = client.fetch_fill_reports(since)?;
    let positions = client.fetch_position_status_reports()?;
    let fill_order_ids: std::collections::HashSet<_> =
        fills.iter().map(|f| &f.venue_order_id).collect();
    let adopt = generate_missing_orders.then_some(ReconcileAdoptContext {
        pass_fill_order_ids: &fill_order_ids,
        seen_trade_ids: local.seen_trade_ids,
    });
    let divergences = diff(&orders, &fills, &positions, local, journal);
    Ok(resolve(divergences, local.orders.sessions(), policy, pit, adopt))
}

/// Offline test double — returns canned reports and ignores the `since` it is asked for.
///
/// Compiled only under `cfg(test)` or this crate's `test-support` feature, which only a
/// DEV-dependency edge may turn on, so no shipped reconcile path can be handed one.
#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
pub struct ReconcileClientFake {
    pub orders: Vec<OrderStatusReport>,
    pub fills: Vec<FillReport>,
    pub positions: Vec<PositionStatusReport>,
    pub balance: Option<f64>,
}

#[cfg(any(test, feature = "test-support"))]
impl ReconcileClient for ReconcileClientFake {
    fn fetch_order_status_reports(&self, _since: i64) -> Result<Vec<OrderStatusReport>, String> {
        Ok(self.orders.clone())
    }
    fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<FillReport>, String> {
        Ok(self.fills.clone())
    }
    fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
        Ok(self.positions.clone())
    }
    fn fetch_balance(&self) -> Result<Option<f64>, ReconcileFetchError> {
        Ok(self.balance)
    }
}

/// Offline test double for a venue call stalled at a stop: its orders fetch sets `entered`, then
/// blocks (polling every 5 ms) until `release` is set, and answers nothing. Gated like
/// [`ReconcileClientFake`].
#[cfg(any(test, feature = "test-support"))]
pub struct ReconcileClientStalling {
    pub entered: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub release: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(any(test, feature = "test-support"))]
impl ReconcileClient for ReconcileClientStalling {
    fn fetch_order_status_reports(&self, _since: i64) -> Result<Vec<OrderStatusReport>, String> {
        use std::sync::atomic::Ordering;
        self.entered.store(true, Ordering::SeqCst);
        while !self.release.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        Ok(Vec::new())
    }
    fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<FillReport>, String> {
        Ok(Vec::new())
    }
    fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recon::resolve::resolve_tests::ext_fill;
    use std::collections::HashSet;

    #[test]
    fn run_pass_composes_fetch_diff_resolve() {
        let client = ReconcileClientFake { fills: vec![ext_fill("t1")], ..Default::default() };
        let orders =
            crate::execution_engine::OrderRegistry::<vike_order_sessions::OrderSessions>::default()
                .into_face();
        let seen = HashSet::new();
        let pos = indexmap::IndexMap::new();
        let local = ReconcileLocalView {
            venue: "binance",
            orders: &orders,
            seen_trade_ids: &seen,
            positions: &pos,
            quantity_tolerance: 1e-9,
            cash: crate::recon::ReconcileLocalCash::default(),
        };
        let recon =
            run_pass(&client, 0, &local, None, &ReconcilePolicy::default(), None, false).unwrap();
        assert_eq!(recon.events.len(), 2);
    }

    /// A venue whose ORDER report fails (`"boom"`) while its fills and positions read empty.
    struct FailingOrders;
    impl ReconcileClient for FailingOrders {
        fn fetch_order_status_reports(
            &self,
            _since: i64,
        ) -> Result<Vec<OrderStatusReport>, String> {
            Err("boom".to_string())
        }
        fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<FillReport>, String> {
            Ok(Vec::new())
        }
        fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn run_pass_propagates_fetch_error() {
        let orders =
            crate::execution_engine::OrderRegistry::<vike_order_sessions::OrderSessions>::default()
                .into_face();
        let seen = HashSet::new();
        let pos = indexmap::IndexMap::new();
        let local = ReconcileLocalView {
            venue: "binance",
            orders: &orders,
            seen_trade_ids: &seen,
            positions: &pos,
            quantity_tolerance: 1e-9,
            cash: crate::recon::ReconcileLocalCash::default(),
        };
        let err =
            run_pass(&FailingOrders, 0, &local, None, &ReconcilePolicy::default(), None, false)
                .unwrap_err();
        assert_eq!(err, "boom");
    }

    #[test]
    fn fake_client_reports_balance() {
        let c = ReconcileClientFake { balance: Some(1234.5), ..Default::default() };
        assert_eq!(c.fetch_balance().unwrap(), Some(1234.5));
    }

    #[test]
    fn default_fetch_balance_is_none() {
        // a trait object with no override returns None
        let c = ReconcileClientFake::default();
        assert_eq!(c.fetch_balance().unwrap(), None);
    }

    #[test]
    fn default_fetch_commission_rates_is_none() {
        // an un-wired client is fee-inert → the caller keeps the static default (fail-soft).
        let c = ReconcileClientFake::default();
        assert_eq!(c.fetch_commission_rates().unwrap(), None);
    }

    fn ext_order(order_client_id: &str) -> OrderStatusReport {
        OrderStatusReport {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            venue_order_id: "v1".into(),
            order_client_id: Some(vike_order_sessions::test_support::key(order_client_id)),
            side: 1,
            order_type: vike_model::OrderType::Limit,
            qty: 1.0,
            filled_qty: 0.0,
            average_price: 0.0,
            status: vike_model::OrderStatus::Accepted,
            timestamp: 1,
            price: None,
            trigger_price: None,
            trail: None,
            trail_percent: None,
        }
    }

    fn ext_position() -> PositionStatusReport {
        PositionStatusReport {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            position_side: vike_model::events::PositionSide::Both,
            qty: 2.0,
            average_price: 100.0,
            timestamp: 3,
            margin_mode: Default::default(),
            isolated_margin: None,
            delta: None,
            collateral_rate: None,
        }
    }

    /// The default `fetch_mass_status` bundles EXACTLY the reports the three separate fetches
    /// return (the inert-by-default guarantee: composing the same three reads).
    #[test]
    fn default_mass_status_composes_the_three_fetches() {
        let client = ReconcileClientFake {
            orders: vec![ext_order("c1")],
            fills: vec![ext_fill("t1")],
            positions: vec![ext_position()],
            balance: None,
        };
        let mass = client.fetch_mass_status(0).unwrap();
        assert_eq!(mass.orders, client.fetch_order_status_reports(0).unwrap());
        assert_eq!(mass.fills, client.fetch_fill_reports(0).unwrap());
        assert_eq!(mass.positions, client.fetch_position_status_reports().unwrap());
    }

    /// A fetch error short-circuits the composed default with the same `Err` a separate fetch
    /// would surface (order report failure here).
    #[test]
    fn default_mass_status_propagates_fetch_error() {
        assert_eq!(
            FailingOrders.fetch_mass_status(0).unwrap_err(),
            ReconcileFetchError::new(FailureOutcome::Refused, "boom"),
            "a failed fetch, never a skipped pass"
        );
    }

    /// A venue that OVERRIDES `fetch_mass_status` (a real atomic snapshot endpoint) is used
    /// verbatim — the override wins over the default composition.
    #[test]
    fn overridden_mass_status_is_used() {
        struct AtomicVenue;
        impl ReconcileClient for AtomicVenue {
            // The three separate fetches return EMPTY — proving the override, not the compose
            // path, is what supplies the bundle.
            fn fetch_order_status_reports(
                &self,
                _since: i64,
            ) -> Result<Vec<OrderStatusReport>, String> {
                Ok(Vec::new())
            }
            fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<FillReport>, String> {
                Ok(Vec::new())
            }
            fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
                Ok(Vec::new())
            }
            fn fetch_mass_status(
                &self,
                _since: i64,
            ) -> Result<ReconcileMassStatus, ReconcileFetchError> {
                Ok(ReconcileMassStatus {
                    orders: vec![ext_order("atomic")],
                    positions: vec![ext_position()],
                    fills: vec![ext_fill("atomic")],
                })
            }
        }
        let mass = AtomicVenue.fetch_mass_status(0).unwrap();
        assert_eq!(mass.orders.len(), 1);
        assert_eq!(mass.fills.len(), 1);
        assert_eq!(mass.positions.len(), 1);
        assert_eq!(
            mass.orders[0].order_client_id,
            Some(vike_order_sessions::test_support::key("atomic"))
        );
        // The default composition would have returned an empty bundle.
        assert!(AtomicVenue.fetch_order_status_reports(0).unwrap().is_empty());
    }
}
