import { describe, expect, it } from "vitest";
import {
  canSubmit,
  canWithdraw,
  describeStatus,
  formatCountdown,
  normalizeCaseNumber,
  normalizePin,
  recoveryKeyText,
} from "./caseInfo";

describe("typed codes", () => {
  it("reads case numbers the way the API does", () => {
    const want = "UNS-7K4Q-9M2X-ZP3D";
    for (const typed of [want, "uns-7k4q-9m2x-zp3d", " UNS7K4Q9M2XZP3D ", "7K4Q 9M2X ZP3D"]) {
      expect(normalizeCaseNumber(typed)).toBe(want);
    }
    expect(normalizeCaseNumber("UNS-OI4L-9M2X-ZP3D")).toBe("UNS-0141-9M2X-ZP3D");
  });

  it("refuses what can't be a case number", () => {
    for (const typed of ["", "UNS", "UNS-7K4Q-9M2X", "UNS-7K4Q-9M2X-ZP3U", "UNS-7K4Q-9M2X-ZP3D-1"]) {
      expect(normalizeCaseNumber(typed)).toBeNull();
    }
  });

  it("reads PINs with or without dashes and refuses other lengths and characters", () => {
    expect(normalizePin("8f3kq2mz7tndw1xa")).toBe("8F3K-Q2MZ-7TND-W1XA");
    expect(normalizePin("8F3K Q2MZ 7TND WLXA")).toBe("8F3K-Q2MZ-7TND-W1XA");
    expect(normalizePin("8F3K-Q2MZ-7TND")).toBeNull();
    expect(normalizePin("8F3K-Q2MZ-7TND-W1X!")).toBeNull();
  });
});

describe("countdown", () => {
  it("shows minutes and seconds, and hours when needed", () => {
    expect(formatCountdown(900)).toBe("15:00");
    expect(formatCountdown(65)).toBe("1:05");
    expect(formatCountdown(3605)).toBe("1:00:05");
    expect(formatCountdown(24 * 3600)).toBe("24:00:00");
    expect(formatCountdown(-3)).toBe("0:00");
  });
});

describe("status", () => {
  it("offers the moves the API allows", () => {
    const all = ["submitted", "pending_review", "approved", "rejected", "withdrawn", "expired"];
    expect(all.filter(canSubmit)).toEqual(["submitted"]);
    expect(all.filter(canWithdraw)).toEqual(["submitted", "pending_review", "approved"]);
  });

  it("copes with a status it doesn't know", () => {
    expect(describeStatus("pending_review").label).toBe("Pending review");
    expect(describeStatus("on_hold").label).toBe("on hold");
    expect(describeStatus("constructor").label).toBe("constructor");
  });
});

describe("recovery key file", () => {
  it("holds a case number and PIN that sign-in accepts", () => {
    const text = recoveryKeyText("UNS-7K4Q-9M2X-ZP3D", "ABCD-EFGH-JKMN-PQRS", "https://example.test/case");
    const lines = text.split("\r\n");
    const value = (label: string) => lines.find((l) => l.startsWith(label))!.slice(label.length);
    expect(normalizeCaseNumber(value("Case number:"))).toBe("UNS-7K4Q-9M2X-ZP3D");
    expect(normalizePin(value("Recovery PIN:"))).toBe("ABCD-EFGH-JKMN-PQRS");
    expect(text).toContain("https://example.test/case");
  });
});
