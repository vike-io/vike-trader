//! The command line: the `clap` struct the argv is read into, the parse into a [`Launch`] (serve,
//! and record if a profile was named), and `--help` (decision 0155).
//!
//! `clap` reads the argv; `vike_utility::cli::Program` decides what `clap` leaves to the program (the
//! one error path and exit code 2, `-h`/`--help` and `-V`/`--version` to stdout and exit 0, a blank
//! value refused, a typo refused with a suggestion, a repeated flag refused). What stays HERE, after
//! the parse, is every cross-flag rule: two profile sources, a companion flag without a profile,
//! `--tick-secs > 0`, `--exit-on-silence` with detection off.

use std::path::PathBuf;

use vike_utility::cli::{CliExit, Program, USAGE_EXIT};

/// The name every message of this program carries: `vike-datahub: <message>`, and the `Usage:` line.
const BIN: &str = "vike-datahub";

/// What `--help` prints after the flags: the settings rows and the credential store this daemon
/// reads, none of which is on the command line.
const SETTINGS_HELP: &str = "\
settings (rows of the settings database: `vike-trader config set <key> <value>`, then restart; no
environment variable reaches any of them, and a retired one refuses startup naming its row):
  config.datahub_bind_addr
                       listen address (default 127.0.0.1:7878). A non-loopback address is
                       refused at startup unless flags.datahub_allow_public_bind is also on
                       AND the access list can be read (see the credential store below).
                       The handshake is plaintext even though every connection authenticates,
                       so it is meant to be reached over an SSH tunnel
                       (ssh -L 7878:localhost:7878 <box>).
  flags.datahub_allow_public_bind
                       the explicit opt-in for a non-loopback bind. It consents to being
                       REACHABLE, and is not sufficient on its own: with a settings database
                       this server cannot read (so no access list) the bind is still REFUSED,
                       because the opt-in is not consent to serve a store write and a store
                       REMOVAL unauthenticated. Otherwise it proceeds behind a logged warning
                       naming what is exposed.

credential store (the settings database, <project>/settings/rows/settings.db beside its keys in
<project>/settings/db/keys.db, db/vike.db before the split — the only store;
`vike-trader secrets path` prints it):
  access list          who may connect (decision 0288): every connection completes the
                       handshake, signed by a device key on this server's access list, and the
                       device's role decides what it reaches. observe: history + catalog.
                       control: the above, plus the Backfill and ImportArchive store writes and
                       the DeleteSeries store REMOVAL. (The Run* verbs, which COMPILE
                       CLIENT-SUPPLIED RHAI, moved to `vike-backend backtesthub --addr`.)
                       `vike-trader backend mint-missing` registers this box's own devices (the
                       server install runs it at every start), `vike-trader access add` another,
                       and `vike-trader access ls` shows who may do what; an empty list admits
                       nobody.
  oanda API_KEY        NOT read by this server: it reads NO venue credential (its handle is
                       opened without them, decision 0164). The practice account's OANDA API
                       token (the `API_KEY` field of the active unlabelled oanda account at
                       tier `demo`) is held and read by the GATEWAYHUB (docs/decisions/0097),
                       once per Backfill request, and dropped when the request ends. Store it in
                       the GATEWAYHUB's own project (`vike-trader secrets set --id <ID>
                       API_KEY`, run from that project's folder; docs/ops/oanda-history.md): a
                       key stored in any other project is read by nothing. This server only
                       asks the gatewayhub for the candles (control scope, `backfill-serve`
                       build); with no key there, that Backfill is refused naming the fix.
                       No Observe verb reaches it, and a live-account key is never read.

more settings rows:
  config.store_root    hist-store root; unset, falls through a repo checkout if this machine has
                       one, this project's own market_data/hist, then a per-user dir. ⚠ Write it
                       on a box that already records: without it the daemon opens the project
                       default, not the store it has been filling.
  flags.datahub_live   true ARMS the LIVE MARKET-DATA plane: this daemon becomes
                       the single subscriber to each venue's book/depth/tape and pushes them to
                       clients over the MarketDataSubscribe stream. false (the default) = off, and off is
                       byte-identical to a build without the plane — no venue socket, no
                       `market_data` capability in Welcome.features, MarketDataSubscribe refused by name.
                       ⚠ It spends VENUE-API budget from THIS BOX'S IP, shared with the
                       order-signing daemon, which is why it is an explicit operator act and why
                       the per-venue key cap and the 60 s linger exist.
  config.datahub_live_resident
                       comma-separated `venue:symbol:lane` entries PINNED at startup (lane is one of
                       depth|book|trades|quotes), e.g. `binance:BTCUSDT.P:depth,oanda:EUR_USD:quotes`.
                       A resident key has a refcount FLOOR of 1 and is never released, so a hot
                       symbol's ladder paints on the first DOM open instead of waiting on a REST
                       re-seed, and the daemon's traded pair stays observable with no desktop
                       attached. No row = an EMPTY resident set, which is a real configuration:
                       the hub still serves on-demand keys. A resident key of a credentialed venue
                       is the one thing on this plane that logs in at that venue.
  config.datahub_md_attach_venues
                       comma-separated credentialed venues this plane serves, e.g. `oanda,ig`. A
                       desktop may then only JOIN a key a strategy, the recorder or a resident row
                       holds: it opens no client and causes no login. No row = none.
  config.node_idle_read_timeout_ms
                       how long a connection may go without a request frame before this server
                       closes it, in milliseconds. Default 300000 (five minutes), accepted from
                       120000 to 3600000 and refused outside that, at the write and at startup.
                       It bounds the gap BETWEEN requests, never the length of one. A client that
                       holds one connection across a longer idle gap (the desktop's history store)
                       is reaped and its next read dials again, so shorten it knowingly. The
                       backtesthub reads the same row.
  config.md_heartbeat_ms
                       how often a market-data stream writes a heartbeat when it has nothing else
                       to say, in milliseconds. Default 15000, accepted from 1000 to 60000. The
                       period rides the MarketDataSubscribed reply, so each client's read deadline
                       (three periods, never under 45 s) follows it.
  config.accesshub_datahub_slots
                       how many connections the research cloud's door may hold to this server at
                       once. Default 8, accepted from 1 to 32. A door connection past it is
                       answered hub.session.share_full and closed.
  config.recorder_retention_days_by_kind
                       how many days the maintenance pass keeps each KIND of stored series, as
                       `kind:days,kind:days`, e.g. `book:14,depth:14,trade:90` (`quote@recorder:30` and
                       `bar@recorder:30` are a lane's own). Absent or empty =
                       the recorder profile's scalar retention_days decides every kind (absent
                       by default: keep everything). A kind named here uses its own days instead.
                       ⚠ IRREVERSIBLE: every pass DELETES that kind's parts older than its days,
                       history a backfill filled included; the only way back is to fetch the
                       window again. The account kinds equity, exec_fill, exec_forecast,
                       exec_funding and exec_order (the operator's own record) are refused by
                       name, as are an unknown kind, a duplicate and 0 days.
                       Acts only in a process that runs maintenance (a recording profile with
                       interval_secs above 0); anywhere else the startup log says it deletes
                       nothing.
  config.datahub_news_poll_secs, config.datahub_calendar_poll_secs,
  config.datahub_equity_poll_secs
                       how often the tool-feeds lane re-polls the news RSS feeds (default 300),
                       the economic calendar (default 1800) and the three equity calendars
                       (earnings, dividends, IPOs; default 1800), in seconds, 60 to 86400. The
                       desktop reads the cadence from the reply and flags a feed STALE past three
                       cadences. ⚠ Finnhub and FMP are KEYED and rate-limited per key: the quota
                       is the operator's, and this tree cannot verify any provider's limit.
  config.datahub_sec_user_agent
                       who the SEC download says it is: a name and a contact email, the whole
                       User-Agent (`Example Research admin@example.com`), as SEC's fair-access
                       policy asks. Unset (the default) downloads nothing from SEC: declare your
                       own, never another install's. At most 10 requests a second are sent.
  config.datahub_renew, config.datahub_renew_at_utc
                       the KEEP-FRESH scheduler: what this daemon renews once a day, at HH:MM UTC.
                       Entries joined by commas: `fetch:VENUE:SYMBOL:INTERVAL` (the backfill of
                       `data history fetch`; SYMBOL `*` = every series the store keeps of that venue
                       and interval, INTERVAL `*` = every bar interval it keeps; a `*` never renews
                       funding), `import:dukascopy-bi5:NAME` (the archive
                       download and import of `data history import … --fetch`; NAME `*` = every
                       stored Dukascopy instrument, its stored bar intervals derived) and
                       `vikedata:hyperliquid` (data.vike.io, a data provider: the cohorts, bars
                       and funding the config.vikedata_hl_* rows name, as `vike-backend vikedata
                       --schedule` fetches them; key VIKE_API_KEY). Both unset by
                       default: nothing is renewed. Read at start: restart after changing them.
  config.datahub_renew_days, config.datahub_renew_pause_ms
                       the days each run re-asks (default 3, 1 to 31; stored bars are skipped) and
                       the pause between two of its requests (default 1000 ms, 0 to 60000).
  config.catalog_update_at_utc, config.catalog_update_off
                       the daily UPDATE of the kept instrument lists: at HH:MM UTC (default 03:10)
                       every venue's list is read through the gatewayhub and only what changed is
                       written (a changed row, a new instrument, a delisted one). `true` in the
                       second row turns it off. Read at start: restart after changing them.
  config.optional_writes_min_free_mib
                       the free-space floor, in MiB, of the OPTIONAL writers (the live-bar and
                       text recorders, the execution stream's forecast rows): below the larger of it
                       and 5% of the store's filesystem they write nothing and say so, so they
                       never fill the disk the journal shares. Default 10240 (10 GiB).
  flags.datahub_chart_seed
                       true ARMS the CHART-GAP SEED lane: a client whose chart has
                       no bars for a (venue, symbol, interval) may ask this daemon to fetch ONE
                       bounded window of klines into its own store. false = off, and off is
                       byte-identical to a build without the lane except in one respect that is
                       deliberate: the verb is still ANSWERED, successfully, having fetched
                       nothing. (The `seed_series` capability is absent from Welcome.features
                       either way, so a client that reads the handshake names this row to its
                       operator instead of drawing an empty chart.)
                       ⚠ It spends VENUE-API budget from THIS BOX'S IP, shared with the
                       order-signing daemon, and the client holds only an OBSERVE key — which is
                       why it is an explicit operator act. The server owns every bound: which
                       venues (this build's collector table), which intervals, how much history,
                       how often, and how many distinct series this process will ever seed. The
                       client names a series and nothing else.
                       Needs a build carrying `--features backfill-serve` (the same collectors
                       Request::Backfill uses — this lane adds no venue code of its own).
                       docs/decisions/0058-a-chart-gap-fetch-is-an-observe-verb.md is the record.
  (the VENUE-CATALOG lane is ON BY DEFAULT)
                       A client may ask this daemon for ONE venue's PUBLIC instrument list, and
                       since docs/decisions/0066 that is the DEFAULT: without an instrument list
                       you cannot pick a symbol, so a lane that was off by default meant the
                       product did not work out of the box.
                       ⚠ THE SWITCH IS ITS REFUSAL, the flags.venue_catalog_off row:
                         vike-trader config set flags.venue_catalog_off true
                       Refused, the verb
                       is still ANSWERED, successfully, having fetched nothing, and the
                       `venue_catalog` capability is absent from Welcome.features — so a client
                       that reads the handshake names the refusal to its operator instead of
                       showing an EMPTY symbol list, which for `ig` and `ibkr` would be
                       indistinguishable from the truth.
                       ⚠ It spends VENUE-API budget from THIS BOX'S IP, shared with the
                       order-signing daemon, and the client holds only an OBSERVE key. The server
                       owns every bound: which venues (this build's provider table), how often
                       (a per-venue token bucket, keyed PER VENUE so an expensive venue spends its
                       own budget), how long an answer is reused (a TTL), and how many instruments
                       one listing may carry. None of those moved when the default did — they are
                       what bounds the cost, and the switch never did.
                       ⚠ It writes NOTHING to the store: no rows, no partition, nothing
                       ListSeries/Inventory/Coverage can see and nothing DeleteSeries can reach.
                       ⚠ No CREDENTIALED venue is reachable through it at any setting. alpaca can
                       only be listed by authenticating as you, and the provider table refuses
                       it by construction rather than by a switch (oanda and ctrader are listed
                       only from what a running account of theirs already read).
                       docs/decisions/0062-a-venue-catalog-fetch-is-an-observe-verb-and-not-a-write.md
                       docs/decisions/0066-the-venue-catalog-is-on-by-default-and-the-switch-is-its-refusal.md
  flags.start_history_from_store
                       true makes the strategy lane serve a strategy's START HISTORY from this store
                       first: when a strategy subscribes bars of a saved venue (OANDA so far), the
                       store's last closed bars go out as a seed before the venue is asked, and the
                       venue is asked only for the span the store lacks: ONE OANDA history call (a
                       gatewayhub dial and token read) per subscription whose store trails, with no
                       rate bound beyond the three saved keys. A hole inside the history, a weekend
                       included, withholds it. false (the default) = the strategy gets exactly what
                       the venue seeds; the lane still SAVES the closed bars of the keys it holds,
                       writes one comparison line per subscription, and writes the bars of the
                       venue's seed that the store lacks (the newest 300) into the store.
                       The switch is per daemon, not per key: at most THREE keys are saved, and a
                       symbol with an underscore (EUR_USD) never is.
                       Saving needs a recording profile with maintenance (a closed bar is one file
                       until a pass merges them); without one the startup log says nothing is saved.
  flags.datahub_csv_upload
                       true ARMS the CSV UPLOAD: a client holding only the OBSERVE key (Studio's
                       Data pane, `vike-trader data history import csv-bars --file`) may send a user's
                       CSV from its own machine into a NEW user-<label> series of this store, never
                       a venue's series and never one that already holds rows. One upload or
                       import at a time, each file at most the csv-bars format's cap, and a count
                       cap on user series. false (the default) = the verb is refused having read
                       nothing and `csv_upload` is absent from Welcome.features.
  flags.record_bars
                       true (the DEFAULT, the owner's ruling of 2026-11-17) keeps a side copy of every
                       closed live bar the strategy lane hands a strategy, in the store's
                       source=recorder lane, which nothing reads unless it names the lane. A close
                       that never arrived stays a hole. Needs a recording profile with maintenance
                       (one part per bar until a pass merges them). false = nothing is recorded.

the data plane's per-box tuning rows (none is required: an unset row is the compiled-in value,
a value outside the row's range is refused at the write and at the load, and each needs a restart;
the ranges and what each one costs are in docs/ops/recorder-deploy.md and the data daemon's deploy page):
  config.recorder_tick_secs
                       the --tick-secs a unit that passes none runs at; the flag beats the row.
  config.recorder_silent_secs
                       the --silent-secs likewise; 0 switches the whole silence watchdog off.
  config.recorder_flush_max_rows, config.recorder_flush_max_age_secs
                       how many buffered rows, or how old a buffered row, forces a flush. Larger
                       values lose more tape on a hard kill.
  config.recorder_bar_flush_max_age_secs
                       the same age, for the recorded closed live bars ONLY (flags.record_bars):
                       an hour unset, so a 1m series flushes about 60 closes at once; a hard kill
                       may lose up to that hour of recorded closes, accepted for a side copy.
  config.datahub_catalog_ttl_secs
                       how long the venue-catalog lane reuses a venue's instrument list.
  config.datahub_options_poll_secs, config.datahub_chain_cadence_secs
                       the options lane's Deribit REST poll, and the option-chain recorder's snapshot
                       bucket (the recorder needs flags.record_chains).
  config.datahub_options_focus_underlyings, config.datahub_options_focus_strikes
                       what the options lane's 100 ms ticker feed streams: the front expiry of these
                       underlyings, this many strikes each side of spot. The list has no default:
                       unset, the feed streams nothing.

This binary serves only when built with the `datafusion-serve` feature, which is what makes the
concrete DataFusion backend nameable:
  cargo run -p vike-datahub --features datafusion-serve";

// The command line, as `clap` reads it. The doc comments on the FIELDS are the `--help` text (that
// is what the derive takes from them), so notes sit in plain comments.
//
// ⚠ **The recording half is parsed in BOTH builds, feature-free, and that is the point.**
// `--record` and its companions are a question about the COMMAND LINE, which every build has;
// whether this binary can ACT on them is a question about the backend, which only a `record` build
// answers — a build that cannot serve still described its own command line correctly, and a build
// that cannot record must describe its own too, then say so at RUN time rather than reject a flag
// it understands.
//
// ⚠ A companion flag without a profile is REFUSED rather than ignored (see [`read_args`]).
#[derive(clap::Parser, Debug)]
#[command(
    about = "The headless data daemon: it serves the hist store over the hub protocol and, with a \
             recording profile, ALSO owns the venue subscriptions that fill it. The listen address \
             and the box's store root are settings rows (below). (The COMPUTE verbs are NOT here \
             -- they are served by `vike-backend backtesthub --addr`, and this daemon refuses them \
             by name.)",
    long_about = None,
    after_help = SETTINGS_HELP,
    args_conflicts_with_subcommands = true,
    disable_help_subcommand = true
)]
pub(super) struct Cli {
    // The local tools over a store on this box; with no verb the program is the daemon.
    #[command(subcommand)]
    verb: Option<Verb>,
    /// Serve (and record into) DIR for THIS run, above the config.store_root row. The way to read
    /// local files: `vike-backend datahub --store DIR` with no hub keys authenticates nothing and
    /// binds loopback only.
    #[arg(long, value_name = "DIR")]
    store: Option<PathBuf>,
    /// Record from the `recorder` profile row NAME in the settings store
    /// (<project>/settings/rows/settings.db, db/vike.db before the split). THE SHIPPED UNIT USES
    /// THIS. A name the store does not hold is REFUSED before the listener binds -- it is never a daemon that comes up healthy and
    /// records nothing. `vike-trader config profile ls recorder` lists what the store holds; if it holds none
    /// yet, `vike-trader config profile create recorder <name> --store <root> --venue <v> (--family
    /// <f>|--symbols <a,b,c>)` builds one FROM ARGUMENTS (0086: never from a file) and activates
    /// it. With NO value it records whichever recorder profile is ACTIVE -- the same row `vike-trader`
    /// calls the default, resolved by one shared function so the two sides cannot disagree. If
    /// none is active that is a REFUSAL naming the profiles this store holds, not a silent
    /// serve-only start. RENAMED from `--record-profile`, which STILL WORKS FOR THIS RELEASE and
    /// warns at startup; the NEXT release refuses it and this daemon will not start. Edit the
    /// unit's ExecStart= line now, then systemctl daemon-reload.
    //
    // The OPTIONAL value, and the rule is "a token that is not another flag": a bare
    // `--recorder-profile` means the ACTIVE row (ruling 5), and `--recorder-profile --once` must
    // not record a profile named `--once`. `clap` reads the value as the next token only when it is
    // not a flag, and `--recorder-profile=NAME` states it outright. A profile name that genuinely
    // starts with `-` is therefore unreachable through the space spelling -- an accepted cost.
    #[arg(long = "recorder-profile", value_name = "NAME", num_args = 0..=1)]
    recorder_profile: Option<Option<String>>,
    /// RETIRED (0086): accepted for ONE release and the PATH is IGNORED -- this binary never opens
    /// it. Falls to whichever recorder profile is ACTIVE, the same source a bare
    /// `--recorder-profile` names, behind a startup warning naming the edit to make. A box that
    /// has only ever used `--record` needs a recorder profile ROW before this release reaches it.
    /// Giving both `--record` and `--recorder-profile` is still a refusal; the operator names
    /// which. Omitting both, this daemon serves and records nothing, exactly as it always did.
    #[arg(long, value_name = "PATH")]
    record: Option<String>,
    // The RETIRED spelling of `--recorder-profile`, accepted for one release behind a startup
    // warning (see [`RETIRED_PROFILE_FLAG`]). Hidden: the page names the new spelling only.
    #[arg(long = "record-profile", value_name = "NAME", num_args = 0..=1, hide = true)]
    retired_profile: Option<Option<String>>,
    /// How often to re-resolve the desired symbol set (default 30, or the config.recorder_tick_secs
    /// row when the box wrote one; this flag beats the row). Needs a profile.
    #[arg(long = "tick-secs", value_name = "N")]
    tick_secs: Option<u64>,
    /// Warn when a subscribed series has received no rows for N seconds (default 300, or the
    /// config.recorder_silent_secs row when the box wrote one; this flag beats the row; 0
    /// disables). Catches a feed that is subscribed and connected but receiving nothing -- which
    /// raises no error anywhere. Needs a recording (--recorder-profile).
    #[arg(long = "silent-secs", value_name = "N")]
    silent_secs: Option<u64>,
    /// Stop with status 3 when a series is silent, so Restart=on-failure can act. OFF by default:
    /// a venue can be legitimately quiet, and a quiet market must not kill a daemon recording
    /// five healthy ones -- and since the merge it would take the data wire down with them.
    /// Alerting (the [alerting] profile table) is the always-on reaction. Needs a recording
    /// (--recorder-profile).
    #[arg(long = "exit-on-silence")]
    exit_on_silence: bool,
    /// Run ONE recording tick and exit -- the dry run. Binds NO listener, so it is safe to run
    /// beside the daemon it is checking. Exits 0 only if EVERY feed ended that tick with at
    /// least one live subscription and no refused subscribe; otherwise status 4, naming each feed
    /// that would record nothing. Stricter than the daemon on purpose: this is a commissioning
    /// check of your own profile, with you watching. Needs a recording (--recorder-profile).
    #[arg(long)]
    once: bool,
}

/// The words that route away from the daemon. A word, never a flag: `--store` already names what the
/// daemon serves, and a `store` line starts nothing.
#[derive(clap::Subcommand, Debug)]
enum Verb {
    /// Local tools over a hist store on THIS box, with no daemon in front of them: REBUILD a manifest,
    /// DELETE series, RENAME an instrument's series, COMPACT a bar series, REBUILD the Dukascopy bars by
    /// their market's day, CONVERT the stored funding history, load the starter dataset, and
    /// encode one series as a Parquet file. The writers take the store directly because each has a case the wire cannot
    /// serve, so they need the box, not a socket. `vike-trader data history` spawns these and is the
    /// operator-facing spelling.
    Store {
        #[command(subcommand)]
        sub: Option<StoreSub>,
    },
}

/// The `store` subcommands.
///
/// ⚠ **Every subcommand takes EVERY store flag** ([`StoreFlags`]), not only the ones it reads, because
/// one flag set is what `vike-trader data history` builds against and a line may carry one that is ignored.
// `vike-trader` reaches a build without a backend too, and only `run_store` reads these.
#[cfg_attr(not(feature = "datafusion-serve"), allow(dead_code, clippy::allow_attributes))]
#[derive(clap::Subcommand, Debug, Clone, PartialEq, Eq)]
pub(super) enum StoreSub {
    /// Download the PUBLISHED starter dataset (real bars, plain HTTPS, no venue and no credentials)
    /// and load it, for a box a venue cannot be reached from. Verified against its published
    /// SHA256SUMS; safe to re-run.
    FetchStarter(StoreFlags),
    /// Write one series to a standalone Parquet file (--out FILE), optionally bounded by
    /// --from/--to independently. It READS through a datahub like every history reader (decision
    /// 0084): `--store` is REFUSED on it.
    Export(SpecArgs),
    /// DELETE stored series, IRREVERSIBLY. --kind and --venue are REQUIRED, and an omitted
    /// --symbol/--group/--interval is a wildcard over that dimension. Prints the PLAN first;
    /// --produced-by asserts every commit key carries that prefix and is REQUIRED for a sweep;
    /// --dry-run stops after the plan; otherwise --yes, or type `delete N series` at a terminal.
    Rm(RmArgs),
    /// REBUILD one series' manifest from its parts. Selects ONE series exactly (never a wildcard).
    /// REHEARSES BY DEFAULT: --yes performs it, --dry-run wins over --yes.
    Repair(StoreFlags),
    /// RENAME an instrument: every per-symbol series of --venue stored under --symbol moves under
    /// --to (narrowed by --kind, --interval, --source), merging into a series already there. Every
    /// row, part and commit key survives. Prints the PLAN first; --dry-run stops after it; otherwise
    /// --yes, or type `rename N series` at a terminal. Matching nothing is a success.
    Rename(RmArgs),
    /// COMPACT one bar series (VENUE:SYMBOL:INTERVAL): merge each date of 2 parts or more into one,
    /// keeping the newest write of each bar time, the row every read answers, and dropping its older
    /// copies. REHEARSES BY DEFAULT: --yes performs it, --dry-run wins over --yes.
    Compact(SpecArgs),
    /// REBUILD the Dukascopy bar series cut by the UTC day whose step their market's day cuts (an FX pair's
    /// `1d` and `4h`, from 17:00 New York, decision 0329) from their stored finer bars, each bar checked
    /// against the fold of its stored hours. NEVER deletes a bar, and writes nothing into a series still
    /// holding one of the UTC day; REFUSES a plan that would not keep every stored bar. --symbol and
    /// --interval narrow it, and name a series removed for its rebuild. REHEARSES BY DEFAULT: --yes
    /// performs it, --dry-run wins over --yes.
    MarketDays(StoreFlags),
    /// BUILD a series' missing coarser bars from its stored FINER bars (--venue dukascopy: from `1m`; --venue oanda:
    /// from `5s`), over the UTC days --from..--to, with no tick and no download: each interval stored of it that divides
    /// a UTC day (`5m`, `1h`, an FX pair's `4h` and `1d` cut by its market's day), or the --interval list
    /// (`1m,5m,15m,1h,4h,1d`), stored or not yet. A span already holding bars is kept, a day the finer keys do not
    /// cover whole is left; the bars' commit keys start `dukascopy-from-1m:` or `oanda-from-5s:`. --venue and
    /// --symbol are required. REHEARSES BY DEFAULT: --yes performs it, --dry-run wins over --yes.
    #[command(name = "bars-from-finer")]
    BarsFromFiner(StoreFlags),
}

/// A `store` subcommand that takes the `VENUE:SYMBOL:INTERVAL` positional.
#[cfg_attr(not(feature = "datafusion-serve"), allow(dead_code, clippy::allow_attributes))]
#[derive(clap::Args, Debug, Clone, PartialEq, Eq)]
pub(super) struct SpecArgs {
    /// The series, as VENUE:SYMBOL:INTERVAL.
    #[arg(value_name = "VENUE:SYMBOL:INTERVAL")]
    pub(super) spec: String,
    #[command(flatten)]
    pub(super) flags: StoreFlags,
}

/// `store rm` and `store rename`: the shared flags, and the `source=` lane only they take.
#[cfg_attr(not(feature = "datafusion-serve"), allow(dead_code, clippy::allow_attributes))]
#[derive(clap::Args, Debug, Clone, PartialEq, Eq)]
pub(super) struct RmArgs {
    /// The `source=` lane to remove (`rm`) or rename (`rename`). Without it `rm` reaches the
    /// sourceless series and no lane, and `rename` every lane and the sourceless series.
    #[arg(long, value_name = "LANE")]
    pub(super) source: Option<String>,
    #[command(flatten)]
    pub(super) flags: StoreFlags,
}

/// Every flag `store` accepts, on every subcommand.
#[cfg_attr(not(feature = "datafusion-serve"), allow(dead_code, clippy::allow_attributes))]
#[derive(clap::Args, Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct StoreFlags {
    /// The WRITERS' hist-store root (fetch-starter, rm, repair, rename, compact); falls back to the
    /// config.store_root row (the tree the datahub serves), then
    /// <repo>/market_data/hist, then the project's own. Refused on `export`.
    //
    // ⚠ `Option<Option<_>>`, so that a value-less `--store` on `export` still reaches the refusal
    // BY NAME (and its replacement) instead of `clap`'s generic "a value is required": the writers
    // refuse the value-less spelling themselves in `run_store`.
    #[arg(long, num_args = 0..=1, value_name = "DIR")]
    pub(super) store: Option<Option<String>>,
    /// On `rm`, `repair` and `rename`, print the plan/outcome document instead of the human rendering.
    #[arg(long)]
    pub(super) json: bool,
    /// `export`'s lower bound (epoch-ms or YYYY-MM-DDTHH); `bars-from-finer`'s first UTC day (YYYY-MM-DD).
    #[arg(long, value_name = "LABEL")]
    pub(super) from: Option<String>,
    /// `export`'s upper bound (epoch-ms or YYYY-MM-DDTHH); `rename`'s NEW name; `bars-from-finer`'s last UTC day.
    #[arg(long, value_name = "LABEL")]
    pub(super) to: Option<String>,
    /// `export`'s destination Parquet file.
    #[arg(long, value_name = "FILE")]
    pub(super) out: Option<String>,
    /// The series kind (`bar`, `trade`, ...), for `rm`, `repair` and `rename`.
    #[arg(long, value_name = "K")]
    pub(super) kind: Option<String>,
    /// The series venue, for `rm`, `repair`, `rename` and `bars-from-finer`.
    #[arg(long, value_name = "V")]
    pub(super) venue: Option<String>,
    /// The series symbol, for `rm`, `repair`, `market-days` and `bars-from-finer`; on `rename`, the name stored now.
    #[arg(long, value_name = "S")]
    pub(super) symbol: Option<String>,
    /// The series group, for `rm` and `repair`.
    #[arg(long, value_name = "G")]
    pub(super) group: Option<String>,
    /// The series interval, for `rm`, `repair`, `rename`, `market-days` and `bars-from-finer` (a comma list there).
    #[arg(long, value_name = "I")]
    pub(super) interval: Option<String>,
    /// `rm`'s provenance assertion: every key of every matched series carries this prefix (a
    /// producer path from STORE_KINDS resolves to its prefix).
    #[arg(long, value_name = "PREFIX")]
    pub(super) produced_by: Option<String>,
    /// Stop after the plan (`rm`, `rename`) or rehearse (`repair`, `compact`). WINS over --yes.
    #[arg(long)]
    pub(super) dry_run: bool,
    /// Perform the deletion (`rm`), the rebuild (`repair`), the rename (`rename`) or the compaction
    /// (`compact`) without a terminal confirmation.
    #[arg(long)]
    pub(super) yes: bool,
}

#[cfg_attr(not(feature = "datafusion-serve"), allow(dead_code, clippy::allow_attributes))]
impl StoreFlags {
    /// The `--store` directory the command line named, if it named one WITH a value.
    pub(super) fn store_path(&self) -> Option<PathBuf> {
        self.store.as_ref().and_then(Option::as_ref).map(PathBuf::from)
    }
}

/// The usage line of the `store` subcommand `path` names, for the refusals that dump it.
#[cfg(feature = "datafusion-serve")]
pub(super) fn usage_text(path: &[&str]) -> String {
    fn usage_at(command: &mut clap::Command, path: &[&str]) -> String {
        match path.split_first() {
            Some((word, rest)) if command.find_subcommand(word).is_some() => {
                let sub = command.find_subcommand_mut(word).expect("just found");
                usage_at(sub, rest)
            }
            _ => command.render_usage().to_string(),
        }
    }
    let version = version_line();
    let mut command = Program::new(BIN, &version).command::<Cli>();
    // Built first, so a subcommand's usage line carries its parent's name (`vike-datahub store rm`).
    command.build();
    usage_at(&mut command, path)
}

/// The `store` page, printed to STDOUT with exit 0 for a bare `vike-datahub store`: help is output a
/// user pipes into a pager, and a bare verb group is the same question with no verb.
fn store_help(program: &Program<'_>) -> CliExit {
    let mut command = program.command::<Cli>();
    command.build();
    let text = command
        .find_subcommand_mut("store")
        .map(|store| format!("{}\n", store.render_long_help()))
        .unwrap_or_default();
    CliExit { code: 0, to_stdout: true, text }
}

/// The recording half of the command line, as a plain value.
///
/// ⚠ **Parsed in BOTH builds, feature-free, and that is the point.** `--record` and its four
/// companions are a question about the COMMAND LINE, which every build has; whether this binary can
/// ACT on them is a question about the backend, which only a `record` build answers — the same
/// split `short_circuit` already drew for `--help`, and for the same reason (a build that cannot
/// serve still described its own command line correctly, and a build that cannot record must
/// describe its own too, then say so at RUN time rather than reject a flag it understands).
///
/// Named fields rather than `vike_datahub::recorder::RecorderArgs` because that type lives behind the
/// feature and this parser must not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RecordRequest {
    pub(super) profile: ProfileSource,
    /// The `--tick-secs` the command line gave, or `None` when it gave none. NOT the cadence the
    /// recording runs at: that is the flag, else the `config.recorder_tick_secs` row, else
    /// [`DEFAULT_TICK_SECS`], and `recording.rs`'s `to_record_args` is the one place it is folded.
    pub(super) tick_secs: Option<u64>,
    /// The `--silent-secs` the command line gave (`0` = detection off), or `None`. Folded with the
    /// `config.recorder_silent_secs` row and [`DEFAULT_SILENT_SECS`] exactly as `tick_secs` is.
    pub(super) silent_secs: Option<u64>,
    pub(super) exit_on_silence: bool,
    pub(super) once: bool,
    /// Set when the RETIRED flag spelling was used — logged once at startup, never silent.
    ///
    /// ⚠ It rides the parse rather than being printed inside it, because `read_args` runs before
    /// `vike_log::init` and a `println!` there would land outside the JSON file layer every service
    /// manager captures. The same shape the credential store's own findings take a few hundred
    /// lines down: returned as DATA, logged by the caller once a subscriber exists.
    pub(super) retired_flag_warning: Option<String>,
}

/// WHERE the recording profile comes from — **the settings database, always, since decision 0086
/// ("settings live only in the database") — never a file.**
///
/// ⚠ **This CHANGED on 0086, and the history is worth carrying rather than erasing.** Until then
/// this was a choice between a `File(PathBuf)` variant (`--record PATH`, read and parsed exactly as
/// it always was) and a database row, argued as "two SOURCES, never a precedence chain" so a
/// half-migrated box could not read half from each. 0086 verdict 1 forbids reading a profile TOML
/// from ANY binary, which removes one side of that choice outright — see [`read_args`] for how
/// `--record PATH` is retired (accepted for one release, its VALUE ignored, exactly the
/// `RETIRED_PROFILE_FLAG` migration-window shape below) rather than refused, for the SAME deployment
/// hazard the old doc named: `deploy/sbin/vike-trader-ci-deploy` replaces the BINARY unattended on a
/// tag while a unit file is installed out of band by an operator, so a release that outright refused
/// `--record` would take a live recorder down on the next tag with an argument its own unit still
/// spells. Retiring it to a WARNING plus the active row is what closes that hazard rather than
/// reopening it with a new flag.
///
/// ⚠ **Residual an operator must clear before this lands on a box that has only ever used `--record
/// PATH`**: retiring the flag means falling to [`ProfileSource::ActiveRow`], and a box with no
/// recorder profile ROW yet REFUSES there (`crate::recorder::load_and_check_active_profile_row`'s
/// three noes) rather than recording from the file it used to. `vike-trader config profile create recorder`
/// is the rung that builds a first row FROM ARGUMENTS (0086 forbids reading the old file to seed it)
/// — run it, with the old file's own store/subscriptions typed as arguments, BEFORE this release
/// reaches that box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ProfileSource {
    /// `--recorder-profile NAME` — a `recorder` profile row in `<project>/settings/rows/settings.db`.
    Row(String),
    /// `--recorder-profile` with NO value — the row of kind `Recorder` carrying `active`, resolved
    /// through `vike_secrets::profile_store::ProfileSet::resolve_active`.
    ///
    /// ⚠ **It is a THIRD variant rather than a `Row(Option<String>)`, and the reason is what the
    /// two carry.** A named row is a string an operator typed and every message repeats back; this
    /// one carries nothing, because the name is not known until the store is read — and then it is
    /// the ROW's own name, which is what a journal must show. Collapsing them would make every
    /// match site ask "and if it is `None`?" at a point where it cannot answer.
    ///
    /// ⚠ It is NOT a precedence rung above [`ProfileSource::Row`]. The two are the same SOURCE (the
    /// settings database) reached by a resolution or by a name, exactly one of which was asked for;
    /// `ProfileSource`'s own doc governs both. Ruling 5 of
    /// `docs/superpowers/specs/2026-09-22-data-realtime-record-design.md`.
    ActiveRow,
}

/// How often the desired symbol set is re-resolved when neither `--tick-secs` nor the
/// `config.recorder_tick_secs` row says.
///
/// ⚠ Spelled here as well as in `crate::recorder` because this parser is feature-free and that
/// module is not — the two are held equal by [`the_parser_defaults_match_the_recorders`], which is
/// compiled only in a `record` build, i.e. exactly where both spellings exist. Read only by a
/// `record` build now (`recording.rs`'s `to_record_args` folds the flag, the row and this).
#[cfg_attr(not(feature = "record"), allow(dead_code, clippy::allow_attributes))]
pub(super) const DEFAULT_TICK_SECS: u64 = 30;

/// The silence-watchdog grace when neither `--silent-secs` nor the `config.recorder_silent_secs`
/// row says. Same duplication, same gate, same reader.
#[cfg_attr(not(feature = "record"), allow(dead_code, clippy::allow_attributes))]
pub(super) const DEFAULT_SILENT_SECS: u64 = 300;

/// Naming BOTH profile flags is a refusal, not a precedence question — see [`ProfileSource`].
///
/// ⚠ **The wording used to say "a file and a database row", back when `--record PATH` genuinely
/// read one.** 0086 retires that: `--record` now IGNORES its path and resolves to the same
/// [`ProfileSource::ActiveRow`] a bare `--recorder-profile` does, so giving both is refused for the
/// same reason giving `--recorder-profile` twice would be — one profile, one flag naming it — not
/// because they reach two different STORES any more.
const REFUSE_TWO_SOURCES: &str = "--record and --recorder-profile both name a recording profile, so giving both is ambiguous \
     rather than a precedence question. Pick one — `--record` is RETIRED (0086) and its path is \
     ignored either way, so `--recorder-profile [NAME]` is the spelling to keep.";

/// The RETIRED spelling of [`RECORDER_PROFILE_FLAG`], refused BY NAME rather than dropped.
///
/// ⚠ **It stands on an `ExecStart=` line on two deployed boxes**, so a build that merely stopped
/// understanding it would fail with `unknown argument: --record-profile` — true, but it names
/// neither the new spelling nor the fact that a rename happened, and an operator reading that in a
/// journal has to go and find this file. A refusal that says what to write instead is the whole
/// difference between a five-second edit and an outage somebody debugs.
///
/// ⚠ **ACCEPTED FOR ONE RELEASE, behind a startup warning — and then refused.** The first version
/// of this constant refused it outright, on the no-alias rule. That rule is not in question and the
/// destination is unchanged; what defeated the refusal is a DEPLOY ORDERING fact, measured on
/// the CI box 2026-09-22:
///
/// * the live unit spells this flag;
/// * `/usr/local/sbin/vike-trader-ci-deploy` installs the BINARY and never the unit — its own words
///   are that `/etc/systemd/system` is *"replaced OUT OF BAND"* — and it runs no `daemon-reload`;
/// * so a refusal fails in BOTH orders. Edit the unit first and the CURRENT binary refuses the new
///   spelling at its next restart, which `unattended-upgrades` performs daily. Ship first and the
///   new binary refuses the live unit, the health check fails, and the deploy auto-rolls-back.
///
/// A migration window with a date on it is not a second name to keep: it is how a renamed flag
/// reaches a box that nothing else updates. **The refusal returns in the release after every unit
/// carries [`RECORDER_PROFILE_FLAG`]**, and the warning this arm emits is the instruction to make
/// that edit.
pub(super) const RETIRED_PROFILE_FLAG: &str = "--record-profile";

/// The flag that names the `recorder` profile row — `--recorder-profile [NAME]`.
///
/// ⚠ **Spelled as a constant because the DEPLOY GATE reads it.**
/// `crates/vike-ops/tests/container_deploy/deploy_layout_gate/unit_fixtures.rs`'s `records` decides whether a shipped unit WRITES
/// the store by looking for this flag on `ExecStart=`, and gates the store's `ReadWritePaths=`
/// grant in BOTH directions off that answer. A unit that dropped the flag would read as
/// non-recording, be required to drop its grant, and then start, subscribe, buffer and die at the
/// first flush with the wire already up — which is why the value is OPTIONAL rather than the flag.
///
/// ⚠ **`record` -> `recorder` because five of the six sites naming this object already said
/// `recorder`** and this flag was the only holdout: `ProfileKind::Recorder`,
/// `<project>/settings/recorder.toml`, `vike-trader config profile ls recorder`, `vike-trader config profile create recorder`. `record` survives as the IMPERATIVE VERB in `vike-trader data realtime record add` —
/// a different part of speech, not a second name for the object.
pub(super) const RECORDER_PROFILE_FLAG: &str = "--recorder-profile";

/// What the command line asked for: the `--store` it named (if any) and the recording (if a
/// profile was named). Serve-only is `record: None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Launch {
    /// The `--store DIR` this command line names, if any: it outranks the `config.store_root` row
    /// for THIS run. Read by a serving build only.
    #[cfg_attr(not(feature = "datafusion-serve"), allow(dead_code, clippy::allow_attributes))]
    pub(super) store: Option<PathBuf>,
    /// The recording asked for, or `None` for a daemon that serves and records nothing.
    pub(super) record: Option<RecordRequest>,
    /// A `store` verb: this line is no daemon at all, and `store` and `record` are `None` beside it.
    pub(super) store_tool: Option<StoreSub>,
}

/// A usage error found AFTER the parse (a cross-flag rule): `vike-datahub: <message>`, then the
/// usage, exit 2 -- the shape every refusal of the reader has.
fn refusal(program: &Program<'_>, message: &str) -> CliExit {
    let usage = program.command::<Cli>().render_usage();
    CliExit { code: USAGE_EXIT, to_stdout: false, text: format!("{BIN}: {message}\n\n{usage}\n") }
}

/// Read the command line (`argv[0]` already stripped).
///
/// The reader's job is the three things every binary owes a caller -- answer `-h`/`--help`, answer
/// `-V`/`--version`, and REJECT anything else instead of ignoring it (a typo in a systemd
/// `ExecStart=` used to start the server anyway) -- plus the flags that name a recording. A flag
/// that needs an argument and does not get one is an error, never a silently-defaulted knob.
///
/// ⚠ A companion flag without a profile is REFUSED rather than ignored. `--once` alone would
/// otherwise start a server, and `--silent-secs 0` alone would leave an operator believing they had
/// turned a watchdog off on a daemon that was never watching anything.
///
/// # Errors
/// The [`CliExit`] to print and exit with: `-h`/`--help` and `-V`/`--version` (code 0, stdout),
/// every refusal (code 2, stderr).
pub(super) fn read_args(argv: impl IntoIterator<Item = String>) -> Result<Launch, CliExit> {
    let version = version_line();
    let program = Program::new(BIN, &version);
    let cli: Cli = program.try_parse_from(argv)?;
    let refuse = |message: &str| refusal(&program, message);
    if let Some(Verb::Store { sub }) = cli.verb {
        let sub = sub.ok_or_else(|| store_help(&program))?;
        return Ok(Launch { store: None, record: None, store_tool: Some(sub) });
    }

    // ⚠ A zero tick would spin the resolver flat out against the venue's directory API. Refused
    // before the profile is looked at, as the loop always did.
    if cli.tick_secs == Some(0) {
        return Err(refuse("--tick-secs must be > 0"));
    }
    // Naming more than one profile flag is a refusal, not a precedence question (see
    // [`ProfileSource`]).
    let named =
        [cli.record.is_some(), cli.recorder_profile.is_some(), cli.retired_profile.is_some()];
    if named.into_iter().filter(|given| *given).count() > 1 {
        return Err(refuse(REFUSE_TWO_SOURCES));
    }
    let (profile, retired_flag_warning) =
        match (cli.record, cli.recorder_profile, cli.retired_profile) {
            (Some(path), None, None) => {
                (Some(ProfileSource::ActiveRow), Some(record_warning(&path)))
            }
            (None, Some(name), None) => (Some(source_of(name)), None),
            (None, None, Some(name)) => (Some(source_of(name)), Some(retired_profile_warning())),
            _ => (None, None),
        };
    let store = cli.store;
    let Some(profile) = profile else {
        // The first companion present, in the order the usage lists them.
        let companion = [
            (cli.tick_secs.is_some(), "--tick-secs"),
            (cli.silent_secs.is_some(), "--silent-secs"),
            (cli.exit_on_silence, "--exit-on-silence"),
            (cli.once, "--once"),
        ]
        .into_iter()
        .find_map(|(given, flag)| given.then_some(flag));
        return match companion {
            Some(flag) => Err(refuse(&format!(
                "{flag} configures a recording, so it needs --record PATH or \
                 {RECORDER_PROFILE_FLAG} [NAME]. Without one this daemon only serves the store"
            ))),
            None => Ok(Launch { store, record: None, store_tool: None }),
        };
    };
    if cli.exit_on_silence && cli.silent_secs == Some(0) {
        // `--silent-secs 0` disables detection outright, so the exit could never fire -- an
        // operator who wrote both believes something is armed that is not. (The same contradiction
        // with the `config.recorder_silent_secs` row at 0 is found after the settings load, in
        // `recording.rs`'s `to_record_args`: this parser reads no settings.)
        return Err(refuse("--exit-on-silence needs silence detection on (--silent-secs > 0)"));
    }
    Ok(Launch {
        store,
        record: Some(RecordRequest {
            profile,
            tick_secs: cli.tick_secs,
            silent_secs: cli.silent_secs,
            exit_on_silence: cli.exit_on_silence,
            once: cli.once,
            retired_flag_warning,
        }),
        store_tool: None,
    })
}

/// The line `-V`/`--version` prints, and the one [`Program`] carries.
fn version_line() -> String {
    vike_buildinfo::version_line(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
}

/// A profile flag's optional value as a source: a name is a row, no name is the ACTIVE row.
fn source_of(name: Option<String>) -> ProfileSource {
    name.map_or(ProfileSource::ActiveRow, ProfileSource::Row)
}

/// The startup warning `--record PATH` earns: RETIRED (0086), the path is ignored. ⚠ ACCEPTED FOR
/// ONE RELEASE, behind this warning -- see [`ProfileSource`] for why it is not an outright refusal.
fn record_warning(path: &str) -> String {
    format!(
        "--record {path} is RETIRED (decision 0086 — settings live only in the \
         database; no binary reads a profile TOML). The PATH is IGNORED for this \
         release: this daemon records whichever recorder profile is ACTIVE instead, \
         the same source a bare `{RECORDER_PROFILE_FLAG}` names explicitly. Edit \
         this unit's ExecStart= line to `{RECORDER_PROFILE_FLAG} <name>` (or \
         `{RECORDER_PROFILE_FLAG}` alone for the active row) now — the NEXT release \
         refuses `--record` outright and this daemon will not start with it. \
         `vike-trader config profile ls recorder` lists what this store holds; if it holds none \
         yet, `vike-trader config profile create recorder <name> --store <root> --venue <v> \
         (--family <f>|--symbols <a,b,c>)` builds one FROM ARGUMENTS and activates \
         it — do this BEFORE this release reaches a box that has only ever used \
         `--record {path}`."
    )
}

/// The startup warning the RETIRED `--record-profile` earns: renamed to [`RECORDER_PROFILE_FLAG`].
///
/// ⚠ ACCEPTED FOR ONE RELEASE, LOUDLY -- and the reason is a DEPLOY ORDERING one that a refusal
/// cannot solve. MEASURED 2026-09-22 on the CI box: the live unit spells the retired flag,
/// `/usr/local/sbin/vike-trader-ci-deploy` installs the BINARY and never the unit (it says so
/// itself: "/etc/systemd/system is replaced OUT OF BAND"), and it runs no `daemon-reload`. So a
/// refusal makes BOTH orders fail -- edit the unit first and the CURRENT binary refuses the new
/// spelling at its next restart (`unattended-upgrades` performs one daily); ship first and the new
/// binary refuses the old unit, the health check fails and the deploy auto-rolls-back. Accepting it
/// is therefore the only order-free route, and it does NOT reopen the no-alias rule: the spelling
/// is not an alias to keep, it is a MIGRATION WINDOW with an owner's date on it. The refusal is
/// restored in the release AFTER every unit carries `--recorder-profile`.
fn retired_profile_warning() -> String {
    format!(
        "{RETIRED_PROFILE_FLAG} was RENAMED to `{RECORDER_PROFILE_FLAG}` and is \
         ACCEPTED FOR THIS RELEASE ONLY. Edit this unit's ExecStart= line now: \
         `{RECORDER_PROFILE_FLAG} <name>` names a profile and \
         `{RECORDER_PROFILE_FLAG}` with no value records whichever recorder profile is \
         ACTIVE — then `systemctl daemon-reload`. The next release REFUSES the old \
         spelling and this daemon will not start. The object was already called \
         `recorder` everywhere else (settings/recorder.toml, `vike-trader config profile \
         ls recorder`, `vike-trader config profile create recorder`); this flag was the last holdout"
    )
}

/// Answer `--help`, `--version` and a usage error IDENTICALLY in both builds. A command line that
/// does not parse NEVER starts the daemon: the answer is printed and the process exits (a refusal
/// with status 2). Shared by the two `run`s so the feature can never change what a caller's
/// `--help` does; the returned [`Launch`] carries the recording the caller asked for, if any.
///
/// Help is normal output a user pipes into a pager, so STDOUT and exit 0 -- a non-zero `--help`
/// breaks `set -e`, packaging smoke tests and any wrapper that checks a status. `--version` prints
/// `<name> <version> (<build identity>)`, the shape every `--version` on the box prints (`git
/// version 2.x`) with the COMMIT this binary was built from appended: this server is deployed on
/// the CI box and reached over an SSH tunnel, so "is the running binary the code I pushed?" is asked of
/// it from a terminal (`crates/vike-buildinfo/src/lib.rs` carries the near-miss).
pub(super) fn short_circuit(args: &[String]) -> Launch {
    match read_args(args.iter().cloned()) {
        Ok(launch) => launch,
        Err(exit) => exit.emit(),
    }
}
