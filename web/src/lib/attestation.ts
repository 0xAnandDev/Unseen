/** The good-faith statement in the third person, for someone reading another person's case. */
import type { Attestation } from "./api";

export interface AttestationRow {
  question: string;
  answer: string;
}

const yesNo = (v: boolean) => (v ? "Yes" : "No");

/** Every answer they gave. */
export function attestationRows(a: Attestation): AttestationRow[] {
  return [
    { question: "Shared without consent", answer: a.shared_without_consent ? "Yes" : "Not yet: threatened or feared" },
    {
      question: "Being threatened when the case was opened",
      answer: a.active_threat === null ? "Not asked" : yesNo(a.active_threat),
    },
    {
      question: "18 or older when the images were taken",
      answer: a.is_over_18_when_taken === null ? "Not sure" : yesNo(a.is_over_18_when_taken),
    },
    { question: "Is the person shown, or authorised to act for them", answer: yesNo(a.is_depicted_or_authorized) },
    { question: "The images are intimate", answer: yesNo(a.content_is_intimate) },
    { question: "Reported in good faith, and true", answer: yesNo(a.good_faith) },
  ];
}

/** One line for the review queue: the two answers that differ between cases, and anything not confirmed. */
export function attestationSummary(a: Attestation): string {
  const parts = [
    a.shared_without_consent ? "Shared" : "Not shared yet",
    a.is_over_18_when_taken === null ? "age not sure" : a.is_over_18_when_taken ? "18 or older" : "under 18",
  ];
  if (!a.is_depicted_or_authorized || !a.content_is_intimate || !a.good_faith) parts.push("statement incomplete");
  return parts.join(", ");
}
