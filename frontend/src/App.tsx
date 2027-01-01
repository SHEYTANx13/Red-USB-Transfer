import { useCallback, useEffect, useRef, useState } from "react";
import { api, on } from "./bindings";
import type {
  ConnState,
  EngineStatusEvent,
  IdentityInfo,
  Job,
  LifecycleEvent,
  PairRequestEvent,
  PeerRecord,
  QueueDelta,
  QueueEnvelope,
  Settings,
} from "./types";
import { ConnectionPanel } from "./components/ConnectionPanel";
import { QueuePanel } from "./components/QueuePanel";
import { PairingModal } from "./components/PairingModal";
import { DiagnosticsPanel } from "./components/DiagnosticsPanel";
import { SettingsPanel } from "./components/SettingsPanel";

type Tab = "transfer" | "diagnostics" | "settings";

export function App() {
  const [conn, setConn] = useState<ConnState | null>(null);
  const [identity, setIdentity] = useState<IdentityInfo | null>(null);
  const [jobs, setJobs] = useState<Job[]>([]);
  const [peers, setPeers] = useState<PeerRecord[]>([]);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [pairReq, setPairReq] = useState<PairRequestEvent | null>(null);
  const [engine, setEngine] = useState<EngineStatusEvent>({ running: false });
  const [phase, setPhase] = useState<string>("");
  const [tab, setTab] = useState<Tab>("transfer");
  const [error, setError] = useState<string | null>(null);
  const [loaded, setLoaded] = useState({ conn: false, identity: false, jobs: false, peers: false, settings: false });

  // Backend revision guard: events subscribed BEFORE the initial fetch, so a
  // snapshot that raced with newer events can never overwrite them
  // (update plan §5.H/§8).
  const revRef = useRef(0);
  const applyRev = (rev: number | undefined): boolean => {
    if (typeof rev !== "number" || rev <= revRef.current) return false;
    revRef.current = rev;
    return true;
  };

  // Independent per-panel loads: one failed API must not hold back the
  // others (update plan §5.G).
  const refreshAll = useCallback(async () => {
    const task = async <T,>(key: keyof typeof loaded, call: () => Promise<unknown>, set: (v: T) => void) => {
      try {
        set((await call()) as T);
        setLoaded((l) => ({ ...l, [key]: true }));
      } catch (e) {
        if (key === "conn") setError(String(e)); // only the shell reports a banner
        setLoaded((l) => ({ ...l, [key]: true }));
      }
    };
    await Promise.all([
      task("conn", api.getConnectionState, setConn),
      task("identity", api.getDeviceIdentity, setIdentity),
      task("jobs", api.getQueue, (v: unknown) => setJobs((v as Job[]) ?? [])),
      task("peers", api.listPairedPeers, (v: unknown) => setPeers((v as PeerRecord[]) ?? [])),
      task("settings", api.getSettings, setSettings),
    ]);
  }, []);

  useEffect(() => {
    // Register ALL event listeners before requesting the initial snapshot
    // (update plan §5.H).
    const subs: Array<() => void> = [
      on("rusbt:linkstate", (d) => setConn(d as ConnState)),
      on("rusbt:queue", (d) => {
        const env = d as QueueEnvelope;
        if (!applyRev(env?.rev)) return;
        setJobs(env.jobs ?? []);
      }),
      on("rusbt:queue_delta", (d) => {
        const env = d as { rev: number; jobs: QueueDelta[] };
        if (!applyRev(env?.rev)) return;
        setJobs((prev) =>
          prev.map((j) => {
            const delta = env.jobs?.find((x) => x.id === j.id);
            if (!delta) return j;
            return {
              ...j,
              bytesDone: delta.bytesDone ?? j.bytesDone,
              bytesVerified: delta.bytesVerified ?? j.bytesVerified,
              bytesTotal: delta.bytesTotal ?? j.bytesTotal,
              filesDone: delta.filesDone ?? j.filesDone,
              currentFile: delta.currentFile ?? j.currentFile,
            };
          }),
        );
      }),
      on("rusbt:pair_request", (d) => {
        const ev = d as PairRequestEvent;
        if (ev.resolved) {
          setPairReq(null);
          void refreshAll();
        } else {
          setPairReq(ev);
        }
      }),
      on("rusbt:peers", (d) => setPeers((d as PeerRecord[]) ?? [])),
      on("rusbt:engine", (d) => setEngine(d as EngineStatusEvent)),
      on("rusbt:lifecycle", (d) => setPhase((d as LifecycleEvent)?.phase ?? "")),
    ];
    // Subscribed; now hydrate.
    void refreshAll();
    return () => subs.forEach((unsub) => { try { unsub(); } catch { /* runtime not ready */ } });
  }, [refreshAll]);

  const engineOffline = !engine.running;

  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <span className="brand-mark" aria-hidden />
          <div>
            <h1>Red USB Transfer</h1>
            <span className="brand-sub">RUSBT · direct PC-to-PC over USB4</span>
          </div>
        </div>
        <div className="identity">
          {identity ? (
            <>
              <span className="identity-name">{identity.deviceName}</span>
              <span className="identity-fp mono">{identity.fingerprint.slice(0, 16)}…</span>
            </>
          ) : (
            <span className="skeleton">loading identity…</span>
          )}
        </div>
      </header>

      <nav className="tabs" role="tablist">
        {(["transfer", "diagnostics", "settings"] as Tab[]).map((t) => (
          <button
            key={t}
            role="tab"
            aria-selected={tab === t}
            className={`tab ${tab === t ? "active" : ""}`}
            onClick={() => setTab(t)}
          >
            {t === "transfer" ? "Transfer" : t === "diagnostics" ? "Diagnostics" : "Settings"}
          </button>
        ))}
        <div className="spacer" />
        <span className={`engine-dot ${engine.running ? "ok" : "bad"}`} title={engine.error ?? "engine running"} />
        <span className="engine-label">
          {engine.running ? "engine running" : "engine offline"}
          {phase ? ` · ${phase}` : ""}
        </span>
      </nav>

      {engineOffline && (
        <div className="banner error" role="alert">
          <span>Transfer engine is offline{engine.error ? `: ${engine.error}` : "."}</span>
          <button
            className="btn small"
            onClick={() => {
              void api.retryEngine();
            }}
          >
            Retry
          </button>
        </div>
      )}
      {error && <div className="banner error">UI/backend error: {error}</div>}

      <main>
        {tab === "transfer" && (
          <>
            <ConnectionPanel conn={conn} onRefresh={refreshAll} />
            <QueuePanel jobs={jobs} loaded={loaded.jobs} onClearCompleted={() => { void api.clearCompleted(); }} />
          </>
        )}
        {tab === "diagnostics" && <DiagnosticsPanel conn={conn} />}
        {tab === "settings" && (
          settings ? (
            <SettingsPanel
              settings={settings}
              peers={peers}
              onSaved={(s) => { setSettings(s); void api.saveSettings(s); }}
              onRefresh={refreshAll}
            />
          ) : (
            <div className="panel"><div className="skeleton">loading settings…</div></div>
          )
        )}
      </main>

      {pairReq && (
        <PairingModal
          req={pairReq}
          onConfirm={async (fp) => { await api.pairConfirm(fp); setPairReq(null); void refreshAll(); }}
          onReject={async (fp) => { await api.pairReject(fp); setPairReq(null); }}
        />
      )}
    </div>
  );
}
