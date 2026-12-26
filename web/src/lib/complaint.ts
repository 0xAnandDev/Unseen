/**
 * The incident details form: what is typed, as strings, and how it becomes the
 * API's `Complaint`. The checks mirror `Complaint::checked` in the API, so that a
 * mistake is shown next to its field; the API still checks everything again.
 */
import type { Complaint, ComplaintCategory } from "./api";

export const MAX_NARRATIVE = 1500;
/** Below this, the filing dossier adds case facts to the narrative. */
export const MIN_PORTAL_NARRATIVE = 200;
export const MAX_NOTE = 500;
export const MAX_LINE = 200;
export const MAX_URL = 2048;
export const MAX_ITEMS = 10;

export const CATEGORIES: { value: ComplaintCategory; label: string }[] = [
  { value: "ncii_intimate_image", label: "Intimate images shared, or about to be, without consent" },
  { value: "sextortion", label: "Sextortion: threats to share images unless I pay or do something" },
  { value: "impersonation", label: "Impersonation or a fake profile" },
  { value: "harassment", label: "Stalking, bullying or other online harassment" },
];

export const categoryLabel = (value: string) => CATEGORIES.find((c) => c.value === value)?.label ?? value;

export interface UrlRow {
  id: number;
  value: string;
}

export interface PlatformRow {
  id: number;
  name: string;
  urls: UrlRow[];
}

export interface ComplaintForm {
  category: ComplaintCategory | "";
  subCategory: string;
  /** As in <input type="datetime-local">, in this device's time zone. */
  incidentAt: string;
  delayReason: string;
  anonymous: boolean;
  state: string;
  district: string;
  policeStation: string;
  platforms: PlatformRow[];
  narrative: string;
  suspectName: string;
  /** Separated by commas or new lines. */
  suspectHandles: string;
  suspectPhone: string;
  suspectEmail: string;
  suspectNotes: string;
}

/** By field name; rows use `platform-<id>` and `url-<id>`. */
export type FormErrors = Record<string, string>;

let lastId = 0;
export const newUrl = (value = ""): UrlRow => ({ id: ++lastId, value });
export const newPlatform = (name = "", urls: string[] = [""]): PlatformRow => ({
  id: ++lastId,
  name,
  urls: urls.map(newUrl),
});

/** Length without the spaces around it, in characters like the API counts (an emoji is 1, not 2). */
export const charCount = (s: string) => Array.from(s.trim()).length;

/** ISO time to the value of a datetime-local input. */
export function toLocalInput(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n: number, width = 2) => String(n).padStart(width, "0");
  return `${pad(d.getFullYear(), 4)}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function toForm(c: Complaint | null): ComplaintForm {
  return {
    category: c?.category ?? "",
    subCategory: c?.sub_category ?? "",
    incidentAt: c ? toLocalInput(c.incident_at) : "",
    delayReason: c?.delay_reason ?? "",
    anonymous: c?.anonymous ?? false,
    state: c?.location?.state ?? "",
    district: c?.location?.district ?? "",
    policeStation: c?.location?.police_station ?? "",
    platforms: c?.platforms.length
      ? c.platforms.map((p) =>
          newPlatform(p.platform_name, p.profile_or_post_urls.length > 0 ? p.profile_or_post_urls : undefined),
        )
      : [newPlatform()],
    narrative: c?.narrative ?? "",
    suspectName: c?.suspect?.name ?? "",
    suspectHandles: c?.suspect?.handles.join(", ") ?? "",
    suspectPhone: c?.suspect?.phone ?? "",
    suspectEmail: c?.suspect?.email ?? "",
    suspectNotes: c?.suspect?.notes ?? "",
  };
}

const line = (s: string) => s.replace(/\s+/g, " ").trim();
const orNull = (s: string) => (s === "" ? null : s);
const handles = (s: string) => s.split(/[,\n]/).map(line).filter(Boolean);
const isBlank = (p: PlatformRow) => !p.name.trim() && p.urls.every((u) => !u.value.trim());

/** The form as the API wants it, tidied but not checked: a missing category or date is "". */
function build(f: ComplaintForm) {
  const at = new Date(f.incidentAt);
  const place = { state: line(f.state), district: line(f.district), police_station: orNull(line(f.policeStation)) };
  const suspect = {
    name: orNull(line(f.suspectName)),
    handles: handles(f.suspectHandles),
    phone: orNull(line(f.suspectPhone)),
    email: orNull(line(f.suspectEmail)),
    notes: orNull(f.suspectNotes.trim()),
  };
  return {
    category: f.category,
    sub_category: orNull(line(f.subCategory)),
    incident_at: Number.isNaN(at.getTime()) ? "" : at.toISOString(),
    delay_reason: orNull(f.delayReason.trim()),
    location: place.state || place.district || place.police_station ? place : null,
    platforms: f.platforms
      .filter((p) => !isBlank(p))
      .map((p) => ({
        platform_name: line(p.name),
        profile_or_post_urls: p.urls.map((u) => u.value.trim()).filter(Boolean),
      })),
    narrative: f.narrative.trim(),
    suspect: suspect.name || suspect.handles.length || suspect.phone || suspect.email || suspect.notes ? suspect : null,
    anonymous: f.anonymous,
  };
}

/** Would saving `a` and `b` store the same thing? */
export const sameContent = (a: ComplaintForm, b: ComplaintForm) =>
  JSON.stringify(build(a)) === JSON.stringify(build(b));

/** The complaint to send, or what to correct first. */
export function check(
  f: ComplaintForm,
  now = Date.now(),
): { complaint: Complaint; errors: null } | { complaint: null; errors: FormErrors } {
  const c = build(f);
  const errors: FormErrors = {};
  const limit = (field: string, value: string | null, max: number) => {
    const n = charCount(value ?? "");
    if (n > max) errors[field] = `That's ${n} characters. The most is ${max}.`;
  };

  limit("subCategory", c.sub_category, MAX_LINE);
  limit("delayReason", c.delay_reason, MAX_NOTE);
  limit("narrative", c.narrative, MAX_NARRATIVE);
  limit("state", c.location?.state ?? null, MAX_LINE);
  limit("district", c.location?.district ?? null, MAX_LINE);
  limit("policeStation", c.location?.police_station ?? null, MAX_LINE);
  limit("suspectName", c.suspect?.name ?? null, MAX_LINE);
  limit("suspectPhone", c.suspect?.phone ?? null, MAX_LINE);
  limit("suspectEmail", c.suspect?.email ?? null, MAX_LINE);
  limit("suspectNotes", c.suspect?.notes ?? null, MAX_NOTE);

  if (!c.category) errors.category = "Choose what kind of incident it is.";
  if (!c.narrative) errors.narrative = "Write what happened, even if it's only a sentence for now.";

  if (!c.incident_at) {
    errors.incidentAt = "Enter a date and a time. Your best guess is fine.";
  } else if (Date.parse(c.incident_at) > now + 24 * 60 * 60 * 1000) {
    errors.incidentAt = "That date is in the future.";
  } else if (Date.parse(c.incident_at) < Date.UTC(1990, 0, 1)) {
    errors.incidentAt = "That's too long ago. Check the year.";
  }

  // The portal and the API want state and district together, or neither.
  if (c.location || !c.anonymous) {
    const why = c.anonymous ? "Add this too, or leave the whole location empty." : "Needed unless you report anonymously.";
    if (!c.location?.state) errors.state = why;
    if (!c.location?.district) errors.district = why;
  }

  if (c.platforms.length > MAX_ITEMS) errors.platforms = `Up to ${MAX_ITEMS} platforms fit in one case.`;
  for (const p of f.platforms) {
    if (isBlank(p)) continue;
    if (!p.name.trim()) errors[`platform-${p.id}`] = "Name the platform these links belong to.";
    else limit(`platform-${p.id}`, p.name, MAX_LINE);
    for (const u of p.urls) {
      const url = u.value.trim();
      if (!url) continue;
      if (!/^https?:\/\/[^/?#\s]\S*$/i.test(url)) {
        errors[`url-${u.id}`] = "Use a full web address without spaces, starting with https:// or http://";
      } else {
        limit(`url-${u.id}`, url, MAX_URL);
      }
    }
  }

  const names = c.suspect?.handles ?? [];
  if (names.length > MAX_ITEMS) errors.suspectHandles = `Up to ${MAX_ITEMS} usernames.`;
  else if (names.some((h) => charCount(h) > MAX_LINE)) errors.suspectHandles = `Each username can have ${MAX_LINE} characters.`;

  if (Object.keys(errors).length > 0) return { complaint: null, errors };
  return { complaint: c as Complaint, errors: null };
}

/** The dossier's narrative in two parts: the person's own text, then the case facts added after it. */
export function splitNarrative(text: string, ownCharacters: number): { own: string; added: string } {
  const chars = Array.from(text);
  return { own: chars.slice(0, ownCharacters).join(""), added: chars.slice(ownCharacters).join("") };
}
