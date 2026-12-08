import { describe, expect, it } from "vitest";
import type { DeliveryEntry } from "./api";
import { describeDelivery, finished } from "./timeline";

const at = "2026-12-08T18:00:00Z";
const entry = (e: Partial<DeliveryEntry>): DeliveryEntry => ({
  event: "hash.added",
  stage: "queued",
  attempt: 0,
  at,
  ...e,
});

describe("webhook timeline", () => {
  it("describes each stage in plain words", () => {
    expect(describeDelivery(entry({}))).toBe("Block webhook queued in Redis");
    expect(
      describeDelivery(entry({ stage: "retrying", attempt: 1, detail: "platform answered HTTP 500", retry_in_ms: 1100 })),
    ).toBe("Attempt 1 failed (platform answered HTTP 500), retrying in 1.1 s");
    expect(describeDelivery(entry({ stage: "delivered", attempt: 2 }))).toBe("Delivered on attempt 2: platform said OK");
    expect(describeDelivery(entry({ event: "hash.removed" }))).toBe("Unblock webhook queued in Redis");
  });

  it("knows when an event is finished", () => {
    const log = [entry({}), entry({ stage: "retrying", attempt: 1 })];
    expect(finished(log, "hash.added")).toBeNull();
    log.push(entry({ stage: "delivered", attempt: 2 }));
    expect(finished(log, "hash.added")).toBe("delivered");
    expect(finished(log, "hash.removed")).toBeNull();
  });
});
