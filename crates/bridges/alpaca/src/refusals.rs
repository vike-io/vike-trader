//! alpaca's refusals, declared once (`vike_errors::error_enum!`, decision 0301): each has its id and its ONE text,
//! and code and tests decide on the variant, never on the words. Every id is published in the workspace's
//! `refusals.json` (`crates/vike-backend/tests/refusal_catalog.rs`).
//!
//! A refusal leaves this crate as its text where the shared seam carries a `String` (the symbol facts' `Option<String>`
//! answers, `vike_catalog::CatalogError`, the data-client spec, `venue_read`, the reconcile client, the startup credential
//! probe, the shared pump's open outcome and close reason): its `Display`, byte for byte the words it had before it was
//! typed. The words of the kept list (`vike_catalog`) are its own: they are not here. An order's refusal, cancel refusal
//! or refused order end is [`RefusalAlpacaOrder`]: the record's `error` is its `checked_error()` (decision 0319).

use vike_bridge_core::transport::http_error::VenueApiHttpError;

use crate::reconcile::{FILL_PAGE_CAP, FILL_PAGE_SIZE, ORDER_PAGE_CAP, ORDER_PAGE_LIMIT};

vike_errors::error_enum! {
    /// Why a USER name has no alpaca spelling (decision 0290, `crate::names::wire_of`): nothing is sent, read or dialled
    /// for it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalAlpacaName with ids RefusalAlpacaNameId {
        /// No list is kept, no kept row answers the name, or two do; `why` is the kept list's words. The fix it names
        /// (the operator's row of a share or a coin) is written out, so the refusal renders back to its words.
        NotKept { why: String } => "alpaca.name.not_kept":
            "alpaca: {why}; alpaca publishes no instrument list, so its kept list is the operator's rows: add a share \
             with `vike-trader data instruments add --venue alpaca AAPL --asset-class equity --quote USD --tick 0.01 \
             --point-scale 100`, a coin the same way under the venue's pair and `--asset-class crypto_spot` \
             (`BTC/USD`)",
        /// The kept row states no user name; `why` is the catalog's words (`vike_catalog::names_of_row`).
        RowUnnamed { why: String } => "alpaca.name.row_unnamed": "{why}",
    }
}

vike_errors::error_enum! {
    /// Why a symbol the gatewayhub asks this venue's facts of is not admitted
    /// (`crate::symbol_properties::SymbolPropertiesListSpecAlpaca`, decision 0173).
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalAlpacaProperties with ids RefusalAlpacaPropertiesId {
        /// The venue has no tradable asset of that name.
        UnknownAsset { symbol: String } => "alpaca.properties.unknown_asset":
            "alpaca: unknown asset {symbol}: the venue has no tradable US equity or crypto pair of that name",
        /// A price grid that is not whole cents: the adapter writes a price to the cent only.
        NotWholeCents { symbol: String, tick: f64 } => "alpaca.properties.not_whole_cents":
            "alpaca: {symbol} has a price increment of {tick}, and this adapter writes a price to the cent only, so \
             an instrument whose price grid is not whole cents is not admitted",
    }
}

vike_errors::error_enum! {
    /// Why the credentialed asset read (`crate::catalog::CatalogProviderAlpaca`) answers no rows, carried as
    /// `vike_catalog::CatalogError`'s text.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalAlpacaCatalog with ids RefusalAlpacaCatalogId {
        /// The account holds no complete trio: the fields are named, never a value.
        NoCredentials => "alpaca.catalog.no_credentials":
            "alpaca: this account holds no complete sandbox credentials (CLIENT_ID, CLIENT_SECRET and ACCOUNT_ID)",
        /// The asset read failed; `path` is the read's, `why` the transport's words.
        Unread { path: String, why: String } => "alpaca.catalog.unread": "alpaca {path}: {why}",
    }
}

vike_errors::error_enum! {
    /// Why the market-data feed refuses a subscription on the caller's thread, nothing dialled
    /// (`crate::feed::client::DataClientSpecAlpaca`, the engine's venue half).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalAlpacaFeed with ids RefusalAlpacaFeedId {
        /// A bars interval other than one minute: the socket serves fixed 1-minute bars.
        BarsOnlyOneMinute => "alpaca.feed.bars_only_one_minute": "alpaca market-data WS serves 1m bars only",
        /// A lane alpaca streams nothing for (book, depth, mark); `lane` is its word.
        NoLane { lane: String } => "alpaca.feed.no_lane": "alpaca serves no {lane} lane",
        /// The kept row's class has no stream here.
        ClassNotStreamed => "alpaca.feed.class_not_streamed": "alpaca streams no market data for this asset class",
        /// The socket was silent past the pump row's idle bound, so its reader ended it.
        SilentStall { secs: u64 } => "alpaca.feed.silent_stall": "no frames within {secs}s (silent stall)",
    }
}

vike_errors::error_enum! {
    /// Why the exec event lane's SSE open did not stream (`crate::execution::user_data`'s `open_trade_events`): the
    /// shared pump's refusal or transport failure, which it waits out and reopens.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalAlpacaStream with ids RefusalAlpacaStreamId {
        /// A 401: the token was refreshed, and the next open uses it.
        TokenRefreshed => "alpaca.stream.token_refreshed": "401, the token was refreshed",
        /// A 3xx, 4xx or 5xx answer.
        NonSuccess { status: u16 } => "alpaca.stream.non_success": "non-2xx response {status}",
        /// The dial failed; `why` is ureq's words, which name the host and the cause, never a header.
        ConnectFailed { why: String } => "alpaca.stream.connect_failed": "connect failed: {why}",
    }
}

vike_errors::error_enum! {
    /// Why the startup credential probe failed (`crate::adapter`'s `credential_probe`): the words an operator reads in
    /// the account's start log.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalAlpacaStart with ids RefusalAlpacaStartId {
        /// The balance read failed; `why` is its words, and both hosts are named because either can be the one that
        /// is unreachable.
        ProbeFailed { why: String, authx: String, broker: String } => "alpaca.start.probe_failed":
            "{why} (OAuth2 token mint host {authx}, balance read host {broker}; credentials: the account's \
             CLIENT_ID/CLIENT_SECRET/ACCOUNT_ID)",
    }
}

vike_errors::error_enum! {
    /// Why an operator's read of the account was not made (`crate::adapter`'s `venue_read`,
    /// `crate::reconcile::venue_read`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalAlpacaVenueRead with ids RefusalAlpacaVenueReadId {
        /// A sandbox host row was refused; `why` is the refusal's words.
        HostRefused { why: String } => "alpaca.venue_read.host_refused": "alpaca: {why}; nothing was asked",
        /// A `live` account: this bridge reaches only the sandbox.
        LiveTier => "alpaca.venue_read.live_tier":
            "this bridge reaches only Alpaca's sandbox, so an account on the live tier has no host to read; nothing \
             was asked",
        /// The account holds no complete trio.
        NoTrio => "alpaca.venue_read.no_trio":
            "the account holds no alpaca CLIENT_ID, CLIENT_SECRET and ACCOUNT_ID trio; nothing was asked",
        /// The open-orders read failed; `why` is the transport's words.
        OrdersUnread { why: String } => "alpaca.venue_read.orders_unread":
            "alpaca: the open orders could not be read: {why}",
        /// The answer is not a JSON list.
        NotAList => "alpaca.venue_read.not_a_list": "alpaca's orders answer is not a list",
    }
}

vike_errors::error_enum! {
    /// Why a reconcile pass's paged read reports nothing (`crate::reconcile`'s `read_order_pages`, `read_fill_pages`):
    /// never a short list read as complete.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalAlpacaReconcile with ids RefusalAlpacaReconcileId {
        /// A page fetch failed; `why` is the fetch's words, unchanged.
        PageUnread { why: String } => "alpaca.reconcile.page_unread": "{why}",
        /// A page that is no row list; `why` is the shared reader's words (`vike_bridge_core::json::parse_rows`).
        PageNotRows { why: String } => "alpaca.reconcile.page_not_rows": "{why}",
        /// A full order page whose last row has no `submitted_at`: the read cannot page on.
        OrderPageNoCursor => "alpaca.reconcile.order_page_no_cursor":
            "alpaca order read: a full page's last row has no `submitted_at`, so the read cannot page on",
        /// Still a full order page after the page cap.
        OrderPagesCapped => "alpaca.reconcile.order_pages_capped":
            "alpaca order read: still a full page after {ORDER_PAGE_CAP} pages of {ORDER_PAGE_LIMIT} (the page \
             cap); refusing to report a short list",
        /// A full fill page whose last activity has no `id`: the read cannot page on.
        FillPageNoCursor => "alpaca.reconcile.fill_page_no_cursor":
            "alpaca fill read: a full page's last activity has no `id`, so the read cannot page on",
        /// Still a full fill page after the page cap.
        FillPagesCapped => "alpaca.reconcile.fill_pages_capped":
            "alpaca fill read: still a full page after {FILL_PAGE_CAP} pages of {FILL_PAGE_SIZE} (the page cap); \
             refusing to report a short list",
    }
}

vike_errors::error_enum! {
    /// Why an order, its cancel or the order itself ended refused (`crate::execution`): each record's `error` is the
    /// variant's `checked_error()` (decision 0319). Alpaca's own words travel
    /// as `vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said` where no variant here names them.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalAlpacaOrder with ids RefusalAlpacaOrderId {
        /// A call that failed as the shared transport words it (`VenueApiHttpError`'s `Display` under
        /// `crate::transport::ALPACA_HTTP`, [`RefusalAlpacaOrder::http`]): `status` the HTTP status and `words` the
        /// venue's own: Alpaca's refusal of the order POST or the cancel DELETE. A call that never reached Alpaca is
        /// [`RefusalAlpacaOrder::HttpNotSent`].
        Http { status: u16, words: String } => "alpaca.order.http": "alpaca HTTP {status}: {words}",
        /// [`RefusalAlpacaOrder::Http`]'s words for a call whose order NEVER reached Alpaca: the POST or the DELETE
        /// never sent (status `0`, [`RefusalAlpacaOrder::http`]), or the token mint before the POST failed, whatever
        /// its status (`crate::execution`'s `submit_as`, [`RefusalAlpacaOrder::http_not_sent`]).
        HttpNotSent { status: u16, words: String } => outcome NotSent, "alpaca.order.http_not_sent":
            "alpaca HTTP {status}: {words}",
        /// An order whose USER name has no alpaca spelling (`crate::names::wire_of`'s refusal, `why`): nothing was sent.
        NameNotSent { why: RefusalAlpacaName } => outcome NotSent, "alpaca.order.name_not_sent":
            "{why}; nothing was sent",
        /// The trade event `rejected`: Alpaca refused an order it had TAKEN, so the order ends cancelled in these words.
        RefusedAfterTaking => "alpaca.order.refused_after_taking":
            "rejected: Alpaca refused the order after taking it; no further updates will occur",
        /// The trade event `order_cancel_rejected`: Alpaca refused a cancel its DELETE had taken; the order lives on.
        CancelRefused => "alpaca.order.cancel_refused":
            "order_cancel_rejected: Alpaca refused the cancel (the order is already filled or closed, or a replace of \
             it is pending)",
        /// A cancel whose order lookup Alpaca answered `404`: it holds no order under `order_client_id`, nothing was
        /// deleted. `status` and `words` are the lookup's error as [`RefusalAlpacaOrder::Http`] writes it.
        CancelUnknownOrder { order_client_id: String, status: u16, words: String } =>
            "alpaca.order.cancel_unknown_order": "unknown order {order_client_id}: alpaca HTTP {status}: {words}",
        /// A cancel whose order lookup failed otherwise: nothing was sent. `status` and `words` as in
        /// [`RefusalAlpacaOrder::CancelUnknownOrder`].
        CancelLookupFailed { status: u16, words: String } => outcome NotSent, "alpaca.order.cancel_lookup_failed":
            "cancel not sent: the order lookup failed: alpaca HTTP {status}: {words}",
        /// A cancel whose order lookup answered no order id: nothing was sent.
        CancelLookupNoOrder { order_client_id: String } => outcome NotSent, "alpaca.order.cancel_lookup_no_order":
            "cancel not sent: the order lookup named no order for {order_client_id}",
    }
}

impl RefusalAlpacaOrder {
    /// `e` as the refusal its record's catalog id names (`VenueApiHttpError::to_venue_error`): never sent (status `0`)
    /// [`RefusalAlpacaOrder::HttpNotSent`], else [`RefusalAlpacaOrder::Http`]; the words `e`'s `Display` writes, byte
    /// for byte.
    #[must_use]
    pub fn http(e: &VenueApiHttpError) -> Self {
        if e.status == 0 {
            return Self::http_not_sent(e);
        }
        Self::Http { status: e.status, words: e.message.clone() }
    }

    /// `e` as [`RefusalAlpacaOrder::HttpNotSent`] whatever its status: a call made before the order's own.
    #[must_use]
    pub fn http_not_sent(e: &VenueApiHttpError) -> Self {
        Self::HttpNotSent { status: e.status, words: e.message.clone() }
    }
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;
