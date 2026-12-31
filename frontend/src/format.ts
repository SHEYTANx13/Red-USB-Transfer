// Formatting helpers. MB/s is decimal (1,000,000 B/s), MiB/s binary —
// both are labelled; numbers are never fabricated.

export function formatBytes(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "—";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${i === 0 ? v : v.toFixed(1)} ${units[i]}`;
}

export function formatRateMBs(bytesPerSec: number): string {
  if (!Number.isFinite(bytesPerSec) || bytesPerSec <= 0) return "—";
  return `${(bytesPerSec / 1_000_000).toFixed(1)} MB/s`;
}

export function formatEta(seconds: number | null): string {
  if (seconds == null || !Number.isFinite(seconds) || seconds < 0) return "—";
  const s = Math.round(seconds);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  const r = s % 60;
  if (m < 60) return `${m}m ${r}s`;
  const h = Math.floor(m / 60);
  return `${h}h ${m % 60}m`;
}

export function percent(done: number, total: number): string {
  if (total <= 0) return "—";
  const p = Math.min(100, Math.max(0, (done / total) * 100));
  return `${p.toFixed(1)}%`;
}

export function shortFingerprint(fp: string): string {
  if (!fp || fp.length < 16) return fp || "—";
  return `${fp.slice(0, 8)}…${fp.slice(-8)}`;
}

// Link-state presentation: honest descriptions straight from the backend
// state machine, with no fabricated speed or connectivity claims.
export function stateLabel(state: string): { title: string; tone: "bad" | "warn" | "ok" | "busy" } {
  switch (state) {
    case "DISCONNECTED":
      return { title: "No supported direct USB link found", tone: "bad" };
    case "LINK_PRESENT":
      return { title: "USB4 interface present — link not ready", tone: "warn" };
    case "LINK_READY":
      return { title: "USB4 link ready — searching for peer", tone: "warn" };
    case "PEER_DISCOVERED":
      return { title: "Peer discovered on this interface", tone: "warn" };
    case "PAIRING_REQUIRED":
      return { title: "Peer found — pairing required", tone: "warn" };
    case "PAIRED":
      return { title: "Paired and ready", tone: "ok" };
    case "TRANSFERRING":
      return { title: "Transferring", tone: "busy" };
    case "INTERRUPTED":
      return { title: "Interrupted — checkpoints retained", tone: "bad" };
    default:
      return { title: state, tone: "warn" };
  }
}
