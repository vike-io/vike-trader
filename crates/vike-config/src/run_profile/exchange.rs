//! The run part's `[exchange]` table: which of `vike_model::ProfileExchange`'s keys a daemon may state
//! (`vike_model::PAPER_EXCHANGE_KEYS`, the ONE table, which sits in `vike-model` beside the type), their scalar
//! shapes ([`exchange_key_kind`], asked of the real parser), and the refusal of every other key ([`exchange_refusal`],
//! which [`super::ProfileRun::validate`] runs).
//!
//! The table is the backtest profile's own type (decision 0327), so a key means one thing in a backtest and on a
//! paper book. A daemon's books are the PAPER book (`vike_paper::ExecutionClientPaper`), which applies some of the
//! keys a simulator applies; a key it does not apply is refused BY NAME at the load and at the write (`vike-trader
//! config profile create run` offers no flag for it), never accepted and ignored.

use vike_model::{PAPER_EXCHANGE_KEYS, ProfileExchange};

use crate::RiskKeyKind;

/// **The scalar shape of the `[exchange]` key at `path`** (a dotted path under `[exchange]`, `in_bar.path_walk`),
/// asked of the real parser as `crate::risk_key_kind` asks `[risk]`: `true` (only a `bool` takes it), then `1.5`
/// (only an `f64`), then `1` (an integer), then a word (only a string). The shapes of a `[risk]` key and a word, so
/// the same type. `None` for a path that names no scalar of the table.
#[must_use]
pub fn exchange_key_kind(path: &str) -> Option<RiskKeyKind> {
    let takes = |v: toml::Value| {
        let one = path.rsplit('.').fold(v, |inner, key| {
            let mut t = toml::Table::new();
            t.insert(key.to_string(), inner);
            toml::Value::Table(t)
        });
        one.try_into::<ProfileExchange>().is_ok()
    };
    if takes(toml::Value::Boolean(true)) {
        Some(RiskKeyKind::Boolean)
    } else if takes(toml::Value::Float(1.5)) {
        Some(RiskKeyKind::Float)
    } else if takes(toml::Value::Integer(1)) {
        Some(RiskKeyKind::Integer)
    } else if takes(toml::Value::String("x".to_string())) {
        Some(RiskKeyKind::Text)
    } else {
        None
    }
}

/// **The refusal of a run part's `[exchange]`**, or `None` when the paper book honours all it states: the first
/// stated key not in [`PAPER_EXCHANGE_KEYS`] (`vike_model::ProfileExchange::stated_keys`), named, then a value
/// outside its range (`volume_limit` in (0, 1], the backtest's range; a latency below 0; a seed depth below 0 or
/// without a queue model, which it would seed nothing for), then a word its one grammar refuses (`fill_model`,
/// `queue_model`: `vike_model::ProfileExchange::book_walk`, `queue_model_word`, the backtest's own).
#[must_use]
pub(super) fn exchange_refusal(exchange: &ProfileExchange) -> Option<String> {
    if let Some(key) = exchange.stated_keys().into_iter().find(|k| !PAPER_EXCHANGE_KEYS.contains(k))
    {
        let file_says = if key == "in_bar.fill_at_close" {
            " A mount fills at its bar's close when its STRATEGY FILE says so (`[strategy] fill = \"close\"`)."
        } else {
            ""
        };
        return Some(format!(
            "`exchange.{key}`: the paper book does not do `{key}` yet, so a daemon's run part may not state it \
             (it takes {}).{file_says} Re-run `vike-trader config profile create run <name> …` without it (that verb \
             REPLACES the run part stored under a name); a backtest profile's [exchange] still takes it",
            PAPER_EXCHANGE_KEYS.iter().map(|k| format!("`{k}`")).collect::<Vec<_>>().join(", ")
        ));
    }
    if let Some(v) = exchange.volume_limit
        && !(v.is_finite() && v > 0.0 && v <= 1.0)
    {
        return Some(format!(
            "`exchange.volume_limit` must be a share of a bar's traded volume above 0 and at most 1 (got {v}): 1 is \
             all of it, 0.1 a tenth; omit the key for no cap"
        ));
    }
    for (key, ms) in [
        ("order_latency_ms", exchange.order_latency_ms),
        ("fill_latency_ms", exchange.fill_latency_ms),
    ] {
        if ms < 0 {
            return Some(format!(
                "`exchange.{key}` must be 0 or more milliseconds (got {ms}); 0 is no latency"
            ));
        }
    }
    if let Some(depth) = exchange.queue_seed_depth {
        if !(depth.is_finite() && depth >= 0.0) {
            return Some(format!(
                "`exchange.queue_seed_depth` must be a size of 0 or more (got {depth})"
            ));
        }
        if exchange.queue_model.is_none() {
            return Some(
                "`exchange.queue_seed_depth` seeds the queue of `exchange.queue_model`, which this run part does \
                 not state: state the model, or drop the depth"
                    .to_string(),
            );
        }
    }
    let word = |refused: vike_model::ProfileExchangeWordError| match refused {
        vike_model::ProfileExchangeWordError::QueueUnknown { other } => format!(
            "`exchange.queue_model = \"{other}\"` is no queue model: \"risk_averse\", \"prob_power\", \
             \"prob_power:N\" or \"prob_log\""
        ),
        vike_model::ProfileExchangeWordError::QueuePowerNotANumber { tail } => {
            format!(
                "`exchange.queue_model = \"prob_power:{tail}\"`: the exponent after `:` is no number"
            )
        }
        vike_model::ProfileExchangeWordError::QueueRiskAverseRespelled { old } => {
            format!("`exchange.queue_model = \"{old}\"` is spelled \"risk_averse\" now")
        }
    };
    let fill_model = |other: String| {
        format!("`exchange.fill_model = \"{other}\"` is no fill model: the one word is \"l2book\"")
    };
    exchange
        .book_walk()
        .err()
        .map(fill_model)
        .or_else(|| exchange.queue_model_word().err().map(word))
}

#[path = "exchange_tests.rs"]
#[cfg(test)]
mod exchange_tests;
