//go:build windows

package windows

import (
	"rusbt/internal/classify"
	"rusbt/internal/linkscan"
)

// Provider implements linkscan.Provider on Windows. Enumeration is
// read-only: GetAdaptersAddresses + SetupAPI/registry correlation. The
// optional BridgeProfiles parameter lets users enable bridge-cable
// compatibility profiles explicitly (never enabled by default).
type Provider struct {
	BridgeProfiles []string
}

// Enumerate returns classification facts for all present adapters.
func (p *Provider) Enumerate() ([]classify.AdapterFacts, error) {
	facts, err := enumerateAdapters()
	if err != nil {
		return nil, err
	}
	for i := range facts {
		facts[i].BridgeProfilesEnabled = p.BridgeProfiles
	}
	return facts, nil
}

// NotificationSet groups the OS notification handles owned by the app.
type NotificationSet struct {
	cmHandle uintptr
	ipHandle uintptr
	CMEvents <-chan struct{}
	IPEvents <-chan struct{}
}

// RegisterNotifications registers PnP + IP change notifications. Callers
// must Unregister on shutdown (brief §3.C).
func RegisterNotifications() (*NotificationSet, error) {
	ns := &NotificationSet{}
	h, ch, err := RegisterDeviceNotifications()
	if err != nil {
		return nil, err
	}
	ns.cmHandle = h
	ns.CMEvents = ch
	h2, ch2, err := RegisterIpInterfaceNotifications()
	if err != nil {
		UnregisterDeviceNotifications(ns.cmHandle)
		return nil, err
	}
	ns.ipHandle = h2
	ns.IPEvents = ch2
	return ns, nil
}

// Unregister releases all notification handles.
func (ns *NotificationSet) Unregister() {
	UnregisterDeviceNotifications(ns.cmHandle)
	UnregisterIpInterfaceNotifications(ns.ipHandle)
}

// ScanOnce performs a single enumeration (used for diagnostics output).
func ScanOnce(profiles []string) (*linkscan.ScanReport, error) {
	p := &Provider{BridgeProfiles: profiles}
	return linkscan.Scan(p)
}
