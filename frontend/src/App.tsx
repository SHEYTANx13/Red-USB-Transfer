import { useCallback, useEffect, useState } from "react";
import { api, on } from "./bindings";
import type {
  ConnState,
  EngineStatusEvent,
  IdentityInfo,
  Job,
  PairRequestEvent,
  PeerRecord,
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
  const [tab, setTab] = useState<Tab>("transfer");
  const [error, setError] = useState<string | null>(null);

  const refreshAll = useCallback(async () => {
    try {
      const [c, id, q, p, s] = await Promise.all([
        api.getConnectionState(),
        api.getDeviceIdentity(),
        api.getQueue(),
        api.listPairedPeers(),
        api.getSettings(),
      ]);
      setConn(unwrap(c));
      setIdentity(unwrap(id));
      setJobs(unwrap(q) ?? []);
      setPeers(unwrap(p) ?? []);
      setSettings(unwrap(s));
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void refreshAll();
    const subs: Array<() => void> = [
      on("rusbt:linkstate", (d) => setConn(d as ConnState)),
      on("rusbt:queue", (d) => setJobs((d as Job[]) ?? [])),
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
    ];
    return () => subs.forEach((unsub) => { try { unsub(); } catch { /* runtime not ready */ } });
  }, [refreshAll]);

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
            <span>loading identity…</span>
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
        <span className="engine-label">{engine.running ? "engine running" : "engine offline"}</span>
      </nav>

      {error && <div className="banner error">UI/backend error: {error}</div>}

      <main>
        {tab === "transfer" && (
          <>
            <ConnectionPanel conn={conn} onRefresh={refreshAll} />
            <QueuePanel jobs={jobs} />
          </>
        )}
        {tab === "diagnostics" && <DiagnosticsPanel conn={conn} />}
        {tab === "settings" && settings && (
          <SettingsPanel
            settings={settings}
            peers={peers}
            onSaved={(s) => { setSettings(s); void api.saveSettings(s); }}
            onRefresh={refreshAll}
          />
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

// Wails v3 Call resolves with the raw return value; unwrap defensively.
function unwrap<T>(v: unknown): T {
  return v as T;
}
