import { describe, expect, it } from "vitest";
import spec from "../../../docs/openapi.json";
import type { Complaint } from "./api";
import {
  CATEGORIES,
  charCount,
  check,
  MAX_ITEMS,
  MAX_LINE,
  MAX_NARRATIVE,
  MAX_NOTE,
  newPlatform,
  sameContent,
  splitNarrative,
  toForm,
  toLocalInput,
  type ComplaintForm,
} from "./complaint";
import { isFinal } from "./caseInfo";

const NOW = Date.parse("2026-12-25T12:00:00Z");

const full: Complaint = {
  category: "sextortion",
  sub_category: "threats over chat",
  incident_at: "2026-12-20T16:00:00.000Z",
  delay_reason: "I was scared",
  location: { state: "Karnataka", district: "Mysuru", police_station: null },
  platforms: [
    { platform_name: "Instagram", profile_or_post_urls: ["https://www.instagram.com/a/", "http://b.example/x?y"] },
    { platform_name: "WhatsApp", profile_or_post_urls: [] },
  ],
  narrative: "वह मुझे धमका रहा है! 😟\n\nLine two",
  suspect: { name: null, handles: ["@a", "@b"], phone: null, email: null, notes: "two\nlines" },
  anonymous: false,
};

const form = (next: Partial<ComplaintForm> = {}): ComplaintForm => ({
  ...toForm(null),
  category: "harassment",
  incidentAt: "2026-12-20T21:30",
  narrative: "x",
  anonymous: true,
  ...next,
});
const errorsOf = (next: Partial<ComplaintForm>) => Object.keys(check(form(next), NOW).errors ?? {});

describe("the form", () => {
  it("round-trips a saved complaint unchanged", () => {
    expect(check(toForm(full), NOW)).toEqual({ complaint: full, errors: null });
    expect(sameContent(toForm(full), toForm(full))).toBe(true);
  });

  it("drops blanks and empty rows, and needs only what the API needs", () => {
    const { complaint } = check(form({ platforms: [newPlatform(), newPlatform(" ", [" ", ""])], suspectName: "  " }), NOW);
    expect(complaint).toMatchObject({ location: null, platforms: [], suspect: null, sub_category: null });
  });

  it("asks for everything required on an empty form", () => {
    expect(Object.keys(check(toForm(null), NOW).errors ?? {}).sort()).toEqual(
      ["category", "district", "incidentAt", "narrative", "state"].sort(),
    );
  });

  it("wants state and district together, unless anonymous with neither", () => {
    expect(errorsOf({})).toEqual([]);
    expect(errorsOf({ state: "Kerala" })).toEqual(["district"]);
    expect(errorsOf({ policeStation: "Central" })).toEqual(["state", "district"]);
    expect(errorsOf({ anonymous: false })).toEqual(["state", "district"]);
  });

  it("counts the narrative in characters, like the API", () => {
    expect(charCount(" 😟a \n")).toBe(2);
    expect(errorsOf({ narrative: "😟".repeat(1500) })).toEqual([]);
    expect(errorsOf({ narrative: "अ".repeat(1501) })).toEqual(["narrative"]);
  });

  it("refuses links that aren't web addresses, next to the right row", () => {
    for (const bad of ["javascript:alert(1)", "instagram.com/x", "https://", "https:///x", "https://a.example/ b"]) {
      const p = newPlatform("Instagram", ["https://ok.example", bad]);
      expect(errorsOf({ platforms: [p] }), bad).toEqual([`url-${p.urls[1].id}`]);
    }
    const nameless = newPlatform("", ["https://ok.example"]);
    expect(errorsOf({ platforms: [nameless] })).toEqual([`platform-${nameless.id}`]);
  });

  it("refuses dates in the future or long ago", () => {
    expect(errorsOf({ incidentAt: "2026-12-28T00:00" })).toEqual(["incidentAt"]);
    expect(errorsOf({ incidentAt: "1980-01-01T00:00" })).toEqual(["incidentAt"]);
    expect(errorsOf({ incidentAt: "" })).toEqual(["incidentAt"]);
  });

  it("limits usernames", () => {
    expect(errorsOf({ suspectHandles: Array(11).fill("@x").join(",") })).toEqual(["suspectHandles"]);
  });

  it("notices edits, but not extra spaces or empty rows", () => {
    const saved = toForm(full);
    expect(sameContent(saved, { ...saved, narrative: `${saved.narrative} ` })).toBe(true);
    expect(sameContent(saved, { ...saved, platforms: [...saved.platforms, newPlatform()] })).toBe(true);
    expect(sameContent(saved, { ...saved, narrative: "other" })).toBe(false);
  });

  it("keeps the time through the date field", () => {
    expect(new Date(toLocalInput("2026-12-20T16:00:00Z")).toISOString()).toBe("2026-12-20T16:00:00.000Z");
    expect(toLocalInput("nonsense")).toBe("");
  });
});

describe("the dossier", () => {
  it("splits own words from added facts by characters", () => {
    expect(splitNarrative("😟 own. Added", 6)).toEqual({ own: "😟 own.", added: " Added" });
  });
});

it("locks the form only for final cases", () => {
  expect(["submitted", "pending_review", "approved", "rejected", "withdrawn", "expired"].filter(isFinal)).toEqual([
    "rejected",
    "withdrawn",
    "expired",
  ]);
});

it("matches docs/openapi.json", () => {
  const s = spec.components.schemas;
  expect(CATEGORIES.map((c) => c.value)).toEqual(s.ComplaintCategory.enum);
  expect(Object.keys(full).sort()).toEqual(Object.keys(s.Complaint.properties).sort());
  expect(Object.keys(full.suspect!).sort()).toEqual(Object.keys(s.Suspect.properties).sort());
  expect(Object.keys(full.location!).sort()).toEqual(Object.keys(s.Location.properties).sort());
  expect(Object.keys(full.platforms[0]).sort()).toEqual(Object.keys(s.Platform.properties).sort());
  expect([s.Complaint.properties.narrative.maxLength, s.Complaint.properties.delay_reason.maxLength]).toEqual([
    MAX_NARRATIVE,
    MAX_NOTE,
  ]);
  expect([s.Complaint.properties.sub_category.maxLength, s.Complaint.properties.platforms.maxItems]).toEqual([
    MAX_LINE,
    MAX_ITEMS,
  ]);
});
