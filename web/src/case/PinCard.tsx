import { useEffect, useRef, type ReactNode } from "react";
import { recoveryKeyText } from "../lib/caseInfo";
import { saveFile } from "../lib/saveFile";
import { CopyButton } from "../sandbox/CopyButton";
import { useCaseSession } from "./CaseSession";

/**
 * The case number and PIN, shown until the person confirms they saved them.
 * `children` are the buttons; without them there is one to hide the card.
 */
export function PinCard({ children }: { children?: ReactNode }) {
  const { oneTimePin, setOneTimePin } = useCaseSession();
  const title = useRef<HTMLHeadingElement>(null);
  // Bring a new PIN into view, and have screen readers read the warning.
  useEffect(() => {
    title.current?.focus({ preventScroll: true });
    title.current?.closest(".panel")?.scrollIntoView({ block: "start" });
  }, [oneTimePin?.pin]);
  if (!oneTimePin) return null;
  const { kind, caseNumber, pin } = oneTimePin;

  // Made in the browser from what's on screen; nothing is requested from the server.
  function download() {
    const text = recoveryKeyText(caseNumber, pin, `${window.location.origin}/case`);
    saveFile("unseen-recovery-key.txt", text, "text/plain;charset=utf-8");
  }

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
      <div className="row pin-card-actions">
        <button type="button" className="btn" onClick={download}>
          Download recovery key (.txt)
        </button>
      </div>
      <p className="note">
        Anyone with these two can open your case. Keep the file or a note somewhere only you can reach, and don't leave
        it on a shared device.
      </p>
      <div className="row pin-card-actions">
        {children ?? (
          <button type="button" className="btn" onClick={() => setOneTimePin(null)}>
            I've saved them, hide this
          </button>
        )}
      </div>
    </section>
  );
}
