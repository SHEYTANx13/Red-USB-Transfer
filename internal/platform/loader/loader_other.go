//go:build !windows

// Package loader selects the platform implementation used by the
// application entry point and the --diagnostics tool. Non-Windows platforms
// are development targets: enumeration returns nothing and diagnostics say
// so plainly.
package loader

import (
	"fmt"
	"os"

	"rusbt/internal/classify"
	"rusbt/internal/linkscan"
)

// devProvider enumerates nothing on non-Windows (dev targets only).
type devProvider struct{ profiles []string }

func (d *devProvider) Enumerate() ([]classify.AdapterFacts, error) {
	return nil, nil
}

// NewProvider returns the dev provider on non-Windows.
func NewProvider(bridgeProfiles []string) linkscan.Provider {
	return &devProvider{profiles: bridgeProfiles}
}

// ScanOnce returns an empty report with an explicit dev-target note.
func ScanOnce(bridgeProfiles []string) (*linkscan.ScanReport, error) {
	rep, err := linkscan.Scan(&devProvider{profiles: bridgeProfiles})
	if err != nil {
		return nil, err
	}
	fmt.Fprintln(os.Stderr, "note: --diagnostics adapter enumeration requires Windows; this is a dev target")
	return rep, nil
}

// ExtraDiagnostics has nothing to add on non-Windows.
func ExtraDiagnostics() map[string]any { return nil }
