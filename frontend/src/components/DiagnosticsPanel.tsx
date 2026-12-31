import { useState } from "react";
import type { ConnState } from "../types";
import { LinkKindLabel } from "./labels";

export function DiagnosticsPanel({ conn }: { conn: ConnState | null }) {
  const [showAll, setShowAll] = useState(false);
  const report = conn?.Report;
  const adapters = report?.Adapters ?? [];
  const candidates = adapters.filter((a) => a.Verdict.Candidate);
  const others = adapters.filter((a) => !a.Verdict.Candidate);

  return (
    <section className="panel">
      <h2>Diagnostics</h2>
      <div className="hint">
        Adapter classification is evidence-based: a candidate is only a candidate until the
        interface-bound peer handshake succeeds. No speed or link claim is made without evidence.
      </div>

      {adapters.length === 0 && (
        <div className="empty">No adapters reported yet. The scan runs at startup and on plug/unplug events.</div>
      )}

      {candidates.map((a, i) => (
        <div key={i} className="adapter accepted">
          <div className="adapter-head">
            <span className="badge-ok">candidate</span>
            <b>{a.Facts.FriendlyName || "(unnamed)"}</b>
            <span className="kind">{LinkKindLabel(a.Verdict.Kind)}</span>
          </div>
          <div className="mono small">
            ifindex {a.Facts.InterfaceIndex} · service {a.Facts.ServiceName || "—"} ·{" "}
            {a.Facts.HasIPv4LinkLocal ? "link-local address ready" : "no link-local address yet"}
          </div>
          <ul className="reasons">
            {a.Verdict.Reasons.map((r, j) => <li key={j}>{r}</li>)}
          </ul>
        </div>
      ))}

      {others.length > 0 && (
        <>
          <button className="btn ghost small" onClick={() => setShowAll((s) => !s)}>
            {showAll ? "Hide" : "Show"} rejected interfaces ({others.length})
          </button>
          {showAll &&
            others.map((a, i) => (
              <div key={i} className="adapter rejected">
                <div className="adapter-head">
                  <span className="badge-bad">not a direct USB link</span>
                  <b>{a.Facts.FriendlyName || "(unnamed)"}</b>
                  <span className="kind">{LinkKindLabel(a.Verdict.Kind)}</span>
                </div>
                <ul className="reasons">
                  {a.Verdict.Reasons.map((r, j) => <li key={j}>{r}</li>)}
                </ul>
              </div>
            ))}
        </>
      )}

      <div className="note">
        Report generated {report?.GeneratedAt ?? "—"} · app version {conn?.Version ?? "—"}
      </div>
    </section>
  );
}
