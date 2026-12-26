import { useEffect, useRef, useState, type FormEvent } from "react";
import { check } from "../lib/complaint";
import { useCaseSession } from "./CaseSession";
import { ComplaintFields } from "./ComplaintFields";
import { StepHead } from "./StepHead";

/** The same details as on /case, all of them optional here. */
export function DetailsStep() {
  const { form, setForm, setWithDetails, setStep } = useCaseSession().intake;
  // Mistakes are pointed out from the first try at continuing, and then as they are fixed.
  const [attempts, setAttempts] = useState(0);
  const errors = attempts > 0 ? (check(form).errors ?? {}) : {};
  const problems = Object.keys(errors).length;
  const formRef = useRef<HTMLFormElement>(null);
  useEffect(() => {
    if (attempts > 0) formRef.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus();
  }, [attempts]);

  function leave(withDetails: boolean) {
    setWithDetails(withDetails);
    setStep("check");
  }

  function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (check(form).complaint) leave(true);
    else setAttempts((n) => n + 1);
  }

  return (
    <div className="panel">
      <StepHead step="details">Do you want to say what happened?</StepHead>
      <p className="panel-intro">
        This is optional. It helps a reviewer understand your case, and it fills in the filing dossier for a police
        report. You can also write it later on your case page, at your own pace.
      </p>
      <div className="row intake-submit">
        <button type="button" className="btn primary" onClick={() => leave(false)}>
          Skip for now
        </button>
      </div>
      <p className="notice">
        What you type stays in this tab until you have saved your recovery key. Then it is encrypted with AES-256-GCM
        before storage.
      </p>
      <form ref={formRef} className="complaint" onSubmit={onSubmit} noValidate autoComplete="off">
        <ComplaintFields form={form} errors={errors} onChange={(next) => setForm((f) => ({ ...f, ...next }))} />
        <div className="row complaint-save">
          <button type="submit" className="btn primary">
            Continue
          </button>
          <button type="button" className="btn primary" onClick={() => leave(false)}>
            Skip for now
          </button>
          <button type="button" className="btn" onClick={() => setStep("images")}>
            Back
          </button>
        </div>
        {problems > 0 && (
          <p className="error" role="alert">
            {problems === 1 ? "One field needs" : `${problems} fields need`} a change before you can continue with these
            details. Or skip them for now: what you typed stays here.
          </p>
        )}
      </form>
    </div>
  );
}
