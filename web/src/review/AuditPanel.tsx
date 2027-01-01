import { useCallback, useEffect, useRef, useState } from "react";
import { errorText } from "../case/CaseSession";
import { ApiError, getReviewAudit, type AuditEventView } from "../lib/api";
import { useReviewerSession } from "./ReviewerSession";
import { Time } from "./Time";

function summarizeDetails(details: Record<string, unknown>): string {
  const parts = Object.entries(details)
    .filter(([, v]) => v !== null && v !== undefined && v !== "")
    .map(([k, v]) => `${k}=${typeof v === "string" ? v : JSON.stringify(v)}`);
  return parts.length > 0 ? parts.join(", ") : "—";
}

export function AuditPanel() {
  const { withToken } = useReviewerSession();
  const [events, setEvents] = useState<AuditEventView[] | null>(null);
  const [nextBeforeId, setNextBeforeId] = useState<number | null>(null);
  const [loading, setLoading] = useState<null | "refresh" | "more">(null);
  const [error, setError] = useState<string | null>(null);
  const latest = useRef(0);

  const load = useCallback(
    async (beforeId: number | null) => {
      const mine = ++latest.current;
      setLoading(beforeId === null ? "refresh" : "more");
      setError(null);
      try {
        const page = await withToken((token) => getReviewAudit(token, { limit: 50, beforeId }));
        if (mine !== latest.current) return;
        setEvents((old) => {
          if (beforeId === null || !old) return page.events;
          const seen = new Set(old.map((e) => e.id));
          return [...old, ...page.events.filter((e) => !seen.has(e.id))];
        });
        setNextBeforeId(page.next_before_id);
      } catch (e) {
        if (mine !== latest.current) return;
        if (e instanceof ApiError && e.status === 403) {
          setError("Your role does not have permission to view the audit log.");
        } else {
          setError(errorText(e));
        }
      } finally {
        if (mine === latest.current) setLoading(null);
      }
    },
    [withToken],
  );

  const loaded = useRef(false);
  useEffect(() => {
    if (loaded.current) return;
    loaded.current = true;
    void load(null);
  }, [load]);

  return (
    <>
      <div className="step">Audit log</div>
      <div className="row" style={{ justifyContent: "space-between", alignItems: "center" }}>
        <h2 className="panel-title review-heading" tabIndex={-1}>
          Read-only audit metadata
        </h2>
        <button type="button" className="btn small" onClick={() => load(null)} disabled={loading !== null}>
          {loading === "refresh" ? "Loading…" : "Refresh"}
        </button>
      </div>
      <p className="panel-intro">
        Tamper-evident record of account and case actions, newest first. Contains no plaintext complaints, hashes, or
        IP addresses.
      </p>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {events === null ? (
        loading && <p className="muted complaint-state">Loading audit log…</p>
      ) : events.length === 0 ? (
        <p className="review-empty">No audit events yet.</p>
      ) : (
        <div className="review-scroll">
          <table className="review-table">
            <thead>
              <tr>
                <th scope="col">ID</th>
                <th scope="col">Time</th>
                <th scope="col">Action</th>
                <th scope="col">Actor</th>
                <th scope="col">Case</th>
                <th scope="col">Metadata</th>
              </tr>
            </thead>
            <tbody>
              {events.map((e) => (
                <tr key={e.id}>
                  <td>{e.id}</td>
                  <td>
                    <Time at={e.occurred_at} />
                  </td>
                  <td>
                    <code>{e.action}</code>
                  </td>
                  <td>
                    {e.actor_type}
                    {e.actor_id ? `: ${e.actor_id}` : ""}
                  </td>
                  <td>{e.case_number ?? "—"}</td>
                  <td>{summarizeDetails(e.details)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {events !== null && nextBeforeId !== null && (
        <div className="row dossier-actions">
          <button type="button" className="btn" onClick={() => load(nextBeforeId)} disabled={loading !== null}>
            {loading === "more" ? "Loading…" : "Load older events"}
          </button>
        </div>
      )}
    </>
  );
}
