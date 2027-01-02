import { useCallback, useEffect, useRef, useState } from "react";
import { errorText } from "../case/CaseSession";
import { ApiError, getReviewPartners, type PartnerHealthView } from "../lib/api";
import { useReviewerSession } from "./ReviewerSession";
import { Time } from "./Time";

export function PartnersPanel() {
  const { withToken } = useReviewerSession();
  const [partners, setPartners] = useState<PartnerHealthView[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const latest = useRef(0);

  const load = useCallback(async () => {
    const mine = ++latest.current;
    setLoading(true);
    setError(null);
    try {
      const list = await withToken(getReviewPartners);
      if (mine === latest.current) setPartners(list);
    } catch (e) {
      if (mine !== latest.current) return;
      setError(
        e instanceof ApiError && e.status === 403
          ? "Your role does not have permission to view partner health."
          : errorText(e),
      );
    } finally {
      if (mine === latest.current) setLoading(false);
    }
  }, [withToken]);

  const loaded = useRef(false);
  useEffect(() => {
    if (loaded.current) return;
    loaded.current = true;
    void load();
  }, [load]);

  return (
    <>
      <div className="step">Partners</div>
      <div className="row" style={{ justifyContent: "space-between", alignItems: "center" }}>
        <h2 className="panel-title review-heading" tabIndex={-1}>
          Partner health &amp; circuit breakers
        </h2>
        <button type="button" className="btn small" onClick={load} disabled={loading}>
          {loading ? "Loading…" : "Refresh"}
        </button>
      </div>
      <p className="panel-intro">
        Read-only delivery health across federated partner platforms. Webhook URLs and signing secrets are never shown
        here.
      </p>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {partners === null ? (
        loading && <p className="muted complaint-state">Loading partners…</p>
      ) : partners.length === 0 ? (
        <p className="review-empty">No partners are registered yet.</p>
      ) : (
        <div className="review-scroll">
          <table className="review-table">
            <thead>
              <tr>
                <th scope="col">Partner</th>
                <th scope="col">Mode</th>
                <th scope="col">Circuit</th>
                <th scope="col">Deliveries</th>
                <th scope="col">Outcomes</th>
                <th scope="col">Last success / failure</th>
              </tr>
            </thead>
            <tbody>
              {partners.map((p) => (
                <tr key={p.id}>
                  <th scope="row">
                    <div>{p.display_name}</div>
                    <small className="muted">
                      <code>{p.slug}</code>
                      {!p.enabled && " · disabled"}
                    </small>
                  </th>
                  <td>{p.is_sandbox ? "Sandbox" : "Production"}</td>
                  <td className={p.circuit_state === "open" ? "review-flag" : undefined}>
                    <strong>{p.circuit_state}</strong>
                    {p.consecutive_failures > 0 && ` (${p.consecutive_failures} fail)`}
                  </td>
                  <td>
                    {p.pending_count} pending · {p.dispatched_count} sent · {p.acknowledged_count} ack ·{" "}
                    {p.failed_count + p.dead_lettered_count} failed
                  </td>
                  <td>
                    {p.matched_outcomes} matched · {p.removed_outcomes} removed
                  </td>
                  <td>
                    {p.last_success_at ? (
                      <div>
                        OK: <Time at={p.last_success_at} />
                      </div>
                    ) : (
                      <div>OK: —</div>
                    )}
                    {p.last_failure_at && (
                      <div>
                        Fail: <Time at={p.last_failure_at} />
                      </div>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </>
  );
}
