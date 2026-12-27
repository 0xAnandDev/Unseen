import { useEffect } from "react";
import { createPortal } from "react-dom";
import type { Notice } from "../lib/notices";

/**
 * Prints the notice alone, then calls `onDone`. It sits straight under <body> only while
 * printing, so it never mixes with the dossier (see "Printed dossier" in app.css).
 */
export function NoticePrint({ notice, onDone }: { notice: Notice; onDone: () => void }) {
  useEffect(() => {
    // The page title is printed at the top of the sheet and offered as the name of the PDF.
    const title = document.title;
    document.title = "Takedown notice";
    window.addEventListener("afterprint", onDone);
    // After this effect, so StrictMode's trial run in development can't open the window twice.
    const timer = setTimeout(() => window.print());
    return () => {
      clearTimeout(timer);
      window.removeEventListener("afterprint", onDone);
      document.title = title;
    };
  }, [onDone]);
  return createPortal(
    <article className="print-dossier print-notice">
      <h1>{notice.subject}</h1>
      <p className="print-text">{notice.body}</p>
    </article>,
    document.body,
  );
}
