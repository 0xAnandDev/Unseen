import { useRef, useState, type ReactNode } from "react";
import { useHealth } from "../health";
import { WifiOffIcon } from "./Icons";

/** Shown in place of something that needs the network. Says which side the problem is on. */
export function OfflineState({ onRetry, children }: { onRetry?: () => void; children?: ReactNode }) {
  const { online, recheck } = useHealth();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);

  async function retry() {
    setBusy(true);
    setFailed(false);
    // At least half a second, so a quick failure still looks like an attempt.
    const [ok] = await Promise.all([recheck(), new Promise((r) => setTimeout(r, 500))]);
    setBusy(false);
    setFailed(!ok);
    if (ok) onRetry?.();
  }

  return (
    <div className="offline-state">
      <div className="offline-tile">
        <WifiOffIcon />
      </div>
      <div role="status">
        <h2>{online ? "Can't reach Unseen" : "No internet connection"}</h2>
        <p>
          {online
            ? "Our server isn't answering right now. Wait a moment and try again."
            : "It seems you are offline. Check your internet connection and try again."}
        </p>
      </div>
      {children && <p className="offline-hint">{children}</p>}
      <button type="button" className="btn primary" onClick={retry} disabled={busy}>
        {busy ? "Checking…" : "Try again"}
      </button>
      <p className="offline-failed" role="status">
        {failed && "Still no answer."}
      </p>
    </div>
  );
}

/**
 * Swaps its children for OfflineState while they can't work. They stay mounted, so
 * nothing typed or picked is lost. Once the API has answered, a later API outage
 * doesn't hide them (one missed check would blank a half-filled form); the forms
 * show their own errors for that.
 */
export function NetworkOnly({ children, hint }: { children: ReactNode; hint?: ReactNode }) {
  const { online, apiUp } = useHealth();
  const answered = useRef(false);
  if (apiUp) answered.current = true;
  const blocked = !online || (apiUp === false && !answered.current);
  return (
    <>
      {blocked && (
        <div className="panel">
          <OfflineState>{hint}</OfflineState>
        </div>
      )}
      <div hidden={blocked}>{children}</div>
    </>
  );
}
