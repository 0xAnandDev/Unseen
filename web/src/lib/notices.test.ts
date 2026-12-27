import { describe, expect, it } from "vitest";
import {
  adultCheck,
  buildNotice,
  checkNotice,
  EMPTY_NOTICE,
  LAWS,
  lawsFor,
  mustNotSend,
  noticeFile,
  type LawId,
  type NoticeForm,
} from "./notices";
import { checklist, findPlatform, PLATFORMS, savedPlatforms } from "./platforms";

const suspect = { name: "Rahul Verma", handles: ["@rv_99", "bad.guy"], phone: "+91 98765 43210", email: "rv@example.com", notes: null };
const form: NoticeForm = {
  ...EMPTY_NOTICE,
  country: "in",
  platform: "x",
  links: "https://x.com/a/status/1\nhttps://x.com/a/status/2",
  role: "self",
  tookIt: "yes",
  description: "A photo of me at home, posted in December.",
  name: "Asha Example",
  email: "asha@example.org",
  contact: "12 Test Street",
  signature: "Asha E.",
};
const on = new Date(2026, 11, 27, 12);
const body = (law: LawId, change: Partial<NoticeForm> = {}) => {
  const n = buildNotice({ ...form, ...change }, law, "X (Twitter)", on);
  return `${n.subject}\n${n.body}`;
};
const has = (text: string, parts: (string | RegExp)[]) => {
  for (const p of parts) typeof p === "string" ? expect(text).toContain(p) : expect(text).toMatch(p);
};

describe("required elements", () => {
  it("every notice: each link, a name, a way to answer, a signature and the date", () => {
    for (const law of Object.keys(LAWS) as LawId[]) {
      has(body(law), [
        "1. https://x.com/a/status/1",
        "2. https://x.com/a/status/2",
        "Name: Asha Example",
        "Email: asha@example.org",
        "Phone or address: 12 Test Street",
        "Signature: Asha E.",
        "Date: 27 December 2026",
        "A photo of me at home",
      ]);
    }
  });

  it("India, IT Rules 2021 rule 3(2)(b): the individual, the kind of content, removal within 2 hours", () => {
    has(body("in"), [
      "rule 3(2)(b)",
      "Grievance Officer",
      "I am the individual shown",
      "prima facie",
      "exposes the private area",
      "full or partial nudity",
      "sexual act or conduct",
      "artificially morphed images",
      "all reasonable and practicable measures to remove or disable access",
      "within 2 hours",
    ]);
    has(body("in", { role: "representative" }), ["on behalf of the individual"]);
  });

  it("US, 47 U.S.C. 223a(a)(1)(B): signature, location, good-faith statement and contact; 48 hours and copies", () => {
    has(body("us"), [
      "47 U.S.C. 223a",
      "written request",
      "identifiable individual",
      "good faith belief that this intimate visual depiction of me was published without my consent",
      "not later than 48 hours after receiving",
      "known identical copies",
    ]);
    has(body("us", { role: "representative" }), [
      "authorized to act on behalf of the identifiable individual",
      "The identifiable individual has a good faith belief",
    ]);
  });

  it("UK, section 20A(2): all three declarations, 48 hours and the same content elsewhere", () => {
    has(body("gb"), [
      "section 20A of the Online Safety Act 2023",
      "section 100 of the Crime and Policing Act 2026",
      /declare that the content .* is intimate image content/,
      "I declare that I am the subject of the content",
      "made in good faith and is true to the best of my knowledge and belief",
      "no later than 48 hours",
      "substantially the same",
    ]);
    has(body("gb", { role: "representative" }), ["acting on behalf of the subject"]);
  });

  it("EU, DSA Article 16(2): reasons, exact location, name and email, good faith; no made-up deadline", () => {
    const text = body("eu");
    has(text, [
      "Article 16 of Regulation (EU) 2022/2065",
      "Why the content is illegal",
      "without consent",
      "good faith belief that the information and allegations in this notice are accurate and complete",
      "timely, diligent, non-arbitrary and objective",
      "how I can challenge it",
    ]);
    expect(text).not.toMatch(/\bhours?\b/);
    expect(LAWS.eu.deadline).toContain("No fixed number of hours");
  });

  it("DMCA, 17 U.S.C. 512(c)(3)(A)(i) to (vi)", () => {
    has(body("dmca"), [
      "17 U.S.C. 512(c)(3)",
      "The copyrighted work",
      "The infringing material to remove",
      "good faith belief that the use of the material in the manner complained of is not authorized by the copyright owner, its agent, or the law",
      "The information in this notification is accurate, and under penalty of perjury",
      "authorized to act on the owner's behalf",
    ]);
  });

  it("every law says where it comes from, its version, when it was checked and what comes next", () => {
    for (const law of Object.values(LAWS)) {
      expect(law.source.href).toMatch(/^https:\/\//);
      expect(law.version).toMatch(/^\d+$/);
      expect(law.checked).toMatch(/^\d{4}-\d\d-\d\d$/);
      expect(law.next.length).toBeGreaterThan(20);
    }
    has(LAWS.in.next, ["Grievance Appellate Committee", "30 days", "1930"]);
    has(LAWS.us.next, ["Federal Trade Commission"]);
    has(LAWS.gb.next, ["Revenge Porn Helpline"]);
    expect([LAWS.in.deadline, LAWS.us.deadline, LAWS.gb.deadline].map((d) => d.split(" ")[0])).toEqual(["2", "48", "48"]);
  });
});

it("offers the laws that fit, and copyright only to whoever took the picture", () => {
  const ids = (...a: Parameters<typeof lawsFor>) => lawsFor(...a).map((l) => l.law.id);
  const x = findPlatform("X");
  expect(ids("in", x, "")).toEqual(["in", "us"]);
  expect(ids("gb", x, "no")).toEqual(["gb", "us"]);
  expect(ids("us", x, "no")).toEqual(["us"]);
  expect(ids("eu", null, "")).toEqual(["eu", "us"]);
  expect(ids("au", x, "")).toEqual(["us"]); // next to the eSafety guide
  expect(ids("other", x, "yes")).toEqual(["us", "dmca"]);
  const google = findPlatform("google");
  expect(ids("us", google, "no")).toEqual([]);
  expect(ids("in", google, "no")).toEqual(["in"]);
});

it("only adult cases get notices", () => {
  const c = (attestation_version: string | null, rejection_code: string | null = null) => ({ attestation_version, rejection_code });
  expect(adultCheck(c("2027-01-v1"))).toBe("adult");
  expect(adultCheck(c("2027-01-v1", "unclear"))).toBe("adult");
  expect(adultCheck(c("2026-12-v1"))).toBe("ask");
  expect(adultCheck(c(null))).toBe("ask");
  expect(adultCheck(c("2027-01-v1", "possible_minor"))).toBe("no");
});

describe("what must never be in a notice", () => {
  it("refuses images, fingerprints, the case number, the PIN and suspect details", () => {
    for (const text of [
      "data:image/png;base64,iVBORw0KGgo",
      `it is ${"ab12".repeat(16)}`,
      "my case UNS-7K4Q-9M2X-ZP3D",
      "pin 7K4Q-9M2X-ZP3D-8HJK",
      "pin 7K4Q9M2XZP3D8HJK",
      "it was rahul verma.",
      "posted by @RV_99",
      "ask rv@example.com",
      "his number is 98765 43210",
      "call +919876543210",
      "from bad.guy, again",
    ]) {
      // A saved number is matched with its country code.
      expect(mustNotSend(text, text.includes("98765 43210") ? { ...suspect, phone: "98765 43210" } : suspect), text).not.toBeNull();
    }
  });

  it("lets ordinary words, dates and numbers through", () => {
    for (const text of [
      form.description,
      "Responsibilities and representations, from July 2026 that week",
      "Phone 020 7946 0958, 12 Test Street",
      "550e8400-e29b-41d4-a716-446655440000",
      "Vermagic, Rahul",
    ]) {
      expect(mustNotSend(text, suspect), text).toBeNull();
    }
  });

  it("stops the notice in every free text field", () => {
    const pin = "7K4Q-9M2X-ZP3D-8HJK";
    for (const field of ["description", "contact", "name", "signature"] as const) {
      expect(checkNotice({ ...form, [field]: pin }, "us", "X", suspect)[field]).toBeTruthy();
    }
    expect(checkNotice({ ...form, description: "by Rahul Verma" }, "us", "X", suspect).description).toBeTruthy();
  });
});

it("says what is missing", () => {
  expect(checkNotice(form, "dmca", "X", suspect)).toEqual({});
  expect(Object.keys(checkNotice(EMPTY_NOTICE, "us", "", null)).sort()).toEqual(["email", "links", "name", "platform", "role", "signature"]);
  expect(checkNotice({ ...form, description: "" }, "dmca", "X", null).description).toBeTruthy();
  expect(checkNotice({ ...form, description: "" }, "us", "X", null)).toEqual({});
  expect(checkNotice({ ...form, links: "x.com/a" }, "us", "X", null).links).toContain("x.com/a");
  expect(checkNotice({ ...form, links: "javascript:alert(1)" }, "us", "X", null).links).toBeTruthy();
});

it("the file has a subject and Windows line ends", () => {
  const file = noticeFile(buildNotice(form, "us", "X", on));
  expect(file).toMatch(/^Subject: Request to remove/);
  expect(file.replace(/\r\n/g, "")).not.toMatch(/[\r\n]/);
});

describe("platforms", () => {
  it("knows them by name or link, and never guesses", () => {
    expect(findPlatform(" Twitter ")?.id).toBe("x");
    expect(findPlatform("X (Twitter)")?.id).toBe("x");
    expect(findPlatform("an app", ["https://www.instagram.com/p/1"])?.id).toBe("instagram");
    expect(findPlatform("site", ["https://netflix.com/", "https://notx.com/"])).toBeNull();
  });

  it("puts the saved ones first, once each, and keeps unknown ones", () => {
    const saved = savedPlatforms([
      { platform_name: "Some Forum", profile_or_post_urls: ["https://forum.example/1"] },
      { platform_name: "insta", profile_or_post_urls: ["https://instagram.com/p/1"] },
      { platform_name: "Instagram", profile_or_post_urls: ["https://instagram.com/p/2"] },
    ]);
    expect(saved.map((s) => [s.name, s.urls.length])).toEqual([["Some Forum", 1], ["Instagram", 2]]);
    const rows = checklist(saved);
    expect(rows.slice(0, 3).map((r) => [r.name, r.mentioned])).toEqual([["Some Forum", true], ["Instagram", true], ["X (Twitter)", false]]);
    expect(rows).toHaveLength(PLATFORMS.length + 1);
  });

  it("has a checked date and only secure links", () => {
    for (const p of PLATFORMS) {
      expect(p.checked).toMatch(/^2026-\d\d-\d\d$/);
      for (const r of p.routes) expect(r.href).toMatch(/^https:\/\//);
    }
    expect(PLATFORMS.filter((p) => p.routes.length === 0).map((p) => p.id)).toEqual(["whatsapp"]);
  });
});
