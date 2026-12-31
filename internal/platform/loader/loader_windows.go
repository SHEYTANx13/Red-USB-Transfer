//go:build windows

// Package loader selects the platform implementation used by the
// application entry point and the --diagnostics tool.
package loader

import (
	"rusbt/internal/linkscan"
	win "rusbt/internal/platform/windows"
)

// NewProvider returns the Windows link-scan provider.
func NewProvider(bridgeProfiles []string) linkscan.Provider {
	return &win.Provider{BridgeProfiles: bridgeProfiles}
}

// ScanOnce performs a single enumeration + classification pass.
func ScanOnce(bridgeProfiles []string) (*linkscan.ScanReport, error) {
	return win.ScanOnce(bridgeProfiles)
}

// ExtraDiagnostics adds Windows-specific checks (WebView2 runtime).
func ExtraDiagnostics() map[string]any {
	installed, version, hint := win.WebView2Status()
	return map[string]any{
		"webview2_installed": installed,
		"webview2_version":   version,
		"webview2_hint":      hint,
	}
}
