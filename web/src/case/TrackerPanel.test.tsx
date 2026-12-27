// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { TakedownReport } from "../lib/api";
import { TrackerPanel } from "./TrackerPanel";
import type { ReportsState } from "./useReports";

let root: Root;
let host: HTMLElement;
const now = Date.parse("2026-12-27T12:00:00Z");

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers({ now });
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const report = (change: Partial<TakedownReport>): TakedownReport => ({
  platform: "X",
  law: "in",
  sent_at: "2026-12-27T10:01:00Z",
  reference_number: null,
  outcome: "waiting",
  esafety_notice_at: null,
  ...change,
});
const show = (reports: TakedownReport[], change: ReportsState["change"] = async () => null) =>
  act(() =>
    root.render(<TrackerPanel state={{ reports, error: null, reload: () => {}, change }} start={null} onStarted={() => {}} />),
  );

it("a deadline that passes while the page is open turns into the next step", () => {
  show([report({})]);
  expect(host.textContent).toContain("1 min left");
  expect(host.textContent).toContain("estimated from when you sent it");
  expect(host.textContent).not.toContain("What you can do next");
  act(() => void vi.advanceTimersByTime(70_000));
  expect(host.textContent).toContain("The 2 hours have passed");
  expect(host.querySelector('a[href="https://gac.gov.in"]')).not.toBeNull();
});

it("shows each law's state", () => {
  const text = (r: Partial<TakedownReport>) => {
    show([report(r)]);
    return host.textContent!;
  };
  expect(text({ law: "eu", sent_at: "2026-12-24T11:00:00Z" })).toContain("Waiting for 3 days");
  expect(text({ law: "au" })).toContain("start when eSafety sends a removal notice");
  expect(text({ law: "us", sent_at: "2026-12-25T11:00:00Z" })).toContain("TakeItDown.ftc.gov");
  expect(text({ law: "gb", sent_at: "2026-12-25T11:00:00Z" })).toContain("Revenge Porn Helpline");
  const done = text({ sent_at: "2026-12-20T11:00:00Z", outcome: "removed" });
  expect(done).not.toContain("have passed");
  expect(done).not.toContain("What you can do next");
});

it("saves a new outcome at once", async () => {
  const change = vi.fn(async () => null);
  const r = report({});
  show([r], change);
  const select = host.querySelector("select")!;
  Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(select, "refused");
  await act(async () => void select.dispatchEvent(new Event("change", { bubbles: true })));
  expect(change).toHaveBeenCalledWith(r, { ...r, outcome: "refused" });
});

it("says so when the report was changed in another tab", async () => {
  show([report({})], async () => ({ gone: true, text: "changed somewhere else" }));
  const button = (name: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === name)!;
  act(() => button("Edit").click());
  await act(async () => button("Save").click());
  expect(host.querySelector('[role="alert"]')!.textContent).toBe("changed somewhere else");
  expect(host.querySelector("form")).toBeNull();
});
