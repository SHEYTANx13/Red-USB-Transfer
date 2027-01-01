// Package engine manages the rusbt-engine child process and the local
// control channel (IPC) between the Go/Wails application and the Rust
// transfer engine.
//
// The IPC channel is control-plane only (commands, status events): it must
// never carry file payloads. Transfer bytes always flow over the USB4
// network socket directly between the two engines.
//
// Transport on Windows is a named pipe secured to the current user; on
// other platforms (development/tests) a local unix socket is used.
package engine

import (
	"encoding/json"
	"fmt"
	"time"
)

// ProtocolVersion of the Go<->engine control schema. Bump on breaking change.
const ProtocolVersion = 1

// maxFrame is the strict upper bound for one IPC JSON line. Manifests stay
// engine-side, so control messages are small; 4 MiB is generous.
const maxFrame = 4 << 20

// Request is a command sent from Go to the engine. Exactly one "type" is set.
type Request struct {
	Type string `json:"type"`

	// hello
	ClientVersion string `json:"client_version,omitempty"`

	// set_identity: display name for discovery announcements.
	DeviceName string `json:"device_name,omitempty"`

	// create_transfer: idempotency key (repeating with the same id must not
	// create a second job) and requested chunk window (1-8 in-flight chunks).
	RequestID    string `json:"request_id,omitempty"`
	WindowChunks uint32 `json:"window,omitempty"`

	// select_interface
	IfIndex int    `json:"if_index,omitempty"`
	LocalIP string `json:"local_ip,omitempty"`

	// start_service / peer / transfer control
	PeerFingerprint string   `json:"peer_fingerprint,omitempty"`
	JobID           string   `json:"job_id,omitempty"`
	Direction       string   `json:"direction,omitempty"` // send|receive
	SourceRoot      string   `json:"source_root,omitempty"`
	DestRoot        string   `json:"dest_root,omitempty"`
	IncludePaths    []string `json:"include_paths,omitempty"`
	ChunkSizeMiB    uint32   `json:"chunk_size_mib,omitempty"`
	ConflictPolicy  string   `json:"conflict_policy,omitempty"` // skip|rename|ask
	FileID          string   `json:"file_id,omitempty"`
	Policy          string   `json:"policy,omitempty"` // conflict answer: skip|rename|replace

	// benchmark
	BenchMode   string `json:"bench_mode,omitempty"` // hash|disk|network
	BenchSecond uint32 `json:"bench_seconds,omitempty"`

	// set_identity: DPAPI-decrypted device identity delivered to the engine
	// over the user-scoped control channel; held in memory only.
	IdentityCertPem string `json:"identity_cert_pem,omitempty"`
	IdentityKeyPem  string `json:"identity_key_pem,omitempty"`
}

// Event is one message from the engine to Go.
type Event struct {
	Type string `json:"type"`

	// hello_ack
	Proto         int    `json:"proto,omitempty"`
	EngineVersion string `json:"engine_version,omitempty"`
	OK            bool   `json:"ok,omitempty"`
	Reason        string `json:"reason,omitempty"`

	// status / interface
	IfIndex   int    `json:"if_index,omitempty"`
	LinkReady bool   `json:"link_ready,omitempty"`
	Listening bool   `json:"listening,omitempty"`
	Port      uint16 `json:"port,omitempty"`

	// peer_seen / pair_request / pair_result
	Fingerprint string `json:"fingerprint,omitempty"`
	DeviceName  string `json:"device_name,omitempty"`
	Addr        string `json:"addr,omitempty"`
	Paired      bool   `json:"paired,omitempty"`

	// job_added
	Job *JobInfo `json:"job,omitempty"`

	// job_progress
	JobID         string `json:"job_id,omitempty"`
	BytesTotal    uint64 `json:"bytes_total,omitempty"`
	BytesDone     uint64 `json:"bytes_done,omitempty"`
	BytesVerified uint64 `json:"bytes_verified,omitempty"`
	FilesDone     int    `json:"files_done,omitempty"`
	FilesTotal    int    `json:"files_total,omitempty"`
	CurrentFile   string `json:"current_file,omitempty"`

	// job_file / job_conflict
	FileID string `json:"file_id,omitempty"`
	Path   string `json:"path,omitempty"`
	State  string `json:"state,omitempty"`

	// benchmark_result
	BenchResult map[string]float64 `json:"bench_result,omitempty"`
}

// JobInfo summarizes a job when it is created engine-side.
type JobInfo struct {
	ID         string `json:"id"`
	Direction  string `json:"direction"`
	PeerName   string `json:"peer_name"`
	BytesTotal uint64 `json:"bytes_total"`
	FileCount  int    `json:"file_count"`
}

// Conn is the transport-agnostic control channel.
type Conn interface {
	// Send writes one JSON request line. It must be safe for concurrent use.
	Send(Request) error
	// Recv reads the next JSON event line, blocking. Returns error on EOF,
	// timeout, or protocol violation (oversized/undecodable frame).
	Recv() (Event, error)
	Close() error
}

// TimeoutError marks expected timeouts (used by handshake code paths).
type TimeoutError struct{ Op string }

func (e *TimeoutError) Error() string { return fmt.Sprintf("ipc: %s timed out", e.Op) }

// RecvWithTimeout waits for one event, returning a TimeoutError after d.
func RecvWithTimeout(c Conn, d time.Duration) (Event, error) {
	type result struct {
		ev  Event
		err error
	}
	ch := make(chan result, 1)
	go func() {
		ev, err := c.Recv()
		ch <- result{ev, err}
	}()
	select {
	case r := <-ch:
		return r.ev, r.err
	case <-time.After(d):
		return Event{}, &TimeoutError{Op: "recv"}
	}
}

// decodeFrame validates size bounds and decodes one JSON line.
func decodeFrame(line []byte) (Event, error) {
	if len(line) == 0 {
		return Event{}, fmt.Errorf("ipc: empty frame")
	}
	if len(line) > maxFrame {
		return Event{}, fmt.Errorf("ipc: frame exceeds %d bytes", maxFrame)
	}
	var ev Event
	if err := json.Unmarshal(line, &ev); err != nil {
		return Event{}, fmt.Errorf("ipc: bad frame: %w", err)
	}
	if ev.Type == "" {
		return Event{}, fmt.Errorf("ipc: frame without type")
	}
	return ev, nil
}

// encodeFrame marshals one request to a JSON line (no trailing newline).
func encodeFrame(r Request) ([]byte, error) {
	if r.Type == "" {
		return nil, fmt.Errorf("ipc: request without type")
	}
	b, err := json.Marshal(r)
	if err != nil {
		return nil, err
	}
	if len(b) > maxFrame {
		return nil, fmt.Errorf("ipc: request exceeds %d bytes", maxFrame)
	}
	return b, nil
}
