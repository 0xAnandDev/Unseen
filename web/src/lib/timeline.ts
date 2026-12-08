import type { DeliveryEntry } from "./api";

/** One line of the webhook timeline, in plain words. */
export function describeDelivery(e: DeliveryEntry): string {
  const what = e.event === "hash.added" ? "Block" : "Unblock";
  switch (e.stage) {
    case "queued":
      return `${what} webhook queued in Redis`;
    case "delivered":
      return `Delivered on attempt ${e.attempt}: platform said OK`;
    case "retrying": {
      const wait = e.retry_in_ms === undefined ? "" : `, retrying in ${(e.retry_in_ms / 1000).toFixed(1)} s`;
      return `Attempt ${e.attempt} failed (${e.detail ?? "temporary error"})${wait}`;
    }
    case "failed":
      return `Gave up: ${e.detail ?? "permanent error"}`;
  }
}

/** Has the webhook for this event reached a final state? */
export function finished(entries: DeliveryEntry[], event: DeliveryEntry["event"]): "delivered" | "failed" | null {
  for (const e of entries) {
    if (e.event === event && (e.stage === "delivered" || e.stage === "failed")) return e.stage;
  }
  return null;
}
