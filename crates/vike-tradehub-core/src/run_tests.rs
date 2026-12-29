//! `run`'s unit tests: account lowering, the halt and commission lane a run mount arms, the paper core's refusal of a leg
//! whose account does not run, and its one engine per paper account (with the book a per-venue build journaled).

use super::*;
use vike_model::Venue;
use vike_order_sessions::test_support::key;
// `super::*` is `run.rs`'s imports; the node item below comes from its defining module.
use crate::node::runnable_accounts;
use crate::test_support::paper_maker::{outcome_maker, outcome_spec};
use vike_strategy_lab::makers::spread_maker::SpreadMaker;

/// **The account an operator NAMED survives every lowering from a [`MountPlacement`] to
/// `vike_core::Mount::account`.**
///
/// [`fold_strategy_mount`] (single-mount builders), [`MountBuild::into_mount`]
/// (multi-mount) and [`runnable_accounts`] (read back by [`assemble_runtime`]'s per-account fan-out AND
/// `unstarted_mount_accounts`) each copy the field and can drop it in one character —
/// silently: the mount trades the venue's DEFAULT account while the profile says
/// `account = "ALT"`, with no named account left to wait on.
///
/// ⚠ Every other account-aware test enters DOWNSTREAM of all three copies (`vike-core`'s build
/// `Mount` by hand, `vike-tradehub`'s stop at `MountPlacement`): setting any `account:` line
/// to `None` was measured GREEN across `vike-run`, `vike-tradehub` AND `vike-core`. This goes
/// red, naming which copy dropped it.
#[test]
fn the_account_survives_every_lowering_from_a_mount_spec_into_the_core() {
    let alt =
        vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a legal label");
    let spec = MountPlacement { account: Some(alt), ..outcome_spec(Venue::Polymarket, "tok") };

    // (1) the MULTI-mount lowering.
    let lowered = MountBuild {
        strategy: Box::new(outcome_maker(SpreadMaker::from_params, None)).into(),
        spec: spec.clone(),
    }
    .into_mount();
    assert_eq!(
        lowered.account.as_ref(),
        Some(&alt),
        "`MountBuild::into_mount` must carry the operator's account into the core — \
             dropping it here mounts every multi-mount row on its venue's DEFAULT account"
    );

    // (2) the SINGLE-mount lowering, through the config `assemble_runtime` is about to consume.
    let mut runtime_config = RuntimeConfig {
        backend: std::sync::Arc::new(crate::VenueBackendPaper::new(
            &crate::AdapterPolicy::default().accounts,
        )),
        properties_rec: None,
        seed_cash: 10_000.0,
        reconcile_enabled: false,
        core_config: vike_core::CoreConfig::default(),
        risk_profile: None,
        policy: crate::AdapterPolicy::default(),
    };
    fold_strategy_mount(
        &mut runtime_config,
        MountBuild {
            strategy: Box::new(outcome_maker(SpreadMaker::from_params, None)).into(),
            spec: spec.clone(),
        },
    );
    assert_eq!(
        runtime_config
            .core_config
            .strategy
            .as_ref()
            .expect("the mount was folded")
            .account
            .as_ref(),
        Some(&alt),
        "`fold_strategy_mount` must carry the operator's account into the core config — \
             dropping it here mounts the single-mount builders on the venue's DEFAULT account"
    );

    // (3) …and the read-back the fan-out and the waiting mounts select on: the worst loss, since
    // `vike_core` still resolves the mount while `unstarted_mount_accounts` sees no named
    // account, so an UNARMED account gets no placeholder and no NOT RUNNING row.
    runtime_config.core_config.extra_mounts.push(lowered);
    let rows = runnable_accounts(&runtime_config.core_config);
    assert_eq!(rows.len(), 2, "one row per mount — the folded one and the extra one");
    for r in &rows {
        assert_eq!(
            r.account.as_ref(),
            Some(&alt),
            "`runnable_accounts` must report the account each mount named: it is what \
                 `account_symbols_for` arms that account's engine on and what \
                 `unstarted_mount_accounts` checks against the engines"
        );
    }
}

/// The paper book this crate mounts arms the operator HALT sentinel.
///
/// ⚠ `vike-tradehub`'s shipped PAPER daemon runs this seam, NOT `crate::make_engine`, so arming
/// the eleven fallback arms there never reached it: `touch <project>/settings/state/HALT` did
/// nothing, silently, on the mount an operator rehearses the switch on. Drop
/// `.with_halt_path(..)` from `paper_client_for` -> red.
///
/// Both commission paths (explicit commission = `new`, registry = `with_commission_schedule`): the arming sits after
/// the branch, and moving it inside one arm would half-disarm the mount.
///
/// It pins the PATH, not just presence: with [`StrategyCorePaperHalt`] a parameter, a mount armed at a path
/// no operator knows has no kill switch, and flipping `StrategyCorePaperHalt`'s `#[default]` would pass
/// `is_some()`.
#[test]
fn the_paper_maker_mount_is_halt_armed_on_both_commission_paths() {
    let process_wide = vike_boot::halt::halt_path_from_env();

    let registry = outcome_spec(Venue::Polymarket, "tok");
    assert_eq!(
        paper_client_for(Venue::Polymarket, &registry, &StrategyCorePaperHalt::ProcessWide)
            .halt_path(),
        Some(process_wide.as_path()),
        "the registry-fee paper mount must arm the PROCESS-WIDE HALT sentinel"
    );

    let explicit =
        MountPlacement { maker_commission: 0.001, ..outcome_spec(Venue::Polymarket, "tok") };
    assert_eq!(
        paper_client_for(Venue::Polymarket, &explicit, &StrategyCorePaperHalt::ProcessWide)
            .halt_path(),
        Some(process_wide.as_path()),
        "the explicit-fee paper mount must arm it too — the arming must not sit inside one commission \
             branch"
    );

    assert_eq!(
        StrategyCorePaperConfig::default().halt,
        StrategyCorePaperHalt::ProcessWide,
        "the options bag's DEFAULT must be the armed one: `vike-tradehub`'s shipped paper \
             daemon builds it with `..Default::default()`, so a flip here silently disarms the \
             operator's kill switch on a live node"
    );
}

/// A PINNED sentinel is the one the book watches: the seam every fill-expecting test here uses.
///
/// ⚠ Without it, five tests in this crate flipped red on any box holding a HALT file
/// ([`StrategyCorePaperHalt`]'s doc has the the CI box measurement). Point `StrategyCorePaperHalt::resolve`'s `Pinned` arm
/// back at `halt_path_from_env()` and this goes red on EVERY box, sentinel or not.
#[test]
fn a_pinned_sentinel_is_the_one_the_book_watches() {
    let pinned = PathBuf::from("a-path-this-test-owns-and-never-creates/HALT");
    let spec = outcome_spec(Venue::Polymarket, "tok");
    assert_eq!(
        paper_client_for(Venue::Polymarket, &spec, &StrategyCorePaperHalt::Pinned(pinned.clone()))
            .halt_path(),
        Some(pinned.as_path()),
        "a pinned mount must watch the caller's path and nothing else"
    );
}

fn quote(ts: i64, bid: f64, ask: f64) -> vike_marketdata::TickQuote {
    vike_marketdata::TickQuote {
        timestamp: ts,
        local_timestamp: 0,
        bid,
        ask,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    }
}

/// The mid bar a strategy reads, stamped at its window's close, and beside it each side's own path over
/// the same window, stamped at the window's START (a paper book's close fill reads the end off it): what
/// the paper book fills a buy (the ask) and a sell (the bid) on.
#[test]
fn synth_closes_a_bar_on_the_window_boundary_with_correct_ohlc_and_sides() {
    let mut s = TickBarSynthesizer::new(60_000);
    // window 0: mid 0.50 -> 0.40 -> 0.50 (a dip-and-recover); no close yet.
    assert!(s.on_quote(&quote(1_000, 0.49, 0.51)).is_none());
    assert!(s.on_quote(&quote(2_000, 0.38, 0.42)).is_none());
    assert!(s.on_quote(&quote(3_000, 0.48, 0.52)).is_none());
    // a tick in window 1 closes window 0.
    let (bar, sides) = s.on_quote(&quote(61_000, 0.49, 0.51)).expect("window 0 closes");
    let sides = sides.expect("window 0 was quoted");
    let ohlc = |b: &Bar| [b.open, b.high, b.low, b.close].map(f64::to_bits);
    assert_eq!(bar.timestamp, 60_000); // (0 + 1) * interval
    assert_eq!(ohlc(&bar), [0.50f64, 0.50, 0.40, 0.50].map(f64::to_bits), "the mid, the dip");
    assert_eq!(ohlc(&sides.bid), [0.49f64, 0.49, 0.38, 0.48].map(f64::to_bits), "the bid's path");
    assert_eq!(ohlc(&sides.ask), [0.51f64, 0.52, 0.42, 0.52].map(f64::to_bits), "the ask's path");
    assert_eq!((sides.bid.timestamp, sides.ask.timestamp), (0, 0), "the window's start");
    // window 1 is open now; flush closes it. Its side paths open at the quote that stood when it
    // began (window 0's last, 0.48 / 0.52), then take its own (0.49 / 0.51).
    let (last, last_sides) = s.flush().expect("window 1 flushes");
    let last_sides = last_sides.expect("window 1 was quoted");
    assert_eq!(last.timestamp, 120_000);
    assert_eq!(ohlc(&last_sides.bid), [0.48f64, 0.49, 0.48, 0.49].map(f64::to_bits));
    assert_eq!(ohlc(&last_sides.ask), [0.52f64, 0.52, 0.51, 0.51].map(f64::to_bits));
    assert!(s.flush().is_none()); // idempotent once drained
}

// ---- the static commission lane a maker's break-even floor is armed from ----
//
// The maker's presets, its opt-in bags and their defaults are vike-market-making's (`SpreadMakerPreset`, pinned
// by the maker file's `the_presets_hold_the_knobs_the_mount_presets_held`); what stays here is the
// VENUE half, the static schedule `commission_round_trip_maker_for` reads off the symbol's KEPT row.

/// The floor arms from the venue table's schedule for the symbol's KEPT row, so the break-even bar and the paper
/// fills read the same numbers.
#[test]
fn the_static_lane_arms_the_break_even_floor_from_the_venue_commission_schedule() {
    crate::test_kept_rows::hold();
    // bybit VIP0: 2.0 bps maker × 2 legs = 4 bps round trip — the the CI box mount's real number, on the linear perpetual
    // (decision 0290's `BTCUSDT.P`; the bare `BTCUSDT` is the spot pair).
    assert_eq!(
        commission_round_trip_maker_for("bybit", "BTCUSDT.P", None).map(f64::to_bits),
        Some((2.0_f64 / 1e4 + 2.0_f64 / 1e4).to_bits()),
        "bybit arms 4 bps"
    );
    // The ROW's class splits them: binance's perpetual row is 2 bps maker, its pair's 10 bps (five times the
    // floor); one row for both would under-floor every perp maker.
    let perp = commission_round_trip_maker_for("binance", "BTCUSDT.P", None);
    assert_eq!(perp.map(f64::to_bits), Some(4e-4_f64.to_bits()));
    assert_eq!(
        commission_round_trip_maker_for("binance", "BTCUSDT", None).map(f64::to_bits),
        Some(2e-3_f64.to_bits())
    );
    assert_eq!(
        perp,
        vike_model::commission_round_trip_maker(vike_venues::commission_schedule_for(
            "binance-perp"
        )),
        "the floor reads exactly what the venue's table says for the row: no second derivation"
    );
}

/// **A symbol with NO kept row arms no floor** (the owner's law of 2026-12-25: no name is read, so nothing says what
/// its round trip costs). bybit keeps no `ETHUSDT.P` row here: before, its name read as the perpetual and armed
/// 4 bps. The held row of `BTCUSDT.P` arms that floor still. The floor's read says "NOT armed" and nothing of the
/// row: the missing row's one line is the BOOK build's (the test after the next).
#[tracing_test::traced_test]
#[test]
fn a_symbol_with_no_kept_row_arms_no_floor() {
    crate::test_kept_rows::hold();
    assert_eq!(commission_round_trip_maker_for("bybit", "ETHUSDT.P", None), None);
    assert!(logs_contain("maker break-even floor NOT armed"));
    assert!(!logs_contain("maker break-even floor ARMED"));
    assert_eq!(
        commission_round_trip_maker_for("bybit", "BTCUSDT.P", None).map(f64::to_bits),
        Some((2.0_f64 / 1e4 + 2.0_f64 / 1e4).to_bits()),
        "a kept row arms its floor"
    );
}

/// The costs of a mount whose profile states `commission = { percent = <percent> }` (`vike_fills::costs::costs_of`,
/// the root's read at its mount resolution).
fn stated_commission(percent: f64) -> vike_model::Costs {
    let mut params = vike_model::params::Params::new();
    vike_model::set_axis(
        &mut params,
        "commission.percent",
        vike_model::params::ParamValue::Float(percent),
    );
    vike_fills::costs::costs_of(&params, None, None).expect("the grammar reads it")
}

/// **On paper a maker's floor prices what its book charges**: a mount whose profile states a commission arms its
/// floor from THAT, an explicit zero included (no table floor), with or without a kept row; a mount that states
/// none arms the table's row, and so does every demo or live mount (`None`: its venue charges what it charges).
#[test]
fn a_paper_makers_floor_prices_the_commission_its_mount_states() {
    crate::test_kept_rows::hold();
    let floor = |symbol: &str, costs: Option<&vike_model::Costs>| {
        commission_round_trip_maker_for("bybit", symbol, costs).map(f64::to_bits)
    };
    let table = Some((2.0_f64 / 1e4 + 2.0_f64 / 1e4).to_bits());
    assert_eq!(floor("BTCUSDT.P", None), table, "a demo or live mount: the table's row");
    let silent = vike_fills::costs::costs_of(&vike_model::params::Params::new(), None, None)
        .expect("nothing stated");
    assert_eq!(floor("BTCUSDT.P", Some(&silent)), table, "nothing stated: the table's row");
    assert_eq!(
        floor("BTCUSDT.P", Some(&stated_commission(0.0))),
        Some(0.0_f64.to_bits()),
        "an explicit zero arms no table floor"
    );
    // 0.1 % a side is 10 bps: `amount * 100` bps, as `vike_model::Commission::schedule` counts it.
    let side = 0.1_f64 * 100.0 / 1e4;
    let stated = Some((side + side).to_bits());
    assert_eq!(floor("BTCUSDT.P", Some(&stated_commission(0.1))), stated, "the stated commission");
    assert_eq!(floor("ETHUSDT.P", Some(&stated_commission(0.1))), stated, "it needs no kept row");
}

/// **A mount's missing kept row is said ONCE, by its book's build, and never beside a stated commission.** A mount as
/// the daemon builds it on paper: the maker floor read at its resolution, then its book. The floor's read says
/// nothing of the row (it ran for every `.rs` mount, before the book, and said it a second time), and a mount whose
/// profile states a commission, a zero included, drops no table commission, so nothing is said of its row at all.
#[tracing_test::traced_test]
#[test]
fn a_mounts_missing_kept_row_is_said_once_by_its_books_build_and_never_beside_a_stated_commission()
{
    crate::test_kept_rows::hold();
    let missing = "`bybit` `ETHUSDT.P` has no row in the datahub's kept instrument list";
    let halt = StrategyCorePaperHalt::Pinned(PathBuf::from(
        "vike-tradehub-core-missing-row-tests-own-this-sentinel-and-never-create-it/HALT",
    ));
    let mount = |costs: Option<vike_model::Costs>| {
        let spec =
            MountPlacement { costs, ..commission_config_on(Venue::Bybit, "ETHUSDT.P", 0.0, 0.0) };
        let _ = commission_round_trip_maker_for("bybit", "ETHUSDT.P", spec.costs.as_ref());
        let _book = paper_client_for(Venue::Bybit, &spec, &halt);
    };
    mount(Some(stated_commission(0.1)));
    mount(Some(stated_commission(0.0)));
    assert!(!logs_contain(missing), "a stated commission, a zero included, drops nothing");
    mount(None);
    assert!(logs_contain("its fills are charged no commission unless the strategy states one"));
    logs_assert(|lines: &[&str]| match lines.iter().filter(|l| l.contains(missing)).count() {
        1 => Ok(()),
        n => Err(format!("the missing row is said once a mount, got {n}")),
    });
}

/// ⚠ A commission SHAPE with no flat fraction of price arms NOTHING, never a silent `0.0`. hyperliquid
/// (percent schedule) IS floored; a spread-charging FX venue is not, and `commission_round_trip_maker_for`
/// says so at `warn`.
#[test]
fn a_venue_with_no_flat_commission_rate_arms_no_floor_rather_than_a_zero_one() {
    crate::test_kept_rows::hold();
    assert_eq!(
        commission_round_trip_maker_for("hyperliquid", "BTCUSDC.P", None).map(f64::to_bits),
        Some(3e-4_f64.to_bits()),
        "hyperliquid VIP0 is 1.5 bps maker ⇒ a 3 bps round trip"
    );
    for spread_charging in ["oanda", "ig"] {
        assert_eq!(
            commission_round_trip_maker_for(spread_charging, "EURUSD", None),
            None,
            "{spread_charging} charges through the SPREAD: an absent bar, not a zero commission"
        );
    }
    // dukascopy and ctrader charge a measured $30 a million (0.3 bps) on EURUSD (commission audit
    // 2026-11-08), a flat rate, so their floor arms at 0.6 bps a round trip.
    for commissioned in ["dukascopy", "ctrader"] {
        assert_eq!(
            commission_round_trip_maker_for(commissioned, "EURUSD", None).map(f64::to_bits),
            Some((0.3_f64 / 10_000.0 + 0.3_f64 / 10_000.0).to_bits()),
            "{commissioned}"
        );
    }
    // ...nor polymarket: its p(1−p) commission curve is no scalar (`commission_round_trip_maker`'s refusals).
    assert_eq!(commission_round_trip_maker_for("polymarket", "TOK", None), None);
}

// ---- the paper client's commission source (registry vs. config override) ----
use vike_execution::ExecutionClient;
use vike_model::OrderRequest;

fn commission_config(venue: Venue, maker_commission: f64, taker_commission: f64) -> MountPlacement {
    commission_config_on(venue, "TOK", maker_commission, taker_commission)
}

/// [`commission_config`] on `symbol`.
fn commission_config_on(
    venue: Venue,
    symbol: &str,
    maker_commission: f64,
    taker_commission: f64,
) -> MountPlacement {
    MountPlacement {
        slippage: 0.0,
        maker_commission,
        taker_commission,
        ..outcome_spec(venue, symbol)
    }
}

/// Drive one market (taker) fill through the client `paper_client_for` builds and read its commission.
///
/// ⚠ **The book is PINNED to a sentinel this test owns and never creates.** The OPENING
/// (non-`reduce_only`) order is refused by a HALT-armed book, so `fills.len()` panics with a commission
/// message that never mentions halt. Through `StrategyCorePaperHalt::ProcessWide`, both callers failed on any
/// box holding `<project>/settings/state/HALT` (the file an operator touches on a live node); CI
/// was green only because no runner had one.
///
/// The `halt_path` assertion makes it ENVIRONMENT-INDEPENDENT: re-pointed at
/// `StrategyCorePaperHalt::ProcessWide`, it fires on every box, sentinel or not.
fn taker_commission_of(spec: &MountPlacement, qty: f64, px: f64) -> f64 {
    let pinned =
        PathBuf::from("vike-tradehub-core-fee-tests-own-this-sentinel-and-never-create-it/HALT");
    let venue = Venue::from_word(spec.venue.word()).expect("a venue word");
    let mut c = paper_client_for(venue, spec, &StrategyCorePaperHalt::Pinned(pinned.clone()));
    assert_eq!(
        c.halt_path(),
        Some(pinned.as_path()),
        "this commission helper must drive a book whose sentinel IT owns. Through the process-wide \
             mount seam, an operator's HALT file refuses the opening submit below and the commission \
             assertion fails as a commission mismatch on any box that has one"
    );
    assert!(
        !pinned.exists(),
        "the pinned sentinel must not exist, or the submit below is refused for the reason \
             this assertion exists to rule out"
    );
    c.submit(
        &OrderRequest {
            order_client_id: key("m"),
            venue: spec.venue,
            symbol: spec.symbol.as_str().into(),
            side: 1,
            qty,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        },
        &vike_order_sessions::test_support::table(),
    )
    .unwrap();
    c.on_bar(&Bar {
        timestamp: 1,
        open: px,
        high: px,
        low: px,
        close: px,
        volume: 0.0,
        symbol: None,
    });
    let fills = c.fills.lock().unwrap();
    assert_eq!(fills.len(), 1, "the market order fills at next open");
    fills[0].commission
}

#[test]
fn paper_commissions_default_to_the_venue_registry_schedule() {
    crate::test_kept_rows::hold();
    // Polymarket registry = Free ⇒ zero commission (the migrated default for the real mount).
    assert_eq!(
        taker_commission_of(&commission_config(Venue::Polymarket, 0.0, 0.0), 20.0, 0.5),
        0.0
    );
    // A non-Free registry (binance's pair, taker = 10 bps) proves the registry, not a hardcoded 0: the KEPT row
    // of `BTCUSDT` picks it.
    assert_eq!(
        taker_commission_of(&commission_config_on(Venue::Binance, "BTCUSDT", 0.0, 0.0), 2.0, 100.0),
        2.0 * 100.0 * (10.0 / 10_000.0)
    );
    // No kept row (binance keeps no `TOK`): no commission (the owner, 2026-12-25), never the venue's bare row.
    assert_eq!(taker_commission_of(&commission_config(Venue::Binance, 0.0, 0.0), 2.0, 100.0), 0.0);
}

#[test]
fn explicit_profile_commission_override_still_wins() {
    // A non-zero config commission keeps the flat-rate path even over a registry schedule.
    assert_eq!(
        taker_commission_of(&commission_config(Venue::Binance, 0.0002, 0.0007), 2.0, 100.0),
        2.0 * 100.0 * 0.0007
    );
}

/// The words of every `Denied` a [`LegOrder`] mount heard.
type Heard = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

/// A strategy that places one order on its leg `ETHUSDT` at each bar and keeps every denial's words: the order TAGGED,
/// as an untagged one reports no order event (the owner's ruling of 2026-11-30, `OrderBroker::place`'s contract).
struct LegOrder(Heard);

impl vike_model::Strategy<vike_core::LiveBroker<'_>> for LegOrder {
    fn on_bar(&mut self, broker: &mut vike_core::LiveBroker, _bar: &Bar) {
        let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
        let eth = vike_model::OrderBroker::symbol(broker, "ETHUSDT").expect("the mount's leg");
        vike_model::OrderBroker::place(broker, eth, "leg", 1, 1.0, limit, false);
    }

    fn on_order_event(
        &mut self,
        _broker: &mut vike_core::LiveBroker,
        event: &vike_model::OrderEvent,
    ) {
        // the denial's word, then the texts its error carries: a strategy hears no words (SPEC_NO_TEXT §2)
        if let vike_model::OrderEventKind::Denied { error, denial } = &event.kind {
            let texts: Vec<String> = error
                .written()
                .params()
                .iter()
                .filter_map(vike_errors::ParamValue::named)
                .collect();
            self.0.lock().expect("heard").push(format!("{denial}: {}", texts.join(" ")));
        }
    }
}

/// **A PLAIN leg on a venue whose default account does not run is refused by name on the paper node** (decision 0305's
/// ruling 3, the step-2b review's S3): a binance `paper` mount hedging `ETHUSDT@bybit` while bybit's default row is
/// `demo` and the live switch is off. The leg gets no paper book and its order hears `AccountNotRunning` naming bybit,
/// as on the live node, never lowered onto binance's book (engine 0).
#[test]
fn a_plain_leg_on_a_venue_whose_default_account_does_not_run_is_refused_by_name() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let heard = Heard::default();
    let mut spec = MountPlacement::new(Venue::Binance, "BTCUSDT", 1_000.0, 0.01);
    spec.legs = vec![vike_core::MountLeg::at("ETHUSDT", vike_model::Venue::Bybit)];
    let bybit = crate::ArmingNotRunning {
        venue: "bybit".to_string(),
        account: vike_model::accounts::account_keys::AccountLabel::Default,
        tier: Some(vike_model::AccountTier::Demo),
        block: vike_model::ArmingBlock::LiveSwitchOff,
    };
    let core = crate::build_paper_multi_strategy_core_with(
        vec![MountBuild { strategy: Box::new(LegOrder(heard.clone())).into(), spec }],
        StrategyCorePaperConfig {
            halt: StrategyCorePaperHalt::Pinned(dir.path().join("HALT")),
            not_running: vec![bybit.view()],
            ..Default::default()
        },
    );
    assert!(
        core.fills.iter().all(|((venue, _), _)| venue == "binance"),
        "no paper book stands in for bybit's account"
    );
    // the leg's bar on bybit, then the mount's own: a strategy decides only with every bar of its set, a leg on
    // another venue included (decision 0307 as amended 2026-12-13)
    for (venue, symbol) in
        [(vike_model::Venue::Bybit, "ETHUSDT"), (vike_model::Venue::Binance, "BTCUSDT")]
    {
        core.handle
            .bar_sender()
            .close(vike_execution::BarUpdate {
                venue,
                symbol: symbol.into(),
                interval: vike_marketdata::test_support::bar_interval("1m"),
                bar: vike_marketdata::test_support::flat_bar_unit_volume(60_000, 100.0),
                sides: None,
                lane: vike_execution::SeriesLaneNo::NONE,
            })
            .expect("the core is alive");
    }
    let denied = || heard.lock().expect("heard").clone();
    assert!(
        vike_log::poll::wait_until(std::time::Duration::from_secs(10), || !denied().is_empty()),
        "the leg's order is refused, never silent: {:?}",
        core.handle.snapshot().recent_events
    );
    let words = denied();
    assert!(
        words[0].starts_with("account-not-running: bybit"),
        "refused naming the account that does not run: {words:?}"
    );
    let snap = core.handle.snapshot();
    assert!(snap.orders.is_empty(), "nothing reached a book: {:?}", snap.orders);
    core.handle.shutdown_and_join();
}

/// **Two paper accounts of one venue each trade their OWN book** (`DEFERRED.md`'s "TWO PAPER ACCOUNTS OF ONE VENUE
/// SHARE ONE BOOK"): the multi-mount builder, the shipped paper daemon's, gives each account an engine under its own
/// route key at its own seed, so a fill on the default account moves its position and leaves the labelled account's
/// position and money where they were, and the other way round. One engine per VENUE mixed them.
#[test]
fn two_paper_accounts_of_one_venue_each_keep_their_own_position_and_cash() {
    use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
    // a mount that trades nothing itself: the orders are the operator's
    struct Idle;
    impl vike_model::Strategy<vike_core::LiveBroker<'_>> for Idle {}
    const TOKEN: &str = "tok";
    let dir = tempfile::tempdir().expect("a temp dir");
    let a = AccountRef::sole_account_of(Venue::Polymarket);
    let alt = AccountLabel::parse("ALT").expect("a label");
    let b = AccountRef { venue: Venue::Polymarket, label: alt };
    let mount = |key: AccountRef, id: &str, seed_cash: f64| MountBuild {
        strategy: Box::new(Idle).into(),
        spec: MountPlacement {
            account: Some(key.label),
            controller_id: Some(id.to_string()),
            ..MountPlacement::new(Venue::Polymarket, TOKEN, seed_cash, 0.01)
        },
    };
    let core = crate::build_paper_multi_strategy_core_with(
        vec![mount(a, "idle-a", 1_000.0), mount(b, "idle-b", 2_000.0)],
        StrategyCorePaperConfig {
            halt: StrategyCorePaperHalt::Pinned(dir.path().join("HALT")),
            ..Default::default()
        },
    );
    // the account's own book as the core publishes it: (equity, balance, position)
    let book = |key: AccountRef| {
        let snap = core.handle.snapshot();
        let block = snap.portfolio.venues.iter().find(|v| v.route_key == key && !v.stand_in);
        block.map(|v| (v.equity, v.balance, v.positions.iter().map(|p| p.size).sum::<f64>()))
    };
    let sink = crate::TickSink::new(
        &core.handle,
        Venue::Polymarket,
        TOKEN,
        vike_marketdata::test_support::bar_interval("1m"),
    );
    let quote = |ts: i64| tok_quote(&sink, ts);
    let wait = std::time::Duration::from_secs(10);
    // a market buy of 100 on `key`'s engine, filled at the next window's bar
    let buy = |key: AccountRef, id: &str, next_window: i64| {
        let order = OrderRequest {
            order_client_id: vike_order_sessions::OrderSessions::of_face(
                core.handle.order_sessions(),
            )
            .parse(id),
            venue: Venue::Polymarket,
            symbol: TOKEN.into(),
            side: 1,
            qty: 100.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        };
        let intent = vike_model::OrderIntent::Submit(Box::new(order));
        let route_key = vike_execution::RoutedOrderRoute::Account(key);
        let routed = vike_execution::RoutedOrder { route_key, intent };
        core.handle.send_command(vike_execution::Command::OrderOn(Box::new(routed)));
        let reached = || core.handle.snapshot().order(id).is_some();
        assert!(vike_log::poll::wait_until(wait, reached), "{id} never reached {key}'s book");
        quote(next_window);
        let filled = || book(key).is_some_and(|(_, _, size)| size == 100.0);
        assert!(
            vike_log::poll::wait_until(wait, filled),
            "{id} never filled on {key}: {:?}",
            book(key)
        );
    };
    quote(1_000);
    // the core's first publish holds every engine it spawned with: the default account's is there, on base as here
    let published = || book(a).is_some();
    assert!(vike_log::poll::wait_until(wait, published), "the core never published A's book");
    let snap = core.handle.snapshot();
    let keys: Vec<String> = snap.portfolio.venues.iter().map(|v| v.route_key.word()).collect();
    let Some(b_before) = book(b) else {
        panic!("account B runs a paper book of its own, under its own key: {keys:?}")
    };
    assert_eq!((b_before.0, b_before.2), (2_000.0, 0.0), "B starts flat on ITS OWN seed");
    let a_before = book(a).map(|(equity, _, size)| (equity, size));
    assert_eq!(a_before, Some((1_000.0, 0.0)), "A starts flat on its own seed");

    buy(a, "buy-a", 61_000);
    assert_eq!(book(b), Some(b_before), "a fill on A moves neither B's position nor its money");
    let a_after = book(a).map(|(_, balance, size)| (balance, size));
    buy(b, "buy-b", 121_000);
    let a_now = book(a).map(|(_, balance, size)| (balance, size));
    assert_eq!(a_now, a_after, "a fill on B moves neither A's position nor its money");
    let fills = |key: AccountRef| {
        let word = key.word();
        let log = core.fills.iter().find(|((route, symbol), _)| *route == word && symbol == TOKEN);
        log.map(|(_, fills)| fills.lock().expect("fills").len())
    };
    assert_eq!((fills(a), fills(b)), (Some(1), Some(1)), "one fill in each account's own book");
    core.handle.shutdown_and_join();
}

/// One polymarket `tok` quote at `ts` through `sink`: bid 0.48, ask 0.52.
fn tok_quote(sink: &crate::TickSink, ts: i64) {
    use vike_data::DataClientSink;
    let quote = vike_marketdata::TickQuote {
        timestamp: ts,
        local_timestamp: 0,
        bid: 0.48,
        ask: 0.52,
        bid_size: 1_000.0,
        ask_size: 1_000.0,
        symbol: "tok".into(),
    };
    sink.quote(vike_model::InstrumentKey::new(Venue::Polymarket, "tok"), quote);
}

/// A polymarket `tok` mount trading nothing itself (the orders are the operator's), on `account`.
fn idle_tok_mount(
    id: &str,
    account: Option<vike_model::accounts::account_keys::AccountLabel>,
) -> MountBuild {
    struct Idle;
    impl vike_model::Strategy<vike_core::LiveBroker<'_>> for Idle {}
    MountBuild {
        strategy: Box::new(Idle).into(),
        spec: MountPlacement {
            account,
            controller_id: Some(id.to_string()),
            ..MountPlacement::new(Venue::Polymarket, "tok", 1_000.0, 0.01)
        },
    }
}

/// **A single paper mount on a labelled account takes back the book a build before per-account engines journaled
/// for it** (`run/multi.rs`'s `adopt_venue_keyed_book`): that build ran the mount on its venue's default engine, so the
/// journal holds its position, its resting order and its trading state under the bare `polymarket`, which no engine
/// carries now. The `polymarket#ALT` engine restores all three instead of dropping them (`RESTORE ENGINE SKIPPED`),
/// once: the restart after it restores `polymarket#ALT`'s own book. A multi-mount core adopts nothing (there the bare
/// book is the default account's).
#[test]
fn a_single_paper_mount_on_a_labelled_account_adopts_the_book_a_per_venue_build_journaled() {
    use vike_execution::Command;
    use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
    use vike_model::{OrderIntent, TradingState};
    let dir = tempfile::tempdir().expect("a temp dir");
    let journal = vike_core::JournalConfig {
        dir: dir.path().join("journal"),
        file: vike_journal::JournalFileConfig { segment_bytes: 1 << 20, flush_every: 8 },
        snapshot_every: 64,
    };
    let alt = AccountLabel::parse("ALT").expect("a label");
    let b = AccountRef { venue: Venue::Polymarket, label: alt };
    let wait = std::time::Duration::from_secs(10);
    let opts = |journaled: Option<vike_core::JournalConfig>, restore| StrategyCorePaperConfig {
        halt: StrategyCorePaperHalt::Pinned(dir.path().join("HALT")),
        journal: journaled,
        journal_restore: restore,
        ..Default::default()
    };
    let scratch = tempfile::tempdir().expect("a restore scratch dir");
    let restore = || {
        let now = vike_model::now_ms();
        let report = vike_core::replay::restore_for_boot::<vike_order_sessions::OrderSessions>(
            Some(&journal),
            scratch.path(),
            now,
            &[],
        );
        Some(report.expect("the journal reads"))
    };
    // `key`'s book as the core publishes it: (position, trading state)
    let book = |core: &vike_core::CoreHandle, key: AccountRef| {
        let snap = core.snapshot();
        let block = snap.portfolio.venues.iter().find(|v| v.route_key == key && !v.stand_in);
        block.map(|v| (v.positions.iter().map(|p| p.size).sum::<f64>(), v.trading_state))
    };
    // a ring line is its note's id (`RESTORE ENGINE SKIPPED`, plain or with what the book held)
    let skipped = |core: &vike_core::CoreHandle| {
        let snap = core.snapshot();
        snap.recent_events.iter().filter(|e| e.starts_with("core.restore.engine.skipped")).count()
    };
    let order = |core: &vike_core::CoreHandle, id: &str, side, order_type, price| {
        let request = OrderRequest {
            order_client_id: vike_order_sessions::OrderSessions::of_face(core.order_sessions())
                .parse(id),
            venue: Venue::Polymarket,
            symbol: "tok".into(),
            side,
            qty: 100.0,
            order_type,
            price,
            ..Default::default()
        };
        core.send_command(Command::Order(OrderIntent::Submit(Box::new(request))));
        let reached = || core.snapshot().order(id).is_some();
        assert!(vike_log::poll::wait_until(wait, reached), "{id} never reached the book");
    };

    // The old shape: the mount names no account, so its book is the venue's default engine, journaled bare.
    let first = crate::build_paper_strategy_core_with(
        idle_tok_mount("idle", None),
        opts(Some(journal.clone()), None),
    );
    let sink = crate::TickSink::new(
        &first.handle,
        Venue::Polymarket,
        "tok",
        vike_marketdata::test_support::bar_interval("1m"),
    );
    tok_quote(&sink, 1_000);
    order(&first.handle, "buy", 1, vike_model::OrderType::Market, None);
    tok_quote(&sink, 61_000);
    let a = AccountRef::sole_account_of(Venue::Polymarket);
    let long = || book(&first.handle, a).is_some_and(|(size, _)| size == 100.0);
    assert!(vike_log::poll::wait_until(wait, long), "the buy fills: {:?}", book(&first.handle, a));
    // a reducing sell far above the ask: it rests
    order(&first.handle, "rest", -1, vike_model::OrderType::Limit, Some(0.90));
    first.handle.send_command(Command::SetTradingState(TradingState::Reducing));
    let latched =
        || book(&first.handle, a).is_some_and(|(_, state)| state == TradingState::Reducing);
    assert!(vike_log::poll::wait_until(wait, latched), "{:?}", book(&first.handle, a));
    first.handle.shutdown_and_join();

    // A multi-mount core adopts nothing: its ALT engine starts flat (no journal of its own, so the next boot reads
    // the same journal).
    let multi = crate::build_paper_multi_strategy_core_with(
        vec![idle_tok_mount("idle", Some(alt))],
        opts(None, restore()),
    );
    let sink = crate::TickSink::new(
        &multi.handle,
        Venue::Polymarket,
        "tok",
        vike_marketdata::test_support::bar_interval("1m"),
    );
    tok_quote(&sink, 121_000);
    let published = || book(&multi.handle, b).is_some();
    assert!(vike_log::poll::wait_until(wait, published), "the multi core publishes ALT's book");
    let flat = book(&multi.handle, b).map(|(size, _)| size);
    assert_eq!(flat, Some(0.0), "the multi path adopts nothing");
    assert!(skipped(&multi.handle) > 0, "the bare book is skipped there, and said");
    multi.handle.shutdown_and_join();

    // The same mount on ALT, restarted twice: the first boot adopts the bare book, the second restores ALT's own.
    for (run, ts) in [("the adopting boot", 181_000), ("the boot after it", 241_000)] {
        let core = crate::build_paper_strategy_core_with(
            idle_tok_mount("idle", Some(alt)),
            opts(Some(journal.clone()), restore()),
        );
        let sink = crate::TickSink::new(
            &core.handle,
            Venue::Polymarket,
            "tok",
            vike_marketdata::test_support::bar_interval("1m"),
        );
        tok_quote(&sink, ts);
        let restored = || book(&core.handle, b).is_some_and(|(size, _)| size == 100.0);
        let events = || core.handle.snapshot().recent_events.to_vec();
        let held = vike_log::poll::wait_until(wait, restored);
        assert!(held, "{run}: ALT holds the 100: {:?}", events());
        let latch = book(&core.handle, b);
        assert_eq!(latch, Some((100.0, TradingState::Reducing)), "{run}: the latch is kept");
        let resting = core.handle.snapshot().order("rest").map(|o| o.status);
        assert!(resting.is_some_and(|s| !s.is_terminal()), "{run}: the sell rests: {resting:?}");
        assert_eq!(skipped(&core.handle), 0, "{run}: no book is dropped: {:?}", events());
        assert!(core.fills.lock().expect("fills").is_empty(), "{run}: ALT's own book's log");
        core.handle.shutdown_and_join();
    }
}

/// **A paper mount naming no account, beside one on a labelled account of its venue, is refused as ambiguous**, as on
/// the live node (`vike_core`'s `mount_engine_resolution`): its venue has two engines now. The labelled one runs.
#[test]
fn a_paper_mount_naming_no_account_beside_a_labelled_one_of_its_venue_is_refused_as_ambiguous() {
    let alt = vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a label");
    let dir = tempfile::tempdir().expect("a temp dir");
    let core = crate::build_paper_multi_strategy_core_with(
        vec![idle_tok_mount("idle-none", None), idle_tok_mount("idle-alt", Some(alt))],
        StrategyCorePaperConfig {
            halt: StrategyCorePaperHalt::Pinned(dir.path().join("HALT")),
            ..Default::default()
        },
    );
    let sink = crate::TickSink::new(
        &core.handle,
        Venue::Polymarket,
        "tok",
        vike_marketdata::test_support::bar_interval("1m"),
    );
    tok_quote(&sink, 1_000);
    // a ring line is its note's id: `MOUNT REFUSED`
    let refused = || {
        let snap = core.handle.snapshot();
        snap.recent_events.iter().filter(|e| &***e == "core.mount.refused").count()
    };
    let wait = std::time::Duration::from_secs(10);
    let events = || core.handle.snapshot().recent_events.to_vec();
    assert!(vike_log::poll::wait_until(wait, || refused() > 0), "{:?}", events());
    assert_eq!(refused(), 1, "one mount is refused: {:?}", events());
    let snap = core.handle.snapshot();
    // a refused slot's row carries no name
    let named: Vec<&str> =
        snap.mounts.iter().map(|m| m.mount_id.name()).filter(|n| !n.is_empty()).collect();
    assert_eq!(named, ["idle_alt"], "the labelled mount runs, the account-less one does not");
    core.handle.shutdown_and_join();
}
