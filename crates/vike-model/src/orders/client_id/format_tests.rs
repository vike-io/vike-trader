//! `format`'s unit suites: the mint and its worked examples (`mint`), the leg roles, groups, parser edges,
//! plan refusals, codes and words (`labels`), and whose id is ours (`session_space`), over the generator
//! and label builders here. The children live in `format/tests/` and are declared by `#[path]` because `format.rs`
//! is a hot file that stays byte-identical (`crates/vike-model/CLAUDE.md`'s "A hot file stays whole").

use super::*;

#[path = "format/tests/labels.rs"]
#[cfg(test)]
mod labels;
#[path = "format/tests/mint.rs"]
#[cfg(test)]
mod mint;
#[path = "format/tests/session_space.rs"]
#[cfg(test)]
mod session_space;

fn strat(code: &str) -> OrderClientIdStrategyCode {
    OrderClientIdStrategyCode::parse(code).unwrap()
}

/// A v2 generator whose next id's `U` (at width 12) is `u`: the session base is `u` at seq 0.
fn at(tag: &str, u: &str) -> OrderClientIdGenerator {
    let g = OrderClientIdGenerator::resume(format!("{tag}W{u}"), 0);
    assert!(g.is_v2(), "{tag}W{u}");
    g
}

fn compact(u_width: u8, max_gen: u8) -> OrderClientIdShape {
    OrderClientIdShape { account: false, u_width, max_gen, tag: true }
}

fn order(
    src: OrderClientIdSource,
    code: &str,
    intent: OrderClientIdIntent,
    role: Option<OrderClientIdLegRole>,
    generation: u8,
) -> OrderClientIdLabels {
    OrderClientIdLabels { src, strat: strat(code), intent, role, generation }
}
