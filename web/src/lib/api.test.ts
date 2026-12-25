import { afterEach, describe, expect, it, vi } from "vitest";
import {
  ApiError,
  getMyCase,
  openCase,
  rotateMyPin,
  startCaseSession,
  submitMyCase,
  withdrawMyCase,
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
        version: "2026-12-v1",
        is_depicted_or_authorized: true,
        is_over_18_when_taken: null,
        content_is_intimate: true,
        shared_without_consent: false,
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
    expect(mock.mock.calls.map(([url, init]) => `${init.method} ${url}`)).toEqual([
      "GET /api/cases/me",
      "POST /api/cases/me/submit",
      "POST /api/cases/me/withdraw",
      "POST /api/cases/me/pin",
    ]);
    for (const [, init] of mock.mock.calls) {
      expect(init.headers).toEqual({ authorization: "Bearer tok" });
      expect(init.body).toBeUndefined();
    }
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
