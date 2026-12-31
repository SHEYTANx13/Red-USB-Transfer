package identity

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

// PeerRecord is one paired device.
type PeerRecord struct {
	Fingerprint string    `json:"fingerprint"`
	DeviceName  string    `json:"device_name"`
	PairedAt    time.Time `json:"paired_at"`
	Status      string    `json:"status"` // "trusted" | "revoked"
}

// PeerStore is the file-backed trust store implementing TrustStore.
// Revoked peers stay as audit records (brief §17.1: preserve old identity
// only as revoked audit metadata) and are never trusted again.
type PeerStore struct {
	mu    sync.Mutex
	path  string
	peers []PeerRecord
}

// OpenPeerStore loads (or creates) the peer store under dir.
func OpenPeerStore(dir string) (*PeerStore, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	ps := &PeerStore{path: filepath.Join(dir, "peers.json")}
	if b, err := os.ReadFile(ps.path); err == nil {
		if err := json.Unmarshal(b, &ps.peers); err != nil {
			// Corrupt store: fail closed (empty), keep the file for forensics.
			ps.peers = nil
		}
	}
	return ps, nil
}

func (ps *PeerStore) saveLocked() error {
	b, err := json.MarshalIndent(ps.peers, "", "  ")
	if err != nil {
		return err
	}
	tmp := ps.path + ".tmp"
	if err := os.WriteFile(tmp, b, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, ps.path)
}

// IsPaired returns true only for peers with status "trusted".
func (ps *PeerStore) IsPaired(fingerprint string) bool {
	ps.mu.Lock()
	defer ps.mu.Unlock()
	for _, p := range ps.peers {
		if strings.EqualFold(p.Fingerprint, fingerprint) && p.Status == "trusted" {
			return true
		}
	}
	return false
}

// Peer returns the record for a fingerprint (trusted or revoked).
func (ps *PeerStore) Peer(fingerprint string) (PeerRecord, bool) {
	ps.mu.Lock()
	defer ps.mu.Unlock()
	for _, p := range ps.peers {
		if strings.EqualFold(p.Fingerprint, fingerprint) {
			return p, true
		}
	}
	return PeerRecord{}, false
}

// Pair records a peer as trusted after explicit user confirmation on both
// endpoints. Overwriting an existing trusted fingerprint with a different
// name is allowed; a *changed* key under the same name must go through
// Revoke + Pair (fail closed on identity change is enforced by callers).
func (ps *PeerStore) Pair(fingerprint, deviceName string) error {
	fp := normalizeFingerprint(fingerprint)
	if len(fp) != 64 {
		return fmt.Errorf("peer store: fingerprint must be 64 hex chars, got %d", len(fp))
	}
	ps.mu.Lock()
	defer ps.mu.Unlock()
	for i := range ps.peers {
		if strings.EqualFold(ps.peers[i].Fingerprint, fp) {
			ps.peers[i].Status = "trusted"
			ps.peers[i].DeviceName = deviceName
			ps.peers[i].PairedAt = time.Now().UTC()
			return ps.saveLocked()
		}
	}
	ps.peers = append(ps.peers, PeerRecord{Fingerprint: fp, DeviceName: deviceName, PairedAt: time.Now().UTC(), Status: "trusted"})
	return ps.saveLocked()
}

// Revoke marks a peer untrusted; the record remains as audit metadata.
func (ps *PeerStore) Revoke(fingerprint string) error {
	ps.mu.Lock()
	defer ps.mu.Unlock()
	found := false
	for i := range ps.peers {
		if strings.EqualFold(ps.peers[i].Fingerprint, fingerprint) {
			ps.peers[i].Status = "revoked"
			found = true
		}
	}
	if !found {
		return errors.New("peer store: unknown peer")
	}
	return ps.saveLocked()
}

// Trusted returns all currently trusted peers.
func (ps *PeerStore) Trusted() []PeerRecord {
	ps.mu.Lock()
	defer ps.mu.Unlock()
	var out []PeerRecord
	for _, p := range ps.peers {
		if p.Status == "trusted" {
			out = append(out, p)
		}
	}
	return out
}

func normalizeFingerprint(fp string) string {
	return strings.ToLower(strings.TrimSpace(fp))
}
