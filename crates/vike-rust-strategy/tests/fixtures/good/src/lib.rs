//! A well-formed fixture "strategy file" for `crates/vike-rust-strategy/tests/load_refusals.rs`'s
//! `a_well_formed_strategy_file_loads_successfully` — every export correct, proving `loader::load`'s
//! happy path actually succeeds rather than every test in that file being a vacuously-true
//! refusal.
//!
//! ⚠ Deliberately depends on nothing but `std`/`core` — see `../../../build.rs`'s module doc for
//! why a fixture must never take a path dependency back on `vike-rust-strategy`. Its `on_bar`'s
//! `broker`/`bar` parameters use GENERIC pointer types rather than the real `BrokerRef`/`Bar`: a
//! `#[repr(C)]` struct's ABI depends only on its fields' sizes/alignments, not their pointee
//! types, so two pointer-sized fields are two pointer-sized fields either way, and this fixture
//! never dereferences either parameter — the exact pointee type is immaterial to the calling
//! convention `loader.rs`'s `dlsym` + transmute crosses.

use std::ffi::{c_char, c_int, c_void};

// The compatibility record (`ABI_VERSION` 15) the outer test encoded, as `build.rs` wrote it.
include!(concat!(env!("OUT_DIR"), "/identity.rs"));

#[no_mangle]
pub extern "C" fn vike_strategy_abi_version() -> u32 {
    env!("VIKE_TEST_ABI_VERSION").parse().expect("VIKE_TEST_ABI_VERSION must be a valid u32")
}

#[no_mangle]
pub extern "C" fn vike_strategy_fingerprint() -> *const c_char {
    static FP: std::sync::OnceLock<std::ffi::CString> = std::sync::OnceLock::new();
    FP.get_or_init(|| {
        std::ffi::CString::new(env!("VIKE_TEST_FINGERPRINT")).expect("no interior NUL")
    })
    .as_ptr()
}

/// `vike_rust_strategy::abi::layout` as the outer test baked it in (`ABI_VERSION` 14).
#[no_mangle]
pub extern "C" fn vike_strategy_layout() -> u64 {
    env!("VIKE_TEST_LAYOUT").parse().expect("VIKE_TEST_LAYOUT must be a valid u64")
}

#[no_mangle]
pub extern "C" fn vike_strategy_create(
    _params_ptr: *const u8,
    _params_len: usize,
    _facts_ptr: *const u8,
    _facts_len: usize,
) -> *mut c_void {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn vike_strategy_destroy(_handle: *mut c_void) {}

#[no_mangle]
pub extern "C" fn vike_strategy_warmup(_handle: *mut c_void) -> usize {
    0
}

/// Layout-identical to `vike_rust_strategy::abi::BrokerRef` (two pointer-sized fields, same
/// order, `#[repr(C)]`) without importing it — see this file's own module doc.
#[repr(C)]
pub struct FakeBrokerRef {
    pub ctx: *mut c_void,
    pub vtable: *const c_void,
}

#[no_mangle]
pub extern "C" fn vike_strategy_on_bar(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _bar: *const c_void,
) -> c_int {
    0 // vike_rust_strategy::abi::StrategyFileStatusAbi::Ok's discriminant
}

// ---- the thirteen ABI_VERSION 3 dispatch exports ---------------------------------------------
//
// `loader::load` resolves EVERY dispatch symbol (`RTLD_NOW` + a `bind!` per name) and refuses a
// strategy file missing one, so a fixture that wants to be LOADED has to export all of them. Each is
// inert: this fixture is a witness for the loader, not for dispatch, and it dereferences no
// payload — see this file's module doc for why the pointer types may be generic.

#[no_mangle]
pub extern "C" fn vike_strategy_on_start(_handle: *mut c_void, _broker: FakeBrokerRef) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn vike_strategy_on_stop(_handle: *mut c_void, _broker: FakeBrokerRef) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn vike_strategy_on_tick_quote(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _quote: *const c_void,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn vike_strategy_on_tick_trade(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _trade: *const c_void,
) -> c_int {
    0
}

/// `BookRef` is two pointer-sized fields, exactly like `BrokerRef` — see the module doc.
#[no_mangle]
pub extern "C" fn vike_strategy_on_l2_book(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _book: FakeBrokerRef,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn vike_strategy_on_fill(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _fill: *const c_void,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn vike_strategy_on_feed_status(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _status: u32,
) -> c_int {
    0
}

// `ABI_VERSION` 16: the trading status, answered and ignored.
#[no_mangle]
pub extern "C" fn vike_strategy_on_trading_status(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _status: *const c_void,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn vike_strategy_on_tick_mark(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _mark: *const c_void,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn vike_strategy_on_tick_quote_reference(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _venue: u8,
    _quote: *const c_void,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn vike_strategy_on_flow_toxicity(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _flow: *const c_void,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn vike_strategy_on_order_event(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _event: *const c_void,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn vike_strategy_on_strategy_params(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _params_ptr: *const u8,
    _params_len: usize,
) -> c_int {
    0
}

// ---- the ABI_VERSION 6 export ----------------------------------------------------------------

/// Layout-identical to `vike_rust_strategy::abi::OptionAbi<StrAbi>` (a `(ptr, len)` pair, then the
/// `present` flag, `#[repr(C)]`) without importing it — see this file's module doc.
#[repr(C)]
pub struct FakeLentNames {
    pub ptr: *const u8,
    pub len: usize,
    pub present: bool,
}

/// `Strategy::inputs`: an empty JSON list, lent from a static.
#[no_mangle]
pub extern "C" fn vike_strategy_inputs(_handle: *mut c_void) -> FakeLentNames {
    FakeLentNames { ptr: b"[]".as_ptr(), len: 2, present: true }
}

// ---- the ABI_VERSION 8 exports ---------------------------------------------------------------

/// `Strategy::symbols`: an empty JSON list, lent from a static.
#[no_mangle]
pub extern "C" fn vike_strategy_symbols(_handle: *mut c_void) -> FakeLentNames {
    FakeLentNames { ptr: b"[]".as_ptr(), len: 2, present: true }
}

/// Layout-identical to `vike_rust_strategy::abi::OptionAbi<OptionAbi<StrAbi>>` (the lent answer,
/// then the outer `present` flag, `#[repr(C)]`) without importing it.
#[repr(C)]
pub struct FakeLentAnswer {
    pub answer: FakeLentNames,
    pub present: bool,
}

/// `Strategy::params`: answered, and `None`.
#[no_mangle]
pub extern "C" fn vike_strategy_params(_handle: *mut c_void) -> FakeLentAnswer {
    FakeLentAnswer {
        answer: FakeLentNames { ptr: std::ptr::null(), len: 0, present: false },
        present: true,
    }
}

/// `Strategy::commission_stated` (`ABI_VERSION` 13): answered, and `None`.
#[no_mangle]
pub extern "C" fn vike_strategy_commission_stated(_handle: *mut c_void) -> FakeLentAnswer {
    FakeLentAnswer {
        answer: FakeLentNames { ptr: std::ptr::null(), len: 0, present: false },
        present: true,
    }
}

/// `Strategy::stated_slippage` (`ABI_VERSION` 13): answered, and `None`.
#[no_mangle]
pub extern "C" fn vike_strategy_stated_slippage(_handle: *mut c_void) -> FakeLentAnswer {
    FakeLentAnswer {
        answer: FakeLentNames { ptr: std::ptr::null(), len: 0, present: false },
        present: true,
    }
}

/// `Strategy::save_state`: answered, and `None`.
#[no_mangle]
pub extern "C" fn vike_strategy_save_state(_handle: *mut c_void) -> FakeLentAnswer {
    FakeLentAnswer {
        answer: FakeLentNames { ptr: std::ptr::null(), len: 0, present: false },
        present: true,
    }
}

// ---- the ABI_VERSION 9 exports ---------------------------------------------------------------

/// The host's log slot: taken and ignored (this fixture logs nothing).
#[no_mangle]
pub extern "C" fn vike_strategy_set_log(_log: *const c_void, _max_level: u32) {}

/// The file's `refuse`: answered, and `None` (no refusal).
#[no_mangle]
pub extern "C" fn vike_strategy_refuse(
    _params_ptr: *const u8,
    _params_len: usize,
) -> FakeLentAnswer {
    FakeLentAnswer {
        answer: FakeLentNames { ptr: std::ptr::null(), len: 0, present: false },
        present: true,
    }
}

/// The file's `echo`: answered, and `None` (no echo export).
#[no_mangle]
pub extern "C" fn vike_strategy_echo(_handle: *mut c_void) -> FakeLentAnswer {
    FakeLentAnswer {
        answer: FakeLentNames { ptr: std::ptr::null(), len: 0, present: false },
        present: true,
    }
}

/// Layout-identical to `vike_rust_strategy::abi::LoadStateAbi` (`ABI_VERSION` 17: the status, then the
/// lent refusal, `#[repr(C)]`) without importing it.
#[repr(C)]
pub struct FakeLoadAnswer {
    pub status: c_int,
    pub refusal: FakeLentNames,
}

/// `Strategy::load_state`: `Ok`, and no refusal.
#[no_mangle]
pub extern "C" fn vike_strategy_load_state(
    _handle: *mut c_void,
    _state_ptr: *const u8,
    _state_len: usize,
) -> FakeLoadAnswer {
    let refusal = FakeLentNames { ptr: std::ptr::null(), len: 0, present: false };
    FakeLoadAnswer { status: 0, refusal }
}

// ---- the ABI_VERSION 17 exports --------------------------------------------------------------

/// Layout-identical to `vike_rust_strategy::abi::OptionAbi<bool>` (the value, then the `present` flag).
#[repr(C)]
pub struct FakeAnsweredBool {
    pub value: bool,
    pub present: bool,
}

/// `Strategy::hears_bar_steps`: answered, and `false`.
#[no_mangle]
pub extern "C" fn vike_strategy_hears_bar_steps(_handle: *mut c_void) -> FakeAnsweredBool {
    FakeAnsweredBool { value: false, present: true }
}

/// `Strategy::on_bar_step`: answered and ignored.
#[no_mangle]
pub extern "C" fn vike_strategy_on_bar_step(
    _handle: *mut c_void,
    _broker: FakeBrokerRef,
    _step: *const c_void,
) -> c_int {
    0
}

// ---- the ABI_VERSION 18 export -----------------------------------------------------------------

/// `Strategy::hears_order_events`: answered, and `true` (the trait's default).
#[no_mangle]
pub extern "C" fn vike_strategy_hears_order_events(_handle: *mut c_void) -> FakeAnsweredBool {
    FakeAnsweredBool { value: true, present: true }
}

// ---- the ABI_VERSION 23 export -----------------------------------------------------------------

/// Layout-identical to `vike_rust_strategy::abi::OptionAbi<u32>` (the value, then the `present` flag).
#[repr(C)]
pub struct FakeAnsweredU32 {
    pub value: u32,
    pub present: bool,
}

/// `Strategy::hears`: answered, and every kind (the trait's default).
#[no_mangle]
pub extern "C" fn vike_strategy_hears(_handle: *mut c_void) -> FakeAnsweredU32 {
    FakeAnsweredU32 { value: u32::MAX, present: true }
}
