//! **Every runtime note of the dispatch, funding, restore, link and journal-health lines renders back to its words**
//! (decision 0319): each variant of [`NoteCoreData`], [`NoteCoreRouting`], [`NoteCoreHealth`] and [`NoteCoreRestore`]
//! (with its sub-notes) against the words its `format!` wrote before it was typed, byte for byte, at plain and edge
//! values (a negative, a non-finite figure, the extremes of a count, an empty list, a list past its sample), and its
//! code alone renders back to those words (`checked_error`), which is what a screen shows.

use super::journal_stall::{HaltedAt, JournalHold, MAX_STALL_LIFTS_PER_HOUR};
use super::*;
use std::collections::HashSet;
use vike_errors::List;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{AccountTier, Asset, Venue};

/// `note` is `words`, byte for byte, and its code alone renders back to them.
fn pinned<E: vike_errors::ErrorEnum + std::fmt::Debug>(note: &E, words: &str) {
    assert_eq!(note.to_string(), words, "{note:?}");
    assert!(note.checked_error().is_some(), "{note:?} does not render back to {words:?}");
}

/// The words the old `boot_restore.rs` `sample` wrote: the first eight joined by `, `, then ` (N more)`.
fn sample_words(items: &[&str]) -> String {
    let shown = items.iter().take(8).copied().collect::<Vec<_>>().join(", ");
    match items.len().saturating_sub(8) {
        0 => shown,
        more => format!("{shown} ({more} more)"),
    }
}

/// Lists a note names: none, one, eight, and ten (two past the sample).
fn lists() -> Vec<Vec<String>> {
    [0, 1, 8, 10].iter().map(|&n| (0..n).map(|i| format!("o-{i}")).collect()).collect()
}

fn strs(items: &[String]) -> Vec<&str> {
    items.iter().map(String::as_str).collect()
}

fn accounts() -> [AccountRef; 2] {
    let named = AccountLabel::parse("ALT").expect("a legal label");
    [
        AccountRef { venue: Venue::Bybit, label: AccountLabel::Default },
        AccountRef { venue: Venue::Ibkr, label: named },
    ]
}

fn interval(word: &str) -> BarInterval {
    BarInterval::from_word(word).expect("an interval")
}

/// Figures a note prints: plain, negative zero, a fraction, the extremes, and the three that are not finite.
const FIGURES: [f64; 8] =
    [1.5, -0.0, 0.1, -12_345.678, f64::MAX, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

/// The sample `NoteCoreRestoreSample` renders as the old `sample` did, for every list length.
#[test]
fn a_restore_sample_renders_back_to_the_old_sample() {
    for items in lists() {
        let note = super::cold::boot_restore::sample(&items);
        pinned(&note, &sample_words(&strs(&items)));
        let more = items.len() > 8;
        assert_eq!(note.id() == NoteCoreRestoreSampleId::ListedMore, more, "{note:?}");
    }
}

#[test]
fn every_data_note_renders_back_to_its_words() {
    let mut seen = HashSet::new();
    let (venue, symbol) = (Venue::Sim, Symbol::new("BTCUSDT"));
    for (from, to) in [(interval("1h"), interval("4h")), (interval("1m"), interval("1d"))] {
        for (last, closes) in [(1_700_000_000_000_i64, 3_i64), (0, 0), (i64::MIN, i64::MAX)] {
            let note = NoteCoreData::BookMoved { venue, symbol, from, to, last, closes };
            let gone = format!("its last bar closed at {last} ms, {closes} closes ago");
            pinned(
                &note,
                &format!(
                    "BOOK MOVED `{}`: {} -> {}, {gone}; its stops and paper orders judge on {} bars that open at or \
                     after its last close, until it comes back (decision 0307)",
                    format_args!("{venue}:{symbol}"),
                    from,
                    to,
                    to
                ),
            );
            seen.insert(note.id());
            let note = NoteCoreData::BookSilent { venue, symbol, main: from, last, closes };
            pinned(
                &note,
                &format!(
                    "BOOK SILENT `{}`: main {} silent, no fallback: its last bar closed at {last} ms, {} closes ago, \
                     and no series that may take its place closes; no bar judges its stops and paper orders until it \
                     comes back (decision 0307)",
                    format_args!("{venue}:{symbol}"),
                    from,
                    closes
                ),
            );
            seen.insert(note.id());
        }
        let note = NoteCoreData::BookMovedNoBar { venue, symbol, from, to };
        pinned(
            &note,
            &format!(
                "BOOK MOVED `{venue}:{symbol}`: {from} -> {to}, it has no bar; its stops and paper orders judge on {to} \
                 bars that open at or after its last close, until it comes back (decision 0307)"
            ),
        );
        seen.insert(note.id());
        let note = NoteCoreData::BookBack { venue, symbol, from: to, to: from };
        pinned(
            &note,
            &format!(
                "BOOK BACK `{venue}:{symbol}`: {to} -> {from}, its stops and paper orders judge on {from} bars again \
                 (decision 0307)"
            ),
        );
        seen.insert(note.id());
    }
    for route_key in accounts() {
        for missing in [vec![1_700_000_000_000_i64], vec![1, -2, 3], (0..32).collect::<Vec<i64>>()]
        {
            let note = NoteCoreData::FundingNoRate {
                account: route_key,
                symbol,
                missing: List::texts(&missing),
            };
            pinned(
                &note,
                &format!(
                    "PAPER FUNDING NOT BOOKED on {route_key} {symbol}: no stored rate for the settlement(s) \
                     {missing:?} missed while the node was down; they are not booked later"
                ),
            );
            seen.insert(note.id());
        }
        for settled in [0, i64::MAX, -1] {
            let note = NoteCoreData::FundingNoPrice { account: route_key, symbol, settled };
            pinned(
                &note,
                &format!(
                    "PAPER FUNDING NOT BOOKED on {route_key} {symbol}: no price at the settlement {settled}"
                ),
            );
            seen.insert(note.id());
        }
    }
    for amount in FIGURES {
        for rate in [0.0001, -0.000_375, f64::NAN] {
            let settled = 1_700_000_000_000;
            let note = NoteCoreData::FundingBooked { venue, symbol, amount, rate, settled };
            pinned(
                &note,
                &format!(
                    "PAPER FUNDING {venue} {symbol}: {amount} at rate {rate} (settlement {settled})"
                ),
            );
            seen.insert(note.id());
        }
    }
    for names in [
        vec!["sim:ETHUSDT:1h".to_string()],
        vec!["sim:ETHUSDT:1h".into(), "vix".into(), "fx 1".into()],
    ] {
        let close = 43_200_000;
        // the old words joined the names by "`, `" inside one pair of backticks
        let joined = names.join("`, `");
        let missing = || List::texts(names.iter().map(|n| format!("`{n}`")));
        for timeout_ms in [5_000, 0, i64::MAX] {
            let note =
                NoteCoreData::MomentDeadline { venue, close, missing: missing(), timeout_ms };
            pinned(
                &note,
                &format!(
                    "MOMENT TIMEOUT: the `{venue}` moment closing at {close} ms went ahead without `{joined}`: they did \
                     not come within {timeout_ms} ms"
                ),
            );
            seen.insert(note.id());
        }
        let note = NoteCoreData::MomentSuperseded { venue, close, missing: missing() };
        pinned(
            &note,
            &format!(
                "MOMENT TIMEOUT: the `{venue}` moment closing at {close} ms went ahead without `{joined}`: a later bar \
                 of the venue came first"
            ),
        );
        seen.insert(note.id());
        let note = NoteCoreData::MomentShutdown { venue, close, missing: missing() };
        pinned(
            &note,
            &format!(
                "MOMENT TIMEOUT: the `{venue}` moment closing at {close} ms went ahead without `{joined}`: the core \
                 stopped"
            ),
        );
        seen.insert(note.id());
    }
    for (close, late_ms) in [(1_700_003_600_000_i64, 5_000_i64), (0, -1)] {
        let iv = interval("1h");
        let note = NoteCoreData::LateBar { venue, symbol, interval: iv, close, late_ms };
        pinned(
            &note,
            &format!(
                "LATE BAR: `{}` closed at {close} ms and came {late_ms} ms after its close, once its moment had gone \
                 ahead: its fills, its history and its price fold, and a strategy that decided at {close} ms did not \
                 read it",
                format_args!("{venue}:{symbol}:{iv}")
            ),
        );
        seen.insert(note.id());
    }
    for (first, last, count) in
        [(1_700_003_600_000_i64, 1_700_010_800_000_i64, 3_usize), (0, -1, 0)]
    {
        let iv = interval("1h");
        let note = NoteCoreData::BarsFilled { venue, symbol, interval: iv, first, last, count };
        pinned(
            &note,
            &format!(
                "BARS FILLED: `{}` took back {count} bars its feed lost, closing from {first} ms to {last} ms: their \
                 fills, their history and their price fold as a late bar's, and only a strategy still waiting for one \
                 decides on it",
                format_args!("{venue}:{symbol}:{iv}")
            ),
        );
        seen.insert(note.id());
    }
    let mount = MountId::new("reads");
    for (close, waited_ms, skipped) in [(1_700_003_600_000_i64, 30_000_i64, 0_usize), (0, -1, 2)] {
        let missing = List::texts(["`bybit:ETHUSDT:1h`".to_string(), "`1d`".to_string()]);
        let note = NoteCoreData::StepAwaiting { mount, close, missing };
        pinned(
            &note,
            &format!(
                "STRATEGY WAITING: `{mount}` has not decided at {close} ms: it waits for `bybit:ETHUSDT:1h`, `1d`, \
                 and decides once they come; its opening orders are held, a reduce is not (decision 0307)"
            ),
        );
        seen.insert(note.id());
        let note = NoteCoreData::StepResumed { mount, close, waited_ms, skipped };
        pinned(
            &note,
            &format!(
                "STRATEGY RESUMED: `{mount}` decided at {close} ms with every bar of its series, {waited_ms} ms after \
                 its wait began; {skipped} older closes skipped (decision 0307)"
            ),
        );
        seen.insert(note.id());
    }
    for name in ["sim:BTCUSDT:4h", "фх `x`"] {
        let (from, to, closed, at, due) = (1_i64, i64::MAX, -5_i64, 7_i64, 0_i64);
        let input = name.to_string();
        let note = NoteCoreData::InputGap { mount, input: input.clone(), from, to };
        pinned(
            &note,
            &format!(
                "INPUT GAP: `{mount}` reads `{name}`, which has no bar from {from} ms to {to} ms while its market was \
                 open: its history holds a hole there"
            ),
        );
        seen.insert(note.id());
        let note = NoteCoreData::InputStale { mount, input: input.clone(), closed, at };
        pinned(
            &note,
            &format!(
                "INPUT STALE: `{mount}` reads `{name}`, whose newest bar closed at {closed} ms, more than two of its \
                 bars before {at} ms: its opening orders are held, a reduce is not"
            ),
        );
        seen.insert(note.id());
        let note = NoteCoreData::InputMissing { mount, input: input.clone(), due, at, closed };
        pinned(
            &note,
            &format!(
                "INPUT STALE: `{mount}` reads `{name}`, whose bar closing at {due} ms (its market was open) is missing \
                 at {at} ms (its newest closed at {closed} ms): its opening orders are held, a reduce is not"
            ),
        );
        seen.insert(note.id());
        let note = NoteCoreData::InputFresh { mount, input };
        pinned(
            &note,
            &format!(
                "INPUT FRESH: `{mount}` reads `{name}` fresh again; its opening orders are no longer held"
            ),
        );
        seen.insert(note.id());
    }
    assert_eq!(seen, NoteCoreDataId::ALL.into_iter().collect(), "every data note is pinned");
}

#[test]
fn every_routing_note_renders_back_to_its_words() {
    let mut seen = HashSet::new();
    for account in accounts() {
        for symbol in ["BTCUSDT", "", "AAPL.US {x}"] {
            for why in ["symbol-cap", "grid-incomplete"] {
                let s = symbol.to_string();
                let note = NoteCoreRouting::AdmitRefused { symbol: s.clone(), account, why };
                pinned(&note, &format!("AdmitSymbol REFUSED: {symbol} on {account} ({why})"));
                seen.insert(note.id());
                let note = NoteCoreRouting::ReleaseRefused { symbol: s, account, why };
                pinned(
                    &note,
                    &format!("AdmitSymbol release REFUSED: {symbol} on {account} ({why})"),
                );
                seen.insert(note.id());
            }
            let note = NoteCoreRouting::Admitted { symbol: Symbol::new(symbol), account };
            pinned(&note, &format!("AdmitSymbol: {symbol} admitted on {account}"));
            seen.insert(note.id());
            let note = NoteCoreRouting::GivenBack { symbol: Symbol::new(symbol), account };
            pinned(&note, &format!("AdmitSymbol: {symbol} given back by {account}"));
            seen.insert(note.id());
        }
        let note = NoteCoreRouting::AdmitNoEngine { account };
        pinned(&note, &format!("AdmitSymbol REFUSED: no engine for route key {account}"));
        seen.insert(note.id());
        let note = NoteCoreRouting::ReleaseNoEngine { account };
        pinned(&note, &format!("AdmitSymbol release REFUSED: no engine for route key {account}"));
        seen.insert(note.id());
    }
    // the old line: "UNATTRIBUTED {kind} on {venue} {symbol}: …", kind and the empty venue and symbol as it wrote them
    let unattributed = |kind: &str, venue: &str, symbol: &str| {
        format!(
            "UNATTRIBUTED {kind} on {venue} {symbol}: names no order of ours and no single account can own it \
             (nothing folded)"
        )
    };
    for venue in [Venue::Sim, Venue::Binance] {
        let symbol = Symbol::new("ETHUSDT");
        let (v, s) = (venue.word(), symbol.as_str());
        for (note, words) in [
            (NoteCoreRouting::UnattributedFill { venue, symbol }, unattributed("fill", v, s)),
            (NoteCoreRouting::UnattributedFunding { venue, symbol }, unattributed("funding", v, s)),
            (
                NoteCoreRouting::UnattributedLiquidation { venue, symbol },
                unattributed("liquidation", v, s),
            ),
            (
                NoteCoreRouting::UnattributedAccountState { venue },
                unattributed("account state", v, ""),
            ),
            (
                NoteCoreRouting::UnattributedCommissionCorrection { venue, symbol },
                unattributed("event", v, s),
            ),
            (NoteCoreRouting::UnattributedOther, unattributed("event", "", "")),
        ] {
            pinned(&note, &words);
            seen.insert(note.id());
        }
    }
    assert_eq!(seen, NoteCoreRoutingId::ALL.into_iter().collect(), "every routing note is pinned");
}

#[test]
fn every_health_note_renders_back_to_its_words() {
    let mut seen = HashSet::new();
    for account in accounts() {
        let note = NoteCoreHealth::TradeLinkUp { account };
        pinned(&note, &format!("trade link up for {account}: stuck-order watchdog resumes"));
        seen.insert(note.id());
        let note = NoteCoreHealth::TradeLinkDown { account };
        pinned(&note, &format!("trade link down for {account}: stuck-order watchdog deferred"));
        seen.insert(note.id());
    }
    for since_ms in [1_700_000_000_123_i64, 0, -1] {
        let since = HaltedAt(since_ms);
        let faults = [
            FaultCore::JournalStall { since },
            FaultCore::JournalHeld { since, why: JournalHold::WriteFailed },
            FaultCore::JournalHeld { since, why: JournalHold::LiftsSpent },
        ];
        for fault in faults {
            let note = NoteCoreHealth::JournalHalt { fault: fault.clone() };
            pinned(&note, &format!("HALT: {fault}"));
            seen.insert(note.id());
            let note = NoteCoreHealth::JournalHaltHeld { fault: fault.clone() };
            pinned(&note, &format!("HALT HELD: {fault}"));
            seen.insert(note.id());
        }
        for lift in [1, MAX_STALL_LIFTS_PER_HOUR, usize::MAX] {
            let at_ms = since_ms.saturating_add(61_999);
            let (at, max) = (HaltedAt(at_ms), MAX_STALL_LIFTS_PER_HOUR);
            let note = NoteCoreHealth::JournalStallLifted { since, at, lift, max };
            let words = format!(
                "halted by a journal stall at {}, lifted at {} after the writer caught up (lift {} of at most \
                 {MAX_STALL_LIFTS_PER_HOUR} an hour): every account trades in the state it held before the halt",
                vike_model::time::utc_rfc3339(since_ms.div_euclid(1000)),
                vike_model::time::utc_rfc3339(at_ms.div_euclid(1000)),
                lift
            );
            pinned(&note, &format!("LIFT: {words}"));
            seen.insert(note.id());
        }
    }
    assert_eq!(seen, NoteCoreHealthId::ALL.into_iter().collect(), "every health note is pinned");
}

/// The restore's notes that list ids, each at every list length.
#[test]
fn every_restore_list_note_renders_back_to_its_words() {
    let mut seen = HashSet::new();
    let mount = MountId::new("maker_b");
    for items in lists() {
        let (count, listed) = (items.len(), sample_words(&strs(&items)));
        let s = || super::cold::boot_restore::sample(&items);
        let notes: Vec<(NoteCoreRestore, String)> = vec![
            (
                NoteCoreRestore::PaperBookKept { count, orders: s() },
                format!(
                    "RESTORE PAPER BOOK: {count} restored order(s) rest again in their paper book: {listed}"
                ),
            ),
            (
                NoteCoreRestore::PaperBookGone { count, orders: s() },
                format!(
                    "RESTORE PAPER BOOK: {count} restored order(s) were on a paper book and no journal held them — \
                     reported gone at boot: {listed}"
                ),
            ),
            (
                NoteCoreRestore::OperatorOrdersWait { count, orders: s() },
                format!(
                    "RESTORE OPERATOR ORDERS: {count} resting order(s) no mount minted (protective stops, limits) \
                     wait for the first reconcile pass to adopt them: {listed}"
                ),
            ),
            (
                NoteCoreRestore::OwnersHeld { mount, count },
                format!(
                    "ORDER OWNERS HELD: mount `{mount}` is not mounted — {count} resting order(s) wait for a mount \
                     of that id; until one lands their fills reach no mount's ledger"
                ),
            ),
            (
                NoteCoreRestore::OwnersHeldLedger { mount, count },
                format!(
                    "ORDER OWNERS HELD: mount `{mount}` is not mounted — {count} resting order(s) and its ledger wait \
                     for a mount of that id; until one lands their fills reach no mount's ledger"
                ),
            ),
            (
                NoteCoreRestore::OwnerConflict { count, conflicts: s() },
                format!(
                    "RESTORE OWNER CONFLICT: the ownership file and the journal name different mounts for {count} \
                     order(s); the FILE's owner is kept: {listed}"
                ),
            ),
            (
                NoteCoreRestore::OperatorOrdersDeclined { count, orders: s() },
                format!(
                    "RESTORE OPERATOR ORDERS NOT ADOPTED: {count} resting order(s) no mount minted stay unknown to \
                     the engine (an operator's order is adopted on a demo or live book of a venue whose order restore \
                     is open, and nowhere else): {listed}"
                ),
            ),
            (
                NoteCoreRestore::OwnersFromJournal { count, orders: s() },
                format!(
                    "RESTORE OWNERS FROM THE JOURNAL: the ownership file did not know {count} resting order(s): \
                     {listed}"
                ),
            ),
            (
                NoteCoreRestore::OwnersFileUnreadable { count, orders: s() },
                format!(
                    "ORDER OWNERS UNREADABLE — ownership comes from the journal only, for {count} resting order(s): \
                     {listed}"
                ),
            ),
            (
                NoteCoreRestore::OwnersNoFile { count, orders: s() },
                format!(
                    "RESTORE OWNERS FROM THE JOURNAL: no ownership file is configured, for {count} resting \
                     order(s): {listed}"
                ),
            ),
            (
                NoteCoreRestore::MountLedgerDropped { count, mounts: s() },
                format!(
                    "RESTORE MOUNT LEDGER DROPPED: {count} mount(s) trade an engine whose journaled state was refused \
                     for its tier, so their journaled position, PnL and commission ledgers are not restored either: {listed}"
                ),
            ),
            (
                NoteCoreRestore::StopsRearmed { count },
                format!(
                    "RESTORE: {count} core-held reduce-only stop(s) re-armed from the journal. They protect ONLY \
                     while this node runs, and each is HELD until its account's first reconcile pass has landed (or \
                     the hold lapses): a price that crosses one while it is held fires it the moment the hold ends, \
                     at whatever the price is then."
                ),
            ),
            (
                NoteCoreRestore::StopsUnplaced { count, arms: s() },
                format!(
                    "RESTORE ARMS DROPPED: {count} core-held reduce-only stop(s) name no account this core can judge \
                     a position against, so they are NOT re-armed (re-arm them): {listed}"
                ),
            ),
            (
                NoteCoreRestore::ArmsUnrouted { count, arms: s() },
                format!(
                    "RESTORE ARMS UNROUTED: {count} restored arm(s) name an account this core runs no engine for; \
                     their fire takes the payload route: {listed}"
                ),
            ),
            (
                NoteCoreRestore::ArmsOtherTier { count, arms: s() },
                format!(
                    "RESTORE ARMS DROPPED: {count} armed conditional(s) of the journal sit on an engine whose \
                     snapshot was another tier's book, so they are NOT re-armed (a fire would place an order on an \
                     account they were never armed on): {listed}"
                ),
            ),
        ];
        for (note, words) in notes {
            pinned(&note, &words);
            seen.insert(note.id());
        }
        for venue in ["sim", "unknownvenue"] {
            let note = NoteCoreRestore::OrderRestoreOff { venue: venue.to_string(), count };
            pinned(
                &note,
                &format!(
                    "ORDER RESTORE OFF for {venue}: {count} restored order(s) stay unconfirmed — no pass will adopt \
                     or retire them: this venue's order restore is off in the restore table, or the operator refused \
                     reconcile"
                ),
            );
            seen.insert(note.id());
        }
        for account_key in accounts() {
            let venue = account_key.venue;
            let quiet = vike_execution::recon::RESTORE_QUIET_PASSES;
            let note = NoteCoreRestore::Unproven {
                venue,
                account: account_key,
                count,
                quiet,
                orders: s(),
            };
            pinned(
                &note,
                &format!(
                    "RESTORE {venue} [account {account_key}]: UNPROVEN {count} order(s) the venue's report does not \
                     list, and silence alone proves nothing: not adopted, not declared gone, no mount told, kept in \
                     the ownership file until the venue reports them closed, a fill of them appears (by order client \
                     id or venue order id), or they stay absent for {quiet} quiet passes (a trigger order only where \
                     the client lists trigger orders): {listed}"
                ),
            );
            seen.insert(note.id());
            let note = NoteCoreRestore::OperatorOrdersEnded { venue, count, orders: s() };
            pinned(
                &note,
                &format!(
                    "RESTORE {venue}: {count} operator order(s) the venue reports ended, forgotten: {listed}"
                ),
            );
            seen.insert(note.id());
            for (paper, why) in [
                (true, "an operator's order is adopted on a demo or live engine only"),
                (false, "this venue's client does not list trigger orders"),
            ] {
                let note = if paper {
                    NoteCoreRestore::OperatorOrdersOnPaper { venue, count, orders: s() }
                } else {
                    NoteCoreRestore::OperatorOrdersUnlisted { venue, count, orders: s() }
                };
                pinned(
                    &note,
                    &format!(
                        "RESTORE {venue}: {count} operator order(s) NOT adopted ({why}): {listed}"
                    ),
                );
                seen.insert(note.id());
            }
            for unread in
                [vec![Symbol::new("ETHUSDT")], vec![Symbol::new("ETHUSDT"), Symbol::new("SOL-USD")]]
            {
                let symbols = unread.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
                let note = NoteCoreRestore::HeldUnread {
                    venue,
                    account: account_key,
                    count,
                    symbols: List::texts(&unread),
                    orders: s(),
                };
                pinned(
                    &note,
                    &format!(
                        "RESTORE {venue} [account {account_key}]: HELD {count} order(s) on admitted symbol(s) \
                         {symbols} the reconcile client was not told about: not adopted, not declared gone, judged by \
                         the first pass whose client has been told: {listed}"
                    ),
                );
                seen.insert(note.id());
            }
            for (adopted, told, gone, gone_unmounted, filled) in
                [(1, 1, 0, 0, 0), (0, 0, 3, 2, u64::MAX)]
            {
                let note = NoteCoreRestore::PassApplied {
                    venue,
                    account: account_key,
                    adopted,
                    told,
                    gone,
                    gone_unmounted,
                    filled,
                    orders: s(),
                };
                pinned(
                    &note,
                    &format!(
                        "RESTORE {venue} [account {account_key}]: adopted {adopted} (mounts told {told}), gone {gone} \
                         ({gone_unmounted} of unmounted mounts, no mount told), filled while down {filled}: {listed}"
                    ),
                );
                seen.insert(note.id());
            }
        }
    }
    let listed: HashSet<NoteCoreRestoreId> = seen;
    assert_eq!(listed.len(), 22, "the restore's list notes: {listed:?}");
}

/// The restore's engine notes: a tier refusal (flat, flat with orders saved or not, holding positions), a carried
/// trading state, a skip for each reason with and without a book, the summary, the steps and a late join.
#[test]
fn every_restore_engine_note_renders_back_to_its_words() {
    let mut seen = HashSet::new();
    let book = |resting: usize, balance: f64| NoteCoreRestoreBook::Book {
        resting,
        balance,
        realized_pnl: -12.5,
        fees: 0.1,
        fill_ids: 7,
    };
    let left_out = |resting: usize, balance: f64| {
        format!(
            "{resting} resting order(s), balance {balance}, realized PnL -12.5, commissions 0.1, 7 fill id(s)"
        )
    };
    let kepts = [
        (
            NoteCoreRestoreKept::Saved { path: "/state/refused-books/sim_ALT-41.json".into() },
            " The refused book is saved to /state/refused-books/sim_ALT-41.json.".to_string(),
        ),
        (
            NoteCoreRestoreKept::NotSaved { why: "no state directory is configured".into() },
            " The refused book could NOT be saved (no state directory is configured).".to_string(),
        ),
    ];
    for (journaled, running) in
        [(AccountTier::Paper, AccountTier::Live), (AccountTier::Demo, AccountTier::Paper)]
    {
        for (seq, seq_words) in
            [(NoteCoreRestoreSeq::Seq { seq: 41 }, "41"), (NoteCoreRestoreSeq::Unknown, "unknown")]
        {
            for balance in [10_000.0, f64::NAN] {
                let key = "sim#ALT".to_string();
                let note = NoteCoreRestore::TierSkipped {
                    key: key.clone(),
                    journaled,
                    running,
                    book: book(0, balance),
                    seq: seq.clone(),
                };
                pinned(
                    &note,
                    &format!(
                        "RESTORE ENGINE SKIPPED {key}: the journaled engine ran at tier `{journaled}` and this engine \
                         runs at tier `{running}`, so its state was NOT restored; it held no open position ({}; \
                         journal snap seq {seq_words}).",
                        left_out(0, balance)
                    ),
                );
                seen.insert(note.id());
                for (kept, kept_words) in kepts.clone() {
                    let note = NoteCoreRestore::TierSkippedKept {
                        key: key.clone(),
                        journaled,
                        running,
                        book: book(2, balance),
                        seq: seq.clone(),
                        kept: kept.clone(),
                    };
                    pinned(
                        &note,
                        &format!(
                            "RESTORE ENGINE SKIPPED {key}: the journaled engine ran at tier `{journaled}` and this \
                             engine runs at tier `{running}`, so its state was NOT restored; it held no open position \
                             ({}; journal snap seq {seq_words}).{kept_words}",
                            left_out(2, balance)
                        ),
                    );
                    seen.insert(note.id());
                    for positions in [
                        vec!["BTCUSDT +0.5 @ 60000".to_string()],
                        (0..9).map(|i| format!("S{i} -1 @ 2")).collect(),
                    ] {
                        let note = NoteCoreRestore::TierRefused {
                            key: key.clone(),
                            journaled,
                            running,
                            positions: positions.len(),
                            listed: super::cold::boot_restore::sample(&positions),
                            book: book(1, balance),
                            seq: seq.clone(),
                            kept: kept.clone(),
                        };
                        pinned(
                            &note,
                            &format!(
                                "RESTORE ENGINE SKIPPED {key}: TIER MISMATCH. The journaled engine ran at tier \
                                 `{journaled}` and this engine runs at tier `{running}`, so none of its state was \
                                 restored: {} open position(s) [{}], {}; journal snap seq {seq_words}. Those \
                                 positions belong to the `{journaled}` account, not to this one.{kept_words} This \
                                 engine starts with an EMPTY book and is HALTED until an operator resumes it \
                                 (SetTradingState; `vike-trader trade account resume <book>` resumes this one engine and \
                                 no other, unless every engine of the node came up halted, which reads as a node-wide \
                                 halt that only `trade resume` lifts)",
                                positions.len(),
                                sample_words(&strs(&positions)),
                                left_out(1, balance)
                            ),
                        );
                        seen.insert(note.id());
                    }
                }
            }
        }
    }
    for (state, booted) in [
        (TradingState::Halted, TradingState::Active),
        (TradingState::Reducing, TradingState::Active),
    ] {
        let (restored, said) =
            (super::restore_notes::state_name(state), super::restore_notes::state_name(booted));
        let note =
            NoteCoreRestore::TradingStateCarried { key: "sim".into(), restored, booted: said };
        pinned(
            &note,
            &format!(
                "RESTORE TRADING STATE sim: {state:?} restored from the journal (this boot said {booted:?}); only a \
                 SetTradingState command loosens it"
            ),
        );
        seen.insert(note.id());
    }
    let key = "sim#GONE";
    let whys = [
        (
            NoteCoreRestoreSkip::OtherVenue { key: key.into(), venue: Venue::Binance },
            format!("{key}: the journaled engine is venue `binance`"),
        ),
        (
            NoteCoreRestoreSkip::OtherMarket {
                key: key.into(),
                symbol: Symbol::new("ETHUSDT"),
                quote: Asset::from_word("USDT").expect("an asset"),
                engine_symbol: Symbol::new("BTCUSDT"),
                engine_quote: Asset::from_word("USDC").expect("an asset"),
            },
            format!(
                "{key}: the journaled engine has no route key and its market ETHUSDT/USDT is not this engine's \
                 BTCUSDT/USDC"
            ),
        ),
        (
            NoteCoreRestoreSkip::SharedKey { key: key.into(), carriers: 2 },
            format!(
                "{key}: 2 journaled engines carry that route key (a journal written before v17 records no account), \
                 so none of them is applied"
            ),
        ),
        (
            NoteCoreRestoreSkip::NoEngine { key: key.into() },
            format!("{key}: this core runs no engine with that route key"),
        ),
    ];
    for (why, why_words) in whys {
        let note = NoteCoreRestore::EngineSkipped { why: why.clone() };
        pinned(&note, &format!("RESTORE ENGINE SKIPPED {why_words}"));
        seen.insert(note.id());
        for positions in [Vec::new(), vec!["BTCUSDT -0.25 @ 61000.5".to_string()]] {
            let dropped = NoteCoreRestoreDropped::Dropped {
                positions: positions.len(),
                listed: super::cold::boot_restore::sample(&positions),
                resting: 3,
                balance: f64::INFINITY,
                realized_pnl: -0.0,
                fees: 1e-9,
            };
            let note = NoteCoreRestore::EngineSkippedHeld { why: why.clone(), dropped };
            pinned(
                &note,
                &format!(
                    "RESTORE ENGINE SKIPPED {why_words}; its journaled book was NOT restored and held {} open \
                     position(s) [{}] and 3 resting order(s) (balance inf, realized PnL -0, commissions 0.000000001): check \
                     the venue for them",
                    positions.len(),
                    sample_words(&strs(&positions))
                ),
            );
            seen.insert(note.id());
        }
    }
    for (applied, engines) in [(0, 0), (1, 2), (usize::MAX, usize::MAX)] {
        let note = NoteCoreRestore::EnginesRestored { applied, engines };
        pinned(
            &note,
            &format!(
                "journal restore: account state (positions, PnL, commissions, balances, fill dedup) put back on {applied} of \
                 {engines} journaled engine(s)"
            ),
        );
        seen.insert(note.id());
    }
    pinned(
        &NoteCoreRestore::StepsRefused,
        "RESTORE STEPS REFUSED: the composition root's restore steps are not a function over this core's engines, so \
         the journaled books are restored without them",
    );
    seen.insert(NoteCoreRestoreId::StepsRefused);
    let (mount, old) = (MountId::new("maker_b"), OrderClientId::new("cafef00d-1"));
    pinned(
        &NoteCoreRestore::ModifyDropped { mount, old: old.clone() },
        &format!(
            "RESTORE MODIFY DROPPED: the move of {old} a restart cut waited for its account, and mount `{mount}` was \
             unmounted: nothing is placed; check the open orders: if {old} still rests it is unchanged"
        ),
    );
    seen.insert(NoteCoreRestoreId::ModifyDropped);
    for key in accounts() {
        for (positions, balance, realized_pnl, arms) in
            [(0, 0.0, 0.0, 0), (2, 9_876.5, -3.25, 4), (1, f64::NAN, f64::NEG_INFINITY, 1)]
        {
            let note = NoteCoreRestore::EngineAwaitsAccount {
                key,
                positions,
                balance,
                realized_pnl,
                arms,
            };
            pinned(
                &note,
                &format!(
                    "RESTORE ENGINE AWAITS ITS ACCOUNT {key}: the account does not run, so its journaled book \
                     ({positions} position(s), balance {balance}, realized PnL {realized_pnl}) and {arms} armed \
                     conditional(s) are kept and restored when it starts"
                ),
            );
            seen.insert(note.id());
            let note = NoteCoreRestore::RestoredOnJoin { key, positions, balance, realized_pnl };
            pinned(
                &note,
                &format!(
                    "RESTORE ON JOIN {key}: the journaled book the boot held for this account is put back on its \
                     engine ({positions} position(s), balance {balance}, realized PnL {realized_pnl}), as the boot \
                     would have"
                ),
            );
            seen.insert(note.id());
        }
    }
    assert_eq!(seen.len(), 11, "the restore's engine notes: {seen:?}");
}

/// The two restore tests between them pin every id of the catalog and of each sub-note.
#[test]
fn the_restore_tests_pin_every_restore_id() {
    assert_eq!(NoteCoreRestoreId::ALL.len(), 22 + 11, "a new restore note is pinned above");
    assert_eq!(NoteCoreRestoreSampleId::ALL.len(), 2);
    assert_eq!(NoteCoreRestoreBookId::ALL.len(), 1);
    assert_eq!(NoteCoreRestoreSeqId::ALL.len(), 2);
    assert_eq!(NoteCoreRestoreKeptId::ALL.len(), 2);
    assert_eq!(NoteCoreRestoreSkipId::ALL.len(), 4);
    assert_eq!(NoteCoreRestoreDroppedId::ALL.len(), 1);
}

/// A note held in a list before the core says it ([`PendingNote`]), the journal restore's report's too, rings as
/// [`CoreThread::say`] would: its id word on the line, its code on the twin.
#[test]
fn a_pending_note_rings_as_said() {
    let mut c = super::test_support::core_with(CoreConfig {
        recent_events_cap: 8,
        ..CoreConfig::default()
    });
    let note = NoteCoreRestore::StopsRearmed { count: 2 };
    c.ring(note.clone().into());
    let journal = crate::replay::NoteCoreJournalRestore::ContingencyLegsEnded { count: 1 };
    c.ring(journal.clone().into());
    let lines: Vec<&str> = c.hot.recent.iter().map(|l| &**l).collect();
    assert_eq!(
        lines,
        ["core.restore.arms.stops_rearmed", "core.journal_restore.contingency_legs_ended"]
    );
    assert_eq!(
        super::test_support::said_note(&c, NoteCoreRestoreId::StopsRearmed.word()),
        vec![note.error_code()]
    );
    assert_eq!(super::test_support::said_note(&c, journal.id().word()), vec![journal.error_code()]);
}

/// **The unverified window's ERROR log names EVERY order, past the `List`'s cap too**: the boot journals the window and
/// says it once (`CoreThread::journal_owed_execution_reports`), and an operator after a crash needs each order by id, as
/// the old line named them. The log line goes on with the whole list, its last id included; the ring says the note once.
#[test]
fn the_unverified_windows_log_names_every_order_past_the_lists_cap() {
    let dir = crate::scratch::Scratch::reserved("vco-unverified-every-id");
    let ids: Vec<OrderClientId> = (0..40).map(|n| format!("unverified-{n:02}").into()).collect();
    let window = crate::replay::ExecutionReportsUnverifiedWindow {
        now_ms: 1_000,
        journal_id: "j-every-id".into(),
        after_sequence: 3,
        through_sequence: 9,
        from_ms: Some(10),
        to_ms: Some(20),
        order_client_ids: ids
            .iter()
            .map(|id| vike_order_sessions::test_support::key(id.as_str()))
            .collect(),
        causes: Vec::new(),
    };
    let config = CoreConfig {
        clock: Box::new(|| 1_000),
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: vike_journal::JournalFileConfig { segment_bytes: 1 << 20, flush_every: 8 },
            snapshot_every: 1_000,
        }),
        owed_execution_reports: crate::replay::OwedExecutionReports {
            unverified: Some(window),
            ..Default::default()
        },
        ..CoreConfig::default()
    };

    let (core, said) = vike_log::capture::captured(|| super::test_support::core_with(config));
    let line = said
        .iter()
        .filter(|e| e.level == tracing::Level::ERROR)
        .map(|e| e.message.as_str())
        .find(|m| m.starts_with("EXECUTION REPORTS UNVERIFIED"))
        .expect("the window is said at ERROR");
    assert!(line.ends_with("unverified-39"), "the last id ends the line: {line}");
    assert!(ids.iter().all(|id| line.contains(id.as_str())), "every id: {line}");
    let word = crate::replay::NoteCoreJournalRestoreId::ReportsUnverifiedOrders.word();
    assert_eq!(super::test_support::said_note(&core, word).len(), 1, "the ring says it once");
}

/// Every list item ([`NoteCoreItem`]) renders back to the words `format!` wrote for it before it was typed, alone and
/// as an item of a note's list on a screen (the generated table's words).
#[test]
fn every_list_item_renders_back_to_its_words() {
    use crate::runtime::notes::liveness_notes::AsDebug;
    use vike_venues::link_deadman::DeadManLinkSource;
    let (venue, symbol) = (Venue::Sim, Symbol::new("BTCUSDT"));
    let [_, account] = accounts();
    let label = AccountLabel::parse("ALT").expect("a legal label");
    let mut items: Vec<(NoteCoreItem, String)> = vec![
        (
            NoteCoreItem::Named { name: "user-mine:binance:USDT-USD:1d".into() },
            "`user-mine:binance:USDT-USD:1d`".into(),
        ),
        (
            NoteCoreItem::Series { venue, symbol, interval: interval("4h") },
            format!("`{venue}:{symbol}:4h`"),
        ),
        (
            NoteCoreItem::OwnerConflict {
                order: OrderClientId::new("o-1"),
                file: MountId::new("maker_a"),
                journal: MountId::new("maker_b"),
            },
            "o-1 (file `maker_a`, journal `maker_b`)".into(),
        ),
    ];
    for before in [vike_model::TradingState::Reducing, vike_model::TradingState::Halted] {
        items.push((
            NoteCoreItem::Reopened { account, before: AsDebug(before) },
            format!("{account} ({before:?})"),
        ));
    }
    for source in
        [DeadManLinkSource::Venue, DeadManLinkSource::TradeLink, DeadManLinkSource::StrategyLink]
    {
        items.push((
            NoteCoreItem::Link { venue, symbol, source: AsDebug(source) },
            format!("{venue}/{symbol} [{source:?}]"),
        ));
    }
    for size in FIGURES {
        items.push((NoteCoreItem::Held { size }, format!("{size:.8}")));
        items.push((
            NoteCoreItem::HeldOf { size, venue, symbol },
            format!("{size:.8} of {venue}/{symbol}"),
        ));
        items.push((
            NoteCoreItem::HeldOfAccount { size, venue, account: label, symbol },
            format!("{size:.8} of {venue}/{label} {symbol}"),
        ));
    }
    for (size, price) in [(1.5, 0.1), (-0.25, 12_345.678), (0.0, 0.0)] {
        items.push((
            NoteCoreItem::Position { symbol, size, price },
            format!("{symbol} {size:+} @ {price}"),
        ));
    }
    let mut seen = HashSet::new();
    for (item, words) in &items {
        pinned(item, words);
        let screen = vike_execution::testing::said(Some(&item.error_code()), "<not in the table>");
        assert_eq!(&screen, words, "{item:?}: a screen's words");
        seen.insert(item.id());
    }
    assert_eq!(seen.len(), NoteCoreItemId::ALL.len(), "every variant is pinned");
    // as the items of a note's list: the note renders back, and a screen writes each item in its own words
    let listed = &items[..5];
    let note = NoteCoreData::StepAwaiting {
        mount: MountId::new("spread"),
        close: 1_000,
        missing: NoteCoreItem::list(listed.iter().map(|(item, _)| item.clone()).collect()),
    };
    let words = format!(
        "STRATEGY WAITING: `spread` has not decided at 1000 ms: it waits for {}, and decides once they come; its \
         opening orders are held, a reduce is not (decision 0307)",
        listed.iter().map(|(_, words)| words.as_str()).collect::<Vec<_>>().join(", ")
    );
    pinned(&note, &words);
    let screen = vike_execution::testing::said(Some(&note.error_code()), "<not in the table>");
    assert_eq!(screen, words, "a screen's words of a list of sub-notes");
}
