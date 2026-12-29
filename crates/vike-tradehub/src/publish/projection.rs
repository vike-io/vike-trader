//! The per-row wire mirrors `project` assembles, the bar lane's rows, and a wire framed into the bytes a writer sends.

use super::*;
use vike_model::accounts::account_keys::AccountNamed;
use vike_model::{Asset, Named};

/// Project one [`PositionView`] to its wire mirror (the display-relevant subset and the source that
/// priced it, so a client tells an unpriced position's 0.0 from a flat one; the core's
/// `margin_mode`/`isolated_margin` stay core-side). The view names its venue as interned text, read here as a
/// [`Named`] (a word the roster does not read stays as it is, so the bytes are its text either way); the side and
/// the source are copied as typed values, which write their words.
pub(super) fn project_position(p: &PositionView) -> PositionViewWire {
    PositionViewWire {
        venue: Named::from_word(p.venue.as_str()),
        symbol: p.symbol.into(),
        position_side: Named::Known(p.position_side),
        size: p.size,
        average_price: p.average_price,
        unrealized: p.unrealized,
        leverage: p.leverage,
        liquidation_price: p.liquidation_price,
        mark_source: p.mark_source.map(Named::Known),
        // Each live mount's share, copied: empty (no key) on every row no live mount holds.
        shares: p.shares.clone(),
        // The gate's lot, copied: none (no key) while the gate holds the symbol to no lot.
        lot: p.lot,
    }
}

/// Project one [`OrderView`] to its wire mirror. `status` is copied as a [`Named::Known`], which writes the FSM word
/// (`OrderStatus::as_str`, e.g. `FILLED`). Nodes before this one sent the Debug spelling (`Filled`), so every reader
/// of the field accepts BOTH: `vike-tradehub-client`'s `observe_decode` round-trip tests pin each spelling decoding
/// back identically for every variant.
///
/// The row's typed names are COPIED as handles (the key, the venue, the label, the symbol, the kind, the status), each
/// writing the bytes its `String` wrote: the key as its text through the snapshot's `order_sessions`, the scope
/// [`frame_wire`] frames in.
pub(super) fn project_order(o: &OrderView) -> OrderViewWire {
    OrderViewWire {
        order_client_id: o.order_client_id,
        venue: o.venue,
        // Written through `AccountLabel`'s own `Display` (`codecs::label_kept`), like `project_venue`'s account.
        account: o.account,
        symbol: o.symbol,
        side: o.side,
        qty: o.qty,
        order_type: o.order_type.clone(),
        price: o.price,
        trigger_price: o.trigger_price,
        status: Named::Known(o.status),
        venue_order_id: o.venue_order_id.clone(),
        filled_qty: o.filled_qty,
        average_fill_price: o.average_fill_price,
        data_delay: o.data_delay.map(Named::Known),
        // Every reader renders it (`OrderViewWire::refusal_words`).
        error: o.error.clone(),
        // Stamped by `NodeReadings::stamp` in `frame_snapshot`: the core holds no clock for an order.
        age_ms: None,
        // A trailing order's terms; on any other kind a `trail` keeps its backtest-only meaning and is not
        // shown, so every non-trailing row is the frame from before.
        trail: o.trail.filter(|_| o.order_type.is_trailing()),
        limit_offset: o.limit_offset.filter(|_| o.order_type.is_trailing()),
        // The attributes wave's readings, each absent when `None`, so an order without them is the frame from before.
        attributes: o.attributes,
        trail_percent: o.trail_percent.filter(|_| o.order_type.is_trailing()),
        adjust: o.adjust,
        release: o.release.map(|r| project_release(r, o.symbol)),
        display_quantity: o.display_quantity,
        // The per-owner law's readings, each absent when false or `None`: a plain operator order is the frame from before.
        reduce_only: o.reduce_only,
        mount: o.mount,
    }
}

/// A release as its wire mirror (the lenient view, [`OrderReleaseViewWire`]): the price condition as a side and a
/// level, and its symbol only when it reads another than `order_symbol`. ⚠ NEVER the condition's price venue: the view
/// has no such key (`OrderReleaseWire::venue` is a SUBMIT's, and an older client's `deny_unknown_fields` there would
/// fail its whole frame; a held row says it as `release_venue`).
///
/// [`OrderReleaseViewWire`]: vike_tradehub_client::wire::OrderReleaseViewWire
fn project_release(
    r: vike_model::OrderRelease,
    order_symbol: vike_marketdata::Symbol,
) -> vike_tradehub_client::wire::OrderReleaseViewWire {
    use vike_tradehub_client::wire::OrderReleasePriceWire;
    vike_tradehub_client::wire::OrderReleaseViewWire {
        at: r.at,
        price: r.price.map(|c| match c.side {
            vike_model::OrderReleasePriceSide::Above => OrderReleasePriceWire::Above(c.level),
            vike_model::OrderReleasePriceSide::Below => OrderReleasePriceWire::Below(c.level),
        }),
        symbol: r.price.map(|c| c.symbol).filter(|s| *s != order_symbol),
    }
}

/// Project one held order (a bracket exit, or an order held until its release) to its wire mirror: the account as
/// an order row's, the release with its price condition, the condition's symbol when it reads another than the
/// order's own (a strategy's order held on another symbol's price shows that symbol), and, as READINGS beside the
/// release, the venue it reads when that is not the order's own (`release_venue`) and why it still waits; its terms
/// as [`project_order`] projects a resting order's, and its keys copied as it copies them.
pub(super) fn project_held(h: &OrderHeldView) -> OrderHeldViewWire {
    let release = h.release.map(|r| project_release(r, h.symbol));
    OrderHeldViewWire {
        order_client_id: h.order_client_id,
        venue: h.venue,
        symbol: h.symbol,
        side: h.side,
        qty: h.qty,
        order_type: h.order_type.clone(),
        price: h.price,
        trigger_price: h.trigger_price,
        parent_order_id: h.parent_order_id,
        // Written through `AccountLabel`'s own `Display`, like `project_order`'s account.
        account: h.account,
        release,
        waiting_says: h.waiting_says.as_deref().cloned(),
        release_venue: h.release.and_then(|r| r.price?.venue).map(Named::Known),
        attributes: h.attributes,
        trail_percent: h.trail_percent.filter(|_| h.order_type.is_trailing()),
        adjust: h.adjust,
        display_quantity: h.display_quantity,
        reduce_only: h.reduce_only,
        mount: h.mount,
    }
}

/// Project one armed core-held reduce-only stop to its wire mirror, its keys copied as [`project_order`]'s.
pub(super) fn project_core_held_stop(s: &OrderEmulationStopView) -> OrderEmulationStopViewWire {
    OrderEmulationStopViewWire {
        arm_id: s.arm_id,
        venue: Named::Known(s.venue),
        symbol: s.symbol,
        account: AccountNamed::Known(s.route_key),
        side: s.side,
        qty: s.qty,
        trigger_price: s.trigger_price,
        held: s.held,
        rearms: s.rearms,
        order_client_id: s.order_client_id,
    }
}

/// Project one emulated order (decision 0275) to its wire mirror, field for field, its typed names copied as
/// [`project_order`]'s are, its keys too.
pub(super) fn project_emulated(e: &OrderEmulationView) -> OrderEmulationViewWire {
    OrderEmulationViewWire {
        id: e.id,
        venue: e.venue,
        account: e.account,
        symbol: e.symbol,
        side: e.side,
        qty: e.qty,
        // A book kind no emulated kind names is the word the core listed it under before the kind was typed: no
        // kind of the view's type, so kept as that word.
        kind: e.kind.map_or_else(|| Named::Unknown(conditional_word()), Named::Known),
        reduce_only: e.reduce_only,
        trigger: e.trigger,
        price: e.price,
        trail: e.trail,
        peg: e.peg.map(|p| vike_tradehub_client::wire::OrderPegViewWire {
            anchor: Named::Known(p.anchor),
            offset: p.offset,
        }),
        display_quantity: e.display_quantity,
        filled: e.filled,
        average_price: e.average_price,
        child: e.child,
        waiting_says: e.waiting_says.as_deref().cloned(),
        rearms: e.rearms,
        held: e.held,
        order_client_id: e.order_client_id,
        mount: e.mount,
    }
}

/// The word an emulated row with no kind is listed under (`conditional`), interned once.
fn conditional_word() -> vike_marketdata::Symbol {
    static WORD: std::sync::OnceLock<vike_marketdata::Symbol> = std::sync::OnceLock::new();
    *WORD.get_or_init(|| vike_marketdata::Symbol::new("conditional"))
}

/// Project one per-venue [`VenueBlock`] to its wire mirror (numbers a GUI renders; the heavy Arc
/// multiplier grid / commission schedule / margin math stay core-side).
pub(super) fn project_venue(v: &VenueBlock) -> VenueBlockWire {
    VenueBlockWire {
        // What a client stamps into an id for this account (decision 0270), copied: absent while not said.
        account_code: v.account_code,
        order_client_id_shape: v.order_client_id_shape,
        venue: Named::Known(v.venue),
        balance: v.balance,
        realized_pnl: v.realized_pnl,
        commissions_paid: v.commissions_paid,
        funding_paid: v.funding_paid,
        equity: v.equity,
        unrealized: v.unrealized,
        missing_prices: v.missing_prices,
        margin_used: v.margin_used,
        free_buying_power: v.free_buying_power,
        trading_state: v.trading_state,
        positions: v.positions.iter().map(project_position).collect(),
        // ⚠ Written through `AccountLabel`'s own `Display` (`codecs::label_kept`), never by reaching into the enum:
        // that impl answers `DEFAULT` for the unlabelled account, which is the WIRE's spelling
        // (`vike_model::accounts::account_keys::parse_wire_account`) and precisely the one the
        // label `AccountLabel::parse` (an `account` row's label) refuses. Here the block already says which account it is by carrying `None`, so the
        // label text is only ever a real label — but writing it any other way would be a second
        // place that decides how an account is spelled.
        account: v.account,
        // The core's own key, copied (written as `AccountRef::word`) rather than re-derived from `venue` and
        // `account`: a second derivation of a routing identity is the `venue#LABEL` trap
        // `vike_execution::Engine`'s `route_key` doc warns against.
        route_key: Some(AccountNamed::Known(v.route_key)),
        // The engine's symbols, primary first, and its account's tier (the Trade window design,
        // §4.3). An empty primary (a block that names none) publishes an empty list: "not said".
        symbols: if v.symbol.is_empty() {
            Vec::new()
        } else {
            std::iter::once(vike_marketdata::Symbol::new(&v.symbol))
                .chain(v.extra_symbols.iter().map(vike_marketdata::Symbol::from))
                .collect()
        },
        // The tier, copied: it writes its one spelling (`AccountTier::as_str`), and a word an older client
        // does not know reads there as "not said", never as a tier (decision 0129).
        tier: v.tier.map(Named::Known),
        // The grid's non-default rows (the grid holds only those): the kind copied, written as its word
        // (`NotionalKind::word`), so a kind a reader does not know is kept as that word and that one row refused
        // a size, never the frame failed. Empty for every venue but deribit's inverse perpetuals and ibkr's
        // multiplier futures.
        contract_values: v
            .contract_values
            .iter()
            .map(|(symbol, value)| vike_tradehub_client::wire::ContractValueWire {
                symbol: vike_marketdata::Symbol::new(symbol),
                kind: Named::Known(value.kind),
                per_unit: value.per_unit,
            })
            .collect(),
        // The capability, copied: the engine's flag was set by the mount from the door's own
        // table (`vike_catalog::SYMBOL_RULES`), so the door and this frame agree by
        // construction (`admits_any_symbol`'s `the_published_capability_is_the_doors_admit_set`).
        admits_symbols: v.admits_symbols,
        // The conversion rates of the currencies the account holds a symbol quoted in (decision 0183,
        // phase 1), with their age and staleness: empty for every account on a venue quoted in its own
        // currency, which writes no key. `contract_values` above already carries the rate multiplied in.
        quote_rates: v
            .quote_rates
            .iter()
            // shortcut: a rate whose currency is no asset word (empty, or past `Asset::MAX_WORD_LEN`) is no row the
            // wire can hold; the core keys its rates by a venue's currency code, so none is.
            .filter_map(|r| {
                Some(vike_tradehub_client::wire::QuoteRateViewWire {
                    currency: Asset::from_word(r.currency.as_str())?,
                    rate: r.rate,
                    as_of_ms: r.as_of_ms,
                    stale: r.stale,
                    held: r.held,
                })
            })
            .collect(),
        quote_rates_in: Asset::from_word(v.quote_rates_in.as_str()),
        // The currency group of the block's figures (decision 0183, item 13): `None` (no key) for the dollar
        // group, so a node of today publishes the block it always did.
        ledger_currency: Asset::from_word(v.ledger_currency.as_str()),
        // Whether that currency is only the owner's assumed USD (decision 0189), absent when false.
        currency_assumed: v.currency_assumed,
        balance_is_own_book: v.balance_mode == vike_execution::BalanceMode::Delta,
        // The core's folded status, copied (decision 0305): the wire is the model type.
        trading_status: v.trading_status,
    }
}

/// Project one account that does NOT run (decision 0156) to its wire mirror: the block, the reason's twin when the
/// block's badge does not say it all (the node's own sentence, an FX account's next login: the view's `refusal_id`),
/// the tier its row's (each absent when none is stated); the reason's words stay home (protocol 6). The venue, the
/// label and the route key are the view's account, copied (an account this build cannot name kept as it was named).
pub(super) fn project_not_running(n: &ArmingNotRunningView) -> ArmingNotRunningViewWire {
    let (venue, account) = match &n.account {
        // The label, absent for the default account (the view never held its `DEFAULT`).
        AccountNamed::Known(key) => {
            (Named::Known(key.venue), Some(key.label).filter(|label| !label.is_default()))
        }
        AccountNamed::Unknown { venue, label } => (
            Named::from_word(venue),
            label.as_deref().map(|label| vike_tradehub_client::wire::account_label(Some(label))),
        ),
    };
    ArmingNotRunningViewWire {
        venue,
        account,
        route_key: n.account.clone(),
        tier: n.tier.map(Named::Known),
        block_word: n.block,
        // Stamped by `NodeReadings::stamp`: the core's view of the account holds none.
        detail_error: None,
        // The reason's twin, set where it was worded (`crate::account_follow`, `crate::readmit`, the arming's FX login).
        error: n.refusal_id.clone(),
    }
}

/// Project one HELD reconcile divergence to its wire mirror (`trade reconcile ls`). The proposed events
/// themselves never leave the core: only their count does.
pub(super) fn project_reconcile_alert(a: &ReconcileAlertView) -> ReconcileAlertViewWire {
    ReconcileAlertViewWire {
        id: a.id,
        account: AccountNamed::Known(a.account),
        kind: Named::Known(a.kind),
        detail_says: a.detail_says.as_deref().cloned(),
        proposed_event_count: a.proposed_event_count,
    }
}

/// The core's typed twins of its recent-events lines, each order key copied (said as its text where the frame is framed,
/// inside the snapshot's table, [`frame_wire`]), each shape's figures copied, a runtime note as what it says: ALWAYS
/// said, empty before the first, so an observer tells this node from one that predates the field
/// (`CoreSnapshotWire::recent_notes`).
pub(super) fn project_recent_notes(notes: Option<&RecentNotes>) -> Vec<RecentNoteWire> {
    let Some(notes) = notes else { return Vec::new() };
    notes
        .notes
        .iter()
        .map(|n| {
            let mut twin = RecentNoteWire { sequence: n.sequence, ..RecentNoteWire::default() };
            match &n.line {
                RecentLine::Lost(line) => {
                    project_recent_line(line, &mut twin);
                    // a salvaged event's kind rides `lost`, never `kind` (`RecentNoteWire::lost`)
                    twin.lost = twin.kind.take();
                }
                line => project_recent_line(line, &mut twin),
            }
            twin
        })
        .collect()
}

/// One twin's shape onto its flat wire keys ([`project_recent_notes`]).
fn project_recent_line(line: &RecentLine, twin: &mut RecentNoteWire) {
    twin.kind = line.kind().map(Named::Known);
    twin.order_client_id = line.order_client_id();
    match line {
        RecentLine::Order { error, .. } => twin.error = error.as_deref().cloned(),
        RecentLine::Fill { qty, price, .. } => (twin.qty, twin.price) = (Some(*qty), Some(*price)),
        RecentLine::Modified { new_qty, new_price, .. } => {
            (twin.qty, twin.price) = (*new_qty, *new_price);
        }
        RecentLine::Position { symbol, .. } => twin.symbol = Some(*symbol),
        RecentLine::Account { venue } => twin.venue = Some(Named::Known(*venue)),
        RecentLine::Amount { symbol, number, .. } => {
            (twin.symbol, twin.number) = (Some(*symbol), Some(*number));
        }
        RecentLine::Runtime { says } => twin.says = Some(says.as_ref().clone()),
        // a twin is salvaged once: a lost line inside a lost one is said as the inner line
        RecentLine::Lost(inner) => project_recent_line(inner, twin),
    }
}

/// One [`Bar`] → its wire OHLCV mirror.
fn project_bar(b: &Bar) -> BarWire {
    BarWire { timestamp: b.timestamp, o: b.open, h: b.high, l: b.low, c: b.close, v: b.volume }
}

/// Project the core's bar cache to bounded wire series for the observer chart: each series'
/// `closed` tail-sliced to the last [`CHART_BARS_CAP`] plus the forming candle. Read-only over the
/// Arc-shared cache — no fold, no clone of the whole history.
///
/// ⚠ **This filtered on `snap.venue`/`snap.symbol` and its own doc called that "the PRIMARY mounted
/// `(venue, symbol)`". Both halves were false, and together they published `bars: []` on every live
/// daemon, every frame, forever.** Those two scalars mirror the primary ENGINE, not a mount, and
/// the primary engine is a HARDCODED CONSTANT: the first engine row of
/// `crates/vike-venues/src/venue_wiring.rs`'s `VENUE_WIRING` (the binance row), which
/// `assemble_runtime` mounts first and holds as its primary engine
/// unconditionally, so `snap.venue` is `"binance"` on every node it builds regardless of what is
/// mounted. A daemon mounting bybit wires exactly one kline feed, the core's cache holds exactly
/// `("bybit", …)`, and the filter compared it against `"binance"`.
/// (`crates/vike-core/src/snapshot/snapshot_tests/margin.rs`'s
/// `the_primary_mirroring_scalars_cannot_see_a_non_primary_engines_fills` machine-checks the same
/// asymmetry for the LEDGER scalars — nobody had carried it to the bar lane.)
///
/// **So there is no `(venue, symbol)` filter any more, and its absence is the fix rather than a
/// relaxation of one.** The core's bar cache holds one entry per series a FEED subscribed, and the
/// feeds are wired from the mount table (`crates/vike-tradehub/src/feeds.rs`'s `wire_venue_feeds`)
/// — the key set is already "the bars this node actually has". Publishing it whole is also the
/// only shape a MULTI-mount daemon can be right about: any filter that can emit only ONE
/// `(venue, symbol)` reproduces this
/// same defect one mount later, so replacing the primary-engine pair with, say, `mounts[0]` would
/// have fixed the live box and left the bug in the design.
///
/// `snap.mounts` is still read — but for ORDERING, never as a filter. Truncation to
/// [`MAX_BAR_SERIES`] keeps the `(venue, symbol)` pairs a [`vike_execution::MountViewKind::Mount`] row
/// names FIRST, so if the cap ever bites, what survives is what a strategy trades rather than
/// whatever a feed happened to subscribe first. Using it as a filter would fail CLOSED — a core
/// with feeds and no mount (a bare data node, a harness) would publish nothing, which is this
/// defect in a new disguise.
pub(super) fn project_bar_series(snap: &CoreSnapshot) -> Vec<BarSeriesWire> {
    // The mounted instruments, typed: a series is compared by its key, never by its words.
    let mounted: Vec<vike_model::InstrumentKey> = snap
        .mounts
        .iter()
        .filter(|m| m.kind == vike_execution::MountViewKind::Mount)
        .filter_map(|m| Some(vike_model::InstrumentKey { venue: m.venue?, symbol: m.symbol }))
        .collect();
    let mut rows: Vec<_> = snap.bars.iter().collect();
    // `sort_by_key` is STABLE, so the cache's own insertion order survives inside each group and a
    // frame's series order is unchanged for every node that never reaches the cap.
    rows.sort_by_key(|(k, _)| !mounted.contains(&k.instrument));
    if rows.len() > MAX_BAR_SERIES {
        warn_series_truncated(rows.len());
        rows.truncate(MAX_BAR_SERIES);
    }
    rows.into_iter()
        .map(|(k, series)| {
            let closed = &series.closed;
            let start = closed.len().saturating_sub(CHART_BARS_CAP);
            // The key's handles, copied: they write the bytes the series' `String`s wrote.
            BarSeriesWire {
                venue: Named::Known(k.instrument.venue),
                symbol: k.instrument.symbol,
                interval: Named::Known(k.interval),
                closed: closed[start..].iter().map(project_bar).collect(),
                forming: series.forming.as_ref().map(project_bar),
            }
        })
        .collect()
}

/// The core's health counters onto the frame, field for field; the inverse is
/// `crates/vike-tradehub-client/src/observe_decode.rs`'s `map_counters`. Plus this process's long asset words
/// (`CoreCountersWire::long_asset_words_held`), read here, off the fold.
pub(super) fn project_counters(counters: &vike_execution::CoreCounters) -> CoreCountersWire {
    let vike_execution::CoreCounters {
        market_updates_dropped_conflated,
        commands_rejected_queue_full,
        events_dropped_order_already_closed,
        closing_events_dropped_order_still_live,
        events_dropped_order_unknown,
        events_dropped_number_not_finite,
        restored_orders_adopted,
        restored_orders_gone,
        restored_orders_filled_while_down,
    } = *counters;
    CoreCountersWire {
        market_updates_dropped_conflated,
        commands_rejected_queue_full,
        events_dropped_order_already_closed,
        closing_events_dropped_order_still_live,
        events_dropped_order_unknown,
        events_dropped_number_not_finite,
        restored_orders_adopted,
        restored_orders_gone,
        restored_orders_filled_while_down,
        long_asset_words_held: u64::try_from(vike_model::Asset::long_words_held())
            .unwrap_or(u64::MAX),
    }
}

/// The process's line counts onto the frame, one row per target, in target order.
pub(super) fn project_log_lines(counts: &vike_log::line_counts::LineCounts) -> Vec<LogLinesWire> {
    let rows = counts.by_target().into_iter();
    rows.map(|(target, c)| LogLinesWire {
        target: vike_marketdata::Symbol::new(&target),
        errors: c.errors,
        warnings: c.warnings,
        latest_error_ms: c.latest_error_ms,
    })
    .collect()
}

/// Project + frame the snapshot into wire bytes: a full `[u32 len][body]` [`Response::SnapshotFrame`] frame in `codec`
/// (in numbers, self-contained: its codec) a writer can `write_all` verbatim. `write_reply_as` only fails on a
/// serialize error or an over-`MAX_FRAME_LEN` body; a coalesced snapshot is kilobytes, so this cannot fail in practice.
pub(super) fn frame_snapshot(
    snap: &CoreSnapshot,
    identity: Option<&HubIdentityWire>,
    not_running: &[ArmingNotRunningView],
    key_changed: &[AccountRef],
    facts: &NodeReadings,
    codec: BodyCodec,
) -> Arc<Vec<u8>> {
    let wire =
        snapshot_wire_reading(snap, identity, not_running, key_changed, facts, facts.read_links());
    frame_wire(&wire, &vike_order_sessions::OrderSessions::of_face(&snap.order_sessions), codec)
}

/// [`Response::SnapshotFrame`] over a BORROWED wire, with the variant's own codec (in numbers, self-contained): serde
/// writes a newtype variant the same whether it holds the value or a reference to it, so [`frame_wire`] frames the
/// wire without a copy. `publish_tests.rs`'s `a_borrowed_frame_is_the_bytes_of_the_owned_one` pins the equality.
#[derive(serde::Serialize)]
enum SnapshotFrameOf<'a> {
    SnapshotFrame(
        #[serde(with = "vike_tradehub_client::observe_names::snapshot_reply")] &'a CoreSnapshotWire,
    ),
}

/// Frame `wire` as the [`Response::SnapshotFrame`] in `codec`'s form: a REPLY's form, so the LZ4 form is plain msgpack
/// where LZ4 would not shrink it. `write_reply_as` into a `Vec` only fails on a serialize error or an over-`MAX_FRAME_LEN`
/// body; a coalesced snapshot is kilobytes, so this cannot fail in practice. ⚠ Framed inside `sessions`, the table the
/// wire's keys are (the snapshot's `order_sessions`, the core's, which the publisher opens as its host): the reply's
/// numbers are that table's
/// (`vike_tradehub_client::observe_names::snapshot_reply` takes the table in scope).
pub(super) fn frame_wire(
    wire: &CoreSnapshotWire,
    sessions: &Arc<vike_order_sessions::OrderSessions>,
    codec: BodyCodec,
) -> Arc<Vec<u8>> {
    let mut frame = Vec::new();
    vike_model::orders::client_id::with_order_table(sessions, || {
        write_reply_as(&mut frame, codec, &SnapshotFrameOf::SnapshotFrame(wire))
    })
    .expect("frame a coalesced snapshot (serialize cannot fail on one)");
    Arc::new(frame)
}

/// The wire [`frame_snapshot`] frames, carrying `links`, a reading the caller also keeps the mark of.
pub(super) fn snapshot_wire_reading(
    snap: &CoreSnapshot,
    identity: Option<&HubIdentityWire>,
    not_running: &[ArmingNotRunningView],
    key_changed: &[AccountRef],
    facts: &NodeReadings,
    links: LinkReading,
) -> CoreSnapshotWire {
    let mut wire = project(snap, identity, not_running);
    // Attached HERE, off the fold, like `not_running`: the account watcher's list of RUNNING accounts whose
    // key in the database is no longer the one their session started with (their route keys, copied).
    wire.key_changed = key_changed.iter().copied().map(AccountNamed::Known).collect();
    // ...and the publisher's own readings of the node (uptime, the HALT sentinel, order ages), which the
    // core does not hold and `project` therefore cannot copy.
    facts.stamp_reading(&mut wire, snap, Instant::now(), links);
    // What a reader measures this frame's age by: the moment it was framed, on the publisher thread.
    wire.published_ms = vike_model::now_ms();
    wire
}
