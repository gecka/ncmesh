package ncmesh

import (
	"bufio"
	"context"
	"net"
	"net/netip"
	"testing"
	"testing/synctest"
	"time"
)

// The far end accepts every TCP write but sends nothing. Use virtual
// time and require a fresh registration when the socket is replaced.
func TestSilentTCPRelay(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		path := route{addr: netip.MustParseAddrPort("127.0.0.1:1234"), tcp: true}
		r := &relay{route: path, scope: map[ID]bool{{}: true}, pending: make(map[[16]byte]lookup)}
		e := &Endpoint{relays: map[route]*relay{path: r}}
		if err := e.timers.defaults(); err != nil {
			t.Fatal(err)
		}
		var previous [16]byte
		for _, active := range []bool{true, false} {
			client, remote := net.Pipe()
			start := time.Now()
			done := make(chan struct{})
			go func() {
				defer close(done)
				e.pump(context.Background(), r, client)
			}()
			reader := bufio.NewReader(remote)
			readHello := func() [16]byte {
				t.Helper()
				b, err := readFrame(reader)
				if err != nil {
					t.Fatal(err)
				}
				p := packet(b)
				if p == nil || p.Hello == nil {
					t.Fatal("missing relay hello")
				}
				return [16]byte(p.Hello.Nonce)
			}
			nonce := readHello()
			if nonce == previous {
				t.Fatal("reused old registration")
			}
			previous = nonce
			if active {
				dataPath := path
				dataPath.circuit[0] = 1
				e.mu.Lock()
				e.transmit(dataPath, []byte("test"))
				e.mu.Unlock()
				if b, err := readFrame(reader); err != nil || packet(b).Forward == nil {
					t.Fatal("missing forward")
				}
				for range e.timers.tcpHealthProbes() {
					readHello()
				}
			}
			<-done
			remote.Close()
			want := e.timers.tcpReadTimeout()
			if active {
				want = 4 * e.timers.tcpHealthInterval()
			}
			if time.Since(start) != want || len(r.pending) != 1 || r.out != nil {
				t.Fatal("unexpected TCP timeout or stale registration state")
			}
		}
	})
}
