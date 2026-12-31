import { useState } from "react";
import { api } from "../bindings";
import type { PeerRecord, Settings } from "../types";
import { shortFingerprint } from "../format";

export function SettingsPanel({
  settings,
  peers,
  onSaved,
  onRefresh,
}: {
  settings: Settings;
  peers: PeerRecord[];
  onSaved: (s: Settings) => void;
  onRefresh: () => void;
}) {
  const [draft, setDraft] = useState<Settings>(settings);
  const [saving, setSaving] = useState(false);

  const save = async () => {
    setSaving(true);
    try {
      await api.saveSettings(draft);
      onSaved(draft);
      onRefresh();
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="panel">
      <h2>Settings</h2>
      <div className="form-grid">
        <label htmlFor="devname">Device name (display only)</label>
        <input
          id="devname"
          value={draft.device_name}
          onChange={(e) => setDraft({ ...draft, device_name: e.target.value })}
        />

        <label htmlFor="chunk">Chunk size (MiB)</label>
        <select
          id="chunk"
          value={draft.chunk_size_mib}
          onChange={(e) => setDraft({ ...draft, chunk_size_mib: Number(e.target.value) })}
        >
          {[1, 4, 8, 16].map((v) => <option key={v} value={v}>{v} MiB</option>)}
        </select>
        <div className="hint">Benchmark-driven tuning only; defaults are conservative.</div>

        <label htmlFor="conflict">Collision policy</label>
        <select
          id="conflict"
          value={draft.conflict_policy}
          onChange={(e) => setDraft({ ...draft, conflict_policy: e.target.value })}
        >
          <option value="ask">Ask (never overwrite without confirmation)</option>
          <option value="skip">Skip existing files</option>
          <option value="rename">Rename new copies</option>
        </select>

        <label htmlFor="perf">Performance mode</label>
        <select
          id="perf"
          value={draft.performance_mode}
          onChange={(e) => setDraft({ ...draft, performance_mode: e.target.value })}
        >
          <option value="balanced">Balanced (recommended)</option>
          <option value="maximum">Maximum (higher CPU/disk/thermal load)</option>
        </select>

        <label htmlFor="rehash">Re-hash staged data on resume</label>
        <input
          id="rehash"
          type="checkbox"
          checked={draft.rehash_on_resume}
          onChange={(e) => setDraft({ ...draft, rehash_on_resume: e.target.checked })}
        />
        <div className="hint">Safer (default): verifies every durable byte before trusting prior state.</div>
      </div>

      <div className="actions">
        <button className="btn primary" disabled={saving} onClick={() => void save()}>
          Save settings
        </button>
      </div>

      <h2>Paired devices</h2>
      {(peers.length ?? 0) === 0 && <div className="empty">No paired devices yet.</div>}
      {peers.map((p) => (
        <div key={p.Fingerprint} className="adapter accepted">
          <div className="adapter-head">
            <b>{p.DeviceName || "(unnamed)"}</b>
            <span className="mono small">{shortFingerprint(p.Fingerprint)}</span>
            <span className="spacer" />
            <button
              className="btn small danger"
              onClick={() => void api.revokePeer(p.Fingerprint).then(onRefresh)}
            >
              Revoke
            </button>
          </div>
        </div>
      ))}
    </section>
  );
}
