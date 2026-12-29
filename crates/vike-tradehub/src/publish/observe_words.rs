//! The NUMBERED observe form's node half beside the subscription writer (decision 0323,
//! `vike_tradehub_client::observe_names`): this process's ONE table of word numbers, which every subscription's writer
//! numbers through (`vike_tradehub_client::observe_names::ObserveWords`). The process's identity is the client crate's
//! (`vike_tradehub_client::observe_names::process`); the one-shot replies number their own words
//! (`Response::SnapshotFrame`'s and `Response::StrategyStatus`'s codecs).

use std::sync::{Arc, LazyLock};

use vike_tradehub_client::observe_names::ObserveWords;

/// This process's word numbers: a word keeps its number for the process's life, whichever subscription named it first.
pub(crate) fn words() -> Arc<ObserveWords> {
    static WORDS: LazyLock<Arc<ObserveWords>> = LazyLock::new(Arc::default);
    Arc::clone(&WORDS)
}
