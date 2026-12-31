package state

import "fmt"

// LinkState is the connection state machine of RUSBT (brief §4).
type LinkState string

const (
	StateDisconnected    LinkState = "DISCONNECTED"
	StateLinkPresent     LinkState = "LINK_PRESENT"
	StateLinkReady       LinkState = "LINK_READY"
	StatePeerDiscovered  LinkState = "PEER_DISCOVERED"
	StatePairingRequired LinkState = "PAIRING_REQUIRED"
	StatePaired          LinkState = "PAIRED"
	StateTransferring    LinkState = "TRANSFERRING"
	StateInterrupted     LinkState = "INTERRUPTED"
)

// LinkEvent drives transitions. Each event carries the evidence that earned it;
// the machine never advances on guesses.
type LinkEvent string

const (
	EvAdapterAppeared      LinkEvent = "adapter_appeared" // supported candidate interface seen (no usable address yet)
	EvAdapterRemoved       LinkEvent = "adapter_removed"  // interface gone
	EvAddressReady         LinkEvent = "address_ready"    // operational + usable link-local address
	EvAddressLost          LinkEvent = "address_lost"
	EvPeerFound            LinkEvent = "peer_found" // RUSBT endpoint answered on this exact interface
	EvPeerLost             LinkEvent = "peer_lost"
	EvPairingNeeded        LinkEvent = "pairing_needed"
	EvPairingComplete      LinkEvent = "pairing_complete"
	EvSessionAuthenticated LinkEvent = "session_authenticated"
	EvSessionClosed        LinkEvent = "session_closed"
	EvTransferStarted      LinkEvent = "transfer_started"
	EvTransfersIdle        LinkEvent = "transfers_idle"
)

// Transition applies one event to the current state and returns the new state.
// Unknown/unapplicable events keep the current state (no crash, no lie).
func Transition(cur LinkState, ev LinkEvent) LinkState {
	switch ev {
	case EvAdapterAppeared:
		switch cur {
		case StateDisconnected, StateInterrupted:
			return StateLinkPresent
		}
	case EvAdapterRemoved:
		// A cable removal always drops to DISCONNECTED; resumable state is
		// retained by the engine journal, but the link is gone.
		return StateDisconnected
	case EvAddressReady:
		if cur == StateLinkPresent {
			return StateLinkReady
		}
	case EvAddressLost:
		if cur == StateLinkReady || cur == StatePeerDiscovered || cur == StatePairingRequired ||
			cur == StatePaired || cur == StateTransferring {
			return StateLinkPresent
		}
	case EvPeerFound:
		if cur == StateLinkReady {
			return StatePairingRequired // trust decided by pairing store; UI shows pairing if unpaired
		}
		if cur == StatePairingRequired {
			return StatePairingRequired
		}
	case EvPairingNeeded:
		if cur == StateLinkReady || cur == StatePeerDiscovered {
			return StatePairingRequired
		}
	case EvPairingComplete:
		if cur == StatePairingRequired {
			return StatePaired
		}
	case EvSessionAuthenticated:
		switch cur {
		case StateLinkReady, StatePeerDiscovered, StatePairingRequired:
			return StatePaired
		case StateInterrupted:
			return StatePaired // same paired peer re-authenticated after reconnect
		}
	case EvSessionClosed:
		switch cur {
		case StatePaired:
			return StateLinkReady
		case StateTransferring:
			return StateInterrupted
		}
	case EvPeerLost:
		switch cur {
		case StatePairingRequired, StatePaired, StateTransferring:
			return StateLinkReady
		}
	case EvTransferStarted:
		if cur == StatePaired {
			return StateTransferring
		}
	case EvTransfersIdle:
		if cur == StateTransferring {
			return StatePaired
		}
	}
	return cur
}

// Describe returns the user-facing semantics of a state. No fabricated speed.
func Describe(s LinkState) string {
	switch s {
	case StateDisconnected:
		return "No supported direct USB link found."
	case StateLinkPresent:
		return "Supported USB4/Thunderbolt network interface appeared, but the link is not operational yet (no usable address)."
	case StateLinkReady:
		return "Direct-link interface is operational with a usable address. Looking for the RUSBT peer on this interface only."
	case StatePeerDiscovered:
		return "RUSBT endpoint answered on this interface."
	case StatePairingRequired:
		return "Peer found but not yet trusted. Pairing required."
	case StatePaired:
		return "Paired and ready. Transfers run over this interface only."
	case StateTransferring:
		return "Transfer in progress over the direct link."
	case StateInterrupted:
		return "Link/session lost. Completed checkpoints are retained and resumable."
	default:
		return fmt.Sprintf("Unknown state %s", s)
	}
}
