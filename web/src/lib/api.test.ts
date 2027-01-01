import { afterEach, describe, expect, it, vi } from "vitest";
import {
  ApiError,
  decideCase,
  deleteMyDetails,
  getMyCase,
  getMyComplaint,
  getMyDossier,
  getMyReports,
  getReviewCase,
  getReviewQueue,
  openCase,
  rotateMyPin,
  saveMyComplaint,
  saveMyReports,
  startCaseSession,
  startReviewerSession,
  submitMyCase,
  withdrawMyCase,
  type Complaint,
  type NewCase,
} from "./api";

function answer(status: number, body: unknown, headers: Record<string, string> = {}) {
  const mock = vi.fn(async (_url: string, _init: RequestInit) => new Response(JSON.stringify(body), { status, headers }));
  vi.stubGlobal("fetch", mock);
  return mock;
}

const failure = (p: Promise<unknown>): Promise<ApiError> =>
  p.then(
    () => {
      throw new Error("expected a failure");
    },
    (e) => e as ApiError,
  );

afterEach(() => vi.unstubAllGlobals());

describe("case endpoints", () => {
  it("opens a case with exactly the attestation and hashes", async () => {
    const newCase: NewCase = {
      attestation: {
        version: "2027-01-v1",
        is_depicted_or_authorized: true,
        is_over_18_when_taken: true,
        content_is_intimate: true,
        shared_without_consent: false,
        active_threat: true,
        good_faith: true,
      },
      hashes: ["a".repeat(64)],
    };
    const mock = answer(201, {});
    await openCase(newCase);
    const [url, init] = mock.mock.calls[0];
    expect(url).toBe("/api/cases");
    expect(init.method).toBe("POST");
    expect(JSON.parse(init.body as string)).toEqual(newCase);
  });

  it("sends the token only in the Authorization header", async () => {
    const mock = answer(200, {});
    await getMyCase("tok");
    await submitMyCase("tok");
    await withdrawMyCase("tok");
    await rotateMyPin("tok");
    await deleteMyDetails("tok");
    expect(mock.mock.calls.map(([url, init]) => `${init.method} ${url}`)).toEqual([
      "GET /api/cases/me",
      "POST /api/cases/me/submit",
      "POST /api/cases/me/withdraw",
      "POST /api/cases/me/pin",
      "DELETE /api/cases/me/details",
    ]);
    for (const [, init] of mock.mock.calls) {
      expect(init.headers).toEqual({ authorization: "Bearer tok" });
      expect(init.body).toBeUndefined();
    }
  });
});

describe("complaint endpoints", () => {
  const complaint: Complaint = {
    category: "sextortion",
    sub_category: null,
    incident_at: "2026-12-20T16:00:00.000Z",
    delay_reason: null,
    location: null,
    platforms: [],
    narrative: "x",
    suspect: null,
    anonymous: true,
  };

  it("saves exactly the complaint with PUT and the bearer token", async () => {
    const mock = answer(200, {});
    await saveMyComplaint("tok", complaint);
    const [url, init] = mock.mock.calls[0];
    expect(`${init.method} ${url}`).toBe("PUT /api/cases/me/complaint");
    expect(init.headers).toMatchObject({ authorization: "Bearer tok" });
    expect(JSON.parse(init.body as string)).toEqual(complaint);
  });

  it("saves the takedown reports as one list, and reads them", async () => {
    const reports = [
      { platform: "X", law: "us", sent_at: "2026-12-27T10:00:00Z", reference_number: null, outcome: "waiting", esafety_notice_at: null },
    ] as const;
    const mock = answer(200, { reports, updated_at: null });
    await saveMyReports("tok", [...reports]);
    await getMyReports("tok");
    const [put, get] = mock.mock.calls;
    expect(`${put[1].method} ${put[0]}`).toBe("PUT /api/cases/me/reports");
    expect(put[1]).toMatchObject({ cache: "no-store", headers: { authorization: "Bearer tok" } });
    expect(JSON.parse(put[1].body as string)).toEqual({ reports });
    expect(get[0]).toBe("/api/cases/me/reports");
    expect(get[1]).toMatchObject({ method: "GET", cache: "no-store", headers: { authorization: "Bearer tok" } });
  });

  it("asks for the NCRP dossier, uncached", async () => {
    const mock = answer(200, {});
    await getMyDossier("tok");
    const [url, init] = mock.mock.calls[0];
    expect(url).toBe("/api/cases/me/dossier?format=ncrp-in");
    expect(init).toMatchObject({ method: "GET", cache: "no-store", headers: { authorization: "Bearer tok" } });
  });

  it("reads 'nothing saved yet' as null, but not other failures", async () => {
    answer(404, { error: "no complaint has been saved for this case yet", code: "not_found" });
    expect(await getMyComplaint("tok")).toBeNull();
    answer(404, "some proxy page");
    expect(await failure(getMyComplaint("tok"))).toMatchObject({ status: 404 });
    answer(401, { error: "sign in again", code: "invalid_token" });
    expect(await failure(getMyComplaint("tok"))).toMatchObject({ status: 401 });
  });
});

describe("reviewer endpoints", () => {
  it("signs in with username, password and optional totp_code in the body only", async () => {
    const mock = answer(200, {});
    await startReviewerSession("asha.r", "correct-horse-battery-staple");
    const [url, init] = mock.mock.calls[0];
    expect(`${init.method} ${url}`).toBe("POST /api/auth/reviewer-session");
    expect(JSON.parse(init.body as string)).toEqual({
      username: "asha.r",
      password: "correct-horse-battery-staple",
    });

    await startReviewerSession("asha.r", "correct-horse-battery-staple", " 654321 ");
    expect(JSON.parse(mock.mock.calls[1][1].body as string)).toEqual({
      username: "asha.r",
      password: "correct-horse-battery-staple",
      totp_code: "654321",
    });
  });

  it("reads the pending queue page by page, and one case, uncached", async () => {
    const mock = answer(200, {});
    await getReviewQueue("tok", "triage");
    await getReviewQueue("tok", "oldest", "17.UNS-1&x");
    await getReviewCase("tok", "UNS-1");
    expect(mock.mock.calls.map(([url]) => url)).toEqual([
      "/api/review/cases?status=pending_review&sort=triage",
      "/api/review/cases?status=pending_review&sort=oldest&cursor=17.UNS-1%26x",
      "/api/review/cases/UNS-1",
    ]);
    for (const [, init] of mock.mock.calls) {
      expect(init).toMatchObject({ method: "GET", cache: "no-store", headers: { authorization: "Bearer tok" } });
    }
  });

  it("sends exactly the decision: the API refuses fields it doesn't know", async () => {
    const mock = answer(200, {});
    await decideCase("tok", "UNS-1", { decision: "approve" });
    await decideCase("tok", "UNS-1", { decision: "reject", rejection_code: "other", reason: "why" });
    expect(mock.mock.calls.map(([, init]) => JSON.parse(init.body as string))).toEqual([
      { decision: "approve" },
      { decision: "reject", rejection_code: "other", reason: "why" },
    ]);
    const [url, init] = mock.mock.calls[0];
    expect(`${init.method} ${url}`).toBe("POST /api/review/cases/UNS-1/decision");
    expect(init.headers).toEqual({ authorization: "Bearer tok", "content-type": "application/json" });
  });
});

describe("errors", () => {
  it("keeps the code of a wrong PIN", async () => {
    answer(401, { error: "wrong case number or recovery PIN", code: "unauthorized" });
    expect(await failure(startCaseSession("n", "p"))).toMatchObject({ status: 401, code: "unauthorized", retryAfter: null });
  });

  it("reads Retry-After and keeps the API's words for a locked case", async () => {
    answer(429, { error: "too many wrong PINs for this case", code: "case_locked" }, { "retry-after": "900" });
    expect(await failure(startCaseSession("n", "p"))).toMatchObject({
      status: 429,
      code: "case_locked",
      retryAfter: 900,
      message: "too many wrong PINs for this case",
    });
  });

  it("says how long to wait when rate limited, with or without the header", async () => {
    answer(429, { error: "slow down", code: "rate_limited" }, { "retry-after": "12" });
    expect((await failure(startCaseSession("n", "p"))).message).toBe("Too many requests. Wait 12 seconds and try again.");
    answer(429, { error: "slow down", code: "rate_limited" });
    expect(await failure(startCaseSession("n", "p"))).toMatchObject({
      message: "Too many requests. Wait a few seconds and try again.",
      retryAfter: null,
    });
  });

  it("marks a missing answer as unreachable", async () => {
    vi.stubGlobal("fetch", async () => {
      throw new TypeError("Failed to fetch");
    });
    expect(await failure(getMyCase("tok"))).toMatchObject({ status: 0, code: "unreachable" });
  });
});
