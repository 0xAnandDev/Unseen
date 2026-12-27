import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type Dispatch,
  type ReactNode,
  type SetStateAction,
} from "react";
import { ApiError, type CaseSessionToken } from "../lib/api";
import type { ComplaintForm } from "../lib/complaint";
import type { NoticeForm } from "../lib/notices";
import { useIntakeDraft, type IntakeDraft } from "./useIntakeDraft";

export interface Session {
  /** The case it belongs to. */
  caseNumber: string;
  token: string;
  /** By this device's clock, in ms. */
  expiresAt: number;
}

/** A case number and PIN the API will never show again. */
export type OneTimePin = { caseNumber: string; pin: string } & (
  | { kind: "rotated" }
  | {
      kind: "opened";
      caseId: string;
      /** Incident details typed on /intake. "waiting" ones are in `complaintDraft` until they are saved. */
      details: "none" | "waiting" | "saved";
    }
);

/** Incident details being typed. */
export interface ComplaintDraft {
  caseId: string;
  form: ComplaintForm;
  /** Differs from what is saved. */
  dirty: boolean;
}

/** A takedown notice being written. It holds a name and email, so it is only ever kept here. */
export interface NoticeDraft {
  caseId: string;
  form: NoticeForm;
}

type Ended = "expired" | "refused" | null;

interface CaseSessionValue {
  session: Session | null;
  /** Why the last session ended, when it wasn't by signing out. */
  ended: Ended;
  start: (caseNumber: string, token: CaseSessionToken) => void;
  signOut: () => void;
  /** Runs a call with the current token. A refused token ends the session. */
  withToken: <T>(action: (token: string) => Promise<T>) => Promise<T>;
  /** Kept until the person says they saved it, so changing page or a session ending can't lose it. */
  oneTimePin: OneTimePin | null;
  setOneTimePin: Dispatch<SetStateAction<OneTimePin | null>>;
  /**
   * In memory only, like the token. Outlives an expired session, so 15 minutes of
   * writing isn't lost: it comes back after signing in to the same case.
   */
  complaintDraft: ComplaintDraft | null;
  setComplaintDraft: (draft: ComplaintDraft | null) => void;
  /** In memory only and never sent. Outlives an expired session, like `complaintDraft`. */
  noticeDraft: NoticeDraft | null;
  setNoticeDraft: (draft: NoticeDraft | null) => void;
  /** What was given on /intake so far. */
  intake: IntakeDraft;
  /** For Quick exit: drops the session, PIN, drafts, picked images and video frames, and lets the tab close without a question. */
  forgetEverything: () => void;
}

const CaseSessionContext = createContext<CaseSessionValue | null>(null);

/**
 * Holds the case session in memory only. It is never written to localStorage,
 * sessionStorage, a cookie or the URL, so a reload or closing the tab signs out.
 */
export function CaseSessionProvider({ children }: { children: ReactNode }) {
  const [session, setSession] = useState<Session | null>(null);
  const [ended, setEnded] = useState<Ended>(null);
  const [oneTimePin, setOneTimePin] = useState<OneTimePin | null>(null);
  const [complaintDraft, setComplaintDraft] = useState<ComplaintDraft | null>(null);
  const [noticeDraft, setNoticeDraft] = useState<NoticeDraft | null>(null);
  const intake = useIntakeDraft();
  // The newest session, for calls that finish after it changed.
  const current = useRef<Session | null>(null);

  const replace = useCallback((next: Session | null, why: Ended) => {
    current.current = next;
    setSession(next);
    setEnded(why);
  }, []);

  const start = useCallback(
    (caseNumber: string, t: CaseSessionToken) =>
      replace({ caseNumber, token: t.access_token, expiresAt: Date.now() + t.expires_in * 1000 }, null),
    [replace],
  );
  const signOut = useCallback(() => {
    replace(null, null);
    setComplaintDraft(null);
    setNoticeDraft(null);
  }, [replace]);

  const withToken = useCallback(
    async <T,>(action: (token: string) => Promise<T>): Promise<T> => {
      const used = current.current;
      if (!used) throw new ApiError("Sign in again.", 401, "invalid_token");
      try {
        return await action(used.token);
      } catch (e) {
        // Only if it is still the same session: a PIN change replaces the token, and
        // a slower call made with the old one must not sign the person out.
        if (e instanceof ApiError && e.status === 401 && current.current === used) replace(null, "refused");
        throw e;
      }
    },
    [replace],
  );

  // Forget the token when it expires. Checked every second (not one long timer), so a
  // laptop waking from sleep notices straight away.
  useEffect(() => {
    if (!session) return;
    const check = () => {
      if (Date.now() >= session.expiresAt && current.current === session) replace(null, "expired");
    };
    const timer = setInterval(check, 1000);
    document.addEventListener("visibilitychange", check);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", check);
    };
  }, [session, replace]);

  // Ask before closing or reloading the tab while a PIN or typed details haven't been saved.
  const leaving = useRef(false);
  const unsaved = oneTimePin !== null || complaintDraft?.dirty === true || intake.typed;
  useEffect(() => {
    if (!unsaved) return;
    const warn = (e: BeforeUnloadEvent) => {
      if (!leaving.current) e.preventDefault();
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [unsaved]);

  const { reset: resetIntake } = intake;
  const forgetEverything = useCallback(() => {
    leaving.current = true; // now, because the listener above is only removed after the next render
    replace(null, null);
    setOneTimePin(null);
    setComplaintDraft(null);
    setNoticeDraft(null);
    resetIntake();
  }, [replace, resetIntake]);

  const value = useMemo(
    () => ({
      session,
      ended,
      start,
      signOut,
      withToken,
      oneTimePin,
      setOneTimePin,
      complaintDraft,
      setComplaintDraft,
      noticeDraft,
      setNoticeDraft,
      intake,
      forgetEverything,
    }),
    [session, ended, start, signOut, withToken, oneTimePin, complaintDraft, noticeDraft, intake, forgetEverything],
  );
  return <CaseSessionContext.Provider value={value}>{children}</CaseSessionContext.Provider>;
}

export function useCaseSession(): CaseSessionValue {
  const value = useContext(CaseSessionContext);
  if (!value) throw new Error("useCaseSession needs a CaseSessionProvider");
  return value;
}

/** Seconds left until `until` (ms), updated every second. 0 when there is nothing to wait for. */
export function useSecondsLeft(until: number | null): number {
  const left = () => (until === null ? 0 : Math.max(0, Math.ceil((until - Date.now()) / 1000)));
  const [, tick] = useState(0);
  useEffect(() => {
    if (until === null) return;
    const timer = setInterval(() => {
      tick((n) => n + 1);
      if (Date.now() >= until) clearInterval(timer);
    }, 1000);
    return () => clearInterval(timer);
  }, [until]);
  return left();
}

/** An error in words for the case pages, which are not only for developers. */
export function errorText(e: unknown): string {
  if (e instanceof ApiError && e.code === "unreachable") {
    return "We can't reach the server right now. Check your connection and try again.";
  }
  return e instanceof Error ? e.message : "Something went wrong. Please try again.";
}
