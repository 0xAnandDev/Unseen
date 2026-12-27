/** Small pure helpers for the case pages: typed codes, countdowns and status wording. */
import type { CaseStatus, RejectionCode } from "./api";

const ALPHABET = /^[0-9A-HJKMNP-TV-Z]+$/;

/** Uppercase, drop dashes and spaces, read I/L as 1 and O as 0, like the API does. */
function clean(input: string): string {
  return input
    .toUpperCase()
    .replace(/[\s-]/g, "")
    .replace(/[IL]/g, "1")
    .replace(/O/g, "0");
}

const groups = (s: string) => s.match(/.{4}/g)!.join("-");

/** `UNS-XXXX-XXXX-XXXX`, or null if this can't be a case number. The UNS prefix may be left out. */
export function normalizeCaseNumber(input: string): string | null {
  const body = clean(input.trim().replace(/^uns/i, ""));
  return body.length === 12 && ALPHABET.test(body) ? `UNS-${groups(body)}` : null;
}

/** `XXXX-XXXX-XXXX-XXXX`, or null. Checked here first, because a mistyped PIN counts towards the lock. */
export function normalizePin(input: string): string | null {
  const body = clean(input);
  return body.length === 16 && ALPHABET.test(body) ? groups(body) : null;
}

/** "4:05", or "1:04:05" from an hour up. */
export function formatCountdown(seconds: number): string {
  const s = Math.max(0, Math.ceil(seconds));
  const two = (n: number) => String(n).padStart(2, "0");
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return h > 0 ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}

export interface StatusInfo {
  label: string;
  detail: string;
  tone: "ok" | "warn" | "bad" | "";
}

const STATUS: Record<CaseStatus, StatusInfo> = {
  submitted: {
    label: "Submitted",
    detail: "Your case is saved but nobody is reviewing it yet. Submit it for review when you're ready.",
    tone: "warn",
  },
  pending_review: {
    label: "Pending review",
    detail: "Your case is waiting for a reviewer. No platform hears about it unless it's approved.",
    tone: "warn",
  },
  approved: {
    label: "Approved",
    detail: "Your fingerprints go to partner platforms, so they can block matching uploads.",
    tone: "ok",
  },
  rejected: {
    label: "Rejected",
    detail: "A reviewer did not approve this case. Nothing was sent to any platform. This is final.",
    tone: "bad",
  },
  withdrawn: {
    label: "Withdrawn",
    detail: "You withdrew this case. This is final; you can open a new case at any time.",
    tone: "",
  },
  expired: {
    label: "Expired",
    detail: "This case has ended and is no longer active. You can open a new case at any time.",
    tone: "",
  },
};

/** Wording for a status. A status added to the API later still shows something sensible. */
export function describeStatus(status: string): StatusInfo {
  return Object.hasOwn(STATUS, status)
    ? STATUS[status as CaseStatus]
    : { label: status.replaceAll("_", " "), detail: "", tone: "" };
}

const REJECTION: Record<Exclude<RejectionCode, "other">, string> = {
  possible_minor:
    "The reviewer thinks someone in these images may have been under 18, so this case needs a different service. This isn't your fault. The services below can help.",
  not_authorized:
    "The reviewer couldn't confirm that you are the person shown, or that you're authorised to act for them. If you are, you can open a new case and explain more.",
  not_intimate:
    "From what you wrote, the reviewer thinks these aren't intimate images, and Unseen can only take cases about those. If that's wrong, you can open a new case and explain more.",
  unclear:
    "The reviewer didn't have enough information, or some of it didn't fit together. You can open a new case and add more details.",
  misuse:
    "The reviewer thinks this wasn't a good-faith report about an intimate image. If that's wrong, you can open a new case and explain more.",
};

/** Why the case was rejected, in words for the person who filed it. null = nothing more to say. */
export function rejectionText(code: string | null | undefined): string | null {
  if (!code || !Object.hasOwn(REJECTION, code)) return null;
  return `${REJECTION[code as keyof typeof REJECTION]} Nothing was sent to any platform.`;
}

export const canSubmit = (status: string) => status === "submitted";
export const canWithdraw = (status: string) => ["submitted", "pending_review", "approved"].includes(status);

/** Nothing about a final case can change. Unknown statuses count as open; the API has the last word. */
export const isFinal = (status: string) => ["rejected", "withdrawn", "expired"].includes(status);

/** The text file a person can save. Windows line ends, so Notepad shows it properly everywhere. */
export function recoveryKeyText(caseNumber: string, pin: string, caseUrl: string): string {
  return [
    "UNSEEN RECOVERY KEY",
    "",
    `Case number:  ${caseNumber}`,
    `Recovery PIN: ${pin}`,
    "",
    `Check or withdraw your case: ${caseUrl}`,
    "",
    "Keep this file private. Anyone who has it can open your case.",
    "Unseen can't show this PIN again or reset it.",
    "",
  ].join("\r\n");
}
