//! `drop.rs`'s suites: a drop's JSON, and **every refusal a backtest drops with renders back to the words its row
//! always held** (decision 0319): each [`RefusalBacktestOrder`] and [`RefusalBacktestFill`] variant, built at the edges
//! its holes take, writes exactly the `format!` (or the literal) its push site wrote before it was typed, and its
//! `checked_error()` is `Some`. The live catalogs a drop also carries prove their own variants in their own suites
//! (`crates/vike-model/src/orders/refusals_tests.rs`, `crates/vike-execution/src/refusal_tests.rs`).

use vike_errors::KeptError;
use vike_marketdata::Symbol;

use super::{
    OrderDrop, RefusalBacktestFill, RefusalBacktestFillId, RefusalBacktestOrder,
    RefusalBacktestOrderId, RefusalOrderDrop,
};
use crate::{ExerciseSpec, OrderKind, OrderType, RefusalOrderDenial, TimeInForce, Venue};

/// A NaN, an infinite and a finite drop cross JSON: the finite one in the bytes it always had, the two others as
/// `null`, read back as NaN instead of failing the document.
#[test]
fn a_non_finite_size_or_weight_reads_back_as_nan() {
    let volume_cap = || KeptError::from(RefusalOrderDenial::VolumeCap.error_code());
    let drop = |size: f64, weight: f64| OrderDrop {
        symbol: Symbol::new("BTCUSDT"),
        reason: volume_cap(),
        size,
        weight,
    };
    let finite = serde_json::to_string(&drop(2.5, 1.0)).unwrap();
    let id = RefusalOrderDenial::VolumeCap.error_code().id.0;
    assert_eq!(
        finite,
        format!(r#"{{"symbol":"BTCUSDT","reason":{{"id":{id}}},"size":2.5,"weight":1.0}}"#)
    );
    assert_eq!(serde_json::from_str::<OrderDrop>(&finite).unwrap(), drop(2.5, 1.0));
    for (size, weight) in [(f64::NAN, 1.0), (f64::INFINITY, f64::NEG_INFINITY)] {
        let text = serde_json::to_string(&drop(size, weight)).unwrap();
        let back: OrderDrop = serde_json::from_str(&text).expect("a non-finite drop reads back");
        assert!(back.size.is_nan(), "{text}");
        assert_eq!(back.weight.is_nan(), !weight.is_finite(), "{text}");
    }
}

/// **A drop's symbol writes the bytes a `String` symbol wrote** (TYP-5): for a plain, an empty, a slashed and a
/// non-ASCII name, a drop's JSON and its named msgpack (the hubs' wire) are the row's with a `String` symbol, byte for
/// byte, and each reads as the other: a run file or a record wire an older build wrote opens here, and one this build
/// writes opens in an older build.
#[test]
fn a_drops_symbol_writes_the_bytes_a_string_symbol_wrote() {
    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct StringRow {
        symbol: String,
        #[serde(with = "vike_errors::code_serde")]
        reason: KeptError,
        size: f64,
        weight: f64,
    }
    let reason = KeptError::from(RefusalOrderDenial::VolumeCap.error_code());
    for name in ["BTCUSDT", "", "ETH/USD", "ЖЁЛТЫЙ-PERP"] {
        // the interned handle, as every row of the order path names its instrument
        let symbol = Symbol::new(name);
        let drop = OrderDrop { symbol, reason: reason.clone(), size: 2.5, weight: 1.0 };
        let row =
            StringRow { symbol: name.to_string(), reason: reason.clone(), size: 2.5, weight: 1.0 };
        let (json, older_json) =
            (serde_json::to_string(&drop).unwrap(), serde_json::to_string(&row).unwrap());
        assert_eq!(json, older_json, "{name:?}: JSON");
        let packed = rmp_serde::to_vec_named(&drop).unwrap();
        let older_packed = rmp_serde::to_vec_named(&row).unwrap();
        assert_eq!(packed, older_packed, "{name:?}: msgpack");
        assert_eq!(serde_json::from_str::<StringRow>(&json).unwrap(), row, "{name:?}: JSON, older");
        assert_eq!(
            rmp_serde::from_slice::<StringRow>(&packed).unwrap(),
            row,
            "{name:?}: msgpack, older"
        );
        assert_eq!(
            serde_json::from_str::<OrderDrop>(&older_json).unwrap(),
            drop,
            "{name:?}: JSON, here"
        );
        assert_eq!(
            rmp_serde::from_slice::<OrderDrop>(&older_packed).unwrap(),
            drop,
            "{name:?}: msgpack, here"
        );
    }
}

/// **An older build's drop opens**: its words read as the legacy carrier, which holds them whole (`words()`; a screen
/// renders them as they are, `vike_analytics`' `zero_trade_tests.rs`); an error this build cannot read is `Unstated`, and the document still reads.
#[test]
fn an_older_builds_words_read_back_as_the_legacy_carrier() {
    let typed = |reason: KeptError| OrderDrop {
        symbol: Symbol::new("BTCUSDT"),
        reason,
        size: 2.5,
        weight: 1.0,
    };
    let sentence = "a spot account cannot sell more than it holds: it has 0, this sells 0.0629; nothing was sent";
    for words in ["volume_cap", sentence] {
        let old = format!(r#"{{"symbol":"BTCUSDT","reason":"{words}","size":2.5,"weight":1.0}}"#);
        let back: OrderDrop = serde_json::from_str(&old).expect("an older build's drop reads");
        let carrier = RefusalOrderDrop::Words { words: words.to_string() };
        assert_eq!(back, typed(KeptError::from(carrier.error_code())));
        assert_eq!(back.words(), Some(words));
    }
    let volume_cap = KeptError::from(RefusalOrderDenial::VolumeCap.error_code());
    assert_eq!(typed(volume_cap).words(), None, "a typed drop holds no words");
    let unknown = r#"{"symbol":"BTCUSDT","reason":{"id":7,"params":[{"seventh":1}]},"size":1.0,"weight":0.0}"#;
    let back: OrderDrop = serde_json::from_str(unknown).expect("a newer kind still reads");
    assert_eq!(back.reason, KeptError::from(RefusalOrderDenial::Unstated.error_code()));
}

/// **A run saved before the four bar-lane gates had an id each opens**: its drop holds the shared id
/// `backtest.order.gate_by_kind` and the kind's word, which no table words any more, so it reads back as the legacy
/// carrier holding that word, as an older build's drop does; a drop of a gate this build declares reads as itself.
#[test]
fn a_drop_with_the_retired_shared_gate_id_reads_back_as_its_kind_words() {
    let drop = |reason: KeptError| OrderDrop {
        symbol: Symbol::new("BTCUSDT"),
        reason,
        size: 2.5,
        weight: 1.0,
    };
    let read = |drop: &OrderDrop| {
        serde_json::from_str::<OrderDrop>(&serde_json::to_string(drop).unwrap()).unwrap()
    };
    let retired = vike_errors::ErrorId(vike_utility::fnv::fnv1a64(b"backtest.order.gate_by_kind"));
    let old = vike_errors::ErrorCode::of(retired, [vike_errors::ParamValue::text("stop_limit")]);
    let back = read(&drop(KeptError::from(old)));
    assert_eq!(back.words(), Some("stop_limit"));
    let carrier = RefusalOrderDrop::Words { words: "stop_limit".to_string() };
    assert_eq!(back, drop(KeptError::from(carrier.error_code())));

    // the retired id with any other shape is NOT the old drop: it stays the plain id it was written as
    let not_text = vike_errors::ErrorCode::of(retired, [vike_errors::ParamValue::float(1.5)]);
    let two = vike_errors::ErrorCode::of(
        retired,
        [vike_errors::ParamValue::text("stop_limit"), vike_errors::ParamValue::text("market")],
    );
    for plain in [not_text, two] {
        let back = read(&drop(KeptError::from(plain)));
        assert_eq!(back, drop(KeptError::from(plain)), "{back:?}");
        assert_eq!(back.words(), None, "{back:?} holds no old words");
    }

    let typed =
        KeptError::from(RefusalBacktestOrder::GateCash { kind: OrderKind::Limit }.error_code());
    assert_eq!(read(&drop(typed.clone())), drop(typed));
}

/// **A run saved while an emulation law's refusal rode in words opens** (TYP-1 part 2): its drop holds the retired id
/// `backtest.order.emulation_law` and the law's words, which no table words any more, so it reads back as the legacy
/// carrier holding those words; the id with any other shape stays the plain id it was written as.
#[test]
fn a_drop_with_the_retired_emulation_law_id_reads_back_as_the_laws_words() {
    let drop = |reason: KeptError| OrderDrop {
        symbol: Symbol::new("BTCUSDT"),
        reason,
        size: 2.0,
        weight: 1.0,
    };
    let read = |drop: &OrderDrop| {
        serde_json::from_str::<OrderDrop>(&serde_json::to_string(drop).unwrap()).unwrap()
    };
    let retired = vike_errors::ErrorId(vike_utility::fnv::fnv1a64(b"backtest.order.emulation_law"));
    let words = "this execution algorithm follows the book, and a bar has no book: run it on a tick or L2 lane";
    let old = vike_errors::ErrorCode::of(retired, [vike_errors::ParamValue::text(words)]);
    let back = read(&drop(KeptError::from(old)));
    assert_eq!(back.words(), Some(words));
    let carrier = RefusalOrderDrop::Words { words: words.to_string() };
    assert_eq!(back, drop(KeptError::from(carrier.error_code())));
    let not_text = vike_errors::ErrorCode::of(retired, [vike_errors::ParamValue::float(1.5)]);
    let back = read(&drop(KeptError::from(not_text)));
    assert_eq!(back, drop(KeptError::from(not_text)), "{back:?}");
    assert_eq!(back.words(), None, "{back:?} holds no old words");
}

/// Figures a plain `{x}` hole must render as `Display` writes them.
const EDGES: [f64; 8] = [0.0, -0.0, 3.0, 0.1, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

/// Symbols a drop names: plain, empty, with a slash, non-ASCII.
fn symbols() -> [Symbol; 4] {
    [Symbol::new("BTCUSDT"), Symbol::new(""), Symbol::new("ETH/USD"), Symbol::new("ЖЁЛТЫЙ-PERP")]
}

/// `refusal` writes `old`, and its error renders back to it from its id and params alone (`checked_error()`, the
/// renderer the screens' table runs).
fn renders(refusal: &impl RefusalWords, old: &str) {
    let said = refusal.said();
    assert_eq!(said, old, "{refusal:?} writes the words its row held");
    assert!(refusal.checked().is_some(), "{refusal:?} does not render back to {said:?}");
}

/// What [`renders`] reads of a catalog value.
trait RefusalWords: std::fmt::Debug {
    fn said(&self) -> String;
    fn checked(&self) -> Option<vike_errors::ErrorCode>;
}

impl RefusalWords for RefusalBacktestOrder {
    fn said(&self) -> String {
        self.to_string()
    }
    fn checked(&self) -> Option<vike_errors::ErrorCode> {
        self.checked_error()
    }
}

impl RefusalWords for RefusalBacktestFill {
    fn said(&self) -> String {
        self.to_string()
    }
    fn checked(&self) -> Option<vike_errors::ErrorCode> {
        self.checked_error()
    }
}

/// Every fill refusal, each with the words `fill_terms` wrote for it (`"min_qty"`, `"min_notional"`, the step's
/// `"step_size"` a combo nested, a denial's `template()`).
fn fills() -> Vec<(RefusalBacktestFill, String)> {
    use RefusalBacktestFill as F;
    use RefusalBacktestFillId as I;
    let mut all = Vec::new();
    for &id in &I::ALL {
        match id {
            I::MinQty => all.push((F::MinQty, "min_qty".to_string())),
            I::MinNotional => all.push((F::MinNotional, "min_notional".to_string())),
            I::StepSize => all.push((F::StepSize, "step_size".to_string())),
            I::Denied => {
                for denial in
                    [RefusalOrderDenial::InsufficientMargin, RefusalOrderDenial::CashOverbuy]
                {
                    all.push((F::Denied { denial }, denial.template().to_string()));
                }
            }
        }
    }
    all
}

/// One bar-lane gate's refusal of every order kind, each with the kind's word (its serde word, the one the gates'
/// single id wrote before they had an id each) and the gate's own `words` after it.
fn gates(
    words: &str,
    gate: impl Fn(OrderKind) -> RefusalBacktestOrder,
) -> Vec<(RefusalBacktestOrder, String)> {
    OrderKind::ALL
        .iter()
        .map(|&kind| {
            let kind_word = serde_json::to_value(kind).unwrap().as_str().unwrap().to_string();
            (gate(kind), format!("{kind_word}: {words}"))
        })
        .collect()
}

/// Every [`RefusalBacktestOrder`] variant of `id` at the figure `x` and the symbol `symbol`, each with the words its
/// push site wrote before (the old `format!`, inline). ⚠ EXHAUSTIVE, no `_` arm: a new variant does not compile until
/// it is built here.
fn variants(
    id: RefusalBacktestOrderId,
    x: f64,
    symbol: Symbol,
) -> Vec<(RefusalBacktestOrder, String)> {
    use RefusalBacktestOrder as R;
    use RefusalBacktestOrderId as I;
    let one = |r: R, old: &str| vec![(r, old.to_string())];
    match id {
        I::AuctionPassed => one(R::AuctionPassed, "auction_passed"),
        I::AuctionCloseNeedsBars => one(R::AuctionCloseNeedsBars, "auction_close_needs_bars"),
        I::GateOpenCap => gates("open-position cap", |kind| R::GateOpenCap { kind }),
        I::GateLongCap => gates("long cap", |kind| R::GateLongCap { kind }),
        I::GateShortCap => gates("short cap", |kind| R::GateShortCap { kind }),
        I::GateCash => gates("not enough cash", |kind| R::GateCash { kind }),
        I::PostOnlyWouldCross => one(R::PostOnlyWouldCross, "post_only_would_cross"),
        I::AllOrNoneNoQueueLaw => one(
            R::AllOrNoneNoQueueLaw,
            "an all-or-none limit has no queue law: no reading of one FIFO queue proves an \
             execution that fills it whole",
        ),
        I::DiscretionaryNoQueueLaw => one(
            R::DiscretionaryNoQueueLaw,
            "a discretionary limit has no queue law: its displayed queue is at its limit \
             while its executions take liquidity inside its discretion",
        ),
        I::HiddenNoQueueLaw => one(
            R::HiddenNoQueueLaw,
            "a hidden order has no queue law: where it stands needs L3 (decision 0045)",
        ),
        I::IcebergNoQueueLaw => one(
            R::IcebergNoQueueLaw,
            "an iceberg has no queue law: its hidden part needs L3 (decision 0045)",
        ),
        I::TrailNoLastPrice => OrderType::KNOWN
            .iter()
            .map(|order_type| {
                let old = format!(
                    "a {order_type} order trails from {symbol}'s last price, and it has \
                             none yet"
                );
                (R::TrailNoLastPrice { order_type: order_type.clone(), symbol }, old)
            })
            .collect(),
        I::AuctionNoSession => TimeInForce::ALL
            .iter()
            .map(|&tif| {
                let time_in_force_word = tif.as_word();
                let old = format!(
                    "time in force `{time_in_force_word}`: {symbol} has no auction (no session calendar, \
                         or one that never closes)"
                );
                (R::AuctionNoSession { tif, symbol }, old)
            })
            .collect(),
        I::AuctionTakesTimeRelease => TimeInForce::ALL
            .iter()
            .map(|&tif| {
                let time_in_force_word = tif.as_word();
                let old = format!(
                    "time in force `{time_in_force_word}` takes a time release, not a price condition"
                );
                (R::AuctionTakesTimeRelease { tif }, old)
            })
            .collect(),
        I::ConditionOtherVenue => Venue::ALL
            .iter()
            .map(|&v| {
                let old = format!(
                    "a price condition read on another venue ({v}) is not simulated: the simulator \
                     names an instrument by its symbol alone"
                );
                (R::ConditionOtherVenue { venue: v }, old)
            })
            .collect(),
        I::ConditionSymbolNotInRun => one(
            R::ConditionSymbolNotInRun { symbol },
            &format!("the price condition's symbol {symbol} is not in this run"),
        ),
        I::SeamTakesNoRelease => {
            one(R::SeamTakesNoRelease, "an order placed through the order seam takes no release")
        }
        I::PortfolioNoEmulation => one(
            R::PortfolioNoEmulation,
            "a pegged order or an iceberg the venue does not show is not simulated in a \
                       portfolio run",
        ),
        I::EmulationMountedSymbolOnly => one(
            R::EmulationMountedSymbolOnly,
            "a pegged order or an iceberg trades the run's mounted symbol alone",
        ),
        I::ReduceOnlyEmulationNone => one(
            R::ReduceOnlyEmulationNone,
            "a reduce-only pegged order or iceberg has no emulation in the simulator",
        ),
        I::PeggedNotOnVenue => {
            let venue = symbol;
            one(
                R::PeggedNotOnVenue { venue },
                &format!(
                    "no emulated pegged order on {venue} (a chase there could not re-price its child in \
                     place), and the simulator holds none of its own"
                ),
            )
        }
        I::ComboNoRelease => one(R::ComboNoRelease, "a combo takes no release"),
        I::ComboNoLatencyLaw => {
            one(R::ComboNoLatencyLaw, "a combo has no law under the order-latency model")
        }
        I::ComboNoShortfallLaw => one(
            R::ComboNoShortfallLaw,
            "a combo has no law under the shortfall cover, which judges one symbol's fill",
        ),
        I::ComboLegNotInRun => one(
            R::ComboLegNotInRun { symbol },
            &format!("combo leg {symbol} is not a symbol of this run"),
        ),
        I::ComboLegSettled => {
            one(R::ComboLegSettled { symbol }, &format!("combo leg {symbol} has settled"))
        }
        I::ComboClampPartial => EDGES
            .iter()
            .map(|&qty| {
                let size = x;
                let old = format!(
                    "a combo fills all its legs or none, and the leverage clamp takes only {size} \
                     of {qty} {symbol}"
                );
                (R::ComboClampPartial { size, qty, symbol }, old)
            })
            .collect(),
        I::ComboLegSettledAtCross => one(
            R::ComboLegSettledAtCross { symbol },
            &format!("combo leg {symbol} has settled: a combo fills all its legs or none"),
        ),
        I::ComboGridRefuses => fills()
            .into_iter()
            .map(|(floor, floor_words)| {
                let qty = x;
                let old = format!(
                    "a combo fills all its legs or none, and the grid does not take {qty} {symbol} \
                     ({floor_words})"
                );
                (R::ComboGridRefuses { qty, symbol, floor }, old)
            })
            .collect(),
        I::ExerciseExpired => one(
            R::ExerciseExpired { symbol },
            &format!("{symbol} has expired: nothing is left to exercise"),
        ),
        I::ExerciseNotAnOption => one(
            R::ExerciseNotAnOption { symbol },
            &format!("{symbol} is not an option this run's option specs name"),
        ),
        I::ExerciseEuropean => one(
            R::ExerciseEuropean { symbol },
            &format!("{symbol} is a European option: only its expiry exercises it"),
        ),
        I::ExerciseStyleUnknown => one(
            R::ExerciseStyleUnknown { symbol },
            &format!(
                "{symbol}'s exercise style is unknown: only an American option is exercised \
                     before its expiry"
            ),
        ),
        I::ExerciseUnderlyingNotInRun => one(
            R::ExerciseUnderlyingNotInRun { symbol },
            &format!(
                "{symbol}'s underlying is not a symbol of this run: there is no price to exercise \
                 it against"
            ),
        ),
        I::ExerciseUnderlyingNoPrice => one(
            R::ExerciseUnderlyingNoPrice { symbol },
            &format!("{symbol}'s underlying has no price yet"),
        ),
        I::ExerciseNotLong => {
            let long = x;
            one(
                R::ExerciseNotLong { symbol, long },
                &format!("only a long option is exercised, and {symbol}'s position is {long}"),
            )
        }
        I::ListTakesNoRelease => one(R::ListTakesNoRelease, "an order list takes no release"),
        I::ListLegKind => TimeInForce::ALL
            .iter()
            .flat_map(|&tif| {
                OrderType::KNOWN.iter().map(move |order_type| {
                    let word = tif.as_word();
                    let old = format!(
                        "an order list's leg rests here as a GTC market, limit, stop, stop-limit, take-profit \
                         or trailing order, not a {word} {order_type} one"
                    );
                    (R::ListLegKind { tif, order_type: order_type.clone() }, old)
                })
            })
            .collect(),
        I::ListLimitLegNoPrice => one(R::ListLimitLegNoPrice, "a limit leg needs a price above zero"),
        I::ParentEnded => {
            one(R::ParentEnded, "parent-ended: the order that arms it ended without a fill")
        }
        I::MountLatched => one(R::MountLatched, "the mount's loss budget latched it"),
        I::TickRunNoRebalance => {
            one(R::TickRunNoRebalance, "a tick run releases no rebalance: run it on bars")
        }
        I::ReduceOnlyNoPosition => one(
            R::ReduceOnlyNoPosition,
            "reduce-only: there is no position on its side to reduce",
        ),
        I::NotInRun => {
            let held_by = "run";
            one(R::NotInRun { symbol }, &format!("{symbol} is not a symbol of this {held_by}"))
        }
        I::NotInMount => {
            let held_by = "mount";
            one(R::NotInMount { symbol }, &format!("{symbol} is not a symbol of this {held_by}"))
        }
        // no push site wrote words before it: its own
        I::PlacedAfterLastMoment => one(
            R::PlacedAfterLastMoment,
            "placed after the run's last moment: no bar is left to fill it",
        ),
        // no push site wrote words before it: its own
        I::NoBarLeftToFill => one(R::NoBarLeftToFill, "the run ended before a bar could fill it"),
    }
}

/// Every variant, at every edge its holes take, writes its old words and renders back to them.
#[test]
fn every_backtest_order_refusal_renders_back_to_its_old_words() {
    let mut built = 0;
    for &id in &RefusalBacktestOrderId::ALL {
        for x in EDGES {
            for symbol in symbols() {
                for (refusal, old) in variants(id, x, symbol) {
                    assert_eq!(refusal.id(), id);
                    renders(&refusal, &old);
                    built += 1;
                }
            }
        }
    }
    assert!(built >= RefusalBacktestOrderId::ALL.len());
}

/// Every fill refusal writes the word `fill_terms` wrote and renders back to it.
#[test]
fn every_fill_refusal_renders_back_to_its_old_words() {
    for (refusal, old) in fills() {
        renders(&refusal, &old);
    }
}

/// An exercise its terms refuse is dropped with `ExerciseSpec::validate`'s own typed refusal
/// (`crate::RefusalOrderExercise`), which renders back to its words: the backtest keeps no text residual for it.
#[test]
fn an_exercise_refused_by_its_terms_carries_the_rules_refusal() {
    for (name, qty) in [("AAPL 20261218C200", 0.0), ("ЖЁЛТЫЙ-C", f64::NAN), ("", 1.0)] {
        let ask = ExerciseSpec { venue: Venue::Sim, symbol: Symbol::new(name), qty, account: None };
        let refusal = ask.validate().expect_err("refused");
        assert_eq!(refusal.checked_error(), Some(refusal.error_code()), "{refusal} renders back");
    }
}
