// @vitest-environment happy-dom
import { act, useEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CaseDetails, SavedComplaint, TakedownReport } from "../lib/api";
import { toForm } from "../lib/complaint";
import { EMPTY_NOTICE } from "../lib/notices";
import { CaseSessionProvider, useCaseSession } from "./CaseSession";
import { Dashboard } from "./Dashboard";

/** A stand-in for the API, holding one case. */
let details: CaseDetails;
let complaint: SavedComplaint | null;
let reports: TakedownReport[];
let calls: string[];
let refuse: { status: number; body: object } | null;

let root: Root;
let host: HTMLElement;
let context: ReturnType<typeof useCaseSession>;

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status });

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  details = {
    case_id: "c1",
    case_number: "UNS-7K4Q-9M2X-ZP3D",
    status: "approved",
    status_changed_at: "2026-12-20T10:00:00Z",
    created_at: "2026-12-19T10:00:00Z",
    rejection_code: null,
    hash_count: 2,
    attestation_version: "2027-01-v1",
    attested_at: "2026-12-19T10:00:00Z",
    pin_rotated_at: null,
    details_deleted_at: null,
    session_expires_at: "2099-01-01T00:00:00Z",
  };
  complaint = {
    complaint: {
      category: "harassment",
      sub_category: null,
      incident_at: "2026-12-18T10:00:00Z",
      delay_reason: null,
      location: null,
      platforms: [],
      narrative: "SECRET NARRATIVE",
      suspect: null,
      anonymous: true,
    },
    created_at: "2026-12-19T11:00:00Z",
    updated_at: "2026-12-19T11:00:00Z",
  };
  reports = [
    { platform: "SECRET PLATFORM", law: "eu", sent_at: "2026-12-19T12:00:00Z", reference_number: null, outcome: "waiting", esafety_notice_at: null },
  ];
  calls = [];
  refuse = null;
  vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
    const call = `${init.method} ${url}`;
    calls.push(call);
    switch (call) {
      case "GET /api/cases/me":
        return json(200, details);
      case "GET /api/cases/me/complaint":
        return complaint ? json(200, complaint) : json(404, { error: "none", code: "not_found" });
      case "GET /api/cases/me/reports":
        return json(200, { reports, updated_at: null });
      case "DELETE /api/cases/me/details": {
        if (refuse) return json(refuse.status, refuse.body);
        const deleted = complaint !== null || reports.length > 0;
        complaint = null;
        reports = [];
        if (deleted) details = { ...details, details_deleted_at: "2026-12-27T12:00:00Z" };
        return json(200, { deleted, details_deleted_at: details.details_deleted_at });
      }
    }
    throw new Error(`unexpected ${call}`);
  });
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

function SignedIn() {
  context = useCaseSession();
  const { session, start } = context;
  useEffect(() => start("UNS-7K4Q-9M2X-ZP3D", { access_token: "tok", token_type: "Bearer", expires_in: 900 }), [start]);
  return session && <Dashboard session={session} />;
}

const show = () =>
  act(async () =>
    root.render(
      <MemoryRouter>
        <CaseSessionProvider>
          <SignedIn />
        </CaseSessionProvider>
      </MemoryRouter>,
    ),
  );
const button = (name: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === name);
const press = (name: string) => act(async () => button(name)!.click());
const deletions = () => calls.filter((c) => c.startsWith("DELETE")).length;

/** Everything on the page, also what is typed into fields. */
const page = () =>
  host.textContent + [...host.querySelectorAll<HTMLInputElement>("input, textarea")].map((f) => f.value).join(" ");

it("asks first, and Cancel deletes nothing", async () => {
  await show();
  expect(page()).toContain("SECRET NARRATIVE");
  expect(page()).toContain("SECRET PLATFORM");
  await press("Delete my details now");
  expect(deletions()).toBe(0);
  expect(host.textContent).toContain("Delete your incident details and takedown tracker for good?");
  expect(document.activeElement).toBe(button("Cancel")); // Enter must not delete
  await press("Cancel");
  expect(deletions()).toBe(0);
  expect(button("Delete my details now")).toBeDefined();
  expect(page()).toContain("SECRET NARRATIVE");
});

it("after confirming, nothing of the details is left on the page or in the tab, and the case stays", async () => {
  await show();
  act(() => {
    const form = { ...toForm(complaint!.complaint), narrative: "SECRET NARRATIVE, still typing" };
    context.setComplaintDraft({ caseId: "c1", form, dirty: true });
    context.setNoticeDraft({ caseId: "c1", form: { ...EMPTY_NOTICE, name: "SECRET NAME" } });
  });
  await press("Delete my details now");
  await press("Yes, delete them");
  expect(deletions()).toBe(1);
  expect(host.querySelector('[role="status"]')!.textContent).toBe("Your incident details and takedown tracker are deleted.");
  expect(host.textContent).toContain("Saved details were last deleted on");
  expect(page()).not.toContain("SECRET");
  expect(context.complaintDraft).toBeNull();
  expect(context.noticeDraft).toBeNull();
  expect(host.textContent).toContain("UNS-7K4Q-9M2X-ZP3D");
  expect(host.textContent).toContain("Approved");
  expect(button("Withdraw case")).toBeDefined();

  // Still so after reading everything again.
  await press("Refresh");
  expect(page()).not.toContain("SECRET");
  expect(host.textContent).toContain("Saved details were last deleted on");

  await press("Delete my details now");
  await press("Yes, delete them");
  expect(host.textContent).toContain("Nothing was saved, so there was nothing to delete.");
});

it("keeps everything on screen when the deletion fails", async () => {
  await show();
  refuse = { status: 500, body: { error: "internal error", code: "internal" } };
  await press("Delete my details now");
  await press("Yes, delete them");
  expect(host.querySelector('[role="alert"]')!.textContent).toBe("internal error");
  expect(page()).toContain("SECRET NARRATIVE");
  expect(page()).toContain("SECRET PLATFORM");
  expect(host.textContent).not.toContain("are deleted");
});

it("a rejected case can delete its details too, and shows when its fingerprints are gone", async () => {
  details = { ...details, status: "rejected", hash_count: 0 };
  await show();
  expect(host.textContent).toContain("FingerprintsDeleted");
  await press("Delete my details now");
  await press("Yes, delete them");
  expect(deletions()).toBe(1);
  expect(host.textContent).toContain("No details were saved for this case.");
});
