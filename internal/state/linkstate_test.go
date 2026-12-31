package state

import "testing"

func TestHappyPath(t *testing.T) {
	s := StateDisconnected
	steps := []struct {
		ev   LinkEvent
		want LinkState
	}{
		{EvAdapterAppeared, StateLinkPresent},
		{EvAddressReady, StateLinkReady},
		{EvPairingNeeded, StatePairingRequired},
		{EvPairingComplete, StatePaired},
		{EvTransferStarted, StateTransferring},
		{EvTransfersIdle, StatePaired},
	}
	for _, st := range steps {
		got := Transition(s, st.ev)
		if got != st.want {
			t.Fatalf("%v from %v: got %v want %v", st.ev, s, got, st.want)
		}
		s = got
	}
}

func TestCableRemovalAlwaysDisconnects(t *testing.T) {
	for _, s := range []LinkState{StateLinkPresent, StateLinkReady, StatePeerDiscovered,
		StatePairingRequired, StatePaired, StateTransferring, StateInterrupted} {
		if got := Transition(s, EvAdapterRemoved); got != StateDisconnected {
			t.Fatalf("from %v: adapter_removed must yield DISCONNECTED, got %v", s, got)
		}
	}
}

func TestAuthenticatedSessionFromReady(t *testing.T) {
	if got := Transition(StateLinkReady, EvSessionAuthenticated); got != StatePaired {
		t.Fatalf("got %v", got)
	}
	// Peer answered but is unpaired -> pairing required, never auto-trust.
	if got := Transition(StateLinkReady, EvPeerFound); got != StatePairingRequired {
		t.Fatalf("peer found must require pairing, got %v", got)
	}
}

func TestInterruptedAndResume(t *testing.T) {
	s := Transition(StateTransferring, EvSessionClosed)
	if s != StateInterrupted {
		t.Fatalf("want INTERRUPTED, got %v", s)
	}
	// Same paired peer re-authenticates after replug.
	s = Transition(s, EvAdapterRemoved) // replug path
	s = Transition(s, EvAdapterAppeared)
	s = Transition(s, EvAddressReady)
	s = Transition(s, EvSessionAuthenticated)
	if s != StatePaired {
		t.Fatalf("want PAIRED after re-auth, got %v", s)
	}
}

func TestNoFalseAdvance(t *testing.T) {
	// Address-ready without a link-present must not advance.
	if got := Transition(StateDisconnected, EvAddressReady); got != StateDisconnected {
		t.Fatalf("got %v", got)
	}
	// Transfers cannot start from an unpaired state.
	if got := Transition(StatePairingRequired, EvTransferStarted); got != StatePairingRequired {
		t.Fatalf("got %v", got)
	}
	// Session close while idle does nothing drastic.
	if got := Transition(StateLinkPresent, EvSessionClosed); got != StateLinkPresent {
		t.Fatalf("got %v", got)
	}
}
