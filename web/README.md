# Unseen web

The page people use. You pick a photo, your browser turns it into a 256-bit
fingerprint (a PDQ perceptual hash) **on your device**, and only that
64-character fingerprint goes to the Rust API. The photo is never uploaded.

Live at https://unseen-1bm.pages.dev

Built with React + TypeScript on Vite. The hashing is plain TypeScript in
`src/lib/pdq.ts`, with no hashing library to install.

## Run it (Windows PowerShell)

You need Node.js 22 and the API running. For the **See it work** panel, the
worker and mock platform must run too (see the [main README](../README.md#run-locally)).

```powershell
# Terminal 1: database + API (from the repo root)
docker compose up -d db redis  # just the databases
cargo run -p unseen-api        # API on http://localhost:8080

# Terminal 2: the website (from the repo root)
cd web
npm install                    # first time only, downloads packages into web\node_modules
npm run dev                    # open http://localhost:5173
```

Other commands, run inside `web`:

```powershell
npm test         # checks the hashing maths and the demo timeline (15 tests)
npm run build    # makes the production site in web\dist
```

If the page says **API not reachable**, Terminal 1 isn't running or stopped
with an error.

## What to try

1. Pick a photo. The fingerprint appears with how long it took (tens of ms)
   and "Photo bytes uploaded: 0". Open **What leaves your device** to see the
   exact request body.
2. **Check for matches**, then **Protect this photo**. Save the case ID and
   secret key: the key is shown only once.
3. Pick a smaller or re-saved copy of the same photo and **Check for matches**
   again. It finds your case.
4. **Withdraw a case** with the ID and key.
5. Wi-Fi demo: turn off Wi-Fi (or DevTools, Network tab, "Offline"). The
   pill turns to "Offline: hashing still works". Use **Compare two photos**:
   both fingerprints and their distance are still worked out.

## How the files fit together

| File | What it does |
|---|---|
| `src/lib/pdq.ts` | The hash itself: greyscale, blur, shrink to 64 x 64, DCT, 256 bits. Pure maths, no network. |
| `src/lib/hashImage.ts` | Reads the picked file into pixels with an invisible canvas, then calls `pdq.ts`. |
| `src/lib/api.ts` | All the API calls. Photos are never sent, only fingerprints (and the case ID and key to withdraw). |
| `src/App.tsx` | The page: pick, fingerprint, check/protect, withdraw, compare. |
| `src/components/DemoPanel.tsx` | The **See it work** panel: protect a photo, watch the webhook, check edited copies. |
| `src/lib/pdq.test.ts` | Tests, including one that the hash equals Meta's reference PDQ code exactly. |
| `vite.config.ts` | Dev server on port 5173 that forwards `/api` and `/health` to the API. |

## CORS, in plain terms

A browser blocks a page on one address (localhost:5173) from reading answers
from another (localhost:8080) unless that server says it's allowed. That rule
is CORS.

- **While developing you don't need anything.** `vite.config.ts` forwards
  `/api/...` to `http://localhost:8080`, so the browser only ever talks to
  5173.
- **When deployed**, the site (Cloudflare Pages) and API (Railway) live at
  different addresses. The site is built with `VITE_API_URL` set to the API's
  address, and the API's `ALLOWED_ORIGINS` lists the website's address. Any
  other website is refused. Full steps: [docs/DEPLOY.md](../docs/DEPLOY.md).

```powershell
$env:VITE_API_URL = "https://your-api.example.com"; npm run build
```

## Honest limits

- The hash survives resizing, JPEG re-saving, brightness, colour changes,
  black and white and light blur (0 to 4 bits changed in testing).
- It does **not** survive crops, mirroring or rotation well. A 2% crop
  changed 44 bits, past the 31-bit match line. PDQ can catch mirrors and
  rotations by also hashing the 8 flipped/rotated versions; that's a later
  improvement.
- Big photos are shrunk to 512 px before hashing for speed, so a browser
  hash can be a few bits away from Meta's reference tool on the same file.

Demo only. Use test images. MIT licence.
