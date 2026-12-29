use std::collections::BTreeSet;

use vike_core::LiveBroker;
use vike_model::Strategy;

use super::StrategyWarmupFloor;

/// A strategy whose own warmup is its number of bars, hearing nothing.
struct Own(usize);

impl<'a> Strategy<LiveBroker<'a>> for Own {
    fn warmup(&self) -> usize {
        self.0
    }
}

/// The warmup the core asks of a strategy of `own` bars mounted under a floor of `floor`.
fn warmup_under(own: usize, floor: Option<usize>) -> usize {
    StrategyWarmupFloor::floored(Box::new(Own(own)), floor).warmup()
}

/// **The floor raises a strategy's warmup and never lowers it**; no floor, or a floor of `0`, mounts the strategy
/// itself, so a run without the key calls nothing new.
#[test]
fn a_floor_raises_the_warmup_and_never_lowers_it() {
    assert_eq!(warmup_under(2, Some(5)), 5, "a floor above the strategy's own raises it");
    assert_eq!(warmup_under(5, Some(2)), 5, "a floor below the strategy's own never lowers it");
    for floor in [None, Some(0)] {
        let bare: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send> = Box::new(Own(3));
        let at = std::ptr::from_ref(&*bare).cast::<()>();
        let mounted = StrategyWarmupFloor::floored(bare, floor);
        let mounted_at = std::ptr::from_ref(&*mounted).cast::<()>();
        assert_eq!(mounted_at, at, "{floor:?}: the strategy itself");
    }
}

/// The names of the `fn`s of the block that opens at `header` in `src` and ends at the first `}` in column 0.
fn fns_in(src: &str, header: &str) -> BTreeSet<String> {
    let at = src.find(header).unwrap_or_else(|| panic!("`{header}` is not in its source"));
    let block = &src[at..];
    let block = &block[..block.find("\n}").expect("the block ends at a `}` in column 0")];
    let names: BTreeSet<String> = block
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("fn "))
        .filter_map(|l| l.split(['(', '<']).next())
        .map(str::to_string)
        .collect();
    assert!(names.len() > 5, "`{header}`: only {names:?} found, which cannot be the whole block");
    names
}

/// **The floor wrapper forwards every method of `vike_model::Strategy`**, both read from their sources: a method it
/// missed would fall to the trait's default on exactly the runs with `data.warmup` (a hook unheard, a `hears_*` or
/// `stated_*` answer changing what the core delivers), with no other signal. A text test because no compile fence can
/// make an impl override a trait's default method.
#[test]
fn the_floor_wrapper_forwards_every_strategy_method() {
    let read = |rel: &str| {
        let path = format!("{}/{rel}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
    };
    let declared =
        fns_in(&read("../vike-model/src/strategy/mod.rs"), "pub trait Strategy<B: OrderBroker>");
    let forwarded = fns_in(
        &read("src/run/core_route/warmup_floor.rs"),
        "impl<'a> Strategy<LiveBroker<'a>> for StrategyWarmupFloor",
    );
    assert_eq!(
        forwarded, declared,
        "`StrategyWarmupFloor` must forward every `vike_model::Strategy` method to its strategy"
    );
}
