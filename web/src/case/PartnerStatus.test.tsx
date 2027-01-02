// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PartnerCaseStatus, PartnerHealthView } from "../lib/api";
import { PartnerStatus } from "./PartnerStatus";
import { PartnersPanel } from "../review/PartnersPanel";
import { ReviewerSessionProvider, useReviewerSession } from "../review/ReviewerSession";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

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

describe("PartnerStatus", () => {
  it("clearly distinguishes acknowledged (received hash) from content removed", async () => {
    const partners: PartnerCaseStatus[] = [
      { partner_name: "Alpha Social", state: "acknowledged", updated_at: "2027-01-02T00:00:00Z" },
      { partner_name: "Beta Social", state: "removed", updated_at: "2027-01-02T00:05:00Z" },
    ];
    await act(async () => {
      root.render(<PartnerStatus partners={partners} />);
    });
    expect(host.textContent).toContain("Alpha Social");
    expect(host.textContent).toContain("Acknowledged (received hash)");
    expect(host.textContent).toContain("does not mean a post has been removed");
    expect(host.textContent).toContain("Beta Social");
    expect(host.textContent).toContain("Content removed");
  });
});

function PartnersHarness() {
  const { start, session } = useReviewerSession();
  if (!session) {
    return (
      <button
        type="button"
        onClick={() =>
          start({
            access_token: "tok-1",
            token_type: "Bearer",
            expires_in: 900,
            reviewer_id: "11111111-1111-1111-1111-111111111111",
            username: "aud.1",
            role: "auditor",
            scopes: ["review:read", "review:audit"],
          })
        }
      >
        Start session
      </button>
    );
  }
  return <PartnersPanel />;
}

describe("PartnersPanel", () => {
  it("renders partner health and circuit-breaker state for auditor / senior_reviewer", async () => {
    const list: PartnerHealthView[] = [
      {
        id: "p1",
        slug: "alpha-net",
        display_name: "Alpha Net",
        is_sandbox: false,
        enabled: true,
        protocol_version: "1",
        supported_algorithms: ["pdq-256"],
        circuit_state: "open",
        consecutive_failures: 5,
        circuit_opened_at: "2027-01-02T00:00:00Z",
        last_success_at: null,
        last_failure_at: "2027-01-02T00:00:00Z",
        last_error: "HTTP 500",
        pending_count: 2,
        dispatched_count: 1,
        acknowledged_count: 3,
        failed_count: 4,
        dead_lettered_count: 1,
        removed_outcomes: 1,
        matched_outcomes: 2,
      },
    ];
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(
        new Response(JSON.stringify(list), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
      ),
    );

    await act(async () => {
      root.render(
        <ReviewerSessionProvider>
          <PartnersHarness />
        </ReviewerSessionProvider>,
      );
    });
    await act(async () => {
      host.querySelector("button")!.click();
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(host.textContent).toContain("Alpha Net");
    expect(host.textContent).toContain("alpha-net");
    expect(host.textContent).toContain("open");
    expect(host.textContent).toContain("5 fail");
    expect(host.textContent).toContain("2 matched · 1 removed");
  });
});
