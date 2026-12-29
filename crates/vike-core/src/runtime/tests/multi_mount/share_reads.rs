//! **A strategy sees only its own share** (the owner's ruling of 2026-12-23; the strategy-sees-own-share spec's §1):
//! on every lane a mount's broker answers `position` and `average_price` from the mount's own ledger row
//! (`CoreHot::mount_attribution`), never from the account it shares with an operator or another mount. Each test
//! moves the account with a fill that is not the mount's, so a read of the account cannot pass for its share.
//!
//! A child of `multi_mount.rs`, as `attribution.rs` is: it reuses that file's `listener_mount`, `listener_core`,
//! `close_bar`, `quote_and_trade` and `order_client_id_fill`.

use super::*;
use vike_order_sessions::OrderSessions;

/// What a [`ShareReader`] read, in delivery order: `(hook, position(OWN), average_price(OWN))`.
type Reads = Arc<TestMutex<Vec<(&'static str, f64, f64)>>>;

/// Reads `position(OWN)` and `average_price(OWN)` on every hook it is handed, and rests ONE buy of `qty` at 100 on
/// its first bar.
struct ShareReader {
    qty: f64,
    placed: bool,
    reads: Reads,
}

impl ShareReader {
    fn read(&self, hook: &'static str, broker: &LiveBroker) {
        let position = OrderBroker::position(broker, SymbolId::OWN);
        let average = OrderBroker::average_price(broker, SymbolId::OWN);
        self.reads.lock().unwrap().push((hook, position, average));
    }
}

impl Strategy<LiveBroker<'_>> for ShareReader {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        self.read("bar", broker);
        if !std::mem::replace(&mut self.placed, true) {
            let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
            OrderBroker::place(broker, SymbolId::OWN, "bid", 1, self.qty, limit, false);
        }
    }
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        self.read("quote", broker);
    }
    fn on_tick_trade(&mut self, broker: &mut LiveBroker, _t: &TickTrade) {
        self.read("trade", broker);
    }
    fn on_order_event(&mut self, broker: &mut LiveBroker, _event: &vike_model::OrderEvent) {
        self.read("order_event", broker);
    }
    fn on_fill(&mut self, broker: &mut LiveBroker, _fill: &Fill) {
        self.read("fill", broker);
    }
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        self.read("feed_status", broker);
    }
}

/// A [`ShareReader`] mount resting one buy of `qty`, on `(sim, BTCUSDT, 1m)` under `controller_id`.
fn reader_mount(controller_id: &str, qty: f64, reads: &Reads) -> Mount {
    Mount {
        strategy: Box::new(ShareReader { qty, placed: false, reads: Arc::clone(reads) }).into(),
        ..listener_mount("R", "1m", controller_id, false, &Arc::default())
    }
}

/// A fill of `(sim, BTCUSDT)` published and handed out, as a venue's reaches the core.
fn fill_now(core: &mut CoreThread<RecordingClient<OrderSessions>>, fill: FillEvent) {
    core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
    core.dispatch_applied_fills();
}

/// The `(position, average)` bits of every read on `hook`.
fn bits_on(reads: &Reads, hook: &str) -> Vec<(u64, u64)> {
    let reads = reads.lock().unwrap();
    reads.iter().filter(|r| r.0 == hook).map(|r| (r.1.to_bits(), r.2.to_bits())).collect()
}

/// **EVERY LANE READS THE MOUNT'S SHARE** (bar, tick quote and trade, order event, fill, a rare hook): the operator
/// buys 2 at 110 by hand, the mount's own bid of 1 is accepted and fills at 100. The account then holds 3 at
/// 106.67; the mount's share is 1 at 100, and that is what every lane answers, the order event before the fill its
/// share then (flat), every hook after it 1 at 100.
///
/// Pre-fix each lane read the account: the accept 2 at 110, the fill 3 at 106.67 (`AppliedFill::position_after`), the
/// next bar, ticks and the feed-status hook 3 at 106.67.
#[test]
fn every_lane_reads_the_mounts_share() {
    let reads = Reads::default();
    let mut core = listener_core(vec![reader_mount("reader", 1.0, &reads)]);
    core.hot.engine.collect_applied_fills = true;
    close_bar(&mut core, "BTCUSDT", "1m", 60_000); // flat; rests the bid
    fill_now(&mut core, order_client_id_fill("manual-ticket", 1, 2.0, 110.0));
    let name = order_client_id_of(&core, 0);
    let order = key(name.as_str());
    let submitted = vike_model::events::OrderSubmitted { order_client_id: order, timestamp: 1 };
    core.hot.bus.publish(Event::OrderSubmitted(submitted), &mut core.hot.engine);
    let accepted = vike_model::events::OrderAccepted {
        order_client_id: order,
        venue_order_id: Some("v-1".into()),
        timestamp: 2,
    };
    core.hot.bus.publish(Event::OrderAccepted(accepted), &mut core.hot.engine);
    core.dispatch_applied_fills();
    let before_fill = reads.lock().unwrap().len();
    fill_now(&mut core, order_client_id_fill(name.as_str(), 1, 1.0, 100.0));
    close_bar(&mut core, "BTCUSDT", "1m", 120_000);
    quote_and_trade(&mut core, "BTCUSDT", 130_000);
    core.drive_strategy_feed_status(
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        FeedStatus::Disconnected,
    );

    let account = core
        .hot
        .engine
        .position_and_average_of_key("BTCUSDT".into(), vike_model::events::PositionSide::Both);
    assert_eq!(account.0, 3.0, "PREMISE: the account holds the hand buy and the mount's");
    let share = &core.hot.mount_attribution[0];
    assert_eq!(
        (share.size, share.average_price),
        (1.0, 100.0),
        "PREMISE: the share is the mount's"
    );
    let reads = reads.lock().unwrap().clone();
    let heard: Vec<&str> = reads.iter().map(|r| r.0).collect();
    for hook in ["bar", "order_event", "fill", "quote", "trade", "feed_status"] {
        assert!(heard.contains(&hook), "the {hook} lane was heard: {heard:?}");
    }
    let flat = (0.0_f64.to_bits(), 0.0_f64.to_bits());
    let held = (1.0_f64.to_bits(), 100.0_f64.to_bits());
    for (at, &(hook, position, average)) in reads.iter().enumerate() {
        let want = if at < before_fill { flat } else { held };
        assert_eq!(
            (position.to_bits(), average.to_bits()),
            want,
            "read {at} on `{hook}` ({position} at {average}) is the mount's share: {reads:?}"
        );
    }
}

/// **`on_fill` READS THE SHARE AFTER EACH FILL OF A BATCH** (the spec's §1, its fill row): ONE batch holds the mount's
/// first part (1 at 100), the operator's buy (2 at 130) and the mount's second part (1 at 120). Each `on_fill` reads
/// the row that fill just folded: 1 at 100, then 2 at 110; the operator's buy is in neither.
///
/// Pre-fix it read the account after each fill (the position and average the fold snapshotted beside
/// `AppliedFill::position_after`): 1 at 100, then 4 at 120.
#[test]
fn on_fill_reads_the_share_after_each_fill_of_a_batch() {
    let reads = Reads::default();
    let mut core = listener_core(vec![reader_mount("reader", 2.0, &reads)]);
    core.hot.engine.collect_applied_fills = true;
    close_bar(&mut core, "BTCUSDT", "1m", 60_000);
    let name = order_client_id_of(&core, 0);
    for fill in [
        order_client_id_fill(name.as_str(), 1, 1.0, 100.0),
        order_client_id_fill("manual-ticket", 1, 2.0, 130.0),
        order_client_id_fill(name.as_str(), 1, 1.0, 120.0),
    ] {
        core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
    }
    core.dispatch_applied_fills();
    assert_eq!(
        bits_on(&reads, "fill"),
        [(1.0_f64.to_bits(), 100.0_f64.to_bits()), (2.0_f64.to_bits(), 110.0_f64.to_bits())],
        "each fill hook reads the share that fill left: {:?}",
        reads.lock().unwrap()
    );
}

/// Buys on its first bar (`Tactics::entry`, one unit) and closes the whole position on its second
/// (`Tactics::close_all`): the close's size is what the broker says the strategy holds.
struct EnterThenCloseAll {
    bars: usize,
}

impl vike_tactics::Rule for EnterThenCloseAll {
    fn defaults(&self) -> vike_tactics::RuleDefaults {
        vike_tactics::RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, strategy: &mut vike_tactics::Tactics<'_>, _bar: &Bar) {
        self.bars += 1;
        match self.bars {
            1 => {
                strategy.entry(vike_model::OrderSide::Long);
            }
            2 => {
                strategy.close_all();
            }
            _ => {}
        }
    }
}

/// **A tactics strategy's `close_all` sells ONLY ITS OWN SHARE** (#5146's end-to-end pin, census §6): two mounts on
/// one symbol of one account, A a `RuleRun` that buys 1 and then closes all, B a strategy whose bid of 2 fills
/// between. A's close is a sell of 1, its share; B's 2 stay.
///
/// Pre-fix `Tactics::position` read the account through `broker.position`, so A's close sold 3, B's share with it.
#[test]
fn a_tactics_close_all_sells_only_its_own_share() {
    let reads = Reads::default();
    let run = vike_tactics::RuleRun::new(
        EnterThenCloseAll { bars: 0 },
        vike_marketdata::Symbol::new("BTCUSDT"),
    )
    .trade_size(vike_model::order_units(1.0));
    let closer = Mount {
        strategy: Box::new(run).into(),
        ..listener_mount("A", "1m", "closer", false, &Arc::default())
    };
    let mut core = listener_core(vec![closer, reader_mount("other", 2.0, &reads)]);
    core.hot.engine.collect_applied_fills = true;
    close_bar(&mut core, "BTCUSDT", "1m", 60_000); // A buys 1, B rests its bid of 2
    let (a, b) = (order_client_id_of(&core, 0), order_client_id_of(&core, 1));
    fill_now(&mut core, order_client_id_fill(a.as_str(), 1, 1.0, 100.0));
    fill_now(&mut core, order_client_id_fill(b.as_str(), 1, 2.0, 100.0));
    assert_eq!(
        (core.hot.mount_attribution[0].size, core.hot.mount_attribution[1].size),
        (1.0, 2.0),
        "PREMISE: each share holds its own fill"
    );
    let sent = core.hot.engine.client.submissions.len();
    close_bar(&mut core, "BTCUSDT", "1m", 120_000); // A closes all
    let close: Vec<(i32, f64)> =
        core.hot.engine.client.submissions[sent..].iter().map(|r| (r.side, r.qty)).collect();
    assert_eq!(close, [(-1, 1.0)], "A's close sells its own 1, never B's 2");
}
