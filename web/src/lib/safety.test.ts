import { describe, expect, it } from "vitest";
import { COUNTRIES, NO_ANSWERS, nextStep, TAKE_IT_DOWN, THREAT_HELP, under18Help } from "./safety";

describe("the questions before /intake", () => {
  it("start without any answer, and go nowhere until answered", () => {
    expect(nextStep(NO_ANSWERS)).toBe("unanswered");
    expect(nextStep({ under18: "no", country: "", threat: "no" })).toBe("unanswered");
    expect(nextStep({ under18: "", country: "in", threat: "no" })).toBe("unanswered");
    expect(nextStep({ under18: "no", country: "in", threat: "" })).toBe("unanswered");
  });

  it("only a clear 'no' to under 18 leads on", () => {
    expect(nextStep({ under18: "no", country: "in", threat: "yes" })).toBe("continue");
    for (const under18 of ["yes", "unsure"] as const) {
      for (const threat of ["yes", "no", ""] as const) {
        expect(nextStep({ under18, country: "in", threat })).toBe("under-18-help");
      }
    }
  });

  it("offers Take It Down first in every country", () => {
    for (const { value } of COUNTRIES) expect(under18Help(value)[0]).toBe(TAKE_IT_DOWN);
  });

  it("links only to https pages and phone numbers", () => {
    const links = COUNTRIES.flatMap(({ value }) => [...under18Help(value), THREAT_HELP[value]]);
    for (const l of links) if (l) expect(l.href).toMatch(/^(https:\/\/|tel:\+?\d+$)/);
  });
});
