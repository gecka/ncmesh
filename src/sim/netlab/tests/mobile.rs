#![cfg(target_os = "linux")]

use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use mesh_netlab::{
    Checks, DIRECT_RETURN, DOZE_ASLEEP, DOZE_AWAKE, DOZE_CYCLES, EXPECT_TIMEOUT, FREEZE_LONG,
    FREEZE_SHORT, Kind, MOBILE_LINK, Node, POLL_INTERVAL, PairOpts, Path, Plan, RECOVERY_FAST,
    SETTLE_WINDOW, SiteOpts,
};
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

async fn wait_heard(node: &Node, text: &str, since: Instant, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        if node.flow(text, since, Instant::now()).count > 0 {
            return Ok(());
        }
        node.check_health().await?;
        if Instant::now() >= deadline {
            bail!(
                "{} heard no {text:?} within {timeout:?}\n{}",
                node.dev.name(),
                node.output()
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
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

async fn short_freeze_case(label: &str, opts: PairOpts, want: Path) -> Result<()> {
    let pair = Plan::new(label, Kind::Easy, Kind::Easy)
        .await?
        .connect(opts)
        .await?;
    let mut checks = Checks::new();
    pair.settle_on(&mut checks, want, want).await?;

    let frozen_at = Instant::now();
    pair.b.freeze()?;
    tokio::time::sleep(FREEZE_SHORT).await;
    pair.b.thaw()?;
    let thawed = Instant::now();

    pair.observe(
        &mut checks,
        &format!("{label}, after thaw"),
        thawed,
        RECOVERY_FAST + Duration::from_secs(5),
        0.0,
        RECOVERY_FAST,
    )
    .await;
    if want == Path::Direct {
        checks.check(
            &format!("{label}: both sides return to direct after short freeze"),
            pair.reach_within(Path::Direct, DIRECT_RETURN).await,
        );
    }
    pair.check_paths(&mut checks, &format!("{label}: settled path"), want, want);
    pair.hold_from(
        &mut checks,
        &format!("{label}: holding {want}"),
        SETTLE_WINDOW,
    )
    .await;
    for node in [&pair.a, &pair.b] {
        let connects = node.connects_since(frozen_at);
        checks.require(connects == 0, || {
            format!(
                "{label}: {} set up {connects} new session(s) across a {FREEZE_SHORT:?} freeze",
                node.dev.name()
            )
        });
        let closed = node.closed_since(frozen_at);
        checks.require(closed.is_empty(), || {
            format!(
                "{label}: {} closed its session across a {FREEZE_SHORT:?} freeze: {closed:?}",
                node.dev.name()
            )
        });
    }
    pair.finish(checks).await
}

#[tokio::test(flavor = "current_thread")]
async fn short_freeze_keeps_the_session() -> Result<()> {
    if !mesh_netlab::enabled() {
        return Ok(());
    }
    short_freeze_case("short_freeze_direct", PairOpts::default(), Path::Direct).await?;
    short_freeze_case(
        "short_freeze_relay",
        PairOpts {
            relay_only: true,
            ..Default::default()
        },
        Path::Relay,
    )
    .await
}

async fn long_freeze_recovers(label: &str, freeze_starter: bool) -> Result<()> {
    let tight = || SiteOpts {
        udp_timeouts: Some((20, 30)),
        ..Default::default()
    };
    let plan = Plan::with_sites(label, Kind::Easy, tight(), Kind::Easy, tight()).await?;
    let pair = plan.connect(PairOpts::default()).await?;
    let mut checks = Checks::new();
    pair.settle_on(&mut checks, Path::Direct, Path::Direct)
        .await?;

    let a_starts = pair.a.node_id()? < pair.b.node_id()?;
    let freeze_a = if freeze_starter { a_starts } else { !a_starts };
    let (frozen, frozen_msg, unfrozen, unfrozen_msg) = if freeze_a {
        (&pair.a, &pair.msg_a, &pair.b, &pair.msg_b)
    } else {
        (&pair.b, &pair.msg_b, &pair.a, &pair.msg_a)
    };
    let role = if freeze_starter {
        "starter"
    } else {
        "acceptor"
    };
    eprintln!(
        "{label}: freezing {} ({role}, id={})",
        frozen.dev.name(),
        frozen.node_id()?
    );

    let frozen_at = Instant::now();
    frozen.freeze()?;
    tokio::time::sleep(FREEZE_LONG).await;
    let closed_during_freeze = unfrozen.closed_since(frozen_at);
    frozen.thaw()?;
    let thawed = Instant::now();

    checks.require(!closed_during_freeze.is_empty(), || {
        format!(
            "{label}: unfrozen {} did not report CLOSED while {} ({role}) was frozen for {FREEZE_LONG:?}",
            unfrozen.dev.name(),
            frozen.dev.name()
        )
    });
    checks.check(
        &format!("{label}: unfrozen hears frozen after thaw"),
        wait_heard(unfrozen, frozen_msg, thawed, EXPECT_TIMEOUT).await,
    );
    let live = Instant::now();
    checks.check(
        &format!("{label}: frozen hears unfrozen after thaw"),
        wait_heard(frozen, unfrozen_msg, live, EXPECT_TIMEOUT).await,
    );
    for node in [&pair.a, &pair.b] {
        let connects = node.connects_since(thawed);
        checks.require(connects > 0, || {
            format!(
                "{label}: {} did not establish a new session after thaw (connects_since={connects})",
                node.dev.name()
            )
        });
    }
    checks.check(
        &format!("{label}: both sides reach direct after thaw"),
        pair.reach_within(Path::Direct, DIRECT_RETURN).await,
    );
    pair.finish(checks).await
}

#[tokio::test(flavor = "current_thread")]
async fn long_freeze_behind_a_short_nat_timeout_recovers() -> Result<()> {
    if !mesh_netlab::enabled() {
        return Ok(());
    }
    long_freeze_recovers("long_freeze_starter", true).await
}

#[tokio::test(flavor = "current_thread")]
async fn long_freeze_of_the_accepting_side_recovers() -> Result<()> {
    if !mesh_netlab::enabled() {
        return Ok(());
    }
    long_freeze_recovers("long_freeze_acceptor", false).await
}

#[tokio::test(flavor = "current_thread")]
async fn doze_cycles_keep_delivering_in_every_awake_window() -> Result<()> {
    if !mesh_netlab::enabled() {
        return Ok(());
    }
    let label = "doze_cycles";
    let pair = Plan::new(label, Kind::Easy, Kind::Easy)
        .await?
        .connect(PairOpts {
            relay_only: true,
            ..Default::default()
        })
        .await?;
    let mut checks = Checks::new();
    pair.settle_on(&mut checks, Path::Relay, Path::Relay)
        .await?;

    let mut timings = Vec::with_capacity(DOZE_CYCLES);
    for cycle in 1..=DOZE_CYCLES {
        pair.b.freeze()?;
        tokio::time::sleep(DOZE_ASLEEP).await;
        pair.b.thaw()?;
        let thawed = Instant::now();
        let deadline = thawed + DOZE_AWAKE;
        let mut first_a_to_b = None;
        let mut first_b_to_a = None;
        loop {
            let now = Instant::now();
            if first_a_to_b.is_none() && pair.b.flow(&pair.msg_a, thawed, now).count > 0 {
                first_a_to_b = Some(now.duration_since(thawed));
            }
            if first_b_to_a.is_none() && pair.a.flow(&pair.msg_b, thawed, now).count > 0 {
                first_b_to_a = Some(now.duration_since(thawed));
            }
            let mut health = Checks::new();
            pair.check_health(&mut health).await;
            if !health.is_clean() {
                for failure in health.failures() {
                    checks.require(false, || failure.clone());
                }
                break;
            }
            if now >= deadline {
                break;
            }
            tokio::time::sleep((deadline - now).min(POLL_INTERVAL)).await;
        }
        let end = Instant::now().min(deadline);
        let (to_b, to_a) = pair.flows(thawed, end);
        eprintln!(
            "{label}: cycle {cycle}/{DOZE_CYCLES}: a->b count={} first={first_a_to_b:?}, b->a count={} first={first_b_to_a:?}",
            to_b.count, to_a.count
        );
        timings.push(format!(
            "cycle {cycle}: a->b count={} first={first_a_to_b:?}, b->a count={} first={first_b_to_a:?}",
            to_b.count, to_a.count
        ));
        checks.require(to_b.count >= 1, || {
            format!(
                "{label}: cycle {cycle}/{DOZE_CYCLES}: peer-b received no msg_a during {DOZE_AWAKE:?} awake window ({})",
                timings.join("; ")
            )
        });
        checks.require(to_a.count >= 1, || {
            format!(
                "{label}: cycle {cycle}/{DOZE_CYCLES}: peer-a received no msg_b during {DOZE_AWAKE:?} awake window ({})",
                timings.join("; ")
            )
        });
    }

    pair.check_paths(
        &mut checks,
        &format!("{label}: after last cycle"),
        Path::Relay,
        Path::Relay,
    );
    pair.hold_from(
        &mut checks,
        &format!("{label}: holding relay"),
        SETTLE_WINDOW,
    )
    .await;
    pair.finish(checks).await
}
