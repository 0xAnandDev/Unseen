import { useRef, useState } from "react";
import { getMyDossier, type NcrpDossier } from "../lib/api";
import { splitNarrative } from "../lib/complaint";
import { saveFile } from "../lib/saveFile";
import { CopyButton } from "../sandbox/CopyButton";
import { errorText, useCaseSession } from "./CaseSession";
import { DossierPrint } from "./DossierPrint";
import type { ComplaintState } from "./useComplaint";

const ext = { target: "_blank", rel: "noopener noreferrer" } as const;

/** Fetched only when asked for: each export is written to the audit log. */
export function DossierPanel({
  complaint,
  unsaved,
  onEdit,
}: {
  complaint: ComplaintState;
  unsaved: boolean;
  onEdit: () => void;
}) {
  const { withToken } = useCaseSession();
  const [dossier, setDossier] = useState<NcrpDossier | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function prepare() {
    setBusy(true);
    setError(null);
    try {
      setDossier(await withToken(getMyDossier));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="panel">
      <div className="step">For the police</div>
      <h2 className="panel-title">Filing dossier (cybercrime.gov.in)</h2>
      <p className="panel-intro">
        Your saved details, arranged for India's National Cyber Crime Reporting Portal. Unseen doesn't send this
        anywhere. You file it yourself at{" "}
        <a className="text-link" href="https://cybercrime.gov.in" {...ext}>
          cybercrime.gov.in
        </a>
        , or call <a className="text-link" href="tel:1930">1930</a> for help.
      </p>
      {unsaved && (
        <p className="notice">You have changes that aren't saved. The dossier uses only what you saved last.</p>
      )}

      {complaint.saved ? (
        !dossier && (
          <div className="row dossier-actions">
            <button type="button" className="btn primary" onClick={prepare} disabled={busy}>
              {busy ? "Preparing…" : "Prepare my dossier"}
            </button>
          </div>
        )
      ) : complaint.loading ? (
        <p className="muted complaint-state">Loading your details…</p>
      ) : complaint.error ? (
        <>
          <p className="error">{complaint.error}</p>
          <div className="row dossier-actions">
            <button type="button" className="btn" onClick={complaint.reload}>
              Try again
            </button>
          </div>
        </>
      ) : (
        <>
          <p className="notice">There's nothing to file yet: no incident details are saved for this case.</p>
          <div className="row dossier-actions">
            <button type="button" className="btn" onClick={onEdit}>
              Go to incident details
            </button>
          </div>
        </>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {dossier && <Ready dossier={dossier} />}
    </div>
  );
}

function Ready({ dossier }: { dossier: NcrpDossier }) {
  const { ncrp, ncrp_safe_narrative: text } = dossier;
  const check = ncrp.narrative_check;
  const { own, added } = splitNarrative(text, check.own_characters);
  const box = useRef<HTMLParagraphElement>(null);
  const [copy, setCopy] = useState<"no" | "copied" | "failed">("no");

  async function copyNarrative() {
    try {
      await navigator.clipboard.writeText(text);
      setCopy("copied");
    } catch {
      // The browser refused: select the text, so the person can copy it by hand.
      if (box.current) window.getSelection()?.selectAllChildren(box.current);
      setCopy("failed");
    }
  }

  function download() {
    saveFile(
      `unseen-dossier-${dossier.case.case_number}.json`,
      JSON.stringify(dossier, null, 2),
      "application/json;charset=utf-8",
    );
  }

  return (
    <>
      <dl className="dossier-facts">
        <div>
          <dt>Incident date, Indian time</dt>
          <dd>
            {ncrp.incident_date} <CopyButton text={ncrp.incident_date} label="Copy date" />
          </dd>
        </div>
        <div>
          <dt>Incident time, Indian time</dt>
          <dd>
            {ncrp.incident_time} <CopyButton text={ncrp.incident_time} label="Copy time" />
          </dd>
        </div>
      </dl>

      <div className="dossier-head">
        <h3 id="ncrp-narrative">Incident description</h3>
        <span className={`counter${check.meets_minimum ? "" : " over"}`}>
          {check.characters} characters (portal: {check.min_characters} to {check.max_characters})
        </span>
      </div>
      <p className="ncrp-text" ref={box} role="group" aria-labelledby="ncrp-narrative" tabIndex={0}>
        {own}
        {check.case_facts_added && <mark>{added}</mark>}
      </p>

      {check.case_facts_added && (
        <p className="notice">
          Only the first {check.own_characters} characters are your own words. The <mark>underlined part</mark> was added
          from facts saved in your case, because the portal asks for at least {check.min_characters}. Read it before you
          file. To use only your own words, write more in your incident details.
        </p>
      )}
      {!check.meets_minimum && (
        <p className="notice bad">
          This is still shorter than the portal's minimum. Add more to your incident details, then prepare it again.
        </p>
      )}
      {check.shortened && (
        <p className="notice bad">
          The end was cut to fit the portal's maximum. Check that nothing important is missing.
        </p>
      )}

      <div className="row dossier-actions">
        <button type="button" className="btn primary" onClick={copyNarrative}>
          Copy for NCRP
        </button>
        <button type="button" className="btn" onClick={download}>
          Download dossier (.json)
        </button>
        <button type="button" className="btn" onClick={() => window.print()}>
          Print / Save as PDF
        </button>
      </div>
      <p className={copy === "failed" ? "error" : "success"} role="status">
        {copy === "copied" && "Copied. Paste it into the portal's incident description."}
        {copy === "failed" && "Your browser blocked copying. The text is selected, so copy it with Ctrl+C or a long press."}
      </p>
      <p className="note">
        Symbols such as quotes and dashes were removed or replaced, because the portal may refuse them. We can't promise
        it will accept every text or file, so check the result there before you submit.
      </p>
      <p className="note">
        For a PDF, choose <b>Save as PDF</b> as the printer in the window that opens.
      </p>
      <p className="note">
        The .json file and the PDF hold everything you saved, readable by anyone who opens them. Keep them somewhere only
        you can reach, and don't leave them on a shared device. They list your images' fingerprints, never the images.
      </p>
      <DossierPrint dossier={dossier} />
    </>
  );
}
