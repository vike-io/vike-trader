//! One lane, several venues' default accounts: each keeps its own figure.

use super::*;

// ---- one lane, several venues' default accounts -----------------------------------------------------

/// The reads of several venues at once: each venue is read from ITS OWN script (they hold different
/// figures). `on_build` runs whenever a reader is built, which is where a test that races two starts
/// makes them meet.
fn reads_by_venue(
    scripts: &[(&str, &Script)],
    on_build: impl Fn() + Send + Sync + 'static,
) -> PostedReads {
    let scripts: HashMap<String, Script> =
        scripts.iter().map(|(venue, script)| ((*venue).to_string(), (*script).clone())).collect();
    let factory: ReaderFactory = Arc::new(
        move |venue: &str,
              _urls: &vike_venues::venue_urls::VenueUrls,
              _credentials: &AccountCredentials<'_>,
              _tier: AccountTier,
              _symbol: &str|
              -> Result<Box<dyn LeverageReader>, String> {
            on_build();
            let script = scripts.get(venue).ok_or_else(|| format!("{venue} is not scripted"))?;
            script.built.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(ScriptedReader(script.clone())))
        },
    );
    PostedReads::scripted(factory, Arc::new(|_: Duration| {}))
}

/// The default account of bybit (10x), okx (5x) and binance (10x), and of `oanda`, which posts nothing.
fn default_accounts() -> [vike_secrets::AccountRow; 4] {
    let default = AccountLabel::Default;
    [
        row(1, "bybit", AccountTier::Demo, &default, Some(10.0)),
        row(2, "okx", AccountTier::Demo, &default, Some(5.0)),
        row(3, "binance", AccountTier::Demo, &default, Some(10.0)),
        row(4, "oanda", AccountTier::Demo, &default, None),
    ]
}

/// The daemon's start of `venue`'s default account at demo asking `ask`; returns the account and start a later
/// re-ask on the running adapter presents.
fn start_default(
    lane: &TradeLaneBridge,
    venue: &str,
    ask: Option<f64>,
) -> (AccountRef, AdapterStart) {
    let (t, s) = (account_key(venue), start(ask, None));
    let (tx, _rx) = vike_execution::event_channel(8);
    drop(
        lane.start_adapter(t, AccountTier::Demo, &s, tx, None)
            .expect("the planted bridge comes up"),
    );
    (t, s)
}

/// **Three venues' default accounts hold different figures, and a tradehub-only restart re-asks each.**
/// The lease ends and the session does not, so every `AdapterStart` finds its adapter running and only
/// asks the lane for the figure again (`start_adapter_locked`): the record the original start wrote,
/// for THAT venue's account, must still answer, whatever else started on the lane since.
#[test]
fn default_accounts_of_three_venues_keep_their_own_figures_across_a_tradehub_only_restart() {
    let rows = default_accounts();
    let (bybit, okx, binance) =
        (Script::holding(10.0), Script::holding(5.0), Script::holding(10.0));
    let reads = reads_by_venue(&[("bybit", &bybit), ("okx", &okx), ("binance", &binance)], || {});
    let lane = lane_over(&MULTI_REG, &rows, reads);

    // The first boot: each start is followed by its own read-back.
    let asks = [("bybit", 10.0), ("okx", 5.0), ("binance", 10.0)];
    let started: Vec<_> = asks
        .iter()
        .map(|(venue, figure)| {
            let (t, s) = start_default(&lane, venue, Some(*figure));
            assert_eq!(
                lane.leverage_cap(t, AccountTier::Demo, &s),
                Some(Ok(*figure)),
                "{venue}: the first boot"
            );
            (t, s)
        })
        .collect();

    let reask = |when: &str| {
        for ((t, s), (venue, figure)) in started.iter().zip(asks) {
            assert_eq!(
                lane.leverage_cap(*t, AccountTier::Demo, s),
                Some(Ok(figure)),
                "{venue}: {when}"
            );
        }
    };
    reask("re-asked after a tradehub-only restart");

    // A venue that posts nothing starts its default account meanwhile: the three records stay.
    start_default(&lane, "oanda", None);
    reask("re-asked after oanda's default account started");
}

/// A default account of a venue that posts nothing clears only its OWN record: bybit's hand-over,
/// recorded by its start, still answers its read-back after oanda's start (which asks nothing).
#[test]
fn a_venue_that_posts_nothing_starting_does_not_wipe_another_venues_record() {
    let rows = default_accounts();
    let bybit = Script::holding(10.0);
    let lane = lane_over(&MULTI_REG, &rows, reads_by_venue(&[("bybit", &bybit)], || {}));
    let (t, s) = start_default(&lane, "bybit", Some(10.0));

    let (oanda, oanda_start) = start_default(&lane, "oanda", None);

    assert_eq!(lane.leverage_cap(t, AccountTier::Demo, &s), Some(Ok(10.0)));
    assert_eq!(
        lane.leverage_cap(oanda, AccountTier::Demo, &oanda_start),
        None,
        "oanda asked nothing"
    );
}

/// Two venues' default accounts start at the same moment, each between clearing its record and
/// writing it: the later write must not replace the earlier one's.
#[test]
fn two_default_accounts_starting_at_once_do_not_overwrite_each_other() {
    let rows = default_accounts();
    let (bybit, okx) = (Script::holding(10.0), Script::holding(5.0));
    // Each start meets the other inside its probe (a reader is built there), i.e. after its record was
    // cleared and before it is written. The wait is bounded: a start that never gets there still ends.
    let racing = Arc::new(AtomicBool::new(true));
    let arrived = Arc::new(AtomicUsize::new(0));
    let reads = reads_by_venue(&[("bybit", &bybit), ("okx", &okx)], {
        let (racing, arrived) = (Arc::clone(&racing), Arc::clone(&arrived));
        move || {
            if racing.load(Ordering::SeqCst) {
                arrived.fetch_add(1, Ordering::SeqCst);
                let deadline = Instant::now() + Duration::from_secs(5);
                while arrived.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
                    std::thread::yield_now();
                }
            }
        }
    });
    let lane = lane_over(&MULTI_REG, &rows, reads);

    let asks = [("bybit", 10.0), ("okx", 5.0)];
    let started: Vec<_> = std::thread::scope(|scope| {
        let lane = &lane;
        let handles: Vec<_> = asks
            .iter()
            .map(|(venue, figure)| scope.spawn(move || start_default(lane, venue, Some(*figure))))
            .collect();
        handles.into_iter().map(|h| h.join().expect("a start ended")).collect()
    });
    racing.store(false, Ordering::SeqCst);

    assert_eq!(arrived.load(Ordering::SeqCst), 2, "both starts met inside their probes");
    for ((t, s), (venue, figure)) in started.iter().zip(asks) {
        assert_eq!(lane.leverage_cap(*t, AccountTier::Demo, s), Some(Ok(figure)), "{venue}");
    }
}
