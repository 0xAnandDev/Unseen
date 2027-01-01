import { describe, expect, it } from "vitest";
import type { Attestation, QueuedCase, ReviewCase, TriageBand, TriageReason } from "./api";
import { attestationRows, attestationSummary } from "./attestation";
import { rejectionText } from "./caseInfo";
import {
  canDecideCases,
  canFinalizeSecondApproval,
  canInspectCases,
  canViewAudit,
  checkTotpCode,
  checkUsername,
  conflictText,
  groupByBand,
  mayShowMinor,
  noteProblem,
  receiptText,
  REJECTIONS,
  roleLabel,
  triageText,
} from "./review";

const attestation: Attestation = {
  version: "2027-01-v1",
  is_depicted_or_authorized: true,
  is_over_18_when_taken: true,
  content_is_intimate: true,
  shared_without_consent: true,
  active_threat: false,
  good_faith: true,
};

describe("reviewer sign-in", () => {
  it("normalizes valid usernames and refuses invalid ones", () => {
    expect(checkUsername(" Asha.R_1-x@unseen ")).toBe("asha.r_1-x@unseen");
    for (const bad of ["", "  ", "asha r", "आशा", "a".repeat(65)]) expect(checkUsername(bad)).toBeNull();
  });

  it("checks optional 6-digit TOTP codes", () => {
    expect(checkTotpCode("")).toBeNull();
    expect(checkTotpCode("   ")).toBeNull();
    expect(checkTotpCode("123 456")).toBe("123456");
    for (const bad of ["12345", "1234567", "12ab56"]) expect(checkTotpCode(bad)).toBe(false);
  });
});

describe("reviewer roles", () => {
  it("maps permissions and labels correctly", () => {
    expect(roleLabel("reviewer")).toBe("Reviewer");
    expect(roleLabel("senior_reviewer")).toBe("Senior reviewer");
    expect(roleLabel("auditor")).toBe("Auditor");

    expect([canInspectCases("reviewer"), canDecideCases("reviewer"), canViewAudit("reviewer"), canFinalizeSecondApproval("reviewer")]).toEqual([
      true,
      true,
      false,
      false,
    ]);
    expect([
      canInspectCases("senior_reviewer"),
      canDecideCases("senior_reviewer"),
      canViewAudit("senior_reviewer"),
      canFinalizeSecondApproval("senior_reviewer"),
    ]).toEqual([true, true, true, true]);
    expect([canInspectCases("auditor"), canDecideCases("auditor"), canViewAudit("auditor"), canFinalizeSecondApproval("auditor")]).toEqual([
      false,
      false,
      true,
      false,
    ]);
  });
});

describe("rejecting", () => {
  it("needs a note only for another reason, of at most 1000 characters", () => {
    expect(noteProblem("other", " \n ")).not.toBeNull();
    expect(noteProblem("other", " not theirs ")).toBeNull();
    expect(noteProblem("possible_minor", "")).toBeNull();
    expect(noteProblem("unclear", "😀".repeat(1000))).toBeNull();
    expect(noteProblem("unclear", "a".repeat(1001))).toContain("1001");
  });

  it("is the only way out unless everyone was clearly 18 or older", () => {
    expect(mayShowMinor(attestation)).toBe(false);
    expect(mayShowMinor({ ...attestation, is_over_18_when_taken: false })).toBe(true);
    expect(mayShowMinor({ ...attestation, is_over_18_when_taken: null })).toBe(true);
  });

  it("tells the person why, except for another reason", () => {
    for (const { code } of REJECTIONS) {
      if (code === "other") expect(rejectionText(code)).toBeNull();
      else expect(rejectionText(code)).toContain("Nothing was sent");
    }
    for (const unknown of [null, undefined, "added_later", "constructor"]) expect(rejectionText(unknown)).toBeNull();
  });
});

describe("the queue", () => {
  const row = (case_number: string, band: TriageBand, ...reasons: TriageReason[]) =>
    ({ case_number, triage: { band, reasons } }) as QueuedCase;

  it("is grouped by band without changing the order inside one", () => {
    const groups = groupByBand([
      row("a", "active_threat", "waiting_over_48_hours"),
      row("b", "active_threat", "active_threat"),
      row("c", "other"),
    ]);
    expect(groups.map((g) => [g.band, g.cases.map((c) => c.case_number)])).toEqual([
      ["active_threat", ["a", "b"]],
      ["other", ["c"]],
    ]);
  });

  it("says every reason for a band", () => {
    expect(triageText({ band: "active_threat", reasons: ["active_threat", "waiting_over_48_hours"] })).toBe(
      "Being threatened now, Waiting over 48 hours",
    );
    expect(triageText({ band: "possible_minor", reasons: ["age_not_sure"] })).toContain("Not sure");
    expect(triageText({ band: "other", reasons: [] })).toBe("No urgent answer");
  });
});

describe("what happened to a case", () => {
  const receipt = {
    case_number: "UNS-1",
    reviewed_by: "asha.r",
    reviewed_at: "2026-12-26T06:00:00Z",
    awaiting_second_approval: false,
    first_approved_by: null,
    first_approved_at: null,
  };

  it("says how many webhooks an approval queued or when dual control is pending", () => {
    expect(receiptText({ ...receipt, status: "approved", webhooks_queued: 1 })).toContain("1 hash.added webhook queued");
    expect(receiptText({ ...receipt, status: "approved", webhooks_queued: 3 })).toContain("3 hash.added webhooks queued");
    expect(receiptText({ ...receipt, status: "rejected", webhooks_queued: 0 })).toContain("Nothing was sent");
    expect(
      receiptText({
        ...receipt,
        status: "pending_review",
        awaiting_second_approval: true,
        first_approved_by: "asha.r",
        first_approved_at: "2026-12-26T06:00:00Z",
        webhooks_queued: 0,
      }),
    ).toContain("Awaiting a second distinct senior reviewer");
  });

  it("names who was faster, when that is known", () => {
    const now = { status: "approved", review: { ...receipt, reviewed_by_id: "u1", reason: null } } as unknown as ReviewCase;
    expect(conflictText("UNS-1", now, "ted")).toContain("already approved by asha.r");
    expect(conflictText("UNS-1", now, "asha.r")).toContain("already approved by you");
    expect(conflictText("UNS-1", null, "ted")).toContain("no longer waiting");
  });
});

describe("attestation wording", () => {
  it("summarises the answers that differ between cases", () => {
    expect(attestationSummary(attestation)).toBe("Shared, 18 or older");
    expect(attestationSummary({ ...attestation, shared_without_consent: false, is_over_18_when_taken: null })).toBe(
      "Not shared yet, age not sure",
    );
    expect(attestationSummary({ ...attestation, is_over_18_when_taken: false })).toBe("Shared, under 18");
    expect(attestationSummary({ ...attestation, good_faith: false })).toContain("statement incomplete");
  });

  it("never turns 'not sure' into yes or no", () => {
    const answer = (a: Attestation, words: string) => attestationRows(a).find((r) => r.question.includes(words))?.answer;
    expect(answer({ ...attestation, is_over_18_when_taken: null }, "18 or older")).toBe("Not sure");
    expect(answer({ ...attestation, active_threat: null }, "threatened")).toBe("Not asked");
    expect(answer({ ...attestation, active_threat: true }, "threatened")).toBe("Yes");
  });
});
