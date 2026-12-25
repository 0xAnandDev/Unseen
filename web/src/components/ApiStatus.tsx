import { useHealth } from "../health";

/** A small dot and a word: is the API answering /health? */
export function ApiStatus() {
  const { apiUp } = useHealth();
  const state = apiUp === null ? "checking" : apiUp ? "up" : "down";
  const label = apiUp === null ? "Checking API" : apiUp ? "API online" : "API offline";
  return (
    <span className={`api-status ${state}`} role="status" aria-live="polite">
      <i aria-hidden="true" />
      {label}
    </span>
  );
}
