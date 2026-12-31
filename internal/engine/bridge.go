package engine

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io"
	"log/slog"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"sync"
	"time"
)

// expectedEngineSHA is injected at release build time via
// -ldflags "-X rusbt/internal/engine.expectedEngineSHA=<sha256>". When set,
// the supervisor refuses to launch an engine binary whose SHA-256 differs
// (brief §17.1: engine binary replaced). Dev builds leave it empty; a warning
// is logged and the hash is recorded instead.
var expectedEngineSHA string

// Options configures the engine supervisor.
type Options struct {
	// EnginePath overrides auto-detection of the sibling engine executable
	// (tests/dev). Empty means "<dir of current exe>/rusbt-engine[.exe]".
	EnginePath string
	// PipePath overrides the transport endpoint (tests/dev). Empty means the
	// per-user named pipe (Windows) or a per-user unix socket (other OS).
	PipePath string
	// LogDir is where the engine writes its own structured logs.
	LogDir string
	// ClientVersion reported in the hello handshake.
	ClientVersion string
	// DialTimeout bounds the initial pipe connect.
	DialTimeout time.Duration
	// HandshakeTimeout bounds the hello/hello_ack exchange.
	HandshakeTimeout time.Duration
}

// Supervisor owns the engine child process lifecycle.
type Supervisor struct {
	opts   Options
	logger *slog.Logger

	mu      sync.Mutex
	cmd     *exec.Cmd
	conn    Conn
	running bool
}

func NewSupervisor(opts Options, logger *slog.Logger) *Supervisor {
	if logger == nil {
		logger = slog.Default()
	}
	return &Supervisor{opts: opts, logger: logger.With("subsystem", "engine")}
}

// engineName returns the engine executable name for the platform.
func engineName() string {
	if runtime.GOOS == "windows" {
		return "rusbt-engine.exe"
	}
	return "rusbt-engine"
}

func (s *Supervisor) enginePath() string {
	if s.opts.EnginePath != "" {
		return s.opts.EnginePath
	}
	exe, err := os.Executable()
	if err != nil {
		return engineName()
	}
	return filepath.Join(filepath.Dir(exe), engineName())
}

func (s *Supervisor) pipePath() string {
	if s.opts.PipePath != "" {
		return s.opts.PipePath
	}
	return EnginePipeName(userTag())
}

// verifyIntegrity checks the engine binary hash per §17.1. Returns (hash, err).
func (s *Supervisor) verifyIntegrity(path string) (string, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return "", err
	}
	got := hex.EncodeToString(h.Sum(nil))
	if expectedEngineSHA != "" && !equalFold(expectedEngineSHA, got) {
		return got, fmt.Errorf("engine integrity check failed: expected %s, got %s", expectedEngineSHA, got)
	}
	if expectedEngineSHA == "" {
		s.logger.Warn("engine hash not pinned (dev build); recording actual hash", "sha256", got)
	}
	return got, nil
}

func equalFold(a, b string) bool {
	if len(a) != len(b) {
		return false
	}
	for i := 0; i < len(a); i++ {
		ca, cb := a[i], b[i]
		if 'A' <= ca && ca <= 'Z' {
			ca += 32
		}
		if 'A' <= cb && cb <= 'Z' {
			cb += 32
		}
		if ca != cb {
			return false
		}
	}
	return true
}

// sanitizedEnv returns a minimal environment for the child process (brief
// §17.1 problem->fix: launch only the expected sibling with a sanitized
// environment; avoid loading DLLs from writable directories).
func sanitizedEnv(logDir string) []string {
	env := []string{
		"RUSBT_LOG_DIR=" + logDir,
		"RUSBT_ENV=supervised",
	}
	for _, k := range []string{"SystemRoot", "windir", "SystemDrive", "TEMP", "TMP", "HOME", "PATH", "COMSPEC"} {
		if v, ok := os.LookupEnv(k); ok {
			env = append(env, k+"="+v)
		}
	}
	return env
}

// Start launches the engine (if not running), connects the control channel
// and completes the version handshake. Idempotent.
func (s *Supervisor) Start() (Conn, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.running && s.conn != nil {
		return s.conn, nil
	}

	path := s.enginePath()
	hash, err := s.verifyIntegrity(path)
	if err != nil {
		return nil, err
	}
	s.logger.Info("engine integrity verified", "path", filepath.Base(path), "sha256", hash[:12]+"...")

	pipe := s.pipePath()
	cmd := exec.Command(path, "--pipe", pipe, "--log-dir", s.opts.LogDir)
	cmd.Env = sanitizedEnv(s.opts.LogDir)
	cmd.Dir = filepath.Dir(path)
	// Detach console noise; the engine logs via its own files.
	if runtime.GOOS == "windows" {
		cmd.SysProcAttr = hideWindowAttr()
	}
	if err := cmd.Start(); err != nil {
		return nil, fmt.Errorf("engine start: %w", err)
	}
	s.cmd = cmd
	s.running = true

	deadline := time.Now().Add(s.opts.DialTimeout)
	var conn Conn
	for {
		conn, err = dial(pipe)
		if err == nil {
			break
		}
		if time.Now().After(deadline) {
			s.stopLocked()
			return nil, fmt.Errorf("engine control channel: %w", err)
		}
		time.Sleep(50 * time.Millisecond)
	}
	s.conn = conn

	if err := s.handshakeLocked(conn); err != nil {
		_ = conn.Close()
		s.stopLocked()
		return nil, err
	}
	return conn, nil
}

func (s *Supervisor) handshakeLocked(c Conn) error {
	if err := c.Send(Request{Type: "hello", ClientVersion: s.opts.ClientVersion}); err != nil {
		return err
	}
	ev, err := RecvWithTimeout(c, s.opts.HandshakeTimeout)
	if err != nil {
		return err
	}
	if ev.Type != "hello_ack" {
		return fmt.Errorf("ipc: unexpected first event %q", ev.Type)
	}
	if !ev.OK {
		return fmt.Errorf("engine refused handshake: %s", ev.Reason)
	}
	if ev.Proto != ProtocolVersion {
		return fmt.Errorf("ipc: protocol mismatch: app=%d engine=%d", ProtocolVersion, ev.Proto)
	}
	s.logger.Info("engine handshake ok", "engine_version", ev.EngineVersion, "proto", ev.Proto)
	return nil
}

// stopLocked terminates the child (last resort; normal shutdown uses IPC).
func (s *Supervisor) stopLocked() {
	if s.cmd != nil && s.cmd.Process != nil {
		_ = s.cmd.Process.Kill()
		_ = s.cmd.Wait()
	}
	s.cmd = nil
	s.running = false
}

// Shutdown asks the engine to exit gracefully, then enforces a deadline.
func (s *Supervisor) Shutdown(timeout time.Duration) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.conn != nil {
		_ = s.conn.Send(Request{Type: "shutdown"})
		_, _ = RecvWithTimeout(s.conn, timeout) // shutdown_ack best-effort
		_ = s.conn.Close()
		s.conn = nil
	}
	if s.cmd != nil {
		done := make(chan struct{})
		cmd := s.cmd
		go func() { _ = cmd.Wait(); close(done) }()
		select {
		case <-done:
		case <-time.After(timeout):
			_ = cmd.Process.Kill()
		}
		s.cmd = nil
	}
	s.running = false
}
