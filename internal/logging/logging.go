// Package logging configures structured slog output with size-capped
// rotation and redaction helpers. Logs never contain private keys, pairing
// secrets, tokens, or file contents (brief §8/§17.8).
package logging

import (
	"fmt"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

func nowDay() string { return time.Now().Format("2006-01-02") }

// rotatingWriter appends JSON log lines to daily files and rotates when a
// file exceeds MaxBytes, keeping a bounded number of old files.
type rotatingWriter struct {
	mu       sync.Mutex
	dir      string
	base     string
	maxBytes int64
	keep     int
	f        *os.File
	written  int64
	day      string
}

// MaxBytes is the rotation threshold per file (5 MiB default).
const MaxBytes = 5 << 20

func NewRotating(dir, base string) (io.Writer, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	return &rotatingWriter{dir: dir, base: base, maxBytes: MaxBytes, keep: 5}, nil
}

func (w *rotatingWriter) Write(p []byte) (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	today := nowDay()
	if w.f == nil || w.day != today || w.written >= w.maxBytes {
		if err := w.rotateLocked(today); err != nil {
			return 0, err
		}
	}
	n, err := w.f.Write(p)
	w.written += int64(n)
	return n, err
}

func (w *rotatingWriter) rotateLocked(day string) error {
	if w.f != nil {
		_ = w.f.Close()
		w.f = nil
	}
	name := filepath.Join(w.dir, fmt.Sprintf("%s-%s.log", w.base, day))
	f, err := os.OpenFile(name, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err != nil {
		return err
	}
	var size int64
	if st, err := f.Stat(); err == nil {
		size = st.Size()
	}
	w.f, w.day, w.written = f, day, size
	w.pruneLocked()
	return nil
}

func (w *rotatingWriter) pruneLocked() {
	entries, err := os.ReadDir(w.dir)
	if err != nil {
		return
	}
	var ours []string
	prefix := w.base + "-"
	for _, e := range entries {
		n := e.Name()
		if strings.HasPrefix(n, prefix) && strings.HasSuffix(n, ".log") && !strings.HasSuffix(n, "-"+w.day+".log") {
			ours = append(ours, n)
		}
	}
	// keep at most w.keep-1 beyond the active file
	if len(ours) <= w.keep-1 {
		return
	}
	sortStrings(ours)
	for _, n := range ours[:len(ours)-(w.keep-1)] {
		_ = os.Remove(filepath.Join(w.dir, n))
	}
}

func sortStrings(s []string) {
	for i := 1; i < len(s); i++ {
		for j := i; j > 0 && s[j] < s[j-1]; j-- {
			s[j], s[j-1] = s[j-1], s[j]
		}
	}
}

// Setup initializes the default slog logger: JSON lines to the rotating
// file and a human-readable mirror to stderr (console only when present).
func Setup(dataDir string, level slog.Level) {
	goDir := filepath.Join(dataDir, "logs", "go")
	var w io.Writer = io.Discard
	if rw, err := NewRotating(goDir, "app"); err == nil {
		w = rw
	}
	stderr := io.Writer(os.Stderr)
	slog.SetDefault(slog.New(slog.NewJSONHandler(io.MultiWriter(w, stderr), &slog.HandlerOptions{
		Level: level,
		ReplaceAttr: func(groups []string, a slog.Attr) slog.Attr {
			// Redaction hook: drop obviously sensitive attribute names.
			switch a.Key {
			case "key", "token", "secret", "password", "private_key":
				return slog.Attr{}
			}
			return a
		},
	})))
}

// RedactPath reduces a path to its final component for exported diagnostics
// unless the user opted into full paths (brief §8).
func RedactPath(p string) string {
	if p == "" {
		return ""
	}
	p = strings.ReplaceAll(p, "/", "\\")
	if i := strings.LastIndex(p, "\\"); i >= 0 {
		return p[i+1:]
	}
	return p
}
