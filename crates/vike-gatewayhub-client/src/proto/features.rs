//! The `Welcome.features` capability vocabulary of the gatewayhub: every string the daemon
//! advertises and a client negotiates on, and the builder/reader pairs for the value-carrying
//! entries (`market_data_venue=`, `credentialed_data_venue=`, `cs_venue=`).
//!
//! The words this wire shares with another hub's (`wire_msgpack`, `gateway_status`, `market_data_venue=` with its
//! pair) and the reader of every `prefix=value` entry live one crate down, in `vike_hub_protocol::features`, and are
//! named there.
//!
//! An additive verb is negotiated by one of these strings, never by a `GATEWAYHUB_PROTO_VERSION`
//! bump, and has three legs — the daemon advertises it exactly when it serves the verb, the client
//! refuses LOCALLY without sending when it is absent (naming the string), and an older daemon
//! answers the unknown variant with `Response::Error` and KEEPS the connection:
//! `docs/decisions/0112-an-additive-verb-is-negotiated-by-a-feature-string-never-by-a-version-bump.md`.
//!
//! Every capability check is whole-string equality (`f == FEATURE_*`), so a value-carrying entry
//! can neither satisfy nor shadow a named capability.
//!
//! ⚠ **What is advertised is a fact about the BUILD and the ARMED lanes of the daemon, never about
//! a venue's liveness.** The `Welcome` is the same whether or not a venue is reachable: a string
//! says "this daemon serves the verb", and the verb's own answer says "the venue just failed".

use vike_hub_protocol::features::{
    FEATURE_DAEMON_STATUS, FEATURE_GATEWAY_STATUS, FEATURE_WIRE_MSGPACK, values_after,
};
use vike_hub_protocol::frame::BodyCodec;

/// The form a client writes in to a daemon that advertised `features`: msgpack with field names where it says
/// [`FEATURE_WIRE_MSGPACK`], else JSON, and the daemon answers each request, and every frame its class writes after
/// it, in the form it came in (`client::GatewayClient`'s module doc). Never LZ4: every client of the gatewayhub is a
/// daemon on its box.
pub fn gateway_codec(features: &[String]) -> BodyCodec {
    if features.iter().any(|f| f == FEATURE_WIRE_MSGPACK) {
        BodyCodec::Msgpack
    } else {
        BodyCodec::Json
    }
}

/// The plane sentinel: the one string every gatewayhub pushes UNCONDITIONALLY, so a client learns
/// BEFORE it signs which daemon answered. A client that cannot find it refuses to send `Auth`
/// (`client::GatewayClient::connect`): a mac signed toward the wrong port is a mac for another
/// service (the datahub's twin is `load_bars`).
///
/// ⚠ A constant rather than a literal because something REFUSES on it, and a sentinel renamed on one
/// side only would refuse every connection. The VALUE is the frozen token.
pub const GATEWAYHUB_PLANE_SENTINEL: &str = "gatewayhub";

/// Gates the `stream` socket class: [`Request::DataOpen`](super::Request::DataOpen) and the
/// `StreamUp` / `StreamDown` (`vike_market_stream::wire`) frames after it.
///
/// A BUILD fact. Which venues the stream serves is the per-venue
/// [`FEATURE_MARKET_DATA_VENUE_PREFIX`](vike_hub_protocol::features::FEATURE_MARKET_DATA_VENUE_PREFIX) set.
pub const FEATURE_GATEWAY_DATA: &str = "gateway_data";

/// Gates the delivery class of a stream subscription: the `class` of a `StreamUp::Subscribe`, the
/// `StreamUp::Delivery` frame that changes it on a live subscription and the `StreamDown::Delivery`
/// marker that tells the subscriber where in the frame order it changed (`vike_market_stream::wire`).
/// A subscriber that cannot take a superseded frame (the datahub's recorder on a depth lane) raises
/// the class; a daemon without the string conflates as it always did.
///
/// A BUILD fact, advertised with [`FEATURE_GATEWAY_DATA`] (it is a property of the stream plane). The VALUE
/// is the frozen token `stream_class`.
pub const FEATURE_GATEWAY_STREAM_CLASS: &str = "stream_class";

/// Gates the stream plane's FUNDING frames (`vike_market_stream::wire`'s `StreamDown::Funding`, the venue's
/// public funding rate and next settlement): a subscriber that sees the string asks for them with
/// `StreamUp::Funding` at the start of its session, and a session that never asks is sent none, so a
/// subscriber that predates the frame is never sent one. A BUILD fact, advertised with
/// [`FEATURE_GATEWAY_DATA`]. The VALUE is the token `stream_funding`, the datahub strategy lane's string for
/// the same tube feature too.
pub const FEATURE_GATEWAY_STREAM_FUNDING: &str = "stream_funding";

/// Gates the stream plane's FILL frames (`vike_market_stream::wire`'s `StreamDown::BarFill`, a series' closes a
/// reconnect missed as one message): a subscriber that sees the string asks for them with `StreamUp::BarFill` at the
/// start of its session, and a session that never asks is sent each bar as the plain `StreamDown::BarClose` it always
/// read. A BUILD fact, advertised with [`FEATURE_GATEWAY_DATA`]. The VALUE is the token `stream_bar_fill`, the datahub
/// strategy lane's string for the same tube feature too.
pub const FEATURE_GATEWAY_STREAM_BAR_FILL: &str = "stream_bar_fill";

// `FEATURE_GATEWAY_STREAM_BINARY_TICKS` (`stream_binary_ticks`) and `FEATURE_GATEWAY_STREAM_KEYED_TICKS`
// (`stream_keyed_ticks`) gated the stream plane's binary and keyed tick bodies until 2026-12-16 (decision 0167's
// amendment of that day): every session of protocol 4 gets them with no ask, so the words are retired and no build
// advertises them again.

/// Gates the tick PUMP op of the stream plane (`SubscriptionOperation::Ticks`, `vike_market_stream::wire`): the CEX
/// `spawn_*_market_data` feeds hosted at the daemon, delivering a symbol's quote, trade and book frames
/// at the pump's own granularity on the caller's price grid. A BUILD fact, advertised when a pump table
/// is mounted. A daemon without it answers the op's frame as a desync, so a client that hosts a pump
/// refuses locally (naming the string) rather than send one.
pub const FEATURE_GATEWAY_FEED_TICK: &str = "gateway_feed_tick";

/// Gates the `network` of [`Request::DataOpen`](super::Request::DataOpen): the daemon builds the venue
/// client for the network the session names (the one venue whose feed follows the account tier,
/// Hyperliquid). ⚠ A daemon that does NOT advertise it ignores the unknown field and would open the
/// MAIN network, so a client that asks for a network refuses locally without this string and never sends
/// the open.
pub const FEATURE_GATEWAY_STREAM_NETWORK: &str = "stream_network";

/// Gates the paged FETCH family — [`Request::Fetch`](super::Request::Fetch) with its
/// `FetchProgress` / `FetchPage` / `FetchDone` / `FetchFailed` replies — for the keyless lanes:
/// klines, funding, the dukascopy tick range, the catalog list and the option-contract index.
pub const FEATURE_GATEWAY_FETCH: &str = "gateway_fetch";

/// Gates the progress frames' CONTRACT: the daemon answers every `Fetch` with an immediate
/// `FetchProgress` and then at least one frame every `vike_hub_protocol::progress::PROGRESS_EVERY`, so the client's idle
/// bound is per request (`max(floor, 3 × next_in_ms)`) instead of unbounded.
///
/// ⚠ A daemon without it may be silent for the whole fetch, and the client refuses it by name
/// rather than guess a bound that would clip a slow but live fetch (R8: a remote fetch must not time
/// out sooner than the in-process one).
pub const FEATURE_GATEWAY_FETCH_PROGRESS: &str = "gateway_fetch_progress";

/// Gates [`Request::FetchCancel`](super::Request::FetchCancel): the client abandons a fetch it
/// started and the daemon stops at its next page or hour-file boundary.
///
/// ⚠ Absent, a client cannot stop a fetch early; it still DROPS the connection, which cancels
/// every fetch that connection started, so a stop probe keeps working — only more slowly.
pub const FEATURE_GATEWAY_FETCH_CANCEL: &str = "gateway_fetch_cancel";

/// Gates [`Request::FetchCredentialed`](super::Request::FetchCredentialed) — the `Scope::Write`
/// lane: a fetch whose venue call spends a credential the DAEMON holds (the OANDA practice token).
/// The set of venues it serves is the per-venue [`FEATURE_CREDENTIALED_DATA_VENUE_PREFIX`] set.
pub const FEATURE_GATEWAY_FETCH_CREDENTIALED: &str = "gateway_fetch_credentialed";

/// Gates the dukascopy tick range ([`FetchWhat::Ticks`](super::FetchWhat::Ticks)). A separate
/// string from [`FEATURE_GATEWAY_FETCH`] because only the build that links the `.bi5` fetch serves it.
pub const FEATURE_GATEWAY_TICKS: &str = "gateway_ticks";

/// Gates [`Request::CatalogDescribe`](super::Request::CatalogDescribe) and the catalog lanes of
/// [`Request::Fetch`](super::Request::Fetch) (`CatalogList`, `CatalogSearch`).
pub const FEATURE_GATEWAY_CATALOG: &str = "gateway_catalog";

/// Gates the options surface: [`Request::OptionsRest`](super::Request::OptionsRest), the
/// `OptionIndex` fetch and [`Request::OptionsFeedOpen`](super::Request::OptionsFeedOpen).
pub const FEATURE_GATEWAY_OPTIONS: &str = "gateway_options";

/// Gates [`OptionsCall::Listing`](super::OptionsCall::Listing): the venue's option listing with each
/// underlying's `markprice.options` index, read from the venue rather than from a table, and the
/// refresh that reads it again now. Advertised with [`FEATURE_GATEWAY_OPTIONS`] by a daemon that knows the
/// call; an older one lacks it and a client refuses LOCALLY, naming it.
pub const FEATURE_GATEWAY_OPTIONS_LISTING: &str = "gateway_options_listing";

/// Gates [`FetchWhat::OptionTrades`](super::FetchWhat::OptionTrades): the options venue's public trade log over a
/// client-named window. Advertised with [`FEATURE_GATEWAY_OPTIONS`] by a daemon that knows the lane; an older one
/// lacks it and a client refuses LOCALLY, naming it.
pub const FEATURE_GATEWAY_OPTION_TRADES: &str = "gateway_option_trades";

/// Gates [`Request::ResolveFamily`](super::Request::ResolveFamily) — the polymarket rolling-family
/// resolver.
pub const FEATURE_GATEWAY_FAMILY: &str = "gateway_family";

/// Gates the market-rules lanes of [`Request::Fetch`](super::Request::Fetch) (`ClosedMarketRules`,
/// `MarketRulesOfToken`): a prediction-market venue's rules texts. Advertised by a daemon that knows the
/// lane; an older one lacks it and a client refuses LOCALLY, naming it.
pub const FEATURE_GATEWAY_MARKET_RULES: &str = "gateway_market_rules";

/// Gates [`FetchWhat::SeriesMarketRules`](super::FetchWhat::SeriesMarketRules): the closed markets of ONE
/// recurring series, asked by their slugs. Advertised with [`FEATURE_GATEWAY_MARKET_RULES`] by a daemon that
/// knows the lane; an older one lacks it and a client refuses LOCALLY, naming it.
pub const FEATURE_GATEWAY_MARKET_RULES_SERIES: &str = "gateway_market_rules_series";

/// Gates [`Request::CredentialPresence`](super::Request::CredentialPresence) — a presence WORD for
/// the credential a lane reads, never a value (decision 0102's rule carried over the hop).
pub const FEATURE_GATEWAY_PRESENCE: &str = "gateway_presence";

/// The prefix of a per-venue CREDENTIALED-FETCH entry — `credentialed_data_venue=oanda`: the venues whose
/// credentialed lane ([`FEATURE_GATEWAY_FETCH_CREDENTIALED`]) this daemon serves, because it holds the
/// credential for them. A separate set from
/// [`FEATURE_MARKET_DATA_VENUE_PREFIX`](vike_hub_protocol::features::FEATURE_MARKET_DATA_VENUE_PREFIX): the stream
/// plane serves keyless venues only, and a venue is never in both.
pub const FEATURE_CREDENTIALED_DATA_VENUE_PREFIX: &str = "credentialed_data_venue=";

/// Build the `credentialed_data_venue=<slug>` entry — the WRITE half of [`advertised_credentialed_data_venues`].
pub fn credentialed_data_venue_feature(slug: &str) -> String {
    format!("{FEATURE_CREDENTIALED_DATA_VENUE_PREFIX}{slug}")
}

/// Every credentialed-fetch venue slug a daemon advertised, in ADVERTISEMENT ORDER. It reads ONE
/// prefix, deliberately: a reader that also accepted `market_data_venue=` would report a keyless venue as
/// credentialed.
pub fn advertised_credentialed_data_venues(features: &[String]) -> Vec<String> {
    values_after(features, FEATURE_CREDENTIALED_DATA_VENUE_PREFIX)
}

/// The prefix of a per-venue CREDENTIALED-STREAM entry — `cs_venue=alpaca`: the venues whose stream the
/// daemon logs in to as the account the strategy trades, because it holds the credential
/// (`Scope::Write` only; the credential never crosses the hop). A separate set from
/// [`FEATURE_MARKET_DATA_VENUE_PREFIX`](vike_hub_protocol::features::FEATURE_MARKET_DATA_VENUE_PREFIX): a venue is
/// keyless or credentialed, never both.
pub const FEATURE_CS_VENUE_PREFIX: &str = "cs_venue=";

/// Build the `cs_venue=<slug>` entry — the WRITE half of [`advertised_cs_venues`].
pub fn cs_venue_feature(slug: &str) -> String {
    format!("{FEATURE_CS_VENUE_PREFIX}{slug}")
}

/// Every credentialed-stream venue slug a daemon advertised, in ADVERTISEMENT ORDER. It reads ONE prefix,
/// like [`advertised_credentialed_data_venues`]: a reader that also accepted `market_data_venue=` would report a keyless venue as
/// credentialed.
pub fn advertised_cs_venues(features: &[String]) -> Vec<String> {
    values_after(features, FEATURE_CS_VENUE_PREFIX)
}

/// Every fixed capability string this daemon speaks, the plane sentinel first: the vocabulary a daemon
/// picks its `Welcome.features` from (which of them it advertises is the daemon's build and armed-lane
/// fact; the `market_data_venue=` and `credentialed_data_venue=` entries are built by
/// `vike_hub_protocol::features::market_data_venue_feature` and [`credentialed_data_venue_feature`]) and the list a
/// test peer advertises whole. `every_fixed_feature_is_known` (in `proto_tests.rs`) holds it complete against
/// this file and the two shared words it names from `vike_hub_protocol::features`.
pub const KNOWN_FEATURES: [&str; 23] = [
    GATEWAYHUB_PLANE_SENTINEL,
    FEATURE_GATEWAY_DATA,
    FEATURE_GATEWAY_STREAM_CLASS,
    FEATURE_GATEWAY_STREAM_FUNDING,
    FEATURE_GATEWAY_STREAM_BAR_FILL,
    FEATURE_GATEWAY_FETCH,
    FEATURE_GATEWAY_FETCH_PROGRESS,
    FEATURE_GATEWAY_FETCH_CANCEL,
    FEATURE_GATEWAY_FETCH_CREDENTIALED,
    FEATURE_GATEWAY_TICKS,
    FEATURE_GATEWAY_CATALOG,
    FEATURE_GATEWAY_OPTIONS,
    FEATURE_GATEWAY_OPTIONS_LISTING,
    FEATURE_GATEWAY_OPTION_TRADES,
    FEATURE_GATEWAY_FAMILY,
    FEATURE_GATEWAY_MARKET_RULES,
    FEATURE_GATEWAY_MARKET_RULES_SERIES,
    FEATURE_GATEWAY_PRESENCE,
    FEATURE_GATEWAY_STATUS,
    // The status block every hub answers (`Request::Status`), a word shared with the other hubs.
    FEATURE_DAEMON_STATUS,
    // The session codec, which every daemon of this build speaks on every class.
    FEATURE_WIRE_MSGPACK,
    // The strategy lane's strings (wave 2, W10) are appended AFTER the wave-1 list, as the daemon appends them.
    FEATURE_GATEWAY_STREAM_NETWORK,
    FEATURE_GATEWAY_FEED_TICK,
];

// ---- The TRADE class (wave 2) --------------------------------------------------------------------
//
// Armed together by a daemon that serves the trade lane (`crates/vike-gatewayhub`'s `trade/`), each a
// separate string because each is a separate DECODE leg an older daemon may lack. A client refuses
// LOCALLY, naming the string, before it signs or sends (`GatewayClient::require_feature`): `Auth` under
// `Scope::Trade` is never written to a daemon that did not advertise `gateway_trade`.
//
// They are NOT in `KNOWN_FEATURES`: that list is the DATA vocabulary and the daemon's own test holds a
// full data build equal to it. The trade strings are `KNOWN_TRADE_FEATURES`, and the daemon's trade
// lane appends them when it serves the class.

/// Gates the `trade` socket class itself: [`Request::TradeOpen`](super::Request::TradeOpen), the
/// `TradeUp` / `TradeDown` frames after it and `Scope::Trade`.
pub const FEATURE_GATEWAY_TRADE: &str = "gateway_trade";

/// Gates the resume cursor: `TradeOpen.resume`, `Event.seq` replay and `ReplayUnavailable`. Absent, a
/// client opens with no cursor and reconciles instead of replaying.
pub const FEATURE_GATEWAY_TRADE_CURSOR: &str = "gateway_trade_cursor";

/// Gates `TradeUp::ResolveOrders` / `TradeDown::OrdersResolved`: the query-only resolution of a
/// Written-but-unacknowledged submit after a gatewayhub restart.
pub const FEATURE_GATEWAY_TRADE_RESOLVE: &str = "gateway_trade_resolve";

/// Gates `TradeUp::WireIds` / `TradeDown::WireIdsReply`: the boot-time translation of restored client
/// order ids (hyperliquid's `cloid = keccak(order client id)`), answered from a cache before the fold runs.
pub const FEATURE_GATEWAY_TRADE_WIRE_IDS: &str = "gateway_trade_wire_ids";

/// Gates the lease: one trade client per `(venue, account)`, `LeaseHeld`, the explicit fenced takeover
/// and the duplex heartbeat.
pub const FEATURE_GATEWAY_LEASE: &str = "gateway_lease";

/// Gates [`Request::ArmingQuery`](super::Request::ArmingQuery) and its `ArmingTable` reply.
pub const FEATURE_GATEWAY_ARMING: &str = "gateway_arming";

/// Gates `TradeUp::AdapterStart` / `TradeDown::AdapterReply`: the venue adapter start over the lease.
pub const FEATURE_GATEWAY_ADAPTER: &str = "gateway_adapter";

/// Gates [`Request::PreflightQuery`](super::Request::PreflightQuery) and its `PreflightLegs` reply.
pub const FEATURE_GATEWAY_PREFLIGHT: &str = "gateway_preflight";

/// Gates [`Request::CredentialsChanged`](super::Request::CredentialsChanged) and its `CredentialsReloaded` reply: the
/// reconnect of ONE account's sessions on the credentials the store holds now (decision 0287). Advertised by a daemon
/// that mounts the trade lane, the one that runs sessions; a client refuses LOCALLY against one that does not.
pub const FEATURE_GATEWAY_CREDENTIALS_CHANGED: &str = "gateway_credentials_changed";

/// Gates `AdapterReply::Running::contract_value`: the notional kind and per-unit factor of the engine symbol
/// (decision 0170). A daemon without it sends the old scalar and no value, which this client reads as
/// `None` (`Linear`, 1.0): right for a venue whose bridge reports none, WRONG for one that can report an
/// inverse contract (deribit) or an exchange multiplier (ibkr), so the tradehub refuses to run those on a
/// daemon that does not advertise it (`TradeLease::reports_contract_value`).
pub const FEATURE_GATEWAY_TRADE_CONTRACT_VALUE: &str = "gateway_trade_contract_value";

/// Gates `TradeUp::SymbolProperties` / `TradeDown::SymbolPropertiesReply`: the venue facts of ANY symbol of the
/// lease's exchange over the trade key alone, so the node can admit it (`Command::AdmitSymbol`, decision
/// 0173). Only a venue whose `TradeLane` answers it (bybit, binance, aster) gives a fact; the rest answer a reason.
pub const FEATURE_GATEWAY_TRADE_SYMBOL_PROPERTIES: &str = "gateway_trade_symbol_properties";

/// Gates `TradeUp::VenueRead` / `TradeDown::VenueReadReply`: an operator's READ of the lease's account at
/// the venue (its balance with the per-exchange allowance, or its open orders), over the trade key
/// alone. A DECODE capability: a daemon that predates it cannot decode the variant, so a client refuses
/// locally against one that does not advertise it. Advertised by every build that carries the trade lane;
/// a venue whose bridge offers no such read answers `not offered by <venue>` in the reply, not here.
pub const FEATURE_GATEWAY_TRADE_VENUE_READ: &str = "gateway_trade_venue_read";

/// Gates the THIRD kind of that read, `VenueReadKind::Positions` on `TradeUp::VenueRead` (the positions the
/// venue says the account holds), and the `VenueRead::Positions` answer. A DECODE capability, and
/// ⚠ the one that protects the lease: `TradeUp::VenueRead` already exists on a daemon that advertises
/// `gateway_trade_venue_read`, but that daemon cannot decode the new kind's name, and a trade frame the daemon
/// cannot decode ENDS the lease (the account's trading lease, not only the read). So a client asks for
/// positions only of a daemon that advertises THIS string, and says in words that it is too old otherwise.
/// A daemon that advertises it advertises `gateway_trade_venue_read` too.
pub const FEATURE_GATEWAY_TRADE_VENUE_POSITIONS: &str = "gateway_trade_venue_positions";

/// Gates `TradeDown::ReconcileReply::read`: the admitted symbols the daemon's reconcile client READ for the
/// answer, named by the daemon on page 0 of a list kind (decision 0174's reopener; the reply field is
/// additive, so an older node ignores the key). A node that sees the string stops trusting its own
/// mirror alone (`trade/told.rs`) for the venues whose client names a list: what the lease claims is
/// what it told AND the daemon names. Absent, the claim is the mirror's, as it always was.
pub const FEATURE_GATEWAY_TRADE_RECONCILE_READ: &str = "gateway_trade_reconcile_read";

/// Gates `TradeUp::Modify::new_trigger_price`: a stop-limit's or a take-profit's trigger modify. The key is
/// additive, so a daemon that predates it would DROP it and move the limit alone: a client sends a trigger
/// only to a daemon that advertises this string, and refuses the modify in words otherwise.
pub const FEATURE_GATEWAY_TRADE_MODIFY_TRIGGER: &str = "gateway_trade_modify_trigger";

/// Gates the attributes wave's order terms on `TradeUp::Submit` / `TradeUp::SubmitBatch` (decision 0267):
/// `OrderRequest::attributes`, `trail_percent`, `adjust`, a hidden display (`display_quantity` 0) and a release the venue
/// holds itself. The keys are additive, so a daemon that predates them would DROP them and send a plain order: a
/// client sends such an order only to a daemon that advertises this string, and refuses it in words otherwise.
pub const FEATURE_GATEWAY_TRADE_ORDER_ATTRIBUTES: &str = "gateway_trade_order_attributes";

/// Gates `TradeUp::Reconnect` / `TradeDown::ReconnectReply`: the lease's holder asks the daemon to restart THIS
/// lease's venue session (decision 0314; the operator's `trade account restart` of a running account), which the
/// daemon does as a credential verb's reconnect does (decision 0287) for this one session. A DECODE capability: a
/// daemon that predates it cannot decode the variant and ends the lease on it, so a client refuses locally against
/// one that does not advertise it, before a byte is written.
pub const FEATURE_GATEWAY_TRADE_RECONNECT: &str = "gateway_trade_reconnect";

/// Gates the trade lease's ORDER KEYS (decision 0317's N5″ amendment, plan D's N5″-5): a daemon that advertises it
/// speaks keys only, every order id of a trade frame its sender's numbers after the session declarations
/// (`TradeUp::OrderSessions`) that name them, to a client that says [`TRADE_ORDER_KEYS_WORD`] in its `Reads`. The
/// word is new with keys only, so a daemon or a client of the text phase is told by its absence and refused by name
/// on both sides before any frame moves: the client refuses to open a lease locally (`crate::client`'s
/// `open_trade`), the daemon answers a `TradeOpen` from a client that did not say the word `TradeRefused`.
pub const FEATURE_GATEWAY_TRADE_ORDER_KEYS: &str = "gateway_trade_order_keys_only";

/// Gates [`Request::CredentialWrite`](super::Request::CredentialWrite) and its `CredentialWritten` reply: the
/// tradehub's account plane hands this daemon, the one that opens `keys.db` (decision 0164; row 1.3), the key a person
/// it judged admin set. A client refuses LOCALLY against a daemon that does not advertise it, and writes nothing.
pub const FEATURE_GATEWAY_CREDENTIAL_WRITE: &str = "gateway_credential_write";

/// Gates [`Request::RegisterInvite`](super::Request::RegisterInvite) and its `Registration` reply: the tradehub's
/// invitation door hands this daemon the registration's one transaction (decision 0288 item 7.3; row 1.3). Absent, the
/// tradehub refuses the guest (`invitation refused`) and writes nothing.
pub const FEATURE_GATEWAY_REGISTER_INVITE: &str = "gateway_register_invite";

/// Gates [`Request::GridChangesOpen`](super::Request::GridChangesOpen), the `grid_changes` class (decision 0337): the
/// datahub holds it open to hear the grid differences the trade lane's detector sees and to answer each it recorded.
/// Advertised with the trade class (the detector is the trade lane's); the open is Read scope, so the datahub's key
/// opens it. A client refuses LOCALLY against a daemon that does not advertise it.
pub const FEATURE_GATEWAY_GRID_CHANGES: &str = "gateway_grid_changes";

/// The word a client says in its `vike_hub_protocol::handshake::HandshakeFrame::Reads` to a daemon that advertised
/// [`FEATURE_GATEWAY_TRADE_ORDER_KEYS`]: it speaks keys only on a lease opened on this connection. Not a `Welcome`
/// string, so no daemon advertises it.
pub const TRADE_ORDER_KEYS_WORD: &str = "trade_order_keys_only";

/// Whether a lease to a daemon that advertised `features` speaks order keys: the daemon advertised
/// [`FEATURE_GATEWAY_TRADE_ORDER_KEYS`], so this client said [`TRADE_ORDER_KEYS_WORD`] (`crate::client`'s
/// `connect_observed`). A lease to any other daemon is not opened.
pub fn trade_order_keys(features: &[String]) -> bool {
    features.iter().any(|f| f == FEATURE_GATEWAY_TRADE_ORDER_KEYS)
}

/// The prefix of a per-venue TRADE entry - `trade_venue=binance` - one per venue whose adapter this
/// daemon build carries, so a client learns at the handshake which venues it may open a lease for.
/// A pair ([`trade_venue_feature`] / [`advertised_trade_venues`]) so the two ends cannot drift on the
/// spelling, like `market_data_venue=` and `credentialed_data_venue=`.
pub const FEATURE_TRADE_VENUE_PREFIX: &str = "trade_venue=";

/// Build the `trade_venue=<slug>` entry - the WRITE half of [`advertised_trade_venues`].
pub fn trade_venue_feature(slug: &str) -> String {
    format!("{FEATURE_TRADE_VENUE_PREFIX}{slug}")
}

/// Every trade venue slug a daemon advertised, in ADVERTISEMENT ORDER - the READ half of
/// [`trade_venue_feature`]. It reads ONE prefix, deliberately, like its two siblings.
pub fn advertised_trade_venues(features: &[String]) -> Vec<String> {
    values_after(features, FEATURE_TRADE_VENUE_PREFIX)
}

/// The prefix of the daemon's COMPACT-FORM entry - `trade_compact=<sha256>` - the sha256 of the program the
/// gatewayhub runs (`vike_hub_protocol::hash::sha256_hex_of_running_program`), advertised with the trade strings when
/// the daemon could hash itself. A client running THAT program (the same bytes, so the same layouts) says so in its
/// `vike_hub_protocol::handshake::HandshakeFrame::Reads` ([`trade_compact_word`]), and its lease then writes and reads
/// the six hot frames in the compact form (`proto::compact`'s module doc); any other pair, a client that states no
/// build and every other reader of the wire speak named msgpack, byte for byte as before. Decision 0107's
/// amendment of 2026-11-27.
pub const FEATURE_TRADE_COMPACT_PREFIX: &str = "trade_compact=";

/// Build the `trade_compact=<build>` entry: what a daemon advertises and a client of the same build says it reads.
pub fn trade_compact_feature(build: &str) -> String {
    format!("{FEATURE_TRADE_COMPACT_PREFIX}{build}")
}

/// The `trade_compact=<build>` word a client running `build` and a daemon that advertised `features` AGREE on:
/// `Some` exactly when the daemon advertised that very build. The one decision both ends of a lease make once,
/// at the handshake: the client says the word ([`HandshakeFrame::Reads`](vike_hub_protocol::handshake::HandshakeFrame))
/// and writes compact, the daemon (comparing the word with its own) writes compact back. `None` for a client that
/// states no build, a daemon that states none, or two different programs: named msgpack.
pub fn trade_compact_word(features: &[String], build: Option<&str>) -> Option<String> {
    let word = trade_compact_feature(build.filter(|b| !b.is_empty())?);
    features.contains(&word).then_some(word)
}

/// Every fixed capability string of the TRADE class, in the order a daemon that serves it appends them
/// to its data vocabulary ([`KNOWN_FEATURES`]); the `trade_venue=` entries are built by
/// [`trade_venue_feature`]. `every_fixed_feature_is_known` (in `proto_tests.rs`) holds the two lists
/// complete against this file.
pub const KNOWN_TRADE_FEATURES: [&str; 21] = [
    FEATURE_GATEWAY_TRADE,
    FEATURE_GATEWAY_TRADE_CURSOR,
    FEATURE_GATEWAY_TRADE_RESOLVE,
    FEATURE_GATEWAY_TRADE_WIRE_IDS,
    FEATURE_GATEWAY_LEASE,
    FEATURE_GATEWAY_ARMING,
    FEATURE_GATEWAY_ADAPTER,
    FEATURE_GATEWAY_PREFLIGHT,
    FEATURE_GATEWAY_TRADE_CONTRACT_VALUE,
    FEATURE_GATEWAY_TRADE_SYMBOL_PROPERTIES,
    FEATURE_GATEWAY_TRADE_VENUE_READ,
    FEATURE_GATEWAY_TRADE_VENUE_POSITIONS,
    FEATURE_GATEWAY_TRADE_RECONCILE_READ,
    FEATURE_GATEWAY_TRADE_MODIFY_TRIGGER,
    FEATURE_GATEWAY_TRADE_ORDER_ATTRIBUTES,
    FEATURE_GATEWAY_CREDENTIALS_CHANGED,
    FEATURE_GATEWAY_TRADE_RECONNECT,
    FEATURE_GATEWAY_TRADE_ORDER_KEYS,
    FEATURE_GATEWAY_CREDENTIAL_WRITE,
    FEATURE_GATEWAY_REGISTER_INVITE,
    FEATURE_GATEWAY_GRID_CHANGES,
];
