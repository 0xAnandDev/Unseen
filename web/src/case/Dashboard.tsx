import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import {
  ApiError,
  deleteMyDetails,
  getMyCase,
  getMyCaseStatus,
  rotateMyPin,
  submitMyCase,
  withdrawMyCase,
  type CaseDetails,
  type CaseView,
  type PartnerCaseStatus,
} from "../lib/api";
import { panelId, tabId, Tabs, type TabDef } from "../components/Tabs";
import { canSubmit, canWithdraw, describeStatus, formatCountdown, rejectionText } from "../lib/caseInfo";
import { errorText, useCaseSession, useSecondsLeft, type Session } from "./CaseSession";
import { ComplaintSection } from "./ComplaintSection";
import { DossierPanel } from "./DossierPanel";
import { PartnerStatus } from "./PartnerStatus";
import { Under18Referral } from "./SafetyQuestions";
import { TakedownTab } from "./TakedownTab";
import { useComplaint } from "./useComplaint";

type Busy = null | "refresh" | "submit" | "withdraw" | "rotate" | "delete";
type Confirming = null | "withdraw" | "rotate" | "delete" | "signout";

type CaseTab = "manage" | "incident" | "takedown" | "dossier";
const TAB_BASE = "case";
const TABS: TabDef<CaseTab>[] = [
  { id: "manage", label: "Manage case" },
  { id: "incident", label: "Incident details" },
  { id: "takedown", label: "Get it removed" },
  { id: "dossier", label: "Filing dossier" },
];

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

function Time({ at }: { at: string }) {
  return <time dateTime={at}>{when.format(new Date(at))}</time>;
}

export function Dashboard({ session }: { session: Session }) {
  const { withToken, start, signOut, oneTimePin, setOneTimePin, complaintDraft, setComplaintDraft, setNoticeDraft } = useCaseSession();
  const [details, setDetails] = useState<CaseDetails | null>(null);
  const [partners, setPartners] = useState<PartnerCaseStatus[]>([]);
  const [busy, setBusy] = useState<Busy>("refresh");
  const [confirming, setConfirming] = useState<Confirming>(null);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [tab, setTab] = useState<CaseTab>(complaintDraft?.dirty ? "incident" : "manage"); // unsaved typing first
  // Goes up with every refresh, so the complaint is read again too.
  const [version, setVersion] = useState(0);
  // Goes up when the saved details are deleted, so nothing of them stays on screen.
  const [wiped, setWiped] = useState(0);
  const complaint = useComplaint(details?.case_id ?? null, version);
  const unsaved = complaintDraft?.dirty === true;
  const secondsLeft = useSecondsLeft(session.expiresAt);

  const load = useCallback(async () => {
    const [d, st] = await Promise.all([
      withToken(getMyCase),
      withToken(getMyCaseStatus).catch(() => null),
    ]);
    setDetails(d);
    if (st && Array.isArray(st.partners)) setPartners(st.partners);
  }, [withToken]);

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
      setVersion((v) => v + 1);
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

  const deleteDetails = () =>
    run("delete", async () => {
      const { deleted, details_deleted_at } = await withToken(deleteMyDetails);
      complaint.setSaved(null);
      setComplaintDraft(null);
      setNoticeDraft(null);
      setWiped((n) => n + 1);
      setDetails((d) => (d ? { ...d, details_deleted_at } : d));
      return deleted
        ? "Your incident details and takedown tracker are deleted."
        : "Nothing was saved, so there was nothing to delete.";
    });

  const rotate = (caseNumber: string) =>
    run("rotate", async () => {
      try {
        const next = await withToken(rotateMyPin);
        // The PIN first: it can't be fetched again.
        setOneTimePin({ kind: "rotated", caseNumber, pin: next.recovery_pin });
        start(caseNumber, next);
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
        {confirming !== "signout" && (
          <button
            type="button"
            className="btn small"
            onClick={() => (unsaved ? setConfirming("signout") : signOut())}
          >
            Sign out
          </button>
        )}
      </div>
      {confirming === "signout" && (
        <Confirm
          danger
          question="Sign out and lose the incident details you haven't saved?"
          yes="Yes, sign out"
          busy={false}
          onYes={signOut}
          onNo={() => setConfirming(null)}
        />
      )}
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
  const panel = (key: CaseTab, children: ReactNode) => (
    <div
      id={panelId(TAB_BASE, key)}
      role="tabpanel"
      aria-labelledby={tabId(TAB_BASE, key)}
      hidden={tab !== key}
      className="tab-panel"
      tabIndex={0}
    >
      {children}
    </div>
  );
  return (
    <>
      <div className="panel">
        {bar}
        <div className="step">Case {details.case_number}</div>
        <h2 className="case-status">
          <i className={status.tone} aria-hidden="true" />
          {status.label}
        </h2>
        <p className="panel-intro">{rejectionText(details.rejection_code) ?? status.detail}</p>
        <dl className="facts case-facts">
          <Fact term="Fingerprints">{details.hash_count === 0 ? "Deleted" : details.hash_count}</Fact>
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
        {details.details_deleted_at && (
          <p className="note">
            Saved details were last deleted on <Time at={details.details_deleted_at} />.
          </p>
        )}
        <PartnerStatus partners={partners} />
        {message}
      </div>

      {details.rejection_code === "possible_minor" && <Under18Referral />}

      <div className="case-tabs">
        <Tabs base={TAB_BASE} label="Your case" tabs={TABS} active={tab} onChange={setTab} />
      </div>

      {panel(
        "manage",
        <div className="panel">
          <div className="step">Actions</div>
          <h2 className="panel-title">Manage your case</h2>
          <ul className="case-actions">
            {canSubmit(details.status) && (
              <Action
                title="Submit for review"
                text="Send your case to a reviewer. Platforms only hear about it once it's approved. A case that isn't submitted within 30 days of being opened may be deleted."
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

            <Action
              title="Delete your details"
              text={`Removes your saved incident details and your takedown tracker from our database. Your case and its fingerprints stay.${
                details.status === "pending_review" ? " The reviewer will decide without your details." : ""
              }`}
            >
              {confirming === "delete" ? (
                <Confirm
                  danger
                  question="Delete your incident details and takedown tracker for good? Anything you're still typing on this page goes too. We can't bring it back, so save your filing dossier first if you need it."
                  yes={busy === "delete" ? "Deleting…" : "Yes, delete them"}
                  busy={busy !== null}
                  onYes={deleteDetails}
                  onNo={() => setConfirming(null)}
                />
              ) : (
                <button
                  type="button"
                  className="btn danger"
                  onClick={() => setConfirming("delete")}
                  disabled={busy !== null}
                >
                  Delete my details now
                </button>
              )}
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
                    question={
                      unsaved
                        ? "Withdraw this case for good? The incident details you haven't saved can't be saved afterwards."
                        : "Withdraw this case for good?"
                    }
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
        </div>,
      )}

      {panel(
        "incident",
        <ComplaintSection
          key={wiped}
          caseId={details.case_id}
          status={details.status}
          complaint={complaint}
          onEnded={() => load().catch(() => {})}
        />,
      )}

      {panel("takedown", <TakedownTab key={`${details.case_id} ${wiped}`} details={details} complaint={complaint} version={version} />)}

      {panel(
        "dossier",
        <DossierPanel
          // Anything that changes the dossier clears the copy on screen.
          key={`${details.status} ${complaint.saved?.updated_at} ${version} ${wiped}`}
          complaint={complaint}
          unsaved={unsaved}
          onEdit={() => setTab("incident")}
        />,
      )}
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
export function Confirm({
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
