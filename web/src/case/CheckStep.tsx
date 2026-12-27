import { useState, type FormEvent, type ReactNode } from "react";
import { Choice } from "../components/Choice";
import { ApiError, openCase } from "../lib/api";
import { check } from "../lib/complaint";
import { newCase, type Statement } from "../lib/intake";
import { COUNTRIES } from "../lib/safety";
import { errorText, useCaseSession } from "./CaseSession";
import { ComplaintRead } from "./ComplaintFields";
import { StepHead } from "./StepHead";
import type { IntakeStep } from "./useIntakeDraft";

/** Every answer once more, the good-faith statement, and opening the case. */
export function CheckStep() {
  const { intake, setOneTimePin, setComplaintDraft } = useCaseSession();
  const { answers, shared, images, form, typed, withDetails, setStep, reset } = intake;
  // Not kept when going back: the statement is about the answers and images as they are now.
  const [statement, setStatement] = useState<Statement>({ depicted: false, intimate: false, goodFaith: false });
  const tick = (change: Partial<Statement>) => setStatement((s) => ({ ...s, ...change }));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const frames = images.items.filter((i) => i.frame).length;
  const complaint = withDetails ? check(form).complaint : null;
  const request = newCase({
    ...statement,
    shared: shared === "yes",
    threat: answers.threat === "yes",
    hashes: images.hashes,
  });

  async function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const created = await openCase(request);
      // The PIN first: it can't be fetched again. It is on screen before any other call.
      setOneTimePin({
        kind: "opened",
        caseId: created.case_id,
        caseNumber: created.case_number,
        pin: created.recovery_pin,
        details: complaint ? "waiting" : "none",
      });
      // From here the typed details belong to this case, so /case has them too, skipped or not.
      if (typed) setComplaintDraft({ caseId: created.case_id, form, dirty: true });
      reset();
    } catch (err) {
      const lost = err instanceof ApiError && err.code === "unreachable";
      setError(
        errorText(err) +
          (lost ? " Everything you entered is still here. If a case was opened just before the connection dropped, it was never sent for review." : ""),
      );
      setBusy(false);
    }
  }

  const part = (title: string, step: IntakeStep, children: ReactNode) => (
    <section className="check-part">
      <div className="check-head">
        <h3>{title}</h3>
        <button type="button" className="btn small" onClick={() => setStep(step)} aria-label={`Change: ${title}`}>
          Change
        </button>
      </div>
      {children}
    </section>
  );

  return (
    <form className="panel" onSubmit={onSubmit}>
      <StepHead step="check">Check everything, then open your case</StepHead>
      <p className="panel-intro">Nothing has been sent yet.</p>
      <fieldset className="plain" disabled={busy}>
        {part(
          "Your safety answers",
          "safety",
          <dl className="complaint-read">
            <Answer term="Anyone under 18">No, everyone was 18 or older</Answer>
            <Answer term="Someone is threatening you now">{answers.threat === "yes" ? "Yes" : "No"}</Answer>
            <Answer term="Country (not sent)">{COUNTRIES.find((c) => c.value === answers.country)?.label}</Answer>
          </dl>,
        )}
        {part(
          "Your images",
          "images",
          <dl className="complaint-read">
            <Answer term="Fingerprints">
              {images.hashes.length}
              {frames > 0 && `, including ${frames === 1 ? "1 video frame" : `${frames} video frames`}`}
            </Answer>
            <Answer term="Shared without your consent">
              {shared === "yes" ? "Yes, they have been shared" : "Not yet, but threatened or feared"}
            </Answer>
          </dl>,
        )}
        {part(
          "What happened",
          "details",
          complaint ? (
            <ComplaintRead complaint={complaint} />
          ) : (
            <p className="muted check-skipped">
              Skipped. You can add this later on your case page.
              {typed && " What you typed isn't part of the case, but it stays in this tab."}
            </p>
          ),
        )}

        <section className="check-part">
          <h3>Good-faith statement</h3>
          <div className="choices">
            <Choice type="checkbox" checked={statement.depicted} onChange={(depicted) => tick({ depicted })} required>
              I am the person shown in these images, or I'm authorised to act for them.
            </Choice>
            <Choice type="checkbox" checked={statement.intimate} onChange={(intimate) => tick({ intimate })} required>
              The images are intimate, and everyone in them was 18 or older when they were taken.
            </Choice>
            <Choice type="checkbox" checked={statement.goodFaith} onChange={(goodFaith) => tick({ goodFaith })} required>
              I'm reporting in good faith and what I've said here is true.
            </Choice>
          </div>
        </section>

        <details className="payload">
          <summary>What leaves your device</summary>
          <p className="note">When you open the case, this and nothing else:</p>
          <pre>{JSON.stringify(request, null, 2)}</pre>
          {complaint && (
            <>
              <p className="note">After you have saved your key and choose to send, your incident details:</p>
              <pre>{JSON.stringify(complaint, null, 2)}</pre>
            </>
          )}
          <p className="note">Open your browser's DevTools, Network tab, to check it yourself.</p>
        </details>

        <div className="row intake-submit">
          <button type="submit" className="btn primary">
            {busy ? "Opening your case…" : "Open my case"}
          </button>
          <button type="button" className="btn" onClick={() => setStep("details")}>
            Back
          </button>
        </div>
      </fieldset>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
    </form>
  );
}

function Answer({ term, children }: { term: string; children: ReactNode }) {
  return (
    <div>
      <dt>{term}</dt>
      <dd>{children}</dd>
    </div>
  );
}
