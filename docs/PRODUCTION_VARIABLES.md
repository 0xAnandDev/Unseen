# Production variables

Every setting the live demo needs, per service. Paste each block into that service's **Variables > Raw Editor** in Railway, or into Cloudflare Pages. `${{...}}` is Railway's syntax for "copy this value from another service", so Railway fills those in. If an address comes out empty or wrong, check the private hostnames (step 2 of the guide). Never commit real secrets. Step-by-step guide: [DEPLOY.md](DEPLOY.md).

## Railway > Project Settings > Shared Variables

Generate each value with the PowerShell one-liner in docs/DEPLOY.md (64 hex characters).

```
WEBHOOK_SECRET=<64 random hex characters>
INTERNAL_TOKEN=<a different 64 random hex characters>
```

The `api` service also needs `AUDIT_IP_KEY`, `JWT_CASE_KEY`, `COMPLAINT_ENC_KEY` and `JWT_REVIEWER_KEY`: a third to sixth 64-hex value, made the same way. They are only used by the API, so they can be set on that service directly. `JWT_CASE_KEY` is required (the API won't start without exactly 64 hex characters) and signs victims' 15-minute case sessions; changing it signs everyone out. `COMPLAINT_ENC_KEY` is required too, must differ from `JWT_CASE_KEY`, and encrypts victims' complaints, takedown trackers and reviewer TOTP secrets (each with its own AES-GCM context) in the database. Keep a copy in a password manager and don't change it: anything saved with the old key can't be read with a new one. `JWT_REVIEWER_KEY` signs reviewers' 15-minute sessions; changing it signs every reviewer out. The API refuses to start if any two of `JWT_CASE_KEY`, `COMPLAINT_ENC_KEY` and `JWT_REVIEWER_KEY` are the same.

> **`REVIEWER_API_KEY` is retired.** Reviewers now sign in with individual accounts managed exclusively via `unseen-api reviewer ...`. Bootstrap your first `senior_reviewer` via Railway SSH (see [DEPLOY.md](DEPLOY.md#7-reviewer-accounts-replacing-reviewer_api_key)) before deleting `REVIEWER_API_KEY` from Railway.

## Railway service "api" (start command: unseen-api)

```
DATABASE_URL=${{Postgres.DATABASE_URL}}
REDIS_URL=${{Redis.REDIS_URL}}
PORT=8080
TRUST_PROXY=true
CASE_TTL_HOURS=24
RETENTION_PURGE_ENABLED=false
TWO_PERSON_APPROVAL_ACTIVE_THREAT=true
ALLOWED_INTERNAL_PARTNER_HOSTS=mock-platform.railway.internal
ALLOW_INSECURE_PARTNER_URLS=false
ALLOWED_ORIGINS=https://<your-project>.pages.dev
PLATFORM_URL=http://${{mock-platform.RAILWAY_PRIVATE_DOMAIN}}:9000
INTERNAL_TOKEN=${{shared.INTERNAL_TOKEN}}
AUDIT_IP_KEY=<a third 64 random hex characters>
JWT_CASE_KEY=<a fourth 64 random hex characters>
COMPLAINT_ENC_KEY=<a fifth 64 random hex characters>
JWT_REVIEWER_KEY=<a sixth 64 random hex characters>
```

`RETENTION_PURGE_ENABLED=true` makes the API delete, once a day and for good, what the 30-day schedule says. Leave it `false` until the first run was checked by hand: see "Automatic deletion" in [DEPLOY.md](DEPLOY.md). `TWO_PERSON_APPROVAL_ACTIVE_THREAT` defaults to `true` (two distinct reviewers required to approve `active_threat = true` cases; the second must be a `senior_reviewer`).

## Railway service "worker" (start command: unseen-worker)

```
REDIS_URL=${{Redis.REDIS_URL}}
API_INTERNAL_URL=http://${{api.RAILWAY_PRIVATE_DOMAIN}}:8080
INTERNAL_TOKEN=${{shared.INTERNAL_TOKEN}}
ALLOWED_INTERNAL_PARTNER_HOSTS=mock-platform.railway.internal
ALLOW_INSECURE_PARTNER_URLS=false
WORKER_CIRCUIT_THRESHOLD=5
WORKER_CIRCUIT_COOLDOWN_SECS=60
WEBHOOK_SECRET=${{shared.WEBHOOK_SECRET}}
PLATFORM_WEBHOOK_URL=http://${{mock-platform.RAILWAY_PRIVATE_DOMAIN}}:9000/webhooks/unseen
```
Set `API_INTERNAL_URL` + `INTERNAL_TOKEN` to run the worker in multi-partner federation mode (isolated per-partner Redis queues, secrets fetched over the internal API instead of Redis, per-partner circuit breakers, SSRF validation). Leave `WEBHOOK_SECRET` + `PLATFORM_WEBHOOK_URL` on `api` only for the one-time zero-break bootstrap of the default `mock-platform` sandbox partner when `partners` is empty.

## Railway service "mock-platform" (start command: mock-platform, no public domain)

```
WEBHOOK_SECRET=${{shared.WEBHOOK_SECRET}}
MOCK_PLATFORM_PORT=9000
MOCK_FAILURE_RATE=0.2
UNSEEN_API_URL=http://${{api.RAILWAY_PRIVATE_DOMAIN}}:8080
INTERNAL_TOKEN=${{shared.INTERNAL_TOKEN}}
```

## Cloudflare Pages (root directory: web)

Baked into the site at build time: change it, then redeploy the site.

```
VITE_API_URL=https://<your-api>.up.railway.app
```
