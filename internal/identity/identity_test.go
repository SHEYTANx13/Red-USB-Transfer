package identity

import (
	"crypto/tls"
	"net"
	"path/filepath"
	"testing"
	"time"
)

func TestGenerateAndFingerprint(t *testing.T) {
	k, err := Generate("TestPC")
	if err != nil {
		t.Fatal(err)
	}
	fp := Fingerprint(k.Cert)
	if len(fp) != 64 {
		t.Fatalf("fingerprint length: %d", len(fp))
	}
	k2, _ := Generate("TestPC2")
	if Fingerprint(k2.Cert) == fp {
		t.Fatal("distinct identities must have distinct fingerprints")
	}
}

func TestMutualTLSHandshakePaired(t *testing.T) {
	alice, _ := Generate("Alice")
	bob, _ := Generate("Bob")
	aliceStore := MapTrustStore{Fingerprint(bob.Cert): true}
	bobStore := MapTrustStore{Fingerprint(alice.Cert): true}

	serverCfg, err := ServerTLSConfig(bob, bobStore)
	if err != nil {
		t.Fatal(err)
	}
	clientCfg, err := ClientTLSConfig(alice, aliceStore, Fingerprint(bob.Cert))
	if err != nil {
		t.Fatal(err)
	}
	if err := runHandshake(serverCfg, clientCfg); err != nil {
		t.Fatalf("paired handshake failed: %v", err)
	}
}

func TestMutualTLSUnpairedRejected(t *testing.T) {
	alice, _ := Generate("Alice")
	bob, _ := Generate("Bob")
	emptyStore := MapTrustStore{} // Bob has not paired Alice

	serverCfg, _ := ServerTLSConfig(bob, emptyStore)
	clientCfg, err := ClientTLSConfig(alice, MapTrustStore{Fingerprint(bob.Cert): true}, Fingerprint(bob.Cert))
	if err != nil {
		t.Fatal(err)
	}
	if err := runHandshake(serverCfg, clientCfg); err == nil {
		t.Fatal("unpaired client must fail the handshake (fail closed)")
	}
}

func TestMutualTLSWrongFingerprintRejected(t *testing.T) {
	alice, _ := Generate("Alice")
	bob, _ := Generate("Bob")
	mallory, _ := Generate("Mallory")
	// Alice thinks she is talking to Bob but the endpoint presents Mallory.
	clientCfg, _ := ClientTLSConfig(alice, MapTrustStore{Fingerprint(bob.Cert): true}, Fingerprint(mallory.Cert))
	serverCfg, _ := ServerTLSConfig(mallory, MapTrustStore{Fingerprint(alice.Cert): true})
	if err := runHandshake(serverCfg, clientCfg); err == nil {
		t.Fatal("wrong fingerprint must fail the handshake")
	}
}

func TestTLSTLS13Only(t *testing.T) {
	k, _ := Generate("K")
	cfg, err := ServerTLSConfig(k, MapTrustStore{})
	if err != nil {
		t.Fatal(err)
	}
	if cfg.MinVersion != tls.VersionTLS13 || cfg.MaxVersion != tls.VersionTLS13 {
		t.Fatal("must be TLS 1.3 only")
	}
}

func TestPeerStorePairRevoke(t *testing.T) {
	dir := t.TempDir()
	ps, err := OpenPeerStore(filepath.Join(dir, "peers"))
	if err != nil {
		t.Fatal(err)
	}
	fp := Fingerprint(mustGen(t).Cert)
	if ps.IsPaired(fp) {
		t.Fatal("fresh store must not trust")
	}
	if err := ps.Pair(fp, "Other PC"); err != nil {
		t.Fatal(err)
	}
	if !ps.IsPaired(fp) {
		t.Fatal("pairing failed")
	}
	// Reload from disk to prove persistence.
	ps2, _ := OpenPeerStore(filepath.Join(dir, "peers"))
	if !ps2.IsPaired(fp) {
		t.Fatal("pairing did not persist")
	}
	if err := ps2.Revoke(fp); err != nil {
		t.Fatal(err)
	}
	if ps2.IsPaired(fp) {
		t.Fatal("revoked peer must not be trusted")
	}
	if _, ok := ps2.Peer(fp); !ok {
		t.Fatal("revoked record must remain as audit metadata")
	}
}

func TestPeerStoreRejectsBadFingerprint(t *testing.T) {
	ps, _ := OpenPeerStore(t.TempDir())
	if err := ps.Pair("not-hex", "x"); err == nil {
		t.Fatal("bad fingerprint must be rejected")
	}
}

func mustGen(t *testing.T) *KeyMaterial {
	t.Helper()
	k, err := Generate("gen")
	if err != nil {
		t.Fatal(err)
	}
	return k
}

// runHandshake performs a full TLS 1.3 mutual handshake over an in-memory
// connection pair (net.Pipe) with deadlines so failures cannot hang tests.
func runHandshake(serverCfg, clientCfg *tls.Config) error {
	c1, c2 := net.Pipe()
	defer c1.Close()
	defer c2.Close()
	_ = c1.SetDeadline(time.Now().Add(3 * time.Second))
	_ = c2.SetDeadline(time.Now().Add(3 * time.Second))

	errCh := make(chan error, 1)
	go func() {
		s := tls.Server(c2, serverCfg)
		errCh <- s.Handshake()
	}()
	cl := tls.Client(c1, clientCfg)
	if err := cl.Handshake(); err != nil {
		return err
	}
	return <-errCh
}
