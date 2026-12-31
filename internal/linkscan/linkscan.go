// Package linkscan orchestrates adapter discovery: it enumerates network
// interfaces through a Provider, classifies them, and computes deltas
// between consecutive scans so the application state machine can react to
// plug/unplug/address changes without restart (brief GATE B).
//
// Scans are pull-based and debounced; PnP notifications only trigger them.
package linkscan

import (
	"fmt"
	"sort"
	"sync"
	"time"

	"rusbt/internal/classify"
)

// Provider enumerates current network adapters as classification facts.
// The Windows provider wraps GetAdaptersAddresses + SetupAPI/registry
// correlation; the mock provider enables repeatable hosted tests.
type Provider interface {
	Enumerate() ([]classify.AdapterFacts, error)
}

// AdapterReport is one adapter with its classification verdict.
type AdapterReport struct {
	Facts   classify.AdapterFacts `json:"facts"`
	Verdict classify.Verdict      `json:"verdict"`
	// PeerSeen is filled in from engine events: a RUSBT endpoint answered on
	// this exact interface. It is never assumed.
	PeerSeen bool `json:"peer_seen,omitempty"`
}

// ScanReport is a full snapshot of the current adapter situation.
type ScanReport struct {
	GeneratedAt time.Time       `json:"generated_at"`
	Adapters    []AdapterReport `json:"adapters"`
	// BestCandidate is the highest-priority candidate, if any. Candidates
	// are ordered: USB4NET first, then Thunderbolt bridge, then bridge cable.
	BestCandidate *AdapterReport `json:"best_candidate,omitempty"`
}

func (r *ScanReport) find(index int) *AdapterReport {
	for i := range r.Adapters {
		if r.Adapters[i].Facts.InterfaceIndex == index {
			return &r.Adapters[i]
		}
	}
	return nil
}

var kindPriority = map[classify.AdapterKind]int{
	classify.KindUSB4Net:           0,
	classify.KindThunderboltBridge: 1,
	classify.KindBridgeCable:       2,
}

// Scan performs one full enumeration + classification pass.
func Scan(p Provider) (*ScanReport, error) {
	facts, err := p.Enumerate()
	if err != nil {
		return nil, err
	}
	rep := &ScanReport{GeneratedAt: time.Now(), Adapters: make([]AdapterReport, 0, len(facts))}
	for _, f := range facts {
		v := classify.Classify(f)
		rep.Adapters = append(rep.Adapters, AdapterReport{Facts: f, Verdict: v})
	}
	sort.SliceStable(rep.Adapters, func(i, j int) bool {
		return rep.Adapters[i].Facts.InterfaceIndex < rep.Adapters[j].Facts.InterfaceIndex
	})
	for i := range rep.Adapters {
		a := &rep.Adapters[i]
		if a.Verdict.Candidate && (rep.BestCandidate == nil ||
			kindPriority[a.Verdict.Kind] < kindPriority[rep.BestCandidate.Verdict.Kind]) {
			b := *a
			rep.BestCandidate = &b
		}
	}
	return rep, nil
}

// Delta is the difference between two scan snapshots. It drives the link
// state machine; empty deltas produce no events.
type Delta struct {
	Appeared     []AdapterReport // candidate adapters that were not present before
	Removed      []AdapterReport // previously present candidates that disappeared
	AddressReady []AdapterReport // candidates that gained a usable link-local address
	AddressLost  []AdapterReport // candidates that lost their usable address
}

func (d Delta) Empty() bool {
	return len(d.Appeared) == 0 && len(d.Removed) == 0 && len(d.AddressReady) == 0 && len(d.AddressLost) == 0
}

// Diff computes the delta from previous to next scan (candidates only;
// ordinary adapters never raise events).
func Diff(prev, next *ScanReport) Delta {
	var d Delta
	key := func(a AdapterReport) string { return fmt.Sprintf("%d|%s", a.Facts.InterfaceIndex, a.Facts.AdapterGUID) }
	prevCands := map[string]AdapterReport{}
	if prev != nil {
		for _, a := range prev.Adapters {
			if a.Verdict.Candidate {
				prevCands[key(a)] = a
			}
		}
	}
	nextCands := map[string]AdapterReport{}
	if next != nil {
		for _, a := range next.Adapters {
			if a.Verdict.Candidate {
				nextCands[key(a)] = a
			}
		}
	}
	for k, a := range nextCands {
		if _, ok := prevCands[k]; !ok {
			d.Appeared = append(d.Appeared, a)
			continue
		}
		p := prevCands[k]
		if !p.Facts.HasIPv4LinkLocal && a.Facts.HasIPv4LinkLocal {
			d.AddressReady = append(d.AddressReady, a)
		}
		if p.Facts.HasIPv4LinkLocal && !a.Facts.HasIPv4LinkLocal {
			d.AddressLost = append(d.AddressLost, a)
		}
	}
	for k, a := range prevCands {
		if _, ok := nextCands[k]; !ok {
			d.Removed = append(d.Removed, a)
		}
	}
	return d
}

// Scanner runs periodic + on-demand scans and invokes the callback with
// deltas and fresh snapshots. Callbacks are invoked synchronously from the
// scan loop; they must be fast (UI event emission is fine).
type Scanner struct {
	Provider Provider
	Interval time.Duration // reconciliation interval (default 3s; brief §17.2)
	Debounce time.Duration // minimum time between scans (default 300ms)
	OnDelta  func(d Delta, rep *ScanReport)
	OnError  func(err error)

	mu      sync.Mutex
	last    *ScanReport
	stop    chan struct{}
	trigger chan struct{}
	started bool
}

func NewScanner(p Provider, onDelta func(Delta, *ScanReport)) *Scanner {
	return &Scanner{
		Provider: p,
		Interval: 3 * time.Second,
		Debounce: 300 * time.Millisecond,
		OnDelta:  onDelta,
		stop:     make(chan struct{}),
		trigger:  make(chan struct{}, 1),
	}
}

// Start performs an initial full enumeration (so already-present devices are
// detected at startup, brief GATE B) and then reconciles on triggers or
// interval ticks, whichever comes first.
func (s *Scanner) Start() {
	s.mu.Lock()
	if s.started {
		s.mu.Unlock()
		return
	}
	s.started = true
	s.mu.Unlock()
	go s.loop()
}

// Trigger requests a debounced rescan (called from PnP notification paths;
// must be safe to call from OS callback goroutines — it never blocks long).
func (s *Scanner) Trigger() {
	select {
	case s.trigger <- struct{}{}:
	default:
	}
}

// Stop ends the scan loop.
func (s *Scanner) Stop() { close(s.stop) }

func (s *Scanner) loop() {
	// Initial scan.
	s.scan()
	t := time.NewTicker(s.Interval)
	defer t.Stop()
	for {
		select {
		case <-s.stop:
			return
		case <-s.trigger:
		case <-t.C:
		}
		time.Sleep(s.Debounce)
		s.scan()
	}
}

func (s *Scanner) scan() {
	rep, err := Scan(s.Provider)
	if err != nil {
		if s.OnError != nil {
			s.OnError(err)
		}
		return
	}
	s.mu.Lock()
	prev := s.last
	d := Diff(prev, rep)
	s.last = rep
	s.mu.Unlock()
	if s.OnDelta != nil {
		s.OnDelta(d, rep)
	}
}

// Snapshot returns the most recent report without scanning.
func (s *Scanner) Snapshot() *ScanReport {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.last
}
