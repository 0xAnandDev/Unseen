import { useCallback, useEffect, useRef, useState } from "react";
import { errorText, useSecondsLeft } from "../case/CaseSession";
import {
  ApiError,
  getReviewCase,
  getReviewQueue,
  type QueuedCase,
  type QueueSort,
  type ReviewCase,
} from "../lib/api";
import { attestationSummary } from "../lib/attestation";
import { formatCountdown } from "../lib/caseInfo";
import {
  BANDS,
  canInspectCases,
  canViewAudit,
  groupByBand,
  mayShowMinor,
  roleLabel,
  triageText,
} from "../lib/review";
import { AuditPanel } from "./AuditPanel";
import { CasePanel } from "./CasePanel";
import { PartnersPanel } from "./PartnersPanel";
import { useReviewerSession, type ReviewerSession } from "./ReviewerSession";
import { Time } from "./Time";

interface Message {
  ok: boolean;
  text: string;
}

type Tab = "queue" | "audit" | "partners";

export function Console({ session }: { session: ReviewerSession }) {
  const { withToken, signOut } = useReviewerSession();
  const inspectAllowed = canInspectCases(session.role);
  const auditAllowed = canViewAudit(session.role);
  const [tab, setTab] = useState<Tab>(session.role === "auditor" ? "audit" : "queue");
  const [cases, setCases] = useState<QueuedCase[] | null>(null);
  const [sort, setSort] = useState<QueueSort>("triage");
  const [cursor, setCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState<null | "refresh" | "more">(null);
  const [queueError, setQueueError] = useState<string | null>(null);
  const [msg, setMsg] = useState<Message | null>(null);
  const [opening, setOpening] = useState<string | null>(null);
  const [open, setOpen] = useState<ReviewCase | null>(null);
  const secondsLeft = useSecondsLeft(session.expiresAt);

  const latest = useRef(0);
  const load = useCallback(
    async (from: string | null) => {
      const mine = ++latest.current;
      setLoading(from === null ? "refresh" : "more");
      setQueueError(null);
      try {
        const page = await withToken((token) => getReviewQueue(token, sort, from));
        if (mine !== latest.current) return;
        setCases((old) => {
          if (from === null || !old) return page.cases;
          const seen = new Set(old.map((c) => c.case_number));
          return [...old, ...page.cases.filter((c) => !seen.has(c.case_number))];
        });
        setCursor(page.next_cursor);
      } catch (e) {
        if (mine === latest.current) {
          setQueueError(
            e instanceof ApiError && e.status === 403
              ? "Your role does not have permission to view this queue."
              : errorText(e),
          );
        }
      } finally {
        if (mine === latest.current) setLoading(null);
      }
    },
    [withToken, sort],
  );

  const loadedSort = useRef<QueueSort | null>(null);
  useEffect(() => {
    if (tab !== "queue") return;
    if (loadedSort.current === sort) return;
    loadedSort.current = sort;
    void load(null);
  }, [load, sort, tab]);

  function changeSort(next: QueueSort) {
    if (next === sort) return;
    setCases(null);
    setCursor(null);
    setSort(next);
  }

  const heading = useRef<HTMLHeadingElement>(null);
  const shown = open?.case_number ?? null;
  const before = useRef(shown);
  useEffect(() => {
    if (before.current === shown) return;
    before.current = shown;
    heading.current?.focus({ preventScroll: true });
    heading.current?.scrollIntoView({ block: "center" });
  }, [shown]);

  /** Called from a click, never from an effect: each look at a case is written to the audit log. */
  async function openCase(caseNumber: string) {
    if (!inspectAllowed) return;
    setOpening(caseNumber);
    setMsg(null);
    try {
      setOpen(await withToken((token) => getReviewCase(token, caseNumber)));
    } catch (e) {
      if (e instanceof ApiError && e.status === 403) {
        setMsg({ ok: false, text: "Your role does not allow opening case details." });
      } else if (e instanceof ApiError && (e.status === 409 || e.status === 404)) {
        setMsg({ ok: false, text: `${caseNumber} is no longer open to reviewers. The person may have withdrawn it.` });
        void load(null);
      } else {
        setMsg({ ok: false, text: errorText(e) });
      }
    } finally {
      setOpening(null);
    }
  }

  function decided(caseNumber: string, message: Message, keepInQueue: boolean) {
    if (!keepInQueue) {
      setCases((old) => old?.filter((c) => c.case_number !== caseNumber) ?? null);
    }
    setOpen(null);
    setMsg(message);
    void load(null);
  }

  const row = (c: QueuedCase) => (
    <tr key={c.case_number}>
      <th scope="row">
        {inspectAllowed ? (
          <button
            type="button"
            className="review-open"
            onClick={() => openCase(c.case_number)}
            disabled={opening !== null}
          >
            {c.case_number}
          </button>
        ) : (
          <span>{c.case_number}</span>
        )}
      </th>
      <td className={mayShowMinor(c.attestation) ? "review-flag" : undefined}>
        {sort === "oldest" && <b>{BANDS.find((b) => b.band === c.triage?.band)?.label}: </b>}
        {triageText(c.triage)}
        {c.awaiting_second_approval && (
          <div>
            <strong>Awaiting second approval</strong>
            {c.first_approved_by ? ` (first: ${c.first_approved_by})` : ""}
          </div>
        )}
      </td>
      <td>{opening === c.case_number ? "Opening…" : <Time at={c.status_changed_at} />}</td>
      <td>{c.hash_count}</td>
      <td>{attestationSummary(c.attestation)}</td>
      <td>{c.has_complaint ? "Attached, encrypted" : "None"}</td>
    </tr>
  );

  return (
    <div className="panel">
      <div className="case-bar">
        <span className="pill">
          <i aria-hidden="true" />
          <span>
            {session.username} <strong className="role-badge">({roleLabel(session.role)})</strong>, session ends in{" "}
            <b className="clock" role="timer">
              {formatCountdown(secondsLeft)}
            </b>
          </span>
        </span>
        <div className="row">
          {!open && tab === "queue" && (
            <button type="button" className="btn small" onClick={() => load(null)} disabled={loading !== null}>
              {loading === "refresh" ? "Loading…" : "Refresh"}
            </button>
          )}
          <button type="button" className="btn small" onClick={signOut}>
            Sign out
          </button>
        </div>
      </div>

      {!open && auditAllowed && (
        <div className="row review-sort" role="tablist" aria-label="Reviewer console sections">
          {session.role === "auditor" ? (
            <>
              <button
                type="button"
                role="tab"
                aria-selected={tab === "audit"}
                className={`btn small${tab === "audit" ? " primary" : ""}`}
                onClick={() => setTab("audit")}
              >
                Audit log
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={tab === "queue"}
                className={`btn small${tab === "queue" ? " primary" : ""}`}
                onClick={() => setTab("queue")}
              >
                Queue metadata
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={tab === "partners"}
                className={`btn small${tab === "partners" ? " primary" : ""}`}
                onClick={() => setTab("partners")}
              >
                Partners
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                role="tab"
                aria-selected={tab === "queue"}
                className={`btn small${tab === "queue" ? " primary" : ""}`}
                onClick={() => setTab("queue")}
              >
                Queue
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={tab === "audit"}
                className={`btn small${tab === "audit" ? " primary" : ""}`}
                onClick={() => setTab("audit")}
              >
                Audit log
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={tab === "partners"}
                className={`btn small${tab === "partners" ? " primary" : ""}`}
                onClick={() => setTab("partners")}
              >
                Partners
              </button>
            </>
          )}
        </div>
      )}

      {open ? (
        <CasePanel
          key={open.case_number}
          details={open}
          reviewerId={session.reviewerId}
          username={session.username}
          role={session.role}
          headingRef={heading}
          onBack={() => setOpen(null)}
          onDecided={(message, keepInQueue) => decided(open.case_number, message, keepInQueue)}
        />
      ) : tab === "audit" && auditAllowed ? (
        <AuditPanel />
      ) : tab === "partners" && auditAllowed ? (
        <PartnersPanel />
      ) : (
        <>
          <div className="step">{inspectAllowed ? "Pending review" : "Read-only queue metadata"}</div>
          <h2 className="panel-title review-heading" ref={heading} tabIndex={-1}>
            {inspectAllowed ? "Cases waiting for a decision" : "Queue metadata overview"}
          </h2>
          <p className="panel-intro">
            {inspectAllowed
              ? sort === "triage"
                ? "Most urgent first, and longest waiting first within each group. Opening a case is recorded in the audit log."
                : "Longest waiting first, whatever the priority. Opening a case is recorded in the audit log."
              : "Auditor view shows metadata only. Complaint decryption, hashes, and decision actions are disabled for this role."}
          </p>
          <div className="row review-sort" role="group" aria-label="Order of the queue">
            {(["triage", "oldest"] as const).map((s) => (
              <button
                key={s}
                type="button"
                className={`btn small${s === sort ? " primary" : ""}`}
                aria-pressed={s === sort}
                onClick={() => changeSort(s)}
              >
                {s === "triage" ? "By priority" : "Oldest first"}
              </button>
            ))}
          </div>
          {msg && (
            <p className={`notice${msg.ok ? "" : " bad"}`} role={msg.ok ? "status" : "alert"}>
              {msg.text}
            </p>
          )}
          {queueError && (
            <p className="error" role="alert">
              {queueError}
            </p>
          )}
          {cases === null ? (
            loading && <p className="muted complaint-state">Loading the queue…</p>
          ) : cases.length === 0 && cursor === null ? (
            <p className="review-empty">No cases are waiting for review.</p>
          ) : (
            <div className="review-scroll">
              <table className="review-table">
                <thead>
                  <tr>
                    <th scope="col">Case number</th>
                    <th scope="col">Priority</th>
                    <th scope="col">Sent for review</th>
                    <th scope="col">Hashes</th>
                    <th scope="col">Attestation</th>
                    <th scope="col">Complaint</th>
                  </tr>
                </thead>
                {sort === "triage" ? (
                  groupByBand(cases).map((g) => (
                    <tbody key={g.band}>
                      <tr className="review-band">
                        <th scope="rowgroup" colSpan={6}>
                          {g.label}
                        </th>
                      </tr>
                      {g.cases.map(row)}
                    </tbody>
                  ))
                ) : (
                  <tbody>{cases.map(row)}</tbody>
                )}
              </table>
            </div>
          )}
          {cases !== null && cursor !== null && (
            <div className="row dossier-actions">
              <button type="button" className="btn" onClick={() => load(cursor)} disabled={loading !== null}>
                {loading === "more" ? "Loading…" : "Show more cases"}
              </button>
            </div>
          )}
        </>
      )}
    </div>
  );
}
