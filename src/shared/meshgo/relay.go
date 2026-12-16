package ncmesh

import (
	"bufio"
	"bytes"
	"context"
	"encoding/binary"
	"io"
	"net"
	"net/netip"
	"time"

	w "github.com/norma-core/ncmesh/src/shared/meshgo/internal/wire"
)

type relay struct {
	scope map[ID]bool
	route
	pending           map[[16]byte]lookup
	next              time.Time
	retryRegistration time.Time
	observed          netip.AddrPort
	out               chan []byte
	health            uint8 // guarded by Endpoint.mu, zero until the first forward
	cancel            context.CancelFunc
}

type lookup struct {
	id    ID
	start time.Time
}

func (e *Endpoint) query(r *relay, id ID) {
	if (r.tcp && r.out == nil) || (!r.scope[ID{}] && !r.scope[id]) || len(r.pending) >= 512 {
		return
	}
	nonce := [16]byte(random(16))
	r.pending[nonce] = lookup{id, time.Now()}
	e.sendHello(r, nonce)
}

func (e *Endpoint) sendHello(r *relay, nonce [16]byte) {
	e.send(r.route, &w.Packet{Hello: &w.Hello{Node: e.local.id[:], Nonce: nonce[:], Padding: make([]byte, 58)}})
}

func (e *Endpoint) discover(p *peer) {
	for _, r := range e.relays {
		e.query(r, p.id)
		r.retryRegistration = time.Time{}
		r.next = time.Now().Add(e.timers.DiscoveryFastInterval)
	}
}

func (e *Endpoint) refresh(r *relay, now time.Time) {
	if r.tcp && r.out == nil {
		return
	}
	if now.Before(r.next) {
		// Retry one unanswered listener registration without increasing
		// the steady-state discovery rate on working relays.
		if !r.retryRegistration.IsZero() && !now.Before(r.retryRegistration) {
			r.retryRegistration = time.Time{}
			e.query(r, ID{})
		}
		return
	}
	r.retryRegistration = time.Time{}
	for nonce, q := range r.pending {
		if now.Sub(q.start) > 5*time.Second {
			delete(r.pending, nonce)
		}
	}
	interval := e.timers.DiscoveryKeepaliveInterval
	sent := false
	for id, p := range e.peers {
		if !r.scope[ID{}] && !r.scope[id] || !p.auto && p.waiters == 0 && p.current == nil && p.hs == nil {
			continue
		}
		if !p.current.valid() || now.Sub(p.lastHeard) > e.timers.DirectDeadTimeout {
			interval = e.timers.DiscoveryFastInterval
		}
		e.query(r, id)
		sent = true
	}
	if !sent && r.scope[ID{}] {
		e.query(r, ID{})
		r.retryRegistration = now.Add(e.timers.DiscoveryFastInterval)
	}
	r.next = now.Add(interval)
}

func hostPort(ip []byte, port uint32) netip.AddrPort {
	addr, ok := netip.AddrFromSlice(ip)
	if !ok || port == 0 || port > 65535 {
		return netip.AddrPort{}
	}
	return netip.AddrPortFrom(addr.Unmap(), uint16(port))
}

func (e *Endpoint) relayPacket(r *relay, pkt *w.Packet) {
	if c := pkt.Challenge; c != nil {
		if len(c.Nonce) != 16 || !bytes.Equal(c.Node, e.local.id[:]) || len(c.Generation) != 8 || len(c.Tag) != 48 {
			return
		}
		q, ok := r.pending[[16]byte(c.Nonce)]
		if !ok {
			return
		}
		bind := &w.Bind{Node: c.Node, Nonce: c.Nonce, Generation: c.Generation, Tag: c.Tag, Peer: q.id[:]}
		// Generation is big-endian. Echo the authenticated bytes unchanged.
		if c.Generation[0]&0x80 != 0 {
			bind.Reports = w.RelayReports_RELAY_REPORTS_PATH
		}
		e.send(r.route, &w.Packet{Bind: bind})
		return
	}
	m := pkt.Peers
	if m == nil || len(m.Nonce) != 16 || len(m.Circuit) != 16 || len(m.Candidates) > 4 {
		return
	}
	key := [16]byte(m.Nonce)
	q, ok := r.pending[key]
	if !ok || !bytes.Equal(q.id[:], m.Peer) || !r.scope[ID{}] && !r.scope[q.id] {
		return
	}
	delete(r.pending, key)
	if q.id == (ID{}) {
		r.retryRegistration = time.Time{}
	}
	r.observed = hostPort(m.Ip, m.Port)
	p := e.peers[q.id]
	if p == nil {
		return
	}
	for _, candidate := range m.Candidates {
		if candidate == nil || len(candidate.Circuit) != 16 {
			continue
		}
		path := r.route
		path.circuit = [16]byte(candidate.Circuit)
		if !path.relayed() {
			continue
		}
		p.addRoute(path, time.Now().Add(30*time.Second))
		if !p.current.valid() && p.hs == nil {
			e.sendProbe(p, path)
		}
		if !e.relayOnly && !r.tcp && p.current.valid() {
			if addr := hostPort(candidate.Ip, candidate.Port); safeHint(addr, r.addr, true) {
				e.tryDirect(p, addr)
			}
		}
	}
}

func readFrame(r *bufio.Reader) ([]byte, error) {
	first, err := r.ReadByte()
	if err != nil {
		return nil, err
	}
	n := int(first)
	if first >= 128 {
		second, err := r.ReadByte()
		if err != nil || second == 0 || second >= 128 {
			return nil, errInvalid
		}
		n = int(first&127) + int(second)<<7
	}
	if n < 5 || n > mtu {
		return nil, errInvalid
	}
	b := make([]byte, n)
	_, err = io.ReadFull(r, b)
	return b, err
}

func (e *Endpoint) trunk(ctx context.Context, r *relay) {
	d := net.Dialer{Timeout: e.timers.tcpConnectTimeout()}
	for ctx.Err() == nil {
		conn, err := d.DialContext(ctx, "tcp", r.addr.String())
		if err == nil {
			e.pump(ctx, r, conn)
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(e.timers.tcpReconnectDelay()):
		}
	}
}

func (e *Endpoint) pump(ctx context.Context, r *relay, conn net.Conn) {
	// Never carry frames or pending queries across registrations.
	e.mu.Lock()
	if e.closed || ctx.Err() != nil || e.relays[r.route] != r {
		e.mu.Unlock()
		conn.Close()
		return
	}
	out := make(chan []byte, e.timers.tcpQueueSize())
	r.out = out
	r.health = 0
	clear(r.pending)
	r.next = time.Time{}
	e.refresh(r, time.Now())
	e.mu.Unlock()

	done := make(chan struct{})
	go func() {
		defer close(done)
		reader := bufio.NewReader(conn)
		for {
			if err := conn.SetReadDeadline(time.Now().Add(e.timers.tcpReadTimeout())); err != nil {
				return
			}
			data, err := readFrame(reader)
			if err != nil {
				return
			}
			e.ingest(r.route, data)
		}
	}()
	defer func() {
		conn.Close()
		<-done
		e.mu.Lock()
		r.out = nil
		e.mu.Unlock()
	}()
	health := time.NewTicker(e.timers.tcpHealthInterval())
	defer health.Stop()
	for {
		select {
		case <-done:
			return
		case <-ctx.Done():
			return
		case <-health.C:
			if !e.checkRelay(r) {
				return
			}
		case data := <-out:
			if err := conn.SetWriteDeadline(time.Now().Add(e.timers.tcpWriteTimeout())); err != nil {
				return
			}
			frame := binary.AppendUvarint(nil, uint64(len(data)))
			if _, err := conn.Write(append(frame, data...)); err != nil {
				return
			}
		}
	}
}

// Only received traffic resets the timer. A local write can succeed on
// a disconnected TCP path. Probes carry no target or pending lookup.
func (e *Endpoint) checkRelay(r *relay) bool {
	e.mu.Lock()
	defer e.mu.Unlock()
	if r.health == 0 {
		return true
	}
	if r.health > 1+e.timers.tcpHealthProbes() {
		return false
	}
	if r.health > 1 {
		e.sendHello(r, [16]byte(random(16)))
	}
	r.health++
	return true
}
