//go:build !windows

package engine

import (
	"encoding/json"
	"fmt"
	"net"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// TestHandshakeAgainstFakeEngine exercises dial + handshake over a real unix
// socket against a stub engine server (SIMULATED transport — validates the
// control framing, not the Windows named pipe).
func TestHandshakeAgainstFakeEngine(t *testing.T) {
	dir := t.TempDir()
	sock := filepath.Join(dir, "ctl.sock")
	ln, err := net.Listen("unix", sock)
	if err != nil {
		t.Skipf("unix socket unavailable: %v", err)
	}
	defer ln.Close()

	go func() {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		conn := NewSocketConn(c)
		for {
			ev, err := conn.Recv()
			if err != nil {
				return
			}
			if ev.Type == "hello" {
				b, _ := json.Marshal(Event{Type: "hello_ack", Proto: ProtocolVersion, OK: true, EngineVersion: "0.1.0-test"})
				_, _ = c.Write(append(b, '\n'))
				return
			}
		}
	}()

	s := NewSupervisor(Options{
		EnginePath:       filepath.Join(dir, "rusbt-engine"), // not executed in this test path
		PipePath:         sock,
		ClientVersion:    "test",
		DialTimeout:      2 * time.Second,
		HandshakeTimeout: 2 * time.Second,
	}, nil)
	// Bypass process launch: dial + handshake directly.
	conn, err := dial(sock)
	if err != nil {
		t.Fatalf("dial: %v", err)
	}
	if err := s.handshakeLocked(conn); err != nil {
		t.Fatalf("handshake: %v", err)
	}
}

// TestHandshakeProtocolMismatch verifies fail-closed behavior.
func TestHandshakeProtocolMismatch(t *testing.T) {
	dir := t.TempDir()
	sock := filepath.Join(dir, fmt.Sprintf("ctl-%d.sock", time.Now().UnixNano()))
	ln, err := net.Listen("unix", sock)
	if err != nil {
		t.Skipf("unix socket unavailable: %v", err)
	}
	defer ln.Close()
	go func() {
		c, _ := ln.Accept()
		if c == nil {
			return
		}
		conn := NewSocketConn(c)
		_, _ = conn.Recv()
		b, _ := json.Marshal(Event{Type: "hello_ack", Proto: 999, OK: true})
		_, _ = c.Write(append(b, '\n'))
	}()
	conn, err := dial(sock)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	s := NewSupervisor(Options{ClientVersion: "test", HandshakeTimeout: 2 * time.Second}, nil)
	s.mu.Lock()
	defer s.mu.Unlock()
	err = s.handshakeLocked(conn)
	if err == nil || protocolMismatch(err) == false {
		t.Fatalf("expected protocol mismatch error, got %v", err)
	}
}

func protocolMismatch(err error) bool {
	return err != nil && contains(err.Error(), "protocol mismatch")
}

func contains(s, sub string) bool {
	return len(s) >= len(sub) && (s == sub || len(sub) == 0 || indexOf(s, sub) >= 0)
}

func indexOf(s, sub string) int {
	for i := 0; i+len(sub) <= len(s); i++ {
		if s[i:i+len(sub)] == sub {
			return i
		}
	}
	return -1
}

func TestEngineIntegrityEnforcesPinnedHash(t *testing.T) {
	s := NewSupervisor(Options{}, nil)
	got, err := s.verifyIntegrity("bridge_test.go") // any file, hash computed
	if err != nil {
		t.Fatalf("hash compute failed: %v", err)
	}
	if len(got) != 64 {
		t.Fatalf("sha256 length wrong: %d", len(got))
	}
	// Pin a wrong hash: launch must fail closed.
	orig := expectedEngineSHA
	expectedEngineSHA = strings.Repeat("0", 64)
	defer func() { expectedEngineSHA = orig }()
	if _, err := s.verifyIntegrity("bridge_test.go"); err == nil || !contains(err.Error(), "integrity check failed") {
		t.Fatalf("expected integrity failure, got %v", err)
	}
}
