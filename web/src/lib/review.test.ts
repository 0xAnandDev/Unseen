import { describe, expect, it } from "vitest";
import type { Attestation, ReviewCase } from "./api";
import { attestationRows, attestationSummary } from "./attestation";
import { checkReviewerId, checkReviewerKey, conflictText, reasonProblem, receiptText } from "./review";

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
  it("takes the IDs the API takes", () => {
    expect(checkReviewerId(" Asha.R_1-x@unseen ")).toBe("Asha.R_1-x@unseen");
    for (const bad of ["", "  ", "asha r", "आशा", "a".repeat(65)]) expect(checkReviewerId(bad)).toBeNull();
  });

  it("takes 64 hex characters as a key", () => {
    expect(checkReviewerKey(` ${"aB".repeat(32)}\n`)).toBe("aB".repeat(32));
    for (const bad of ["", "a".repeat(63), "a".repeat(65), "g".repeat(64)]) expect(checkReviewerKey(bad)).toBeNull();
  });
});

describe("rejection reason", () => {
  it("must not be blank or over 1000 characters", () => {
    expect(reasonProblem(" \n ")).not.toBeNull();
    expect(reasonProblem(" not theirs ")).toBeNull();
    expect(reasonProblem("😀".repeat(1000))).toBeNull();
    expect(reasonProblem("a".repeat(1001))).toContain("1001");
  });
});

describe("what happened to a case", () => {
  const receipt = { case_number: "UNS-1", reviewed_by: "asha.r", reviewed_at: "2026-12-26T06:00:00Z" };

  it("says how many webhooks an approval queued", () => {
    expect(receiptText({ ...receipt, status: "approved", webhooks_queued: 1 })).toContain("1 hash.added webhook queued");
    expect(receiptText({ ...receipt, status: "approved", webhooks_queued: 3 })).toContain("3 hash.added webhooks queued");
    expect(receiptText({ ...receipt, status: "rejected", webhooks_queued: 0 })).toContain("Nothing was sent");
  });

  it("names who was faster, when that is known", () => {
    const now = { status: "approved", review: { ...receipt, reason: null } } as unknown as ReviewCase;
    expect(conflictText("UNS-1", now, "ted")).toContain("already approved by asha.r");
    expect(conflictText("UNS-1", now, "asha.r")).toContain("already approved under your reviewer ID");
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
