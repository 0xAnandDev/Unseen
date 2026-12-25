import { useEffect, useRef, type ReactNode } from "react";
import { CopyButton } from "../sandbox/CopyButton";
import { useCaseSession } from "./CaseSession";

/** The case number and PIN, shown until the person confirms they saved them. */
export function PinCard({ children }: { children?: ReactNode }) {
  const { oneTimePin, setOneTimePin } = useCaseSession();
  const title = useRef<HTMLHeadingElement>(null);
  // Bring a new PIN into view, and have screen readers read the warning.
  useEffect(() => {
    title.current?.focus({ preventScroll: true });
    title.current?.closest("section")?.scrollIntoView({ block: "center" });
  }, [oneTimePin]);
  if (!oneTimePin) return null;
  const { kind, caseNumber, pin } = oneTimePin;
  return (
    <section className="case pin-card" aria-labelledby="pin-card-title">
      <h3 id="pin-card-title" ref={title} tabIndex={-1}>
        {kind === "opened" ? "Your case is open. " : "Your recovery PIN has changed. "}
        Save this now: it's shown only once.
      </h3>
      <p className="note">
        {kind === "opened"
          ? "You need both to come back to your case. We keep only a scrambled copy of the PIN, so nobody can show it again or reset it for you."
          : "Your old PIN no longer works. We keep only a scrambled copy of the new one, so nobody can show it again or reset it for you."}
      </p>
      <div className="kv">
        <span>Case number</span>
        <code>{caseNumber}</code>
        <CopyButton text={caseNumber} label="Copy number" />
      </div>
      <div className="kv">
        <span>Recovery PIN</span>
        <code>{pin}</code>
        <CopyButton text={pin} label="Copy PIN" />
      </div>
      <p className="note">Write them down or keep them in a password manager that only you can open.</p>
      <div className="row pin-card-actions">
        {children}
        <button type="button" className="btn" onClick={() => setOneTimePin(null)}>
          I've saved them, hide this
        </button>
      </div>
    </section>
  );
}
