package classify

import "testing"

func TestClassifyUSB4ByService(t *testing.T) {
	f := AdapterFacts{ServiceName: "USB4P2PNetAdapter", IfType: 6, HasIPv4LinkLocal: true, FriendlyName: "Ethernet 3"}
	v := Classify(f)
	if !v.Candidate || v.Kind != KindUSB4Net {
		t.Fatalf("want usb4net candidate, got %+v", v)
	}
}

func TestClassifyUSB4ByCompatibleID(t *testing.T) {
	f := AdapterFacts{
		ServiceName: "usb4p2p", IfType: 6, HasIPv4LinkLocal: false,
		CompatibleIDs: []string{`USB4\USB4NET`, `PCI\VEN_8086`},
	}
	v := Classify(f)
	if !v.Candidate || v.Kind != KindUSB4Net {
		t.Fatalf("want usb4net candidate via compatible ID, got %+v", v)
	}
}

func TestClassifyThunderboltBridge(t *testing.T) {
	f := AdapterFacts{ServiceName: "ThunderboltNetworking", IfType: 6, HasIPv4LinkLocal: true}
	v := Classify(f)
	if !v.Candidate || v.Kind != KindThunderboltBridge {
		t.Fatalf("want thunderbolt-bridge candidate, got %+v", v)
	}
}

func TestClassifyOrdinaryNICRejected(t *testing.T) {
	f := AdapterFacts{ServiceName: "e2f68", Description: "Intel(R) Ethernet Connection", IfType: 6, HasIPv4LinkLocal: false}
	v := Classify(f)
	if v.Candidate {
		t.Fatalf("ordinary NIC must not be a candidate: %+v", v)
	}
	if v.Kind != KindOrdinary {
		t.Fatalf("want ordinary, got %s", v.Kind)
	}
}

func TestClassifyLinkLocalAloneInsufficient(t *testing.T) {
	f := AdapterFacts{ServiceName: "rndis", Description: "USB Ethernet Gadget", IfType: 6, HasIPv4LinkLocal: true}
	v := Classify(f)
	if v.Candidate {
		t.Fatalf("USB Ethernet gadget with 169.254 must not be a candidate: %+v", v)
	}
	found := false
	for _, r := range v.Reasons {
		if len(r) > 0 && r[:4] == "NOTE" {
			found = true
		}
	}
	if !found {
		t.Fatalf("expected explicit note about 169.254 insufficiency, got %+v", v)
	}
}

func TestClassifyWiFiRejected(t *testing.T) {
	f := AdapterFacts{ServiceName: "USB4P2PNetAdapter", IfType: 71, HasIPv4LinkLocal: true}
	v := Classify(f)
	if v.Candidate {
		t.Fatalf("Wi-Fi must never be a candidate: %+v", v)
	}
}

func TestClassifyLoopbackRejected(t *testing.T) {
	f := AdapterFacts{ServiceName: "USB4P2PNetAdapter", IfType: 24, HasIPv4LinkLocal: true}
	v := Classify(f)
	if v.Candidate {
		t.Fatalf("loopback must never be a candidate: %+v", v)
	}
}

func TestClassifyBridgeCableOptIn(t *testing.T) {
	f := AdapterFacts{ServiceName: "usbnic", Description: "Plugable USB-C Transfer Adapter", IfType: 6, HasIPv4LinkLocal: true}
	v := Classify(f)
	if v.Candidate {
		t.Fatalf("bridge cable without enabled profile must be rejected: %+v", v)
	}
	f.BridgeProfilesEnabled = []string{"transfer adapter"}
	v = Classify(f)
	if !v.Candidate || v.Kind != KindBridgeCable {
		t.Fatalf("want bridge-cable candidate when profile enabled, got %+v", v)
	}
}

func TestClassifyUSB4DescriptionOnlyNotEnough(t *testing.T) {
	f := AdapterFacts{ServiceName: "e2f68", Description: "Fake USB4Something NIC", IfType: 6}
	v := Classify(f)
	if v.Candidate {
		t.Fatalf("description-only USB4 mention must not classify: %+v", v)
	}
	noted := false
	for _, r := range v.Reasons {
		if len(r) > 0 && r[:4] == "NOTE" {
			noted = true
		}
	}
	if !noted {
		t.Fatalf("expected evidence note, got %+v", v)
	}
}
