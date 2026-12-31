//go:build !windows

package engine

import (
	"crypto/sha256"
	"encoding/hex"
	"os"
	"path/filepath"
	"syscall"
)

// dial opens the platform control-channel endpoint.
func dial(pipe string) (Conn, error) { return DialUnix(pipe) }

// hideWindowAttr is Windows-only console suppression; nil elsewhere.
func hideWindowAttr() *syscall.SysProcAttr { return nil }

// userTag builds a short stable per-user identifier for socket names.
func userTag() string {
	sum := sha256.Sum256([]byte("rusbt-sock\x00" + os.TempDir()))
	return hex.EncodeToString(sum[:4])
}

// EnginePipeName returns the control-channel endpoint for this user.
// On non-Windows platforms this is a unix socket in the temp directory
// (development and hosted tests only; production targets are Windows).
func EnginePipeName(userKey string) string {
	sum := sha256.Sum256([]byte("rusbt-pipe\x00" + userKey))
	name := hex.EncodeToString(sum[:6])
	return filepath.Join(os.TempDir(), "rusbt-"+name+"-ctl.sock")
}
