import { useState } from "react";
import { useNavigate } from "react-router";
import { ApiError, getMyCase, saveMyComplaint, startCaseSession, submitMyCase } from "../lib/api";
import { check } from "../lib/complaint";
import { callsLeft, runCalls, submitOnce, type SendCall } from "../lib/intake";
import { errorText, useCaseSession, type OneTimePin } from "./CaseSession";
import { PinCard } from "./PinCard";
import { StepHead } from "./StepHead";

const CALLS: Record<SendCall, { label: string; failed: string }> = {
  "sign-in": { label: "Sign in to your case", failed: "We couldn't sign you in." },
  save: { label: "Save your incident details, encrypted", failed: "Your incident details weren't saved." },
  submit: { label: "Send your case for review", failed: "Your case wasn't sent for review." },
};

/**
 * The case exists and its PIN is on screen. The PIN stays there until everything else has
 * worked, and a failed call can be tried again without repeating the ones that worked.
 */
export function KeyStep({
  opened,
  onSent,
}: {
  opened: Extract<OneTimePin, { kind: "opened" }>;
  onSent: (caseNumber: string) => void;
}) {
  const { session, start, withToken, setOneTimePin, complaintDraft, setComplaintDraft } = useCaseSession();
  const navigate = useNavigate();
  const [running, setRunning] = useState<SendCall | "open" | null>(null);
  const [failure, setFailure] = useState<{ call: SendCall; text: string } | null>(null);
  const { caseNumber, caseId, pin } = opened;

  const signedIn = session?.caseNumber === caseNumber;
  const draft = complaintDraft?.caseId === caseId ? complaintDraft : null;
  const detailsWaiting = opened.details === "waiting" && draft !== null;

  const signIn = async () => start(caseNumber, await startCaseSession(caseNumber, pin));

  async function send() {
    if (running) return;
    setFailure(null);
    let call: SendCall = "sign-in";
    try {
      await runCalls(
        callsLeft({ signedIn, detailsWaiting }),
        {
          "sign-in": signIn,
          save: async () => {
            const complaint = draft && check(draft.form).complaint;
            if (!complaint) throw new Error("Open your case instead to correct them.");
            await withToken((token) => saveMyComplaint(token, complaint));
            setComplaintDraft(null);
            setOneTimePin((p) => (p?.kind === "opened" && p.pin === pin ? { ...p, details: "saved" } : p));
          },
          submit: () =>
            submitOnce(
              () => withToken(submitMyCase),
              async () => (await withToken(getMyCase)).status,
            ),
        },
        (next) => {
          call = next;
          setRunning(next);
        },
      );
      onSent(caseNumber);
      setOneTimePin((p) => (p?.pin === pin ? null : p));
    } catch (e) {
      const expired = call !== "sign-in" && e instanceof ApiError && e.status === 401;
      setFailure({
        call,
        text: `${CALLS[call].failed} ${expired ? "Your sign-in ran out. Try again and we'll sign you in first." : errorText(e)}`,
      });
      setRunning(null);
    }
  }

  async function openInstead() {
    if (running) return;
    setFailure(null);
    setRunning("open");
    try {
      if (!signedIn) await signIn();
      navigate("/case", { replace: true }); // no extra Back step, for Quick exit
    } catch (e) {
      setFailure({ call: "sign-in", text: `${CALLS["sign-in"].failed} ${errorText(e)}` });
      setRunning(null);
    }
  }

  const calls: { call: SendCall; done: boolean }[] = [
    { call: "sign-in", done: signedIn },
    ...(detailsWaiting || opened.details === "saved" ? [{ call: "save" as const, done: !detailsWaiting }] : []),
    { call: "submit", done: false },
  ];

  return (
    <div className="panel">
      <StepHead step="key">Save your recovery key</StepHead>
      <PinCard>
        <button type="button" className="btn primary" onClick={send} disabled={running !== null}>
          {running && running !== "open" ? "Sending…" : failure ? "Try again" : "I've saved it, send for review"}
        </button>
        <button type="button" className="btn" onClick={openInstead} disabled={running !== null}>
          {running === "open" ? "Signing in…" : "Don't send yet, open my case"}
        </button>
      </PinCard>
      {(failure || (running && running !== "open")) && (
        <ol className="send-calls">
          {calls.map(({ call, done }) => (
            <li key={call} className={done ? "done" : failure?.call === call ? "failed" : undefined}>
              {CALLS[call].label}
              <span>{done ? "Done" : running === call ? "Working…" : failure?.call === call ? "Failed" : "Waiting"}</span>
            </li>
          ))}
        </ol>
      )}
      {failure && (
        <p className="error" role="alert">
          {failure.text} Your key above still works{detailsWaiting && ", and what you typed is still in this tab"}.
        </p>
      )}
      <p className="note">
        Nobody reviews your case until you send it.
        {detailsWaiting && " Your incident details are only in this tab until then."}
      </p>
    </div>
  );
}

/** The end of the wizard. */
export function Sent({ caseNumber }: { caseNumber: string }) {
  const { session, complaintDraft } = useCaseSession();
  const navigate = useNavigate();
  const signedIn = session?.caseNumber === caseNumber;
  return (
    <div className="panel">
      <div className="step">Case {caseNumber}</div>
      <h2 className="panel-title" data-step-title tabIndex={-1}>
        Your case was sent for review
      </h2>
      <p className="panel-intro">
        No platform hears about it unless a reviewer approves it. Come back with your case number and PIN to see what was
        decided, change your details or withdraw it.
      </p>
      {complaintDraft?.dirty && (
        <p className="notice">
          The incident details you skipped are still in this tab only. Open your case to save them.
        </p>
      )}
      {signedIn && (
        <p className="notice">
          Didn't save your PIN after all? You're still signed in for a few minutes: open your case and choose{" "}
          <b>Change PIN</b> to get a new one.
        </p>
      )}
      <div className="row intake-submit">
        <button type="button" className="btn primary" onClick={() => navigate("/case", { replace: true })}>
          Open my case
        </button>
      </div>
    </div>
  );
}
