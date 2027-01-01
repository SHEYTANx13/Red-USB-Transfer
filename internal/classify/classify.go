// Package classify implements multi-signal classification of Windows network
// adapters into direct-USB-link candidate classes.
//
// Classification is deliberately conservative: a verdict of "candidate" only
// means the interface *may* be a supported PC-to-PC direct link. It must be
// confirmed by an interface-bound peer handshake before RUSBT treats it as
// usable. A 169.254.0.0/16 address alone is never sufficient evidence.
//
// Signals used (in priority order), per the RUSBT brief §3.C/§4 and Microsoft
// "USB4 interdomain connections" documentation:
//  1. Driver service name of the underlying PnP device (primary).
//     The Windows 11 USB4 connection manager exposes the host-to-host virtual
//     network adapter via USB4P2PNetAdapter.sys.
//  2. PnP hardware/compatible IDs (primary). The documented compatible ID for
//     the USB4 inter-domain adapter is "USB4\USB4NET" (hardware IDs are under
//     the "USB4\" enumerator).
//  3. Thunderbolt networking bridge driver service (secondary profile).
//  4. Description/friendly-name heuristics (weak; recorded as evidence only).
//  5. Interface type, operational state and addressing (sanity constraints).
package classify

import "strings"

// AdapterKind is the classified class of a network interface.
type AdapterKind string

const (
	// KindUSB4Net is the Windows 11 USB4 inter-domain (USB4NET) adapter.
	KindUSB4Net AdapterKind = "usb4net"
	// KindThunderboltBridge is a Thunderbolt networking bridge adapter.
	KindThunderboltBridge AdapterKind = "thunderbolt-bridge"
	// KindBridgeCable is an active USB transfer cable that exposed a standard
	// network interface. Only treated as a candidate when the user has
	// explicitly enabled the corresponding compatibility profile.
	KindBridgeCable AdapterKind = "bridge-cable"
	// KindOrdinary is any other network interface (Ethernet NIC, Wi-Fi, VPN,
	// generic USB Ethernet adapters, loopback, ...).
	KindOrdinary AdapterKind = "ordinary"
)

// Candidate states whether the class may carry a supported PC-to-PC link.
func (k AdapterKind) Candidate() bool {
	return k == KindUSB4Net || k == KindThunderboltBridge || k == KindBridgeCable
}

// Well-known primary identifiers. USB4P2PNetAdapter.sys is the Microsoft
// in-box driver for the USB4 inter-domain network adapter (Windows 11 USB4
// connection manager). "USB4\USB4NET" is the compatible ID Microsoft
// documents for the adapter (also the ID MDM policy uses to block it).
const (
	ServiceUSB4P2PNetAdapter    = "usb4p2pnetadapter"
	CompatIDUSB4Net             = "usb4\\usb4net"
	ServiceThunderboltBridge    = "thunderboltbridge"     // service name when OEM installs it as such
	ServiceThunderboltBridgeAlt = "thunderboltnetworking" // "Thunderbolt Networking" driver service
)

// AdapterFacts is the collected evidence for one network interface. Facts are
// gathered by the platform layer (Windows registry, IP Helper, SetupAPI/CM)
// and by the peer handshake result; classification itself is pure.
type AdapterFacts struct {
	InterfaceIndex   int
	AdapterGUID      string // NetCfgInstanceId ({GUID} of the adapter binding)
	FriendlyName     string
	Description      string
	IfType           uint32
	OperStatus       uint32
	HasIPv4LinkLocal bool
	// LocalIPv4 is the actual IPv4 link-local address string (169.254/16)
	// when HasIPv4LinkLocal; the transfer engine binds to it exactly.
	LocalIPv4     string
	ServiceName   string
	DriverDesc    string
	HardwareIDs   []string
	CompatibleIDs []string
	// BridgeProfilesEnabled lists user-enabled compatibility profiles for
	// active bridge cables, e.g. by vendor prefix of DriverDesc.
	BridgeProfilesEnabled []string
}

// Verdict is the classification result with a diagnostic evidence trail.
type Verdict struct {
	Kind      AdapterKind
	Candidate bool
	Reasons   []string
}

func anyPrefix(ids []string, lowerPrefix string) bool {
	for _, id := range ids {
		if strings.HasPrefix(strings.ToLower(id), lowerPrefix) {
			return true
		}
	}
	return false
}

func anyContains(list []string, substr string) bool {
	for _, s := range list {
		if strings.Contains(strings.ToLower(s), substr) {
			return true
		}
	}
	return false
}

// Classify returns the verdict for one adapter. It never fabricates speed or
// readiness; "candidate" only means "worth probing for a RUSBT peer".
func Classify(f AdapterFacts) Verdict {
	v := Verdict{Kind: KindOrdinary}
	svc := strings.ToLower(f.ServiceName)

	// Primary signal 1: documented USB4 inter-domain adapter driver.
	if svc == ServiceUSB4P2PNetAdapter {
		v.Kind = KindUSB4Net
		v.Reasons = append(v.Reasons, "driver service matches USB4P2PNetAdapter.sys (Windows 11 USB4 inter-domain adapter)")
	}
	// Primary signal 2: documented compatible ID / USB4 enumerator.
	if anyPrefix(f.CompatibleIDs, CompatIDUSB4Net) || anyPrefix(f.HardwareIDs, "usb4\\") {
		if v.Kind == KindOrdinary {
			v.Kind = KindUSB4Net
		}
		if anyPrefix(f.CompatibleIDs, CompatIDUSB4Net) {
			v.Reasons = append(v.Reasons, `compatible ID "USB4\USB4NET" (Microsoft documented)`)
		} else {
			v.Reasons = append(v.Reasons, `PnP hardware ID under "USB4\" enumerator`)
		}
	}
	// Secondary profile: Thunderbolt networking bridge.
	if svc == ServiceThunderboltBridge || svc == ServiceThunderboltBridgeAlt {
		if v.Kind == KindOrdinary {
			v.Kind = KindThunderboltBridge
			v.Reasons = append(v.Reasons, "driver service matches a Thunderbolt networking bridge profile")
		}
	}
	// Explicitly enabled bridge-cable compatibility profiles.
	for _, p := range f.BridgeProfilesEnabled {
		p = strings.ToLower(p)
		if p != "" && (strings.Contains(strings.ToLower(f.DriverDesc), p) || strings.Contains(strings.ToLower(f.Description), p)) {
			if v.Kind == KindOrdinary {
				v.Kind = KindBridgeCable
				v.Reasons = append(v.Reasons, "matches user-enabled bridge-cable profile: "+p)
			}
			break
		}
	}

	// Weak signals recorded as evidence only; never sufficient on their own.
	if anyContains([]string{f.Description, f.FriendlyName}, "usb4") && v.Kind != KindUSB4Net {
		v.Reasons = append(v.Reasons, "NOTE: description mentions USB4 but no primary identifier matched — not classified as USB4NET")
	}

	switch v.Kind {
	case KindUSB4Net, KindThunderboltBridge, KindBridgeCable:
		// Sanity constraints for a usable candidate.
		if f.IfType == 24 { // loopback
			v.Candidate = false
			v.Reasons = append(v.Reasons, "rejected: loopback interface")
		} else if f.IfType == 71 { // Wi-Fi (ieee80211)
			v.Candidate = false
			v.Reasons = append(v.Reasons, "rejected: Wi-Fi interface is not a direct USB link")
		} else {
			v.Candidate = true
			if f.HasIPv4LinkLocal {
				v.Reasons = append(v.Reasons, "has IPv4 link-local address (169.254/16)")
			} else {
				v.Reasons = append(v.Reasons, "no usable IPv4 link-local address yet; waiting for address")
			}
			v.Reasons = append(v.Reasons, "candidate only — requires interface-bound peer handshake before use")
		}
	default:
		v.Reasons = append(v.Reasons, "no USB4/Thunderbolt/bridge-cable identifier matched")
		if f.HasIPv4LinkLocal {
			v.Reasons = append(v.Reasons, "NOTE: 169.254/16 address alone is never sufficient evidence of a USB link")
		}
	}
	return v
}
