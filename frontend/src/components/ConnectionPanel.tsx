import { useState } from "react";
import { api } from "../bindings";
import type { ConnState } from "../types";
import { stateLabel } from "../format";

export function ConnectionPanel({ conn, onRefresh }: { conn: ConnState | null; onRefresh: () => void }) {
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);

  const state = conn?.State ?? "DISCONNECTED";
  const label = stateLabel(state);

  const pickSourceFolder = async () => {
    setBusy(true);
    setNote(null);
    try {
      const root = (await api.selectSourceFolder()) as unknown as string;
      if (!root) return;
      await api.startSend(root, []);
      setNote("Transfer queued: the engine will manifest and verify the selection.");
      onRefresh();
    } catch (e) {
      setNote(String(e));
    } finally {
      setBusy(false);
    }
  };

  const pickDestination = async () => {
    setBusy(true);
    setNote(null);
    try {
      const dest = (await api.selectDestinationFolder()) as unknown as string;
      if (!dest) return;
      await api.startReceive(dest);
      setNote("Receive armed: awaiting the peer's manifest on the direct link.");
      onRefresh();
    } catch (e) {
      setNote(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="panel">
      <div className={`state-card tone-${label.tone}`}>
        <div className="state-title">{label.title}</div>
        <div className="state-desc">{conn?.Description ?? "Waiting for backend state…"}</div>
      </div>

      <div className="actions">
        <button className="btn primary" disabled={busy || state !== "PAIRED"} onClick={pickSourceFolder}>
          Send folder…
        </button>
        <button className="btn" disabled={busy || (state !== "PAIRED" && state !== "TRANSFERRING")} onClick={pickDestination}>
          Receive to…
        </button>
        <button className="btn ghost" onClick={() => void onRefresh()}>Refresh</button>
      </div>

      {note && <div className="note">{note}</div>}

      {state === "DISCONNECTED" && (
        <div className="hint">
          RUSBT transfers only over a supported direct USB link (Windows 11 USB4 inter-domain /
          USB4NET, or a verified Thunderbolt bridge). An ordinary USB-C or USB-B cable cannot
          connect two PCs. See <b>Diagnostics</b> for detected adapters and why each was
          accepted or rejected.
        </div>
      )}
    </section>
  );
}
