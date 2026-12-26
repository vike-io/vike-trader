//! A symbol admitted on demand: written once, converged, never a moved position.

use super::*;

// ---- a symbol admitted on demand -------------------------------------------------------------------

impl Script {
    /// The account holds an open position on the symbol, at whatever leverage the venue holds now.
    fn with_open_position(self) -> Self {
        for read in self.reads.lock().expect("script").iter_mut() {
            read.position_open = true;
        }
        self
    }
}

/// One write the bridge's verb saw: (the writing account's label text, symbol, figure).
type Write = (Option<String>, String, f64);

/// A bridge whose verb of interest is `set_symbol_leverage`: it logs every write as (the writing
/// account's label text, symbol, figure) and, unless told otherwise, makes the scripted venue HOLD what it
/// was written, so a write the venue accepted is what the next read sees.
struct Writer {
    venue: &'static str,
    /// What the venue holds for each symbol: the scripts its readers read.
    held: HashMap<String, Script>,
    /// `false`: the write is accepted and never lands (a key without trade permission).
    lands: bool,
    /// The write itself fails with this (a refusal: nothing changed on the venue).
    fails: Option<String>,
    /// The write's answer is lost (a timeout, a 5xx): `Ambiguous`, whether or not it `lands`.
    times_out: bool,
    writes: Mutex<Vec<Write>>,
}

impl Writer {
    fn new(venue: &'static str, symbols: &[(&str, Script)]) -> Self {
        Writer {
            venue,
            held: symbols
                .iter()
                .map(|(symbol, script)| ((*symbol).to_string(), script.clone()))
                .collect(),
            lands: true,
            fails: None,
            times_out: false,
            writes: Mutex::new(Vec::new()),
        }
    }

    fn never_landing(mut self) -> Self {
        self.lands = false;
        self
    }

    fn failing(mut self, why: &str) -> Self {
        self.fails = Some(why.to_string());
        self
    }

    /// The POST's answer never arrives (it lands or not as `lands` says).
    fn timing_out(mut self) -> Self {
        self.times_out = true;
        self
    }
}

impl VenueAdapter for Writer {
    fn venue(&self) -> vike_model::Venue {
        vike_model::Venue::from_word(self.venue).expect("a writer names a roster venue")
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        VenueAdapterDeclaration { addresses_accounts: true, ..PLANTED_DECLARATION }
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: None }
    }
    fn start(&self, _req: AdapterRequest<'_>) -> AdapterOutcome {
        AdapterOutcome::paper()
    }
    fn set_symbol_leverage(
        &self,
        inputs: &AdapterInputs<'_>,
        symbol: &str,
        leverage: f64,
    ) -> Result<(), LeverageWriteError> {
        self.writes.lock().expect("writes").push((
            inputs.account.text().map(str::to_string),
            symbol.to_string(),
            leverage,
        ));
        if let Some(why) = &self.fails {
            return Err(LeverageWriteError::Refused(why.clone()));
        }
        if self.lands
            && let Some(script) = self.held.get(symbol)
        {
            script.now_holding(leverage);
        }
        if self.times_out {
            return Err(LeverageWriteError::Ambiguous("POST timed out".to_string()));
        }
        Ok(())
    }
}

/// A lane over `writers` (one registry row each) whose readers read the writers' own scripts, and a fake
/// clock that records every wait. `on_build` runs whenever a reader is built.
struct World {
    lane: TradeLaneBridge,
    writers: HashMap<&'static str, &'static Writer>,
    waits: Arc<Mutex<Vec<Duration>>>,
    built: Arc<AtomicUsize>,
}

impl World {
    fn writes(&self, venue: &str) -> Vec<Write> {
        self.writers[venue].writes.lock().expect("writes").clone()
    }

    fn waited(&self) -> Duration {
        self.waits.lock().expect("waits").iter().sum()
    }
}

fn world(
    rows: &[vike_secrets::AccountRow],
    writers: Vec<Writer>,
    on_build: impl Fn() + Send + Sync + 'static,
) -> World {
    // Leaked: a registry row is `&'static`, and a test process is short.
    let writers: Vec<&'static Writer> =
        writers.into_iter().map(|w| &*Box::leak(Box::new(w))).collect();
    let registry: &'static [VenueAdapterRow] = Box::leak(
        writers.iter().map(|w| VenueAdapterRow::Adapter(*w)).collect::<Vec<_>>().into_boxed_slice(),
    );
    let by_venue: HashMap<&'static str, &'static Writer> =
        writers.iter().map(|w| (w.venue, *w)).collect();
    let built = Arc::new(AtomicUsize::new(0));
    let factory: ReaderFactory = {
        let (by_venue, built) = (by_venue.clone(), Arc::clone(&built));
        Arc::new(
            move |venue: &str,
                  _urls: &vike_venues::venue_urls::VenueUrls,
                  _credentials: &AccountCredentials<'_>,
                  _tier: AccountTier,
                  symbol: &str|
                  -> Result<Box<dyn LeverageReader>, String> {
                on_build();
                built.fetch_add(1, Ordering::SeqCst);
                let writer =
                    by_venue.get(venue).ok_or_else(|| format!("{venue} is not scripted"))?;
                let script = writer
                    .held
                    .get(symbol)
                    .ok_or_else(|| format!("{venue}: the venue lists no perpetual {symbol}"))?;
                Ok(Box::new(ScriptedReader(script.clone())))
            },
        )
    };
    let waits = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&waits);
    let pause = Arc::new(move |d: Duration| recorded.lock().expect("waits").push(d));
    let lane = lane_over(registry, rows, PostedReads::scripted(factory, pause));
    World { lane, writers: by_venue, waits, built }
}

/// **A perpetual admitted on demand is written ONCE and then SEEN holding the account's figure**, and
/// admitting it again finds the venue holding it and writes nothing (the venue is read, never assumed).
#[test]
fn a_symbol_admitted_on_demand_is_written_once_and_seen_holding_the_figure() {
    let default = AccountLabel::Default;
    let rows = [row(1, "bybit", AccountTier::Demo, &default, Some(10.0))];
    let eth = Script::holding(2.0);
    let w = world(&rows, vec![Writer::new("bybit", &[("ETHUSDT.P", eth.clone())])], || {});
    let (t, ask) = (account_key("bybit"), start(Some(10.0), None));

    assert_eq!(w.lane.symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT.P"), Some(Ok(10.0)));
    assert_eq!(
        w.writes("bybit"),
        [(None, "ETHUSDT.P".to_string(), 10.0)],
        "one write, through the bridge's own verb, naming the admitted symbol and the figure"
    );
    assert_eq!(w.waited(), Duration::ZERO, "the first read after the write saw it");

    // The same symbol admitted again (a refresh, a boot re-admission, a retell after a restart).
    assert_eq!(w.lane.symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT.P"), Some(Ok(10.0)));
    assert_eq!(w.writes("bybit").len(), 1, "the venue already holds it: nothing is written");

    // The ceilings lowered the ask below the row's figure: the lane writes the LOWER number.
    eth.now_holding(2.0);
    assert_eq!(
        w.lane.symbol_leverage(t, AccountTier::Demo, &start(Some(4.0), None), "ETHUSDT.P"),
        Some(Ok(4.0))
    );
    assert_eq!(w.writes("bybit").last(), Some(&(None, "ETHUSDT.P".to_string(), 4.0)));
}

/// **The venue is converged, not trusted**: a leverage the operator changed on the exchange since is
/// written back to the account's figure at the next admission, but never under an open position at
/// another number.
#[test]
fn a_leverage_changed_on_the_venue_is_converged_and_a_position_is_never_moved() {
    let default = AccountLabel::Default;
    let rows = [row(1, "bybit", AccountTier::Demo, &default, Some(10.0))];
    let eth = Script::holding(2.0);
    let w = world(&rows, vec![Writer::new("bybit", &[("ETHUSDT.P", eth.clone())])], || {});
    let (t, ask) = (account_key("bybit"), start(Some(10.0), None));
    assert_eq!(w.lane.symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT.P"), Some(Ok(10.0)));

    eth.now_holding(3.0);
    assert_eq!(
        w.lane.symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT.P"),
        Some(Ok(10.0)),
        "written back"
    );
    assert_eq!(w.writes("bybit").len(), 2);

    // A position opened meanwhile, and the operator moved the leverage under it: refused, not moved.
    let eth_open = Script::holding(3.0).with_open_position();
    let w = world(&rows, vec![Writer::new("bybit", &[("ETHUSDT.P", eth_open)])], || {});
    let Some(Err(why)) = w.lane.symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT.P") else {
        panic!("a position at another leverage must be refused");
    };
    assert!(why.contains("open position is held at 3x"), "{why}");
    assert!(w.writes("bybit").is_empty());
}

/// **Every refusal and failure is a reason and a venue left exactly as it was**: not plain cross or a
/// hedge account, a position at another leverage, a figure above the symbol's maximum, a read that
/// fails, a symbol the venue lists no perpetual for (spot, dated), a write the venue refuses, and a
/// write that is accepted and never lands (the whole bounded poll, then an error naming both numbers).
#[test]
fn every_refusal_is_a_reason_and_a_venue_left_as_it_was() {
    let default = AccountLabel::Default;
    let rows = [row(1, "bybit", AccountTier::Demo, &default, Some(10.0))];
    let (t, ask) = (account_key("bybit"), start(Some(10.0), None));

    let mut hedge = Script::holding(2.0);
    hedge.account = Err("the venue answered 2 position rows for ETHUSDT: hedge mode".to_string());
    let mut low = Script::holding(2.0);
    low.max = Some(5.0);
    let refused: [(&str, Script, &str); 4] = [
        ("hedge or not plain cross", hedge, "hedge mode"),
        (
            "a position at another leverage",
            Script::holding(3.0).with_open_position(),
            "open position is held at 3x",
        ),
        ("above the symbol's maximum", low, "above the venue's maximum of 5x"),
        ("a read that fails", Script::holding(2.0).timing_out_first(1), "could not be read"),
    ];
    for (what, script, reason) in refused {
        let w = world(&rows, vec![Writer::new("bybit", &[("ETHUSDT.P", script)])], || {});
        let got = w.lane.symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT.P");
        let Some(Err(why)) = got else { panic!("{what}: must be refused, got {got:?}") };
        assert!(why.contains(reason), "{what}: {why}");
        assert!(w.writes("bybit").is_empty(), "{what}: nothing is written");
        assert_eq!(w.waited(), Duration::ZERO, "{what}: nothing is polled");
    }

    // A symbol the venue lists no perpetual for: the reader cannot be built, so nothing is read or written.
    let w = world(&rows, vec![Writer::new("bybit", &[("ETHUSDT.P", Script::holding(2.0))])], || {});
    let got = w.lane.symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT_260725");
    assert!(matches!(&got, Some(Err(why)) if why.contains("lists no perpetual")), "{got:?}");
    assert!(w.writes("bybit").is_empty());

    // The venue refuses the write: its words, no poll.
    let writer = Writer::new("bybit", &[("ETHUSDT.P", Script::holding(2.0))])
        .failing("10005 permission denied");
    let w = world(&rows, vec![writer], || {});
    assert_eq!(
        w.lane.symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT.P"),
        Some(Err("the venue was not written: 10005 permission denied".to_string()))
    );
    assert_eq!((w.writes("bybit").len(), w.waited()), (1, Duration::ZERO));

    // The write is accepted and never lands: ONE write, the whole schedule, an error with both numbers.
    let writer = Writer::new("bybit", &[("ETHUSDT.P", Script::holding(2.0))]).never_landing();
    let w = world(&rows, vec![writer], || {});
    let got = w.lane.symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT.P");
    let Some(Err(why)) = got else { panic!("never held must be an error: {got:?}") };
    assert!(
        why.contains("still holds 2x") && why.contains("10x") && why.contains("just now"),
        "{why}"
    );
    assert_eq!(w.writes("bybit").len(), 1, "one write and no retry");
    assert_eq!(w.waited(), Duration::from_millis(5000));

    // A bridge that has no per-symbol verb (the trait's default) is an error, never a silent success.
    let (reads, _) = reads_over(&Script::holding(2.0));
    let got = lane(&rows, reads).symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT.P");
    assert!(
        matches!(&got, Some(Err(why)) if why.contains("writes no per-symbol leverage")),
        "{got:?}"
    );
}

/// **A write whose answer was lost (a timeout, a 5xx) is read back and never called refused**: the POST may have
/// landed, so the lane asks the venue; a venue SEEN holding the figure is the answer (one write, no retry), and
/// one that is not is an error that says the outcome was unknown, after the whole poll.
#[test]
fn a_write_whose_answer_was_lost_is_read_back_and_not_called_refused() {
    let default = AccountLabel::Default;
    let rows = [row(1, "bybit", AccountTier::Demo, &default, Some(10.0))];
    let (t, ask) = (account_key("bybit"), start(Some(10.0), None));

    // It had landed: the first read after the write sees the figure.
    let landed = Writer::new("bybit", &[("ETHUSDT.P", Script::holding(2.0))]).timing_out();
    let w = world(&rows, vec![landed], || {});
    assert_eq!(w.lane.symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT.P"), Some(Ok(10.0)));
    assert_eq!(w.writes("bybit").len(), 1, "one write and no retry");
    assert_eq!(w.waited(), Duration::ZERO);

    // It had not: the whole schedule, and the words say the outcome was unknown.
    let lost =
        Writer::new("bybit", &[("ETHUSDT.P", Script::holding(2.0))]).timing_out().never_landing();
    let w = world(&rows, vec![lost], || {});
    let got = w.lane.symbol_leverage(t, AccountTier::Demo, &ask, "ETHUSDT.P");
    let Some(Err(why)) = got else { panic!("a lost write that never landed is an error: {got:?}") };
    assert!(why.contains("outcome is unknown") && why.contains("POST timed out"), "{why}");
    assert!(why.contains("still holds 2x") && why.contains("10x"), "{why}");
    assert!(!why.contains("was not written"), "an unknown outcome is not a refusal: {why}");
    assert_eq!((w.writes("bybit").len(), w.waited()), (1, Duration::from_millis(5000)));
}

/// **Nothing is asked of a venue unless the whole gate opens**: no figure asked by the node (an older
/// tradehub, or none stated), a closed tier, a withheld start, a row that no longer states it, the
/// MOUNTED symbol (the start's own write and read-back), binance's SPOT symbol, and a venue with another
/// mechanism. No reader is built and nothing is written; the positive control proves the same world
/// does answer when it should.
#[test]
fn nothing_is_asked_of_a_venue_unless_the_whole_gate_opens() {
    let default = AccountLabel::Default;
    let bybit_rows = [row(1, "bybit", AccountTier::Demo, &default, Some(10.0))];
    let eth = [("ETHUSDT.P", Script::holding(2.0))];
    let t = account_key("bybit");
    let silent =
        |rows: &[vike_secrets::AccountRow], t: AccountRef, tier, s: &AdapterStart, symbol: &str| {
            let venue = t.venue.word();
            let w = world(rows, vec![Writer::new(venue, &eth)], || {});
            assert_eq!(w.lane.symbol_leverage(t, tier, s, symbol), None, "{venue} {symbol}");
            assert_eq!(w.built.load(Ordering::SeqCst), 0, "no reader was built");
            assert!(w.writes(venue).is_empty());
        };
    silent(&bybit_rows, t, AccountTier::Demo, &start(None, Some(3.0)), "ETHUSDT.P");
    let mut withheld = start(Some(10.0), None);
    withheld.withhold = Some(Withhold::DataOnly);
    silent(&bybit_rows, t, AccountTier::Demo, &withheld, "ETHUSDT.P");
    let cleared = [row(1, "bybit", AccountTier::Demo, &default, None)];
    silent(&cleared, t, AccountTier::Demo, &start(Some(10.0), None), "ETHUSDT.P");
    let live = [row(1, "bybit", AccountTier::Live, &default, Some(10.0))];
    silent(&live, account_key("bybit"), AccountTier::Live, &start(Some(10.0), None), "ETHUSDT.P");
    // The row states 10 and the start asks 12: the lane's own reading wins.
    silent(&bybit_rows, t, AccountTier::Demo, &start(Some(12.0), None), "ETHUSDT.P");
    // The mounted symbol is the start's, in any spelling of its case.
    silent(&bybit_rows, t, AccountTier::Demo, &start(Some(10.0), None), "BTCUSDT.P");
    silent(&bybit_rows, t, AccountTier::Demo, &start(Some(10.0), None), "btcusdt.p");
    // Hyperliquid's number is a cap read by its own path, not a posted one.
    let hl = [row(1, "hyperliquid", AccountTier::Demo, &default, Some(10.0))];
    silent(&hl, account_key("hyperliquid"), AccountTier::Demo, &start(Some(10.0), None), "ETH");

    // binance: a bare symbol is SPOT and gets no figure; the perpetual of the same name does.
    let binance_rows = [row(2, "binance", AccountTier::Demo, &default, Some(10.0))];
    let bt = account_key("binance");
    silent(&binance_rows, bt, AccountTier::Demo, &start(Some(10.0), None), "ETHUSDT");
    let w = world(
        &binance_rows,
        vec![Writer::new("binance", &[("ETHUSDT.P", Script::holding(2.0))])],
        || {},
    );
    assert_eq!(
        w.lane.symbol_leverage(bt, AccountTier::Demo, &start(Some(10.0), None), "ETHUSDT.P"),
        Some(Ok(10.0))
    );
    // bybit's spot pair is the bare USER name (decision 0290, `vike_catalog::names_spot_pair`, whose own test holds
    // the spelling of every venue): no figure, nothing said.
    silent(&bybit_rows, t, AccountTier::Demo, &start(Some(10.0), None), "DOGEUSDT");
}

/// **Two accounts and two venues admitting at once each get their own figure** (the keying lesson of
/// v0.1.76's hand-over record): bybit's default account (10x on ETHUSDT.P), bybit's ALT account (5x on
/// SOLUSDT.P) and okx's default account (3x on its swap) meet INSIDE their probes, and every write names the
/// account, symbol and figure of its own ask. The lane keeps nothing between asks, so there is nothing
/// to collide.
#[test]
fn two_accounts_and_two_venues_admitting_at_once_each_get_their_own_figure() {
    let default = AccountLabel::Default;
    let rows = [
        row(1, "bybit", AccountTier::Demo, &default, Some(10.0)),
        row(2, "bybit", AccountTier::Demo, &alt(), Some(5.0)),
        row(3, "okx", AccountTier::Demo, &default, Some(3.0)),
    ];
    let racing = Arc::new(AtomicBool::new(true));
    let arrived = Arc::new(AtomicUsize::new(0));
    let meet = {
        let (racing, arrived) = (Arc::clone(&racing), Arc::clone(&arrived));
        move || {
            if racing.load(Ordering::SeqCst) {
                arrived.fetch_add(1, Ordering::SeqCst);
                let deadline = Instant::now() + Duration::from_secs(5);
                while arrived.load(Ordering::SeqCst) < 3 && Instant::now() < deadline {
                    std::thread::yield_now();
                }
            }
        }
    };
    let w = world(
        &rows,
        vec![
            Writer::new(
                "bybit",
                &[("ETHUSDT.P", Script::holding(2.0)), ("SOLUSDT.P", Script::holding(2.0))],
            ),
            Writer::new("okx", &[("ETH-USDT-SWAP", Script::holding(1.0))]),
        ],
        meet,
    );

    let asks = [
        (account_key("bybit"), start(Some(10.0), None), "ETHUSDT.P", 10.0),
        (account_key("bybit#ALT"), start(Some(5.0), None), "SOLUSDT.P", 5.0),
        (account_key("okx"), start(Some(3.0), None), "ETH-USDT-SWAP", 3.0),
    ];
    let answers: Vec<_> = std::thread::scope(|scope| {
        let lane = &w.lane;
        let handles: Vec<_> = asks
            .iter()
            .map(|(t, s, symbol, _)| {
                scope.spawn(move || lane.symbol_leverage(*t, AccountTier::Demo, s, symbol))
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("an ask ended")).collect()
    });
    racing.store(false, Ordering::SeqCst);

    assert_eq!(arrived.load(Ordering::SeqCst), 3, "all three asks met inside their probes");
    for (answer, (_, _, symbol, figure)) in answers.iter().zip(&asks) {
        assert_eq!(answer, &Some(Ok(*figure)), "{symbol}");
    }
    let mut bybit = w.writes("bybit");
    bybit.sort_by(|a, b| a.1.cmp(&b.1));
    assert_eq!(
        bybit,
        [
            (None, "ETHUSDT.P".to_string(), 10.0),
            (Some("ALT".to_string()), "SOLUSDT.P".to_string(), 5.0),
        ],
        "each account's write carries its own label, symbol and figure"
    );
    assert_eq!(w.writes("okx"), [(None, "ETH-USDT-SWAP".to_string(), 3.0)]);
}
