# Production variables

Every setting the live demo needs, per service. Paste each block into that service's **Variables > Raw Editor** in Railway, or into Cloudflare Pages. `${{...}}` is Railway's syntax for "copy this value from another service", so Railway fills those in. If an address comes out empty or wrong, check the private hostnames (step 2 of the guide). Never commit real secrets. Step-by-step guide: [DEPLOY.md](DEPLOY.md).

## Railway > Project Settings > Shared Variables

Generate each value with the PowerShell one-liner in docs/DEPLOY.md (64 hex characters).

```
WEBHOOK_SECRET=<64 random hex characters>
INTERNAL_TOKEN=<a different 64 random hex characters>
```

The `api` service also needs `AUDIT_IP_KEY`, `JWT_CASE_KEY`, `COMPLAINT_ENC_KEY`, `REVIEWER_API_KEY` and `JWT_REVIEWER_KEY`: a third to seventh 64-hex value, made the same way. They are only used by the API, so they can be set on that service directly. `JWT_CASE_KEY` is required (the API won't start without exactly 64 hex characters) and signs victims' 15-minute case sessions; changing it signs everyone out. `COMPLAINT_ENC_KEY` is required too, must differ from `JWT_CASE_KEY`, and encrypts victims' complaints and takedown trackers in the database. Keep a copy in a password manager and don't change it: anything saved with the old key can't be read with a new one. `REVIEWER_API_KEY` is what reviewers sign in with, so share it only with them, through a password manager. `JWT_REVIEWER_KEY` signs their 15-minute sessions; changing it signs every reviewer out. Both are required, and the API refuses to start if any two of `JWT_CASE_KEY`, `COMPLAINT_ENC_KEY`, `REVIEWER_API_KEY` and `JWT_REVIEWER_KEY` are the same.

## Railway service "api" (start command: unseen-api)

```
DATABASE_URL=${{Postgres.DATABASE_URL}}
REDIS_URL=${{Redis.REDIS_URL}}
PORT=8080
TRUST_PROXY=true
CASE_TTL_HOURS=24
RETENTION_PURGE_ENABLED=false
ALLOWED_ORIGINS=https://<your-project>.pages.dev
PLATFORM_URL=http://${{mock-platform.RAILWAY_PRIVATE_DOMAIN}}:9000
INTERNAL_TOKEN=${{shared.INTERNAL_TOKEN}}
AUDIT_IP_KEY=<a third 64 random hex characters>
JWT_CASE_KEY=<a fourth 64 random hex characters>
COMPLAINT_ENC_KEY=<a fifth 64 random hex characters>
REVIEWER_API_KEY=<a sixth 64 random hex characters>
JWT_REVIEWER_KEY=<a seventh 64 random hex characters>
```

`RETENTION_PURGE_ENABLED=true` makes the API delete, once a day and for good, what the 30-day schedule says. Leave it `false` until the first run was checked by hand: see "Automatic deletion" in [DEPLOY.md](DEPLOY.md).

## Railway service "worker" (start command: unseen-worker)

```
REDIS_URL=${{Redis.REDIS_URL}}
WEBHOOK_SECRET=${{shared.WEBHOOK_SECRET}}
PLATFORM_WEBHOOK_URL=http://${{mock-platform.RAILWAY_PRIVATE_DOMAIN}}:9000/webhooks/unseen
```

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
