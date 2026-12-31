package classify

import (
	"strings"
	"testing"
)

// FuzzClassify: classification must never panic on adversarial facts and
// must never produce a candidate verdict without a primary identifier.
func FuzzClassify(f *testing.F) {
	f.Add("usb4p2pnetadapter", "USB4\\USB4NET", "desc", uint32(6), true)
	f.Add("", "", "", uint32(71), false)
	f.Fuzz(func(t *testing.T, service, compat, desc string, ifType uint32, linkLocal bool) {
		v := Classify(AdapterFacts{
			ServiceName:      service,
			Description:      desc,
			CompatibleIDs:    []string{compat},
			IfType:           ifType,
			HasIPv4LinkLocal: linkLocal,
		})
		if v.Candidate && ifType == 71 {
			t.Fatalf("Wi-Fi must never be a candidate: %+v", v)
		}
		if v.Candidate && ifType == 24 {
			t.Fatalf("loopback must never be a candidate: %+v", v)
		}
		if v.Candidate {
			primary := len(service) > 0 && strings.EqualFold(service, ServiceUSB4P2PNetAdapter) ||
				anyPrefix([]string{compat}, CompatIDUSB4Net) ||
				anyPrefix([]string{compat}, "usb4\\")
			tb := strings.EqualFold(service, ServiceThunderboltBridge) || strings.EqualFold(service, ServiceThunderboltBridgeAlt)
			if !primary && !tb {
				// bridge-cable profiles need an explicitly enabled pattern
				// which the fuzzer never provides.
				t.Fatalf("candidate verdict without a primary identifier: %+v", v)
			}
		}
	})
}
