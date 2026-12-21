#![cfg(target_os = "linux")]

use anyhow::{Result, anyhow};
use mesh_netlab::{Kind, MOBILE_LINK, PairOpts, Path, Plan};
use patchbay::{LinkCondition, LinkDirection};

#[ctor::ctor(unsafe)]
fn init() {
    mesh_netlab::init();
}

fn mobile_link() -> LinkCondition {
    let (latency_ms, jitter_ms, rate_kbit) = MOBILE_LINK;
    LinkCondition::new()
        .latency_ms(latency_ms)
        .jitter_ms(jitter_ms)
        .rate_kbit(rate_kbit)
}

#[tokio::test(flavor = "current_thread")]
async fn mobile_link_pair_goes_direct() -> Result<()> {
    if !mesh_netlab::enabled() {
        return Ok(());
    }
    let plan = Plan::new("mobile_link_direct", Kind::Cgnat, Kind::Easy).await?;
    plan.dev_a
        .default_iface()
        .ok_or_else(|| anyhow!("peer-a has no default iface"))?
        .set_condition(mobile_link(), LinkDirection::Both)
        .await?;
    let pair = plan.connect(PairOpts::default()).await?;
    pair.hold(Path::Direct, Path::Direct).await
}
