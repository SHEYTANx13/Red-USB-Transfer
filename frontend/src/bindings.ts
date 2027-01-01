// Typed wrappers around the Wails v3 binding calls. Method names follow
// 'package.Service.Method'; the Go service lives in package `rusbt/app`.
// If a call fails (ReferenceError), the UI surfaces the error instead of
// guessing state — the backend is the only source of truth.
import { Call, Events } from "@wailsio/runtime";

const svc = "app.AppService";

export const api = {
  getVersion: () => Call.ByName(`${svc}.GetVersion`),
  getDeviceIdentity: () => Call.ByName(`${svc}.GetDeviceIdentity`),
  getConnectionState: () => Call.ByName(`${svc}.GetConnectionState`),
  selectSourceFiles: () => Call.ByName(`${svc}.SelectSourceFiles`),
  selectSourceFolder: () => Call.ByName(`${svc}.SelectSourceFolder`),
  selectDestinationFolder: () => Call.ByName(`${svc}.SelectDestinationFolder`),
  startSend: (sourceRoot: string, includePaths: string[]) =>
    Call.ByName(`${svc}.StartSend`, sourceRoot, includePaths),
  startReceive: (destRoot: string) => Call.ByName(`${svc}.StartReceive`, destRoot),
  pauseTransfer: (job: string) => Call.ByName(`${svc}.PauseTransfer`, job),
  resumeTransfer: (job: string) => Call.ByName(`${svc}.ResumeTransfer`, job),
  cancelTransfer: (job: string) => Call.ByName(`${svc}.CancelTransfer`, job),
  resolveConflict: (job: string, file: string, policy: string) =>
    Call.ByName(`${svc}.ResolveConflict`, job, file, policy),
  clearCompleted: () => Call.ByName(`${svc}.ClearCompleted`),
  retryEngine: () => Call.ByName(`${svc}.RetryEngine`),
  getLifecyclePhase: () => Call.ByName(`${svc}.GetLifecyclePhase`),
  pairConfirm: (fingerprint: string) => Call.ByName(`${svc}.PairConfirm`, fingerprint),
  pairReject: (fingerprint: string) => Call.ByName(`${svc}.PairReject`, fingerprint),
  listPairedPeers: () => Call.ByName(`${svc}.ListPairedPeers`),
  revokePeer: (fingerprint: string) => Call.ByName(`${svc}.RevokePeer`, fingerprint),
  getSettings: () => Call.ByName(`${svc}.GetSettings`),
  saveSettings: (s: unknown) => Call.ByName(`${svc}.SaveSettings`, s),
  getQueue: () => Call.ByName(`${svc}.GetQueue`),
  getDiagnostics: () => Call.ByName(`${svc}.GetDiagnostics`),
  diagnosticsReport: () => Call.ByName(`${svc}.DiagnosticsReport`),
};

type Unsubscribe = () => void;

export const on = (name: string, handler: (data: unknown) => void): Unsubscribe => {
  // Events.On returns an unsubscribe function per the runtime types.
  return Events.On(name, (ev: { data: unknown }) => handler(ev.data)) as Unsubscribe;
};
