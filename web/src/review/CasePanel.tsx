import { useId, useRef, useState, type FormEvent, type ReactNode, type Ref } from "react";
import { errorText } from "../case/CaseSession";
import { Confirm } from "../case/Dashboard";
import {
  ApiError,
  decideCase,
  getReviewCase,
  type ComplaintSummary,
  type DecisionRequest,
  type RejectionCode,
  type ReviewCase,
  type ReviewerRole,
} from "../lib/api";
import { attestationRows } from "../lib/attestation";
import { describeStatus } from "../lib/caseInfo";
import { categoryLabel, charCount } from "../lib/complaint";
import {
  canDecideCases,
  canFinalizeSecondApproval,
  conflictText,
  MAX_REASON,
  mayShowMinor,
  noteProblem,
  receiptText,
  rejectionLabel,
  REJECTIONS,
} from "../lib/review";
import { useReviewerSession } from "./ReviewerSession";
import { Time } from "./Time";

export function CasePanel({
  details,
  reviewerId,
  username,
  role,
  headingRef,
  onBack,
  onDecided,
}: {
  details: ReviewCase;
  reviewerId: string;
  username: string;
  role: ReviewerRole;
  headingRef: Ref<HTMLHeadingElement>;
  onBack: () => void;
  /** `keepInQueue` is true when a first approval leaves the case in `pending_review`. */
  onDecided: (message: { ok: boolean; text: string }, keepInQueue: boolean) => void;
}) {
  const status = describeStatus(details.status);
  const count = details.hashes.length;
  return (
    <>
      <button type="button" className="btn small review-back" onClick={onBack}>
        Back to the queue
      </button>
      <div className="step">{details.awaiting_second_approval ? "Awaiting second approval" : status.label}</div>
      <h2 className="case-status review-heading" ref={headingRef} tabIndex={-1}>
        <i className={status.tone} aria-hidden="true" />
        {details.case_number}
      </h2>
      <dl className="facts">
        <div>
          <dt>Opened</dt>
          <dd>
            <Time at={details.created_at} />
          </dd>
        </div>
        <div>
          <dt>{details.status === "pending_review" ? "Sent for review" : "Status changed"}</dt>
          <dd>
            <Time at={details.status_changed_at} />
          </dd>
        </div>
        <div>
          <dt>Hashes</dt>
          <dd>{count}</dd>
        </div>
      </dl>

      {details.awaiting_second_approval && details.first_approved_by && details.first_approved_at && (
        <p className="notice" role="status">
          <strong>Awaiting second approval.</strong> First approved by {details.first_approved_by} on{" "}
          <Time at={details.first_approved_at} />. A different senior reviewer must finalize approval before any
          webhook is sent.
        </p>
      )}

      <section className="review-block">
        <h3>Attestation</h3>
        {mayShowMinor(details.attestation) && (
          <p className="notice bad">
            {details.attestation.is_over_18_when_taken === false
              ? "The person who filed this says someone in the images was under 18."
              : "The person who filed this wasn't sure that everyone in the images was 18 or older."}
          </p>
        )}
        <dl className="complaint-read">
          {attestationRows(details.attestation).map((r) => (
            <Row key={r.question} term={r.question}>
              {r.answer}
            </Row>
          ))}
          <Row term="Confirmed">
            <Time at={details.attestation.attested_at} />, wording {details.attestation.version}
          </Row>
        </dl>
      </section>

      <section className="review-block">
        <h3>PDQ hashes</h3>
        <p className="note">Fingerprints only. Unseen never receives the images, so there is nothing to preview.</p>
        <ol className="review-hashes">
          {details.hashes.map((h) => (
            <li key={h}>
              <code>{h}</code>
            </li>
          ))}
        </ol>
      </section>

      <section className="review-block">
        <h3>Complaint summary</h3>
        {details.complaint ? (
          <Complaint complaint={details.complaint} />
        ) : (
          <p className="note">The person didn't add a written complaint.</p>
        )}
      </section>

      {details.review ? (
        <section className="review-block">
          <h3>Decision</h3>
          <dl className="complaint-read">
            {details.first_approved_by && details.first_approved_at && (
              <Row term="First approved">
                <Time at={details.first_approved_at} /> by {details.first_approved_by}
              </Row>
            )}
            <Row term={status.label}>
              <Time at={details.review.reviewed_at} /> by {details.review.reviewed_by}
            </Row>
            {details.review.rejection_code && (
              <Row term="Reason, shown to the person">{rejectionLabel(details.review.rejection_code)}</Row>
            )}
            {details.review.reason && <Row term="Internal note">{details.review.reason}</Row>}
          </dl>
        </section>
      ) : canDecideCases(role) ? (
        <Decide
          caseNumber={details.case_number}
          count={count}
          minor={mayShowMinor(details.attestation)}
          reviewerId={reviewerId}
          username={username}
          role={role}
          awaitingSecond={details.awaiting_second_approval}
          requiresSecond={details.requires_second_approval}
          firstApprovedById={details.first_approved_by_id}
          firstApprovedBy={details.first_approved_by}
          onDecided={onDecided}
        />
      ) : null}
    </>
  );
}

/** Links are plain text, so nobody opens one by accident. */
function Complaint({ complaint: c }: { complaint: ComplaintSummary }) {
  return (
    <>
      <p className="note">
        Decrypted for this review. The person's location, their reason for any delay and what they wrote about the
        suspect are left out.
      </p>
      <dl className="complaint-read">
        <Row term="Category">{categoryLabel(c.category)}</Row>
        {c.sub_category && <Row term="Sub-category">{c.sub_category}</Row>}
        <Row term="Incident">
          <Time at={c.incident_at} />
        </Row>
        <Row term="What happened">{c.narrative}</Row>
        {c.platforms.map((p, i) => (
          <Row key={i} term={`Platform ${i + 1}`}>
            {[p.platform_name, ...p.profile_or_post_urls].join("\n")}
          </Row>
        ))}
        <Row term="Reported anonymously">{c.anonymous ? "Yes" : "No"}</Row>
        <Row term="Suspect details">{c.has_suspect_details ? "Given, not shown here" : "None"}</Row>
        <Row term="Last saved">
          <Time at={c.updated_at} />
        </Row>
      </dl>
    </>
  );
}

function Decide({
  caseNumber,
  count,
  minor,
  reviewerId,
  username,
  role,
  awaitingSecond,
  requiresSecond,
  firstApprovedById,
  firstApprovedBy,
  onDecided,
}: {
  caseNumber: string;
  count: number;
  minor: boolean;
  reviewerId: string;
  username: string;
  role: ReviewerRole;
  awaitingSecond: boolean;
  requiresSecond: boolean;
  firstApprovedById: string | null;
  firstApprovedBy: string | null;
  onDecided: (message: { ok: boolean; text: string }, keepInQueue: boolean) => void;
}) {
  const { withToken } = useReviewerSession();
  const [step, setStep] = useState<null | "approve" | "reject">(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [code, setCode] = useState<RejectionCode | "">(minor ? "possible_minor" : "");
  const [note, setNote] = useState("");
  const [requestSecond, setRequestSecond] = useState(false);
  const [tried, setTried] = useState(false);
  const select = useRef<HTMLSelectElement>(null);
  const box = useRef<HTMLTextAreaElement>(null);
  const id = useId();
  const problem = tried ? noteProblem(code, note) : null;

  const isSelfFirstApproval = awaitingSecond && firstApprovedById === reviewerId;
  const secondApprovalBlocked = awaitingSecond && (!canFinalizeSecondApproval(role) || isSelfFirstApproval);
  const approveDisabled = minor || secondApprovalBlocked;

  async function decide(request: DecisionRequest) {
    setBusy(true);
    setError(null);
    try {
      const receipt = await withToken((token) => decideCase(token, caseNumber, request));
      onDecided({ ok: true, text: receiptText(receipt) }, receipt.awaiting_second_approval);
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        const now = await withToken((token) => getReviewCase(token, caseNumber)).catch(() => null);
        onDecided({ ok: false, text: conflictText(caseNumber, now, username) }, false);
        return;
      }
      if (e instanceof ApiError && e.status === 403) {
        setError(e.message || "Your role does not allow finalizing this decision.");
        setBusy(false);
        return;
      }
      setError(
        e instanceof ApiError && e.code === "unreachable"
          ? "The connection dropped, so this decision may or may not have been recorded. It's safe to try again: a case can only be decided once."
          : errorText(e),
      );
      setBusy(false);
    }
  }

  function reject(e: FormEvent) {
    e.preventDefault();
    if (busy) return;
    setTried(true);
    if (!code) return select.current?.focus();
    if (noteProblem(code, note)) return box.current?.focus();
    void decide({ decision: "reject", rejection_code: code, reason: note.trim() || null });
  }

  function cancel() {
    setStep(null);
    setError(null);
    setTried(false);
  }

  const hashes = count === 1 ? "1 hash" : `${count} hashes`;
  const approveLabel = awaitingSecond
    ? "Finalize second approval"
    : requiresSecond || requestSecond
      ? "Record first approval"
      : "Approve";

  return (
    <section className="review-block">
      <h3>Decision</h3>
      {step === null && (
        <>
          {minor ? (
            <p className="notice bad" id={`${id}-minor`}>
              This case can't be approved, because it may show someone under 18. Reject it as{" "}
              <b>{rejectionLabel("possible_minor")}</b>: the person is then shown the services made for this.
            </p>
          ) : isSelfFirstApproval ? (
            <p className="notice" id={`${id}-dual`}>
              You recorded the first approval on this case. A different senior reviewer must finalize it.
            </p>
          ) : secondApprovalBlocked ? (
            <p className="notice" id={`${id}-dual`}>
              First approved by {firstApprovedBy ?? "another reviewer"}. A senior reviewer must finalize this second
              approval.
            </p>
          ) : awaitingSecond ? (
            <p className="note">
              First approved by {firstApprovedBy ?? "another reviewer"}. Finalizing sends the {hashes} to partner
              platforms.
            </p>
          ) : requiresSecond ? (
            <p className="note">
              This high-risk case requires two-person approval. Your approval keeps it in{" "}
              <code>pending_review</code> until a distinct senior reviewer finalizes it.
            </p>
          ) : (
            <p className="note">
              Approving sends the {count === 1 ? "hash" : "hashes"} to partner platforms. Rejecting sends nothing. If what
              the person wrote suggests that someone shown was under 18, reject it for that reason. A case is decided
              once, and reviewers can't undo it.
            </p>
          )}
          {!minor && !awaitingSecond && !requiresSecond && (
            <label className="field" style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <input
                type="checkbox"
                checked={requestSecond}
                onChange={(e) => setRequestSecond(e.target.checked)}
              />
              <span>Request a second review from a senior reviewer before sending webhooks</span>
            </label>
          )}
          <div className="row dossier-actions">
            <button
              type="button"
              className="btn primary"
              onClick={() => setStep("approve")}
              disabled={approveDisabled}
              aria-describedby={minor ? `${id}-minor` : secondApprovalBlocked ? `${id}-dual` : undefined}
            >
              {approveLabel}
            </button>
            <button type="button" className="btn danger" onClick={() => setStep("reject")}>
              Reject
            </button>
          </div>
        </>
      )}
      {step === "approve" && (
        <div className="review-confirm">
          <Confirm
            question={
              awaitingSecond
                ? `Finalize second approval for ${caseNumber} and send ${hashes} to partner platforms?`
                : requiresSecond || requestSecond
                  ? `Record first approval for ${caseNumber}? No webhook is sent until a distinct senior reviewer finalizes it.`
                  : `Approve ${caseNumber} and send ${hashes} to partner platforms?`
            }
            yes={busy ? "Saving…" : awaitingSecond ? "Yes, finalize approval" : "Yes, approve it"}
            busy={busy}
            onYes={() =>
              decide(
                requestSecond && !awaitingSecond && !requiresSecond
                  ? { decision: "approve", request_second_review: true }
                  : { decision: "approve" },
              )
            }
            onNo={cancel}
          />
        </div>
      )}
      {step === "reject" && (
        <form className="complaint review-reject" onSubmit={reject} noValidate>
          <div className="field">
            <label htmlFor={`${id}-code`}>Reason for rejecting</label>
            <select
              id={`${id}-code`}
              ref={select}
              value={code}
              onChange={(e) => setCode(e.target.value as RejectionCode | "")}
              disabled={busy}
              required
              autoFocus
              aria-invalid={tried && !code}
              aria-describedby={tried && !code ? `${id}-code-hint ${id}-code-error` : `${id}-code-hint`}
            >
              <option value="">Choose one</option>
              {REJECTIONS.map((r) => (
                <option key={r.code} value={r.code}>
                  {r.label}
                </option>
              ))}
            </select>
            <small id={`${id}-code-hint`}>
              {code === "possible_minor"
                ? "The person sees this on their case page, with links to Take It Down and to help in their country."
                : code === "other"
                  ? "The person only sees that the case was rejected."
                  : "The person sees this on their case page, in gentler words."}
            </small>
            {tried && !code && (
              <small id={`${id}-code-error`} className="field-error" role="alert">
                Choose why this case is rejected.
              </small>
            )}
          </div>
          <div className="field">
            <div className="field-head">
              <label htmlFor={id}>
                Internal note
                {code !== "other" && <span className="optional"> (optional)</span>}
              </label>
              <span className={`counter${charCount(note) > MAX_REASON ? " over" : ""}`}>
                {charCount(note)} / {MAX_REASON}
              </span>
            </div>
            <textarea
              id={id}
              ref={box}
              rows={4}
              value={note}
              onChange={(e) => setNote(e.target.value)}
              disabled={busy}
              required={code === "other"}
              spellCheck={false}
              autoComplete="off"
              aria-invalid={problem !== null}
              aria-describedby={problem ? `${id}-hint ${id}-error` : `${id}-hint`}
            />
            <small id={`${id}-hint`}>
              Stored unencrypted with the case, so leave personal details out. The person who filed the case doesn't see
              it.
            </small>
            {problem && (
              <small id={`${id}-error`} className="field-error" role="alert">
                {problem}
              </small>
            )}
          </div>
          <div className="row dossier-actions">
            <button type="submit" className="btn danger" disabled={busy}>
              {busy ? "Rejecting…" : "Reject this case"}
            </button>
            <button type="button" className="btn" onClick={cancel} disabled={busy}>
              Cancel
            </button>
          </div>
        </form>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}

function Row({ term, children }: { term: string; children: ReactNode }) {
  return (
    <div>
      <dt>{term}</dt>
      <dd>{children}</dd>
    </div>
  );
}
