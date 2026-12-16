#!/usr/bin/env bash
# Run local regressions and move a live peer between two isolated LANs.
set -eEuo pipefail
trap 'echo "Handover stopped at line $LINENO" >&2' ERR
cd "$(dirname "$0")/../.."
engine=${CONTAINER_ENGINE:-docker}
prefix="ncmesh-roam-$$-$RANDOM"
image=${SIM_IMAGE:-$prefix}
containers=()
networks=()
built=0
cleanup() {
    for id in "${containers[@]}"; do
        "$engine" kill "$id" >/dev/null 2>&1 || true
        "$engine" rm -f "$id" >/dev/null || true
    done
    for net in "${networks[@]}"; do "$engine" network rm "$net" >/dev/null || true; done
    if ((built)); then "$engine" image rm "$image" >/dev/null || true; fi
}
trap cleanup EXIT
cargo build --locked -p mesh-node -p mesh-relay
bin="$(pwd)/target/debug"
if [[ -z "${SIM_IMAGE:-}" ]]; then
    # Build just the simulator runtime. Copy the freshly built binaries
    # into the containers, even when reusing a local simulator image.
    "$engine" build -q --target runtime -t "$image" src/sim >/dev/null
    built=1
fi
if [[ ${1:-} != --handover-only ]]; then
    # Ask Cargo for the current executables so stale binaries in target/
    # cannot get selected. Only copy test programs into the isolated runner.
    tests=$(cargo test --locked --no-run --lib -p ncmesh -p mesh-relay --message-format=json |
        python3 -c '
import json, sys
programs = {}
for item in map(json.loads, sys.stdin):
    if item["reason"] == "compiler-artifact" and item["profile"]["test"] and item["executable"]:
        programs[item["target"]["name"]] = item["executable"]
if set(programs) != {"mesh_relay", "ncmesh"}:
    sys.exit("Missing mesh library tests")
print(*programs.values(), sep="\n")')
    runner=$("$engine" run -d --network none --cap-drop=ALL --tmpfs /tmp:rw,nosuid,nodev \
        "$image" sleep infinity)
    containers+=("$runner")
    while IFS= read -r program; do
        "$engine" cp "$program" "$runner:/usr/local/bin/mesh-check"
        "$engine" exec "$runner" mesh-check --quiet
    done <<< "$tests"
fi

for lan in 1 2; do
    net="$prefix-$lan"
    "$engine" network create --internal --subnet "10.194.$lan.0/24" "$net" >/dev/null
    networks+=("$net")
done
start_container() {
    local role=$1 ip=$2
    shift 2
    local id
    id=$("$engine" run -d --name "$prefix-$role" --network "$prefix-1" --ip "$ip" \
        --tmpfs /state:rw,nosuid,nodev,noexec,mode=0700 \
        "$@" "$image" sleep infinity)
    containers+=("$id")
    local binary=mesh-node
    if [[ $role == relay ]]; then binary=mesh-relay; fi
    "$engine" cp "$bin/$binary" "$id:/usr/local/bin/$binary"
}
start_container relay 10.194.1.10
start_container fixed 10.194.1.20
start_container mobile 10.194.1.30 --cap-add=NET_ADMIN
relay=$prefix-relay
fixed=$prefix-fixed
mobile=$prefix-mobile
"$engine" network connect --ip 10.194.2.10 "$prefix-2" "$relay"
"$engine" exec -d "$relay" mesh-relay --tcp-listen 0.0.0.0:47621 >/dev/null
for peer in "$mobile" "$fixed"; do
    "$engine" exec "$peer" mesh-node keygen --state-dir /state --out-pub /state/local.pub >/dev/null
done
share_key() {
    "$engine" exec "$1" cat /state/local.pub | "$engine" exec -i "$2" sh -c 'cat >/state/remote.pub'
}
share_key "$fixed" "$mobile"
share_key "$mobile" "$fixed"
for peer in "$mobile" "$fixed"; do
    "$engine" exec -d "$peer" sh -c '
        echo $$ >/state/pid
        exec mesh-node run --state-dir /state --peer /state/remote.pub --relay-only \
          --tcp-relay 10.194.1.10:47621 --discovery-keepalive-ms 500 \
          --direct-keepalive-ms 400 --direct-dead-ms 1200 \
          --send-message handover --send-interval-ms 150 >/state/events 2>&1' >/dev/null
done
# Only return counters to the host. Peer metadata stays on the temporary mount.
messages() {
    "$engine" exec "$1" sh -c 'if [ ! -f /state/events ]; then echo 0; exit; fi
        kill -0 "$(cat /state/pid)" && awk "/^MESSAGE .*handover/{n++} END{print n+0}" /state/events'
}
wait_delivery() {
    local sent=$1 received=$2 end=$((SECONDS+25))
    while ((SECONDS < end)); do
        local current_mobile current_fixed
        current_mobile=$(messages "$mobile")
        current_fixed=$(messages "$fixed")
        if (( current_mobile >= received+4 && current_fixed >= sent+4 )); then
            return
        fi
        sleep 0.25
    done
    echo "TCP handover failed to deliver in both directions" >&2
    exit 1
}
wait_delivery 0 0
echo "Connected over TCP on LAN 1"
"$engine" network connect --ip 10.194.2.30 "$prefix-2" "$mobile"
"$engine" network disconnect "$prefix-1" "$mobile"
# The two relay addresses belong to the same host. Keep the destination
# unchanged while the kernel picks a new source address and next hop.
"$engine" exec "$mobile" ip route replace 10.194.1.10/32 via 10.194.2.10
"$engine" exec "$mobile" ip route get 10.194.1.10 | grep -q 'src 10.194.2.30'
wait_delivery "$(messages "$fixed")" "$(messages "$mobile")"
"$engine" exec "$mobile" ss -tnH | grep -qE 'ESTAB .*10\.194\.2\.30:.*10\.194\.1\.10:47621'
for peer in "$mobile" "$fixed"; do
    "$engine" exec "$peer" grep -q '^CONNECTED .*RelayedTcp' /state/events
done
echo "Same processes exchanged messages over TCP on LAN 2"
