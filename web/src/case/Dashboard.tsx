import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import {
  ApiError,
  getMyCase,
  rotateMyPin,
  submitMyCase,
  withdrawMyCase,
  type CaseDetails,
  type CaseView,
} from "../lib/api";
import { canSubmit, canWithdraw, describeStatus, formatCountdown } from "../lib/caseInfo";
import { errorText, useCaseSession, useSecondsLeft, type Session } from "./CaseSession";

type Busy = null | "refresh" | "submit" | "withdraw" | "rotate";
type Confirming = null | "withdraw" | "rotate";

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

function Time({ at }: { at: string }) {
  return <time dateTime={at}>{when.format(new Date(at))}</time>;
}

export function Dashboard({ session }: { session: Session }) {
  const { withToken, start, signOut, oneTimePin, setOneTimePin } = useCaseSession();
  const [details, setDetails] = useState<CaseDetails | null>(null);
  const [busy, setBusy] = useState<Busy>("refresh");
  const [confirming, setConfirming] = useState<Confirming>(null);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const secondsLeft = useSecondsLeft(session.expiresAt);

  const load = useCallback(async () => setDetails(await withToken(getMyCase)), [withToken]);

  async function run(kind: Exclude<Busy, null>, action: () => Promise<string | null>) {
    setBusy(kind);
    setMsg(null);
    try {
      const text = await action();
      if (text) setMsg({ ok: true, text });
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
      // The status changed somewhere else, for example in another tab: show the real one.
      if (e instanceof ApiError && e.status === 409) await load().catch(() => {});
    } finally {
      setBusy(null);
      setConfirming(null);
    }
  }

  const loaded = useRef(false);
  useEffect(() => {
    if (loaded.current) return; // StrictMode runs effects twice in development
    loaded.current = true;
    void run("refresh", async () => {
      await load();
      return null;
    });
  });

  const merge = (view: CaseView) => setDetails((d) => (d ? { ...d, ...view } : d));

  const refresh = () =>
    run("refresh", async () => {
      await load();
      return "Up to date.";
    });

  const submit = () =>
    run("submit", async () => {
      merge(await withToken(submitMyCase));
      return "Sent for review.";
    });

  const withdraw = () =>
    run("withdraw", async () => {
      merge(await withToken(withdrawMyCase));
      return "Case withdrawn.";
    });

  const rotate = (caseNumber: string) =>
    run("rotate", async () => {
      try {
        const next = await withToken(rotateMyPin);
        // The PIN first: it can't be fetched again.
        setOneTimePin({ kind: "rotated", caseNumber, pin: next.recovery_pin });
        start(next);
        setDetails((d) => (d ? { ...d, pin_rotated_at: next.pin_rotated_at } : d));
        return null;
      } catch (e) {
        if (e instanceof ApiError && (e.status === 0 || e.code === "unreachable")) {
          throw new Error(
            "The connection dropped before we got an answer, so your PIN may or may not have changed. Try again now. If that signs you out and your old PIN is refused, the PIN did change and this case can no longer be opened.",
          );
        }
        throw e;
      }
    });

  const bar = (
    <div className="case-bar">
      <span className="pill">
        <i aria-hidden="true" />
        <span>
          Session ends in <b className="clock" role="timer">{formatCountdown(secondsLeft)}</b>
        </span>
      </span>
      <div className="row">
        <button type="button" className="btn small" onClick={refresh} disabled={busy !== null}>
          {busy === "refresh" ? "Loading…" : "Refresh"}
        </button>
        <button type="button" className="btn small" onClick={signOut}>
          Sign out
        </button>
      </div>
    </div>
  );

  const message = msg && (
    <p className={msg.ok ? "success" : "error"} role={msg.ok ? "status" : "alert"}>
      {msg.text}
    </p>
  );

  if (!details) {
    return (
      <div className="panel">
        {bar}
        {message ?? <p className="muted">Loading your case…</p>}
      </div>
    );
  }

  const status = describeStatus(details.status);
  return (
    <>
      <div className="panel">
        {bar}
        <div className="step">Case {details.case_number}</div>
        <h2 className="case-status">
          <i className={status.tone} aria-hidden="true" />
          {status.label}
        </h2>
        <p className="panel-intro">{status.detail}</p>
        <dl className="facts case-facts">
          <Fact term="Fingerprints">{details.hash_count}</Fact>
          <Fact term="Opened">
            <Time at={details.created_at} />
          </Fact>
          <Fact term="Status changed">
            <Time at={details.status_changed_at} />
          </Fact>
          <Fact term="PIN last changed">
            {details.pin_rotated_at ? <Time at={details.pin_rotated_at} /> : "Never"}
          </Fact>
        </dl>
        {message}
      </div>

      <div className="panel">
        <div className="step">Actions</div>
        <h2 className="panel-title">Manage your case</h2>
        <ul className="case-actions">
          {canSubmit(details.status) && (
            <Action
              title="Submit for review"
              text="Send your case to a reviewer. Platforms only hear about it once it's approved."
            >
              <button type="button" className="btn primary" onClick={submit} disabled={busy !== null}>
                {busy === "submit" ? "Submitting…" : "Submit for review"}
              </button>
            </Action>
          )}

          <Action
            title="Change your recovery PIN"
            text="Do this if someone may have seen it. The old PIN stops working straight away, and anyone else signed in to this case is signed out."
          >
            {confirming === "rotate" ? (
              <Confirm
                question="Replace your PIN now? You'll need to save the new one."
                yes={busy === "rotate" ? "Changing…" : "Yes, change it"}
                busy={busy !== null}
                onYes={() => rotate(details.case_number)}
                onNo={() => setConfirming(null)}
              />
            ) : (
              <button
                type="button"
                className="btn"
                onClick={() => setConfirming("rotate")}
                disabled={busy !== null || oneTimePin !== null}
              >
                Change PIN
              </button>
            )}
            {oneTimePin && <p className="note">Save the PIN at the top of this page and hide it first.</p>}
          </Action>

          {canWithdraw(details.status) && (
            <Action
              title="Withdraw this case"
              text={
                details.status === "approved"
                  ? "Platforms are told to stop blocking your images. A withdrawn case can't be reopened."
                  : "The case ends and won't be sent to any platform. A withdrawn case can't be reopened."
              }
            >
              {confirming === "withdraw" ? (
                <Confirm
                  danger
                  question="Withdraw this case for good?"
                  yes={busy === "withdraw" ? "Withdrawing…" : "Yes, withdraw it"}
                  busy={busy !== null}
                  onYes={withdraw}
                  onNo={() => setConfirming(null)}
                />
              ) : (
                <button
                  type="button"
                  className="btn danger"
                  onClick={() => setConfirming("withdraw")}
                  disabled={busy !== null}
                >
                  Withdraw case
                </button>
              )}
            </Action>
          )}
        </ul>
      </div>
    </>
  );
}

function Fact({ term, children }: { term: string; children: ReactNode }) {
  return (
    <div>
      <dt>{term}</dt>
      <dd>{children}</dd>
    </div>
  );
}

function Action({ title, text, children }: { title: string; text: string; children: ReactNode }) {
  return (
    <li>
      <div>
        <h3>{title}</h3>
        <p>{text}</p>
      </div>
      <div className="case-action">{children}</div>
    </li>
  );
}

/** The second step of an action that can't be undone. Focus starts on the way out. */
function Confirm({
  question,
  yes,
  busy,
  danger,
  onYes,
  onNo,
}: {
  question: string;
  yes: string;
  busy: boolean;
  danger?: boolean;
  onYes: () => void;
  onNo: () => void;
}) {
  return (
    <div role="group" aria-label={question}>
      <p className="confirm-question">{question}</p>
      <div className="row">
        <button type="button" className={`btn ${danger ? "danger" : "primary"}`} onClick={onYes} disabled={busy}>
          {yes}
        </button>
        <button type="button" className="btn" onClick={onNo} disabled={busy} autoFocus>
          Cancel
        </button>
      </div>
    </div>
  );
}
