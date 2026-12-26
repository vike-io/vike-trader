//! The pass reports itself and ends on its budget (v0.1.71 review, finding 6).

use super::*;

thread_local! {
    /// The milliseconds this test's thread has "spent" (the pass runs on the test's own thread).
    static SPENT_MS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A clock the facts below move: a base instant plus the milliseconds this thread has "spent".
fn fake_now() -> Instant {
    static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *BASE.get_or_init(Instant::now) + Duration::from_millis(SPENT_MS.with(std::cell::Cell::get))
}

/// The wait of a test pass: it moves the fake clock and sleeps nothing.
fn fake_sleep(pause: Duration) {
    SPENT_MS.with(|spent| spent.set(spent.get() + pause.as_millis() as u64));
}

/// Facts that answer the gatewayhub's per-venue lookup bucket (`burst` tokens, one back per 500 ms of the
/// fake clock): a spent bucket answers the transient `PROPERTIES_BUSY` wording with no admission.
struct Bucketed {
    burst: f64,
    state: std::sync::Mutex<(f64, u64)>,
    asks: AtomicUsize,
}

impl Bucketed {
    fn new(burst: u32) -> Self {
        Bucketed {
            burst: f64::from(burst),
            state: std::sync::Mutex::new((f64::from(burst), 0)),
            asks: AtomicUsize::new(0),
        }
    }
}

impl SymbolAdmitter for Bucketed {
    fn admission(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        let venue = route_key.venue.word();
        self.asks.fetch_add(1, SeqCst);
        let now = SPENT_MS.with(std::cell::Cell::get);
        let mut state = self.state.lock().unwrap();
        state.0 = (state.0 + (now - state.1) as f64 / 500.0).min(self.burst);
        state.1 = now;
        if state.0 < 1.0 {
            return Err(SymbolPropertiesRequestError::Daemon(SymbolPropertiesRefusal {
                code: SymbolPropertiesRefusalCode::Busy,
                reason: format!(
                    "{venue}: {} (per-symbol lookups are rate-limited to protect the venue's request \
                 budget; retry shortly)",
                    vike_gatewayhub_client::proto::PROPERTIES_BUSY
                ),
                refusal_id: None,
            }));
        }
        state.0 -= 1.0;
        Ok(admission(route_key, symbol))
    }
    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        Ok(Some(100.0))
    }
}

impl AccountReadiness for Bucketed {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}

fn many(n: usize) -> Vec<ReadmitTarget> {
    (0..n).map(|i| target("bybit", &format!("S{i}USDT"))).collect()
}

/// **A restore of more symbols than the bucket's burst is paced to the refill, not failed**: 25 symbols
/// against a burst of 10 admit all 25 in one pass (15 waits of 500 ms on the fake clock), none held back for
/// the retry thread.
#[test]
fn a_restore_past_the_lookup_burst_is_paced_to_the_refill_not_failed() {
    SPENT_MS.with(|spent| spent.set(0));
    let facts = Bucketed::new(10);
    let quiet = |_: &str| {};
    let pace = ReadmitPace::with_clock(Duration::from_secs(60), &quiet, fake_now, fake_sleep);
    let mut sent = Vec::new();
    let (done, missed) = readmit_and_price(&many(25), &facts, &pace, |c| sent.push(c));
    assert_eq!((done.sent, done.failed.len(), missed.len()), (25, 0, 0), "{:?}", done.failed);
    assert_eq!(sent.len(), 25);
    assert_eq!(SPENT_MS.with(std::cell::Cell::get), 15 * 500, "paced to the refill, no longer");
}

/// A bucket that stays spent is waited on [`MAX_PACED_ASKS`] times for ONE symbol, then the symbol is a
/// miss for the retry thread (not an endless wait), and the retry heals it once the bucket has refilled.
#[test]
fn a_bucket_that_stays_spent_ends_in_a_miss_the_retry_heals() {
    SPENT_MS.with(|spent| spent.set(0));
    let facts = Bucketed::new(0);
    let quiet = |_: &str| {};
    let pace = ReadmitPace::with_clock(Duration::from_secs(60), &quiet, fake_now, fake_sleep);
    let (done, missed) = readmit_and_price(&many(1), &facts, &pace, |_| {});
    assert_eq!(done.sent, 0);
    assert_eq!(missed.len(), 1);
    assert_eq!(facts.asks.load(SeqCst), 1 + MAX_PACED_ASKS as usize);
    assert!(done.failed[0].2.contains(vike_gatewayhub_client::proto::PROPERTIES_BUSY));

    // Time passes (the retry thread's pause), one token is back: the retry admits it.
    fake_sleep(Duration::from_secs(5));
    let mut sent = Vec::new();
    let left = retry_round(&missed, &Bucketed::new(10), |c| sent.push(c));
    assert!(left.is_empty() && sent.len() == 1, "{left:?}");
}

/// A pass whose budget is gone does not pause for a busy gatewayhub: it ends as before.
#[test]
fn a_spent_budget_does_not_wait_for_a_busy_gatewayhub() {
    SPENT_MS.with(|spent| spent.set(0));
    let facts = Bucketed::new(0);
    let quiet = |_: &str| {};
    let pace = ReadmitPace::with_clock(Duration::ZERO, &quiet, fake_now, fake_sleep);
    let (done, _) = readmit_and_price(&many(2), &facts, &pace, |_| {});
    assert_eq!((done.sent, facts.asks.load(SeqCst)), (0, 0));
    assert!(done.failed.iter().all(|(_, _, why)| why == OVER_BUDGET));
}

/// Facts whose every look "takes" `look_ms` on the fake clock and answers.
struct Slow {
    look_ms: u64,
}

impl SymbolAdmitter for Slow {
    fn admission(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        SPENT_MS.with(|spent| spent.set(spent.get() + self.look_ms));
        Ok(admission(route_key, symbol))
    }
    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        Ok(Some(100.0))
    }
}

impl AccountReadiness for Slow {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}

fn five() -> Vec<ReadmitTarget> {
    ["AUSDT", "BUSDT", "CUSDT", "DUSDT", "EUSDT"].map(|s| target("bybit", s)).to_vec()
}

/// Every symbol is announced BEFORE its round trip as `readmitting <venue> <k>/<n>` (then `pricing ...`),
/// so the `starting` stream moves with the pass; and a pass inside its budget changes nothing else.
#[test]
fn each_symbol_is_announced_before_its_round_trip() {
    // through the REAL reporter the daemon prints `{"kind":"starting"}` lines from
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = std::sync::Arc::clone(&lines);
    let progress = crate::server::starting::StartProgress::new()
        .with_reporter(move |text| sink.lock().unwrap().push(text.to_string()));
    let report = |text: &str| progress.phase(text);
    let pace = ReadmitPace::new(Duration::from_secs(3600), &report);
    let wanted = [target("bybit", "ETHUSDT"), target("bybit#B", "ETHUSDT")];
    let mut sent = Vec::new();
    let (done, missed) = readmit_and_price(&wanted, &Facts, &pace, |c| sent.push(c));
    assert_eq!((done.sent, missed.len()), (2, 0));
    assert_eq!(
        *lines.lock().unwrap(),
        [
            "readmitting bybit 1/2",
            "readmitting bybit 2/2",
            "pricing bybit 1/2",
            "pricing bybit 2/2"
        ]
    );
}

/// **The pass ends on its budget** (a fake clock: each look costs 20 s of a 45 s budget): the symbols
/// not reached are NOT asked, come back as failed with [`OVER_BUDGET`], and `readmit_and_price` turns them
/// into misses the retry thread admits; the symbols admitted but not yet priced are misses too (`told`).
#[test]
fn the_pass_ends_on_its_budget_and_hands_the_rest_to_the_retry() {
    let facts = Slow { look_ms: 20_000 };
    let quiet = |_: &str| {};
    let pace = ReadmitPace::with_clock(Duration::from_secs(45), &quiet, fake_now, fake_sleep);

    let mut sent = Vec::new();
    let (done, missed) = readmit_and_price(&five(), &facts, &pace, |c| sent.push(c));
    // looks at 0 s, 20 s, 40 s; the 60 s mark is past the budget
    assert_eq!(done.sent, 3);
    assert_eq!(sent.len(), 3);
    assert_eq!(done.failed.len(), 2);
    assert!(done.failed.iter().all(|(_, _, why)| why == OVER_BUDGET), "{:?}", done.failed);
    assert_eq!(
        missed,
        [
            missed_one("DUSDT", false),
            missed_one("EUSDT", false),
            // admitted, but the budget was gone before their price subscription
            missed_one("AUSDT", true),
            missed_one("BUSDT", true),
            missed_one("CUSDT", true),
        ]
    );
}

fn missed_one(symbol: &str, told: bool) -> ReadmitMiss {
    missed(symbol, told, 0)
}

/// A pass with no budget (the default, and every test above) asks everything however long it takes.
#[test]
fn the_default_pace_has_no_budget() {
    let (done, missed) =
        readmit_and_price(&five(), &Slow { look_ms: 3_600_000 }, &ReadmitPace::default(), |_| {});
    assert_eq!((done.sent, missed.len()), (5, 0));
}
