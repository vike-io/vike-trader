//! **The SCOPE tripwire for `vike_venues::venue_modify`'s `BINANCE` row.**
//!
//! That row declares `ModifySemantics::InPlaceTotal` — the ONE value that can make the pre-trade gate
//! admit a modify the old arithmetic refused — and its evidence is the fapi Modify Order endpoint,
//! i.e. PERP. But `vike_venues::modify_semantics` is keyed on the bare string `"binance"` while
//! the exec client (`vike_binance::execution::spawn_with_recorder`) routes spot vs perp internally (`crates/bridges/binance/src/execution/mod.rs`'s
//! `split_symbol`, on the `.P` suffix), so the row answers for BOTH products.
//!
//! It is sound for exactly one reason, and that reason lives in this crate rather than in the
//! table: **binance SPOT modifies only an UNTOUCHED order.** `crates/bridges/binance/src/execution/rest/spot.rs`'s
//! `VenueRestBinanceSpot::modify_order` is `POST /api/v3/order/cancelReplace`, which is
//! `ModifySemantics::CancelReplace` — the ANTI-conservative direction for this row — but it is sent
//! with `cancelRestrictions=ONLY_NEW`, so the venue refuses the cancel half of any order that has
//! executed. The gate therefore never nets a `filled_qty` out of a spot modify that really rests a
//! FRESH order: a spot modify is only ever accepted with `filled_qty == 0`, and
//! `ModifySemantics::already_in_position(0.0)` is `0.0` under every convention.
//!
//! Dropping the restriction (or widening the spot modify to partly filled orders) without splitting
//! the row per product would leave the gate netting `filled_qty` out of a modify that rests a FRESH
//! order, admitting exposure it should refuse. Nothing else in the tree would notice: the two
//! products share one venue string, one `VenueCapabilities` row and one `ModifySemantics` row. So the
//! invariant is gated HERE, at the file that would have to change.

use vike_binance::execution::rest::perp::VenueRestBinancePerp;
use vike_binance::execution::rest::spot::VenueRestBinanceSpot;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::Signer;
use vike_bridge_core::transport::{RestTransport, VenueApiError};
use vike_model::Venue;
use vike_model::{OrderRequest, SymbolProperties};
use vike_venues::ModifySemantics;

use std::sync::Mutex;

use crate::time_in_force_gate::NullSigner;
use vike_order_sessions::test_support::table;

/// One recorded wire touch: `(method, path, params)`.
type Touch = (String, String, Vec<(String, String)>);

/// Records every wire touch and fails the call as never sent (code `0`: a code the venue's table does not map
/// would leave the write unknown and add a read-back), so a lane that DOES modify is observable without a
/// canned success body. The recorded touches are the evidence.
#[derive(Default)]
struct RecordWire {
    touched: Mutex<Vec<Touch>>,
}
impl RestTransport for RecordWire {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, String)],
        _signer: &dyn Signer,
    ) -> Result<serde_json::Value, VenueApiError> {
        self.touched.lock().unwrap().push((
            method.to_string(),
            path.to_string(),
            params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
        ));
        Err(VenueApiError { code: 0, msg: "offline".into(), http_status: None })
    }
    fn public(
        &self,
        _base: &str,
        path: &str,
        _params: &[(&str, String)],
    ) -> Result<serde_json::Value, VenueApiError> {
        self.touched.lock().unwrap().push(("GET".to_string(), path.to_string(), Vec::new()));
        Err(VenueApiError { code: 0, msg: "offline".into(), http_status: None })
    }
}

fn req() -> OrderRequest {
    vike_bridge_core::execution_drive::limit(
        vike_model::Venue::Binance,
        "c1",
        "BTCUSDT",
        1.0,
        50_000.0,
    )
}

fn spot(transport: RecordWire) -> VenueRestBinanceSpot<NullSigner, RecordWire> {
    VenueRestBinanceSpot {
        signer: NullSigner,
        transport,
        base_url: "https://unused.invalid".to_string(),
        symbol: "BTCUSDT".to_string(),
        properties: SymbolProperties::default(),
        base_asset: "BTC".to_string(),
        link_id: None,
        sessions: vike_order_sessions::test_support::table(),
    }
}

fn perp(transport: RecordWire) -> VenueRestBinancePerp<NullSigner, RecordWire> {
    VenueRestBinancePerp {
        signer: NullSigner,
        transport,
        base_url: "https://unused.invalid".to_string(),
        ty: vike_venues::venue_urls::UrlType::Live,
        margining: vike_model::Margining::Linear,
        algo_order_client_ids: Default::default(),
        symbol: "BTCUSDT".to_string(),
        properties: SymbolProperties::default(),
        leverage: 1.0,
        link_id: None,
        sessions: vike_order_sessions::test_support::table(),
    }
}

/// ⚠ **IF THIS FAILS, MOVE THE `BINANCE` ROW BEFORE SHIPPING THE CHANGE.** The declared
/// `ModifySemantics::InPlaceTotal` is a PERP fact; it answers for spot only while a spot modify is
/// restricted to an order that has not executed. The same call is made on both lanes with the same
/// transport: spot reaches `cancelReplace` with `cancelRestrictions=ONLY_NEW`, perp modifies in place.
///
/// The fix when spot starts modifying a partly filled order is NOT to relax this test: it is to give
/// the two products their own rows — an engine on spot must resolve `CancelReplace`, which nets
/// nothing, and one started on perp keeps `InPlaceTotal`.
#[test]
fn spot_modifies_only_untouched_orders_so_the_binance_modify_row_stays_sound() {
    // The row this test guards.
    assert_eq!(
        vike_venues::modify_semantics(Venue::Binance),
        ModifySemantics::InPlaceTotal,
        "the row under guard"
    );

    // SPOT: an atomic cancel-replace, restricted to an order with no executions.
    let s = spot(RecordWire::default());
    let events = VenueRest::modify_order(&s, &req(), &table(), Some(2.0), Some(51_000.0));
    assert!(!events.is_empty(), "a spot modify must answer — never a silent no-op");
    let touched = s.transport.touched.lock().unwrap().clone();
    assert_eq!(touched.len(), 1, "one request: {touched:?}");
    let (method, path, params) = &touched[0];
    assert_eq!((method.as_str(), path.as_str()), ("POST", "/api/v3/order/cancelReplace"));
    let get = |k: &str| params.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.as_str());
    assert_eq!(
        get("cancelRestrictions"),
        Some("ONLY_NEW"),
        "spot cancel-replace rests a FRESH order of the full quantity: it must be refused for an \
         order that has executed, or `vike_venues::venue_modify`'s InPlaceTotal row is \
         anti-conservative for spot until it is split per product"
    );

    // PERP: the override the row's evidence is about — it genuinely modifies in place.
    let p = perp(RecordWire::default());
    let _ = VenueRest::modify_order(&p, &req(), &table(), Some(2.0), Some(51_000.0));
    let touched: Vec<(String, String)> = p
        .transport
        .touched
        .lock()
        .unwrap()
        .iter()
        .map(|(m, p, _)| (m.clone(), p.clone()))
        .collect();
    assert_eq!(
        touched,
        vec![("PUT".to_string(), "/fapi/v1/order".to_string())],
        "perp modifies in place via PUT /fapi/v1/order — the evidence the binance row rests on"
    );
}
