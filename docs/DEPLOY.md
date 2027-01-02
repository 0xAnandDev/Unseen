# Deploying Unseen

The live demo runs on two hosts:

| Part | Where | Public? |
|---|---|---|
| Website (`web/`) | Cloudflare Pages | Yes, `https://<project>.pages.dev` |
| API (`unseen-api`) | Railway | Yes, `https://<api>.up.railway.app` |
| Worker (`unseen-worker`) | Railway | No |
| Mock platform (`mock-platform`) | Railway | No, private network only |
| PostgreSQL, Redis | Railway | No |

All three Rust programs come from the one `Dockerfile` in the repo root. Each Railway service runs a different program from it by its **start command**.

Expected cost: Railway's Free plan includes $5 of usage a month, and Hobby is $5 a month with $5 included. Check the Usage page after a day. Cloudflare Pages is free.

> Railway's `railway.json` files ("Config as Code") are deprecated and new services can't use them, so the Railway setup below is done in the dashboard. Every setting is listed here so it can be repeated.

All variables in one place: [PRODUCTION_VARIABLES.md](PRODUCTION_VARIABLES.md).

Do the steps in order: the website needs the API's address, and the API needs the website's address.

---

## 0. Make two secrets (PowerShell)

Run this twice, and keep the two results in a password manager. It works in Windows PowerShell and PowerShell 7, and uses Windows' secure random generator.

```powershell
$b = New-Object byte[] 32; [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($b); -join ($b | ForEach-Object { $_.ToString('x2') })
```

The first is `WEBHOOK_SECRET`, the second is `INTERNAL_TOKEN`. Each is 64 hex characters.

---

## 1. Railway: project, database and Redis

1. Go to https://railway.com, sign in with GitHub.
2. **New Project** > **Deploy from GitHub repo** > pick `0xAnandDev/Unseen` (allow Railway's GitHub app to see it if asked).
   Railway creates one service from the repo and starts building the `Dockerfile`. Let it build; it fails or idles until the settings below are in. That's expected.
3. In the project canvas: **+ Create** (or **New**) > **Database** > **PostgreSQL**. Leave its name as `Postgres`.
4. Again: **+ Create** > **Database** > **Redis**. Leave its name as `Redis`.
5. **Project Settings** (gear at the top) > **Shared Variables**: add
   - `WEBHOOK_SECRET` = your first secret
   - `INTERNAL_TOKEN` = your second secret

The service names matter: the variables below refer to `Postgres`, `Redis`, `api` and `mock-platform` by name.

## 2. Railway: the three program services

Make three services from the same repo. For the first, use the one Railway created in step 1.2; for the other two, **+ Create** > **GitHub Repo** > `0xAnandDev/Unseen`.

For each service: click it > **Settings**, then **Variables** > **Raw Editor**, paste, **Update Variables**.

> **Check the private hostnames.** Renaming a Railway service may not change its private hostname (`*.railway.internal`). If you rename the first service to `api`, its hostname can still be the old one.
>
> For `api` and `mock-platform`, open **Settings > Networking > Private Networking** and note the exact name. The variables below should resolve to those names. If one doesn't, type the exact hostname in place of the `${{...}}` part:
>
> | Variable | On service | Must point to |
> |---|---|---|
> | `UNSEEN_API_URL` | `mock-platform` | `http://<api's private hostname>:8080` |
> | `PLATFORM_URL` | `api` | `http://<mock-platform's private hostname>:9000` |
> | `PLATFORM_WEBHOOK_URL` | `worker` | `http://<mock-platform's private hostname>:9000/webhooks/unseen` |

### `api`

**Settings**
- Service name: `api`
- Source: branch `main`, root directory empty (repo root)
- Build: Dockerfile (Railway picks up `/Dockerfile` by itself)
- Deploy > **Custom Start Command**: `unseen-api`
- Deploy > **Healthcheck Path**: `/health`
- Networking > **Generate Domain**, port `8080`. Copy the address (`https://api-production-xxxx.up.railway.app`).

**Variables**
```
DATABASE_URL=${{Postgres.DATABASE_URL}}
REDIS_URL=${{Redis.REDIS_URL}}
PORT=8080
TRUST_PROXY=true
CASE_TTL_HOURS=24
RETENTION_PURGE_ENABLED=false
TWO_PERSON_APPROVAL_ACTIVE_THREAT=true
ALLOWED_ORIGINS=https://unseen.pages.dev
PLATFORM_URL=http://${{mock-platform.RAILWAY_PRIVATE_DOMAIN}}:9000
INTERNAL_TOKEN=${{shared.INTERNAL_TOKEN}}
AUDIT_IP_KEY=<a third secret, made like the two in step 0>
JWT_CASE_KEY=<a fourth secret, made the same way; required, the API won't start without it>
COMPLAINT_ENC_KEY=<a fifth secret, made the same way; required, the API won't start without it>
JWT_REVIEWER_KEY=<a sixth secret, made the same way; required, the API won't start without it>
```
`ALLOWED_ORIGINS` is a placeholder until step 3 gives you the real Pages address.

> **Keep `COMPLAINT_ENC_KEY` in your password manager.** It encrypts victims' complaints, takedown trackers, and reviewer TOTP secrets in the database. If it is lost or changed, those saved before can't be read again, and a database backup doesn't help without it.
>
> **Updating a running deployment:** `REVIEWER_API_KEY` is retired. Bootstrap your first `senior_reviewer` via Railway SSH (step 7 below) before removing `REVIEWER_API_KEY` from the `api` service. `JWT_CASE_KEY`, `COMPLAINT_ENC_KEY` and `JWT_REVIEWER_KEY` must be three different values.
>
> **Where approvals go:** the `worker` sends every webhook to its one `PLATFORM_WEBHOOK_URL`. With the values below that is the mock platform, so approving a real case blocks it there and nowhere else.

### `worker`

**Settings**
- Service name: `worker`
- Custom Start Command: `unseen-worker`
- No healthcheck and no domain (it has no web server)

**Variables**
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
Optional tuning: `WORKER_LEASE_MS` (default `30000`, minimum `20000` so leases always exceed the 10 s HTTP timeout) and `WORKER_REAP_INTERVAL_MS` (default `5000`). In-flight jobs live in `unseen:processing` (or `<prefix>:partner:<id>:processing` in federation mode) with lease expiries in `*:leases`; expired leases are re-queued on startup and every reap interval.

For multi-partner federation, set `ALLOWED_INTERNAL_PARTNER_HOSTS=mock-platform.railway.internal` on both `api` and `worker` so internal `mock-platform` URLs pass outbound SSRF checks without relaxing checks for any other partner. Register additional partners via Railway SSH:

```powershell
railway ssh -s api -- sh -c "unseen-api partner create --slug partner-a --display-name 'Partner A' --webhook-url https://partner-a.example.org/webhooks/unseen"
```

Commands: `create`, `list`, `enable`, `disable`, `rotate-secret`, `reset-circuit`. Secrets are read from stdin or `UNSEEN_PARTNER_SECRET` (never CLI flags) and encrypted with `COMPLAINT_ENC_KEY` under context `unseen/partner-secret`.

### `mock-platform`

**Settings**
- Service name: `mock-platform`
- Custom Start Command: `mock-platform`
- No domain: it stays on Railway's private network. The API and worker reach it at `mock-platform.railway.internal`.

**Variables**
```
WEBHOOK_SECRET=${{shared.WEBHOOK_SECRET}}
MOCK_PLATFORM_PORT=9000
MOCK_FAILURE_RATE=0.2
UNSEEN_API_URL=http://${{api.RAILWAY_PRIVATE_DOMAIN}}:8080
INTERNAL_TOKEN=${{shared.INTERNAL_TOKEN}}
```

### Check

- `api` > **Deployments** > latest > **Deploy Logs** shows `Unseen API listening on http://localhost:8080`.
- `worker` logs show `worker started, waiting for jobs`, with the full `url=http://<mock-platform's private hostname>:9000/webhooks/unseen`.
- `mock-platform` logs show `blocklist restored from the API total=0 added=0`.
- `https://<your-api>.up.railway.app/health` in a browser shows `{"database":"ok","redis":"ok","status":"ok"}`.

## 3. Cloudflare Pages: the website

1. https://dash.cloudflare.com > **Workers & Pages** > **Create application**.
2. Choose the **Pages** option (the link at the bottom may read "Get started" or "Looking to deploy Pages?") > **Import an existing Git repository** > **GitHub** > `0xAnandDev/Unseen` > **Begin setup**.
   Make sure it's a **Pages** project, not a Worker. A Worker gets a `workers.dev` address and showed a blank page when we tried it; a Pages project gets a `pages.dev` address.
3. Set up builds and deployments:

| Field | Value |
|---|---|
| Project name | `unseen` (gives `https://unseen.pages.dev`; if taken, pick another and use that address below) |
| Production branch | `main` |
| Framework preset | `Vite` (or None) |
| Build command | `npm run build` |
| Build output directory | `dist` |
| Root directory (advanced) > Path | `web` |
| Environment variable | `VITE_API_URL` = `https://<your-api>.up.railway.app` (no trailing slash) |

Node 22 is picked from `web/.nvmrc`.

4. **Save and Deploy**. When it finishes, copy the `https://<project>.pages.dev` address.

`VITE_API_URL` is baked into the site when it's built. If the API address changes, update it in **Settings > Variables and Secrets** and redeploy the site.

## 4. Connect the two

Railway > `api` > **Variables**: set `ALLOWED_ORIGINS` to the exact Pages address, for example `https://unseen.pages.dev` (no trailing slash). Railway redeploys the API by itself.

Open the website. The nav should show **API online**, and the pills above the sandbox should read **Online** and **API connected**.

## 5. Verify end to end

1. Pick a photo: the fingerprint appears, and **What leaves your device** shows only `{"hash": "..."}`.
2. **See it work** > **Use a sample photo** > **Protect this photo**: the timeline shows the webhook queued, maybe a simulated failure and retry, then delivered. The original, resized, JPEG and black-and-white copies are **Blocked**; the 2% crop and the mirror are **Allowed**.
3. **Withdraw the case**: the unblock webhook is delivered and every copy is **Allowed**.
4. Blocks survive a restart: pick a photo at the top of the page, press **Protect this photo** and leave the case active. Copy its 64-character fingerprint from **What leaves your device**. Restart `mock-platform` in Railway and wait for `blocklist restored from the API` in its log, with `total` and `added` at least 1. Then check that the fingerprint is still blocked (PowerShell):

   ```powershell
   (Invoke-RestMethod -Method Post https://<your-api>.up.railway.app/api/demo/upload-check -ContentType application/json -Body '{"hashes":["<fingerprint>"]}').results
   ```

   It should say `blocked : True`. Withdraw the case when you're done.

## 6. Automatic deletion (off until you switch it on)

The API can delete what is no longer needed:

| What | Deleted |
|---|---|
| Real cases opened but never submitted | the whole case, 30 days after it was opened |
| Withdrawn and rejected cases | incident details, takedown tracker and fingerprints, 30 days after the case ended (a tracker changed later: 30 days after that change). The case row stays |
| Cases waiting for review, approved cases, expired sandbox cases | nothing |
| Audit log | nothing. Each deletion adds a row, and the chain stays valid |

**Deleted data can't be brought back**, except from a database backup made before. The other way round, such a backup still holds what was deleted, so don't keep backups longer than needed.

Deploying this version deletes nothing. The first time, do this in order, with the API already updated (it adds migration 0009 when it starts):

1. **Look.** This changes nothing, PostgreSQL runs it as a read-only transaction. It needs the [Railway CLI](https://docs.railway.com/cli/ssh), linked to the project:

   ```powershell
   railway ssh -s api -- unseen-api purge --dry-run
   ```

   It prints how many cases, incident details, trackers and fingerprints are due, and no case numbers.
2. **Delete once by hand**, if the numbers look right:

   ```powershell
   railway ssh -s api -- unseen-api purge --execute
   ```

   Running it again is safe: it finds nothing. If it is cut off, run it again and it goes on where it stopped. A case someone is using at that moment is counted as skipped and left for the next run.
3. **Switch on the daily run:** set `RETENTION_PURGE_ENABLED=true` on `api`. It runs 10 minutes after every start and then every 24 hours. The deploy log says `retention: the 30-day deletion runs once a day`, or that it is off.
4. Remove the sentence about the first run from "How long we keep it" on `/privacy` (`web/src/pages/Privacy.tsx`), because it is no longer true.

To stop it, set the variable to `false`.

The job only cleans PostgreSQL. A webhook that failed for good stays in the Redis list `unseen:dead` with its fingerprint until someone deletes it.

## 7. Reviewer accounts (replacing `REVIEWER_API_KEY`)

The shared `REVIEWER_API_KEY` login path is retired. Every reviewer signs in with an individual username, password, and optional TOTP MFA code. Accounts are created strictly via CLI — there is no public signup route.

After deploying this version (migration `0011` creates `reviewers`), bootstrap your first `senior_reviewer` via Railway SSH (it reads the password from stdin or `UNSEEN_REVIEWER_PASSWORD`, never as a CLI flag):

```powershell
railway ssh -s api -- sh -c "unseen-api reviewer create --username asha.r --display-name 'Asha Rao' --role senior_reviewer"
```

Optionally enable RFC 6238 TOTP MFA (prints the base32 secret and `otpauth://` URI once; encrypted at rest with `COMPLAINT_ENC_KEY` under context `unseen/reviewer-totp`):

```powershell
railway ssh -s api -- unseen-api reviewer enroll-totp --username asha.r
```

Other account commands: `list`, `suspend`, `activate`, `reset-password`, and `set-role`. Suspending an account, resetting its password, changing its role, or enrolling TOTP immediately bumps `token_version` and revokes all live sessions. Once you have signed in to `/review` with your new account, delete `REVIEWER_API_KEY` from Railway's `api` variables.

## When something is wrong

| Symptom | Likely cause |
|---|---|
| Website says **API not reachable** | `VITE_API_URL` wrong (redeploy the site after fixing), or `ALLOWED_ORIGINS` doesn't exactly match the Pages address |
| `/health` fails | `DATABASE_URL` or `REDIS_URL` not set on `api`, or Postgres/Redis still starting |
| Timeline stays empty after a photo was protected | The API can't hand webhooks to Redis. Its log says `webhooks are waiting in the outbox` with the reason; they go out by themselves once Redis answers. To see them: `SELECT event_type, attempts, last_error FROM outbox_events WHERE dispatched_at IS NULL;` |
| Timeline stuck on "queued" | `worker` not running, or its `REDIS_URL` differs from the API's |
| Timeline shows `HTTP 401` failures | `WEBHOOK_SECRET` differs between `worker` and `mock-platform` |
| Timeline shows `could not reach the platform: builder error` | `PLATFORM_WEBHOOK_URL` on `worker` isn't a valid address. Usually the `${{...RAILWAY_PRIVATE_DOMAIN}}` part came out empty because the service name in it doesn't match. See the hostname note in step 2 |
| `mock-platform` log repeats `could not load active cases yet` with `error sending request` | `UNSEEN_API_URL` has the wrong hostname or port, often after renaming the `api` service. See the hostname note in step 2 |
| `mock-platform` log repeats `could not load active cases yet` with `404` | `INTERNAL_TOKEN` is missing on `api`, or differs between `api` and `mock-platform` |
| Website is blank on a `workers.dev` address | It was deployed as a Worker. Delete it and create a Pages project (step 3) |
| Upload check says the platform is not answering | `PLATFORM_URL` wrong, or `mock-platform` not running |
| `could not reach the platform` / private name doesn't resolve | Railway projects created before October 2025 use IPv6-only private networking; open an issue to switch the programs to listen on `::` |
| Everyone gets `429 Too Many Requests` together | `TRUST_PROXY=true` missing on `api` |
