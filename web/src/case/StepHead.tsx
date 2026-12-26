import type { ReactNode } from "react";
import { STEP_LABELS, STEPS, type StepName } from "../lib/intake";

/** "Step 2 of 5" with its bar, then the step's title, which Intake.tsx moves focus to. */
export function StepHead({ step, children }: { step: StepName; children: ReactNode }) {
  const at = STEPS.indexOf(step);
  return (
    <>
      <div className="step">
        Step {at + 1} of {STEPS.length} · {STEP_LABELS[step]}
      </div>
      <div className="wizard-bar" aria-hidden="true">
        {STEPS.map((s, i) => (
          <i key={s} className={i <= at ? "on" : undefined} />
        ))}
      </div>
      <h2 className="panel-title" data-step-title tabIndex={-1}>
        {children}
      </h2>
    </>
  );
}
