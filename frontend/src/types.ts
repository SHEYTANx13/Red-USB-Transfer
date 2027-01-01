// Mirrors of the Go service types (app/service.go, app/aliases.go,
// internal/linkscan, internal/config). Keep in sync manually; the backend
// is the source of truth — the UI never invents values.

export interface AdapterFacts {
  InterfaceIndex: number;
  AdapterGUID: string;
  FriendlyName: string;
  Description: string;
  IfType: number;
  OperStatus: number;
  HasIPv4LinkLocal: boolean;
  LocalIPv4?: string;
  ServiceName: string;
  DriverDesc: string;
  HardwareIDs: string[];
  CompatibleIDs: string[];
  BridgeProfilesEnabled: string[];
}

export interface AdapterVerdict {
  Kind: string;
  Candidate: boolean;
  Reasons: string[];
}

export interface AdapterReport {
  Facts: AdapterFacts;
  Verdict: AdapterVerdict;
  PeerSeen?: boolean;
}

export interface ScanReport {
  GeneratedAt: string;
  Adapters: AdapterReport[];
  BestCandidate?: AdapterReport;
}

export type LinkState =
  | "DISCONNECTED"
  | "LINK_PRESENT"
  | "LINK_READY"
  | "PEER_DISCOVERED"
  | "PAIRING_REQUIRED"
  | "PAIRED"
  | "TRANSFERRING"
  | "INTERRUPTED";

export interface ConnState {
  State: LinkState;
  Description: string;
  Report?: ScanReport;
  Version: string;
}

export type JobState =
  | "queued"
  | "preparing"
  | "running"
  | "paused"
  | "awaiting-conflict"
  | "verifying"
  | "committing"
  | "completed"
  | "failed"
  | "canceled";

export interface Job {
  id: string;
  direction: string;
  peerName: string;
  state: JobState | string;
  bytesTotal: number;
  bytesDone: number;
  bytesVerified: number;
  fileCount: number;
  filesDone: number;
  currentFile?: string;
  error?: string;
  conflictFile?: string;
  conflictPath?: string;
}

// Full queue snapshot envelope: carries the backend revision so a late
// snapshot can never overwrite a newer delta (update plan §5.H/§8).
export interface QueueEnvelope {
  rev: number;
  jobs: Job[];
}

// Compact per-job progress delta (coalesced at the backend, update plan §8).
export interface QueueDelta {
  id: string;
  bytesDone?: number;
  bytesVerified?: number;
  bytesTotal?: number;
  filesDone?: number;
  currentFile?: string;
}

export interface QueueDeltaEnvelope {
  rev: number;
  jobs: QueueDelta[];
}

export interface PeerRecord {
  Fingerprint: string;
  DeviceName: string;
  PairedAt: string;
  Status: string;
}

export interface IdentityInfo {
  deviceName: string;
  fingerprint: string;
}

export interface Settings {
  device_name: string;
  destination_root?: string;
  chunk_size_mib: number;
  conflict_policy: string;
  performance_mode: string;
  minimize_to_tray: boolean;
  bridge_profiles?: string[];
  rehash_on_resume: boolean;
}

export interface PairRequestEvent {
  fingerprint?: string;
  deviceName?: string;
  addr?: string;
  resolved?: string;
  accepted?: boolean;
}

export interface EngineStatusEvent {
  running: boolean;
  error?: string;
}

export interface LifecycleEvent {
  phase: string;
  ts: string;
}
