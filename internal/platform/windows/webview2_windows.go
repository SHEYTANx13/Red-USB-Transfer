//go:build windows

package windows

import (
	"golang.org/x/sys/windows/registry"
)

// WebView2 runtime detection: the evergreen WebView2 runtime installs under
// EdgeUpdate Clients with its product GUID. Wails requires it on Windows;
// when missing we surface an actionable message instead of pretending the
// runtime is embedded (brief §7).
const webview2GUID = `{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}`

// WebView2Status returns (installed, version, recovery hint).
func WebView2Status() (bool, string, string) {
	const recover = "Install the Microsoft Edge WebView2 Runtime from https://developer.microsoft.com/microsoft-edge/webview2/ (or a Microsoft-distributed installer) and restart RUSBT."
	for _, path := range []string{
		`SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\` + webview2GUID,
		`SOFTWARE\Microsoft\EdgeUpdate\Clients\` + webview2GUID,
	} {
		k, err := registry.OpenKey(registry.LOCAL_MACHINE, path, registry.QUERY_VALUE)
		if err != nil {
			continue
		}
		pv, _, err := k.GetStringValue("pv")
		_ = k.Close()
		if err == nil && pv != "" {
			return true, pv, ""
		}
	}
	return false, "", recover
}
