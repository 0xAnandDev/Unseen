/** Small pure helpers for the reviewer console. The API checks all of this again. */
import type { DecisionReceipt, ReviewCase } from "./api";
import { charCount } from "./complaint";

export const MAX_REASON = 1000;

/** Trimmed, or null: 1 to 64 letters, digits or `. _ - @`. */
export function checkReviewerId(input: string): string | null {
  const id = input.trim();
  return /^[A-Za-z0-9._@-]{1,64}$/.test(id) ? id : null;
}

/** Trimmed, or null: 64 hex characters. Checked here first, because sign-ins are rate limited. */
export function checkReviewerKey(input: string): string | null {
  const key = input.trim();
  return /^[0-9a-f]{64}$/i.test(key) ? key : null;
}

/** What is wrong with a rejection reason, or null if it can be sent. */
export function reasonProblem(reason: string): string | null {
  const n = charCount(reason);
  if (n === 0) return "Write why this case is rejected.";
  return n > MAX_REASON ? `That's ${n} characters. The most is ${MAX_REASON}.` : null;
}

const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

export function receiptText(r: DecisionReceipt): string {
  return r.status === "approved"
    ? `${r.case_number} approved. ${plural(r.webhooks_queued, "hash.added webhook")} queued for partner platforms.`
    : `${r.case_number} rejected. Nothing was sent to any platform.`;
}

/** After a 409: what happened to the case instead. `now` is null if reviewers can't open it any more. */
export function conflictText(caseNumber: string, now: ReviewCase | null, reviewerId: string): string {
  if (now?.review) {
    const who = now.review.reviewed_by === reviewerId ? "under your reviewer ID" : `by ${now.review.reviewed_by}`;
    return `${caseNumber} was already ${now.status} ${who}. This decision was not recorded.`;
  }
  return `${caseNumber} is no longer waiting for review. It may have been decided or withdrawn. This decision was not recorded.`;
}
