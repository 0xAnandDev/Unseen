import { useState, type FormEvent } from "react";
import { errorText, useSecondsLeft } from "../case/CaseSession";
import { ApiError, startReviewerSession } from "../lib/api";
import { formatCountdown } from "../lib/caseInfo";
import { checkReviewerId, checkReviewerKey } from "../lib/review";
import { useReviewerSession } from "./ReviewerSession";

export function ReviewerSignIn() {
  const { start, ended } = useReviewerSession();
  const [reviewerId, setReviewerId] = useState("");
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pausedUntil, setPausedUntil] = useState<number | null>(null);
  const secondsLeft = useSecondsLeft(pausedUntil);
  const paused = secondsLeft > 0;

  async function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (busy || paused) return;
    setError(null);
    const id = checkReviewerId(reviewerId);
    if (!id) {
      setError("A reviewer ID has 1 to 64 letters, digits or the characters . _ - @");
      return;
    }
    const cleanKey = checkReviewerKey(key);
    if (!cleanKey) {
      setError("That doesn't look like a reviewer key. It has 64 characters, 0 to 9 and a to f.");
      return;
    }
    setBusy(true);
    try {
      start(await startReviewerSession(id, cleanKey));
    } catch (err) {
      setBusy(false);
      if (err instanceof ApiError && err.status === 429 && err.retryAfter !== null) {
        setPausedUntil(Date.now() + err.retryAfter * 1000);
      } else if (err instanceof ApiError && err.status === 401) {
        setError("Wrong reviewer key.");
      } else {
        setError(errorText(err));
      }
    }
  }

  return (
    <div className="panel">
      <div className="step">Sign in</div>
      <h2 className="panel-title">Open the review queue</h2>
      <p className="panel-intro">
        You stay signed in for 15 minutes, on this page only. Leaving, reloading or closing it signs you out.
      </p>
      {ended && (
        <p className="notice" role="status">
          {ended === "expired"
            ? "Your 15 minutes are up, so you were signed out. Sign in again to carry on."
            : "Your session is no longer valid, so you were signed out. Sign in again to carry on."}
        </p>
      )}
      <form className="withdraw" onSubmit={onSubmit}>
        <label className="field">
          <span>Reviewer ID</span>
          <input
            value={reviewerId}
            onChange={(e) => setReviewerId(e.target.value)}
            placeholder="asha.r"
            required
            spellCheck={false}
            autoCapitalize="none"
            autoComplete="off"
          />
        </label>
        <label className="field">
          <span>Reviewer key</span>
          <input
            type="password"
            value={key}
            onChange={(e) => setKey(e.target.value)}
            required
            spellCheck={false}
            autoCapitalize="none"
            autoComplete="off"
          />
        </label>
        <div className="row">
          <button type="submit" className="btn primary" disabled={busy || paused}>
            {busy ? "Signing in…" : "Sign in"}
          </button>
        </div>
      </form>
      {paused && (
        <div className="notice bad">
          <span role="alert">Too many attempts from this connection.</span>{" "}
          <span>
            You can try again in{" "}
            <b className="clock" role="timer">
              {formatCountdown(secondsLeft)}
            </b>
            .
          </span>
        </div>
      )}
      {error && !paused && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <p className="note">
        Your reviewer ID is written to the audit log with every case you open or decide. All reviewers share one key, so
        always use your own ID.
      </p>
    </div>
  );
}
