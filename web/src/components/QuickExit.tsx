import { useCallback, useEffect, useState } from "react";
import { useCaseSession } from "../case/CaseSession";
import { DOUBLE_PRESS_MS, escapeCounter, escapeIsTaken, leaveNow } from "../lib/quickExit";

/** The button that is always on screen on /intake and /case. Pressing Esc twice does the same. */
export function QuickExit() {
  const { forgetEverything } = useCaseSession();
  const [pressedOnce, setPressedOnce] = useState(false);
  const leave = useCallback(() => leaveNow(forgetEverything), [forgetEverything]);

  useEffect(() => {
    const count = escapeCounter();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const onKey = (e: KeyboardEvent) => {
      const what = count(e, e.key === "Escape" && escapeIsTaken(document));
      if (what === "leave") return leave();
      clearTimeout(timer);
      setPressedOnce(what === "first");
      if (what === "first") timer = setTimeout(() => setPressedOnce(false), DOUBLE_PRESS_MS);
    };
    // Capturing, so it sees an open menu before the same press closes it.
    window.addEventListener("keydown", onKey, true);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [leave]);

  return (
    <div className="quick-exit">
      <button type="button" className="btn primary" onClick={leave}>
        Quick exit
      </button>
      <span className="quick-exit-hint" role="status">
        {pressedOnce ? "Press Esc again to leave" : ""}
      </span>
    </div>
  );
}

/** What Quick Exit does, and what it can't do. */
export function SafetyNote() {
  return (
    <details className="safety-note">
      <summary>Need to leave quickly? Read this first</summary>
      <p>
        <b>Quick exit</b>, or pressing <kbd>Esc</kbd> twice, blanks this page and opens a weather site. Anything you
        haven't saved is lost, including a recovery PIN you haven't written down.
      </p>
      <p>
        It can't hide that you were here. Unseen stays in your browsing history, and the Back button may still lead to
        it. It also can't hide anything from other devices that share your browser account, from whoever runs your
        network, or from monitoring software on this device.
      </p>
      <p>
        If someone may check this device, use a private window or a device they can't reach. Be careful with clearing
        your whole history: an empty one can stand out.
      </p>
    </details>
  );
}
