package ncmesh

import (
	"net"
	"runtime"
	"testing"
	"time"
)

func TestDatagramOversizedThenNextIsRead(t *testing.T) {
	recv, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	defer recv.Close()
	send, err := net.DialUDP("udp4", nil, recv.LocalAddr().(*net.UDPAddr))
	if err != nil {
		t.Fatal(err)
	}
	defer send.Close()
	if _, err := send.Write(make([]byte, coverDatagram+100)); err != nil {
		t.Fatal(err)
	}
	if _, err := send.Write([]byte("small")); err != nil {
		t.Fatal(err)
	}
	recv.SetReadDeadline(time.Now().Add(5 * time.Second))
	var b [coverDatagram + 1]byte
	n, _, err := recv.ReadFromUDPAddrPort(b[:])
	switch {
	case err == nil && runtime.GOOS == "windows":
		t.Fatalf("Windows must report an oversized datagram, got %d bytes", n)
	case err == nil && n != len(b):
		t.Fatalf("truncated read of %d bytes, want %d", n, len(b))
	case err != nil && !datagramError(err):
		t.Fatalf("socket-level read error: %v", err)
	}
	n, _, err = recv.ReadFromUDPAddrPort(b[:])
	if err != nil || string(b[:n]) != "small" {
		t.Fatalf("next datagram: %q, %v", b[:n], err)
	}
}
