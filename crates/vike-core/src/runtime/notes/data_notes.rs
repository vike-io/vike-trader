//! **What the core says about its data** (a symbol's paper book moving between intervals, paper funding, a moment that
//! went ahead without a bar, a late bar, a bars fill, a mount's input gone stale): [`NoteCoreData`], each line a runtime
//! note (`CoreThread::say`), its ring line the catalog id's word and its twin the id and typed params; a screen puts the
//! words back (`vike_tradehub_client::wire::CoreSnapshotWire::recent_said`). Every template is the line's old words,
//! byte for byte, pinned per variant by `crates/vike-core/src/runtime/tests/notes/notes_render_back.rs`.

use super::*;
use vike_errors::List;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::Venue;

vike_errors::error_enum! {
    /// The core's notes about its data, each with its catalog id (the module doc).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreData with ids NoteCoreDataId {
        /// A longer series of `venue`/`symbol` takes the paper book of the silent main one (decision 0307): `from`'s
        /// last bar closed at `last`, `closes` of its closes ago.
        BookMoved { venue: Venue, symbol: Symbol, from: BarInterval, to: BarInterval, last: i64, closes: i64 }
            => "core.data.book.moved":
            "BOOK MOVED `{venue}:{symbol}`: {from} -> {to}, its last bar closed at {last} ms, {closes} closes ago; \
             its stops and paper orders judge on {to} bars that open at or after its last close, until it comes \
             back (decision 0307)",
        /// [`Self::BookMoved`] from a series that has no bar.
        BookMovedNoBar { venue: Venue, symbol: Symbol, from: BarInterval, to: BarInterval }
            => "core.data.book.moved_no_bar":
            "BOOK MOVED `{venue}:{symbol}`: {from} -> {to}, it has no bar; its stops and paper orders judge on {to} \
             bars that open at or after its last close, until it comes back (decision 0307)",
        /// The main series `to` takes its paper book back from `from`.
        BookBack { venue: Venue, symbol: Symbol, from: BarInterval, to: BarInterval } => "core.data.book.back":
            "BOOK BACK `{venue}:{symbol}`: {from} -> {to}, its stops and paper orders judge on {to} bars again \
             (decision 0307)",
        /// Every time series of `venue`/`symbol` is silent and none may take the main one's place.
        BookSilent { venue: Venue, symbol: Symbol, main: BarInterval, last: i64, closes: i64 }
            => "core.data.book.silent":
            "BOOK SILENT `{venue}:{symbol}`: main {main} silent, no fallback: its last bar closed at {last} ms, \
             {closes} closes ago, and no series that may take its place closes; no bar judges its stops and paper \
             orders until it comes back (decision 0307)",
        /// A restored funding clock missed the settlements `missing` (epoch ms), which the stored history lacks.
        FundingNoRate { account: AccountRef, symbol: Symbol, missing: List }
            => "core.data.funding.not_booked_no_rate":
            "PAPER FUNDING NOT BOOKED on {account} {symbol}: no stored rate for the settlement(s) [{missing}] missed \
             while the node was down; they are not booked later",
        /// The engine holds no usable price of `symbol` at the settlement `settled`.
        FundingNoPrice { account: AccountRef, symbol: Symbol, settled: i64 }
            => "core.data.funding.not_booked_no_price":
            "PAPER FUNDING NOT BOOKED on {account} {symbol}: no price at the settlement {settled}",
        /// A paper funding payment booked from the venue's rate.
        FundingBooked { venue: Venue, symbol: Symbol, amount: f64, rate: f64, settled: i64 }
            => "core.data.funding.booked":
            "PAPER FUNDING {venue} {symbol}: {amount} at rate {rate} (settlement {settled})",
        /// The `venue` moment closing at `close` went ahead without `missing` (each id in backticks) after
        /// `timeout_ms`.
        MomentDeadline { venue: Venue, close: i64, missing: List, timeout_ms: i64 }
            => "core.data.moment.timeout_deadline":
            "MOMENT TIMEOUT: the `{venue}` moment closing at {close} ms went ahead without {missing}: they did not \
             come within {timeout_ms} ms",
        /// [`Self::MomentDeadline`]: a later bar of the venue came first.
        MomentSuperseded { venue: Venue, close: i64, missing: List }
            => "core.data.moment.timeout_superseded":
            "MOMENT TIMEOUT: the `{venue}` moment closing at {close} ms went ahead without {missing}: a later bar of \
             the venue came first",
        /// [`Self::MomentDeadline`]: the core stopped.
        MomentShutdown { venue: Venue, close: i64, missing: List } => "core.data.moment.timeout_shutdown":
            "MOMENT TIMEOUT: the `{venue}` moment closing at {close} ms went ahead without {missing}: the core \
             stopped",
        /// A bar closed at `close` came `late_ms` after its close, once its moment had gone ahead.
        LateBar { venue: Venue, symbol: Symbol, interval: BarInterval, close: i64, late_ms: i64 }
            => "core.data.moment.late_bar":
            "LATE BAR: `{venue}:{symbol}:{interval}` closed at {close} ms and came {late_ms} ms after its close, once \
             its moment had gone ahead: its fills, its history and its price fold, and a strategy that decided at \
             {close} ms did not read it",
        /// A bars fill (decision 0344) folded `count` bars its feed lost to a reconnect, closing from `first` to
        /// `last`.
        BarsFilled { venue: Venue, symbol: Symbol, interval: BarInterval, first: i64, last: i64, count: usize }
            => "core.data.moment.bars_filled":
            "BARS FILLED: `{venue}:{symbol}:{interval}` took back {count} bars its feed lost, closing from {first} ms \
             to {last} ms: their fills, their history and their price fold as a late bar's, and only a strategy still \
             waiting for one decides on it",
        /// Mount `mount`'s step at `close` is still held after the moment's timeout: its set misses `missing` (each
        /// id in backticks).
        StepAwaiting { mount: MountId, close: i64, missing: List } => "core.data.step.awaiting":
            "STRATEGY WAITING: `{mount}` has not decided at {close} ms: it waits for {missing}, and decides once they \
             come; its opening orders are held, a reduce is not (decision 0307)",
        /// Mount `mount` stepped at `close` with every bar of its set, `waited_ms` after its wait began, `skipped`
        /// older closes passed over.
        StepResumed { mount: MountId, close: i64, waited_ms: i64, skipped: usize }
            => "core.data.step.resumed":
            "STRATEGY RESUMED: `{mount}` decided at {close} ms with every bar of its series, {waited_ms} ms after its \
             wait began; {skipped} older closes skipped (decision 0307)",
        /// Mount `mount`'s input `input` has no bar from `from` to `to` while its market was open.
        InputGap { mount: MountId, input: String, from: i64, to: i64 } => "core.data.input.gap":
            "INPUT GAP: `{mount}` reads `{input}`, which has no bar from {from} ms to {to} ms while its market was \
             open: its history holds a hole there",
        /// The input's newest bar closed at `closed`, more than two of its bars before `at`.
        InputStale { mount: MountId, input: String, closed: i64, at: i64 } => "core.data.input.stale":
            "INPUT STALE: `{mount}` reads `{input}`, whose newest bar closed at {closed} ms, more than two of its \
             bars before {at} ms: its opening orders are held, a reduce is not",
        /// The input's bar closing at `due` (its market open) is missing at `at`.
        InputMissing { mount: MountId, input: String, due: i64, at: i64, closed: i64 }
            => "core.data.input.missing":
            "INPUT STALE: `{mount}` reads `{input}`, whose bar closing at {due} ms (its market was open) is missing \
             at {at} ms (its newest closed at {closed} ms): its opening orders are held, a reduce is not",
        /// The input is fresh again.
        InputFresh { mount: MountId, input: String } => "core.data.input.fresh":
            "INPUT FRESH: `{mount}` reads `{input}` fresh again; its opening orders are no longer held",
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Say one [`NoteCoreData`] (`CoreThread::say`).
    #[cold]
    #[inline(never)]
    pub(crate) fn say_data(&mut self, note: NoteCoreData) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }
}
