import { useCallback, useEffect, useRef, useState } from "react";
import { getMyComplaint, type SavedComplaint } from "../lib/api";
import { errorText, useCaseSession } from "./CaseSession";

export interface ComplaintState {
  /** null = nothing saved yet (once `loading` is over and there is no `error`). */
  saved: SavedComplaint | null;
  loading: boolean;
  error: string | null;
  reload: () => void;
  /** null after it was deleted. */
  setSaved: (saved: SavedComplaint | null) => void;
}

/** The signed-in case's saved complaint. Read once per case, and again whenever `version` changes. */
export function useComplaint(caseId: string | null, version: number): ComplaintState {
  const { withToken } = useCaseSession();
  const [saved, setSaved] = useState<SavedComplaint | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  // Only the newest answer counts: a slow read must not undo a later save.
  const newest = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++newest.current;
    setLoading(true);
    setError(null);
    try {
      const answer = await withToken(getMyComplaint);
      if (mine === newest.current) setSaved(answer);
    } catch (e) {
      if (mine === newest.current) setError(errorText(e));
    } finally {
      if (mine === newest.current) setLoading(false);
    }
  }, [withToken]);

  const loadedFor = useRef("");
  useEffect(() => {
    const key = `${caseId} ${version}`;
    if (!caseId || loadedFor.current === key) return; // StrictMode runs effects twice in development
    loadedFor.current = key;
    void reload();
  }, [caseId, version, reload]);

  const store = useCallback((next: SavedComplaint | null) => {
    newest.current++;
    setSaved(next);
    setLoading(false);
    setError(null);
  }, []);

  return { saved, loading, error, reload, setSaved: store };
}
