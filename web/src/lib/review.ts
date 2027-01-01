/** Small pure helpers for the reviewer console. The API checks all of this again. */
import type {
  Attestation,
  DecisionReceipt,
  QueuedCase,
  RejectionCode,
  ReviewCase,
  ReviewerRole,
  TriageBand,
  TriageReason,
} from "./api";
import { charCount } from "./complaint";

export const MAX_REASON = 1000;

/** Trimmed and lowercased, or null: 1 to 64 letters, digits or `. _ - @`. */
export function checkUsername(input: string): string | null {
  const id = input.trim().toLowerCase();
  return /^[a-z0-9._@-]{1,64}$/.test(id) ? id : null;
}

/** Optional 6-digit TOTP code (spaces ignored). Returns null when blank, `false` when malformed. */
export function checkTotpCode(input: string): string | null | false {
  const clean = input.replace(/\s+/g, "");
  if (!clean) return null;
  return /^[0-9]{6}$/.test(clean) ? clean : false;
}

export const roleLabel = (role: ReviewerRole): string => {
  switch (role) {
    case "senior_reviewer":
      return "Senior reviewer";
    case "auditor":
      return "Auditor";
    default:
      return "Reviewer";
  }
};

export const canInspectCases = (role: ReviewerRole) => role === "reviewer" || role === "senior_reviewer";
export const canDecideCases = (role: ReviewerRole) => role === "reviewer" || role === "senior_reviewer";
export const canViewAudit = (role: ReviewerRole) => role === "senior_reviewer" || role === "auditor";
export const canFinalizeSecondApproval = (role: ReviewerRole) => role === "senior_reviewer";

/** Most urgent first, like the API. */
export const BANDS: { band: TriageBand; label: string }[] = [
  { band: "possible_minor", label: "Possible minor" },
  { band: "active_threat", label: "Active threat or long wait" },
  { band: "already_shared", label: "Already shared" },
  { band: "other", label: "Other" },
];

const REASONS: Record<TriageReason, string> = {
  under_18: "Someone shown was under 18",
  age_not_sure: "Not sure everyone was 18",
  active_threat: "Being threatened now",
  waiting_over_48_hours: "Waiting over 48 hours",
  already_shared: "Images already shared",
};

/** Why a case is in its band. */
export const triageText = (triage: QueuedCase["triage"]) =>
  triage?.reasons.map((r) => REASONS[r] ?? r).join(", ") || "No urgent answer";

/** The queue split into its bands, keeping the API's order. Bands with no cases are left out. */
export const groupByBand = (cases: QueuedCase[]) =>
  BANDS.map((b) => ({ ...b, cases: cases.filter((c) => (c.triage?.band ?? "other") === b.band) })).filter(
    (b) => b.cases.length > 0,
  );

/** The API refuses to approve these. */
export const mayShowMinor = (a: Attestation) => a.is_over_18_when_taken !== true;

export const REJECTIONS: { code: RejectionCode; label: string }[] = [
  { code: "possible_minor", label: "Someone shown may have been under 18" },
  { code: "not_authorized", label: "Not the person shown, or not authorised to act for them" },
  { code: "not_intimate", label: "Not about an intimate image" },
  { code: "unclear", label: "Too little information, or it contradicts itself" },
  { code: "misuse", label: "Not a good-faith report" },
  { code: "other", label: "Another reason" },
];

export const rejectionLabel = (code: RejectionCode) => REJECTIONS.find((r) => r.code === code)?.label ?? code;

/** What is wrong with a reviewer's note, or null if it can be sent. Only "other" needs one. */
export function noteProblem(code: RejectionCode | "", note: string): string | null {
  const n = charCount(note);
  if (n === 0) return code === "other" ? "Write why this case is rejected." : null;
  return n > MAX_REASON ? `That's ${n} characters. The most is ${MAX_REASON}.` : null;
}

const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

export function receiptText(r: DecisionReceipt): string {
  if (r.awaiting_second_approval) {
    return `${r.case_number}: first approval recorded by ${r.first_approved_by ?? r.reviewed_by}. Awaiting a second distinct senior reviewer; nothing was sent to any platform yet.`;
  }
  return r.status === "approved"
    ? `${r.case_number} approved. ${plural(r.webhooks_queued, "hash.added webhook")} queued for partner platforms.`
    : `${r.case_number} rejected. Nothing was sent to any platform.`;
}

/** After a 409: what happened to the case instead. `now` is null if reviewers can't open it any more. */
export function conflictText(caseNumber: string, now: ReviewCase | null, username: string): string {
  if (now?.review) {
    const who = now.review.reviewed_by === username ? "by you" : `by ${now.review.reviewed_by}`;
    return `${caseNumber} was already ${now.status} ${who}. This decision was not recorded.`;
  }
  return `${caseNumber} is no longer waiting for review. It may have been decided or withdrawn. This decision was not recorded.`;
}
