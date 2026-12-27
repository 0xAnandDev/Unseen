/**
 * The takedown tracker's clocks. Unseen can't see when a platform received a notice, so every
 * deadline is an estimate from a time the person entered. Pure functions, no network.
 */
import type { ReportLaw, ReportOutcome, TakedownReport } from "./api";
import { charCount, MAX_LINE, toLocalInput } from "./complaint";
import { LAWS } from "./notices";

export const MAX_REPORTS = 20;
const HOUR = 60 * 60 * 1000;
const DAY = 24 * HOUR;

interface TrackedLaw {
  name: string;
  /** null = the law sets no number of hours. */
  hours: number | null;
  /** What to do when time is up, or the platform refused or didn't answer. */
  next: string;
  nextLinks: { label: string; href: string }[];
}

const law = (id: keyof typeof LAWS, hours: number | null): TrackedLaw => ({
  name: LAWS[id].name,
  hours,
  next: LAWS[id].next,
  nextLinks: LAWS[id].nextLinks,
});

export const TRACKED_LAWS: Record<ReportLaw, TrackedLaw> = {
  in: law("in", 2),
  us: law("us", 48),
  gb: law("gb", 48),
  eu: law("eu", null),
  au: {
    name: "Australia: Online Safety Act 2021 (eSafety)",
    hours: 24,
    next: "Tell eSafety that the content is still online, with your reference number. It can take further action against a platform or person that ignores its notice.",
    nextLinks: [{ label: "eSafety Commissioner", href: "https://www.esafety.gov.au/report" }],
  },
  dmca: {
    ...law("dmca", null),
    next: `Check that your notice reached the platform's designated agent. ${LAWS.dmca.next}`,
  },
  other: {
    name: "The platform's own form, or another law",
    hours: null,
    next: "If a law where you live sets a deadline, a legal notice can be the next step. A report form alone may not start one.",
    nextLinks: [],
  },
};

/** An unknown law from a newer API is shown without a clock. */
export const trackedLaw = (id: string): TrackedLaw =>
  Object.hasOwn(TRACKED_LAWS, id) ? TRACKED_LAWS[id as ReportLaw] : TRACKED_LAWS.other;

export const OUTCOMES: { value: ReportOutcome; label: string }[] = [
  { value: "waiting", label: "Waiting for an answer" },
  { value: "removed", label: "Removed" },
  { value: "refused", label: "Refused" },
  { value: "no_reply", label: "No reply" },
];

export type Clock =
  /** Removed or refused: nothing to wait for. */
  | { kind: "stopped" }
  /** Australia, before eSafety has sent its notice. */
  | { kind: "not_started" }
  | { kind: "countdown"; due: number; left: number }
  | { kind: "expired"; due: number; hours: number }
  /** No deadline in this law: whole days since it was sent. */
  | { kind: "days"; days: number };

export function clockFor(r: TakedownReport, now: number): Clock {
  if (r.outcome === "removed" || r.outcome === "refused") return { kind: "stopped" };
  const { hours } = trackedLaw(r.law);
  if (hours === null) return { kind: "days", days: Math.max(0, Math.floor((now - Date.parse(r.sent_at)) / DAY)) };
  const from = r.law === "au" ? r.esafety_notice_at : r.sent_at;
  if (!from) return { kind: "not_started" };
  const due = Date.parse(from) + hours * HOUR;
  return now < due ? { kind: "countdown", due, left: due - now } : { kind: "expired", due, hours };
}

/** Is it time to show what to do next? Not for a report that worked, or is still in time. */
export const needsNextStep = (r: TakedownReport, clock: Clock) =>
  r.outcome === "refused" || r.outcome === "no_reply" || clock.kind === "expired";

/** What an estimate is counted from. For Australia that is eSafety's notice. */
export const estimatedFrom = (r: TakedownReport) =>
  r.law === "au" ? "estimated from when eSafety sent its notice" : "estimated from when you sent it";

/** "1 day 3 h", "5 h 12 min", "4 min". Rounded down, so it never promises more time than there is. */
export function formatLeft(ms: number): string {
  const minutes = Math.floor(ms / 60_000);
  if (minutes < 1) return "less than a minute";
  const d = Math.floor(minutes / 1440);
  const h = Math.floor((minutes % 1440) / 60);
  const m = minutes % 60;
  if (d > 0) return `${d} ${d === 1 ? "day" : "days"}${h > 0 ? ` ${h} h` : ""}`;
  return [h > 0 && `${h} h`, m > 0 && `${m} min`].filter(Boolean).join(" ");
}

export const formatDays = (days: number) =>
  days === 0 ? "Sent less than a day ago" : `Waiting for ${days} ${days === 1 ? "day" : "days"}`;

/** Date and time with the zone's name. Without `timeZone`, the one this device is set to. */
export function formatTime(at: string | number, timeZone?: string, locale?: string): string {
  return new Intl.DateTimeFormat(locale, {
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "numeric",
    minute: "2-digit",
    timeZoneName: "short",
    timeZone,
  }).format(new Date(at));
}

// ---------- the form ----------

export interface ReportForm {
  platform: string;
  law: ReportLaw | "";
  /** As in <input type="datetime-local">, in this device's time zone. */
  sentAt: string;
  reference: string;
  outcome: ReportOutcome;
  esafetyAt: string;
}

export const newReport = (start: Partial<ReportForm> = {}, now = Date.now()): ReportForm => ({
  platform: "",
  law: "",
  sentAt: toLocalInput(new Date(now).toISOString()),
  reference: "",
  outcome: "waiting",
  esafetyAt: "",
  ...start,
});

export const reportForm = (r: TakedownReport): ReportForm => ({
  platform: r.platform,
  law: r.law,
  sentAt: toLocalInput(r.sent_at),
  reference: r.reference_number ?? "",
  outcome: r.outcome,
  esafetyAt: r.esafety_notice_at ? toLocalInput(r.esafety_notice_at) : "",
});

export type ReportErrors = Partial<Record<keyof ReportForm, string>>;

/** The report to save, or what to correct first. `before` is the one being edited. */
export function checkReport(
  f: ReportForm,
  before: TakedownReport | null = null,
  now = Date.now(),
): { report: TakedownReport; errors: null } | { report: null; errors: ReportErrors } {
  const errors: ReportErrors = {};
  const line = (s: string) => s.replace(/\s+/g, " ").trim();
  const platform = line(f.platform);
  const reference = line(f.reference);
  if (!platform) errors.platform = "Name the platform.";
  else if (charCount(platform) > MAX_LINE) errors.platform = `The most is ${MAX_LINE} characters.`;
  if (charCount(reference) > MAX_LINE) errors.reference = `The most is ${MAX_LINE} characters.`;
  if (!f.law) errors.law = "Choose what you sent.";

  const time = (field: "sentAt" | "esafetyAt", saved: string | null | undefined): string | null => {
    // The field has no seconds, so an unchanged time stays exactly what it was.
    if (saved && toLocalInput(saved) === f[field]) return saved;
    const at = new Date(f[field]).getTime();
    if (Number.isNaN(at)) errors[field] = "Enter a date and a time. Your best guess is fine.";
    // Two minutes of slack for a clock that is a little off.
    else if (at > now + 120_000) errors[field] = "That's in the future.";
    else if (at < Date.UTC(1990, 0, 1)) errors[field] = "That's too long ago. Check the year.";
    else return new Date(at).toISOString();
    return null;
  };
  const sent = time("sentAt", before?.sent_at);
  const notice = f.law === "au" && f.esafetyAt ? time("esafetyAt", before?.esafety_notice_at) : null;
  if (sent && notice && Date.parse(notice) < Date.parse(sent)) {
    errors.esafetyAt = "This is before you sent your report.";
  }
  if (Object.keys(errors).length > 0) return { report: null, errors };
  return {
    report: {
      platform,
      law: f.law as ReportLaw,
      sent_at: sent!,
      reference_number: reference || null,
      outcome: f.outcome,
      esafety_notice_at: notice,
    },
    errors: null,
  };
}

const same = (a: TakedownReport, b: TakedownReport) =>
  a.platform === b.platform &&
  a.law === b.law &&
  Date.parse(a.sent_at) === Date.parse(b.sent_at) &&
  a.reference_number === b.reference_number &&
  a.outcome === b.outcome &&
  (a.esafety_notice_at === b.esafety_notice_at ||
    Date.parse(a.esafety_notice_at ?? "") === Date.parse(b.esafety_notice_at ?? ""));

/**
 * One change, made to the list as the server has it now, so another tab's changes stay.
 * `before` null adds, `after` null removes. null = the report is gone or was changed elsewhere.
 */
export function applyChange(
  list: TakedownReport[],
  before: TakedownReport | null,
  after: TakedownReport | null,
): TakedownReport[] | null {
  if (!before) return after ? [after, ...list] : list;
  const i = list.findIndex((r) => same(r, before));
  if (i < 0) return null;
  return after ? list.with(i, after) : list.toSpliced(i, 1);
}
