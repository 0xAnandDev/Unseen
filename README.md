<div align="center">

<img src="web/public/favicon.svg" alt="Unseen eclipse mark" width="88" height="88">

# UNSEEN

**Stop intimate images from spreading, without ever uploading them.**<br>
Your photo never leaves your device. Only its fingerprint does.

[![Live app](https://img.shields.io/badge/Live_app-Open-141414?style=for-the-badge&logo=cloudflarepages&logoColor=white)](https://unseen-1bm.pages.dev)
[![Live API docs](https://img.shields.io/badge/API_docs-Browse-2563EB?style=for-the-badge&logo=readthedocs&logoColor=white)](https://unseen-1bm.pages.dev/docs)
[![OpenAPI 3.1 spec](https://img.shields.io/badge/OpenAPI_3.1-Spec-6BA539?style=for-the-badge&logo=openapiinitiative&logoColor=white)](https://unseen-production-ce50eac7.up.railway.app/api/openapi.json)

[![CI](https://img.shields.io/github/actions/workflow/status/0xAnandDev/Unseen/ci.yml?branch=main&label=CI&logo=githubactions&logoColor=white)](https://github.com/0xAnandDev/Unseen/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-Axum-CE422B?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![React](https://img.shields.io/badge/React-19-087EA4?logo=react&logoColor=white)](https://react.dev)
[![TypeScript](https://img.shields.io/badge/TypeScript-7-3178C6?logo=typescript&logoColor=white)](https://www.typescriptlang.org)
[![MIT licence](https://img.shields.io/badge/License-MIT-F59E0B)](LICENSE)

</div>

> [!IMPORTANT]
> Unseen is a portfolio demo. It is not connected to any real platform. Please use test images only.
> If you need help now: in India call **1930** or report at [cybercrime.gov.in](https://cybercrime.gov.in); anywhere, see [StopNCII.org](https://stopncii.org).

## What it is

Reporting a leaked intimate image usually means handing that image to one more stranger. Unseen removes that step.

1. **Fingerprint.** The browser turns the photo into a 256-bit perceptual hash (PDQ), on the device.
2. **File.** Only the hash is sent. The person gets a case number and a one-time recovery PIN. There is no account to create.
3. **Review.** A reviewer approves or rejects the case without ever seeing the image.
4. **Block.** Platforms receive the fingerprint by signed webhook and can refuse re-uploads, including resized and recompressed copies.

**Worth a look if you are reading the code:** a PDQ implementation in plain TypeScript checked bit for bit against Meta's reference, near-duplicate search in PostgreSQL, a transactional outbox feeding a Redis-backed webhook worker with retries and a dead-letter list, hand-built session, lockout and encryption layers with tests, and an API reference page generated from the live OpenAPI document.

**Try it in a minute:** open the [sandbox](https://unseen-1bm.pages.dev/sandbox), choose **See it work**, then **Use a sample photo**.

## Security architecture

```mermaid
flowchart LR
    subgraph device["Your device"]
        photo["Photo"] --> pdq["PDQ hashing<br/>in the browser"]
        form["Incident details<br/>(optional)"]
    end

    subgraph backend["Unseen backend"]
        api["Rust API<br/>(Axum)"]
        db[("PostgreSQL<br/>hashes, encrypted details,<br/>audit log, webhook outbox")]
        redis[("Redis<br/>job queue")]
        worker["Webhook worker"]
        api --> db
        db -->|"outbox, after commit<br/>sandbox: at once<br/>real case: once approved"| redis
        redis --> worker
    end

    reviewer["Reviewer<br/>(never sees the photo)"]
    platform["Platform<br/>(simulated)"]

    pdq -->|"256-bit hash only"| api
    form -->|"HTTPS, then AES-256-GCM<br/>before storage"| api
    reviewer <-->|"approve or reject"| api
    worker -->|"HMAC-signed webhook:<br/>hash and case ID,<br/>no personal details"| platform
```

| Promise | How it is kept |
|---|---|
| **Zero upload** | Photos, and still frames from videos (experimental), are hashed in the browser. No endpoint accepts an image or a video. |
| **No identity required** | No account, and the filer is never asked for their name, email or phone number. Real cases are opened with a case number and a PIN, stored only as an Argon2id hash. |
| **Personal details are optional and encrypted** | A person can choose to write down what happened. That text can contain personal details, so it is encrypted with AES-256-GCM before it reaches the database. |
| **Reviewers see only what a decision needs** | The fingerprints, the good-faith answers and, if incident details were saved, the category, time, platforms and written account. Location, reason for delay and suspect details are left out, and each time a reviewer opens a case it is logged. |
| **Platforms get no personal details** | Webhooks carry the fingerprint and a case ID, signed with HMAC-SHA256 and protected against replay. |
| **Tamper-evident history** | The audit log is append-only and hash-chained. IP addresses are stored there only as an HMAC. |

What Unseen stores, and for how long, is written in plain English on the [privacy page](https://unseen-1bm.pages.dev/privacy).

## Route map

| Route | Who it is for | What it does |
|---|---|---|
| [`/`](https://unseen-1bm.pages.dev/) | Everyone | What Unseen is and how it works |
| [`/intake`](https://unseen-1bm.pages.dev/intake) | People filing a case | Five steps on one page: age, country and threat questions with the terms (under 18 stops there, with links to the right help); fingerprint 1 to 10 images or video frames on the device (video is experimental); say what happened, or skip it; check and confirm everything; save the case number and PIN, then send the case for review |
| [`/case`](https://unseen-1bm.pages.dev/case) | People with a case | Check the status, submit or withdraw, add incident details and delete them again at any time, export a filing dossier (JSON or PDF), find the right report form on each platform, write a takedown notice that never leaves the browser, track the deadlines of notices already sent |
| [`/review`](https://unseen-1bm.pages.dev/review) | Reviewers | Sign in, work through the queue by priority or oldest first, approve or reject with a reason |
| [`/sandbox`](https://unseen-1bm.pages.dev/sandbox) | Developers | Developer and webhook pipeline demo. Test images only; cases expire after 24 hours |
| [`/docs`](https://unseen-1bm.pages.dev/docs) | Developers | Interactive API reference built from the live OpenAPI document |
| [`/privacy`](https://unseen-1bm.pages.dev/privacy) | Everyone | What is stored, what is not, and who can see it |

**Sandbox and real cases are separate.** Sandbox cases (`/api/hashes`) reach the demo platform at once, can be searched, and expire. Real cases (`/api/cases`) move through `submitted → pending_review → approved`, or end as `rejected`, `withdrawn` or `expired`. No platform hears about a real case until a reviewer approves it, so random public images can't be pushed into blocklists.

## Tech stack

| Layer | Tech |
|---|---|
| Frontend | React 19, TypeScript, Vite, React Router, Motion. PDQ hashing in plain TypeScript |
| API | Rust, Axum, SQLx, utoipa (OpenAPI 3.1) |
| Database | PostgreSQL 16, with Hamming-distance search using `bit_count()` |
| Queue and worker | PostgreSQL transactional outbox, Redis 7, Rust worker with exponential backoff and a dead-letter list |
| Security | Argon2id, AES-256-GCM, HS256 session tokens, HMAC-SHA256 webhooks, tiered rate limits |
| Mock platform | Rust and Axum service that verifies webhooks and keeps a blocklist |
| Infrastructure | Docker Compose, GitHub Actions, Railway (backend), Cloudflare Pages (website) |

### Project layout

| Folder | What it is |
|---|---|
| `api/` | The public API (`unseen-api`) |
| `worker/` | The webhook worker (`unseen-worker`) |
| `mock-platform/` | The pretend social network (`mock-platform`) |
| `common/` | Code all three share: hash helpers, job format, signing, the Redis queue (`unseen-common`) |
| `web/` | The website: React + TypeScript, hashes photos in the browser (see [web/README.md](web/README.md)) |

The four Rust folders are one Cargo **workspace**, so `cargo build` / `cargo test` in the repo root covers all of them. One `Dockerfile` builds all three Rust programs into a single image.

## Run locally

### Everything at once (Docker only)

Needs Docker Desktop. No Rust or Node install required.

```powershell
Copy-Item .env.example .env    # then set WEBHOOK_SECRET and the four 64-hex keys (how: see the file)
docker compose up --build      # first build takes a few minutes
```

Open http://localhost:5173. The API is on port 8080 and the mock platform on port 9000. Stop with Ctrl+C, or `docker compose down` (add `-v` to also wipe the database).

### Each program separately (for development)

Needs Docker, Rust (stable) and Node.js 22.

```powershell
Copy-Item .env.example .env    # then set WEBHOOK_SECRET and the four 64-hex keys (how: see the file)
docker compose up -d db redis  # starts PostgreSQL 16 (port 5433) and Redis 7 (port 6379)
```

Then start each program in its own terminal, from the repo root:

```powershell
cargo run -p mock-platform     # http://localhost:9000
cargo run -p unseen-worker     # delivers webhooks, Ctrl+C stops it after the current job
cargo run -p unseen-api        # http://localhost:8080, creates tables on start
cd web; npm install; npm run dev   # http://localhost:5173 (npm install the first time only)
```

Try it:

```powershell
$hash = -join ((1..32) | ForEach-Object { '{0:x2}' -f (Get-Random -Max 256) })
$case = Invoke-RestMethod -Method Post http://localhost:8080/api/hashes -ContentType application/json -Body (@{ hash = $hash } | ConvertTo-Json)
Start-Sleep 5   # give the worker a moment (longer if the platform "fails")
Invoke-RestMethod -Method Post http://localhost:9000/uploads/check -ContentType application/json -Body (@{ hash = $hash } | ConvertTo-Json)
Invoke-RestMethod http://localhost:9000/stats
Invoke-RestMethod -Method Delete "http://localhost:8080/api/hashes/$($case.case_id)" -Headers @{ 'x-secret-key' = $case.secret_key }
```

Watch the worker's terminal: with `MOCK_FAILURE_RATE=0.2` some deliveries log `will retry ... wait_ms=1069` and succeed a few seconds later. Inspect failed jobs with `docker exec unseen-redis redis-cli LRANGE unseen:dead 0 -1`.

## Tests

```powershell
cargo test                       # unit tests + tests that need no database (118 tests)
cargo test -- --include-ignored  # also the ones that need Postgres and Redis running (225 tests)
cd web; npm test                 # the in-browser hashing (checked bit-for-bit against Meta's PDQ), the /docs reader, the API client and the case and reviewer helpers, Quick exit, the safety questions and the takedown notices, the takedown tracker, deleting saved details, video frames (154 tests)
```

<details>
<summary><b>What the tests cover</b></summary>

| Where | What it covers |
|---|---|
| `common` | Hash checks, Hamming distance, job JSON format, HMAC signing against a known value, rejection of a tampered body / wrong secret / old timestamp, Redis queue order, a case's newest version never goes down, delayed retries, dead letters |
| `worker` | Which HTTP codes retry, backoff doubling and cap, jitter bounds; real deliveries to the mock platform; with Redis: retries until the platform recovers, gives up after max attempts, no retry on 400, end to end against a platform failing 50% of the time |
| `mock-platform` | Blocklist reloaded after a restart skips withdrawn cases. Valid webhook blocks, wrong secret / tampered body / old / unsigned webhooks get 401, duplicates applied once, withdraw unblocks, late "added" after "removed" ignored, every fingerprint of a case is blocked, simulated 500 changes nothing, upload checks by distance |
| `api` unit tests | Case state machine (every one of the 36 state pairs), PIN and case-number format and entropy, Argon2id round trip, audit digest chain catches an edited or removed row. Rate limit tiers per route, headers and `429` with `Retry-After`, tiers and visitors counted separately, sign-in allows 5 a minute, IPv6 /64 grouping, error codes and their `WWW-Authenticate` / `Retry-After` headers. Case session JWTs: shape and claims, 15-minute expiry, wrong key, changed claims or signature, `none` / other algorithms / `crit` refused, audience, junk; `JWT_CASE_KEY` must be 64 random hex; scope checks; lock durations double from 15 min to the 24 h cap. `docs/openapi.json` matches the code, the document is OpenAPI 3.1 and covers every public route, sessions use a bearer scheme with per-route scopes. Complaints: AES-256-GCM round trip, fresh nonces, another case / key / version or any changed byte refused, field checks name the field but never quote it. Takedown reports: a context of their own, so neither opens as the other, at most 20, field checks. NCRP narrative: only allowed characters come out, Indian scripts stay intact, filled up with case facts or cut to fit 200 to 1500 characters |
| `api` (needs Postgres + Redis) | Migration 0002 turns old rows into sandbox cases; 0003 leaves them unlocked. Intake cases queue nothing and never show in search or the platform's list; attestation and hashes are checked; under 18 or "not sure" is refused and its hash not kept, by the API and by the database; submit, withdraw and double-withdraw through a case session; at sign-in a wrong PIN, an unknown or malformed case number all get the same `401`. Sign-in returns a 15-minute case-scoped JWT and audits its `jti`; `/api/cases/me/…` refuses missing, expired, foreign-key, unknown-case, wrong-audience, `alg: none` and pre-rotation tokens (`401`) and read-only tokens on writes (`403`); the old `x-recovery-pin` routes are gone. The 5th wrong PIN locks for 15 min with `Retry-After`, the right PIN is ignored while locked, a correct PIN resets the count, each further lock doubles up to 24 h, 20 parallel guesses check exactly 5 PINs, unknown numbers never lock, sign-in is rate limited per IP. Rotating the PIN shows it once, stores only a new Argon2id hash, clears the lock, ends every older session and returns a working one. Browsers may send `Authorization`; withdrawing an approved case unblocks every hash; two reviewers at once, one wins; audit log refuses changes, gets one row per change, keeps only an IP HMAC. Milestone 4: a complaint round-trips exactly and can be replaced, no table holds any of its text in readable form, one case never sees another's complaint (even if the rows are swapped), scopes, refused complaints save nothing, final cases take no changes, the dossier with and without `format=ncrp-in`, browsers may `PUT`. Takedown reports round-trip and are replaced as a whole, no table holds any of them in readable form, one case never sees another's and a complaint can't be swapped with a report list (even in the database), they can still change after the case is rejected, withdrawn or expired, scopes |
| `api` `tests/review.rs` (needs Postgres + Redis) | Milestone 5: reviewer sign-in, its rate limit and its audit row; `/api/review/…` refuses victim sessions, other keys, audiences and expired tokens (`401`) and a read-only token on decisions (`403`), `/api/cases/me/…` refuses reviewer sessions; paging neither skips nor repeats a case and shows no hash, PIN or complaint text; the case view leaves out suspect, place and delay reason and is logged; approving saves a `hash.added` for every hash and withdrawing afterwards a `hash.removed`; rejecting needs a code or a reason and tells no platform; the queue is in band order with the reasons, the 48-hour rule and `sort=oldest`, and paging holds still while cases arrive, age and are decided; a possible minor can't be approved; the person sees the rejection code and never the note; two reviewers at once, the second gets `409`; the public upload check never reveals a real case |
| `api` `tests/outbox.rs` (needs Postgres + Redis; a database per test) | Phase 4, milestone 1: an approval that is rolled back, or whose commit fails, leaves no outbox event and no Redis job; approvals, withdrawals and expiry go through outbox, Redis and the real worker to a platform failing 30% of the time; five dispatchers at once send each event once and in order; an event waits for an earlier one that another dispatcher holds; a retried or late `hash.added` is dropped after the withdrawal; a crash after Redis took a job repeats the same `event_id` and the platform applies it once; with Redis down an approval is kept and sent later |
| `api` `tests/retention.rs` (needs Postgres + Redis; a database per test) | Each 30-day rule, five minutes before and after; approved and waiting cases kept however old; a dry run counts the same and changes no row; a second run and two at once; a case in use is skipped; a tracker changed later; fingerprints in the outbox go too, but an unsent `hash.removed` stays until it is sent; the audit chain after every test. `DELETE /api/cases/me/details` in every status, twice, with the wrong scope, and never another case's |
| `api` (needs Postgres + Redis, Day 1) | Submit saves a `hash.added` with the normalised hash, withdraw a `hash.removed`, failed requests save none and no request touches the job queue, search still works, health checks Redis, internal endpoint needs its token, upload check reaches the platform, CORS only for listed sites, per-visitor rate limit behind a proxy, old cases expire and unblock. Milestone 2: rate limit headers and `429` through the real app, bodies over 32 KiB get `413`, every error has a `code`, `/api/openapi.json` is served, browsers may read the rate limit headers |

Tests that need Redis use their own random key prefix, so they never touch the queue a running worker reads. Tests that need PostgreSQL use a database `unseen_test`, made on first run next to the one in `DATABASE_URL`, or one of their own that is dropped afterwards, so a running API never sends their webhooks.

After changing an endpoint, refresh the committed OpenAPI copy (the `openapi_snapshot_is_up_to_date` test fails until you do):

```powershell
$env:UPDATE_OPENAPI = "1"; cargo test -p unseen-api openapi; Remove-Item Env:UPDATE_OPENAPI
```

</details>

## How well matching works

Two pictures count as the same when at most 31 of the 256 fingerprint bits differ. Measured with the website's built-in sample photo (the "See it work" panel shows these live):

| Edit | Bits that differ | Blocked? |
|---|---|---|
| None (same file) | 0 | Yes |
| Re-saved as low-quality JPEG | 2 | Yes |
| Resized to 50% | 14 | Yes |
| Black and white, brighter | 16 | Yes |
| Cropped 2% on each side | 44 | **No** |
| Mirrored | 124 | **No** |

On real test photos, resizing, JPEG re-saving, brightness, black and white and light blur changed 0 to 4 bits. **Crops, mirror images and rotations are not caught.** That is a limit of PDQ-style perceptual hashes, not a bug. Hashing all 8 flipped and rotated versions would cover mirrors and rotations; crops need a different technique.

**Video is experimental.** `/intake` takes still frames from a video in the browser, drops the ones with too little detail (PDQ quality below 50) and hashes the rest. Frames and photos share the limit of 10 per case. A re-encoded or smaller copy can match; a trimmed, cropped or mirrored one may not. Some browsers can't open HEVC video (many iPhone `.mov` files), and the page then suggests screenshots. Measurements: [web/README.md](web/README.md#honest-limits).

## API and design reference

The [live API docs](https://unseen-1bm.pages.dev/docs) are the best place to browse endpoints. The details behind them are below; click a line to open it.

<details>
<summary><b>Endpoints, errors and rate limits</b></summary>

| Method | Path | What it does |
|---|---|---|
| `GET` | `/health` | Checks the server, database and Redis are up |
| `POST` | `/api/hashes` | Saves a hash `{ "hash": "<64 hex chars>" }`, returns `case_id` and a one-time `secret_key`, queues `hash.added` |
| `POST` | `/api/hashes/search` | Finds near-duplicates `{ "hash": "...", "max_distance": 31 }` |
| `DELETE` | `/api/hashes/{case_id}` | Withdraws a case, needs header `x-secret-key`, queues `hash.removed` |
| `GET` | `/api/hashes/{case_id}/deliveries` | The case's webhook history: queued, each failed try with its retry wait, delivered (kept 24 h) |
| `POST` | `/api/demo/upload-check` | `{ "hashes": [...] }` (up to 10): asks the mock platform whether each upload would be blocked. A match with a real (intake) case is answered as not blocked, so nobody can find out what was reported. Needs `PLATFORM_URL` |
| `GET` | `/internal/active-hashes` | Every active sandbox case, for the mock platform to rebuild its blocklist. Needs `authorization: Bearer <INTERNAL_TOKEN>`, otherwise 404 |
| `POST` | `/api/cases` | Opens an intake case `{ "attestation": {...}, "hashes": [...] }` (1 to 10), returns `case_number` and a one-time `recovery_pin`. Queues nothing |
| `POST` | `/api/auth/case-session` | Signs in `{ "case_number": "...", "recovery_pin": "..." }`, returns a 15-minute case session `{ "access_token", "token_type", "expires_in": 900 }` |
| `GET` | `/api/cases/me` | The signed-in case: status, number of fingerprints, attestation version and date, last PIN change, session end. Needs `case:read` |
| `GET` | `/api/cases/me/status` | The case's status. Needs `case:read` |
| `POST` | `/api/cases/me/submit` | `submitted → pending_review`. Needs `case:write` |
| `POST` | `/api/cases/me/withdraw` | Withdraws from any non-final state; platforms are told only if it was approved. Needs `case:write` |
| `POST` | `/api/cases/me/pin` | Replaces the recovery PIN (the new one is shown once) and returns a new session; older sessions end. Needs `case:write` |
| `PUT` | `/api/cases/me/complaint` | Saves or replaces the case's written complaint, encrypted. Needs `case:write` |
| `GET` | `/api/cases/me/complaint` | The saved complaint, decrypted. Needs `case:read` |
| `GET` | `/api/cases/me/dossier` | The whole case as one document for filing; `?format=ncrp-in` adds the fields for cybercrime.gov.in. Needs `case:read` |
| `PUT` | `/api/cases/me/reports` | Replaces the case's list of takedown reports (up to 20), encrypted, whatever the case's status. Needs `case:write` |
| `GET` | `/api/cases/me/reports` | The saved list, decrypted; empty if there is none. Needs `case:read` |
| `DELETE` | `/api/cases/me/details` | Deletes the saved complaint and takedown reports for good, whatever the case's status; the case stays. Needs `case:write` |
| `POST` | `/api/auth/reviewer-session` | Signs an individual reviewer in `{ "username", "password", "totp_code?" }`, returns a 15-minute reviewer session |
| `GET` | `/api/review/cases` | Cases waiting for review, most urgent first; `?sort=`, `?status=`, `?limit=`, `?cursor=`. Needs `review:read` |
| `GET` | `/api/review/cases/{case_number}` | One case with its hashes, attestation, complaint summary and decision. Needs `review:read` (not `auditor`) |
| `POST` | `/api/review/cases/{case_number}/decision` | Approves (first or final on dual-control cases) or rejects (needs a `rejection_code` or a `reason`). Needs `review:write` |
| `GET` | `/api/review/audit` | Read-only paginated audit log metadata (no complaint text, hashes, or IP HMAC). Needs `review:audit` |
| `GET` | `/api/review/partners` | Read-only partner health, circuit-breaker state, and delivery counts (no secrets or URLs). Needs `review:audit` |
| `POST` | `/api/partners/{slug}/callbacks` | Signed partner outcome callback (`acknowledged`, `matched`, `removed`, `no_match`). HMAC-SHA256 + timestamp + idempotency key; monotonic outcomes |
| `GET` | `/api/openapi.json` | The OpenAPI 3.1 description of all of the above. A copy is kept in [docs/openapi.json](docs/openapi.json) |

The attestation (version `2027-01-v1`):

```json
{
  "version": "2027-01-v1",
  "is_depicted_or_authorized": true,
  "is_over_18_when_taken": true,
  "content_is_intimate": true,
  "shared_without_consent": true,
  "active_threat": false,
  "good_faith": true
}
```

`is_depicted_or_authorized`, `content_is_intimate` and `good_faith` must be `true` (otherwise `422`). `is_over_18_when_taken` must also be `true`: when someone shown was, or may have been, under 18, the answer is `422` with a pointer to [Take It Down](https://takeitdown.ncmec.org), and nothing is stored. `shared_without_consent: false` means threatened but not yet shared. `active_threat` (required) says whether someone is making threats right now; it is stored unencrypted, next to the other answers, so that urgent cases can be found without decrypting anything. The older `2026-12-v1` wording, which allowed `null` for age, is refused with `422`; cases opened with it still work. Case numbers look like `UNS-7K4Q-9M2X-ZP3D` and PINs like `8F3K-Q2MZ-7TND-W1XA` (Crockford base32, 80 random bits); typing them in lowercase or without dashes works. Only an Argon2id hash of the PIN is stored. At sign-in a wrong PIN and an unknown case number get the same `401`.

Hashes are compared by **Hamming distance** (how many of the 256 bits differ). Up to 31 counts as the same image by default. Only a SHA-256 of the sandbox secret key is stored. Withdrawn and expired cases are kept, marked as such; the fingerprints of withdrawn ones are deleted after 30 days (see "Deletion" below).

**Errors** always look like `{ "error": "wrong case number or recovery PIN", "code": "unauthorized" }`. `error` is a sentence that is fine to show; `code` is a fixed word for programs (`bad_request`, `invalid_json`, `invalid_body`, `invalid_path`, `unsupported_media_type`, `payload_too_large`, `unauthorized`, `invalid_token`, `insufficient_scope`, `not_found`, `conflict`, `unprocessable`, `rate_limited`, `case_locked`, `internal`, `unavailable`, `queue_unavailable`). More codes may be added. Request bodies are capped at **32 KiB** (`413 payload_too_large`).

**Rate limits** are per IP address (per /64 network for IPv6), in tiers that count separately:

| Tier | Routes | Burst | Then |
|---|---|---|---|
| `standard` | `/api/hashes…`, `/api/demo/upload-check`, `/api/openapi.json`, `/api/review/…` (reviewer session) | 10 | 1 every 0.5 s |
| `case_open` | `POST /api/cases` | 5 | 1 every 60 s |
| `case_access` | `/api/cases/me/…` (case session) | 10 | 1 every 6 s |
| `auth` | `POST /api/auth/case-session`, `POST /api/auth/reviewer-session` (sign-in) | 5 | 1 every 12 s (5 a minute) |

Every `/api/*` answer carries `X-RateLimit-Limit`, `X-RateLimit-Remaining` and `X-RateLimit-Reset` (seconds until the bucket is full again). Past the limit the answer is `429` with `Retry-After` (seconds) and `code: "rate_limited"`. Browsers on allowed origins can read these headers.

</details>

<details>
<summary><b>Case sessions, PIN lockout and the audit log</b></summary>

`POST /api/auth/case-session` with `{ "case_number": "...", "recovery_pin": "..." }` returns `{ "access_token": "...", "token_type": "Bearer", "expires_in": 900 }`. The token is a JWT signed with HS256 and `JWT_CASE_KEY`: `aud = "unseen-case"`, `sub` = the case ID, `scope = ["case:read", "case:write"]`, a random `jti`, and a 15-minute expiry. Send it as `Authorization: Bearer <token>` to every `/api/cases/me/...` route.

- An unknown case number and a wrong PIN get the same `401 unauthorized` and take as long (the unknown case is checked against a dummy Argon2id hash).
- Wrong PINs are counted per case. The 5th in a row locks the case for 15 minutes, and each further 5 lock it again for twice as long (30 min, 1 h, 2 h, ...), never more than 24 hours. While locked no PIN is checked and the answer is `429 case_locked` with `Retry-After`. A correct PIN resets the count. The attempt is counted before the PIN is checked, so parallel guesses can't slip past the lock. Locks and sign-ins are written to the audit log.
- `POST /api/cases/me/pin` replaces the PIN with a new random one, shown once, and returns a new session. Every older session stops working at once (tokens carry the PIN version, which is checked on every request), and any lock is cleared.
- A token that is missing, expired, signed with another key, for another audience, uses any algorithm but HS256, or predates a PIN change gets `401 invalid_token` with `WWW-Authenticate: Bearer`. A token without the scope a route needs gets `403 insufficient_scope`.
- Token and PIN answers carry `Cache-Control: no-store`. Changing `JWT_CASE_KEY` ends every open session.

Every change to a case is written to an append-only `audit_logs` table in the same transaction. Each row carries a SHA-256 digest chained to the row before it, so an edited or deleted row is detectable, and the database refuses `UPDATE`, `DELETE` and `TRUNCATE` on it. Visitors' IPs are stored only as an HMAC (`AUDIT_IP_KEY`).

</details>

<details>
<summary><b>Review</b></summary>

Reviewers sign in with `POST /api/auth/reviewer-session` and `{ "username": "asha.r", "password": "...", "totp_code": "123456" }` (TOTP optional unless enabled on the account), and get a 15-minute JWT: `aud = "unseen-reviewer"`, `sub` = immutable `reviewers.id` UUID, `username`, `role`, `ver` (`token_version`), and role-specific `scope`, signed with `JWT_REVIEWER_KEY`. Every `/api/review/...` request verifies the reviewer is still `active` and `token_version == ver`, so suspension, password reset, role change, or TOTP change revokes live sessions immediately. The shared `REVIEWER_API_KEY` login path is retired; accounts are managed strictly via `unseen-api reviewer ...` (`create`, `list`, `suspend`, `activate`, `reset-password`, `enroll-totp`, `set-role`).

- **Roles (RBAC):** `reviewer` (queue, inspect cases, reject, approve standard cases, record first approval on dual-control cases), `senior_reviewer` (all reviewer permissions + finalize second approvals + read `GET /api/review/audit`), and `auditor` (read-only `GET /api/review/audit` and minimal queue metadata — no complaint decryption, no hashes, no decisions).
- **Two-person approval:** when `TWO_PERSON_APPROVAL_ACTIVE_THREAT=true` (the default), cases with `active_threat = true` — or cases where a reviewer sets `request_second_review: true` — stay in `pending_review` after the first approval (`first_approved_by_id`/`first_approved_at`) with zero `outbox_events` inserted until a **different** `senior_reviewer` finalizes approval.
- **TOTP MFA (optional):** RFC 6238 (SHA-1, 6 digits, 30 s step, skew 1) encrypted at rest under context `unseen/reviewer-totp` with single-use replay protection (`totp_last_step`). Missing codes return `401 mfa_required` without burning a lockout attempt.
- `GET /api/review/audit` returns paginated read-only audit metadata for `senior_reviewer` and `auditor` (no complaint text, hashes, or `ip_hmac`).

- `GET /api/review/cases` lists the cases waiting, most urgent first, 25 at a time (`limit` up to 100, `next_cursor` for the next page). `status=approved` and `status=rejected` list decided ones. A row has the dates, the number of fingerprints, the attestation, whether there is a complaint, and `triage`: its band and the reasons for it.

  | Band | A case is in it when |
  |---|---|
  | 1. `possible_minor` | the age answer is "no" or "not sure" (only cases opened with `2026-12-v1`) |
  | 2. `active_threat` | `active_threat` is true, or it has waited more than 48 hours |
  | 3. `already_shared` | `shared_without_consent` is true |
  | 4. `other` | none of these |

  Within a band the longest wait comes first; `sort=oldest` ignores the bands. The band is worked out when the first page is loaded and never stored. The cursor carries that moment and the band, so while someone pages through, no case is skipped or repeated, and cases sent for review since then appear after a refresh.
- `GET /api/review/cases/{case_number}` adds the PDQ hashes and the decrypted parts of the complaint a decision needs: category, time, platforms and narrative. The person's place, their reason for a delay and what they wrote about the suspect are left out (`has_suspect_details` says whether there is anything). Every look is written to the audit log.
- `POST /api/review/cases/{case_number}/decision` with `{ "decision": "approve" }` or `{ "decision": "reject", "rejection_code": "unclear", "reason": "..." }`. Codes: `possible_minor`, `not_authorized`, `not_intimate`, `unclear`, `misuse`, `other` (also used when none is sent, and then `reason` is required). The person sees what the code means on `/case` (`rejection_code` in `GET /api/cases/me`), and for `possible_minor` the services for images of someone under 18; `reason` is an internal note they never see. A possible minor can't be approved (`422`). A case is decided once: of two reviewers answering at the same time, the second gets `409`. Who, when and the reason are kept on the case (`reviewed_by`, `reviewed_at`, `rejection_code`, `review_reason`), and the audit log records who moved it and when. The reason is stored readable, so keep personal details out of it.
- **Approving** saves one `hash.added` webhook per fingerprint in the same database transaction as the final decision (see "Webhook pipeline" below). On dual-control cases, webhooks are written only on the second distinct `senior_reviewer` approval. If Redis is down the approval still counts, and the webhooks go out when it is back. **Rejecting** tells no platform.
- If the person withdraws an approved case, one `hash.removed` per fingerprint is saved the same way, so platforms unblock it. Reviewers can't open cases that were never sent for review or were withdrawn (`409`).

</details>

<details>
<summary><b>Complaint and dossier</b></summary>

The person can write down what happened, in fields that follow the incident form of India's National Cyber Crime Reporting Portal (NCRP, [cybercrime.gov.in](https://cybercrime.gov.in)), and export everything as one document for filing. Unseen doesn't file it anywhere.

```json
{
  "category": "sextortion",
  "sub_category": "threats over chat",
  "incident_at": "2026-12-20T21:30:00+05:30",
  "delay_reason": null,
  "location": { "state": "Karnataka", "district": "Mysuru", "police_station": null },
  "platforms": [{ "platform_name": "Instagram", "profile_or_post_urls": ["https://www.instagram.com/example/"] }],
  "narrative": "What happened, in any language, up to 1500 characters.",
  "suspect": { "name": null, "handles": ["@example"], "phone": null, "email": null, "notes": null },
  "anonymous": false
}
```

- `category` is `ncii_intimate_image`, `sextortion`, `impersonation` or `harassment`. Required: `category`, `incident_at`, `narrative`, `anonymous`, and `location` unless `anonymous` is `true`. Unknown fields are refused (`422`), so a typo can't lose data.
- **Encrypted at rest.** The whole complaint is encrypted with AES-256-GCM (`COMPLAINT_ENC_KEY`, a new random nonce on every save) before it reaches PostgreSQL. The case ID is authenticated with it, so a ciphertext copied into another case's row doesn't decrypt. Logs and the audit log record that a complaint was saved or exported, never what it says.
- It can be replaced until the case is final (`409` after that), and read at any time. The person can delete it at any time, and the 30-day deletion removes it after the case has ended (see "Deletion").
- `GET /api/cases/me/dossier` returns case number and dates, PDQ hashes, the attestation and the complaint (`unseen.dossier/v1`). `file_sha256` is always `null`: the image never leaves the person's device, so the server has no file hash.
- `?format=ncrp-in` adds the incident date and time in Indian time and `ncrp_safe_narrative`, made for the portal's description field (200 to 1500 characters, no special characters): only letters and digits of any script, spaces, full stops and commas are kept. If the person's own text is too short, sentences with facts already saved in the case (date, category, platforms, case number) are added after it. `ncrp.narrative_check` says how much is the person's own text, whether facts were added or the end was cut, and whether the minimum is met.

</details>

<details>
<summary><b>Takedown tracker</b></summary>

People can log the notices they sent to platforms themselves. Unseen doesn't send these and can't see whether they arrived.

```json
{
  "reports": [
    {
      "platform": "Instagram",
      "law": "in",
      "sent_at": "2026-12-27T10:00:00Z",
      "reference_number": null,
      "outcome": "waiting",
      "esafety_notice_at": null
    }
  ]
}
```

- `law` is `in`, `us`, `gb`, `eu`, `au`, `dmca` or `other`; `outcome` is `waiting`, `removed`, `refused` or `no_reply`. `esafety_notice_at` is only for `au`.
- `PUT` replaces the whole list. The website reads the list again just before it saves, so a second tab's changes aren't lost.
- **Encrypted at rest** as one document per case, with `COMPLAINT_ENC_KEY` and the context `unseen/case-reports`. Not even the number of reports is in a column, and a ciphertext moved from another case or from the complaint table doesn't decrypt.
- It can be changed whatever the case's status is: a notice still counts after a reviewer rejected the case. Reviewers never see it, and it isn't in the dossier.
- The website works out the deadlines: 2 hours (India), 48 hours (US, UK), 24 hours from eSafety's notice (Australia), days waiting for the rest. They are estimates from the times the person entered.

</details>

<details>
<summary><b>Deletion: the 30-day schedule and "Delete my details now"</b></summary>

| What | Deleted |
|---|---|
| Real cases opened but never submitted | the whole case, 30 days after it was opened |
| Withdrawn and rejected cases | complaint, takedown tracker and fingerprints (their copies in the webhook outbox too), 30 days after the case ended. The case row stays |
| Cases waiting for review, approved cases, expired sandbox cases | nothing |
| Audit log | nothing, ever |

A tracker changed after its case ended is kept for 30 days from that change, because a notice still counts after a rejection.

```powershell
cargo run -p unseen-api -- purge --dry-run   # only reports, in a read-only transaction
cargo run -p unseen-api -- purge --execute   # deletes for good
```

- In the Docker image the command is `unseen-api purge --dry-run`. It needs only `DATABASE_URL`. `purge` without one of the two flags is refused.
- **Off by default.** The API runs the job by itself once a day only with `RETENTION_PURGE_ENABLED=true`. For the first run in production, follow [docs/DEPLOY.md](docs/DEPLOY.md#6-automatic-deletion-off-until-you-switch-it-on).
- **Safe to repeat.** Each case is one transaction together with its audit row (`case.purged` or `case.details_purged`, with the rule and nothing about the content). A second run finds nothing and writes nothing, and two runs at once don't do anything twice.
- **The audit chain stays valid**, because no audit row is changed or removed. `audit_logs` has no foreign key to `cases`, so it outlives them.
- `DELETE /api/cases/me/details` is the person's own button. It removes the complaint and the tracker at once, in any status, and answers `{ "deleted": true, "details_deleted_at": "..." }` (`false` if there was nothing). The audit log gets `case.details_deleted` with empty details. An open case can save new details afterwards.

</details>

<details>
<summary><b>Webhook pipeline and format</b></summary>

1. **Transactional outbox.** Whatever approves, withdraws or expires a case also writes one row per fingerprint to `outbox_events`, in the same PostgreSQL transaction. Both are saved or neither is, so no platform hears of a change that was rolled back. No request puts jobs in Redis.
2. A **dispatcher** inside the API looks for new rows twice a second, moves them to the Redis queue in batches, and then marks them `dispatched_at`. Several API replicas can do this at once (`FOR UPDATE SKIP LOCKED`), and an event waits until all earlier ones of its case are in the queue. If Redis is down, or the process dies halfway, the rows stay and are sent again with the same `event_id`, so a platform may see a repeat but never a different event. `attempts` and `last_error` say what went wrong.
3. The **worker** atomically moves each job from Redis into a `processing` list under a unique claim ID with a visibility lease (`RPOP` + `LPUSH` + `ZADD` inside a Lua script, default 30 s lease for a 10 s HTTP timeout) and POSTs it to the platform, signed with HMAC-SHA256. The job leaves `processing` only after delivery, stale drop, retry scheduling, or dead-lettering; a startup and periodic reaper re-queues any job whose lease expired. Before every try it drops a `hash.added` that a newer change to the case has overtaken (`event_version`), so a retry can't bring back a withdrawn image.
4. If the platform answers 5xx, 408 or 429, or can't be reached, the worker waits and tries again: 1s, 2s, 4s, 8s, 16s (doubling, capped at 60s, plus up to 20% random jitter). After 6 tries, or on any other 4xx, the job goes to a **dead-letter** list for a person to inspect.
5. The **mock platform** checks the signature, ignores webhooks it has already processed (same idempotency key), and keeps a blocklist. Its `/uploads/check` endpoint tells you whether a new upload's fingerprint is within 31 bits of a blocked one.

**Webhook format**

```http
POST /webhooks/unseen
content-type: application/json
x-unseen-event: hash.added
x-unseen-timestamp: 1765000000
x-unseen-signature: sha256=<hex HMAC-SHA256 of "<timestamp>.<raw body>">
idempotency-key: 9b2f...   (same on every retry of this event)

{"id":"9b2f...","event":"hash.added","event_version":1,"case_id":"5239...","hash":"<64 hex>","occurred_at":"2026-12-05T19:00:00Z"}
```

The receiver recomputes the HMAC with the shared `WEBHOOK_SECRET` and compares in constant time. The timestamp is signed too, and webhooks more than 5 minutes old are refused, so a captured request can't be replayed later. A duplicate gets `200 {"status":"duplicate"}` so the worker stops retrying, but is not applied twice. `event_version` goes up with every change to a case and is the same for all fingerprints of one change; a receiver should ignore a `hash.added` lower than the highest version it has seen for the case. The mock platform does it more simply: a late `hash.added` for a case that was already withdrawn is ignored, so retries arriving out of order can't re-block a withdrawn image.

</details>

<details>
<summary><b>Mock platform (port 9000)</b></summary>

| Method | Path | What it does |
|---|---|---|
| `POST` | `/webhooks/unseen` | Receives signed webhooks (`401` bad signature, `500` simulated outage) |
| `POST` | `/uploads/check` | `{ "hash": "..." }` → `{ "blocked": true, "case_id": "...", "distance": 1 }` |
| `GET` | `/blocklist` | Everything currently blocked |
| `GET` | `/stats` | Counters: received, accepted, duplicates, rejected_signature, simulated_failures |
| `GET` | `/health` | Liveness |

It keeps everything in memory. When `UNSEEN_API_URL` and `INTERNAL_TOKEN` are set, it reloads the active cases from the API on start, so a restart doesn't empty the blocklist.

</details>

<details>
<summary><b>Settings (environment variables)</b></summary>

All programs read environment variables (or a `.env` file). See [.env.example](.env.example) for every one; these matter when going live:

| Variable | Used by | What it does |
|---|---|---|
| `DATABASE_URL`, `REDIS_URL` | API, worker | Where PostgreSQL and Redis are |
| `WEBHOOK_SECRET` | worker, mock platform | Shared HMAC key for signing webhooks |
| `ALLOWED_ORIGINS` | API | Websites allowed to call the API from a browser (CORS). Empty = none |
| `TRUST_PROXY` | API | `true` behind a hosting proxy, so rate limits use the visitor's real IP |
| `CASE_TTL_HOURS` | API | Expires and unblocks sandbox (demo) cases after this many hours (24 on the public demo) |
| `RETENTION_PURGE_ENABLED` | API | `true` = delete what the 30-day schedule says once a day, for good. Off otherwise |
| `AUDIT_IP_KEY` | API | Key for the audit log's HMAC of visitors' IPs. Empty = no IP information recorded |
| `JWT_CASE_KEY` | API | **Required.** 64 random hex characters (32 bytes) that sign case session tokens. The API refuses to start without a valid one. Changing it ends every open session |
| `COMPLAINT_ENC_KEY` | API | **Required.** 64 random hex characters (32 bytes) that encrypt complaints, takedown reports, and reviewer TOTP secrets (each with its own AES-GCM context) in the database; must differ from `JWT_CASE_KEY` and `JWT_REVIEWER_KEY`. The API refuses to start without a valid one. If it is lost or changed, whatever was saved before can't be read |
| `JWT_REVIEWER_KEY` | API | **Required.** 64 random hex characters that sign reviewer session tokens. Changing it ends every open reviewer session. The API refuses to start if any two of `JWT_CASE_KEY`, `COMPLAINT_ENC_KEY` and `JWT_REVIEWER_KEY` are the same |
| `TWO_PERSON_APPROVAL_ACTIVE_THREAT` | API | `true` by default: require two distinct reviewers (second must be `senior_reviewer`) to approve cases marked `active_threat = true` |
| `PLATFORM_URL` | API | Mock platform address, for the website's upload check |
| `UNSEEN_API_URL`, `INTERNAL_TOKEN` | mock platform (+ API for the token) | Lets the platform reload its blocklist from the API after a restart |

</details>

## Deploying

The live demo ([API health](https://unseen-production-ce50eac7.up.railway.app/health)) runs on Railway (API, worker, mock platform, PostgreSQL, Redis) and Cloudflare Pages (website). Step-by-step guide: [docs/DEPLOY.md](docs/DEPLOY.md). Production variables per service: [docs/PRODUCTION_VARIABLES.md](docs/PRODUCTION_VARIABLES.md).

## Known limits (fine for a demo)

- If the worker is killed mid-request, the job stays in `<prefix>:processing` until its visibility lease expires (default 30 s), after which a startup or periodic reaper re-queues it. Redelivery reuses the same `event_id` idempotency key, so platforms must deduplicate webhooks (as `mock-platform` does).
- An approved case's rows in `outbox_events` are kept, fingerprints included, as long as the case is. Those of withdrawn and rejected cases go with the 30-day deletion.
- **Multi-partner federation:** each partner lives in PostgreSQL (`partners`) with its signing secret encrypted under `Purpose::PartnerSecret` (`unseen/partner-secret`), never stored in Redis. Outbox events fan out into `partner_deliveries` and isolated per-partner Redis queues (`<prefix>:partner:<id>:*`), routed strictly by `is_sandbox`. The worker fetches secrets over `INTERNAL_TOKEN`-authenticated internal endpoints, enforces outbound SSRF validation (HTTPS, DNS IP pinning, no redirects, private/metadata ranges blocked unless explicitly listed in `ALLOWED_INTERNAL_PARTNER_HOSTS`), and trips a per-partner circuit breaker (`closed → open → half_open → closed`). Manage partners with `unseen-api partner create|list|enable|disable|rotate-secret|reset-circuit`.
- **Zero-upload CI & CSP:** `web/public/_headers` sets a strict Cloudflare Pages CSP (`connect-src` pinned to the exact API origin at build time via `VITE_API_URL`), and `.github/workflows/ci.yml` runs `web/scripts/zero-upload-check.mjs` in headless Chromium to prove no image bytes, base64 payload, or filename leave `/intake`.
- Jobs on the dead-letter list keep their fingerprint until someone clears the list. The 30-day deletion only cleans PostgreSQL.
- The mock platform keeps its blocklist in memory and reloads it from the API on start. That list holds only sandbox cases, so approved intake cases are missing from it after a restart. Webhook history (`seen` idempotency keys) is not reloaded.

<details>
<summary><b>Milestones</b></summary>

- [x] Week 1: Axum API + PostgreSQL in Docker, store hashes, near-match search, rate limiting
- [x] Week 2: Redis job queue, signed webhook worker with retries, mock platform, tests
- [x] Week 3: React page with in-browser hashing
- [x] Week 4: Deployed on Railway and Cloudflare Pages, CI, docs
- [x] Phase 2, milestone 1: case lifecycle, sandbox/intake split, attestation, append-only audit log
- [x] Phase 2, milestone 2: rate limit tiers with `Retry-After` / `X-RateLimit-*`, 32 KiB body cap, error `code`s, OpenAPI 3.1
- [x] Phase 2, milestone 3: case sessions (JWT), PIN lockout and rotation
- [x] Phase 2, milestone 4: encrypted complaints, filing dossier with an NCRP format
- [x] Phase 2, milestone 5: reviewer sessions, review queue, approval and rejection with webhooks
- [x] Phase 3, milestone 1: Quick exit, and no cases for images of anyone under 18
- [x] Phase 3, milestone 2: the whole filing in one `/intake` flow, from the first question to pending review
- [x] Phase 3, milestone 3: the review queue by priority, no approval for a possible minor, and rejection reasons the person can see
- [x] Phase 3, milestone 4: takedown notices written in the browser, and a reporting checklist per platform
- [x] Phase 3, milestone 5: an encrypted tracker for sent notices, with each law's deadline and next step
- [x] Phase 3, milestone 6: 30-day deletion with a dry run (off until switched on), and "Delete my details now"
- [x] Phase 3, milestone 7: experimental video support, with keyframes picked and hashed on the device
- [x] Phase 4, milestone 1: transactional outbox, so platforms only ever hear of committed changes

</details>

## License

MIT, see [LICENSE](LICENSE).
