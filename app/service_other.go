//go:build !windows

package app

// wirePlatformNotifications is Windows-specific; other platforms rely on
// the periodic reconciliation scan only.
func (s *AppService) wirePlatformNotifications() {}

func (s *AppService) shutdownPlatformNotifications() {}

// DiagnosticsReport returns the plain scan report on non-Windows (dev).
func (s *AppService) DiagnosticsReport() map[string]any {
	return map[string]any{
		"scan":     s.GetDiagnostics(),
		"portable": s.portable,
	}
}
