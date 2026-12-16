# Network simulation

- From the root on Linux, run `make test-sim` for the network-disabled library tests
  and live TCP handover. Use `make test-handover` for just the LAN change.
  CI uses Docker. For Podman set `CONTAINER_ENGINE=podman`.
- Use `SIM_MOBILE_PROFILE=slow make test-handover` to require kernel shaping.
  Report skipped shaping. Check path events, socket replacement and delivery separately.
- Use fresh host binaries, temporary state and internal networks. Publish no host
  ports. In the handover test only the mobile peer needs `NET_ADMIN`.
  Track resources created by this run. Leave any colliding lab untouched.
- Keep both peers alive. Verify the new TCP source address and new messages in both
  directions. Log counts and timing only.
- Run `cargo test --locked -p mesh-test --test reconnect` for stream continuity
  across clean and silent disconnects and `go test ./src/sim/go` for path selection.
- Keep `--help` and [README.md](README.md) in sync with both runners. Check
  shell syntax and validate `compose.yaml` before changing the full topology.
