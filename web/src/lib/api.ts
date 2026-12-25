/**
 * Calls to the Rust API. Only the 64-character hash is ever sent.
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
  readonly status: number;
  constructor(message: string, status: number) {
    super(message);
    this.status = status;
  }
}

async function call<T>(path: string, init: RequestInit): Promise<T> {
  let res: Response;
  try {
    res = await fetch(BASE + path, init);
  } catch {
    throw new ApiError(
      "Can't reach the API. Is it running? (run: cargo run -p unseen-api)",
      0,
    );
  }
  if (res.status === 204) return undefined as T;

  const body: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    if (res.status === 429) {
      throw new ApiError("Too many requests. Wait a few seconds and try again.", 429);
    }
    if (res.status >= 500 && body === null) {
      // The Vite proxy answers 500 with no JSON when the API is down.
      throw new ApiError("Can't reach the API. Is it running? (run: cargo run -p unseen-api)", res.status);
    }
    const message =
      body && typeof body === "object" && "error" in body && typeof body.error === "string"
        ? body.error
        : `Request failed (HTTP ${res.status})`;
    throw new ApiError(message, res.status);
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
