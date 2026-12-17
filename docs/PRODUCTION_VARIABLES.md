# Production variables

Every setting the live demo needs, per service. Paste each block into that service's **Variables > Raw Editor** in Railway, or into Cloudflare Pages. `${{...}}` is Railway's syntax for "copy this value from another service", so Railway fills those in. If an address comes out empty or wrong, check the private hostnames (step 2 of the guide). Never commit real secrets. Step-by-step guide: [DEPLOY.md](DEPLOY.md).

## Railway > Project Settings > Shared Variables

Generate each value with the PowerShell one-liner in docs/DEPLOY.md (64 hex characters).

```
WEBHOOK_SECRET=<64 random hex characters>
INTERNAL_TOKEN=<a different 64 random hex characters>
```

The `api` service also needs `AUDIT_IP_KEY`: a third 64-hex value, made the same way. It is only used by the API, so it can be set on that service directly.

## Railway service "api" (start command: unseen-api)

```
DATABASE_URL=${{Postgres.DATABASE_URL}}
REDIS_URL=${{Redis.REDIS_URL}}
PORT=8080
TRUST_PROXY=true
CASE_TTL_HOURS=24
ALLOWED_ORIGINS=https://<your-project>.pages.dev
PLATFORM_URL=http://${{mock-platform.RAILWAY_PRIVATE_DOMAIN}}:9000
INTERNAL_TOKEN=${{shared.INTERNAL_TOKEN}}
AUDIT_IP_KEY=<a third 64 random hex characters>
```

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
