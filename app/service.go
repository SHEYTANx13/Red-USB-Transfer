// Package app hosts the RUSBT desktop application service: it wires link
// detection, the connection state machine, the engine supervisor, pairing
// and the transfer queue to the Wails UI. All UI-facing values originate
// from backend state; nothing here fabricates speed, peers or "connected".
package app

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"fmt"
	"log/slog"
	"sync"
	"sync/atomic"
	"time"

	"github.com/wailsapp/wails/v3/pkg/application"

	"rusbt/internal/classify"
	"rusbt/internal/config"
	"rusbt/internal/engine"
	"rusbt/internal/identity"
	"rusbt/internal/linkscan"
)

// Version is overridden at build time via -ldflags.
var Version = "0.1.0-dev"

// Event names emitted to the frontend.
const (
	EvLinkState  = "rusbt:linkstate"
	EvQueue      = "rusbt:queue"
	EvQueueDelta = "rusbt:queue_delta"
	EvPairReq    = "rusbt:pair_request"
	EvPeers      = "rusbt:peers"
	EvEngine     = "rusbt:engine"
	EvDiagnostic = "rusbt:diagnostic"
	EvLifecycle  = "rusbt:lifecycle"
)

// progressCoalesce is the bounded cadence for queue progress events
// (update plan §8: 5-10 UI updates per second).
const progressCoalesce = 150 * time.Millisecond

// windowBalanced/windowMaximum are the chunk windows per performance mode
// (update plan §9.2: bounded windows 1-8; selected from the loopback
// benchmark matrix, re-tuned only with hardware evidence).
const (
	windowBalanced = 4
	windowMaximum  = 8
)

// AppService is the bound Wails service (methods callable from the UI).
type AppService struct {
	Version string `json:"version"`

	mu       sync.Mutex
	cfg      config.Settings
	dataDir  string
	portable bool
	key      *identity.KeyMaterial
	peers    *identity.PeerStore
	provider linkscan.Provider
	sup      *engine.Supervisor
	queue    *Queue
	scanner  *linkscan.Scanner
	state    LinkState
	lastRep  *linkscan.ScanReport
	pending  map[string]string // fingerprint -> device name awaiting pairing decision
	logger   *slog.Logger

	// connMu guards the engine connection swap; separate from mu because
	// event handlers take mu while the reader loop touches conn state.
	connMu        sync.Mutex
	conn          engine.Conn
	readerDone    chan struct{} // closed when the engine reader loop exits
	ackCh         chan struct{} // closed once when shutdown_ack arrives
	dirty         map[string]struct{}
	lastPeer      string // fingerprint of the live paired session (peer_seen)
	lastPeerSvcIf int

	// queue revision: monotonic, lets the UI discard stale snapshots.
	revMu sync.Mutex
	rev   uint64

	rootCtx         context.Context
	rootCancel      context.CancelFunc
	lifecycle       atomic.Value // string: current lifecycle phase
	shutdownStarted atomic.Bool
	shutdownOnce    sync.Once
	coalesceStop    chan struct{}
	coalesceOnce    sync.Once
}

// NewAppService assembles the service with platform provider injected.
func NewAppService(cfg config.Settings, dataDir string, portable bool, key *identity.KeyMaterial,
	peers *identity.PeerStore, provider linkscan.Provider, logger *slog.Logger) *AppService {
	if logger == nil {
		logger = slog.Default()
	}
	return &AppService{
		Version:      Version,
		cfg:          cfg,
		dataDir:      dataDir,
		portable:     portable,
		key:          key,
		peers:        peers,
		provider:     provider,
		queue:        NewQueue(),
		state:        StateDisconnected,
		pending:      map[string]string{},
		logger:       logger,
		coalesceStop: make(chan struct{}),
		dirty:        map[string]struct{}{},
	}
}

// ServiceStartup runs when Wails registers the service. It renders the
// shell immediately by keeping every slow operation (scanner, engine
// launch) off the UI thread, and reports honest lifecycle phases
// (update plan §5).
func (s *AppService) ServiceStartup(ctx context.Context, options map[string]any) error {
	s.rootCtx, s.rootCancel = context.WithCancel(ctx)
	s.setPhase("UI_READY")
	// The device identity was loaded before service registration (main.go).
	s.setPhase("IDENTITY_READY")

	s.scanner = linkscan.NewScanner(s.provider, s.onScanDelta)
	s.scanner.OnError = func(err error) {
		s.emit(EvDiagnostic, map[string]any{"level": "error", "message": err.Error()})
	}
	s.setPhase("SCANNER_STARTING")
	s.scanner.Start()
	s.setPhase("SCANNER_READY")

	s.sup = engine.NewSupervisor(engine.Options{
		LogDir:           s.dataDir,
		ClientVersion:    Version,
		DialTimeout:      10 * time.Second,
		HandshakeTimeout: 5 * time.Second,
	}, s.logger)

	s.setPhase("ENGINE_STARTING")
	go s.engineWorker()

	// Bridge OS notifications to the scanner (Windows-only handles).
	s.wirePlatformNotifications()
	return nil
}

// engineWorker launches the engine in the background (bounded retry: no
// tight restart loop — a failed start parks the app in ENGINE_UNAVAILABLE
// and the UI Retry action drives recovery, update plan §5.D).
func (s *AppService) engineWorker() {
	select {
	case <-s.rootCtx.Done():
		return
	default:
	}
	if _, running := s.currentConn(); running == nil {
		return // already running
	}
	conn, err := s.sup.Start()
	if err != nil {
		if s.shutdownStarted.Load() {
			return
		}
		s.logger.Warn("engine unavailable; transfers disabled until it can start", "err", err)
		s.setPhase("ENGINE_UNAVAILABLE")
		s.emit(EvEngine, map[string]any{"running": false, "error": err.Error()})
		return
	}
	if s.shutdownStarted.Load() {
		_ = conn.Close()
		s.sup.Shutdown(time.Second)
		return
	}
	s.setPhase("ENGINE_READY")
	s.connMu.Lock()
	s.conn = conn
	s.connMu.Unlock()
	s.emit(EvEngine, map[string]any{"running": true})

	if err := s.deliverIdentity(conn); err != nil {
		s.logger.Warn("engine identity delivery failed", "err", err)
		s.emit(EvEngine, map[string]any{"running": true, "error": "identity delivery failed: " + err.Error()})
	}

	s.ackCh = make(chan struct{})
	done := make(chan struct{})
	s.readerDone = done
	go func() {
		defer close(done)
		s.readEngineLoop(conn)
	}()
	s.startCoalescer()
	// The engine may need (re)binding to an already-known interface.
	s.maybeStartPeerService()
}

// deliverIdentity hands the DPAPI-protected device identity to the engine
// over the user-scoped control channel. The engine keeps it in memory only.
func (s *AppService) deliverIdentity(conn engine.Conn) error {
	certPEM, keyPEM, err := s.key.IdentityPEM()
	if err != nil {
		return err
	}
	s.mu.Lock()
	name := s.cfg.DeviceName
	s.mu.Unlock()
	return conn.Send(engine.Request{
		Type:            "set_identity",
		IdentityCertPem: certPEM,
		IdentityKeyPem:  keyPEM,
		DeviceName:      name,
	})
}

// RetryEngine re-attempts engine startup after ENGINE_UNAVAILABLE. Safe to
// call repeatedly; returns whether a start was (or already is) running.
func (s *AppService) RetryEngine() bool {
	if s.shutdownStarted.Load() {
		return false
	}
	if _, err := s.currentConn(); err == nil {
		return true
	}
	go s.engineWorker()
	return true
}

// ServiceShutdown stops scanner and engine cleanly and releases OS handles.
// Idempotent (update plan §6): double shutdown never panics, the IPC
// connection is closed to unblock a blocked Recv, the reader is awaited
// with a bounded timeout, and the child is reaped with a grace period.
func (s *AppService) ServiceShutdown() {
	s.shutdownOnce.Do(func() {
		s.shutdownStarted.Store(true)
		s.setPhase("SHUTTING_DOWN")
		if s.rootCancel != nil {
			s.rootCancel()
		}
		if s.scanner != nil {
			s.scanner.Stop()
		}
		s.shutdownPlatformNotifications()
		s.stopCoalescer()

		s.connMu.Lock()
		conn := s.conn
		s.connMu.Unlock()
		if conn != nil {
			// Ask the engine to exit and wait for its ack via the reader
			// loop (never a second competing Recv, update plan §6).
			if err := conn.Send(engine.Request{Type: "shutdown"}); err != nil {
				s.logger.Warn("engine shutdown send failed", "err", err)
			}
			select {
			case <-s.ackCh:
			case <-time.After(2 * time.Second):
				s.logger.Warn("engine shutdown ack timeout")
			}
			// Close the IPC connection: this unblocks a Recv already
			// blocked inside the reader goroutine (update plan §6).
			_ = conn.Close()
		}
		if s.readerDone != nil {
			select {
			case <-s.readerDone:
			case <-time.After(3 * time.Second):
				s.logger.Warn("engine reader did not exit in time")
			}
		}
		if s.sup != nil {
			s.sup.Shutdown(3 * time.Second)
		}
		s.connMu.Lock()
		s.conn = nil
		s.connMu.Unlock()
		s.setPhase("SHUTDOWN_COMPLETE")
	})
}

func (s *AppService) emit(name string, data any) {
	if a := application.Get(); a != nil {
		a.Event.Emit(name, data)
	}
}

// setPhase reports one honest lifecycle transition to the UI. Phases are
// never skipped to success: ENGINE_UNAVAILABLE stays visible until Retry
// (update plan §5.B).
func (s *AppService) setPhase(phase string) {
	s.lifecycle.Store(phase)
	s.emit(EvLifecycle, map[string]any{
		"phase": phase,
		"ts":    time.Now().UTC().Format(time.RFC3339),
	})
}

// GetLifecyclePhase returns the current startup/shutdown phase.
func (s *AppService) GetLifecyclePhase() string {
	if p, ok := s.lifecycle.Load().(string); ok {
		return p
	}
	return ""
}

// onScanDelta applies link-scan deltas to the state machine and re-reports.
func (s *AppService) onScanDelta(d linkscan.Delta, rep *linkscan.ScanReport) {
	s.mu.Lock()
	s.lastRep = rep
	cur := s.state
	apply := func(ev LinkEvent) {
		cur = Transition(cur, ev)
	}
	for range d.Removed {
		apply(EvAdapterRemoved)
	}
	for _, a := range d.Appeared {
		apply(EvAdapterAppeared)
		if a.Facts.HasIPv4LinkLocal {
			apply(EvAddressReady)
		}
	}
	for range d.AddressReady {
		apply(EvAddressReady)
	}
	for range d.AddressLost {
		apply(EvAddressLost)
	}
	s.state = cur
	s.mu.Unlock()
	s.emit(EvLinkState, s.GetConnectionState())
	s.maybeStartPeerService()
}

// maybeStartPeerService binds the engine to a known-good USB4NET candidate
// and starts the peer service exactly once per interface. The engine still
// reports honest service state; failures surface via engine events.
func (s *AppService) maybeStartPeerService() {
	s.mu.Lock()
	rep := s.lastRep
	state := s.state
	lastIf := s.lastPeerSvcIf
	s.mu.Unlock()
	if rep == nil || rep.BestCandidate == nil {
		return
	}
	facts := rep.BestCandidate.Facts
	if facts.LocalIPv4 == "" {
		return
	}
	if !linkReadyEnough(state) || facts.InterfaceIndex == lastIf {
		return
	}
	conn, err := s.currentConn()
	if err != nil {
		return
	}
	s.mu.Lock()
	s.lastPeerSvcIf = facts.InterfaceIndex
	s.mu.Unlock()
	s.setPhase("PEER_SERVICE_STARTING")
	_ = conn.Send(engine.Request{
		Type:    "select_interface",
		IfIndex: facts.InterfaceIndex,
		LocalIP: facts.LocalIPv4,
	})
	_ = conn.Send(engine.Request{Type: "start_service"})
}

func linkReadyEnough(st LinkState) bool {
	switch st {
	case StateLinkReady, StatePeerDiscovered, StatePairingRequired, StatePaired, StateTransferring:
		return true
	}
	return false
}

// ===================== UI-facing API =====================

// IdentityInfo is the local device identity for the UI.
type IdentityInfo struct {
	DeviceName  string `json:"deviceName"`
	Fingerprint string `json:"fingerprint"`
}

// GetDeviceIdentity returns the local identity (name + SPKI fingerprint).
func (s *AppService) GetDeviceIdentity() IdentityInfo {
	return IdentityInfo{
		DeviceName:  s.cfg.DeviceName,
		Fingerprint: identity.Fingerprint(s.key.Cert),
	}
}

// ConnState is the full connection snapshot for the UI.
type ConnState struct {
	State       LinkState            `json:"state"`
	Description string               `json:"description"`
	Report      *linkscan.ScanReport `json:"report,omitempty"`
	Version     string               `json:"version"`
}

// GetConnectionState returns the current state machine value and the latest
// scan report (with per-adapter acceptance/rejection reasons).
func (s *AppService) GetConnectionState() ConnState {
	s.mu.Lock()
	defer s.mu.Unlock()
	return ConnState{State: s.state, Description: Describe(s.state), Report: s.lastRep, Version: s.Version}
}

// SelectSourceFiles opens the native multi-select file dialog.
func (s *AppService) SelectSourceFiles() ([]string, error) {
	a := application.Get()
	if a == nil {
		return nil, fmt.Errorf("application not ready")
	}
	return a.Dialog.OpenFile().CanChooseFiles(true).PromptForMultipleSelection()
}

// SelectSourceFolder opens the native folder picker.
func (s *AppService) SelectSourceFolder() (string, error) {
	a := application.Get()
	if a == nil {
		return "", fmt.Errorf("application not ready")
	}
	return a.Dialog.OpenFile().CanChooseDirectories(true).CanChooseFiles(false).PromptForSingleSelection()
}

// SelectDestinationFolder opens the destination folder picker.
func (s *AppService) SelectDestinationFolder() (string, error) {
	a := application.Get()
	if a == nil {
		return "", fmt.Errorf("application not ready")
	}
	return a.Dialog.OpenFile().CanChooseDirectories(true).CanChooseFiles(false).PromptForSingleSelection()
}

// newJobID returns a cryptographically random job id (update plan §7.2:
// never a timestamp alone).
func newJobID() string {
	var b [16]byte
	if _, err := rand.Read(b[:]); err != nil {
		// crypto/rand failing is a system-level failure; surface it.
		return ""
	}
	return "job-" + hex.EncodeToString(b[:])
}

// chunkWindow maps the performance mode to the bounded chunk window.
func chunkWindow(mode config.PerformanceMode) uint32 {
	if mode == config.PerfMaximum {
		return windowMaximum
	}
	return windowBalanced
}

// StartSend queues a send job to the engine over the selected interface.
// The engine enumerates, validates and manifests the paths; Go never reads
// file payloads.
func (s *AppService) StartSend(sourceRoot string, includePaths []string) (string, error) {
	if s.shutdownStarted.Load() {
		return "", fmt.Errorf("application is shutting down")
	}
	conn, err := s.currentConn()
	if err != nil {
		return "", err
	}
	s.mu.Lock()
	peer := s.selectedPeer()
	chunk := s.cfg.ChunkSizeMiB
	window := chunkWindow(s.cfg.PerformanceMode)
	policy := string(s.cfg.ConflictPolicy)
	s.mu.Unlock()
	if peer == "" {
		return "", fmt.Errorf("no paired peer session is available; connect the USB4 link and pair first")
	}
	job := newJobID()
	if job == "" {
		return "", fmt.Errorf("secure random source unavailable")
	}
	err = conn.Send(engine.Request{
		Type:            "create_transfer",
		JobID:           job,
		RequestID:       job,
		Direction:       "send",
		PeerFingerprint: peer,
		SourceRoot:      sourceRoot,
		IncludePaths:    includePaths,
		ChunkSizeMiB:    chunk,
		WindowChunks:    window,
		ConflictPolicy:  policy,
	})
	if err != nil {
		return "", err
	}
	return job, nil
}

// selectedPeer returns the fingerprint of the currently live peer session,
// reported by the engine via peer_seen(paired=true). The engine re-checks
// the live session anyway; this only pre-fills the request.
func (s *AppService) selectedPeer() string {
	if s.lastPeer == "" {
		return ""
	}
	return s.lastPeer
}

// StartReceive prepares a receive job (awaiting the peer's manifest).
func (s *AppService) StartReceive(destRoot string) (string, error) {
	if s.shutdownStarted.Load() {
		return "", fmt.Errorf("application is shutting down")
	}
	conn, err := s.currentConn()
	if err != nil {
		return "", err
	}
	if destRoot == "" {
		return "", fmt.Errorf("destination root is required")
	}
	s.mu.Lock()
	chunk := s.cfg.ChunkSizeMiB
	window := chunkWindow(s.cfg.PerformanceMode)
	policy := string(s.cfg.ConflictPolicy)
	s.mu.Unlock()
	job := newJobID()
	if job == "" {
		return "", fmt.Errorf("secure random source unavailable")
	}
	err = conn.Send(engine.Request{
		Type:           "create_transfer",
		JobID:          job,
		RequestID:      job,
		Direction:      "receive",
		DestRoot:       destRoot,
		ChunkSizeMiB:   chunk,
		WindowChunks:   window,
		ConflictPolicy: policy,
	})
	if err != nil {
		return "", err
	}
	return job, nil
}

// PauseTransfer / ResumeTransfer / CancelTransfer control one job.
func (s *AppService) PauseTransfer(job string) error  { return s.simpleJob("pause_transfer", job) }
func (s *AppService) ResumeTransfer(job string) error { return s.simpleJob("resume_transfer", job) }
func (s *AppService) CancelTransfer(job string) error { return s.simpleJob("cancel_transfer", job) }

func (s *AppService) simpleJob(typ, job string) error {
	if s.shutdownStarted.Load() {
		return fmt.Errorf("application is shutting down")
	}
	conn, err := s.currentConn()
	if err != nil {
		return err
	}
	return conn.Send(engine.Request{Type: typ, JobID: job})
}

// ResolveConflict answers a receiver-side collision decision.
// policy "replace" reaches the engine only from this explicit UI action.
func (s *AppService) ResolveConflict(job, file, policy string) error {
	conn, err := s.currentConn()
	if err != nil {
		return err
	}
	switch policy {
	case "skip", "rename", "replace":
	default:
		return fmt.Errorf("invalid conflict policy %q", policy)
	}
	return conn.Send(engine.Request{Type: "answer_conflict", JobID: job, FileID: file, Policy: policy})
}

// ClearCompleted removes terminal (completed/failed/canceled) jobs from the
// visible history. Active, paused and recoverable jobs are never touched.
func (s *AppService) ClearCompleted() error {
	s.queue.ClearTerminal()
	s.emitQueueFull()
	return nil
}

// PairConfirm accepts a pending pairing request after the user verified the
// fingerprint out-of-band on both endpoints.
func (s *AppService) PairConfirm(fingerprint string) error {
	s.mu.Lock()
	name := s.pending[fingerprint]
	delete(s.pending, fingerprint)
	s.mu.Unlock()
	if err := s.peers.Pair(fingerprint, name); err != nil {
		return err
	}
	if conn, err := s.currentConn(); err == nil {
		_ = conn.Send(engine.Request{Type: "pair_confirm", PeerFingerprint: fingerprint})
	}
	s.emit(EvPeers, s.ListPairedPeers())
	s.emit(EvPairReq, map[string]any{"resolved": fingerprint, "accepted": true})
	return nil
}

// PairReject refuses a pending pairing request.
func (s *AppService) PairReject(fingerprint string) error {
	s.mu.Lock()
	delete(s.pending, fingerprint)
	s.mu.Unlock()
	if conn, err := s.currentConn(); err == nil {
		_ = conn.Send(engine.Request{Type: "pair_reject", PeerFingerprint: fingerprint})
	}
	s.emit(EvPairReq, map[string]any{"resolved": fingerprint, "accepted": false})
	return nil
}

// ListPairedPeers returns trusted peers for the settings screen.
func (s *AppService) ListPairedPeers() []identity.PeerRecord { return s.peers.Trusted() }

// RevokePeer untrusts a paired device.
func (s *AppService) RevokePeer(fingerprint string) error {
	if err := s.peers.Revoke(fingerprint); err != nil {
		return err
	}
	if conn, err := s.currentConn(); err == nil {
		_ = conn.Send(engine.Request{Type: "pair_reject", PeerFingerprint: fingerprint})
	}
	s.emit(EvPeers, s.ListPairedPeers())
	return nil
}

// GetSettings returns current settings.
func (s *AppService) GetSettings() config.Settings { return s.cfg }

// SaveSettings persists settings (except identity-critical fields).
func (s *AppService) SaveSettings(cfg config.Settings) error {
	s.mu.Lock()
	prev := s.cfg
	s.cfg = cfg
	s.mu.Unlock()
	if err := config.Save(s.dataDir, cfg); err != nil {
		s.mu.Lock()
		s.cfg = prev
		s.mu.Unlock()
		return err
	}
	return nil
}

// GetQueue returns a snapshot of all jobs.
func (s *AppService) GetQueue() []Job { return s.queue.Snapshot() }

// GetDiagnostics returns the latest scan report with reasons.
func (s *AppService) GetDiagnostics() *linkscan.ScanReport {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.lastRep
}

func (s *AppService) currentConn() (engine.Conn, error) {
	s.connMu.Lock()
	defer s.connMu.Unlock()
	if s.conn == nil {
		return nil, fmt.Errorf("engine is not running")
	}
	return s.conn, nil
}

// ===================== engine event loop =====================

func (s *AppService) readEngineLoop(conn engine.Conn) {
	for {
		ev, err := conn.Recv()
		if err != nil {
			if s.shutdownStarted.Load() {
				return
			}
			select {
			case <-s.rootCtx.Done():
				return
			default:
			}
			s.logger.Warn("engine control channel lost", "err", err)
			s.onEngineLost(err)
			return
		}
		s.handleEngineEvent(ev)
	}
}

func (s *AppService) onEngineLost(err error) {
	s.connMu.Lock()
	s.conn = nil
	s.connMu.Unlock()
	s.setPhase("ENGINE_UNAVAILABLE")
	s.emit(EvEngine, map[string]any{"running": false, "error": err.Error()})
}

func (s *AppService) nextRev() uint64 {
	s.revMu.Lock()
	defer s.revMu.Unlock()
	s.rev++
	return s.rev
}

// emitQueueFull sends the authoritative full snapshot (state changes and
// hydration; low frequency, update plan §8).
func (s *AppService) emitQueueFull() {
	s.emit(EvQueue, map[string]any{"rev": s.nextRev(), "jobs": s.queue.Snapshot()})
}

// startCoalescer launches the single progress coalescer (bounded cadence,
// no per-chunk UI serialization, update plan §8).
func (s *AppService) startCoalescer() {
	s.coalesceOnce.Do(func() {
		go func() {
			t := time.NewTicker(progressCoalesce)
			defer t.Stop()
			for {
				select {
				case <-s.coalesceStop:
					return
				case <-t.C:
					s.flushProgress()
				}
			}
		}()
	})
}

func (s *AppService) stopCoalescer() {
	select {
	case <-s.coalesceStop:
	default:
		close(s.coalesceStop)
	}
}

// flushProgress emits one compact delta event for the jobs whose counters
// changed since the last tick. Final states are never carried here (they
// ride job_state -> full snapshot immediately).
func (s *AppService) flushProgress() {
	s.mu.Lock()
	if len(s.dirty) == 0 {
		s.mu.Unlock()
		return
	}
	dirty := s.dirty
	s.dirty = map[string]struct{}{}
	s.mu.Unlock()
	jobs := s.queue.Snapshot()
	deltas := make([]map[string]any, 0, len(dirty))
	for _, j := range jobs {
		if _, ok := dirty[j.ID]; !ok {
			continue
		}
		deltas = append(deltas, map[string]any{
			"id":            j.ID,
			"bytesDone":     j.BytesDone,
			"bytesVerified": j.BytesVerified,
			"bytesTotal":    j.BytesTotal,
			"filesDone":     j.FilesDone,
			"currentFile":   j.CurrentFile,
		})
	}
	if len(deltas) == 0 {
		return
	}
	s.emit(EvQueueDelta, map[string]any{"rev": s.nextRev(), "jobs": deltas})
}

func (s *AppService) handleEngineEvent(ev engine.Event) {
	switch ev.Type {
	case "peer_seen", "pair_request":
		paired := s.peers.IsPaired(ev.Fingerprint)
		if ev.Type == "pair_request" && !paired {
			s.mu.Lock()
			s.pending[ev.Fingerprint] = ev.DeviceName
			s.mu.Unlock()
			s.emit(EvPairReq, map[string]any{
				"fingerprint": ev.Fingerprint, "deviceName": ev.DeviceName, "addr": ev.Addr,
			})
			return
		}
		if ev.Type == "peer_seen" && paired {
			s.mu.Lock()
			s.lastPeer = ev.Fingerprint
			cur := s.state
			if cur == StateLinkReady || cur == StatePairingRequired || cur == StatePeerDiscovered {
				cur = Transition(cur, EvSessionAuthenticated)
				s.state = cur
			}
			s.mu.Unlock()
			s.emit(EvLinkState, s.GetConnectionState())
			return
		}
		// peer_seen for an unpaired-but-known peer or pair_request for an
		// already-paired peer: no state change.
	case "peer_gone":
		s.mu.Lock()
		if s.lastPeer == ev.Fingerprint {
			s.lastPeer = ""
		}
		cur := s.state
		if cur == StatePaired || cur == StateTransferring {
			cur = Transition(cur, EvSessionClosed)
			s.state = cur
		}
		s.mu.Unlock()
		s.emit(EvLinkState, s.GetConnectionState())
	case "job_added":
		if ev.Job != nil {
			s.queue.ApplyJobAdded(Job{
				ID: ev.Job.ID, Direction: ev.Job.Direction, PeerName: ev.Job.PeerName,
				State: JobQueued, BytesTotal: ev.Job.BytesTotal, FileCount: ev.Job.FileCount,
			})
			s.emitQueueFull()
			s.mu.Lock()
			s.state = Transition(s.state, EvTransferStarted)
			s.mu.Unlock()
			s.emit(EvLinkState, s.GetConnectionState())
		}
	case "job_created":
		s.logger.Debug("engine accepted job", "job", ev.JobID)
	case "job_ok":
		s.logger.Debug("job command accepted", "job", ev.JobID, "state", ev.State)
	case "job_progress":
		s.queue.ApplyProgressFull(ev.JobID, ev.BytesDone, ev.BytesVerified, ev.BytesTotal, ev.FilesDone, ev.FilesTotal, ev.CurrentFile)
		// Coalesced: no immediate emit (update plan §8).
		s.mu.Lock()
		s.dirty[ev.JobID] = struct{}{}
		s.mu.Unlock()
	case "job_state":
		st := JobState(ev.State)
		s.queue.ApplyState(ev.JobID, st, ev.Reason)
		if st == JobCompleted || st == JobFailed || st == JobCanceled {
			s.mu.Lock()
			s.state = Transition(s.state, EvTransfersIdle)
			s.mu.Unlock()
		}
		s.emitQueueFull()
	case "job_conflict":
		s.queue.ApplyConflict(ev.JobID, ev.FileID, ev.Path)
		s.emitQueueFull()
	case "service_state":
		if ev.Listening {
			s.setPhase("PEER_SERVICE_READY")
		}
	case "interface_state":
		s.mu.Lock()
		cur := s.state
		if ev.LinkReady {
			cur = Transition(cur, EvAddressReady)
		} else {
			cur = Transition(cur, EvAddressLost)
		}
		s.state = cur
		s.mu.Unlock()
		s.emit(EvLinkState, s.GetConnectionState())
	case "engine_error":
		if !s.shutdownStarted.Load() {
			s.emit(EvEngine, map[string]any{"running": s.conn != nil, "error": ev.Reason})
		}
	case "benchmark_result":
		s.emit(EvDiagnostic, map[string]any{"benchmark": ev.BenchResult})
	case "shutdown_ack":
		select {
		case <-s.ackCh:
		default:
			close(s.ackCh)
		}
	default:
		s.logger.Debug("unhandled engine event", "type", ev.Type)
	}
}

// LinkKindLabel returns the display label for an adapter kind.
func LinkKindLabel(k classify.AdapterKind) string {
	switch k {
	case classify.KindUSB4Net:
		return "USB4 P2P (USB4NET)"
	case classify.KindThunderboltBridge:
		return "Thunderbolt bridge"
	case classify.KindBridgeCable:
		return "USB bridge cable (profile)"
	default:
		return "Not a direct USB link"
	}
}
