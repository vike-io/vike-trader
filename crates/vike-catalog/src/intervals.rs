//! `intervals` — **which BAR INTERVALS each `(venue, instrument type)` pair serves, and where that
//! answer was read from.**
//!
//! Phase 4 of `docs/decisions/0061-an-instrument-names-its-kind.md`, the half that record calls
//! *"the owner's interval table keys on the same pair and lands here"*. It is the playbook's STEP 1
//! in the strict sense — **one row per (venue, class) pair, each citing the source it was read
//! from, a verbatim matrix pin, a completeness test over [`vike_model::VENUES`], and a
//! `vike:new-venue:row` marker** — and **nothing consumes [`intervals_for`] yet** (the bybit, okx and
//! deribit bridges read only their WORDS here, [`venue_interval_word`]). That is deliberate:
//! `crates/vike-venues/CLAUDE.md`'s "Per-venue capability maps (the playbook)" section requires STEP 1 to merge BYTE-IDENTICAL and
//! STEP 2 to flip behaviour one venue at a time, and the divergences this table exposes (deribit's
//! missing `4h` and longer, binance's spot-only `1s`) are PINNED here rather than fixed.
//!
//! # Why it keys on the PAIR and not on the venue
//!
//! Because exactly one venue's answer moves with the instrument type, and pretending otherwise
//! would lose the fact. **MEASURED 2026-09-16** by the datahub's `venue_interval_matrix` live
//! probe (since decision 0164 the venue calls are the gatewayhub's, and the probe is
//! `crates/vike-gatewayhub/tests/lanes/venue_interval_matrix.rs`, which drives the same dispatch over
//! [`PROBED_AXIS`]), against the live public endpoints:
//!
//! * **every probed venue serves `5m`, `15m` and `1h` on every instrument type it lists** — the
//!   headline, and the reason that harness exists: the plumbing was missing, not the data;
//! * **`1s` is binance SPOT only** — so binance's two rows below genuinely differ;
//! * **`3d` is binance only.**
//!
//! ⚠ **The harness probed THREE venues — binance, bybit, okx — and the collector table dispatches
//! SIX.** aster, deribit and hyperliquid have never been probed, and this table says so in the one
//! way that cannot be mistaken for an answer: their rows carry [`VenueIntervalsEvidence::Unmeasured`] or
//! are read off the bridge's OWN code table instead. Nothing here is inferred from a venue's
//! documentation, and nothing is inferred from a sibling venue's behaviour.
//!
//! ⚠ **The harness's results live on STDOUT and are committed nowhere else.** This table IS the
//! commit of the two exceptions above; a full cell-by-cell capture is follow-up work, not claimed
//! here.
//!
//! # The fallback REFUSES to answer, which is not the same as refusing
//!
//! [`crate::addressing_for`]'s fallback answers "addresses nothing, must be claimed" — a REFUSAL,
//! because a wrong route writes a wrong book. An interval question has a third honest answer:
//! *nobody looked*. Collapsing that into "no" would make this table claim binance does not serve
//! `8h` — an interval [`PROBED_AXIS`] never asked about — so [`VenueIntervalsVerdict`] has three
//! variants and [`VenueIntervals::verdict`] answers [`VenueIntervalsVerdict::Unmeasured`] wherever the
//! evidence does not reach. **A caller that treats `Unmeasured` as `Serves` has widened this
//! table, and a caller that treats it as `Refuses` has narrowed it; both are wrong, and the enum is
//! what makes that a deliberate choice rather than a default.**
//!
//! # What this table is NOT
//!
//! It is not `vike_datahub_client::seed::SEED_INTERVALS`. That constant is a WIRE allowlist both
//! ends of one protocol predict with, deliberately narrower than any one venue, and its own doc
//! already declares the divergence this table measures — *"`4h` is in this set and outside the new
//! intersection"* for deribit. This table is the per-venue answer that constant's doc says "is what
//! makes this answerable per venue"; wiring the two together is STEP 2 and is not done here.
//!
//! It is also not a routing table, for the same reason [`crate::addressing_for`] is not. Three venues'
//! own words for an interval (`"60"`, `"1H"`, `"1D"`) DO live here, as the one copy of each: bybit's,
//! okx's and deribit's bridges refuse an interval before a request leaves, so their word table is the
//! fact a [`VenueIntervalsEvidence::BridgeTable`] row states. Each bridge looks its word up
//! ([`venue_interval_word`]) and spells its own refusal; the row's membership is read off the same table.

use vike_model::AssetClass;

/// **The intervals the measurement ASKED about** — the axis
/// `crates/vike-gatewayhub/tests/lanes/venue_interval_matrix.rs` sweeps, restated here because an absence
/// from a [`VenueIntervalsEvidence::Probed`] row only means "refused" for an interval that was actually
/// asked.
///
/// An interval outside this axis has no probed verdict at all, which is what
/// [`VenueIntervalsVerdict::Unmeasured`] exists to say. Binance's `8h` is the standing example: the venue
/// publishes one, nobody probed it, and this table does not pretend either way.
pub const PROBED_AXIS: [&str; 15] =
    ["1s", "1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "12h", "1d", "3d", "1w", "1M"];

/// Where a row's interval set came from — and therefore how far an ABSENCE from it reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VenueIntervalsEvidence {
    /// **CLOSED.** Read off the venue's word table the bridge dials with ([`venue_interval_word`]),
    /// which refuses everything outside the set BEFORE a request leaves the box. An absence here is a
    /// refusal this workspace performs itself, so it is a total answer for every interval.
    BridgeTable,
    /// **CLOSED OVER [`PROBED_AXIS`].** Measured against the live venue. An interval inside the
    /// axis and absent from the set was asked and did not come back; one outside the axis was never
    /// asked.
    Probed,
    /// **OPEN.** The bridge carries no code table and nobody has probed this pair: the caller's
    /// string is interpolated and the venue answers. The set is EMPTY and every interval is
    /// [`VenueIntervalsVerdict::Unmeasured`] — the row is a declaration that this pair is unmeasured, not
    /// a claim that it serves nothing.
    Unmeasured,
    /// **CLOSED AND EMPTY.** [`crate::addressing_for`] says this venue's data path cannot address
    /// this class at all, so there is no pair here to serve an interval for. Every interval is
    /// [`VenueIntervalsVerdict::Refuses`], and the refusal is the addressing table's, not this one's.
    Unaddressable,
}

/// One `(venue, class)` pair's answer about one interval. **Three-valued on purpose** — see this
/// module's doc for why collapsing it to a `bool` is a bug in whichever direction it is collapsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VenueIntervalsVerdict {
    /// The pair serves it, on the evidence the row cites.
    Serves,
    /// The pair does NOT serve it, and the row's evidence reaches far enough to say so.
    Refuses,
    /// **Nobody looked.** Not a refusal and not a permission.
    Unmeasured,
}

/// One `(venue, class)` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VenueIntervals {
    /// The intervals this pair is known to SERVE, in ascending bar width. Empty under
    /// [`VenueIntervalsEvidence::Unmeasured`] and [`VenueIntervalsEvidence::Unaddressable`].
    pub intervals: &'static [&'static str],
    /// How far an absence from [`Self::intervals`] reaches.
    pub evidence: VenueIntervalsEvidence,
}

impl VenueIntervals {
    /// The answer for a class the venue's addressing row does not name.
    pub const UNADDRESSABLE: Self =
        Self { intervals: &[], evidence: VenueIntervalsEvidence::Unaddressable };

    /// The answer for a pair with no code table and no measurement — the scaffolded row, and the
    /// row every venue with no kline collector in this workspace carries.
    pub const UNMEASURED: Self =
        Self { intervals: &[], evidence: VenueIntervalsEvidence::Unmeasured };

    /// **Does this pair serve `interval`?** Three-valued; see [`VenueIntervalsVerdict`].
    #[must_use]
    pub fn verdict(&self, interval: &str) -> VenueIntervalsVerdict {
        if self.intervals.contains(&interval) {
            return VenueIntervalsVerdict::Serves;
        }
        match self.evidence {
            VenueIntervalsEvidence::BridgeTable | VenueIntervalsEvidence::Unaddressable => {
                VenueIntervalsVerdict::Refuses
            }
            VenueIntervalsEvidence::Probed if PROBED_AXIS.contains(&interval) => {
                VenueIntervalsVerdict::Refuses
            }
            VenueIntervalsEvidence::Probed | VenueIntervalsEvidence::Unmeasured => {
                VenueIntervalsVerdict::Unmeasured
            }
        }
    }
}

// The interval sets, named so a row reads as a declaration rather than a literal. Each is cited at
// the row that uses it, and each is ASCENDING BY BAR WIDTH so the pin reads as a ladder.

/// Binance SPOT — [`PROBED_AXIS`] entire. The `1s` is what makes this row differ from its sibling.
const BINANCE_SPOT: &[&str] =
    &["1s", "1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "12h", "1d", "3d", "1w", "1M"];

/// Binance FUTURES (USDⓈ-M and COIN-M alike) — [`PROBED_AXIS`] minus `1s`.
const BINANCE_FUTURES: &[&str] =
    &["1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "12h", "1d", "3d", "1w", "1M"];

// The three venues whose bridge refuses an interval itself: each one's word for every store interval it
// serves, `(store interval, the venue's word)`, ascending by bar width. These ARE the wire: the bridge
// looks its request's and its live topic's word up here ([`venue_interval_word`]) and spells its own
// refusal, and the row's membership below is read off the same table, so the two cannot drift.

/// Bybit V5's kline `interval` ("1", "60", "D", …), which `crates/bridges/bybit/src/history.rs`'s
/// `interval_code` reads.
const BYBIT_WORDS: [(&str, &str); 13] = [
    ("1m", "1"),
    ("3m", "3"),
    ("5m", "5"),
    ("15m", "15"),
    ("30m", "30"),
    ("1h", "60"),
    ("2h", "120"),
    ("4h", "240"),
    ("6h", "360"),
    ("12h", "720"),
    ("1d", "D"),
    ("1w", "W"),
    ("1M", "M"),
];

/// OKX's candle `bar` (lower-case minutes, upper-case hour, day, week and month: "1m", "1H", "1Dutc"), which
/// `crates/bridges/okx/src/history.rs`'s `bar_code` reads; its WS candle channel suffix is the same word.
/// ⚠ From `6h` up the word is the `utc` one: OKX's plain `6H`, `12H`, `1D`, `1W` and `1M` are cut on the Hong Kong
/// day (UTC+8), its `…utc` twins on the UTC day every other crypto venue and decision 0329 use. MEASURED 2026-12-16
/// on `BTC-USDT-SWAP`, REST and the business socket alike: `1D` opens 16:00 UTC, `1Dutc` 00:00; `6H` at 22/04/10/16,
/// `6Hutc` at 00/06/12/18; `12H` at 16/04, `12Hutc` at 00/12; `1W` Sunday 16:00, `1Wutc` Monday 00:00; `1M` the last
/// day of the month at 16:00, `1Mutc` the 1st at 00:00; `4H` (and every shorter word) already opens on the UTC grid.
const OKX_WORDS: [(&str, &str); 13] = [
    ("1m", "1m"),
    ("3m", "3m"),
    ("5m", "5m"),
    ("15m", "15m"),
    ("30m", "30m"),
    ("1h", "1H"),
    ("2h", "2H"),
    ("4h", "4H"),
    ("6h", "6Hutc"),
    ("12h", "12Hutc"),
    ("1d", "1Dutc"),
    ("1w", "1Wutc"),
    ("1M", "1Mutc"),
];

/// Deribit's chart `resolution`, the part of its published enum cut on the UTC grid, which
/// `crates/bridges/deribit/src/history.rs`'s `resolution_code` reads. The enum's `180`, `360`, `720` and `1D`
/// are left out on purpose: the venue cuts them from 08:00 UTC, its settlement hour, not from the UTC day
/// (decision 0329), so they are refused like the `4h` it has no code for (`resolution_code`'s doc has the
/// measurement).
const DERIBIT_WORDS: [(&str, &str); 8] = [
    ("1m", "1"),
    ("3m", "3"),
    ("5m", "5"),
    ("10m", "10"),
    ("15m", "15"),
    ("30m", "30"),
    ("1h", "60"),
    ("2h", "120"),
];

/// The store intervals of a word table, in its order: a row's membership, read off the table itself.
const fn stored_intervals<const N: usize>(
    words: &[(&'static str, &'static str); N],
) -> [&'static str; N] {
    let mut out = [""; N];
    let mut i = 0;
    while i < N {
        out[i] = words[i].0;
        i += 1;
    }
    out
}

/// [`BYBIT_WORDS`]' intervals.
const BYBIT_CODED: &[&str] = &stored_intervals(&BYBIT_WORDS);

/// [`OKX_WORDS`]' intervals.
const OKX_CODED: &[&str] = &stored_intervals(&OKX_WORDS);

/// [`DERIBIT_WORDS`]' intervals. **The odd one out in both directions**: nothing above `2h`, and it uniquely
/// carries `10m` (outside [`PROBED_AXIS`]).
const DERIBIT_CODED: &[&str] = &stored_intervals(&DERIBIT_WORDS);

/// **`venue`'s own word for the store interval `interval`** (`1h` is bybit's `60`, okx's `1H`, deribit's
/// `60`), or `None` where that venue's table has no such interval. A venue with no word table here (every
/// venue but bybit, okx and deribit) is `None` too: its bridge passes the caller's string or keeps its own
/// table. The bridge that asks spells the refusal, in its own words.
#[must_use]
pub fn venue_interval_word(venue: &str, interval: &str) -> Option<&'static str> {
    let words: &[(&str, &str)] = match venue {
        "bybit" => &BYBIT_WORDS,
        "okx" => &OKX_WORDS,
        "deribit" => &DERIBIT_WORDS,
        _ => return None,
    };
    words.iter().find(|(stored, _)| *stored == interval).map(|(_, word)| *word)
}

/// **Which intervals `venue` serves for `class`.** A class the venue's addressing row does not name
/// is [`VenueIntervals::UNADDRESSABLE`] before any row is consulted, so the two tables cannot
/// disagree about which pairs exist.
///
/// An unknown venue string is [`VenueIntervals::UNADDRESSABLE`] too — it reaches that answer
/// through [`crate::addressing_for`]'s own refusing fallback rather than through a rule here.
#[must_use]
pub fn intervals_for(venue: &str, class: AssetClass) -> VenueIntervals {
    // THE PAIR IS THE KEY, and the first half of it is the addressing table's answer rather than a
    // second opinion: a class this venue cannot address has no interval question.
    if !crate::addressing_for(venue).addresses(class) {
        return VenueIntervals::UNADDRESSABLE;
    }
    match venue {
        // MEASURED 2026-09-16 by the datahub's `venue_interval_matrix` probe (now
        // `crates/vike-gatewayhub/tests/lanes/venue_interval_matrix.rs`) over
        // [`PROBED_AXIS`]. **The one venue whose answer moves with the instrument type**, and the
        // reason this table keys on the pair: `1s` came back on spot and on nothing else. The
        // binance family bridge carries NO interval code table at all
        // (`crates/bridges/binance/src/family/history/klines.rs`'s `klines_url` interpolates the caller's
        // string), so `Probed` is the strongest evidence available here — an absence means the
        // probe asked and got nothing back, never that this workspace refused.
        //
        // ⚠ Both futures books share ONE row, deliberately: 0061 refuses to split `CryptoPerp` into
        // USDⓈ-M and COIN-M, and `crates/bridges/binance/src/instrument/listing.rs` — the venue's own
        // listing — is what separates them. A second row here would be this table doing routing.
        "binance" => VenueIntervals {
            intervals: if matches!(class, AssetClass::CryptoSpot) {
                BINANCE_SPOT
            } else {
                BINANCE_FUTURES
            },
            evidence: VenueIntervalsEvidence::Probed,
        },
        // `crates/bridges/bybit/src/history.rs`'s `interval_code`. Read off the CODE TABLE rather than
        // off the probe although both exist, because the code table is CLOSED: it refuses `1s` and
        // `3d` before the request leaves the box, which is a stronger statement than "the probe got
        // nothing back" and is the same statement the probe measured.
        //
        // Spot and perp share one row: `interval_code` is consulted before `Category` is chosen, so
        // the venue's own category cannot move this answer.
        "bybit" => {
            VenueIntervals { intervals: BYBIT_CODED, evidence: VenueIntervalsEvidence::BridgeTable }
        }
        // `crates/bridges/okx/src/history.rs`'s `bar_code`, and identical in MEMBERSHIP to bybit's
        // above while being a different table with a different wire vocabulary (`1H`, `1Dutc`). The
        // duplication is the playbook's, not an accident: two venues agreeing is a measurement.
        //
        // One row for all four classes. `REST_CANDLES` interpolates the caller's `instId` verbatim
        // and `bar_code` never sees the instrument type, so a swap, a dated future and an option
        // are asked the same question. **This is okx's half of "declared as needing nothing"** —
        // see `the_venues_that_need_nothing_say_so` in this module's tests.
        "okx" => {
            VenueIntervals { intervals: OKX_CODED, evidence: VenueIntervalsEvidence::BridgeTable }
        }
        // `crates/bridges/deribit/src/history.rs`'s `resolution_code`, whose own test
        // `resolution_code_errors_on_intervals_deribit_does_not_serve` pins the gaps.
        //
        // ⚠ **THE ROW THAT MAKES THIS TABLE WORTH HAVING.** `4h`, `6h`, `12h` and `1d` are inside
        // `vike_datahub_client::seed::SEED_INTERVALS` and outside this set, so such a deribit seed
        // is refused by the venue's own table after passing the wire allowlist. That constant's doc
        // already declares the divergence and says a per-venue table is what makes it answerable —
        // this is that table, and PINNING the divergence rather than resolving it is STEP 1's whole
        // discipline. Never probed: the harness's roster predates this venue's collector.
        "deribit" => VenueIntervals {
            intervals: DERIBIT_CODED,
            evidence: VenueIntervalsEvidence::BridgeTable,
        },
        // ⚠ **UNMEASURED, and that is the honest row.** Aster pages through the binance family's
        // `klines_url`, so it carries no code table either — but the probe roster has never named
        // it, so there is no measurement to copy and the binance row above is a statement about
        // binance. Inferring this row from the family shape is exactly the guess this column exists
        // to refuse.
        "aster" => VenueIntervals::UNMEASURED,
        // ⚠ UNMEASURED for the same reason by a different route:
        // `crates/bridges/hyperliquid/src/history/klines.rs`'s `candle_snapshot_body` sends the caller's
        // interval string verbatim in the JSON body, so nothing in this workspace refuses one, and
        // the probe roster has never named this venue.
        "hyperliquid" => VenueIntervals::UNMEASURED,
        // The venues with NO kline collector in `crates/vike-gatewayhub/src/rest/kline_sources.rs`'s `KLINE_SOURCES`. Each
        // has a bar path of some kind — oanda's candles, ig's prices, ctrader's trendbars,
        // dukascopy's `.bi5` archive, alpaca's bars — and none has an interval table in this
        // workspace or a row in the probe roster, so each is UNMEASURED rather than assumed. A
        // NAMED row, not an omission: the playbook's rule, and what proves they were classified.
        "oanda" => VenueIntervals::UNMEASURED,
        "ig" => VenueIntervals::UNMEASURED,
        "dukascopy" => VenueIntervals::UNMEASURED,
        "ctrader" => VenueIntervals::UNMEASURED,
        "alpaca" => VenueIntervals::UNMEASURED,
        // ⚠ `crates/bridges/polymarket/src/feed/depth.rs` addresses an ERC-1155 outcome token's price
        // history, which is not a kline grid at all. UNMEASURED rather than a set, because naming
        // one would assert this venue has a bar-interval axis.
        "polymarket" => VenueIntervals::UNMEASURED,
        // ⚠ `crates/bridges/vike-ibkr` has a historical collector behind its own feature and no
        // interval table in this crate's reach. UNMEASURED.
        "ibkr" => VenueIntervals::UNMEASURED,
        // ⚠ `crates/bridges/fxcm/src/history.rs` is a history source reached by `Backfill` alone, so its
        // addressing row addresses NO class and the guard above answers before this arm is reached
        // (the source serves `1m`, `1h` and `1d` and refuses the rest itself). The arm exists because a
        // NAMED row is what proves the venue was classified rather than forgotten — the identical
        // convention `addressing_for` follows for this venue.
        "fxcm" => VenueIntervals::UNADDRESSABLE,
        // vike:new-venue:row // TODO(new-venue: {venue}): a scaffolded venue addresses NO class, so the guard at the
        // vike:new-venue:row // top of this function already answers UNADDRESSABLE for it and this arm is never
        // vike:new-venue:row // reached. Keep it anyway — a NAMED arm is what `every_roster_venue_has_a_named_arm`
        // vike:new-venue:row // reads. The moment this venue's `addressing_for` row names a class, replace UNMEASURED
        // vike:new-venue:row // with what the bridge's own interval table says (or leave it and pin the measurement's
        // vike:new-venue:row // absence), and add one PINNED row per class it addresses.
        // vike:new-venue:row "{venue}" => VenueIntervals::UNMEASURED,
        _ => VenueIntervals::UNADDRESSABLE,
    }
}

#[path = "intervals_tests.rs"]
#[cfg(test)]
mod intervals_tests;
