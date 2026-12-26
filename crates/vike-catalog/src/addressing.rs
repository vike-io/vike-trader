//! `addressing` — **how a caller NAMES an instrument at each venue's DATA path, and whether a bare
//! symbol at that venue can silently resolve to the wrong book.**
//!
//! Phase 1 (STEP 1) of `docs/decisions/0061-an-instrument-names-its-kind.md`: a per-venue table in
//! the playbook's sense — one row per [`vike_model::VENUES`] entry, each citing the adapter symbol
//! it was read from, a verbatim matrix pin, a completeness test over the roster, and a
//! `vike:new-venue:row` marker so `crates/vike-ops/tests/venues/new_venue_gate.rs` scaffolds a row rather
//! than letting a new venue escape. **Nothing here changes behaviour** — it makes an existing,
//! undocumented reality answerable before anything runs.
//!
//! # ⚠ The fallback REFUSES. It does not answer permissive.
//!
//! 0061 names the shape this must not copy: [`crate::session_calendar_for`]'s own marker *"admits
//! nothing iterates the roster and an unclassified venue silently answers permissive — a kind table
//! that fails permissive is the measured bug wearing a type."* So [`VenueAddressing::UNCLASSIFIED`]
//! is what an unknown venue string gets, it addresses NO class, and its
//! [`VenueAddressingBareSymbol::Unmeasured`] answers `true` to [`VenueAddressing::must_claim`]. A venue reaches a
//! permissive answer only by having a NAMED row that says so.
//!
//! # The three questions a row answers
//!
//! **(a) which classes the venue's DATA path can address** — read off that venue's
//! `CatalogProvider::asset_classes`, which is the set its own catalog mints and therefore the set a
//! caller can pick from. A venue with no data path at all declares an EMPTY set rather than
//! inheriting one. ⚠ A venue's row may name FEWER classes than its catalog mints, when the data
//! path cannot address one of them — the measurement is cited at the row (deribit's
//! `CryptoSpot` is the standing example), because the picker offering a class this column
//! withholds is the gap the column exists to show.
//!
//! **(b) how a caller NAMES each** — [`VenueAddressingNaming`]. The vike `.P` marker, the venue's own instrument
//! id, nothing-to-separate, or unaddressable.
//!
//! **(c) whether a BARE symbol is ambiguous** — [`VenueAddressingBareSymbol`], and the definition is narrow and
//! operational: *can a bare (unsuffixed) symbol at this venue resolve, WITHOUT ERROR, to a book
//! other than the one the caller's spelling names?* A venue whose wrong spelling is REFUSED by the
//! venue is [`VenueAddressingBareSymbol::Unambiguous`] — an error is a correct answer, and 0061's measurement 3 is
//! exactly that case on binance. Only a silent wrong book counts.
//!
//! # What this table is NOT
//!
//! It is not a routing table. `rest_category`, `rest_klines_base` and their siblings stay where they
//! are, because 0061's *"the vocabulary names the PRODUCT, never the venue's word for the route"* is
//! the whole reason a `linear`/`inverse`/`SWAP` word must not appear in this crate.
//!
//! Its production consumers read two different columns. `crates/bridges/bybit/src/history.rs`'s
//! `route_target` reads [`VenueAddressing::must_claim`] to decide whether a bare symbol needs
//! proving at all, and `crates/vike-datahub/src/server/seed_series.rs`'s `refuse_unhonourable_class` reads both
//! [`VenueAddressing::addresses`] and [`VenueAddressingNaming`]. The [`VenueAddressingNaming`] column additionally became THE
//! authority for the `.P` question on 2026-09-19: [`crate::uses_perp_suffix`] derives from
//! [`VenueAddressingNaming::PerpSuffix`] rather than carrying its own copy of the same three venue ids, and
//! [`crate::split_perp_at`] is what a bridge calls to ask it — so a new venue answers "does my
//! symbol carry the marker" exactly once, in this file, at its own row.

use vike_model::AssetClass;

/// How a caller separates a venue's products from each other in the symbol string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VenueAddressingNaming {
    /// vike's own [`vike_venues::PERP_SUFFIX`] marker: a bare symbol is the spot listing, a
    /// `.P`-suffixed one the derivative. The suffix is stripped at the wire seam by
    /// [`crate::split_perp_at`].
    PerpSuffix,
    /// The venue's own instrument id already names the product, so nothing is added or stripped —
    /// okx's dashed `instId`s, deribit's instrument names, hyperliquid's registry ids.
    VenueNative,
    /// The venue lists ONE product plane, so there is no second book for a symbol to be confused
    /// with and nothing to separate.
    NoDerivative,
    /// No data path in this workspace addresses this venue's instruments at all.
    Unaddressable,
}

/// Can a BARE symbol at this venue resolve, without error, to a book other than the one it names?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VenueAddressingBareSymbol {
    /// No. Either the venue lists one plane, or its own ids are product-distinct, or the wrong
    /// spelling is REFUSED by the venue rather than answered from another book.
    Unambiguous,
    /// Yes — MEASURED, with the measurement cited at the row. A caller must supply a class.
    Ambiguous,
    /// Nobody has measured it. Treated as [`VenueAddressingBareSymbol::Ambiguous`] by
    /// [`VenueAddressing::must_claim`] — the scaffolded answer for a fresh bridge and the answer for
    /// an unknown venue string, because a table that fails permissive is the bug this record fixes.
    Unmeasured,
}

/// One venue's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VenueAddressing {
    /// (a) The classes this venue's own catalog mints, and therefore the ones a caller can name.
    pub classes: &'static [AssetClass],
    /// (b) How the caller separates them in the symbol string.
    pub naming: VenueAddressingNaming,
    /// (c) Whether a bare symbol can silently mean another book.
    pub bare_symbol: VenueAddressingBareSymbol,
}

impl VenueAddressing {
    /// The refusing fallback — see this module's doc. An unknown venue addresses nothing and must
    /// be claimed.
    pub const UNCLASSIFIED: Self = Self {
        classes: &[],
        naming: VenueAddressingNaming::Unaddressable,
        bare_symbol: VenueAddressingBareSymbol::Unmeasured,
    };

    /// **Must a caller supply a class before a bare symbol at this venue may be routed?** `true`
    /// for anything not positively measured as unambiguous — the direction that fails CLOSED.
    #[must_use]
    pub const fn must_claim(&self) -> bool {
        !matches!(self.bare_symbol, VenueAddressingBareSymbol::Unambiguous)
    }

    /// Can this venue's data path address `class` at all? An empty row answers `false` for
    /// everything, which is what makes [`VenueAddressingNaming::Unaddressable`] mean something.
    #[must_use]
    pub fn addresses(&self, class: AssetClass) -> bool {
        self.classes.contains(&class)
    }
}

// The class sets, named so a row reads as a declaration rather than a literal. Each is the venue's
// own `CatalogProvider::asset_classes` return, cited at its row.
const CRYPTO_SPOT_AND_PERP: &[AssetClass] = &[AssetClass::CryptoSpot, AssetClass::CryptoPerp];
const FX_AND_CFD: &[AssetClass] = &[AssetClass::Fx, AssetClass::Cfd];

/// **How `venue` is addressed.** An unknown venue is [`VenueAddressing::UNCLASSIFIED`] — it
/// addresses nothing and must be claimed.
///
/// Every row cites the adapter symbol it was read from. When one of those modules changes what it
/// can address, its row here must move with it — `addressing_matrix_is_pinned` fails until it does.
#[must_use]
pub fn addressing_for(venue: &str) -> VenueAddressing {
    match venue {
        // `crates/bridges/binance/src/family/catalog.rs`'s `ASSET_CLASSES`;
        // `crates/bridges/binance/src/history.rs`'s `route_target` routes spot, USDⓈ-M and COIN-M.
        //
        // ⚠ **This venue addresses THREE books through TWO classes, and that is 0061's ruling
        // working rather than a gap.** Binance runs spot, USDⓈ-M futures (`fapi`) and COIN-M
        // (coin-margined/inverse) futures (`dapi`); a perpetual on either futures host is
        // `CryptoPerp`, because 0061 REFUSES to split that variant ("the vocabulary names the
        // PRODUCT, never the venue's word for the route"). So `classes` is unchanged by COIN-M
        // becoming reachable, and the class claim genuinely cannot say which futures book is meant
        // — `crates/bridges/binance/src/instrument/listing.rs`, the venue's own listing, is that decision,
        // and it lives in the bridge exactly because this table is not a routing table.
        //
        // ⚠ Unambiguous DESPITE the same spot/perp string collision bybit has, and the reason is
        // now MEASURED directly rather than inferred from an absence (2026-09-16): binance's three
        // `symbol` sets are DISJOINT — `dapi ∩ fapi` and `dapi ∩ spot(Trading)` are both empty — so
        // a bare symbol names at most one book, and the spot host answers `-1121 Invalid symbol`
        // for a futures string rather than serving one. An error is a correct answer; only a silent
        // wrong book counts here. ⚠ The `pair` field is a different story and is NOT a name: dapi's
        // `pair` values collide with four live spot pairs (`BNBUSD`, `BTCUSD`, `ETHUSD`, `SOLUSD`),
        // which is why the workspace spells a COIN-M instrument `BTCUSD_PERP` and never `BTCUSD`.
        //
        // Since 2026-11-13 the listing (`crates/bridges/binance/src/catalog.rs`) reads dapi too, so the
        // picker can SELECT a COIN-M perpetual and the kept list carries its contract size;
        // `crates/bridges/binance/CLAUDE.md` says what each book reaches.
        "binance" => VenueAddressing {
            classes: CRYPTO_SPOT_AND_PERP,
            naming: VenueAddressingNaming::PerpSuffix,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // `crates/bridges/bybit/src/catalog.rs`'s `CatalogProviderBybit::asset_classes`;
        // `crates/bridges/bybit/src/history.rs`'s `range_target`.
        //
        // ⚠ **THE MEASURED ROW.** A bare symbol here CAN mean an inverse perpetual instead of the
        // spot pair it names, and the spot tape it resolves to is vestigial rather than absent —
        // which is what makes the failure silent. `crates/bridges/bybit/src/instrument/listing.rs` carries
        // the predicate, the two counts that sized it, and the residual.
        "bybit" => VenueAddressing {
            classes: CRYPTO_SPOT_AND_PERP,
            naming: VenueAddressingNaming::PerpSuffix,
            bare_symbol: VenueAddressingBareSymbol::Ambiguous,
        },
        // `crates/bridges/okx/src/catalog.rs`'s `asset_classes`;
        // `crates/bridges/okx/src/history.rs`'s `candles_url` interpolates the caller's `instId`
        // VERBATIM. A dashed id (`BTC-USDT`, `BTC-USDT-SWAP`, `BTC-USDT-250627`) already names its
        // product, so there is no bare form to be ambiguous.
        "okx" => VenueAddressing {
            classes: &[
                AssetClass::CryptoSpot,
                AssetClass::CryptoPerp,
                AssetClass::CryptoFuture,
                AssetClass::Option,
            ],
            naming: VenueAddressingNaming::VenueNative,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // `crates/bridges/deribit/src/catalog.rs`'s `asset_classes`, LESS `CryptoSpot` (below);
        // `crates/bridges/deribit/src/history.rs`'s module doc states it needs no
        // [`vike_venues::PERP_SUFFIX`] handling because its instrument names
        // (`BTC-PERPETUAL`, `BTC-27JUN25`, `BTC-27JUN25-60000-C`) are already unambiguous.
        //
        // ⚠ **THIS ROW NAMES THREE CLASSES WHILE THE CATALOG MINTS FOUR, ON PURPOSE.** The catalog
        // has classified `kind == "spot"` as `CryptoSpot` since 2026-10-04 (`BTC_USDC`, `ETH_USDC`)
        // so the picker can offer the pair, and this row withholds the class because the data path
        // cannot yet address a spot instrument END TO END. MEASURED against the keyless public
        // mainnet endpoints that day: REST history addresses it (`get_tradingview_chart_data`
        // answers `BTC_USDC` at resolutions 1, 5, 720 and `1D`), and the `book.*` and `quote.*`
        // channels stream — but `public/subscribe` answers an EMPTY result for
        // `trades.BTC_USDC.100ms` and `chart.trades.BTC_USDC.{resolution}` (`agg2` and
        // `trades.spot.{currency}.100ms` matched nothing either; `raw` needs auth).
        // `crates/bridges/deribit/src/feed/decode.rs`'s `classify_rpc_reply` reads an empty result
        // as an error, so the market-data engine's connection carrying the stream (its reader,
        // `crates/bridges/deribit/src/feed/mod.rs`'s `DeribitBus`, calls it a refusal) reconnect-loops on it: a spot
        // chart would seed from REST and never go live.
        // Adding `CryptoSpot` here is a claim about that live half too, so it waits for a spot
        // bars/trades lane (or a decision that history-only is enough to claim) — and
        // `addressing_matrix_is_pinned` plus `intervals_for` (which keys off this row) move with it.
        //
        // The 132 new linear USDC perpetuals need NO row change: `BTC_USDC-PERPETUAL` answers on
        // REST and on all four live channels, and `CryptoPerp` is already here.
        "deribit" => VenueAddressing {
            classes: &[AssetClass::Option, AssetClass::CryptoFuture, AssetClass::CryptoPerp],
            naming: VenueAddressingNaming::VenueNative,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // `crates/bridges/oanda/src/catalog.rs`'s `asset_classes`;
        // `crates/vike-catalog/src/symbol.rs`'s `to_oanda_instrument` rewrites a six-character pair
        // into the venue's underscored spelling. One product plane — a CFD on this venue is the
        // same addressable instrument as the pair, not a second book.
        "oanda" => VenueAddressing {
            classes: FX_AND_CFD,
            naming: VenueAddressingNaming::NoDerivative,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // `crates/bridges/ig/src/catalog.rs`'s `asset_classes` (a `QueryBacked` provider, so it
        // enumerates nothing); `crates/bridges/ig/src/history/prices.rs` takes an IG EPIC through the session
        // and maps prices to bars. An epic names one market outright. `[Fx, Cfd]`, the catalog's own
        // set (owner ruling F-8): IG lists no cash equity or index instrument (a share or an index
        // is a CFD there), and this row named `Equity` and `Index` too, MORE than the catalog mints,
        // so the datahub let through an ig Equity or Index seed no ig row can be.
        "ig" => VenueAddressing {
            classes: FX_AND_CFD,
            naming: VenueAddressingNaming::VenueNative,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // ⚠ `crates/bridges/fxcm/src/history.rs` is a KEYLESS HISTORY source only (`KlineSourceFxcm`: weekly and
        // yearly candle files of FXCM's public archive, 21 pairs, `1m`/`1h`/`1d`) — no live bar or tick
        // seam, no session. The class set stays EMPTY on purpose, rather than `asset_classes`'
        // `[Fx, Cfd]` (what that provider offers the PICKER): this column says what the picker and the
        // chart seed may OFFER, the archive is reached by an operator's `Backfill` alone, and `Fx` here
        // would also let a chart seed fetch from it. Opening the row is a decision, not an edit.
        "fxcm" => VenueAddressing {
            classes: &[],
            naming: VenueAddressingNaming::Unaddressable,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // `crates/bridges/dukascopy/src/catalog.rs`'s `CATALOG_CLASSES`;
        // `crates/bridges/dukascopy/src/history.rs` downloads the keyless per-hour `.bi5` archive for a
        // pair. One product plane, one archive per pair.
        "dukascopy" => VenueAddressing {
            classes: FX_AND_CFD,
            naming: VenueAddressingNaming::NoDerivative,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // `crates/bridges/polymarket/src/catalog/mod.rs`'s `asset_classes`;
        // `crates/bridges/polymarket/src/feed/depth.rs` addresses an ERC-1155 outcome `token_id`. A token
        // id is a venue-native identity and names exactly one outcome book.
        "polymarket" => VenueAddressing {
            classes: &[AssetClass::PredictionMarket],
            naming: VenueAddressingNaming::VenueNative,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // ⚠ **THE SECOND MEASURED AMBIGUITY, and the one on an ORDER path.**
        // `crates/bridges/vike-ibkr` ships no `CatalogProvider` at all, so this row's class set is
        // read from `crates/bridges/vike-ibkr/src/instrument/contract.rs`'s `parse_simplified`, which has
        // exactly two arms: a `.IDEALPRO` third segment is CASH (fx), and EVERYTHING ELSE is an
        // equity — silently. So `ESZ5.GLOBEX.USD` is submitted as a stock. 0061 pins this as a
        // contradiction rather than fixing it; the row is what makes it answerable.
        "ibkr" => VenueAddressing {
            classes: &[AssetClass::Equity, AssetClass::Fx],
            naming: VenueAddressingNaming::VenueNative,
            bare_symbol: VenueAddressingBareSymbol::Ambiguous,
        },
        // `crates/bridges/ctrader/src/catalog.rs`'s `asset_classes`;
        // `crates/bridges/ctrader/src/feed/mod.rs` subscribes by the numeric symbol id
        // `crates/bridges/ctrader/src/instrument/symbols.rs` resolves. A registry id names one instrument.
        "ctrader" => VenueAddressing {
            classes: FX_AND_CFD,
            naming: VenueAddressingNaming::VenueNative,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // `crates/bridges/alpaca/src/catalog.rs`'s `asset_classes`;
        // `crates/bridges/alpaca/src/feed/mod.rs`'s `class_of` reads a user name's class and wire
        // name off its KEPT row (decision 0290: `BTCUSD` is the coin `BTC/USD`, `AAPL` the share),
        // never off a `/`, and routes to a different stream host per class (its `StreamRoute`, a
        // route and not a second `AssetClass`: the private enum 0061 named as a partial encoding of
        // this axis was renamed so). One user name is one row, so a bare symbol names one plane.
        "alpaca" => VenueAddressing {
            classes: &[AssetClass::Equity, AssetClass::CryptoSpot],
            naming: VenueAddressingNaming::VenueNative,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // `crates/bridges/aster/src/catalog.rs` returns `vike_binance::family::catalog::
        // ASSET_CLASSES` verbatim; `crates/bridges/aster/src/history.rs`'s `range_target` is the
        // binance-family shape with its own host pair.
        //
        // ⚠ The one wrinkle, and it does NOT make the bare symbol ambiguous:
        // `crates/vike-venues/src/commission_lane.rs`'s `USD1_SETTLED_SUFFIX` exists because two
        // identically-shaped strings can only be separated by the venue's own listing. That is a
        // SUFFIX question (WHICH perp), not a bare question (perp or spot) — a bare aster symbol
        // still means the spot listing.
        "aster" => VenueAddressing {
            classes: CRYPTO_SPOT_AND_PERP,
            naming: VenueAddressingNaming::PerpSuffix,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // `crates/bridges/hyperliquid/src/catalog.rs`'s `asset_classes`; its ids are the venue's own
        // (`BTC` is the perp, `HYPE/USDC` the spot pair, `test:ABC` a dex-qualified coin) and
        // `crates/bridges/hyperliquid/src/execution/state.rs`'s `build_order_wire` lookup returns an ERROR
        // rather than a guess for a string the venue's symbology does not hold — which 0061 calls the
        // target state this whole record points at.
        "hyperliquid" => VenueAddressing {
            classes: CRYPTO_SPOT_AND_PERP,
            naming: VenueAddressingNaming::VenueNative,
            bare_symbol: VenueAddressingBareSymbol::Unambiguous,
        },
        // vike:new-venue:row // TODO(new-venue: {venue}): READ THE BRIDGE'S `data.rs` BEFORE KEEPING THIS. The
        // vike:new-venue:row // scaffolded row says the venue addresses NOTHING and that nobody has measured whether a
        // vike:new-venue:row // bare symbol can mean another book — both of which are REFUSING answers, which is the
        // vike:new-venue:row // only safe default (see this module's doc). Fill in `classes` from the venue's own
        // vike:new-venue:row // `CatalogProvider::asset_classes`, pick a `VenueAddressingNaming`, and move `bare_symbol` off
        // vike:new-venue:row // `Unmeasured` only with a measurement cited here. Then pin the row in
        // vike:new-venue:row // `addressing_matrix_is_pinned`.
        // vike:new-venue:row "{venue}" => VenueAddressing::UNCLASSIFIED,
        _ => VenueAddressing::UNCLASSIFIED,
    }
}

#[path = "addressing_tests.rs"]
#[cfg(test)]
mod addressing_tests;
