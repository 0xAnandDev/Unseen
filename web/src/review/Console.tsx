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
import { BANDS, groupByBand, mayShowMinor, triageText } from "../lib/review";
import { CasePanel } from "./CasePanel";
import { useReviewerSession, type ReviewerSession } from "./ReviewerSession";
import { Time } from "./Time";

interface Message {
  ok: boolean;
  text: string;
}

export function Console({ session }: { session: ReviewerSession }) {
  const { withToken, signOut } = useReviewerSession();
  const [cases, setCases] = useState<QueuedCase[] | null>(null);
  const [sort, setSort] = useState<QueueSort>("triage");
  const [cursor, setCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState<null | "refresh" | "more">(null);
  const [queueError, setQueueError] = useState<string | null>(null);
  const [msg, setMsg] = useState<Message | null>(null);
  const [opening, setOpening] = useState<string | null>(null);
  const [open, setOpen] = useState<ReviewCase | null>(null);
  const secondsLeft = useSecondsLeft(session.expiresAt);

  // Only the newest load may change the list, so a slow answer can't bring a decided case back.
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
        if (mine === latest.current) setQueueError(errorText(e));
      } finally {
        if (mine === latest.current) setLoading(null);
      }
    },
    [withToken, sort],
  );

  const loadedSort = useRef<QueueSort | null>(null);
  useEffect(() => {
    if (loadedSort.current === sort) return; // StrictMode runs effects twice in development
    loadedSort.current = sort;
    void load(null);
  }, [load, sort]);

  function changeSort(next: QueueSort) {
    if (next === sort) return;
    // The list and its cursor belong to the other order.
    setCases(null);
    setCursor(null);
    setSort(next);
  }

  // The button that was pressed is gone after switching view, so move focus to the new one.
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
    setOpening(caseNumber);
    setMsg(null);
    try {
      setOpen(await withToken((token) => getReviewCase(token, caseNumber)));
    } catch (e) {
      if (e instanceof ApiError && (e.status === 409 || e.status === 404)) {
        setMsg({ ok: false, text: `${caseNumber} is no longer open to reviewers. The person may have withdrawn it.` });
        void load(null);
      } else {
        setMsg({ ok: false, text: errorText(e) });
      }
    } finally {
      setOpening(null);
    }
  }

  function decided(caseNumber: string, message: Message) {
    // Gone from the list even if the refresh fails.
    setCases((old) => old?.filter((c) => c.case_number !== caseNumber) ?? null);
    setOpen(null);
    setMsg(message);
    void load(null);
  }

  const row = (c: QueuedCase) => (
    <tr key={c.case_number}>
      <th scope="row">
        <button
          type="button"
          className="review-open"
          onClick={() => openCase(c.case_number)}
          disabled={opening !== null}
        >
          {c.case_number}
        </button>
      </th>
      <td className={mayShowMinor(c.attestation) ? "review-flag" : undefined}>
        {sort === "oldest" && <b>{BANDS.find((b) => b.band === c.triage?.band)?.label}: </b>}
        {triageText(c.triage)}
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
            {session.reviewerId}, session ends in{" "}
            <b className="clock" role="timer">
              {formatCountdown(secondsLeft)}
            </b>
          </span>
        </span>
        <div className="row">
          {!open && (
            <button type="button" className="btn small" onClick={() => load(null)} disabled={loading !== null}>
              {loading === "refresh" ? "Loading…" : "Refresh"}
            </button>
          )}
          <button type="button" className="btn small" onClick={signOut}>
            Sign out
          </button>
        </div>
      </div>

      {open ? (
        <CasePanel
          key={open.case_number}
          details={open}
          reviewerId={session.reviewerId}
          headingRef={heading}
          onBack={() => setOpen(null)}
          onDecided={(message) => decided(open.case_number, message)}
        />
      ) : (
        <>
          <div className="step">Pending review</div>
          <h2 className="panel-title review-heading" ref={heading} tabIndex={-1}>
            Cases waiting for a decision
          </h2>
          <p className="panel-intro">
            {sort === "triage"
              ? "Most urgent first, and longest waiting first within each group. Everything here is based on what the person answered."
              : "Longest waiting first, whatever the priority."}{" "}
            Opening a case is recorded in the audit log.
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
