import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";
import type { NcrpDossier } from "../lib/api";
import { DossierDocument } from "./DossierPrint";

const dossier: NcrpDossier = {
  schema: "s",
  format: "ncrp-in",
  generated_at: "2026-12-26T06:00:00Z",
  case: {
    case_id: "id",
    case_number: "UNS-7K4Q-9M2X-ZP3D",
    status: "approved",
    created_at: "2026-12-25T06:00:00Z",
    status_changed_at: "2026-12-25T07:00:00Z",
  },
  evidence_hashes: [{ algorithm: "PDQ", pdq: "ab".repeat(32), file_sha256: null, recorded_at: "2026-12-25T06:00:00Z" }],
  attestation: {
    version: "2026-12-v1",
    is_depicted_or_authorized: true,
    is_over_18_when_taken: null,
    content_is_intimate: true,
    shared_without_consent: true,
    active_threat: null,
    good_faith: true,
    attested_at: "2026-12-25T06:00:00Z",
  },
  complaint: {
    category: "sextortion",
    sub_category: "sub category text",
    incident_at: "2026-12-20T20:00:00Z",
    delay_reason: "delay text",
    location: { state: "Kerala", district: "Kollam", police_station: "East station" },
    platforms: [{ platform_name: "Examplegram", profile_or_post_urls: ["https://example.com/p/1"] }],
    narrative: 'They said "pay" <b>now</b>',
    suspect: { name: "Some Name", handles: ["@one", "@two"], phone: "555 0100", email: "x@example.com", notes: "notes text" },
    anonymous: false,
  },
  complaint_created_at: "2026-12-25T06:00:00Z",
  complaint_updated_at: "2026-12-25T06:30:00Z",
  ncrp_safe_narrative: "They said pay b now b. Added facts.",
  ncrp: {
    incident_date: "21/12/2026",
    incident_time: "01:30",
    narrative_check: {
      characters: 35,
      min_characters: 200,
      max_characters: 1500,
      meets_minimum: false,
      own_characters: 22,
      case_facts_added: true,
      shortened: false,
    },
  },
};

it("prints everything saved in the case, with times in Indian time", () => {
  const html = renderToStaticMarkup(createElement(DossierDocument, { dossier }));
  for (const text of [
    "UNS-7K4Q-9M2X-ZP3D",
    "21/12/2026, 01:30 IST",
    "sub category text",
    "delay text",
    "Kollam, Kerala",
    "East station",
    "Examplegram",
    "https://example.com/p/1",
    "They said &quot;pay&quot; &lt;b&gt;now&lt;/b&gt;",
    "They said pay b now b. Added facts.",
    "Some Name",
    "@one, @two",
    "555 0100",
    "x@example.com",
    "notes text",
    "ab".repeat(32),
    "Not sure",
  ]) {
    expect(html).toContain(text);
  }
  // 06:00 UTC
  expect(html).toMatch(/26 December 2026.{1,5}11:30/);
});

it("leaves out what wasn't given", () => {
  const complaint = { ...dossier.complaint, suspect: null, location: null, delay_reason: null, platforms: [] };
  const html = renderToStaticMarkup(
    createElement(DossierDocument, { dossier: { ...dossier, complaint, ncrp_safe_narrative: complaint.narrative } }),
  );
  for (const heading of ["Suspect", "Police station", "Where it happened online", "Reason for the delay", "for the portal form"]) {
    expect(html).not.toContain(heading);
  }
});
