import { memo, useEffect, useRef, useState } from "react";
import { api } from "../bindings";
import type { Job } from "../types";
import { formatBytes, formatEta, percent } from "../format";

// Rendering cap: rows are memoized and cheap, but an unbounded list is not
// responsive with huge histories (update plan §7.3). Real virtualization
// lands when measured render cost justifies it.
const MAX_VISIBLE = 500;

type JobAction = "pause" | "resume" | "cancel" | "skip" | "rename" | "replace";

interface ThroughputSample {
  lastBytes: number;
  lastMs: number;
  rate: number; // bytes/sec, EWMA
  samples: number;
}

const MIN_ETA_SAMPLES = 2;
const MIN_ETA_REMAINING = 1 << 20; // don't guess ETA for the last megabyte

export function QueuePanel({
  jobs,
  loaded,
  onClearCompleted,
}: {
  jobs: Job[];
  loaded?: boolean;
  onClearCompleted: () => void;
}) {
  // Throughput samples live outside render state: they never trigger
  // rerenders and survive progress ticks (update plan §8).
  const rates = useRef<Map<string, ThroughputSample>>(new Map());

  useEffect(() => {
    const now = performance.now();
    for (const j of jobs) {
      const s = rates.current.get(j.id);
      if (!s) {
        rates.current.set(j.id, { lastBytes: j.bytesDone, lastMs: now, rate: 0, samples: 0 });
        continue;
      }
      const dt = (now - s.lastMs) / 1000;
      if (dt >= 0.2 && j.bytesDone >= s.lastBytes) {
        const inst = (j.bytesDone - s.lastBytes) / dt;
        // EWMA alpha 0.3 on the monotonic clock.
        s.rate = s.samples === 0 ? inst : s.rate * 0.7 + inst * 0.3;
        s.samples = Math.min(s.samples + 1, 50);
        s.lastBytes = j.bytesDone;
        s.lastMs = now;
      } else if (j.bytesDone < s.lastBytes) {
        // Job reset/restarted: start sampling over.
        s.lastBytes = j.bytesDone;
        s.lastMs = now;
        s.rate = 0;
        s.samples = 0;
      }
    }
  }, [jobs]);

  const terminalCount = jobs.filter((j) => ["completed", "failed", "canceled"].includes(j.state)).length;
  const visible = jobs.slice(0, MAX_VISIBLE);

  if (jobs.length === 0) {
    return (
      <section className="panel">
        <h2>Transfer queue</h2>
        {!loaded ? (
          <div className="skeleton">loading queue…</div>
        ) : (
          <div className="empty">No transfers yet. Values shown here always come from the engine.</div>
        )}
      </section>
    );
  }
  return (
    <section className="panel">
      <h2>
        Transfer queue
        <span className="spacer" />
        {terminalCount > 0 && (
          <button className="btn small" onClick={onClearCompleted}>
            Clear completed ({terminalCount})
          </button>
        )}
      </h2>
      <div className="jobs">
        {visible.map((j) => (
          <JobRow key={j.id} job={j} rate={rates.current.get(j.id)?.rate ?? 0} samples={rates.current.get(j.id)?.samples ?? 0} />
        ))}
        {jobs.length > MAX_VISIBLE && (
          <div className="empty">
            Showing first {MAX_VISIBLE} of {jobs.length} jobs.
          </div>
        )}
      </div>
    </section>
  );
}

// ETA is computed only from measured engine-reported bytes with a monotonic
// clock; unknown otherwise (never guessed, update plan §7.3/§8).
function etaFor(job: Job, rate: number, samples: number): number | null {
  if (samples < MIN_ETA_SAMPLES || rate <= 0) return null;
  const remaining = job.bytesTotal - job.bytesDone;
  if (remaining < MIN_ETA_REMAINING) return null;
  return remaining / rate;
}

const JobRow = memo(function JobRow({
  job,
  rate,
  samples,
}: {
  job: Job;
  rate: number;
  samples: number;
}) {
  const [pending, setPending] = useState<JobAction | null>(null);
  const [actionError, setError] = useState<string | null>(null);
  const done = job.bytesDone;
  const verified = job.bytesVerified;
  const eta = etaFor(job, rate, samples);

  // A job reaching a terminal state clears any stuck action flag.
  useEffect(() => {
    if (isTerminal(job.state)) setPending(null);
  }, [job.state]);

  const act = async (action: JobAction, fn: () => Promise<unknown>) => {
    setPending(action);
    setError(null);
    try {
      await fn();
    } catch (e) {
      // The Wails promise rejection is surfaced, never discarded
      // (update plan §7.3).
      setError(String(e));
    } finally {
      setPending(null);
    }
  };

  const inConflict = job.state === "awaiting-conflict" || job.state === "conflict";
  return (
    <div className={`job job-${job.state}`}>
      <div className="job-head">
        <span className={`badge badge-${job.state}`}>{job.state}</span>
        <span className="job-dir">{job.direction === "send" ? "→ sending" : "← receiving"}</span>
        <span className="job-peer">{job.peerName || "paired peer"}</span>
        <span className="spacer" />
        <div className="job-controls">
          {job.state === "running" && (
            <button
              className="btn small"
              disabled={pending !== null}
              onClick={() => void act("pause", () => api.pauseTransfer(job.id))}
            >
              {pending === "pause" ? "…" : "Pause"}
            </button>
          )}
          {job.state === "paused" && (
            <button
              className="btn small"
              disabled={pending !== null}
              onClick={() => void act("resume", () => api.resumeTransfer(job.id))}
            >
              {pending === "resume" ? "…" : "Resume"}
            </button>
          )}
          {(job.state === "running" || job.state === "paused" || job.state === "queued" || job.state === "preparing") && (
            <button
              className="btn small danger"
              disabled={pending !== null}
              onClick={() => void act("cancel", () => api.cancelTransfer(job.id))}
            >
              {pending === "cancel" ? "…" : "Cancel"}
            </button>
          )}
        </div>
      </div>
      {inConflict && (
        <div className="job-conflict" role="alert">
          <span>
            Destination exists: {job.conflictPath || job.currentFile || "unknown path"} — choose an action:
          </span>
          <div className="job-controls">
            {(["skip", "rename", "replace"] as JobAction[]).map((a) => (
              <button
                key={a}
                className={`btn small ${a === "replace" ? "danger" : ""}`}
                disabled={pending !== null}
                onClick={() => {
                  const file = job.conflictFile ?? job.currentFile ?? "";
                  void act(a, () => api.resolveConflict(job.id, file, a));
                }}
              >
                {pending === a ? "…" : a}
              </button>
            ))}
          </div>
        </div>
      )}
      <div className="job-bar">
        <div className="job-bar-fill" style={{ width: percent(done, job.bytesTotal) }} />
      </div>
      <div className="job-meta mono">
        {formatBytes(done)} / {formatBytes(job.bytesTotal)} · verified {formatBytes(verified)} ·{" "}
        {job.fileCount > 0 ? `${job.filesDone}/${job.fileCount} files` : ""}
        {job.currentFile ? ` · ${job.currentFile}` : ""}
        {eta !== null ? ` · ETA ${formatEta(eta)}` : ""}
        {rate > 0 ? ` · ${(rate / 1_000_000).toFixed(1)} MB/s` : ""}
      </div>
      {actionError && <div className="job-error">Action failed: {actionError}</div>}
      {job.error && <div className="job-error">{job.error}</div>}
    </div>
  );
});

function isTerminal(state: string): boolean {
  return state === "completed" || state === "failed" || state === "canceled";
}
