import { useEffect, useRef, useState, type FormEvent } from "react";
import type { ReportLaw, ReportOutcome, TakedownReport } from "../lib/api";
import {
  checkReport,
  clockFor,
  estimatedFrom,
  formatDays,
  formatLeft,
  formatTime,
  MAX_REPORTS,
  needsNextStep,
  newReport,
  OUTCOMES,
  reportForm,
  TRACKED_LAWS,
  trackedLaw,
  type Clock,
  type ReportForm,
} from "../lib/tracker";
import { Field, Text } from "./ComplaintFields";
import { Confirm } from "./Dashboard";
import type { ReportsState } from "./useReports";

const ext = { target: "_blank", rel: "noopener noreferrer" } as const;

/** What the notice generator hands over: nothing typed about the person. */
export interface LogStart {
  platform: string;
  law: ReportLaw;
}

/** Returns what went wrong, or null. */
type Save = (before: TakedownReport | null, after: TakedownReport | null) => Promise<string | null>;

/** The time now, updated often enough for a clock that shows minutes. */
function useNow(): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const update = () => setNow(Date.now());
    const timer = setInterval(update, 10_000);
    // Timers sleep in a background tab, so look again when it comes back.
    document.addEventListener("visibilitychange", update);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", update);
    };
  }, []);
  return now;
}

/** Notices the person sent, each with its deadline and what to do when it passes. */
export function TrackerPanel({
  state: { reports, error, reload, change },
  start,
  onStarted,
}: {
  state: ReportsState;
  /** Set = open the form with this filled in. */
  start: LogStart | null;
  onStarted: () => void;
}) {
  const now = useNow();
  // The report being edited, or "new".
  const [editing, setEditing] = useState<TakedownReport | "new" | null>(null);
  const [first, setFirst] = useState<Partial<ReportForm>>({});
  // A new form every time it is opened.
  const [opened, setOpened] = useState(0);

  function open(which: TakedownReport | "new", filled: Partial<ReportForm> = {}) {
    setFirst(filled);
    setOpened((n) => n + 1);
    setEditing(which);
  }
  useEffect(() => {
    if (!start) return;
    open("new", { ...start });
    onStarted();
  }, [start, onStarted]);

  // A message about a report that is gone can't be shown on its card.
  const [gone, setGone] = useState<string | null>(null);
  const save: Save = async (before, after) => {
    const problem = await change(before, after);
    setGone(problem?.gone ? problem.text : null);
    if (problem?.gone) setEditing(null);
    return problem && !problem.gone ? problem.text : null;
  };

  const full = (reports?.length ?? 0) >= MAX_REPORTS;
  return (
    <div className="panel">
      <div className="step">Keep track</div>
      <h2 className="panel-title">Takedown tracker</h2>
      <p className="panel-intro">
        Log the notices and reports you sent to platforms, and see when their time is up. What you save here is encrypted
        and only shown to someone signed in to this case. Reviewers don't see it.
      </p>
      <p className="note">
        We can't send reminders, because we have no way to contact you. Come back here to check, or set your own reminder.
      </p>

      {error && (
        <>
          <p className="error" role="alert">
            {error}
          </p>
          <div className="row complaint-state">
            <button type="button" className="btn" onClick={reload}>
              Try again
            </button>
          </div>
        </>
      )}
      {gone && (
        <p className="error" role="alert">
          {gone}
        </p>
      )}
      {!reports && !error && (
        <p className="muted complaint-state" role="status">
          Loading your reports…
        </p>
      )}

      {reports && editing !== "new" && (
        <div className="row complaint-state">
          <button type="button" className="btn primary" onClick={() => open("new")} disabled={full}>
            Log a notice you sent
          </button>
          {full && <span className="muted">{MAX_REPORTS} is the most for one case.</span>}
        </div>
      )}
      {reports && editing === "new" && (
        <ReportEditor key={opened} before={null} start={newReport(first)} onSave={save} onClose={() => setEditing(null)} />
      )}

      {reports && reports.length > 0 && (
        <ul className="report-list">
          {reports.map((r, i) => (
            <li key={`${i} ${r.platform} ${r.sent_at}`}>
              {editing === r ? (
                <ReportEditor key={opened} before={r} start={reportForm(r)} onSave={save} onClose={() => setEditing(null)} />
              ) : (
                <ReportCard report={r} now={now} onChange={save} onEdit={() => open(r)} />
              )}
            </li>
          ))}
        </ul>
      )}
      {reports?.length === 0 && editing !== "new" && <p className="muted complaint-state">Nothing logged yet.</p>}
    </div>
  );
}

function ClockLine({ report: r, clock }: { report: TakedownReport; clock: Clock }) {
  switch (clock.kind) {
    case "stopped":
      return null;
    case "not_started":
      return (
        <p className="report-clock">
          The 24 hours start when eSafety sends a removal notice. If eSafety tells you it has, add the time with Edit.
        </p>
      );
    case "days":
      return (
        <p className="report-clock">
          <b>{formatDays(clock.days)}</b>
          <span>This law or form has no fixed deadline. Counted from when you sent it.</span>
        </p>
      );
    case "countdown":
      return (
        <p className="report-clock">
          <b>{formatLeft(clock.left)} left</b>
          <span>
            Deadline {formatTime(clock.due)}, {estimatedFrom(r)}
          </span>
        </p>
      );
    case "expired":
      return (
        <p className="report-clock over">
          <b>The {clock.hours} hours have passed</b>
          <span>
            Deadline {formatTime(clock.due)}, {estimatedFrom(r)}
          </span>
        </p>
      );
  }
}

function ReportCard({
  report: r,
  now,
  onChange,
  onEdit,
}: {
  report: TakedownReport;
  now: number;
  onChange: Save;
  onEdit: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const clock = clockFor(r, now);
  const law = trackedLaw(r.law);

  async function save(after: TakedownReport | null) {
    setBusy(true);
    setProblem(await onChange(r, after));
    setBusy(false);
    setRemoving(false);
  }

  return (
    <article className="report" aria-label={`Report to ${r.platform}`}>
      <h3>{r.platform}</h3>
      <p className="report-law">{law.name}</p>
      <ClockLine report={r} clock={clock} />
      <dl className="law-facts">
        <div>
          <dt>Sent</dt>
          <dd>{formatTime(r.sent_at)}</dd>
        </div>
        {r.esafety_notice_at && (
          <div>
            <dt>eSafety notice</dt>
            <dd>{formatTime(r.esafety_notice_at)}</dd>
          </div>
        )}
        {r.reference_number && (
          <div>
            <dt>Reference</dt>
            <dd>{r.reference_number}</dd>
          </div>
        )}
      </dl>
      {needsNextStep(r, clock) && (
        <div className="notice">
          <p>
            <b>What you can do next</b>
          </p>
          <p>{law.next}</p>
          {law.nextLinks.length > 0 && (
            <ul className="route-list">
              {law.nextLinks.map((l) => (
                <li key={l.href}>
                  <a href={l.href} {...(l.href.startsWith("https:") ? ext : {})}>
                    {l.label}
                  </a>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
      <div className="report-actions">
        <Field label="Outcome">
          {(a) => (
            <select
              {...a}
              value={r.outcome}
              disabled={busy}
              onChange={(e) => save({ ...r, outcome: e.target.value as ReportOutcome })}
            >
              {OUTCOMES.map((o) => (
                <option key={o.value} value={o.value}>
                  {o.label}
                </option>
              ))}
            </select>
          )}
        </Field>
        {!removing && (
          <div className="row">
            <button type="button" className="btn small" onClick={onEdit} disabled={busy}>
              Edit
            </button>
            <button type="button" className="btn small" onClick={() => setRemoving(true)} disabled={busy}>
              Remove
            </button>
          </div>
        )}
      </div>
      {removing && (
        <Confirm
          danger
          question="Remove this report from your tracker?"
          yes={busy ? "Removing…" : "Yes, remove it"}
          busy={busy}
          onYes={() => save(null)}
          onNo={() => setRemoving(false)}
        />
      )}
      {problem && (
        <p className="error" role="alert">
          {problem}
        </p>
      )}
    </article>
  );
}

function ReportEditor({
  before,
  start,
  onSave,
  onClose,
}: {
  before: TakedownReport | null;
  start: ReportForm;
  onSave: Save;
  onClose: () => void;
}) {
  const [form, setForm] = useState(start);
  const [attempts, setAttempts] = useState(0);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const formRef = useRef<HTMLFormElement>(null);
  const errors = attempts > 0 ? (checkReport(form, before).errors ?? {}) : {};
  const set = (change: Partial<ReportForm>) => setForm((f) => ({ ...f, ...change }));

  // Into view when it opens, and to the first mistake after a try.
  useEffect(() => {
    const target = attempts > 0 ? '[aria-invalid="true"]' : "input";
    formRef.current?.querySelector<HTMLElement>(target)?.focus();
  }, [attempts]);

  async function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (busy) return;
    const { report } = checkReport(form, before);
    if (!report) {
      setAttempts((n) => n + 1);
      return;
    }
    setBusy(true);
    const failed = await onSave(before, report);
    setBusy(false);
    if (failed) setProblem(failed);
    else onClose();
  }

  return (
    <form ref={formRef} className="complaint report-form" onSubmit={onSubmit} noValidate autoComplete="off">
      <fieldset className="plain" disabled={busy}>
        <section>
          <h3>{before ? "Edit this report" : "Log a notice you sent"}</h3>
          <Text label="Platform" value={form.platform} onChange={(platform) => set({ platform })} error={errors.platform} />
          <Field label="What did you send?" error={errors.law}>
            {(a) => (
              <select {...a} value={form.law} onChange={(e) => set({ law: e.target.value as ReportLaw | "" })}>
                <option value="">Choose one</option>
                {Object.entries(TRACKED_LAWS).map(([id, l]) => (
                  <option key={id} value={id}>
                    {l.name}
                  </option>
                ))}
              </select>
            )}
          </Field>
          <Text
            label={form.law === "au" ? "When did you report it to eSafety?" : "When did you send it?"}
            type="datetime-local"
            hint="It uses the time zone of this device."
            value={form.sentAt}
            onChange={(sentAt) => set({ sentAt })}
            error={errors.sentAt}
          />
          {form.law === "au" && (
            <Text
              label="When did eSafety send its removal notice?"
              type="datetime-local"
              optional
              hint="Leave it empty until eSafety tells you. The 24 hours count from this time."
              value={form.esafetyAt}
              onChange={(esafetyAt) => set({ esafetyAt })}
              error={errors.esafetyAt}
            />
          )}
          <Text
            label="Reference number"
            optional
            hint="From the platform's confirmation."
            value={form.reference}
            onChange={(reference) => set({ reference })}
            error={errors.reference}
          />
          <div className="row">
            <button type="submit" className="btn primary">
              {busy ? "Saving…" : "Save"}
            </button>
            <button type="button" className="btn" onClick={onClose}>
              Cancel
            </button>
          </div>
          {problem && (
            <p className="error" role="alert">
              {problem}
            </p>
          )}
        </section>
      </fieldset>
    </form>
  );
}
