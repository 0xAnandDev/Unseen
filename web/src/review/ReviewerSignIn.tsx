import { useRef, useState, type FormEvent } from "react";
import { errorText, useSecondsLeft } from "../case/CaseSession";
import { ApiError, startReviewerSession } from "../lib/api";
import { formatCountdown } from "../lib/caseInfo";
import { checkTotpCode, checkUsername } from "../lib/review";
import { useReviewerSession } from "./ReviewerSession";

export function ReviewerSignIn() {
  const { start, ended } = useReviewerSession();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [totpCode, setTotpCode] = useState("");
  const [mfaPrompted, setMfaPrompted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pausedUntil, setPausedUntil] = useState<number | null>(null);
  const secondsLeft = useSecondsLeft(pausedUntil);
  const paused = secondsLeft > 0;
  const totpInput = useRef<HTMLInputElement>(null);

  async function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (busy || paused) return;
    setError(null);
    const cleanUser = checkUsername(username);
    if (!cleanUser) {
      setError("A username has 1 to 64 letters, digits or the characters . _ - @");
      return;
    }
    if (!password) {
      setError("Enter your password.");
      return;
    }
    const cleanCode = checkTotpCode(totpCode);
    if (cleanCode === false) {
      setError("An authenticator code is 6 digits.");
      return;
    }
    if (mfaPrompted && !cleanCode) {
      setError("Enter the 6-digit code from your authenticator app.");
      totpInput.current?.focus();
      return;
    }
    setBusy(true);
    try {
      start(await startReviewerSession(cleanUser, password, cleanCode ?? undefined));
    } catch (err) {
      setBusy(false);
      if (err instanceof ApiError && err.status === 429 && err.retryAfter !== null) {
        setPausedUntil(Date.now() + err.retryAfter * 1000);
        setError(
          err.code === "account_locked"
            ? "Too many failed sign-in attempts for this account."
            : "Too many attempts from this connection.",
        );
      } else if (err instanceof ApiError && err.status === 401 && err.code === "mfa_required") {
        setMfaPrompted(true);
        setError("Enter the 6-digit code from your authenticator app to finish signing in.");
        setTimeout(() => totpInput.current?.focus(), 0);
      } else if (err instanceof ApiError && err.status === 401) {
        setError(
          mfaPrompted
            ? "Invalid or already used authenticator code, or wrong password."
            : "Wrong username or password.",
        );
      } else {
        setError(errorText(err));
      }
    }
  }

  return (
    <div className="panel">
      <div className="step">Sign in</div>
      <h2 className="panel-title">Open the reviewer console</h2>
      <p className="panel-intro">
        You stay signed in for 15 minutes, on this page only. Leaving, reloading or closing it signs you out.
      </p>
      {ended && (
        <p className="notice" role="status">
          {ended === "expired"
            ? "Your 15 minutes are up, so you were signed out. Sign in again to carry on."
            : "Your session was revoked or is no longer valid, so you were signed out. Sign in again to carry on."}
        </p>
      )}
      <form className="withdraw" onSubmit={onSubmit}>
        <label className="field">
          <span>Username</span>
          <input
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            placeholder="asha.r"
            required
            spellCheck={false}
            autoCapitalize="none"
            autoComplete="username"
          />
        </label>
        <label className="field">
          <span>Password</span>
          <input
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            required
            autoComplete="current-password"
          />
        </label>
        <label className="field">
          <span>
            Authenticator code{!mfaPrompted && <span className="optional"> (if MFA is enabled)</span>}
          </span>
          <input
            ref={totpInput}
            inputMode="numeric"
            pattern="[0-9 ]*"
            maxLength={12}
            placeholder="123456"
            value={totpCode}
            onChange={(e) => setTotpCode(e.target.value)}
            required={mfaPrompted}
            autoComplete="one-time-code"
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
          <span role="alert">{error ?? "Too many attempts."}</span>{" "}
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
        <p className={mfaPrompted && error.includes("finish signing in") ? "notice" : "error"} role="alert">
          {error}
        </p>
      )}
      <p className="note">
        Accounts are individual and managed by CLI only. Every sign-in, case inspection and decision is written to the
        tamper-evident audit log under your username.
      </p>
    </div>
  );
}
