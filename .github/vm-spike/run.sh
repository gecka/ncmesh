#!/usr/bin/env bash
set -uo pipefail
out=$1
cd "$out"
results=()
record() { results+=("$1|$2|$3"); echo "RESULT $1: $2 ($3)"; }
now() { date +%s.%N; }
wait_for() {
  local file=$1 pattern=$2 limit=$3 i=0
  while [ "$i" -lt $((limit * 10)) ]; do
    grep -q "$pattern" "$file" 2>/dev/null && return 0
    sleep 0.1
    i=$((i + 1))
  done
  return 1
}
qemu() {
  local log=$1 mode=$2
  shift 2
  qemu-system-x86_64 -M q35 -accel kvm -cpu host -m 256 -nodefaults -no-reboot -display none \
    -serial "file:$log" -kernel vmlinuz -initrd initrd.img \
    -append "console=ttyS0 quiet panic=-1 spike=$mode" "$@"
}

if python3 - <<'P'
import fcntl, os
fd = os.open("/dev/kvm", os.O_RDWR)
print("kvm api", fcntl.ioctl(fd, 0xAE00))
os.close(os.open("/dev/net/tun", os.O_RDWR))
P
then record "kvm and tun open inside a user namespace" PASS "id=$(id -u)"; else record "kvm and tun open inside a user namespace" FAIL "see log"; fi

start=$(now)
qemu boot.log none > boot.out.log 2>&1 &
pid=$!
if wait_for boot.log "SPIKE boot" 20; then
  record "stock kernel boots to init" PASS "$(echo "$(now) - $start" | bc) s to first line"
else
  record "stock kernel boots to init" FAIL "no marker in 20 s"
fi
wait_for boot.log "SPIKE done" 10
kill -9 "$pid" 2>/dev/null
wait "$pid" 2>/dev/null

unshare --net sleep 600 &
dev=$!
sleep 0.5
indev() { nsenter -t "$dev" -n "$@"; }
ip link set lo up
ip link add vr type veth peer name eth0
ip link set eth0 netns "$dev"
ip addr add 203.0.113.1/24 dev vr
ip link set vr up
indev ip link set lo up
indev ip link add vmbr0 type bridge
indev ip tuntap add dev vmtap0 mode tap
indev ip link set eth0 master vmbr0
indev ip link set vmtap0 master vmbr0
indev ip link set eth0 up
indev ip link set vmtap0 up
indev ip link set vmbr0 up
python3 -u - > udp.log 2>&1 <<'P' &
import socket
t = socket.socket()
t.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
t.bind(("203.0.113.1", 9001))
t.listen(1)
t.settimeout(40)
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind(("203.0.113.1", 53))
s.settimeout(40)
data, addr = s.recvfrom(512)
print("UDP from", addr[0], len(data), "bytes")
c, peer = t.accept()
c.sendall(b"reply-from-router\n")
c.close()
print("TCP from", peer[0])
P
udp=$!
indev qemu-system-x86_64 -M q35 -accel kvm -cpu host -m 256 -nodefaults -no-reboot -display none \
  -serial file:net.log -kernel vmlinuz -initrd initrd.img \
  -append "console=ttyS0 quiet panic=-1 spike=net" \
  -netdev tap,id=n0,ifname=vmtap0,script=no,downscript=no -device virtio-net-pci,netdev=n0 > net.out.log 2>&1 &
pid=$!
wait_for net.log "SPIKE done" 40
kill -9 "$pid" 2>/dev/null
wait "$pid" 2>/dev/null
wait "$udp" 2>/dev/null
if grep -q "SPIKE ping-ok" net.log; then record "guest pings the router through the bridge" PASS ""; else record "guest pings the router through the bridge" FAIL "see net.log"; fi
if grep -q "UDP from 203.0.113.2" udp.log; then
  record "router sees the device address as source" PASS "$(cat udp.log)"
else
  record "router sees the device address as source" FAIL "$(cat udp.log | tail -1)"
fi
if grep -q "TCP from 203.0.113.2" udp.log && grep -q "SPIKE tcp-got \[reply-from-router\]" net.log; then
  record "tcp both ways between guest and router" PASS ""
else
  record "tcp both ways between guest and router" FAIL "$(grep 'tcp-got' net.log)"
fi
kill "$dev" 2>/dev/null

qemu suspend.log suspend -qmp unix:qmp.sock,server=on,wait=off > suspend.out.log 2>&1 &
pid=$!
if wait_for suspend.log "SPIKE suspending" 20; then
  sleep 12
  python3 - > qmp.log 2>&1 <<'P'
import json, socket
s = socket.socket(socket.AF_UNIX)
s.connect("qmp.sock")
f = s.makefile("rw")
print(f.readline().strip())
for cmd in ("qmp_capabilities", "query-status", "system_wakeup"):
    f.write(json.dumps({"execute": cmd}) + "\n")
    f.flush()
    print(cmd, f.readline().strip())
P
  if wait_for suspend.log "SPIKE resumed" 20; then
    before=$(sed -n 's/.*SPIKE before uptime=\([0-9.]*\).*/\1/p' suspend.log)
    after=$(sed -n 's/.*SPIKE resumed rc=[0-9]* uptime=\([0-9.]*\).*/\1/p' suspend.log)
    grew=$(echo "$after - $before" | bc)
    if [ "$(echo "$grew >= 10" | bc)" = 1 ]; then
      record "suspend and wake, guest uptime counts the sleep" PASS "uptime grew $grew s"
    else
      record "suspend and wake, guest uptime counts the sleep" FAIL "uptime grew only $grew s; $(grep -o 'query-status.*' qmp.log | cut -c1-120)"
    fi
  else
    record "suspend and wake, guest uptime counts the sleep" FAIL "no resume; $(grep 'sleep-states' suspend.log)"
  fi
else
  record "suspend and wake, guest uptime counts the sleep" FAIL "guest never reached suspend"
fi
kill -9 "$pid" 2>/dev/null
wait "$pid" 2>/dev/null

truncate -s 16M disk.img
mkfs.ext4 -q -F disk.img
qemu disk.log disk -drive file=disk.img,if=virtio,format=raw,cache=none > disk.out.log 2>&1 &
pid=$!
if wait_for disk.log "SPIKE unsynced-written" 20; then
  kill -9 "$pid"
  wait "$pid" 2>/dev/null
  e2fsck -fy disk.img > fsck.log 2>&1
  a=$(debugfs -R "cat /a" disk.img 2>/dev/null | wc -c)
  b=$(debugfs -R "cat /b" disk.img 2>/dev/null | wc -c)
  if [ "$a" = 65536 ] && [ "$b" -lt 65536 ]; then
    record "power cut keeps synced data and drops unsynced data" PASS "a=$a bytes, b=$b bytes"
  else
    record "power cut keeps synced data and drops unsynced data" FAIL "a=$a bytes, b=$b bytes"
  fi
else
  kill -9 "$pid" 2>/dev/null
  record "power cut keeps synced data and drops unsynced data" FAIL "guest never wrote; $(grep -m1 'mount-failed\|insmod-failed' disk.log)"
fi

failed=0
for r in "${results[@]}"; do case "$r" in *"|PASS|"*) ;; *) failed=1 ;; esac; done
{
  echo "## VM spike"
  echo
  echo "| Check | Result | Detail |"
  echo "|---|---|---|"
  for r in "${results[@]}"; do
    IFS='|' read -r name res detail <<< "$r"
    echo "| $name | $res | $detail |"
  done
} | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
exit "$failed"
