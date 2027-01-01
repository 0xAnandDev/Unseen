// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AuditPage, ReviewCase, ReviewQueue, ReviewerSessionToken } from "../lib/api";
import { CasePanel } from "./CasePanel";
import { Console } from "./Console";
import { ReviewerSessionProvider, useReviewerSession } from "./ReviewerSession";
import { ReviewerSignIn } from "./ReviewerSignIn";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

const jsonResponse = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });

function sessionToken(overrides: Partial<ReviewerSessionToken> = {}): ReviewerSessionToken {
  return {
    access_token: "tok-1",
    token_type: "Bearer",
    expires_in: 900,
    reviewer_id: "11111111-1111-1111-1111-111111111111",
    username: "asha.r",
    role: "reviewer",
    scopes: ["review:read", "review:write"],
    ...overrides,
  };
}

function Harness() {
  const { session } = useReviewerSession();
  return session ? <Console session={session} /> : <ReviewerSignIn />;
}

const flush = () => act(async () => { await Promise.resolve(); await Promise.resolve(); });

function setInput(el: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  setter.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

function submitForm(form: HTMLFormElement) {
  form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
}

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

describe("reviewer console auth and RBAC", () => {
  it("prompts for TOTP code on mfa_required and signs in once provided", async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse(401, { error: "enter your 6-digit authenticator code", code: "mfa_required" }))
      .mockResolvedValueOnce(
        jsonResponse(
          200,
          sessionToken({
            role: "senior_reviewer",
            scopes: ["review:read", "review:write", "review:approve_second", "review:audit"],
          }),
        ),
      )
      .mockResolvedValueOnce(jsonResponse(200, { cases: [], next_cursor: null } satisfies ReviewQueue));
    vi.stubGlobal("fetch", fetchMock);

    await act(async () => {
      root.render(
        <ReviewerSessionProvider>
          <Harness />
        </ReviewerSessionProvider>,
      );
    });

    const inputs = host.querySelectorAll("input");
    await act(async () => {
      setInput(inputs[0], "asha.r");
      setInput(inputs[1], "correct-horse-battery-staple");
    });
    await act(async () => submitForm(host.querySelector("form")!));
    await flush();

    expect(host.textContent).toContain("Enter the 6-digit code from your authenticator app");

    await act(async () => {
      setInput(inputs[2], "654321");
    });
    await act(async () => submitForm(host.querySelector("form")!));
    await flush();

    expect(host.textContent).toContain("Senior reviewer");
    expect(host.textContent).toContain("Audit log");
  });

  it("shows auditor read-only Audit log tab and non-clickable queue metadata", async () => {
    const auditPage: AuditPage = {
      events: [
        {
          id: 42,
          occurred_at: "2027-01-01T00:00:00Z",
          actor_type: "reviewer",
          actor_id: "asha.r",
          action: "case.first_approved",
          case_number: "UNS-TEST-0001-AAAA",
          details: { role: "reviewer" },
        },
      ],
      next_before_id: null,
    };
    const queuePage: ReviewQueue = {
      cases: [
        {
          case_number: "UNS-TEST-0001-AAAA",
          status: "pending_review",
          created_at: "2027-01-01T00:00:00Z",
          status_changed_at: "2027-01-01T00:00:00Z",
          hash_count: 1,
          has_complaint: true,
          triage: { band: "active_threat", reasons: ["active_threat"] },
          attestation: {
            version: "2027-01-v1",
            is_depicted_or_authorized: true,
            is_over_18_when_taken: true,
            content_is_intimate: true,
            shared_without_consent: true,
            active_threat: true,
            good_faith: true,
            attested_at: "2027-01-01T00:00:00Z",
          },
          first_approved_by_id: "11111111-1111-1111-1111-111111111111",
          first_approved_by: "asha.r",
          first_approved_at: "2027-01-01T00:05:00Z",
          requires_second_approval: true,
          awaiting_second_approval: true,
        },
      ],
      next_cursor: null,
    };

    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(
        jsonResponse(200, sessionToken({ username: "aud.1", role: "auditor", scopes: ["review:read", "review:audit"] })),
      )
      .mockResolvedValueOnce(jsonResponse(200, auditPage))
      .mockResolvedValueOnce(jsonResponse(200, queuePage));
    vi.stubGlobal("fetch", fetchMock);

    await act(async () => {
      root.render(
        <ReviewerSessionProvider>
          <Harness />
        </ReviewerSessionProvider>,
      );
    });

    const inputs = host.querySelectorAll("input");
    await act(async () => {
      setInput(inputs[0], "aud.1");
      setInput(inputs[1], "correct-horse-battery-staple");
    });
    await act(async () => submitForm(host.querySelector("form")!));
    await flush();

    expect(host.textContent).toContain("case.first_approved");

    const queueTab = Array.from(host.querySelectorAll("button")).find((b) => b.textContent === "Queue metadata")!;
    await act(async () => queueTab.click());
    await flush();

    expect(host.textContent).toContain("UNS-TEST-0001-AAAA");
    expect(host.textContent).toContain("Awaiting second approval");
    const caseBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent === "UNS-TEST-0001-AAAA");
    expect(caseBtn).toBeUndefined();
  });

  it("blocks the first approver from finalizing their own dual-control case", async () => {
    const details: ReviewCase = {
      case_id: "c1",
      case_number: "UNS-TEST-0002-BBBB",
      status: "pending_review",
      created_at: "2027-01-01T00:00:00Z",
      status_changed_at: "2027-01-01T00:00:00Z",
      hashes: ["a".repeat(64)],
      attestation: {
        version: "2027-01-v1",
        is_depicted_or_authorized: true,
        is_over_18_when_taken: true,
        content_is_intimate: true,
        shared_without_consent: true,
        active_threat: true,
        good_faith: true,
        attested_at: "2027-01-01T00:00:00Z",
      },
      complaint: null,
      review: null,
      first_approved_by_id: "11111111-1111-1111-1111-111111111111",
      first_approved_by: "sen.1",
      first_approved_at: "2027-01-01T00:05:00Z",
      requires_second_approval: true,
      awaiting_second_approval: true,
    };

    await act(async () => {
      root.render(
        <ReviewerSessionProvider>
          <CasePanel
            details={details}
            reviewerId="11111111-1111-1111-1111-111111111111"
            username="sen.1"
            role="senior_reviewer"
            headingRef={{ current: null }}
            onBack={() => {}}
            onDecided={() => {}}
          />
        </ReviewerSessionProvider>,
      );
    });

    expect(host.textContent).toContain("You recorded the first approval on this case");
    const btn = Array.from(host.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Finalize second approval"),
    ) as HTMLButtonElement;
    expect(btn.disabled).toBe(true);
  });

  it("returns to sign-in with revoked message when API answers 401", async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse(200, sessionToken()))
      .mockResolvedValueOnce(
        jsonResponse(401, { error: "your session was revoked, sign in again", code: "invalid_token" }),
      );
    vi.stubGlobal("fetch", fetchMock);

    await act(async () => {
      root.render(
        <ReviewerSessionProvider>
          <Harness />
        </ReviewerSessionProvider>,
      );
    });

    const inputs = host.querySelectorAll("input");
    await act(async () => {
      setInput(inputs[0], "asha.r");
      setInput(inputs[1], "correct-horse-battery-staple");
    });
    await act(async () => submitForm(host.querySelector("form")!));
    await flush();

    expect(host.textContent).toContain("Your session was revoked or is no longer valid");
  });
});
