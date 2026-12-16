# Network simulation

## Network checks

Run from the repository root. Start with the affected path. Follow the
[workspace checks](../../AGENTS.md#verification) for the full change.

| Change | Focused check | Evidence |
| --- | --- | --- |
| Behaviors from #7–16 | `make test-regressions` | Reproduce each failure with its named test and at least one related case before changing behavior. Use `SIM_CASES` to select groups and rerun the full suite afterwards. |
| TCP reconnect, stream or observer | `cargo test --locked -p mesh-test --test reconnect -- --nocapture` | Same stream delivers queued bytes after clean and silent loss. Events agree with status on both peers. |
| Relay selection or failover | `cargo test --locked -p mesh-relay --test relay_node` | Check direct UDP, relay-only behavior and path replacement. |
| Go path selection | `go test -count=1 ./src/sim/go` | Traffic switches away from a lossy path. |
| Interface or VPN-style route change | `make test-handover` | Verify the new source address, path updates and sustained two-way delivery on both switches. |
| Constrained mobile uplink | `SIM_MOBILE_PROFILE=slow make test-handover` | Require kernel shaping. Check dial time and delivery time separately. |
| NAT, UDP blocking or loss across subnets | `./src/sim/run_sim.sh` | Check all six phases, including delivery after fallback. |

`make check` includes the native reconnect, relay and Go tests. Linux x86-64 CI
also runs `make test-sim` under Docker, which includes the behavior regressions,
library tests without networking and the default handover. Run the slow profile and six-phase lab separately.
For Podman set `CONTAINER_ENGINE=podman`. Report any skipped shaping.

## Simulator changes

- Use fresh host binaries, temporary state and internal networks. Publish no host
  ports. In the handover test only the mobile peer needs `NET_ADMIN`.
  Track resources created by this run. Leave any colliding lab untouched.
- Keep both peers alive across handover. Check socket replacement, authenticated
  events and application delivery independently. Log counts and timing only.
- Keep `--help` and [README.md](README.md) in sync with both runners. Match
  [CI](../../.github/workflows/ci.yml) with `bash -n` on each changed shell script,
  `python3 -m py_compile src/sim/scripts/*.py` and
  `docker compose -f src/sim/compose.yaml config --quiet`.
