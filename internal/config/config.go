// Package config stores per-user settings. On Windows the canonical
// location is %LocalAppData%\RUSBT\ (per-user AppData, brief §7); portable
// mode (--portable) keeps data beside the executable instead.
package config

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
)

// ConflictPolicy controls destination-collision behavior. "ask" pauses the
// job and requests a decision from the user; Replace always requires
// explicit confirmation (never silent overwrite).
type ConflictPolicy string

const (
	ConflictAsk    ConflictPolicy = "ask"
	ConflictSkip   ConflictPolicy = "skip"
	ConflictRename ConflictPolicy = "rename"
)

// PerformanceMode selects resource usage. "balanced" reserves CPU/disk head
// room for the OS and UI; "maximum" pushes throughput and may raise CPU,
// disk and thermal load (user-selected only).
type PerformanceMode string

const (
	PerfBalanced PerformanceMode = "balanced"
	PerfMaximum  PerformanceMode = "maximum"
)

// Settings is the persisted user configuration.
type Settings struct {
	DeviceName      string          `json:"device_name"`
	DestinationRoot string          `json:"destination_root,omitempty"`
	ChunkSizeMiB    uint32          `json:"chunk_size_mib"`
	ConflictPolicy  ConflictPolicy  `json:"conflict_policy"`
	PerformanceMode PerformanceMode `json:"performance_mode"`
	MinimizeToTray  bool            `json:"minimize_to_tray"`
	BridgeProfiles  []string        `json:"bridge_profiles,omitempty"`
	RehashOnResume  bool            `json:"rehash_on_resume"`
}

// DefaultSettings returns the conservative defaults (brief §5/§17.5-6).
func DefaultSettings() Settings {
	return Settings{
		DeviceName:      "",
		ChunkSizeMiB:    4,
		ConflictPolicy:  ConflictAsk,
		PerformanceMode: PerfBalanced,
		RehashOnResume:  true,
	}
}

// DataDir returns the per-user data root. portable=true keeps everything
// beside the executable; otherwise %LocalAppData%\RUSBT.
func DataDir(portable bool) string {
	if portable {
		if exe, err := os.Executable(); err == nil {
			return filepath.Join(filepath.Dir(exe), "rusbt-data")
		}
	}
	if base := os.Getenv("LOCALAPPDATA"); base != "" {
		return filepath.Join(base, "RUSBT")
	}
	home, err := os.UserHomeDir()
	if err != nil {
		return ".rusbt"
	}
	return filepath.Join(home, "AppData", "Local", "RUSBT")
}

func sanitizeSegment(s string) string {
	s = strings.TrimSpace(s)
	if s == "" {
		return s
	}
	// Strip characters that are unsafe in Windows file names.
	repl := strings.NewReplacer("<", "", ">", "", ":", "", `"`, "", "/", "", "\\", "", "|", "", "?", "", "*", "")
	return repl.Replace(s)
}

// Load reads settings.json, falling back to defaults. A corrupt file never
// crashes the app; defaults win and the file is kept for inspection.
func Load(dir string) Settings {
	s := DefaultSettings()
	b, err := os.ReadFile(filepath.Join(dir, "settings.json"))
	if err != nil {
		return s
	}
	if err := json.Unmarshal(b, &s); err != nil {
		return DefaultSettings()
	}
	s.DeviceName = sanitizeSegment(s.DeviceName)
	return s
}

// Save atomically persists settings.
func Save(dir string, s Settings) error {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	b, err := json.MarshalIndent(s, "", "  ")
	if err != nil {
		return err
	}
	tmp := filepath.Join(dir, "settings.json.tmp")
	if err := os.WriteFile(tmp, b, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, filepath.Join(dir, "settings.json"))
}
