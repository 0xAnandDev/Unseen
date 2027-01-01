import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ApiError, type ReviewerRole, type ReviewerSessionToken } from "../lib/api";

export interface ReviewerSession {
  token: string;
  /** Immutable reviewer UUID. */
  reviewerId: string;
  username: string;
  role: ReviewerRole;
  scopes: string[];
  /** By this device's clock, in ms. */
  expiresAt: number;
}

type Ended = "expired" | "refused" | null;

interface ReviewerSessionValue {
  session: ReviewerSession | null;
  /** Why the last session ended, when it wasn't by signing out. */
  ended: Ended;
  start: (token: ReviewerSessionToken) => void;
  signOut: () => void;
  /** Runs a call with the current token. A 401 ends the session immediately. */
  withToken: <T>(action: (token: string) => Promise<T>) => Promise<T>;
}

const ReviewerSessionContext = createContext<ReviewerSessionValue | null>(null);

/**
 * Holds the reviewer session in memory only. Nothing is shared with the case session
 * (`case/CaseSession.tsx`): it has its own context, and it is mounted by the /review page
 * alone, so leaving that page forgets the token.
 */
export function ReviewerSessionProvider({ children }: { children: ReactNode }) {
  const [session, setSession] = useState<ReviewerSession | null>(null);
  const [ended, setEnded] = useState<Ended>(null);
  const current = useRef<ReviewerSession | null>(null);

  const replace = useCallback((next: ReviewerSession | null, why: Ended) => {
    current.current = next;
    setSession(next);
    setEnded(why);
  }, []);

  const start = useCallback(
    (t: ReviewerSessionToken) =>
      replace(
        {
          token: t.access_token,
          reviewerId: t.reviewer_id,
          username: t.username,
          role: t.role,
          scopes: t.scopes,
          expiresAt: Date.now() + t.expires_in * 1000,
        },
        null,
      ),
    [replace],
  );
  const signOut = useCallback(() => replace(null, null), [replace]);

  const withToken = useCallback(
    async <T,>(action: (token: string) => Promise<T>): Promise<T> => {
      const used = current.current;
      if (!used) throw new ApiError("Sign in again.", 401, "invalid_token");
      try {
        return await action(used.token);
      } catch (e) {
        if (e instanceof ApiError && e.status === 401 && current.current === used) replace(null, "refused");
        throw e;
      }
    },
    [replace],
  );

  // Checked every second (not one long timer), so a laptop waking from sleep notices straight away.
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

  const value = useMemo(
    () => ({ session, ended, start, signOut, withToken }),
    [session, ended, start, signOut, withToken],
  );
  return <ReviewerSessionContext.Provider value={value}>{children}</ReviewerSessionContext.Provider>;
}

export function useReviewerSession(): ReviewerSessionValue {
  const value = useContext(ReviewerSessionContext);
  if (!value) throw new Error("useReviewerSession needs a ReviewerSessionProvider");
  return value;
}
