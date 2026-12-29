//! `observe_decode` — the observe wire's REVERSE codec: one pushed [`crate::wire::CoreSnapshotWire`] back into
//! the [`vike_execution::CoreSnapshot`] every desktop panel renders.
//!
//! The forward projection (`CoreSnapshot` → `CoreSnapshotWire`) is `crates/vike-tradehub/src/publish.rs`'s
//! `project`. This is its inverse, beside the wire types it mirrors, so a wire field and its decode land in one
//! crate's tests. Charts render too: the daemon ships a bounded bar tail (`CoreSnapshotWire::bars`, ~300
//! closed bars and the forming candle per mounted series), which [`wire_to_core`] rebuilds into the core's bar cache so the
//! desktop's `sync_from_core` drives the candlestick engine exactly like a local core.
//!
//! The desktop's observe bridge (`crates/vike-app-core/src/backend/observe_bridge.rs`'s `spawn_bridge`) calls
//! [`wire_to_core`] on every new frame; the CLI and MCP read `CoreSnapshotWire` directly and never build a
//! `CoreSnapshot`. It moved here from `vike-app-core` (D56 of the top-layer plan, the owner's 2026-11-17
//! ruling), which is why this crate links `vike-execution`, with its default `runtime` feature off: the read
//! model is unconditional there, and the async runtime stays out of every thin client's tree.
//!
//! History: this mapping lived unexercised in the GUI shell's `main.rs` (`vike-app` then — the CI-excluded GUI
//! binary) until it moved down into `vike-app-core` so it finally ran in a gate — the forward projection was
//! CI-tested while this inverse was not, and a hand-maintained Debug-spelling fallback meant a newly added
//! `vike_model::OrderStatus` variant silently rendered as terminal `Rejected` in the observer. The exhaustive
//! round-trip test (no-wildcard `match` over every variant, `observe_decode_tests.rs`'s `all_order_statuses`) turns
//! that silent drift into a compile/test failure. The Debug spelling itself went with protocol 6: no node that wrote
//! it can connect.

use vike_model::{Named, Venue};
use vike_order_sessions::OrderSessions;

/// **The reader's ONE order table** (the observe typed-wire spec's §2.6): every order key of every frame this process
/// reads off a tradehub is parsed into it (`crate::observe_stream::decode_response`, the one-shot replies), so two keys
/// of this process compare by number, an id from outside (an argv id, an Ack's) is looked up in it before it is
/// compared, and an edge that prints a frame prints inside it. The desktop's order dispatch parses into the same table
/// (`crates/vike-desktop/src/app_setup.rs`). A hub's numbers never reach it: a frame carries keys as their text.
///
/// Built with `test-support` it is the process's TEST table (`vike_order_sessions::test_support::table`, the same process-wide
/// table of the same shape), so a test's `key("c-1")` and a key a frame was read into are one table's.
#[cfg(not(feature = "test-support"))]
#[must_use]
pub fn reader_sessions() -> std::sync::Arc<OrderSessions> {
    static TABLE: std::sync::LazyLock<std::sync::Arc<OrderSessions>> =
        std::sync::LazyLock::new(std::sync::Arc::default);
    std::sync::Arc::clone(&TABLE)
}

/// The reader's one order table, built with `test-support`: the process's test table (the doc of the other build's).
#[cfg(feature = "test-support")]
#[must_use]
pub fn reader_sessions() -> std::sync::Arc<OrderSessions> {
    vike_order_sessions::test_support::table()
}

/// A wire order status (read once by the wire's reader, `vike_model::Named<OrderStatus>`: the FSM word) as the
/// desktop's read model holds it: a
/// status this build does not read (a newer node's) is warned and treated as NOT terminal, `Submitted`, the observe
/// typed-wire spec's §4.4 rule: hiding an order that still rests (no ✕, left out of Cancel all) is the dangerous side,
/// and the node's door refuses a cancel of an order that is finished.
pub fn map_order_status(s: &Named<vike_model::OrderStatus>) -> vike_model::OrderStatus {
    s.get().unwrap_or_else(|| {
        tracing::warn!(status = %s, "observe: unknown wire order status; treating as not terminal (Submitted)");
        vike_model::OrderStatus::Submitted
    })
}

/// Wire position → core `PositionView`. The wire carries the display-relevant subset and the source that
/// priced it (`mark_source`: a word this build does not know, or none from a node that predates the key,
/// reads as `None`, not priced); the inert margin-mode carriers (`margin_mode`/`isolated_margin`) default
/// to their off-path values (`Cross`/`None`). The side is the node's
/// `PositionSide` `Display` word read back by the model's own reader, a word outside the three warned and
/// shown as the one-way `Both` leg rather than dropped: the row still carries its signed size.
pub fn map_position(p: &crate::wire::PositionViewWire) -> vike_execution::PositionView {
    use vike_model::events::PositionSide;
    let position_side = p.position_side.get().unwrap_or_else(|| {
        tracing::warn!(
            position_side = %p.position_side,
            "observe: unknown wire position side; showing it as the one-way BOTH leg"
        );
        PositionSide::Both
    });
    vike_execution::PositionView {
        venue: p.venue.to_string().into(),
        symbol: p.symbol.into(),
        position_side,
        size: p.size,
        average_price: p.average_price,
        unrealized: p.unrealized,
        // The read model has no word for a source this build cannot name: it reads as not priced, as before.
        mark_source: p.mark_source.and_then(|s| s.get()),
        leverage: p.leverage,
        liquidation_price: p.liquidation_price,
        margin_mode: vike_model::MarginMode::Cross,
        isolated_margin: None,
        // The gate's lot; a node that predates the key sends none, read as no lot (the raw reading).
        lot: p.lot,
        // Each live mount's share; a node that predates the key sends none, read as no mount holding the row.
        shares: p.shares.clone(),
    }
}

/// Wire order → core `OrderView`.
///
/// ⚠ An order with no wire `account` maps to `account: None`, which `OrderView::account` reads as
/// "the venue's default account" and cannot spell as "unknown": a node that predates the key sends
/// its labelled orders without it, so they look like default-account orders, and the only tell that
/// a node names its orders' accounts is that its venue blocks carry a `tier` (`VenueBlockWire::tier`
/// ships only in node releases that also send the order's `account`).
///
/// So a reader that attributes orders to accounts has to check the tell first: on a node whose blocks
/// carry no `tier`, an order's account is UNKNOWN wherever its venue has more than one block, and
/// `None` there must not be read as the default account. The check belongs to the consumer — this
/// function sees one order at a time and the tell lives on the venue blocks.
///
/// **The row's identities were read ONCE by the wire's reader** (decision 0317's one parse at the door): its venue
/// (`Named<Venue>`), its symbol interned, its id a key of the table the frame was read into ([`reader_sessions`], the
/// desktop's one table, which its order dispatch parses into too, so an Ack's id and a row's are one table's keys). A row on a
/// venue this build does not know (a newer node's) is KEPT, its venue `Named::Unknown`: shown by its word and equal to
/// no venue this build names (the observe typed-wire spec's §4.4), never dropped; its engine block is not shown
/// ([`map_venue_block`]: its key routes nothing), so no window attributes the order.
pub fn map_order(o: &crate::wire::OrderViewWire) -> vike_execution::OrderView {
    vike_execution::OrderView {
        order_client_id: o.order_client_id,
        venue: o.venue,
        // The account the order rests in, as the node said it. A label this client's grammar refuses is kept as
        // itself by the wire's reader (never the default account), and it is never ATTRIBUTED (M-9 of the final
        // review, slice B): [`unreadable_accounts`] lists it (and the block of the engine it rests in, whose key
        // carries it), and `crates/vike-order-entry/src/dispatch/mod.rs`'s `orders_name_their_account` refuses to
        // attribute any order of a venue with an account this client cannot read; the order stays listed.
        account: o.account.filter(|l| !l.is_default()),
        symbol: o.symbol,
        side: o.side,
        qty: o.qty,
        order_type: o.order_type.clone(),
        price: o.price,
        trigger_price: o.trigger_price,
        status: map_order_status(&o.status),
        venue_order_id: o.venue_order_id.clone(),
        filled_qty: o.filled_qty,
        average_fill_price: o.average_fill_price,
        // The word a node sent; an unknown (newer) word reads as no label, never a guess.
        data_delay: o.data_delay.and_then(|d| d.get()),
        error: o.error.clone(),
        // In-process only (`OrderView::pending_price`): the wire carries none.
        pending_price: None,
        trail: o.trail,
        limit_offset: o.limit_offset,
        // The resting order's readings (the wire carries the model's types); absent is `None`, and a node that
        // predates them sends none.
        attributes: o.attributes,
        trail_percent: o.trail_percent,
        adjust: o.adjust,
        release: o.release.as_ref().map(|r| model_release(r, o.symbol, None)),
        display_quantity: o.display_quantity,
        // The per-owner law's readings: a node that predates them sends neither, read as a plain operator order.
        reduce_only: o.reduce_only,
        mount: o.mount,
    }
}

/// A wire release as the model's: its price condition on the symbol the wire names, else on the order's own
/// (`own_symbol`), read on `venue` (`None`: the order's own venue); a venue this build's roster does not hold (a newer
/// node's) reads as `None`, as an unknown delay word does.
fn model_release(
    r: &crate::wire::OrderReleaseViewWire,
    own_symbol: vike_marketdata::Symbol,
    venue: Option<&Named<Venue>>,
) -> vike_model::OrderRelease {
    use crate::wire::OrderReleasePriceWire;
    vike_model::OrderRelease {
        at: r.at,
        price: r.price.map(|p| {
            let (level, side) = match p {
                OrderReleasePriceWire::Above(level) => {
                    (level, vike_model::OrderReleasePriceSide::Above)
                }
                OrderReleasePriceWire::Below(level) => {
                    (level, vike_model::OrderReleasePriceSide::Below)
                }
            };
            vike_model::OrderReleasePrice {
                symbol: r.symbol.unwrap_or(own_symbol),
                level,
                side,
                venue: venue.and_then(Named::get),
            }
        }),
    }
}

/// Wire held order (a bracket exit, or an order held until its release) → core `OrderHeldView` (a `vike_execution`
/// crate-root type like the rest of the read model). The account as [`map_order`] reads it; the release's price
/// condition on the symbol the wire names, else on the order's own, and on the venue the row's
/// `release_venue` reading names (a held row's venue rides beside its release, never inside it), else the
/// order's own; its terms as [`map_order`] reads a resting order's, and its identities read once as it reads them (a
/// venue this build does not know is kept, `Named::Unknown`).
pub fn map_held(h: &crate::wire::OrderHeldViewWire) -> vike_execution::OrderHeldView {
    let release = h.release.as_ref().map(|r| model_release(r, h.symbol, h.release_venue.as_ref()));
    vike_execution::OrderHeldView {
        order_client_id: h.order_client_id,
        venue: h.venue,
        symbol: h.symbol,
        side: h.side,
        qty: h.qty,
        order_type: h.order_type.clone(),
        price: h.price,
        trigger_price: h.trigger_price,
        parent_order_id: h.parent_order_id,
        // As [`map_order`]: a label this build cannot read is kept as itself, never the default account.
        account: h.account.filter(|l| !l.is_default()),
        release,
        // The twin alone, as the wire carries it (protocol 6): a display edge puts it into words.
        waiting_says: h.waiting_says.clone().map(std::sync::Arc::new),
        attributes: h.attributes,
        trail_percent: h.trail_percent,
        adjust: h.adjust,
        display_quantity: h.display_quantity,
        reduce_only: h.reduce_only,
        mount: h.mount,
    }
}

/// Wire per-venue block → core `VenueBlock`. The heavy internals stay core-side, so the
/// GUI-irrelevant fields default: `balance_mode` = `Delta` (matching `CoreSnapshot::empty`),
/// `commission_schedule` = `None`, an empty multiplier grid with a 1.0 default; `margin_ratio` is
/// recomputed from the wired `margin_used`/`equity`.
///
/// **THE DOOR where the block's routing key becomes the core's typed key** ([`crate::wire::block_key`], read once by the
/// wire's reader as an `AccountNamed`). `None`, with a warning naming the key, for a key this build cannot read (a newer node's
/// venue, a label off the grammar): a `VenueBlock` is an ENGINE's block and its key routes orders, so no stand-in key
/// is invented for it. Only the block list loses it, never silently: [`build_portfolio`] lists its account in
/// `Portfolio::unreadable_accounts` ([`unreadable_accounts`]), which makes its venue fail-closed for attribution (M-9:
/// an order of an account this client cannot read arrives naming none, spelled like the default account's). The
/// frame's totals are the node's own, and an account the node does NOT run still reaches the panels through
/// [`map_not_running`], which keeps any account it is told (`AccountNamed::Unknown`).
///
/// The block's venue was read by the wire's reader too (`Named<Venue>`): a venue this build does not know is a block it
/// does not show, as before the field was typed. Every node writes the key from the same venue (an older node's key IS
/// the venue word, `block_key`), so that block's key is unreadable as well and listed.
pub fn map_venue_block(v: &crate::wire::VenueBlockWire) -> Option<vike_execution::VenueBlock> {
    use vike_model::accounts::account_keys::AccountNamed;
    let key = crate::wire::block_key(v);
    let (AccountNamed::Known(route_key), Named::Known(venue)) = (&key, v.venue) else {
        // Once per process: every frame carries the block again.
        static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::warn!(key = %key.word(), venue = %v.venue, "observe: a block under a key this build cannot read is not shown");
        }
        return None;
    };
    let route_key = *route_key;
    Some(vike_execution::VenueBlock {
        // What the GUI's mint stamps for this account (decision 0270). A code or a shape this build
        // cannot read is "not said": the mint then stamps `00` and the full shape.
        account_code: v.account_code,
        // A shape the model cannot mint (`OrderClientIdShape::is_mintable`) is not said: `OrderClientIdPlan::new` panics on it,
        // so a node's word must not reach it unchecked.
        order_client_id_shape: v.order_client_id_shape.filter(|s| s.is_mintable()),
        venue,
        // WHICH ACCOUNT this block is, as the node said it (`VenueBlockWire::account`). The wire
        // gained the label and the route key in the account-routing stage; this bridge dropped
        // both until the Trade window needed them, so a two-account node rendered as two blocks
        // claiming to be their venue's sole account. The KEY says which account the block is
        // (above); a label this build's grammar refuses beside a key it reads is dropped rather
        // than guessed at, as an older node's absent label reads.
        account: v.account.filter(|l| !l.is_default() && !crate::wire::label_unreadable(l)),
        // An older node sends no key; `block_key` renders the venue and the label it sent, which for its single
        // account is the bare venue it would have keyed it by.
        route_key,
        // The node publishes no stand-in's block (`vike-tradehub`'s `publish.rs` keeps them off the frame).
        stand_in: false,
        // What the account's engine trades, primary first, and its tier. Empty and `None` both
        // mean "not said" (an older node): an absent list stays an empty `symbol`
        // (`VenueBlock::trades` answers `false` for every symbol), never one invented from the
        // snapshot's own primary market. The tier rides as its WORD (decision 0091 §3); THIS is
        // the edge where it becomes a tier, through the one strict parser (decision 0129), and a
        // word it refuses is "not said" — drawn `MODE ?`, never PAPER.
        symbol: v.symbols.first().map(ToString::to_string).unwrap_or_default(),
        extra_symbols: v.symbols.iter().skip(1).map(ToString::to_string).collect(),
        tier: block_tier(v.tier.as_ref()),
        balance: v.balance,
        realized_pnl: v.realized_pnl,
        commissions_paid: v.commissions_paid,
        funding_paid: v.funding_paid,
        balance_mode: vike_execution::BalanceMode::Delta,
        equity: v.equity,
        unrealized: v.unrealized,
        missing_prices: v.missing_prices,
        margin_used: v.margin_used,
        free_buying_power: v.free_buying_power,
        margin_ratio: if v.equity > 0.0 { v.margin_used / v.equity } else { 0.0 },
        commission_schedule: None,
        trading_state: v.trading_state,
        // The node's folded status, as the wire read it: `None` from an older node or for a cause this build
        // cannot name (`VenueBlockWire::trading_status`).
        trading_status: v.trading_status,
        // The node's non-default rows (decision 0170), so the ticket sizes like the node's gate. A
        // kind this build does not know is left out here and listed by `unknown_contract_kinds`, so
        // the preview refuses to size that symbol instead of reading the default.
        contract_values: std::sync::Arc::new(
            v.contract_values
                .iter()
                .filter_map(|row| {
                    let kind = row.kind.get()?;
                    Some((
                        row.symbol.to_string(),
                        vike_model::ContractValue { kind, per_unit: row.per_unit }.folded(),
                    ))
                })
                .collect(),
        ),
        contract_value_default: vike_model::ContractValue::default(),
        // The node's capability, read verbatim; an older node's absent key is `false`.
        admits_symbols: v.admits_symbols,
        // The node's conversion-rate table (decision 0183, phase 1), read verbatim: an absent key is an
        // empty table, which is every account without a symbol quoted in another currency. A rate that is
        // not a positive number is shown as STALE (never folded to a usable one the way a degenerate
        // contract value is above): an observer that cannot trust a rate must say so, not hide it.
        quote_rates: v
            .quote_rates
            .iter()
            .map(|r| vike_execution::QuoteRateView {
                currency: vike_execution::Interned::from(r.currency.word()),
                rate: r.rate,
                as_of_ms: r.as_of_ms,
                stale: r.stale || !(r.rate.is_finite() && r.rate > 0.0),
                held: r.held,
            })
            .collect(),
        quote_rates_in: vike_execution::Interned::from(group_word(v.quote_rates_in.as_ref())),
        // The node's currency group (decision 0183, item 13), read verbatim: an absent key is the
        // dollar group, which is what a node that predates the field had.
        ledger_currency: vike_execution::Interned::from(group_word(v.ledger_currency.as_ref())),
        // The node's word that the ledger currency is only an assumed USD, read verbatim (absent = false).
        currency_assumed: v.currency_assumed,
        colliding_fills_refused: 0,
        commissions_unconverted: 0,
        commissions_at_stale_rate: 0,
        positions: v.positions.iter().map(map_position).collect(),
    })
}

/// A currency group's word as the read model keys it: `""` for the dollar group (`None`).
fn group_word(asset: Option<&vike_model::Asset>) -> &str {
    asset.map_or("", vike_model::Asset::word)
}

/// **Every account the frame names that this build cannot read**, each once, as received (`AccountNamed`, never
/// refused): a block whose key [`map_venue_block`] could not type, and an order whose wire label this build's grammar
/// refuses (the wire's reader keeps it as itself, `crate::wire::label_unreadable`). `Portfolio::unreadable_accounts`
/// carries them, and a venue with one attributes no order to any window
/// (`vike_order_entry::dispatch::orders_name_their_account`). Empty, and allocated never, on a frame this build reads
/// whole: every node of the same build.
pub fn unreadable_accounts(
    w: &crate::wire::CoreSnapshotWire,
) -> Vec<vike_model::accounts::account_keys::AccountNamed> {
    use vike_model::accounts::account_keys::AccountNamed;
    let blocks = w
        .venues
        .iter()
        .map(crate::wire::block_key)
        .filter(|key| !matches!(key, AccountNamed::Known(_)));
    let orders = w.orders.iter().filter_map(|o| {
        let label = o.account.as_ref()?;
        crate::wire::label_unreadable(label)
            .then(|| crate::wire::account_named(&o.venue, Some(label)))
    });
    let mut unreadable: Vec<AccountNamed> = Vec::new();
    for account in blocks.chain(orders) {
        if !unreadable.contains(&account) {
            unreadable.push(account);
        }
    }
    unreadable
}

/// Wire portfolio slice → core `Portfolio`. `equity_total` is the wire's cross-venue aggregate;
/// the scalar fields (`equity`/`realized_pnl`/`commissions_paid`/`funding_paid`) mirror the PRIMARY venue
/// (`venues[0]`), exactly as `vike_core::snapshot::build` populates them (NOT summed); `margin_used_total`
/// and `missing_prices_total` ARE cross-venue sums. `margin_used_total` adds the PRIMARY currency group
/// only, as `vike_core::snapshot::build` does and as the wire's `equity_total` is; the other groups are
/// `Portfolio::ledger_totals`, folded from the blocks.
///
/// ⚠ The primary group is the key the node STATES (`CoreSnapshotWire::primary_currency`), never the first block's:
/// the frame carries the newest block of each account, so after the primary account restarted the first
/// block is another engine's and may be in another currency. The portfolio keeps the stated key
/// (`Portfolio::primary_currency_stated`) so every total and report built on it agrees with the node's.
pub fn build_portfolio(w: &crate::wire::CoreSnapshotWire) -> vike_execution::Portfolio {
    let primary = w.venues.first();
    let primary_currency = w.primary_currency;
    vike_execution::Portfolio {
        equity: primary.map(|v| v.equity).unwrap_or(0.0),
        equity_total: w.equity_total,
        realized_pnl: primary.map(|v| v.realized_pnl).unwrap_or(0.0),
        commissions_paid: primary.map(|v| v.commissions_paid).unwrap_or(0.0),
        funding_paid: primary.map(|v| v.funding_paid).unwrap_or(0.0),
        // Naive fold, NOT `.sum()`: std's float `Sum` empty identity is `-0.0`, so an EMPTY
        // venues list (the pre-first-frame `CoreSnapshotWire::empty()` "connecting" state) would
        // yield a `-0.0` here where `CoreSnapshot::empty`'s `Portfolio::default()` holds `+0.0`.
        // The fold starts at `+0.0` (bit-identical to `.sum()` for every non-empty list —
        // `margin_used` is never `-0.0`), keeping the observer's placeholder bit-identical to
        // the local core's. (`vike_core::snapshot::build`'s own `.sum()` site never sees an empty list:
        // it always has at least the primary engine's venue.)
        margin_used_total: w
            .venues
            .iter()
            .filter(|v| v.ledger_currency == primary_currency)
            .fold(0.0, |accumulator, v| accumulator + v.margin_used),
        // 0.0 = UNKNOWN, deliberately. `VenueBlockWire` carries no per-engine `seed_cash` and
        // `CoreSnapshotWire` carries no total, so there is nothing honest to map here; inventing one
        // would let `Portfolio::drawdown_curve` read as a real capital base on the observe path.
        // Nothing downstream of this decode divides by it: the drawdown latch runs in the REMOTE
        // core (against its own seeds) and `vike_alerting`'s `RuleTrigger::Drawdown` is mounted
        // only by `vike-tradehub`, which builds its snapshots locally via `vike_core::snapshot::build`.
        // The observe client is a read-only GUI. If a wire seed is ever added, map it here.
        capital_base: 0.0,
        missing_prices_total: w.venues.iter().map(|v| v.missing_prices).sum(),
        balances_by_asset: Vec::new(),
        // A block under a key this build cannot read is in no row ([`map_venue_block`]); its account is listed below.
        venues: w.venues.iter().filter_map(map_venue_block).collect(),
        // ⚠ FAIL-CLOSED, never silent (M-9 of the final review, slice B): every account the frame names that this
        // build cannot read, a block's key or an order's label, so its venue's orders are attributed to no window.
        unreadable_accounts: unreadable_accounts(w),
        primary_currency_stated: Some(vike_execution::Interned::from(group_word(
            primary_currency.as_ref(),
        ))),
        // The wire carries no group curve: the push alert that reads them is mounted only by `vike-tradehub`,
        // which builds its snapshots locally, never through this decode.
        group_curves: Vec::new(),
    }
}

/// A wire tier (read once by the wire's reader through `vike_model::AccountTier`'s strict parser, decision 0129) as the
/// read model holds it. Absent is `None` ("the node did not say"), never PAPER; so is a word this build does not know,
/// which the read model has no word for (a surface that holds the frame shows it, `Named::Unknown`).
pub fn map_tier(tier: Option<&Named<vike_model::AccountTier>>) -> Option<vike_model::AccountTier> {
    tier.and_then(Named::get)
}

/// A block's tier as the read model holds it (the observe typed-wire spec's §4.4): absent is `None`, "not said"; a
/// tier word this build does not read is still a tier SAID, and its PRESENCE is the tell that the node names each
/// order's account (`vike_order_entry::dispatch::orders_name_their_account`), so it is kept, as `Live`, the reading
/// `VenueBlockWire::tier` names for wherever safety is at stake: the read model has no word for it, and reading it as
/// `None` would leave a multi-account venue's orders unattributed. Warned once per process.
fn block_tier(tier: Option<&Named<vike_model::AccountTier>>) -> Option<vike_model::AccountTier> {
    let tier = tier?;
    Some(tier.get().unwrap_or_else(|| {
        static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::warn!(%tier, "observe: a block's tier word this build does not know reads as live");
        }
        vike_model::AccountTier::Live
    }))
}

/// One account the node says it does NOT run, and why (decision 0156), back into the core's read
/// model. The reason is the row's one wording ([`crate::wire::ArmingNotRunningViewWire::say`]): the node's word
/// under its id, with what lies behind it where the node says (`adapter
/// failed` covers a lease another client holds, a version skew and a refused key alike). A venue this
/// client's roster does not have, or a label it cannot parse (a newer node), is kept as received
/// (`AccountNamed::Unknown`, owner ruling 2026-11-12), never dropped: the row is still shown, under
/// the route key its venue and label render, which is the wire's own `route_key`.
pub fn map_not_running(
    key: vike_errors::HubKey,
    n: &crate::wire::ArmingNotRunningViewWire,
) -> vike_execution::ArmingNotRunningView {
    vike_execution::ArmingNotRunningView {
        account: crate::wire::account_named(&n.venue, n.account.as_ref()),
        tier: map_tier(n.tier.as_ref()),
        reason: n.say(key),
        // Already typed by the wire's reader: a word this build does not know arrives as `AdapterFailed`.
        block: n.block_word,
        // `say` put the id in `reason`, so it is shown once.
        refusal_id: None,
    }
}

/// Decode one emulated order off the wire (decision 0275). The account as [`map_order`] reads it, and its identities
/// read once as it reads them (a venue this build does not know is kept, `Named::Unknown`); a peg anchor this build
/// cannot read drops the peg, never the row. A kind word this build cannot name (a newer node's) is `None`, never
/// another kind.
pub fn map_emulated(e: &crate::wire::OrderEmulationViewWire) -> vike_execution::OrderEmulationView {
    vike_execution::OrderEmulationView {
        id: e.id,
        venue: e.venue,
        // As [`map_order`]: a label this build cannot read is kept as itself, never the default account.
        account: e.account.filter(|l| !l.is_default()),
        symbol: e.symbol,
        side: e.side,
        qty: e.qty,
        kind: e.kind.get(),
        reduce_only: e.reduce_only,
        trigger: e.trigger,
        price: e.price,
        trail: e.trail,
        peg: e.peg.and_then(|p| {
            p.anchor.get().map(|anchor| vike_model::OrderPeg { anchor, offset: p.offset })
        }),
        display_quantity: e.display_quantity,
        filled: e.filled,
        average_price: e.average_price,
        child: e.child,
        // The twin alone, as the wire carries it (protocol 6): a display edge puts it into words.
        waiting_says: e.waiting_says.clone().map(std::sync::Arc::new),
        rearms: e.rearms,
        held: e.held,
        order_client_id: e.order_client_id,
        mount: e.mount,
    }
}

/// The frame's counters block as the read model's [`vike_execution::CoreCounters`] (whose `named` gives each its
/// published name). The inverse of `crates/vike-tradehub/src/publish/projection.rs`'s `project_counters`.
pub fn map_counters(w: &crate::wire::CoreCountersWire) -> vike_execution::CoreCounters {
    let crate::wire::CoreCountersWire {
        market_updates_dropped_conflated,
        commands_rejected_queue_full,
        events_dropped_order_already_closed,
        closing_events_dropped_order_still_live,
        events_dropped_order_unknown,
        events_dropped_number_not_finite,
        restored_orders_adopted,
        restored_orders_gone,
        restored_orders_filled_while_down,
        // the node's, not the core's: read from the block itself (`vike_client::health`'s `counters` row)
        long_asset_words_held: _,
    } = *w;
    vike_execution::CoreCounters {
        market_updates_dropped_conflated,
        commands_rejected_queue_full,
        events_dropped_order_already_closed,
        closing_events_dropped_order_still_live,
        events_dropped_order_unknown,
        events_dropped_number_not_finite,
        restored_orders_adopted,
        restored_orders_gone,
        restored_orders_filled_while_down,
    }
}

/// Decode one remote `CoreSnapshotWire` into the `CoreSnapshot` the GUI panels already render (see the
/// module comment above). READ-ONLY: no local core; `bars` are rebuilt from the wire's bounded tail
/// (charts render), `marks`/`mounts`/`recon` empty.
///
/// **`sessions` is the table the frame's keys are in** (the wire's reader read them into it: [`reader_sessions`] for a
/// frame off a tradehub, the desktop's one table, which its order dispatch parses an id into): the snapshot carries it
/// ([`vike_execution::CoreSnapshot::order_sessions`]), so a panel renders a row's id through it and an Ack's id parsed
/// into it compares equal to the row's key. ⚠ A frame's keys mean something only under the table they were read into.
/// `key` is the node's connection: the catalog its codes are put into words under (`vike_errors_table::words_of`).
pub fn wire_to_core(
    key: vike_errors::HubKey,
    w: &crate::wire::CoreSnapshotWire,
    sessions: &std::sync::Arc<OrderSessions>,
) -> vike_execution::CoreSnapshot {
    vike_execution::CoreSnapshot {
        sequence: w.sequence,
        // A venue this build does not know (or none, an empty placeholder) is said as none.
        venue: w.venue.get(),
        symbol: w.symbol,
        order_sessions: sessions.clone(),
        trading_state: w.trading_state,
        balance: w.balance,
        balance_mode: vike_execution::BalanceMode::Delta,
        portfolio: build_portfolio(w),
        positions: w.positions.iter().map(map_position).collect(),
        marks: Vec::new(),
        orders: w.orders.iter().map(|o| std::sync::Arc::new(map_order(o))).collect(),
        held_exits: w.held_exits.iter().map(map_held).collect(),
        // The node's armed core-held stops, mapped as the wire still carries them; NO view renders this list: the
        // Account window draws the core-held stops as rows of `emulated_orders` below, so each is shown once.
        core_held_stops: w
            .core_held_stops
            .iter()
            // The row's account as the wire read it; a key this build cannot read (its venue's too) is no stop this
            // list holds: no view renders it, the emulated rows below keep every stop, an unknown venue's included.
            .filter_map(|s| {
                Some(vike_execution::OrderEmulationStopView {
                    arm_id: s.arm_id,
                    venue: s.venue.get()?,
                    symbol: s.symbol,
                    route_key: match s.account {
                        vike_model::accounts::account_keys::AccountNamed::Known(key) => key,
                        vike_model::accounts::account_keys::AccountNamed::Unknown { .. } => {
                            return None;
                        }
                    },
                    side: s.side,
                    qty: s.qty,
                    trigger_price: s.trigger_price,
                    held: s.held,
                    rearms: s.rearms,
                    order_client_id: s.order_client_id,
                })
            })
            .collect(),
        // Every order the node emulates, one list (decision 0275): the Account window lists them with their kind.
        emulated_orders: w.emulated_orders.iter().map(map_emulated).collect(),
        // Rebuild the bar cache from the wire so the observer chart renders (the node ships a bounded
        // last-K tail + the forming candle per mounted series). `sync_from_core` consumes this exactly
        // like the local GUI's live bars — no observer-specific render code. Each series' words are read
        // once into its typed key (`SeriesKey::from_words`); a venue or interval word this build cannot read
        // is a series no chart can draw, left out (warned once per process).
        bars: w
            .bars
            .iter()
            .filter_map(|s| {
                let key = series_key_of(s)?;
                let to_bar = |b: &crate::wire::BarWire| vike_marketdata::Bar {
                    timestamp: b.timestamp,
                    open: b.o,
                    high: b.h,
                    low: b.l,
                    close: b.c,
                    volume: b.v,
                    symbol: Some(s.symbol),
                };
                Some((
                    key,
                    vike_execution::BarSeries {
                        closed: std::sync::Arc::new(s.closed.iter().map(&to_bar).collect()),
                        forming: s.forming.as_ref().map(to_bar),
                    },
                ))
            })
            .collect(),
        mounts: std::sync::Arc::new([]),
        // The ring's lines, said from their twins (`CoreSnapshotWire::recent_said`: protocol 6 carries no line), the
        // keys through `sessions`, the table the frame was read into.
        recent_events: w.recent_said(key, sessions).into_iter().map(std::sync::Arc::from).collect(),
        // In-process only: the node's alert mount reads its own; the wire carries none.
        denied_orders: None,
        // The core's own type rides the wire; an older node's `None` reads as "none yet", as a core before its first.
        group_notes: w.group_notes.as_deref().map(std::sync::Arc::from),
        // The core's keys index ITS order sessions, which the wire does not carry: a reader of the twins reads the
        // frame (`CoreSnapshotWire::recent_notes`), as the CLI's one-shot look does.
        recent_notes: None,
        // The fault's words, from its error (protocol 6 carries no words).
        fault: w.fault_words(key),
        error: w.error.clone(),
        // In-process only, as `denied_orders`.
        journal_fence_halt: false,
        journal_fence_lifted: None,
        strategies_waiting: Vec::new(),
        orders_reduced: 0,
        // A node that predates the block decodes as all zero: a reader that must tell "not said" from zero reads
        // the frame (`CoreSnapshotWire::counters`), as `trade health` does.
        counters: w.counters.as_ref().map(map_counters).unwrap_or_default(),
        reconcile: vike_execution::ReconcileBlock::default(),
        // Empty, spelled through `Default` so this crate takes no `indexmap` edge of its own.
        reconcile_coin_deltas: Default::default(),
        // `0` = "the node has not said", the same meaning `CoreSnapshot::empty` gives it. The
        // node's account-set digest does ride the wire (`CoreSnapshotWire::accounts_epoch`), but this
        // decode does not forward it, so an observer's snapshot says `0` whatever the node mounts:
        // a reader that needs the digest takes it from the wire frame, never from this snapshot.
        accounts_epoch: 0,
        // The accounts the node does not run, each with why (decision 0156): what the Trade
        // window says for one instead of a bare "not running".
        not_running: w.not_running.iter().map(|n| map_not_running(key, n)).collect(),
    }
}

/// A wire series as its typed key (its venue and interval read once by the wire's reader); `None`, warned once per
/// process, for a venue or an interval this build cannot read: a series no chart of this build can draw.
fn series_key_of(s: &crate::wire::BarSeriesWire) -> Option<vike_model::SeriesKey> {
    match (s.venue, s.interval) {
        (Named::Known(venue), Named::Known(interval)) => Some(vike_model::SeriesKey {
            instrument: vike_model::InstrumentKey { venue, symbol: s.symbol },
            interval,
        }),
        _ => {
            static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!(venue = %s.venue, interval = %s.interval, "observe: a bar series this build cannot read is not drawn");
            }
            None
        }
    }
}

#[path = "observe_decode_tests.rs"]
#[cfg(test)]
mod observe_decode_tests;
