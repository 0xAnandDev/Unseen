import { useState, type FormEvent } from "react";
import { Link } from "react-router";
import { ApiError, startCaseSession } from "../lib/api";
import { formatCountdown, normalizeCaseNumber, normalizePin } from "../lib/caseInfo";
import { errorText, useCaseSession, useSecondsLeft } from "./CaseSession";

/** A 429: either this case is locked, or this address sent too many requests. */
interface Pause {
  /** null = every case (rate limit). */
  caseNumber: string | null;
  until: number;
}

export function SignIn() {
  const { start, ended, complaintDraft } = useCaseSession();
  const [caseNumber, setCaseNumber] = useState("");
  const [pin, setPin] = useState("");
  const [showPin, setShowPin] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pause, setPause] = useState<Pause | null>(null);

  const secondsLeft = useSecondsLeft(pause?.until ?? null);
  // A locked case doesn't stop someone signing in to another one.
  const paused =
    pause !== null &&
    secondsLeft > 0 &&
    (pause.caseNumber === null || pause.caseNumber === normalizeCaseNumber(caseNumber));

  async function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (busy || paused) return;
    setError(null);
    const number = normalizeCaseNumber(caseNumber);
    if (!number) {
      setError("That doesn't look like a case number. It has the form UNS-XXXX-XXXX-XXXX.");
      return;
    }
    const cleanPin = normalizePin(pin);
    if (!cleanPin) {
      setError("That doesn't look like a recovery PIN. It has 16 letters and numbers.");
      return;
    }
    setBusy(true);
    try {
      start(number, await startCaseSession(number, cleanPin));
    } catch (err) {
      setBusy(false);
      if (err instanceof ApiError && err.status === 429 && err.retryAfter !== null) {
        const locked = err.code === "case_locked";
        setPause({ caseNumber: locked ? number : null, until: Date.now() + err.retryAfter * 1000 });
        if (locked) setPin("");
      } else if (err instanceof ApiError && err.status === 401) {
        setError("Wrong case number or recovery PIN. After 5 wrong PINs in a row, the case locks for a while.");
      } else {
        setError(errorText(err));
      }
    }
  }

  return (
    <div className="panel">
      <div className="step">Sign in</div>
      <h2 className="panel-title">Open your case</h2>
      <p className="panel-intro">
        Enter the case number and recovery PIN you saved. You stay signed in for 15 minutes, in this tab only.
        Reloading or closing the tab signs you out.
      </p>
      {ended && (
        <p className="notice" role="status">
          {ended === "expired"
            ? "Your 15 minutes are up, so we signed you out. Sign in again to carry on."
            : "Your session is no longer valid, so we signed you out. Sign in again to carry on."}
          {complaintDraft?.dirty &&
            " The incident details you hadn't saved are still in this tab. They come back when you sign in to the same case."}
        </p>
      )}
      <form className="withdraw" onSubmit={onSubmit}>
        <label className="field">
          <span>Case number</span>
          <input
            value={caseNumber}
            onChange={(e) => setCaseNumber(e.target.value)}
            placeholder="UNS-XXXX-XXXX-XXXX"
            required
            spellCheck={false}
            autoCapitalize="characters"
            autoComplete="off"
          />
        </label>
        <div className="field">
          <label htmlFor="recovery-pin">Recovery PIN</label>
          <div className="field-with-button">
            <input
              id="recovery-pin"
              type={showPin ? "text" : "password"}
              value={pin}
              onChange={(e) => setPin(e.target.value)}
              placeholder="XXXX-XXXX-XXXX-XXXX"
              required
              spellCheck={false}
              autoCapitalize="characters"
              autoComplete="off"
            />
            <button type="button" className="btn small" aria-pressed={showPin} onClick={() => setShowPin((s) => !s)}>
              {showPin ? "Hide PIN" : "Show PIN"}
            </button>
          </div>
        </div>
        <div className="row">
          <button type="submit" className="btn primary" disabled={busy || paused}>
            {busy ? "Signing in…" : "Sign in"}
          </button>
          <Link to="/intake" className="text-link">
            I don't have a case yet
          </Link>
        </div>
      </form>
      {paused && pause && (
        <div className="notice bad">
          {/* Announced once; the ticking clock itself is not read out every second. */}
          <span role="alert">
            {pause.caseNumber === null
              ? "Too many attempts from this connection."
              : "Too many wrong PINs, so this case is locked for now."}
          </span>{" "}
          <span>
            You can try again in <b className="clock" role="timer">{formatCountdown(secondsLeft)}</b>.
          </span>
        </div>
      )}
      {error && !paused && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <p className="note">
        Lost your PIN? For your safety nobody can recover it, but you can <Link to="/intake">open a new case</Link>.
      </p>
    </div>
  );
}
