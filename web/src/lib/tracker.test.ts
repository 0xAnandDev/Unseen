import { afterEach, describe, expect, it } from "vitest";
import type { ReportLaw, ReportOutcome, TakedownReport } from "./api";
import {
  applyChange,
  checkReport,
  clockFor,
  estimatedFrom,
  formatDays,
  formatLeft,
  formatTime,
  needsNextStep,
  newReport,
  reportForm,
  TRACKED_LAWS,
} from "./tracker";

const SENT = "2026-12-27T10:00:00Z";
const at = (iso: string) => Date.parse(iso);
const MIN = 60_000;
const HOUR = 60 * MIN;
const report = (law: ReportLaw, change: Partial<TakedownReport> = {}): TakedownReport => ({
  platform: "Instagram",
  law,
  sent_at: SENT,
  reference_number: null,
  outcome: "waiting",
  esafety_notice_at: null,
  ...change,
});

describe("clocks", () => {
  it.each([
    ["in", 2],
    ["us", 48],
    ["gb", 48],
  ] as const)("%s counts down %i hours from when it was sent, then expires", (law, hours) => {
    const r = report(law);
    const due = at(SENT) + hours * HOUR;
    expect(clockFor(r, at(SENT))).toEqual({ kind: "countdown", due, left: hours * HOUR });
    expect(clockFor(r, due - 1)).toEqual({ kind: "countdown", due, left: 1 });
    expect(clockFor(r, due)).toEqual({ kind: "expired", due, hours });
    expect(estimatedFrom(r)).toBe("estimated from when you sent it");
  });

  it("eu counts days and never expires", () => {
    for (const [after, days] of [[0, 0], [23 * HOUR, 0], [24 * HOUR, 1], [24 * 90 * HOUR, 90]]) {
      const clock = clockFor(report("eu"), at(SENT) + after);
      expect(clock).toEqual({ kind: "days", days });
      expect(needsNextStep(report("eu"), clock)).toBe(false);
    }
    expect(clockFor(report("eu"), at(SENT) - MIN)).toEqual({ kind: "days", days: 0 });
  });

  it("au starts only at eSafety's notice, and then has 24 hours", () => {
    expect(clockFor(report("au"), at(SENT) + 1000 * HOUR)).toEqual({ kind: "not_started" });
    const r = report("au", { esafety_notice_at: "2026-12-29T00:00:00Z" });
    const due = at("2026-12-30T00:00:00Z");
    expect(clockFor(r, at("2026-12-29T01:00:00Z"))).toEqual({ kind: "countdown", due, left: 23 * HOUR });
    expect(clockFor(r, due)).toEqual({ kind: "expired", due, hours: 24 });
    expect(estimatedFrom(r)).toContain("eSafety");
  });

  it("copyright notices and platform forms have no deadline", () => {
    for (const law of ["dmca", "other"] as const) expect(clockFor(report(law), at(SENT)).kind).toBe("days");
  });

  it("stops when it was removed or refused, but not for no reply", () => {
    const late = at(SENT) + 100 * HOUR;
    const kind = (outcome: ReportOutcome) => clockFor(report("us", { outcome }), late).kind;
    expect([kind("removed"), kind("refused"), kind("no_reply"), kind("waiting")]).toEqual(["stopped", "stopped", "expired", "expired"]);
  });
});

describe("what to do next", () => {
  const shown = (r: TakedownReport, now: number) => needsNextStep(r, clockFor(r, now));

  it("appears when time is up, the platform refused or didn't reply, and never once removed", () => {
    const before = at(SENT) + HOUR;
    const after = at(SENT) + 49 * HOUR;
    expect(shown(report("us"), before)).toBe(false);
    expect(shown(report("us"), after)).toBe(true);
    expect(shown(report("us", { outcome: "refused" }), before)).toBe(true);
    expect(shown(report("eu", { outcome: "no_reply" }), before)).toBe(true);
    expect(shown(report("us", { outcome: "removed" }), after)).toBe(false);
    expect(shown(report("au"), after)).toBe(false);
  });

  it("names the right body for each law", () => {
    const has = (law: ReportLaw, ...parts: string[]) => {
      const { next, nextLinks } = TRACKED_LAWS[law];
      for (const p of parts) expect(next + JSON.stringify(nextLinks)).toContain(p);
    };
    has("in", "Grievance Appellate Committee", "gac.gov.in", "cybercrime.gov.in", "1930");
    has("us", "Federal Trade Commission", "takeitdown.ftc.gov");
    has("gb", "Revenge Porn Helpline", "0345 6000 459");
    has("eu", "Digital Services Coordinator");
    has("au", "eSafety", "esafety.gov.au");
  });
});

describe("time zones", () => {
  const zone = process.env.TZ;
  afterEach(() => {
    if (zone === undefined) delete process.env.TZ;
    else process.env.TZ = zone;
  });

  it("shows one moment in each person's own time, with the zone", () => {
    expect(formatTime(SENT, "Asia/Kolkata", "en-IN")).toMatch(/27 Dec 2026.*3:30.*IST/);
    expect(formatTime(SENT, "America/New_York", "en-US")).toMatch(/Dec 27, 2026.*5:00.*EST/);
    expect(formatTime(SENT, "Australia/Sydney", "en-AU")).toMatch(/27 Dec 2026.*9:00.*AEDT/);
  });

  it.each(["Asia/Kolkata", "America/New_York", "Europe/London", "Australia/Sydney"])(
    "a time typed in %s is stored as the same moment, and the deadline doesn't depend on the zone",
    (tz) => {
      process.env.TZ = tz;
      const form = reportForm(report("in"));
      const { report: r } = checkReport({ ...form }, null, at(SENT) + HOUR);
      expect(r!.sent_at).toBe("2026-12-27T10:00:00.000Z");
      expect(clockFor(r!, at(SENT))).toMatchObject({ due: at("2026-12-27T12:00:00Z") });
    },
  );

  it("48 hours stay 48 real hours when the clocks change", () => {
    process.env.TZ = "America/New_York"; // forward on 14 March 2027 at 2:00
    const { report: r } = checkReport(newReport({ platform: "X", law: "us", sentAt: "2027-03-13T12:00" }), null, at("2027-03-14T00:00:00Z"));
    const clock = clockFor(r!, at(r!.sent_at));
    expect(clock).toMatchObject({ kind: "countdown", left: 48 * HOUR });
    expect(formatTime((clock as { due: number }).due, undefined, "en-US")).toMatch(/Mar 15, 2027.*1:00.*EDT/);
  });
});

it("words the time left without promising too much", () => {
  expect([59_999, MIN, 72 * MIN, 2 * HOUR, 24 * HOUR, 47.99 * HOUR].map(formatLeft)).toEqual([
    "less than a minute",
    "1 min",
    "1 h 12 min",
    "2 h",
    "1 day",
    "1 day 23 h",
  ]);
  expect([0, 1, 5].map(formatDays)).toEqual(["Sent less than a day ago", "Waiting for 1 day", "Waiting for 5 days"]);
});

describe("the form", () => {
  const now = at("2026-12-28T00:00:00Z");
  const errors = (change: object) => Object.keys(checkReport({ ...reportForm(report("au")), ...change }, null, now).errors ?? {});

  it("says what is wrong", () => {
    expect(errors({})).toEqual([]);
    expect(errors({ platform: " " })).toEqual(["platform"]);
    expect(errors({ law: "" })).toEqual(["law"]);
    expect(errors({ sentAt: "" })).toEqual(["sentAt"]);
    expect(errors({ sentAt: "2026-12-30T00:00" })).toEqual(["sentAt"]);
    expect(errors({ reference: "x".repeat(201) })).toEqual(["reference"]);
    expect(errors({ esafetyAt: "2026-12-20T00:00" })).toEqual(["esafetyAt"]);
  });

  it("drops eSafety's time for other laws, and keeps the seconds of a time that wasn't changed", () => {
    const before = report("au", { sent_at: "2026-12-27T10:00:42Z", esafety_notice_at: "2026-12-27T11:00:00Z" });
    expect(checkReport(reportForm(before), before, now).report).toEqual(before);
    expect(checkReport({ ...reportForm(before), law: "us" }, before, now).report!.esafety_notice_at).toBeNull();
  });
});

it("changes one report and keeps what another tab saved", () => {
  const [a, b, c] = ["A", "B", "C"].map((platform) => report("us", { platform }));
  const removed = { ...a, outcome: "removed" as const };
  expect(applyChange([a, b], null, c)).toEqual([c, a, b]);
  expect(applyChange([b, { ...a, sent_at: "2026-12-27T10:00:00.000Z" }], a, removed)).toEqual([b, removed]);
  expect(applyChange([a, b], a, null)).toEqual([b]);
  expect(applyChange([removed, b], a, null)).toBeNull();
});
