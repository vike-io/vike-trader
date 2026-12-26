//! Decision 0314: a price feed the start held back JOINS the running node, and no restart is ordered for it. Driven
//! through the REAL [`live_runtime_with`] over a datahub that is away at the start and answers later; the control is
//! `feed_outage.rs`, where a start that cannot follow the rows keeps the late arm's restart.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

use vike_gatewayhub_client::client::GatewayLink;

use crate::feeds::{DatahubProbe, StrategyLanesLive};
use crate::late_arm::LateArmPlan;

/// A constructor whose datahub is away until `down` is cleared, whose every `client()` dial opens (counted in
/// `dials`), and which can be kept past the start (`shared`, as the production one).
#[derive(Clone)]
struct ComesBack {
    down: Arc<Mutex<Option<String>>>,
    dials: Arc<AtomicUsize>,
}

impl StrategyLaneFactories for ComesBack {
    crate::testutil::scripted_strategy!();

    fn client(
        &self,
        _venue: &str,
        _network: Option<&str>,
        _sink: Arc<dyn DataClientSink>,
    ) -> Result<Box<dyn DataClient + Send>, String> {
        self.dials.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Opens))
    }

    fn datahub_probe(&self, _venues: &[String]) -> Option<DatahubProbe> {
        let down = self.down.lock().expect("down").clone();
        Some(DatahubProbe::new(move || down.clone().map(Into::into)))
    }

    fn shared(&self) -> Option<Arc<dyn StrategyLaneFactories + Send + Sync>> {
        Some(Arc::new(self.clone()))
    }
}

/// A feed whose every subscription opens.
struct Opens;

impl DataClient for Opens {
    crate::testutil::lanes_answer!(
        self => Ok(DataClientSubscriptionId(1));
        bars, quotes, trades, book
    );
    fn unsubscribe(&mut self, _id: DataClientSubscriptionId) {}
    fn shutdown(&mut self) {}
}

/// The in-process backend of a node whose account watcher FOLLOWS the rows (as `VenueBackendFactoryGateway`'s does):
/// no account waits for the gatewayhub, and a cause reaches the banner as a notice.
struct FollowingCtor;

fn link() -> GatewayLink {
    GatewayLink::new("127.0.0.1:1", vike_hub_protocol::auth::HubKeys::new(Vec::new(), Vec::new()))
}

impl VenueBackendFactory for FollowingCtor {
    fn backend(
        &self,
        policy: &vike_tradehub_core::AdapterPolicy,
        data_only: &HashSet<String>,
    ) -> Arc<dyn vike_tradehub_core::VenueBackend> {
        VenueBackendFactory::backend(&LocalCtor, policy, data_only)
    }

    fn late_arm(
        &self,
        _not_running: &[vike_tradehub_core::ArmingNotRunning],
        datahub: Option<DatahubProbe>,
    ) -> Option<LateArmPlan> {
        LateArmPlan::of(link(), Vec::new(), datahub)
    }

    fn notice_plan(&self, why: crate::feeds::FeedsDown) -> Option<LateArmPlan> {
        Some(LateArmPlan::notice(link(), why))
    }

    fn follows_rows(&self) -> bool {
        true
    }
}

fn deribit_feeds(feeds: &[StrategyLanesLive]) -> usize {
    feeds.iter().filter(|f| matches!(f, StrategyLanesLive::Deribit(_))).count()
}

/// **A datahub that is away at the start costs a restart no more: the held feed joins the running node when it
/// answers.** The start survives as before (no feed, nothing dialled, the banner says why), but the late arm waits
/// for NOTHING (no probe, so no restart can be ordered) and the late feeds hold the venue instead. Once the datahub
/// answers, one look wires the mounted venue's feed into the teardown's list, and a second look does not wire it
/// twice.
#[test]
fn a_feed_held_back_at_the_start_joins_the_running_node_and_no_restart_is_ordered() {
    let make = ComesBack {
        down: Arc::new(Mutex::new(Some(
            "datahub 127.0.0.1:1: strategy lane: connection refused".to_string(),
        ))),
        dials: Arc::default(),
    };
    let lock_dir = tempfile::tempdir().expect("a throwaway state dir");
    let (handle, mut teardown, _live, late_arm, _nr) = super::seam_live_runtime_over(
        vec![super::buy_hold_mount("deribit", false)],
        None,
        &super::SeamPolicy::armed(&[("deribit", vike_model::AccountTier::Paper)]),
        lock_dir.path(),
        &make,
        &FollowingCtor,
    )
    .expect("an away datahub is not a refused start");
    assert!(teardown.feeds.is_empty(), "no feed is wired while the datahub is away");
    assert_eq!(make.dials.load(Ordering::SeqCst), 0, "nothing dialled: the probe found it");
    let plan = late_arm.expect("the banner still says there are no prices");
    assert!(
        plan.datahub.is_none() && plan.waiting.is_empty() && !plan.gateway,
        "the feeds join late, so the late arm waits for nothing and orders no restart: {plan:?}"
    );
    assert!(plan.feeds_why.is_some(), "the cause travels to the banner");
    let mut late = teardown.late_feeds.take().expect("the held feed waits in the late feeds");
    assert!(!late.is_idle());

    *make.down.lock().expect("down") = None;
    late.service(&handle, &mut teardown.feeds);
    assert_eq!(
        deribit_feeds(&teardown.feeds),
        1,
        "the mounted venue's feed joined the running node"
    );
    assert!(make.dials.load(Ordering::SeqCst) > 0, "it was dialled once the datahub answered");
    late.service(&handle, &mut teardown.feeds);
    assert_eq!(deribit_feeds(&teardown.feeds), 1, "a joined feed is not wired twice");
    super::tear_down(handle, teardown);
}
