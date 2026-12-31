//go:build windows

package engine

import (
	"crypto/sha256"
	"encoding/hex"
	"os"
	"syscall"

	"golang.org/x/sys/windows"
)

// dial opens the platform control-channel endpoint.
func dial(pipe string) (Conn, error) { return DialPipe(pipe) }

// hideWindowAttr suppresses a console window for the engine child.
func hideWindowAttr() *syscall.SysProcAttr {
	return &syscall.SysProcAttr{
		CreationFlags: windows.CREATE_NO_WINDOW,
	}
}

// userTag builds a short stable per-user identifier for endpoint names.
func userTag() string {
	key := os.Getenv("USERDOMAIN") + `\` + os.Getenv("USERNAME")
	sum := sha256.Sum256([]byte("rusbt-sock\x00" + key))
	return hex.EncodeToString(sum[:4])
}
