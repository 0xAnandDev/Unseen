/**
 * The /intake wizard without its screens: the steps, the request that opens a case, and
 * what happens after the recovery key is saved (sign in, save the details, submit).
 */
import { ApiError, ATTESTATION_VERSION, type CaseStatus, type NewCase } from "./api";

/** In order. "under-18-help" is not one of them: it is where the first step can end. */
export const STEPS = ["safety", "images", "details", "check", "key"] as const;
export type StepName = (typeof STEPS)[number];

export const STEP_LABELS: Record<StepName, string> = {
  safety: "Safety and terms",
  images: "Your images",
  details: "What happened",
  check: "Check and confirm",
  key: "Save your key",
};

export interface Statement {
  depicted: boolean;
  intimate: boolean;
  goodFaith: boolean;
}

/** Only reached after a clear "no" to the under-18 question, so age is always true here. */
export function newCase(a: { shared: boolean; threat: boolean; hashes: string[] } & Statement): NewCase {
  return {
    attestation: {
      version: ATTESTATION_VERSION,
      is_depicted_or_authorized: a.depicted,
      is_over_18_when_taken: true,
      content_is_intimate: a.intimate,
      shared_without_consent: a.shared,
      active_threat: a.threat,
      good_faith: a.goodFaith,
    },
    hashes: a.hashes,
  };
}

export type SendCall = "sign-in" | "save" | "submit";

/** What is still to do. Worked out again for every try, so nothing that worked is repeated. */
export function callsLeft(now: { signedIn: boolean; detailsWaiting: boolean }): SendCall[] {
  const calls: SendCall[] = [];
  if (!now.signedIn) calls.push("sign-in");
  if (now.detailsWaiting) calls.push("save");
  calls.push("submit");
  return calls;
}

/** Runs the calls one after another and stops at the first that fails. */
export async function runCalls(
  calls: SendCall[],
  run: Record<SendCall, () => Promise<void>>,
  onStart: (call: SendCall) => void,
): Promise<void> {
  for (const call of calls) {
    onStart(call);
    await run[call]();
  }
}

/**
 * Submit, where "already submitted" counts as done. When the answer to an earlier try got
 * lost, the case did move on and the API says 409 to the next one.
 */
export async function submitOnce(submit: () => Promise<unknown>, status: () => Promise<CaseStatus>): Promise<void> {
  try {
    await submit();
  } catch (e) {
    if (!(e instanceof ApiError && e.status === 409)) throw e;
    const now = await status();
    if (now !== "pending_review" && now !== "approved") throw e;
  }
}
