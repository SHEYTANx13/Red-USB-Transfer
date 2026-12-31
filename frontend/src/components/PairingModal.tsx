import type { PairRequestEvent } from "../types";
import { shortFingerprint } from "../format";

export function PairingModal({
  req,
  onConfirm,
  onReject,
}: {
  req: PairRequestEvent;
  onConfirm: (fp: string) => Promise<void>;
  onReject: (fp: string) => Promise<void>;
}) {
  const fp = req.fingerprint ?? "";
  if (!fp) return null;
  return (
    <div className="modal-backdrop" role="dialog" aria-modal>
      <div className="modal">
        <h2>Pairing request</h2>
        <p>
          <b>{req.deviceName || "A RUSBT device"}</b> answered on the direct USB link and wants to
          pair with this PC.
        </p>
        <div className="fp-box mono">{fp}</div>
        <p className="hint">
          Compare this fingerprint with the one displayed on the other PC. Pairing only proceeds
          after you confirm on both endpoints. Unpaired devices can never access files.
        </p>
        <div className="actions">
          <button className="btn primary" onClick={() => void onConfirm(fp)}>Confirm pairing</button>
          <button className="btn danger" onClick={() => void onReject(fp)}>Reject</button>
        </div>
        {req.addr && <div className="note mono">peer address: {req.addr}</div>}
      </div>
    </div>
  );
}

export function fingerprintHint(fp: string) {
  return shortFingerprint(fp);
}
