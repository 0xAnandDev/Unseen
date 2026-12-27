import { useCallback, useEffect, useRef, useState } from "react";
import { getMyReports, saveMyReports, type TakedownReport } from "../lib/api";
import { applyChange, MAX_REPORTS } from "../lib/tracker";
import { errorText, useCaseSession } from "./CaseSession";

export interface SaveProblem {
  text: string;
  /** The report isn't in the newest list any more, so its card or form is gone too. */
  gone: boolean;
}

export interface ReportsState {
  /** null = not loaded yet. */
  reports: TakedownReport[] | null;
  /** Why loading failed. */
  error: string | null;
  reload: () => void;
  /** Adds, changes or removes one report and saves. Returns what went wrong, or null. */
  change: (before: TakedownReport | null, after: TakedownReport | null) => Promise<SaveProblem | null>;
}

/** The signed-in case's takedown reports, stored encrypted. Read again whenever `version` changes. */
export function useReports(caseId: string, version: number): ReportsState {
  const { withToken } = useCaseSession();
  const [reports, setReports] = useState<TakedownReport[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Only the newest answer counts: a slow read must not undo a later save.
  const newest = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++newest.current;
    setError(null);
    try {
      const answer = await withToken(getMyReports);
      if (mine === newest.current) setReports(answer.reports);
    } catch (e) {
      if (mine === newest.current) setError(errorText(e));
    }
  }, [withToken]);

  const loadedFor = useRef("");
  useEffect(() => {
    const key = `${caseId} ${version}`;
    if (loadedFor.current === key) return; // StrictMode runs effects twice in development
    loadedFor.current = key;
    void reload();
  }, [caseId, version, reload]);

  const change = useCallback(
    async (before: TakedownReport | null, after: TakedownReport | null): Promise<SaveProblem | null> => {
      try {
        // The API replaces the whole list, so start from what it holds now.
        const { reports: current } = await withToken(getMyReports);
        const next = applyChange(current, before, after);
        if (!next || next.length > MAX_REPORTS) {
          newest.current++;
          setReports(current);
          return next
            ? { gone: false, text: `Up to ${MAX_REPORTS} reports fit in one case. Remove one first.` }
            : {
                gone: true,
                text: "This report was changed somewhere else, for example in another tab. The list now shows the newest version, so please try again.",
              };
        }
        const saved = await withToken((token) => saveMyReports(token, next));
        newest.current++;
        setReports(saved.reports);
        setError(null);
        return null;
      } catch (e) {
        return { gone: false, text: errorText(e) };
      }
    },
    [withToken],
  );

  return { reports, error, reload, change };
}
