import { api } from "../bindings";
import type { Job } from "../types";
import { formatBytes, formatEta, percent } from "../format";

export function QueuePanel({ jobs }: { jobs: Job[] }) {
  if (jobs.length === 0) {
    return (
      <section className="panel">
        <h2>Transfer queue</h2>
        <div className="empty">No transfers yet. Values shown here always come from the engine.</div>
      </section>
    );
  }
  return (
    <section className="panel">
      <h2>Transfer queue</h2>
      <div className="jobs">
        {jobs.map((j) => (
          <JobRow key={j.id} job={j} />
        ))}
      </div>
    </section>
  );
}

function JobRow({ job }: { job: Job }) {
  const done = job.bytesDone;
  const verified = job.bytesVerified;
  // ETA is only computed from engine-reported bytes; no local guessing.
  const eta: number | null = null;
  return (
    <div className={`job job-${job.state}`}>
      <div className="job-head">
        <span className={`job-state badge-${job.state}`}>{job.state}</span>
        <span className="job-dir">{job.direction === "send" ? "→ sending" : "← receiving"}</span>
        <span className="job-peer">{job.peerName || "paired peer"}</span>
        <span className="spacer" />
        <div className="job-controls">
          {job.state === "running" && (
            <button className="btn small" onClick={() => void api.pauseTransfer(job.id)}>Pause</button>
          )}
          {job.state === "paused" && (
            <button className="btn small" onClick={() => void api.resumeTransfer(job.id)}>Resume</button>
          )}
          {(job.state === "running" || job.state === "paused" || job.state === "queued") && (
            <button className="btn small danger" onClick={() => void api.cancelTransfer(job.id)}>Cancel</button>
          )}
        </div>
      </div>
      <div className="job-bar">
        <div className="job-bar-fill" style={{ width: percent(done, job.bytesTotal) }} />
      </div>
      <div className="job-meta mono">
        {formatBytes(done)} / {formatBytes(job.bytesTotal)} · verified {formatBytes(verified)} ·{" "}
        {job.fileCount > 0 ? `${job.filesDone}/${job.fileCount} files` : ""}
        {job.currentFile ? ` · ${job.currentFile}` : ""}
        {eta ? ` · ETA ${formatEta(eta)}` : ""}
      </div>
      {job.error && <div className="job-error">{job.error}</div>}
    </div>
  );
}
