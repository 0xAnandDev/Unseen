import { useCallback, useMemo, useState } from "react";
import { sameContent, toForm, type ComplaintForm } from "../lib/complaint";
import type { StepName } from "../lib/intake";
import { NO_ANSWERS, type SafetyAnswers } from "../lib/safety";
import { useFingerprints } from "./useFingerprints";

export type IntakeStep = Exclude<StepName, "key"> | "under-18-help";
export type Shared = "yes" | "no" | "";
export type IntakeDraft = ReturnType<typeof useIntakeDraft>;

const BLANK = toForm(null);

/**
 * Everything given on /intake before the case is opened. Held by CaseSessionProvider, above
 * the pages, because the steps are not in the browser's history: its Back button leaves
 * /intake, and coming back has to find everything where it was. In memory only.
 */
export function useIntakeDraft() {
  const [step, setStep] = useState<IntakeStep>("safety");
  const [answers, setAnswers] = useState<SafetyAnswers>(NO_ANSWERS);
  const [shared, setShared] = useState<Shared>("");
  const [form, setForm] = useState<ComplaintForm>(BLANK);
  /** false = "Skip for now". What was typed stays, in case they change their mind. */
  const [withDetails, setWithDetails] = useState(false);
  const images = useFingerprints();
  const typed = useMemo(() => !sameContent(form, BLANK), [form]);

  const { clear } = images;
  const reset = useCallback(() => {
    setStep("safety");
    setAnswers(NO_ANSWERS);
    setShared("");
    setForm(toForm(null));
    setWithDetails(false);
    clear();
  }, [clear]);

  return {
    step,
    setStep,
    answers,
    setAnswers,
    shared,
    setShared,
    form,
    setForm,
    typed,
    withDetails,
    setWithDetails,
    images,
    reset,
  };
}
