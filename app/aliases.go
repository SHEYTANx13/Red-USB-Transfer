package app

import (
	"rusbt/internal/state"
)

// Aliases keep the historical names for the service layer; the tested,
// platform-independent logic lives in internal/state.
type (
	Job       = state.Job
	JobState  = state.JobState
	LinkState = state.LinkState
	LinkEvent = state.LinkEvent
	Queue     = state.Queue
)

func NewQueue() *Queue { return state.NewQueue() }

const (
	JobQueued    = state.JobQueued
	JobRunning   = state.JobRunning
	JobPaused    = state.JobPaused
	JobVerifying = state.JobVerifying
	JobCompleted = state.JobCompleted
	JobFailed    = state.JobFailed
	JobCanceled  = state.JobCanceled
	JobConflict  = state.JobConflict

	StateDisconnected    = state.StateDisconnected
	StateLinkPresent     = state.StateLinkPresent
	StateLinkReady       = state.StateLinkReady
	StatePeerDiscovered  = state.StatePeerDiscovered
	StatePairingRequired = state.StatePairingRequired
	StatePaired          = state.StatePaired
	StateTransferring    = state.StateTransferring
	StateInterrupted     = state.StateInterrupted

	EvAdapterAppeared      = state.EvAdapterAppeared
	EvAdapterRemoved       = state.EvAdapterRemoved
	EvAddressReady         = state.EvAddressReady
	EvAddressLost          = state.EvAddressLost
	EvPeerFound            = state.EvPeerFound
	EvPeerLost             = state.EvPeerLost
	EvPairingNeeded        = state.EvPairingNeeded
	EvPairingComplete      = state.EvPairingComplete
	EvSessionAuthenticated = state.EvSessionAuthenticated
	EvSessionClosed        = state.EvSessionClosed
	EvTransferStarted      = state.EvTransferStarted
	EvTransfersIdle        = state.EvTransfersIdle
)

func Transition(cur LinkState, ev LinkEvent) LinkState { return state.Transition(cur, ev) }

func Describe(s LinkState) string { return state.Describe(s) }
