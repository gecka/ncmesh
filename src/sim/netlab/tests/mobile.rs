#![cfg(target_os = "linux")]

use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use mesh_netlab::fault::{egress_count, set_offline, set_online};
use mesh_netlab::{
    Checks, DEFAULT_SEND_INTERVAL_MS, DIRECT_RETURN, DOZE_ASLEEP, DOZE_AWAKE, DOZE_CYCLES,
    EXPECT_TIMEOUT, FREEZE_LONG, FREEZE_SHORT, Kind, MOBILE_LINK, Node, NodeArgs, OFFLINE_LONG,
    OFFLINE_SHORT, POLL_INTERVAL, Pair, PairOpts, Path, Plan, RECOVERY_DEFAULT, RECOVERY_FAST,
    SETTLE_WINDOW, SiteOpts, lan_ip,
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

async fn wait_connected(node: &Node, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        if node.connect_count() > 0 {
            return Ok(());
        }
        node.check_health().await?;
        if Instant::now() >= deadline {
            bail!(
                "{} did not report CONNECTED within {timeout:?}\n{}",
                node.dev.name(),
                node.output()
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn offline_gap_case(label: &str, gap: Duration, expect_close: bool) -> Result<()> {
    let plan = Plan::new(label, Kind::Easy, Kind::Easy).await?;
    let site_z = plan.world.add_site("site-z", Kind::Easy).await?;
    let new_wan = site_z
        .router
        .uplink_ip()
        .ok_or_else(|| anyhow!("site-z has no uplink ip"))?;
    let pair = plan.connect(PairOpts::default()).await?;
    let mut checks = Checks::new();
    pair.settle_on(&mut checks, Path::Direct, Path::Direct)
        .await?;

    let iface_b = pair
        .b
        .dev
        .default_iface()
        .ok_or_else(|| anyhow!("peer-b has no default iface"))?;
    let offline_at = Instant::now();
    set_offline(&pair.b.dev).await?;
    tokio::time::sleep(gap).await;
    let closed_a = pair.a.closed_since(offline_at);
    let closed_b = pair.b.closed_since(offline_at);

    iface_b.replug(site_z.router.id()).await?;
    set_online(&pair.b.dev).await?;
    let online = Instant::now();

    if expect_close {
        checks.require(!closed_a.is_empty(), || {
            format!(
                "{label}: peer-a did not report CLOSED during {gap:?} offline gap (closed_a={closed_a:?})"
            )
        });
        checks.require(!closed_b.is_empty(), || {
            format!(
                "{label}: peer-b did not report CLOSED during {gap:?} offline gap (closed_b={closed_b:?})"
            )
        });
        checks.check(
            &format!("{label}: peer-a hears peer-b after coming online"),
            wait_heard(&pair.a, &pair.msg_b, online, EXPECT_TIMEOUT).await,
        );
        checks.check(
            &format!("{label}: peer-b hears peer-a after coming online"),
            wait_heard(&pair.b, &pair.msg_a, online, EXPECT_TIMEOUT).await,
        );
        for node in [&pair.a, &pair.b] {
            let connects = node.connects_since(online);
            checks.require(connects > 0, || {
                format!(
                    "{label}: {} did not establish a new session after coming online (connects_since={connects})",
                    node.dev.name()
                )
            });
        }
        checks.check(
            &format!("{label}: both sides reach direct on site-z"),
            pair.reach_within(Path::Direct, DIRECT_RETURN).await,
        );
        pair.check_peer_address(
            &mut checks,
            &format!("{label}: on site-z"),
            &pair.a,
            new_wan,
        );
    } else {
        let window = RECOVERY_DEFAULT + Duration::from_secs(5);
        pair.observe(
            &mut checks,
            &format!("{label}, after coming online"),
            online,
            window,
            0.0,
            RECOVERY_DEFAULT,
        )
        .await;
        let (to_b, to_a) = pair.flows(online, online + window);
        eprintln!(
            "{label}: longest silence after coming online a->b {:?}, b->a {:?}",
            to_b.max_gap, to_a.max_gap
        );
        checks.check(
            &format!("{label}: both sides reach direct on site-z"),
            pair.reach_within(Path::Direct, DIRECT_RETURN).await,
        );
        pair.check_peer_address(
            &mut checks,
            &format!("{label}: on site-z"),
            &pair.a,
            new_wan,
        );
        pair.check_sessions(
            &mut checks,
            &format!("{label}: session survives short offline gap"),
        );
    }

    pair.finish(checks).await
}

#[tokio::test(flavor = "current_thread")]
async fn offline_gap_then_another_network() -> Result<()> {
    if !mesh_netlab::enabled() {
        return Ok(());
    }
    let short = offline_gap_case("offline_short_then_site_z", OFFLINE_SHORT, false).await;
    let long = offline_gap_case("offline_long_then_site_z", OFFLINE_LONG, true).await;
    let mut errors = Vec::new();
    if let Err(err) = short {
        errors.push(format!("short gap: {err}"));
    }
    if let Err(err) = long {
        errors.push(format!("long gap: {err}"));
    }
    if !errors.is_empty() {
        bail!("{}", errors.join("\n\n"));
    }
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn both_peers_roam_at_once() -> Result<()> {
    if !mesh_netlab::enabled() {
        return Ok(());
    }
    let label = "both_peers_roam_at_once";
    let plan = Plan::new(label, Kind::Easy, Kind::Easy).await?;
    let site_y = plan.world.add_site("site-y", Kind::Easy).await?;
    let site_z = plan.world.add_site("site-z", Kind::Easy).await?;
    let wan_y = site_y
        .router
        .uplink_ip()
        .ok_or_else(|| anyhow!("site-y has no uplink ip"))?;
    let wan_z = site_z
        .router
        .uplink_ip()
        .ok_or_else(|| anyhow!("site-z has no uplink ip"))?;
    let pair = plan.connect(PairOpts::default()).await?;
    let mut checks = Checks::new();
    pair.settle_on(&mut checks, Path::Direct, Path::Direct)
        .await?;

    let iface_a = pair
        .a
        .dev
        .default_iface()
        .ok_or_else(|| anyhow!("peer-a has no default iface"))?;
    let iface_b = pair
        .b
        .dev
        .default_iface()
        .ok_or_else(|| anyhow!("peer-b has no default iface"))?;
    let (res_a, res_b) = tokio::join!(
        iface_a.replug(site_y.router.id()),
        iface_b.replug(site_z.router.id()),
    );
    res_a?;
    res_b?;
    let roamed = Instant::now();

    let window = RECOVERY_DEFAULT + Duration::from_secs(5);
    pair.observe(
        &mut checks,
        "while both peers roam",
        roamed,
        window,
        0.0,
        RECOVERY_DEFAULT,
    )
    .await;
    let (to_b, to_a) = pair.flows(roamed, roamed + window);
    eprintln!(
        "{label}: longest silence after simultaneous roam a->b {:?}, b->a {:?}",
        to_b.max_gap, to_a.max_gap
    );
    pair.check_sessions(&mut checks, "session survives simultaneous roam");
    checks.check(
        "both sides return to direct after simultaneous roam",
        pair.reach_within(Path::Direct, DIRECT_RETURN).await,
    );
    pair.check_peer_address(&mut checks, "after simultaneous roam", &pair.a, wan_z);
    pair.check_peer_address(&mut checks, "after simultaneous roam", &pair.b, wan_y);
    pair.finish(checks).await
}

#[tokio::test(flavor = "current_thread")]
async fn roam_during_the_first_handshake() -> Result<()> {
    if !mesh_netlab::enabled() {
        return Ok(());
    }
    let label = "roam_during_the_first_handshake";
    let plan = Plan::new(label, Kind::Easy, Kind::Easy).await?;
    let site_z = plan.world.add_site("site-z", Kind::Easy).await?;
    let new_wan = site_z
        .router
        .uplink_ip()
        .ok_or_else(|| anyhow!("site-z has no uplink ip"))?;
    let iface_b = plan
        .dev_b
        .default_iface()
        .ok_or_else(|| anyhow!("peer-b has no default iface"))?;
    iface_b
        .set_condition(LinkCondition::new().latency_ms(100), LinkDirection::Both)
        .await?;

    let ip_a = lan_ip(&plan.site_a, &plan.dev_a)?;
    let ip_b = lan_ip(&plan.site_b, &plan.dev_b)?;
    let dir_a = tempfile::tempdir()?;
    let dir_b = tempfile::tempdir()?;
    let relays = vec![plan.world.relay.udp()];
    let msg_a = "from-a".to_string();
    let msg_b = "from-b".to_string();

    let node_a = Node::start(
        &plan.dev_a,
        dir_a.path(),
        NodeArgs {
            name: plan.dev_a.name().to_string(),
            relays: relays.clone(),
            tcp_relays: Vec::new(),
            print_address: true,
            message: msg_a.clone(),
            send_interval_ms: DEFAULT_SEND_INTERVAL_MS,
            ..Default::default()
        },
    )
    .await?
    .with_owned_state(dir_a);
    let uri_a = node_a.private_address().await?;

    let before_b = egress_count(&plan.dev_b)?;
    let node_b = Node::start(
        &plan.dev_b,
        dir_b.path(),
        NodeArgs {
            name: plan.dev_b.name().to_string(),
            relays,
            tcp_relays: Vec::new(),
            connect: Some(uri_a),
            message: msg_b.clone(),
            send_interval_ms: DEFAULT_SEND_INTERVAL_MS,
            ..Default::default()
        },
    )
    .await?
    .with_owned_state(dir_b);

    let deadline = Instant::now() + EXPECT_TIMEOUT;
    loop {
        if node_a.connect_count() > 0 || node_b.connect_count() > 0 {
            bail!(
                "{label}: the handshake finished before the roam (connects a={}, b={})",
                node_a.connect_count(),
                node_b.connect_count()
            );
        }
        let now_b = egress_count(&plan.dev_b)?;
        if now_b.packets > before_b.packets {
            eprintln!(
                "{label}: roaming peer-b mid-handshake (egress packets {} -> {}, connects a={}, b={})",
                before_b.packets,
                now_b.packets,
                node_a.connect_count(),
                node_b.connect_count()
            );
            break;
        }
        node_a.check_health().await?;
        node_b.check_health().await?;
        if Instant::now() >= deadline {
            bail!("{label}: peer-b sent no packets before timeout");
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    iface_b.replug(site_z.router.id()).await?;
    iface_b
        .set_condition(LinkCondition::new(), LinkDirection::Both)
        .await?;

    let pair = Pair {
        a: node_a,
        b: node_b,
        ip_a,
        ip_b,
        msg_a,
        msg_b,
        interval: Duration::from_millis(DEFAULT_SEND_INTERVAL_MS),
        site_a: plan.site_a,
        site_b: plan.site_b,
        world: plan.world,
    };
    let mut checks = Checks::new();
    let (res_a, res_b) = tokio::join!(
        wait_connected(&pair.a, EXPECT_TIMEOUT),
        wait_connected(&pair.b, EXPECT_TIMEOUT),
    );
    checks.check("peer-a reaches CONNECTED after handshake roam", res_a);
    checks.check("peer-b reaches CONNECTED after handshake roam", res_b);
    pair.check_sessions(&mut checks, "single session after handshake roam");
    checks.check(
        "both sides reach direct after handshake roam",
        pair.reach_within(Path::Direct, DIRECT_RETURN).await,
    );
    pair.check_peer_address(&mut checks, "after handshake roam", &pair.a, new_wan);
    pair.finish(checks).await
}

#[tokio::test(flavor = "current_thread")]
async fn mobile_link_relayed_pair_roams() -> Result<()> {
    if !mesh_netlab::enabled() {
        return Ok(());
    }
    let label = "mobile_link_relayed_pair_roams";
    let plan = Plan::new(label, Kind::CgnatHard, Kind::Easy).await?;
    let site_z = plan.world.add_site("site-z", Kind::CgnatHard).await?;
    let iface_a = plan
        .dev_a
        .default_iface()
        .ok_or_else(|| anyhow!("peer-a has no default iface"))?;
    iface_a
        .set_condition(mobile_link(), LinkDirection::Both)
        .await?;
    let pair = plan.connect(PairOpts::default()).await?;
    let mut checks = Checks::new();
    pair.settle_on(&mut checks, Path::Relay, Path::Relay)
        .await?;

    let iface_a = pair
        .a
        .dev
        .default_iface()
        .ok_or_else(|| anyhow!("peer-a has no default iface"))?;
    iface_a.replug(site_z.router.id()).await?;
    iface_a
        .set_condition(mobile_link(), LinkDirection::Both)
        .await?;
    let roamed = Instant::now();

    let window = RECOVERY_DEFAULT + Duration::from_secs(5);
    pair.observe(
        &mut checks,
        "while roaming on mobile link",
        roamed,
        window,
        0.0,
        RECOVERY_DEFAULT,
    )
    .await;
    let (to_b, to_a) = pair.flows(roamed, roamed + window);
    eprintln!(
        "{label}: longest silence after relayed roam a->b {:?}, b->a {:?}",
        to_b.max_gap, to_a.max_gap
    );
    pair.check_sessions(&mut checks, "session survives mobile relayed roam");
    pair.hold_from(&mut checks, "after mobile relayed roam", SETTLE_WINDOW)
        .await;
    pair.check_paths(
        &mut checks,
        "after mobile relayed roam",
        Path::Relay,
        Path::Relay,
    );
    checks.check("no TCP relay on peer-a", pair.a.assert_no_tcp_relay());
    checks.check("no TCP relay on peer-b", pair.b.assert_no_tcp_relay());
    pair.finish(checks).await
}
