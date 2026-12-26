import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { ApiError, saveMyComplaint } from "../lib/api";
import { isFinal } from "../lib/caseInfo";
import { check, sameContent, toForm, type ComplaintForm } from "../lib/complaint";
import { CopyButton } from "../sandbox/CopyButton";
import { errorText, useCaseSession } from "./CaseSession";
import { ComplaintFields, ComplaintRead } from "./ComplaintFields";
import type { ComplaintState } from "./useComplaint";

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function ComplaintSection({
  caseId,
  status,
  complaint,
  onEnded,
}: {
  caseId: string;
  status: string;
  complaint: ComplaintState;
  /** The API says the case can't be changed any more. */
  onEnded: () => void;
}) {
  const { complaintDraft, setComplaintDraft } = useCaseSession();
  const { saved, loading, error, reload } = complaint;
  const final = isFinal(status);
  const draft = complaintDraft?.caseId === caseId ? complaintDraft : null;

  // Someone signed in to a different case: what was typed for the other one goes.
  useEffect(() => {
    if (complaintDraft && complaintDraft.caseId !== caseId) setComplaintDraft(null);
  }, [complaintDraft, caseId, setComplaintDraft]);

  return (
    <div className="panel">
      <div className="step">Your complaint</div>
      <h2 className="panel-title">Incident &amp; complaint details</h2>
      <p className="panel-intro">
        {final
          ? "This case has ended, so its details can be read but not changed."
          : "Write down what happened, in your own words and at your own pace. You can change it until the case ends."}
      </p>
      <p className="notice">
        Encrypted with AES-256-GCM before storage. Never logged in plaintext.
        {!final && " Saved details stay stored in this encrypted form, even if you withdraw the case."}
      </p>
      {loading && !saved ? (
        <p className="muted complaint-state" role="status">
          Loading your details…
        </p>
      ) : error && !saved ? (
        <>
          <p className="error" role="alert">
            {error}
          </p>
          <div className="row complaint-state">
            <button type="button" className="btn" onClick={reload}>
              Try again
            </button>
          </div>
        </>
      ) : final ? (
        <>
          {draft?.dirty && (
            <div className="notice bad">
              <p>The case ended before your last changes were saved, so they aren't part of it.</p>
              {draft.form.narrative.trim() && (
                <div className="row complaint-state">
                  <CopyButton text={draft.form.narrative} label="Copy the unsaved text" />
                </div>
              )}
            </div>
          )}
          {saved ? <ComplaintRead complaint={saved.complaint} savedAt={saved.updated_at} /> : <p className="muted complaint-state">No details were saved for this case.</p>}
        </>
      ) : (
        <Editor caseId={caseId} complaint={complaint} onEnded={onEnded} />
      )}
    </div>
  );
}

function Editor({ caseId, complaint, onEnded }: { caseId: string; complaint: ComplaintState; onEnded: () => void }) {
  const { withToken, complaintDraft, setComplaintDraft } = useCaseSession();
  const { saved, setSaved } = complaint;
  const baseline = useMemo(() => toForm(saved?.complaint ?? null), [saved]);
  const draft = complaintDraft?.caseId === caseId ? complaintDraft : null;
  const form = draft?.form ?? baseline;
  const dirty = draft?.dirty === true;

  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  // Mistakes are pointed out from the first try at saving, and then as they are fixed.
  const [attempts, setAttempts] = useState(0);
  const errors = attempts > 0 ? (check(form).errors ?? {}) : {};
  const formRef = useRef<HTMLFormElement>(null);
  useEffect(() => {
    if (attempts > 0) formRef.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus();
  }, [attempts]);

  function change(next: Partial<ComplaintForm>) {
    const merged = { ...form, ...next };
    setMsg(null);
    setComplaintDraft({ caseId, form: merged, dirty: !sameContent(merged, baseline) });
  }

  async function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (busy) return;
    const result = check(form);
    if (!result.complaint) {
      setAttempts((n) => n + 1);
      setMsg(null);
      return;
    }
    const sent = result.complaint;
    setBusy(true);
    setMsg(null);
    try {
      const receipt = await withToken((token) => saveMyComplaint(token, sent));
      setSaved({ complaint: sent, created_at: receipt.created_at, updated_at: receipt.updated_at });
      setComplaintDraft(null);
      setAttempts(0);
      setMsg({ ok: true, text: "Saved and encrypted. Your filing dossier can use it now." });
    } catch (err) {
      setMsg({ ok: false, text: errorText(err) });
      if (err instanceof ApiError && err.status === 409) onEnded();
    } finally {
      setBusy(false);
    }
  }

  const problems = Object.keys(errors).length;

  return (
    <form ref={formRef} className="complaint" onSubmit={onSubmit} noValidate autoComplete="off">
      <fieldset className="plain" disabled={busy}>
        <ComplaintFields form={form} errors={errors} onChange={change} />

        <div className="row complaint-save">
          <button type="submit" className="btn primary">
            {busy ? "Saving…" : saved ? "Save changes" : "Save details"}
          </button>
          <span className="muted">
            {dirty
              ? "Not saved yet. Your text is only in this tab."
              : saved
                ? `Last saved ${when.format(new Date(saved.updated_at))}`
                : "Nothing saved yet."}
          </span>
        </div>
      </fieldset>
      {problems > 0 && (
        <p className="error" role="alert">
          {problems === 1 ? "One field needs" : `${problems} fields need`} a change before this can be saved.
        </p>
      )}
      {msg && (
        <p className={msg.ok ? "success" : "error"} role={msg.ok ? "status" : "alert"}>
          {msg.text}
        </p>
      )}
    </form>
  );
}
