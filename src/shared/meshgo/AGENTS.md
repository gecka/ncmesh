# `src/shared/meshgo` Guidelines (Pure-Go Peer)

## Enforced Invariants

- Keep builds passing with `CGO_ENABLED=0` and `GOWORK=off` (no root-module imports),
  preserving 1,200 B MTU and relay-only rules (zero direct probes/hints).
- Treat `src/shared/mesh` (C11) as the wire/state oracle; verify protocol changes with
  `make test-go-parity` (`parity_test.go`, `-tags mesh_c_test -race`) and `make test-go`.
- In `openLimited` (`record.go`), `r.Number == 0` **is valid** (every session's first
  packet; `s.seen[n%1024] == n+1` accepts `0`). Do not reject zero record numbers (unlike
  16-byte enrollment nonces in C11 `enroll.c`; `enrollment.go` does not reject zero yet).
- Keep the 256-entry event channel non-blocking and wipe derived keys via `clear(...)`.
- Bound TCP reads and writes. Reset registration on reconnect. Keep probes independent
  of discovery queries and test timeouts with `testing/synctest`.
- Publish only a synced, complete seed without replacement. Reject symlinked seed and
  lock files. Protect new Windows state with an explicit DACL.

## Known Gaps (Do Not Assume)

- `flight.go`: M1 and M2–M4 share one `e.fragments` map (cap 128); `e.budget--` runs
  before `completeFlight` peer lookup.
- `link.go`: `Hints` refresh overwrites `p.learned` without retaining active relays.
- `relay.go` still has no separate cap for dynamic TCP dialers.
- `endpoint.go`/`stream.go`: concurrent `Endpoint.Close()` can return before `e.wg.Wait()`/
  `.store.lock` release; aborted streams stay in `l.pending` until `Accept()`.

## Local Verification

- From `src/shared/meshgo`, run `CGO_ENABLED=0 GOWORK=off go test -count=1 ./...`
  and `CGO_ENABLED=1 GOWORK=off go test -race -count=1 ./...`.
- Run `make protobuf-go` from the root after schema edits.
