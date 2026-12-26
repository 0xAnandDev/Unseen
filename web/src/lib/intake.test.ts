import { describe, expect, it } from "vitest";
import { ApiError, type CaseStatus } from "./api";
import { callsLeft, newCase, runCalls, submitOnce, type SendCall } from "./intake";

const statement = { depicted: true, intimate: true, goodFaith: true };

describe("newCase", () => {
  it("sends the answers and fingerprints, and nothing else", () => {
    expect(newCase({ ...statement, shared: false, threat: true, hashes: ["ab"] })).toEqual({
      attestation: {
        version: "2027-01-v1",
        is_depicted_or_authorized: true,
        is_over_18_when_taken: true,
        content_is_intimate: true,
        shared_without_consent: false,
        active_threat: true,
        good_faith: true,
      },
      hashes: ["ab"],
    });
  });

  it("never ticks a statement for the person", () => {
    const { attestation } = newCase({ depicted: false, intimate: false, goodFaith: false, shared: true, threat: false, hashes: [] });
    expect(attestation).toMatchObject({ is_depicted_or_authorized: false, content_is_intimate: false, good_faith: false });
  });
});

/** Tries again after every failure, like the button does, and records what reached the server. */
async function tryUntilSent(failOnce: SendCall | null, details: boolean) {
  const now = { signedIn: false, detailsWaiting: details };
  const made: SendCall[] = [];
  let broken = failOnce;
  const attempt = (call: SendCall, done: () => void) => async () => {
    made.push(call);
    if (broken === call) {
      broken = null;
      throw new ApiError("no answer", 0, "unreachable");
    }
    done();
  };
  const run = {
    "sign-in": attempt("sign-in", () => (now.signedIn = true)),
    save: attempt("save", () => (now.detailsWaiting = false)),
    submit: attempt("submit", () => {}),
  };
  for (let tries = 1; tries <= 2; tries++) {
    try {
      await runCalls(callsLeft(now), run, () => {});
      return { made, tries };
    } catch {
      // try again
    }
  }
  throw new Error("never sent");
}

describe("after the key is saved", () => {
  it("signs in, saves the details, then submits", async () => {
    expect(await tryUntilSent(null, true)).toEqual({ made: ["sign-in", "save", "submit"], tries: 1 });
  });

  it("saves nothing when the details were skipped", async () => {
    expect(await tryUntilSent(null, false)).toEqual({ made: ["sign-in", "submit"], tries: 1 });
  });

  it("goes on from the call that failed, without repeating the others", async () => {
    expect((await tryUntilSent("sign-in", true)).made).toEqual(["sign-in", "sign-in", "save", "submit"]);
    expect((await tryUntilSent("save", true)).made).toEqual(["sign-in", "save", "save", "submit"]);
    expect((await tryUntilSent("submit", true)).made).toEqual(["sign-in", "save", "submit", "submit"]);
  });

  it("signs in again when the session ran out, but doesn't save twice", () => {
    expect(callsLeft({ signedIn: false, detailsWaiting: false })).toEqual(["sign-in", "submit"]);
  });
});

describe("submitOnce", () => {
  const refused = new ApiError("not possible now", 409, "invalid_transition");
  const submit = (e: unknown) => () => Promise.reject(e);
  const status = (s: CaseStatus) => () => Promise.resolve(s);

  it("counts a case that is already waiting as sent: the first answer got lost", async () => {
    await expect(submitOnce(submit(refused), status("pending_review"))).resolves.toBeUndefined();
  });

  it("still fails for a case that ended, and for any other error", async () => {
    await expect(submitOnce(submit(refused), status("withdrawn"))).rejects.toBe(refused);
    const lost = new ApiError("no answer", 0, "unreachable");
    await expect(submitOnce(submit(lost), status("pending_review"))).rejects.toBe(lost);
  });
});
