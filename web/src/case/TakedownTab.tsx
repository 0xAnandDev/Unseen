import { useCallback, useMemo, useState } from "react";
import { Choice } from "../components/Choice";
import type { CaseDetails } from "../lib/api";
import { adultCheck, EMPTY_NOTICE, type NoticeForm } from "../lib/notices";
import { savedPlatforms } from "../lib/platforms";
import { useCaseSession } from "./CaseSession";
import { NoticePanel } from "./NoticePanel";
import { PlatformChecklist } from "./PlatformChecklist";
import { Under18Referral } from "./SafetyQuestions";
import { TrackerPanel, type LogStart } from "./TrackerPanel";
import type { ComplaintState } from "./useComplaint";
import { useReports } from "./useReports";

/** Getting the content taken down: the tracker, the reporting checklist and the notice generator, for adults only. */
export function TakedownTab({
  details,
  complaint,
  version,
}: {
  details: CaseDetails;
  complaint: ComplaintState;
  /** Goes up when the case is refreshed. */
  version: number;
}) {
  const { noticeDraft, setNoticeDraft } = useCaseSession();
  const caseId = details.case_id;
  // What was typed for another case is never shown here.
  const form = noticeDraft?.caseId === caseId ? noticeDraft.form : EMPTY_NOTICE;
  const change = (next: NoticeForm) => setNoticeDraft({ caseId, form: next });
  const incident = complaint.saved?.complaint;
  const saved = useMemo(() => savedPlatforms(incident?.platforms ?? []), [incident]);

  const reports = useReports(caseId, version);
  const [logStart, setLogStart] = useState<LogStart | null>(null);
  const started = useCallback(() => setLogStart(null), []);
  const tracker = <TrackerPanel state={reports} start={logStart} onStarted={started} />;
  // Notices that were already sent still count, whatever is known about the case now.
  const hasReports = (reports.reports?.length ?? 0) > 0;

  const check = adultCheck(details);
  if (check === "no") {
    return (
      <>
        <div className="panel">
          <h2 className="panel-title">Please use the services above</h2>
          <p className="panel-intro">
            Our notices and links are only for images where everyone shown was 18 or older. The services at the top of this
            page can get images of anyone under 18 taken down.
          </p>
        </div>
        {hasReports && tracker}
      </>
    );
  }
  return (
    <>
      {check === "ask" && (
        <div className="panel">
          <h2 className="panel-title">One question first</h2>
          <fieldset className="choices">
            <legend>Was everyone shown 18 or older in all of these images?</legend>
            <Choice type="radio" name="notice-adult" checked={form.adult === "yes"} onChange={() => change({ ...form, adult: "yes" })}>
              Yes
            </Choice>
            <Choice type="radio" name="notice-adult" checked={form.adult === "no"} onChange={() => change({ ...form, adult: "no" })}>
              No, or I'm not sure
            </Choice>
          </fieldset>
          <p className="note">Your answer stays in this tab.</p>
        </div>
      )}
      {check === "ask" && form.adult === "no" && <Under18Referral />}
      {(check === "adult" || form.adult === "yes" || hasReports) && tracker}
      {(check === "adult" || form.adult === "yes") && (
        <>
          {complaint.error && !complaint.saved && (
            <div className="panel">
              <p className="error" role="alert">
                We couldn't load your saved platforms and links. {complaint.error}
              </p>
              <div className="row complaint-state">
                <button type="button" className="btn" onClick={complaint.reload}>
                  Try again
                </button>
              </div>
            </div>
          )}
          <PlatformChecklist saved={saved} />
          <NoticePanel form={form} onChange={change} saved={saved} suspect={incident?.suspect ?? null} onLog={setLogStart} />
        </>
      )}
    </>
  );
}
