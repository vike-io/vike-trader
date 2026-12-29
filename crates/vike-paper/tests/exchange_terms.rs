//! **The `[exchange]` keys a paper book honours reach it** (`vike_paper::exchange_terms`, decision 0327).
//!
//! Two proofs, both below the daemon's loader (which cannot be seen from here; the one seam that sees it and this door is
//! `crates/vike-tradehub-core/src/paper_terms_tests.rs`'s `a_loaded_run_part_reaches_the_book_through_the_one_door`):
//!
//! - `each_key_of_the_run_part_reaches_its_option_on_the_book`: each key arms its builder by name
//!   ([`vike_paper::ExecutionClientPaper::armed_terms`]), a run part that states none, or a key at its default, arms
//!   nothing, and the maker law's word is the file's until `[exchange.quotes]` states one. It moved here from the
//!   daemon with `with_exchange`, its assertions unchanged.
//! - `every_paper_exchange_key_reaches_a_builder`: for each row of `vike_model::PAPER_EXCHANGE_KEYS`, a table that states
//!   only that key (beside its baseline) gives a book whose answer to ONE script of orders, bars, quotes and prints is
//!   not the baseline's. Each script validates itself: the same terms put through it twice give EQUAL transcripts, so a
//!   difference is the key's and not the script's noise. A new row of the table fails here until `proof_of` gives it a
//!   script.

use std::sync::Arc;

use vike_execution::ExecutionClient;
use vike_marketdata::{Bar, L2Book, L2BookLevel, Symbol};
use vike_model::{
    InBarRules, LadderSpec, LadderTarget, OrderRequest, OrderType, PAPER_EXCHANGE_KEYS,
    ProfileExchange, ProfileExchangeQuotes, Venue, build_ladder, build_order_list,
};
use vike_order_sessions::test_support::{key, table};
use vike_paper::{ExecutionClientPaper, exchange_terms};

const SYMBOL: &str = "BTCUSDT";
const MINUTE: i64 = 60_000;

fn plain() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Sim, SYMBOL, 0.0, 0.0, 0.0)
}

/// A plain book given `exchange` and the files' maker-law word `optimistic_by_file`, through the one door.
fn book_under(exchange: &ProfileExchange, optimistic_by_file: bool) -> ExecutionClientPaper {
    exchange_terms(plain(), exchange, optimistic_by_file)
}

/// `[exchange.in_bar]` stating the path walk and nothing else.
fn walked() -> ProfileExchange {
    ProfileExchange {
        in_bar: Some(InBarRules { path_walk: true, ..Default::default() }),
        ..Default::default()
    }
}

/// `[exchange.in_bar]` stating `rules`.
fn ruled(rules: InBarRules) -> ProfileExchange {
    ProfileExchange { in_bar: Some(rules), ..Default::default() }
}

/// `[exchange.quotes]` stating the maker law `maker`.
fn quoted(maker: bool) -> ProfileExchange {
    ProfileExchange { quotes: Some(ProfileExchangeQuotes { maker }), ..Default::default() }
}

/// The queue model `risk_averse`, seeded `depth` deep when stated.
fn queued(depth: Option<f64>) -> ProfileExchange {
    ProfileExchange {
        queue_model: Some("risk_averse".to_string()),
        queue_seed_depth: depth,
        ..Default::default()
    }
}

/// **Each key of the run part reaches its option on the paper book** (decision 0327), and a run part that states none,
/// or states a key at its default, hands the book nothing: its terms pointer stays empty, the plain book byte for
/// byte. The maker law's word is the file's while the run part states no `[exchange.quotes]`, and a stated one wins
/// over the file, as in a backtest.
#[test]
fn each_key_of_the_run_part_reaches_its_option_on_the_book() {
    let none = ProfileExchange::default();
    assert!(book_under(&none, false).armed_terms().is_empty(), "no key: the plain book");
    let off = InBarRules::default();
    for (exchange, armed) in [
        (ProfileExchange { volume_limit: Some(0.1), ..Default::default() }, &["volume_limit"][..]),
        (walked(), &["path_walk"]),
        (ProfileExchange { order_latency_ms: 50, ..Default::default() }, &["latency"]),
        (ProfileExchange { fill_latency_ms: 20, ..Default::default() }, &["latency"]),
        (quoted(true), &["maker_law"]),
        (
            ProfileExchange { fill_model: Some("l2book".to_string()), ..Default::default() },
            &["book_walk"],
        ),
        (queued(Some(3.0)), &["queue_model"]),
        // the in-bar rules that order the book, a backtest on the core's alone (`with_in_bar`)
        (ruled(InBarRules { price_order: true, ..off }), &["in_bar"]),
        (ruled(InBarRules { path_walk: true, queue_order: true, ..off }), &["path_walk", "in_bar"]),
        (ruled(InBarRules { trail_from_fill: true, ..off }), &["in_bar"]),
        (ruled(InBarRules { committed_stops: true, ..off }), &["in_bar"]),
        // the core's rules, and the ties rule alone, hand the book nothing
        (ruled(InBarRules { fill_at_close: true, reduce_only_at_fill: true, ..off }), &[]),
        (ruled(InBarRules { ties_in_placement_order: true, ..off }), &[]),
    ] {
        assert_eq!(book_under(&exchange, false).armed_terms(), armed, "{exchange:?}");
    }
    let at_default = ProfileExchange {
        order_latency_ms: 0,
        fill_latency_ms: 0,
        cash_gate: false,
        ..Default::default()
    };
    assert!(
        book_under(&at_default, false).armed_terms().is_empty(),
        "keys at their default hand nothing"
    );
    assert_eq!(book_under(&none, true).armed_terms(), ["maker_law"], "the file's word");
    assert!(
        book_under(&quoted(false), true).armed_terms().is_empty(),
        "a stated law wins over the file's"
    );
}

// ── the scripts: ONE fixed run each, whose transcript a book's terms change ──────────────────────────────────────

/// What the book emitted since the last call, as one line of the transcript: WHEN a book speaks is part of its answer.
fn hear(book: &mut ExecutionClientPaper, log: &mut Vec<String>) {
    log.push(format!("{:?}", std::iter::from_fn(|| book.poll_events()).collect::<Vec<_>>()));
}

fn bar(ts: i64, o: f64, h: f64, l: f64, c: f64, volume: f64) -> Bar {
    Bar { timestamp: ts, open: o, high: h, low: l, close: c, volume, symbol: None }
}

fn order(
    id: &str,
    kind: OrderType,
    side: i32,
    qty: f64,
    price: Option<f64>,
    at: i64,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: Venue::Sim,
        symbol: SYMBOL.into(),
        side,
        qty,
        order_type: kind,
        price,
        timestamp: at,
        ..Default::default()
    }
}

fn quote(book: &mut ExecutionClientPaper, at: i64, bid: f64, ask: f64) {
    book.on_tick_quote_key(Symbol::new(SYMBOL), bid, ask, at);
}

fn print(book: &mut ExecutionClientPaper, at: i64, price: f64, size: f64) {
    book.on_tick_trade_key(Symbol::new(SYMBOL), price, size, at);
}

/// An L2 snapshot of `bids` and `asks`, `(price, size)` each, best first.
fn shown(bids: &[(f64, f64)], asks: &[(f64, f64)]) -> Arc<L2Book> {
    let level = |&(p, q): &(f64, f64)| L2BookLevel::new(p, q);
    let mut b = L2Book::new(0.01);
    b.apply_snapshot(
        1,
        &bids.iter().map(level).collect::<Vec<_>>(),
        &asks.iter().map(level).collect::<Vec<_>>(),
    );
    Arc::new(b)
}

/// **`volume_limit`**: a market buy of 2 meets a bar that traded 4. Uncapped it fills whole; under a cap of a tenth it
/// takes 0.4 and the rest ends.
fn market_into_a_thin_bar(book: &mut ExecutionClientPaper) -> Vec<String> {
    let mut log = Vec::new();
    book.on_bar(&bar(0, 100.0, 100.0, 100.0, 100.0, 10.0));
    book.submit(&order("m", OrderType::Market, 1, 2.0, None, 0), &table()).unwrap();
    book.on_bar(&bar(MINUTE, 101.0, 101.0, 101.0, 101.0, 4.0));
    hear(book, &mut log);
    log
}

/// **`in_bar.path_walk`**: a long of 1 under a stop at 90 and a target at 110 meets a bar opening at 108, rising to
/// 112 and falling to 89 before it closes at 100. The one bar's pass resolves the stop first (adverse first); the walk
/// reaches the target first, on the open's way to the nearer extreme, and fills it there.
fn both_exits_inside_one_bar(book: &mut ExecutionClientPaper) -> Vec<String> {
    let mut log = Vec::new();
    let spec = LadderSpec {
        venue: Venue::Sim,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        entry_price: None,
        stop_loss: 90.0,
        targets: vec![LadderTarget { price: 110.0, qty: 1.0 }],
        account: None,
    };
    let ids = vec![key("entry"), key("stop"), key("t1")];
    for leg in build_order_list(&build_ladder(&spec).unwrap(), &ids, &table()).unwrap() {
        book.submit(&leg, &table()).unwrap();
    }
    book.on_bar(&bar(1_000, 100.0, 100.0, 100.0, 100.0, 0.0)); // the entry fills; the exits arm
    hear(book, &mut log);
    book.on_bar(&bar(2_000, 108.0, 112.0, 89.0, 100.0, 0.0));
    hear(book, &mut log);
    log
}

/// **`order_latency_ms` and `fill_latency_ms`** (the quote clock): a market buy sent on a standing quote. With no
/// latency it fills at that quote and the core hears it at once; an entry latency of 250 ms keeps it in flight past the
/// quotes of 100 and 200, and a response latency of 250 ms holds what was heard until the quote of 300.
fn market_on_a_standing_quote(book: &mut ExecutionClientPaper) -> Vec<String> {
    let mut log = Vec::new();
    quote(book, 0, 99.0, 100.0);
    book.submit(&order("m", OrderType::Market, 1, 1.0, None, 0), &table()).unwrap();
    hear(book, &mut log);
    for at in [100, 200, 300, 400] {
        quote(book, at, 99.0, 100.0);
        hear(book, &mut log);
    }
    log
}

/// **`fill_model = "l2book"`**: a market buy of 2 rests while no quote stands; the next print judges it against the
/// last book handed. A book that takes no L2 book judges nothing on a print.
fn market_into_a_shown_book(book: &mut ExecutionClientPaper) -> Vec<String> {
    let mut log = Vec::new();
    book.on_l2_book(Symbol::new(SYMBOL), &shown(&[(99.0, 5.0)], &[(100.0, 1.0), (100.5, 4.0)]));
    book.submit(&order("m", OrderType::Market, 1, 2.0, None, 1), &table()).unwrap();
    hear(book, &mut log);
    print(book, 5, 99.9, 0.5);
    hear(book, &mut log);
    log
}

/// **`queue_model`**: a bid of 4 at 99 behind the 5 the book shows there meets a print of 7 at 99: with the queue it
/// fills the excess, 2, and rests on; with none, a print judges nothing.
fn bid_behind_a_shown_queue(book: &mut ExecutionClientPaper) -> Vec<String> {
    let mut log = Vec::new();
    book.on_l2_book(Symbol::new(SYMBOL), &shown(&[(99.0, 5.0)], &[(101.0, 5.0)]));
    book.submit(&order("l", OrderType::Limit, 1, 4.0, Some(99.0), 1), &table()).unwrap();
    hear(book, &mut log);
    print(book, 2, 99.0, 7.0);
    hear(book, &mut log);
    log
}

/// **`queue_seed_depth`**: the same bid with no book shown, so the size ahead of it is the seed. Seeded 0 the print of
/// 7 fills all 4; seeded 5 it fills the 2 in excess.
fn bid_behind_a_seeded_queue(book: &mut ExecutionClientPaper) -> Vec<String> {
    let mut log = Vec::new();
    book.submit(&order("l", OrderType::Limit, 1, 4.0, Some(99.0), 1), &table()).unwrap();
    hear(book, &mut log);
    print(book, 2, 99.0, 7.0);
    hear(book, &mut log);
    log
}

/// **`quotes.maker`**: a market buy of 1 and, after it, a limit buy of 1 at 99 (a plain GTC limit: a quote of the maker
/// law) rest into one bar, which opens at 100 and falls to 98, so both fill on it. The ordinary pass fills them in the
/// book's order (a stable sort that puts stops first, and neither is one), the market first; the maker law judges its
/// quote FIRST (`crates/vike-paper/src/client/maker.rs`'s module doc), so the limit's fill is heard before the market's.
fn market_then_a_resting_limit(book: &mut ExecutionClientPaper) -> Vec<String> {
    let mut log = Vec::new();
    book.on_bar(&bar(0, 100.0, 100.0, 100.0, 100.0, 10.0));
    book.submit(&order("m", OrderType::Market, 1, 1.0, None, 0), &table()).unwrap();
    book.submit(&order("l", OrderType::Limit, 1, 1.0, Some(99.0), 0), &table()).unwrap();
    hear(book, &mut log);
    book.on_bar(&bar(MINUTE, 100.0, 100.0, 98.0, 99.0, 10.0));
    hear(book, &mut log);
    log
}

// ── the rows ─────────────────────────────────────────────────────────────────────────────────────────────────────

/// One key's proof: `profile` states the key (beside what `baseline` states), and the two books put through `script`
/// must not answer alike.
struct Proof {
    profile: ProfileExchange,
    baseline: ProfileExchange,
    script: fn(&mut ExecutionClientPaper) -> Vec<String>,
}

fn by_script(
    profile: ProfileExchange,
    baseline: ProfileExchange,
    script: fn(&mut ExecutionClientPaper) -> Vec<String>,
) -> Option<Proof> {
    Some(Proof { profile, baseline, script })
}

/// How the table row `key` is proved, or `None` for a row nothing here proves yet.
fn proof_of(key: &str) -> Option<Proof> {
    let bare = ProfileExchange::default();
    match key {
        "volume_limit" => by_script(
            ProfileExchange { volume_limit: Some(0.1), ..Default::default() },
            bare,
            market_into_a_thin_bar,
        ),
        "in_bar.path_walk" => by_script(walked(), bare, both_exits_inside_one_bar),
        "order_latency_ms" => by_script(
            ProfileExchange { order_latency_ms: 250, ..Default::default() },
            bare,
            market_on_a_standing_quote,
        ),
        "fill_latency_ms" => by_script(
            ProfileExchange { fill_latency_ms: 250, ..Default::default() },
            bare,
            market_on_a_standing_quote,
        ),
        "fill_model" => by_script(
            ProfileExchange { fill_model: Some("l2book".to_string()), ..Default::default() },
            bare,
            market_into_a_shown_book,
        ),
        "queue_model" => by_script(queued(None), bare, bid_behind_a_shown_queue),
        // a seed is read only beside a queue model, so its baseline is that model unseeded
        "queue_seed_depth" => by_script(queued(Some(5.0)), queued(None), bid_behind_a_seeded_queue),
        // one limit alone fills alike under both laws; the order a market and a quote fill in does not
        "quotes.maker" => by_script(quoted(true), bare, market_then_a_resting_limit),
        _ => None,
    }
}

/// **Every key the paper book honours reaches a builder** (`vike_model::PAPER_EXCHANGE_KEYS`): a table stating only
/// that key hands the book a term, and the book answers one script of orders, bars, quotes and prints otherwise than
/// the baseline's, while each of the two answers the same on a second run (the control: a script whose transcript
/// moves from run to run proves nothing). A key the table gains is red here until [`proof_of`] proves it.
#[test]
fn every_paper_exchange_key_reaches_a_builder() {
    for &key in PAPER_EXCHANGE_KEYS {
        let Some(Proof { profile, baseline, script }) = proof_of(key) else {
            panic!("`{key}` is a row of PAPER_EXCHANGE_KEYS that `proof_of` does not prove");
        };
        let (stated, before) = (profile.stated_keys(), baseline.stated_keys());
        assert!(
            stated.contains(&key) && !before.contains(&key),
            "{key}: the profile states it, the baseline does not"
        );
        assert_eq!(stated.len(), before.len() + 1, "{key}: the two differ by this key alone");
        let run = |terms: &ProfileExchange| script(&mut book_under(terms, false));
        let (with, without) = (run(&profile), run(&baseline));
        assert_eq!(with, run(&profile), "`{key}`: the script reads differently run to run with it");
        assert_eq!(
            without,
            run(&baseline),
            "`{key}`: the script reads differently run to run without it"
        );
        assert_ne!(
            with, without,
            "`{key}` handed its book nothing: the script reads the same with and without it"
        );
    }
}
