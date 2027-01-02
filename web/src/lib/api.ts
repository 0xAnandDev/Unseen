/**
 * Calls to the Rust API. Photos are never sent: only 64-character hashes, the
 * answers on the intake form, the case number and PIN (or key) of a case, and the
 * incident details a person chooses to save with their case. Reviewers send their ID,
 * the reviewer key and their decisions.
 *
 * In development, Vite forwards /api and /health to http://localhost:8080
 * (see vite.config.ts), so the browser thinks it is talking to its own
 * server and CORS never comes up. For a deployed site, set VITE_API_URL
 * to the API's address (and the API must allow that site in its CORS setup).
 */

export const BASE = (import.meta.env.VITE_API_URL ?? "").replace(/\/+$/, "");

export interface Submitted {
  case_id: string;
  /** Shown once. Needed to withdraw the case later. */
  secret_key: string;
  created_at: string;
}

export interface SearchResult {
  matched: boolean;
  max_distance: number;
  matches: { case_id: string; distance: number }[];
}

/** An error with a message that is fine to show to the user. */
export class ApiError extends Error {
  /** HTTP status, or 0 when no answer arrived. */
  readonly status: number;
  /** The API's fixed error word, e.g. "case_locked". "unreachable" when the API didn't answer. */
  readonly code: string | null;
  /** Seconds from the Retry-After header, when there is one. */
  readonly retryAfter: number | null;
  constructor(message: string, status: number, code: string | null = null, retryAfter: number | null = null) {
    super(message);
    this.status = status;
    this.code = code;
    this.retryAfter = retryAfter;
  }
}

/** Retry-After as whole seconds. The API always sends a number, never a date. */
function retryAfterSeconds(res: Response): number | null {
  const value = res.headers.get("retry-after");
  return value !== null && /^\d+$/.test(value.trim()) ? Number(value) : null;
}

async function call<T>(path: string, init: RequestInit): Promise<T> {
  let res: Response;
  try {
    res = await fetch(BASE + path, init);
  } catch {
    throw new ApiError(
      "Can't reach the API. Is it running? (run: cargo run -p unseen-api)",
      0,
      "unreachable",
    );
  }
  if (res.status === 204) return undefined as T;

  const body: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    const code =
      body && typeof body === "object" && "code" in body && typeof body.code === "string" ? body.code : null;
    const retryAfter = retryAfterSeconds(res);
    if (res.status === 429 && code !== "case_locked") {
      const wait = retryAfter === null ? "a few seconds" : retryAfter === 1 ? "1 second" : `${retryAfter} seconds`;
      throw new ApiError(`Too many requests. Wait ${wait} and try again.`, 429, code, retryAfter);
    }
    if (res.status >= 500 && body === null) {
      // The Vite proxy answers 500 with no JSON when the API is down.
      throw new ApiError("Can't reach the API. Is it running? (run: cargo run -p unseen-api)", res.status, "unreachable");
    }
    const message =
      body && typeof body === "object" && "error" in body && typeof body.error === "string"
        ? body.error
        : `Request failed (HTTP ${res.status})`;
    throw new ApiError(message, res.status, code, retryAfter);
  }
  return body as T;
}

const json = (data: unknown): RequestInit => ({
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify(data),
});

/** POST /api/hashes: save a fingerprint and open a case. */
export const submitHash = (hash: string) => call<Submitted>("/api/hashes", json({ hash }));

/** POST /api/hashes/search: has anyone saved a fingerprint close to this one? */
export const searchHash = (hash: string, maxDistance: number) =>
  call<SearchResult>("/api/hashes/search", json({ hash, max_distance: maxDistance }));

/** DELETE /api/hashes/{case_id}: withdraw a case with its secret key. */
export const withdrawCase = (caseId: string, secretKey: string) =>
  call<void>(`/api/hashes/${encodeURIComponent(caseId.trim())}`, {
    method: "DELETE",
    headers: { "x-secret-key": secretKey.trim() },
  });

/** GET /health: true if the API and its database answer. */
export async function checkHealth(): Promise<boolean> {
  try {
    const res = await fetch(BASE + "/health", { cache: "no-store" });
    return res.ok;
  } catch {
    return false;
  }
}

export type DeliveryStage = "queued" | "delivered" | "retrying" | "failed";

export interface DeliveryEntry {
  event: "hash.added" | "hash.removed";
  stage: DeliveryStage;
  attempt: number;
  detail?: string;
  retry_in_ms?: number;
  at: string;
}

/** GET /api/hashes/{case_id}/deliveries: what happened to this case's webhooks so far. */
export const getDeliveries = (caseId: string) =>
  call<{ case_id: string; deliveries: DeliveryEntry[] }>(`/api/hashes/${encodeURIComponent(caseId)}/deliveries`, {
    cache: "no-store",
  }).then((r) => r.deliveries);

export interface UploadCheck {
  blocked: boolean;
  case_id: string | null;
  distance: number | null;
  max_distance: number;
}

/** POST /api/demo/upload-check: would the mock platform block uploads with these fingerprints? One answer per hash, in order. */
export const checkUploads = (hashes: string[]) =>
  call<{ results: UploadCheck[] }>("/api/demo/upload-check", json({ hashes })).then((r) => r.results);

// ---------- Intake cases ----------

export type CaseStatus = "submitted" | "pending_review" | "approved" | "rejected" | "withdrawn" | "expired";

/** The attestation wording shown on /intake. Change it together with ATTESTATION_VERSIONS in the API. */
export const ATTESTATION_VERSION = "2027-01-v1";
/** Most fingerprints the API takes in one case. */
export const MAX_HASHES_PER_CASE = 10;

export interface Attestation {
  version: string;
  is_depicted_or_authorized: boolean;
  /** Always true from this site. null = not sure, only in old cases (2026-12-v1). */
  is_over_18_when_taken: boolean | null;
  content_is_intimate: boolean;
  /** false = threatened, not (yet) shared. */
  shared_without_consent: boolean;
  /** Someone was making threats when the case was opened. null = not asked (2026-12-v1). */
  active_threat: boolean | null;
  good_faith: boolean;
}

export interface NewCase {
  attestation: Attestation;
  hashes: string[];
}

export interface CreatedCase {
  case_id: string;
  case_number: string;
  /** Shown once. With the case number, it signs in to the case. */
  recovery_pin: string;
  status: CaseStatus;
  created_at: string;
}

export interface CaseView {
  case_id: string;
  case_number: string;
  status: CaseStatus;
  status_changed_at: string;
  created_at: string;
}

export type PartnerDeliveryState = "queued" | "sent" | "acknowledged" | "matched" | "removed" | "failed";

export interface PartnerCaseStatus {
  partner_name: string;
  state: PartnerDeliveryState;
  updated_at: string;
}

export interface CaseStatusView extends CaseView {
  partners: PartnerCaseStatus[];
}

/** Why a reviewer rejected a case. The person sees its wording, never the reviewer's own note. */
export type RejectionCode = "possible_minor" | "not_authorized" | "not_intimate" | "unclear" | "misuse" | "other";

export interface CaseDetails extends CaseView {
  /** null = not rejected, or rejected before there were codes. */
  rejection_code: RejectionCode | null;
  /** 0 = deleted, 30 days after the case was withdrawn or rejected. */
  hash_count: number;
  attestation_version: string | null;
  attested_at: string | null;
  /** null = never changed. */
  pin_rotated_at: string | null;
  /** When saved incident details or the tracker were last deleted. null = never. */
  details_deleted_at: string | null;
  session_expires_at: string;
}

export interface CaseSessionToken {
  access_token: string;
  token_type: "Bearer";
  /** Seconds until it expires (900). */
  expires_in: number;
}

export interface RotatedPin extends CaseSessionToken {
  /** Shown once. The old PIN no longer works. */
  recovery_pin: string;
  pin_rotated_at: string;
}

const bearer = (token: string, method: "GET" | "POST" | "DELETE"): RequestInit => ({
  method,
  headers: { authorization: `Bearer ${token}` },
  cache: "no-store",
});

/** POST /api/cases: open an intake case with 1 to 10 fingerprints. */
export const openCase = (newCase: NewCase) => call<CreatedCase>("/api/cases", json(newCase));

/** POST /api/auth/case-session: trade a case number and recovery PIN for a 15-minute token. */
export const startCaseSession = (caseNumber: string, recoveryPin: string) =>
  call<CaseSessionToken>("/api/auth/case-session", json({ case_number: caseNumber, recovery_pin: recoveryPin }));

/** GET /api/cases/me: the signed-in case. */
export const getMyCase = (token: string) => call<CaseDetails>("/api/cases/me", bearer(token, "GET"));

/** GET /api/cases/me/status: the case's status plus truthful per-partner delivery/outcome states. */
export const getMyCaseStatus = (token: string) => call<CaseStatusView>("/api/cases/me/status", bearer(token, "GET"));

/** POST /api/cases/me/submit: submitted -> pending_review. */
export const submitMyCase = (token: string) => call<CaseView>("/api/cases/me/submit", bearer(token, "POST"));

/** POST /api/cases/me/withdraw: from any status that isn't final. */
export const withdrawMyCase = (token: string) => call<CaseView>("/api/cases/me/withdraw", bearer(token, "POST"));

/** POST /api/cases/me/pin: a new PIN and a new token. The old PIN and token stop working. */
export const rotateMyPin = (token: string) => call<RotatedPin>("/api/cases/me/pin", bearer(token, "POST"));

// ---------- Complaint and filing dossier ----------

export type ComplaintCategory = "ncii_intimate_image" | "sextortion" | "impersonation" | "harassment";

export interface ComplaintLocation {
  state: string;
  district: string;
  police_station: string | null;
}

export interface ComplaintPlatform {
  platform_name: string;
  /** http(s) addresses only. May be empty. */
  profile_or_post_urls: string[];
}

export interface ComplaintSuspect {
  name: string | null;
  handles: string[];
  phone: string | null;
  email: string | null;
  notes: string | null;
}

/** The API refuses fields it doesn't know, so send exactly these. */
export interface Complaint {
  category: ComplaintCategory;
  sub_category: string | null;
  incident_at: string;
  delay_reason: string | null;
  /** Required unless `anonymous`. */
  location: ComplaintLocation | null;
  platforms: ComplaintPlatform[];
  narrative: string;
  suspect: ComplaintSuspect | null;
  anonymous: boolean;
}

export interface SavedComplaint {
  complaint: Complaint;
  created_at: string;
  updated_at: string;
}

export interface ComplaintReceipt {
  case_id: string;
  created_at: string;
  updated_at: string;
}

export interface NarrativeCheck {
  characters: number;
  min_characters: number;
  max_characters: number;
  meets_minimum: boolean;
  /** How much of the narrative is the person's own text. It comes first. */
  own_characters: number;
  /** Sentences with facts saved in the case were added after it. */
  case_facts_added: boolean;
  /** The end was cut to fit the maximum. */
  shortened: boolean;
}

/** GET /api/cases/me/dossier with format=ncrp-in. */
export interface NcrpDossier {
  schema: string;
  format: string;
  generated_at: string;
  case: {
    case_id: string;
    case_number: string;
    status: CaseStatus;
    created_at: string;
    status_changed_at: string;
  };
  /** file_sha256 is always null for now: only the PDQ hash is ever sent. */
  evidence_hashes: { algorithm: string; pdq: string; file_sha256: string | null; recorded_at: string }[];
  attestation: Attestation & { attested_at: string };
  complaint: Complaint;
  complaint_created_at: string;
  complaint_updated_at: string;
  ncrp_safe_narrative: string;
  ncrp: {
    /** DD/MM/YYYY, Indian time. */
    incident_date: string;
    /** 24-hour HH:MM, Indian time. */
    incident_time: string;
    narrative_check: NarrativeCheck;
  };
}

/** PUT /api/cases/me/complaint: save the complaint, replacing any earlier one. 409 once the case is final. */
export const saveMyComplaint = (token: string, complaint: Complaint) =>
  call<ComplaintReceipt>("/api/cases/me/complaint", {
    method: "PUT",
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    cache: "no-store",
    body: JSON.stringify(complaint),
  });

/** GET /api/cases/me/complaint: the saved complaint, or null if there is none yet. */
export const getMyComplaint = (token: string): Promise<SavedComplaint | null> =>
  call<SavedComplaint>("/api/cases/me/complaint", bearer(token, "GET")).catch((e: unknown) => {
    if (e instanceof ApiError && e.status === 404 && e.code === "not_found") return null;
    throw e;
  });

// ---------- Takedown tracker ----------

export type ReportLaw = "in" | "us" | "gb" | "eu" | "au" | "dmca" | "other";
export type ReportOutcome = "waiting" | "removed" | "refused" | "no_reply";

/** A notice the person sent to a platform themselves. */
export interface TakedownReport {
  platform: string;
  law: ReportLaw;
  sent_at: string;
  reference_number: string | null;
  outcome: ReportOutcome;
  /** Only for `au`: when eSafety sent its removal notice. */
  esafety_notice_at: string | null;
}

export interface SavedReports {
  reports: TakedownReport[];
  /** null = never saved. */
  updated_at: string | null;
}

/** GET /api/cases/me/reports: an empty list if nothing was saved. */
export const getMyReports = (token: string) => call<SavedReports>("/api/cases/me/reports", bearer(token, "GET"));

/** PUT /api/cases/me/reports: replaces the whole list. Works whatever the case's status is. */
export const saveMyReports = (token: string, reports: TakedownReport[]) =>
  call<SavedReports>("/api/cases/me/reports", {
    method: "PUT",
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    cache: "no-store",
    body: JSON.stringify({ reports }),
  });

// ---------- Delete my details now ----------

export interface DeletedDetails {
  /** false = there was nothing saved. */
  deleted: boolean;
  /** null = never. */
  details_deleted_at: string | null;
}

/** DELETE /api/cases/me/details: the complaint and the takedown reports, for good. The case stays. */
export const deleteMyDetails = (token: string) =>
  call<DeletedDetails>("/api/cases/me/details", bearer(token, "DELETE"));

/** GET /api/cases/me/dossier: the case as one document, with the fields for cybercrime.gov.in. */
export const getMyDossier = (token: string) =>
  call<NcrpDossier>("/api/cases/me/dossier?format=ncrp-in", bearer(token, "GET"));

// ---------- Reviewer console ----------

export type ReviewerRole = "reviewer" | "senior_reviewer" | "auditor";

export interface ReviewerSessionToken extends CaseSessionToken {
  /** Immutable reviewer UUID. */
  reviewer_id: string;
  /** Lowercase username. */
  username: string;
  /** Assigned RBAC role. */
  role: ReviewerRole;
  /** Granted session scopes. */
  scopes: string[];
}

export type AttestationRecord = Attestation & { attested_at: string };

export type TriageBand = "possible_minor" | "active_threat" | "already_shared" | "other";
export type TriageReason = "under_18" | "age_not_sure" | "active_threat" | "waiting_over_48_hours" | "already_shared";
/** "triage" = by band, then longest waiting. "oldest" = longest waiting, whatever the band. */
export type QueueSort = "triage" | "oldest";

/** A case in the queue: no fingerprints and no complaint text. */
export interface QueuedCase {
  case_number: string;
  status: CaseStatus;
  created_at: string;
  /** For pending_review: when it was sent for review. */
  status_changed_at: string;
  hash_count: number;
  has_complaint: boolean;
  /** Worked out when the queue was loaded. null once the case is decided. */
  triage: { band: TriageBand; reasons: TriageReason[] } | null;
  attestation: AttestationRecord;
  first_approved_by_id: string | null;
  first_approved_by: string | null;
  first_approved_at: string | null;
  requires_second_approval: boolean;
  awaiting_second_approval: boolean;
}

export interface ReviewQueue {
  cases: QueuedCase[];
  next_cursor: string | null;
}

/** The complaint without place, delay reason and suspect, which the API leaves out for reviewers. */
export interface ComplaintSummary {
  category: ComplaintCategory;
  sub_category: string | null;
  incident_at: string;
  platforms: ComplaintPlatform[];
  narrative: string;
  anonymous: boolean;
  has_suspect_details: boolean;
  created_at: string;
  updated_at: string;
}

export interface ReviewCase {
  case_id: string;
  case_number: string;
  status: CaseStatus;
  created_at: string;
  status_changed_at: string;
  hashes: string[];
  attestation: AttestationRecord;
  complaint: ComplaintSummary | null;
  /** null while the case waits. */
  review: {
    reviewed_by: string;
    reviewed_by_id: string | null;
    reviewed_at: string;
    rejection_code: RejectionCode | null;
    reason: string | null;
  } | null;
  first_approved_by_id: string | null;
  first_approved_by: string | null;
  first_approved_at: string | null;
  requires_second_approval: boolean;
  awaiting_second_approval: boolean;
}

export type DecisionRequest =
  | { decision: "approve"; request_second_review?: boolean }
  | { decision: "reject"; rejection_code: RejectionCode; reason: string | null };

export interface DecisionReceipt {
  case_number: string;
  status: CaseStatus;
  reviewed_by: string;
  reviewed_at: string;
  awaiting_second_approval: boolean;
  first_approved_by: string | null;
  first_approved_at: string | null;
  webhooks_queued: number;
}

export interface AuditEventView {
  id: number;
  occurred_at: string;
  actor_type: string;
  actor_id: string | null;
  action: string;
  case_number: string | null;
  details: Record<string, unknown>;
}

export interface AuditPage {
  events: AuditEventView[];
  next_before_id: number | null;
}

export interface PartnerHealthView {
  id: string;
  slug: string;
  display_name: string;
  is_sandbox: boolean;
  enabled: boolean;
  protocol_version: string;
  supported_algorithms: string[];
  circuit_state: "closed" | "open" | "half_open";
  consecutive_failures: number;
  circuit_opened_at: string | null;
  last_success_at: string | null;
  last_failure_at: string | null;
  last_error: string | null;
  pending_count: number;
  dispatched_count: number;
  acknowledged_count: number;
  failed_count: number;
  dead_lettered_count: number;
  removed_outcomes: number;
  matched_outcomes: number;
}

/** POST /api/auth/reviewer-session: sign in with username, password and optional TOTP code. */
export const startReviewerSession = (username: string, password: string, totpCode?: string) => {
  const payload: { username: string; password: string; totp_code?: string } = { username, password };
  const cleanCode = totpCode?.trim();
  if (cleanCode) payload.totp_code = cleanCode;
  return call<ReviewerSessionToken>("/api/auth/reviewer-session", {
    ...json(payload),
    cache: "no-store",
  });
};

/** GET /api/review/cases: one page of cases waiting for review. A cursor only works with the sort it came from. */
export const getReviewQueue = (token: string, sort: QueueSort, cursor: string | null = null) =>
  call<ReviewQueue>(
    `/api/review/cases?status=pending_review&sort=${sort}${cursor === null ? "" : `&cursor=${encodeURIComponent(cursor)}`}`,
    bearer(token, "GET"),
  );

/** GET /api/review/cases/{case_number}. Every call is written to the audit log. */
export const getReviewCase = (token: string, caseNumber: string) =>
  call<ReviewCase>(`/api/review/cases/${encodeURIComponent(caseNumber)}`, bearer(token, "GET"));

/** POST /api/review/cases/{case_number}/decision. 409 if the case isn't waiting any more. */
export const decideCase = (token: string, caseNumber: string, decision: DecisionRequest) =>
  call<DecisionReceipt>(`/api/review/cases/${encodeURIComponent(caseNumber)}/decision`, {
    ...json(decision),
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    cache: "no-store",
  });

/** GET /api/review/audit: paginated read-only audit metadata (senior_reviewer and auditor). */
export const getReviewAudit = (token: string, opts: { limit?: number; beforeId?: number | null } = {}) => {
  const params = new URLSearchParams();
  params.set("limit", String(opts.limit ?? 50));
  if (opts.beforeId != null) params.set("before_id", String(opts.beforeId));
  return call<AuditPage>(`/api/review/audit?${params.toString()}`, bearer(token, "GET"));
};

/** GET /api/review/partners: read-only partner health and circuit-breaker view (senior_reviewer and auditor). */
export const getReviewPartners = (token: string) =>
  call<PartnerHealthView[]>("/api/review/partners", bearer(token, "GET"));
