//! **The market-data clients a bridge is built from.** [`bus`] is the client over a SHARED source, where one
//! connection or one process-wide source carries every symbol (`DataClientBus` over a venue's `DataClientBusSpec`),
//! and the one market-data engine every venue runs on (`bus::engine`, its session client `bus::client`, decision 0333).
//! [`context`] is one feed thread's context and [`event`] what one decoded frame says, the vocabulary every data client
//! shares.

pub mod bus;
pub mod context;
pub mod event;
