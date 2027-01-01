//go:build windows

package app

import (
	"rusbt/internal/platform/windows"
)

// platformNotifications owns the OS notification handles while the app runs.
var platformNotifications *windows.NotificationSet

// wirePlatformNotifications bridges Windows PnP/IP change notifications to
// the scanner trigger. Handles are unregistered in ServiceShutdown.
func (s *AppService) wirePlatformNotifications() {
	ns, err := windows.RegisterNotifications()
	if err != nil {
		s.logger.Warn("device notifications unavailable; periodic reconciliation remains active", "err", err)
		return
	}
	platformNotifications = ns
	go func() {
		for {
			select {
			case <-s.rootCtx.Done():
				return
			case <-ns.CMEvents:
				s.scanner.Trigger()
			case <-ns.IPEvents:
				s.scanner.Trigger()
			}
		}
	}()
}

// shutdownPlatformNotifications releases OS handles (Windows only).
func (s *AppService) shutdownPlatformNotifications() {
	if platformNotifications != nil {
		platformNotifications.Unregister()
		platformNotifications = nil
	}
}

// DiagnosticsReport adds Windows-specific checks (WebView2 runtime, adapter
// correlation) to the plain scan report.
func (s *AppService) DiagnosticsReport() map[string]any {
	return map[string]any{
		"scan":     s.GetDiagnostics(),
		"webview2": webview2StatusMap(),
		"portable": s.portable,
	}
}

func webview2StatusMap() map[string]any {
	installed, version, hint := windows.WebView2Status()
	return map[string]any{"installed": installed, "version": version, "hint": hint}
}
