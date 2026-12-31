// Package app hosts the RUSBT desktop application service: it wires link
// detection, the connection state machine, the engine supervisor, pairing
// and the transfer queue to the Wails UI. All UI-facing values originate
// from backend state; nothing here fabricates speed, peers or "connected".
package app

import (
	"context"
	"fmt"
	"log/slog"
	"sync"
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
	EvPairReq    = "rusbt:pair_request"
	EvPeers      = "rusbt:peers"
	EvEngine     = "rusbt:engine"
	EvDiagnostic = "rusbt:diagnostic"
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
	conn     engine.Conn
	pending  map[string]string // fingerprint -> device name awaiting pairing decision
	logger   *slog.Logger
	stopRead chan struct{}
}

// NewAppService assembles the service with platform provider injected.
func NewAppService(cfg config.Settings, dataDir string, portable bool, key *identity.KeyMaterial,
	peers *identity.PeerStore, provider linkscan.Provider, logger *slog.Logger) *AppService {
	if logger == nil {
		logger = slog.Default()
	}
	return &AppService{
		Version:  Version,
		cfg:      cfg,
		dataDir:  dataDir,
		portable: portable,
		key:      key,
		peers:    peers,
		provider: provider,
		queue:    NewQueue(),
		state:    StateDisconnected,
		pending:  map[string]string{},
		logger:   logger,
		stopRead: make(chan struct{}),
	}
}

// ServiceStartup runs when Wails registers the service.
func (s *AppService) ServiceStartup(ctx context.Context, options map[string]any) error {
	s.scanner = linkscan.NewScanner(s.provider, s.onScanDelta)
	s.scanner.OnError = func(err error) {
		s.emit(EvDiagnostic, map[string]any{"level": "error", "message": err.Error()})
	}
	s.scanner.Start()

	s.sup = engine.NewSupervisor(engine.Options{
		LogDir:           s.dataDir,
		ClientVersion:    Version,
		DialTimeout:      10 * time.Second,
		HandshakeTimeout: 5 * time.Second,
	}, s.logger)

	conn, err := s.sup.Start()
	if err != nil {
		s.logger.Warn("engine unavailable; transfers disabled until it can start", "err", err)
		s.emit(EvEngine, map[string]any{"running": false, "error": err.Error()})
	} else {
		s.mu.Lock()
		s.conn = conn
		s.mu.Unlock()
		s.emit(EvEngine, map[string]any{"running": true})
		go s.readEngineLoop(conn)
	}
	// Bridge OS notifications to the scanner (Windows-only handles).
	s.wirePlatformNotifications()
	return nil
}

// ServiceShutdown stops scanner and engine cleanly and releases OS handles.
func (s *AppService) ServiceShutdown() {
	if s.scanner != nil {
		s.scanner.Stop()
	}
	close(s.stopRead)
	s.shutdownPlatformNotifications()
	if s.sup != nil {
		s.sup.Shutdown(3 * time.Second)
	}
}

func (s *AppService) emit(name string, data any) {
	if a := application.Get(); a != nil {
		a.Event.Emit(name, data)
	}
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

// StartSend queues a send job to the engine over the selected interface.
// The engine enumerates, validates and manifests the paths; Go never reads
// file payloads.
func (s *AppService) StartSend(sourceRoot string, includePaths []string) (string, error) {
	conn, err := s.currentConn()
	if err != nil {
		return "", err
	}
	job := fmt.Sprintf("job-%d", time.Now().UnixNano())
	err = conn.Send(engine.Request{
		Type:           "create_transfer",
		JobID:          job,
		Direction:      "send",
		SourceRoot:     sourceRoot,
		IncludePaths:   includePaths,
		ChunkSizeMiB:   s.cfg.ChunkSizeMiB,
		ConflictPolicy: string(s.cfg.ConflictPolicy),
	})
	if err != nil {
		return "", err
	}
	return job, nil
}

// StartReceive queues a receive job (awaiting the peer's manifest).
func (s *AppService) StartReceive(destRoot string) (string, error) {
	conn, err := s.currentConn()
	if err != nil {
		return "", err
	}
	if destRoot == "" {
		return "", fmt.Errorf("destination root is required")
	}
	job := fmt.Sprintf("job-%d", time.Now().UnixNano())
	err = conn.Send(engine.Request{
		Type:           "create_transfer",
		JobID:          job,
		Direction:      "receive",
		DestRoot:       destRoot,
		ConflictPolicy: string(s.cfg.ConflictPolicy),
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
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.conn == nil {
		return nil, fmt.Errorf("engine is not running")
	}
	return s.conn, nil
}

// ===================== engine event loop =====================

func (s *AppService) readEngineLoop(conn engine.Conn) {
	for {
		select {
		case <-s.stopRead:
			return
		default:
		}
		ev, err := conn.Recv()
		if err != nil {
			s.logger.Warn("engine control channel lost", "err", err)
			s.emit(EvEngine, map[string]any{"running": false, "error": err.Error()})
			return
		}
		s.handleEngineEvent(ev)
	}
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
		s.mu.Lock()
		cur := s.state
		if paired && (cur == StateLinkReady || cur == StatePairingRequired) {
			cur = Transition(cur, EvSessionAuthenticated)
			s.state = cur
		} else if cur == StateLinkReady {
			cur = Transition(cur, EvPeerFound)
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
			s.emit(EvQueue, s.GetQueue())
			s.mu.Lock()
			s.state = Transition(s.state, EvTransferStarted)
			s.mu.Unlock()
		}
	case "job_progress":
		s.queue.ApplyProgress(ev.JobID, ev.BytesDone, ev.BytesVerified, ev.CurrentFile)
		s.emit(EvQueue, s.GetQueue())
	case "job_state":
		st := JobState(ev.State)
		s.queue.ApplyState(ev.JobID, st, ev.Reason)
		if st == JobCompleted || st == JobFailed || st == JobCanceled {
			s.mu.Lock()
			s.state = Transition(s.state, EvTransfersIdle)
			s.mu.Unlock()
		}
		s.emit(EvQueue, s.GetQueue())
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
		s.emit(EvEngine, map[string]any{"running": true, "error": ev.Reason})
	case "benchmark_result":
		s.emit(EvDiagnostic, map[string]any{"benchmark": ev.BenchResult})
	case "shutdown_ack":
		return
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
