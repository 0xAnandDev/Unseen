import { useState, type FormEvent } from "react";
import { withdrawCase, type Submitted } from "../lib/api";

/** Withdraw a case with its ID and secret key (DELETE /api/hashes/{case_id}). */
export function Withdraw({
  initialCase,
  onWithdrawn,
}: {
  initialCase: Submitted | null;
  onWithdrawn: (caseId: string) => void;
}) {
  const [caseId, setCaseId] = useState("");
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  async function onSubmit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setMsg(null);
    try {
      await withdrawCase(caseId, key);
      onWithdrawn(caseId.trim());
      setMsg({ ok: true, text: "Case withdrawn. It no longer matches, and the platform has been told to unblock it." });
      setCaseId("");
      setKey("");
    } catch (err) {
      setMsg({ ok: false, text: err instanceof Error ? err.message : "Could not withdraw the case." });
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="panel">
      <div className="step">Changed your mind?</div>
      <h3>Withdraw a case</h3>
      <p className="panel-intro">
        Enter the case ID and the secret key you saved. The case stops matching and partner platforms are told to
        stop blocking it.
      </p>
      <form className="withdraw" onSubmit={onSubmit}>
        <label className="field">
          <span>Case ID</span>
          <input value={caseId} onChange={(e) => setCaseId(e.target.value)} required spellCheck={false} />
        </label>
        <label className="field">
          <span>Secret key</span>
          <input
            value={key}
            onChange={(e) => setKey(e.target.value)}
            required
            spellCheck={false}
            autoComplete="off"
          />
        </label>
        <div className="row">
          <button type="submit" className="btn danger" disabled={busy}>
            {busy ? "Withdrawing…" : "Withdraw"}
          </button>
          {initialCase && (
            <button
              type="button"
              className="btn ghost"
              onClick={() => {
                setCaseId(initialCase.case_id);
                setKey(initialCase.secret_key);
              }}
            >
              Fill in the case I just made
            </button>
          )}
        </div>
      </form>
      {msg && <p className={msg.ok ? "success" : "error"}>{msg.text}</p>}
    </div>
  );
}
