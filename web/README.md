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
npm test         # hashing, demo timeline, /docs reader, API client, case and reviewer helpers, printed dossier, Quick exit, safety questions, takedown notices, takedown tracker, deleting saved details, video frames (154 tests)
npm run build    # makes the production site in web\dist
```

If the sandbox says **API not reachable**, Terminal 1 isn't running or stopped
with an error.

## What to try

Open `/sandbox`.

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

## Pages

| Route | What it is |
|---|---|
| `/` | Landing page: what Unseen is, how it works, and two cards that lead to `/intake` and `/case` |
| `/sandbox` | Developer and webhook pipeline demo (24-hour test cases, never reviewed or filed), in four tabs: fingerprint and protect, see it work, withdraw, compare offline |
| `/intake` | File a case in five steps: (1) the age, country and threat questions and the terms (under 18 or "not sure" ends there, with links to the right help and nothing sent), (2) fingerprint 1 to 10 images or video frames on the device (video is experimental), (3) what happened, optional, (4) check everything and confirm the good-faith statement, which opens the case, (5) save the case number and one-time PIN (copy them or download a text file), then one button signs in, saves the details and submits. A failed call can be tried again on its own |
| `/case` | Check a case: sign in with those two, then submit it for review, withdraw it or change the PIN. **Delete my details now** erases the saved incident details and tracker at once, after a confirmation. Write down the incident details (saved encrypted, read-only once the case ends) and export them as a filing dossier for cybercrime.gov.in: a `.json` file, or **Print / Save as PDF**. **Get it removed** lists where to report on each platform and writes a takedown notice (India, US, UK, EU, copyright; a guide to eSafety for Australia) to copy, print or download. It is for adult cases only, and nothing typed there is sent. The **takedown tracker** on the same tab logs notices the person sent (saved encrypted, also after a rejection) and shows each deadline, estimated from when they sent it, and what to do when it passes. A rejected case says why; if someone shown may have been under 18, it links to Take It Down and to help in the person's country |
| `/review` | Reviewer console (linked in the footer only): sign in with an individual username, password, and optional 6-digit TOTP code. Role-aware views for `reviewer`, `senior_reviewer` (adds second-person approval, Audit log, and Partners health tabs), and `auditor` (read-only Audit log, Partners health, and queue metadata only) |
| `/docs` | API reference, built in the browser from the live `GET /api/openapi.json` |
| `/privacy` | The zero-image, zero-PII policy in plain English |
| anything else | Not-found page |

The 15-minute case session token lives **in memory only** (`src/case/CaseSession.tsx`),
never in localStorage, sessionStorage or a cookie. Reloading or closing the tab
signs out. Incident details being typed are kept the same way: they survive the
session running out, but not a reload or signing out (the site asks first). Everything entered on
`/intake` is kept this way too, so leaving the page and coming back finds the same step.
The steps are **not** in the browser's history: Quick exit can only replace the current
entry, so each extra one would be a way back to the page. A new PIN also stays in memory until the person says they saved it, and
the browser asks before the tab is closed with an unsaved one.

The reviewer session (`src/review/ReviewerSession.tsx`) is also in memory only, and
separate from the case session. It belongs to the `/review` page alone, so going to
another page signs the reviewer out.

Without a connection, `/docs`, `/intake`, `/case`, `/review` and the sandbox tabs that need the
API show `OfflineState.tsx` instead. Anything already typed or picked is kept, and
fingerprinting and comparing in `/sandbox` keep working.

On Cloudflare Pages there is deliberately **no top-level `404.html`**: without
one, Pages serves `index.html` for unknown paths (SPA mode) and the app shows
its own not-found page. `nginx.conf` does the same for Docker.

## How the files fit together

| File | What it does |
|---|---|
| `src/lib/pdq.ts` | The hash itself: greyscale, blur, shrink to 64 x 64, DCT, 256 bits. Pure maths, no network. |
| `src/lib/hashImage.ts` | Reads the picked file into pixels with an invisible canvas, then calls `pdq.ts`. |
| `src/lib/frames.ts` | Video frames, the rules (experimental): which moments to look at, dropping frames below quality 50 and near-repeats, sharing the 10 places in a case, and the messages. No DOM. |
| `src/lib/video.ts` | Video frames, the browser side: a `<video>` that is never put on the page, drawn on a canvas and hashed by `pdq.ts`. Read through a `blob:` address, never uploaded, and let go at once when stopped or on Quick exit. |
| `src/lib/api.ts` | All the API calls. Photos are never sent, only fingerprints, the intake answers, a case's number and PIN (or ID and key), and the incident details a person saves; for reviewers, their ID, the reviewer key and their decisions. |
| `src/lib/complaint.ts` | The incident details form: checks, character counts, and turning it into the API's `Complaint`. |
| `src/lib/intake.ts` | The `/intake` wizard without its screens: the steps, the request that opens a case, and which calls are left after the PIN is saved. |
| `src/lib/caseInfo.ts` | Reads typed case numbers and PINs, formats countdowns, words for each case status and rejection. |
| `src/lib/attestation.ts` | The good-faith answers in words, for the reviewer console and the printed dossier. |
| `src/lib/quickExit.ts` | Leaving in a hurry: Esc twice, blank the page, forget everything, replace it with a neutral site. |
| `src/lib/safety.ts` | The questions before `/intake`, where each answer leads, and the help links per country. Check the links and phone numbers now and then. |
| `src/lib/notices.ts` | The takedown notices: which laws fit, the templates with their source, version and last-checked date, the checks, and what must never be in a notice. No network. Read the laws again now and then; a lawyer should read the templates before any real use. |
| `src/lib/tracker.ts` | The takedown tracker: each law's clock, the next step when time is up, times in the device's zone, the form's checks, and merging a change into the newest saved list. |
| `src/lib/platforms.ts` | Official reporting links per platform, with the date each was checked, and matching them to the saved details. Check the links now and then. |
| `src/lib/review.ts` | The review queue's bands and reasons in words, reviewer sign-in and rejection checks, and what to say after a decision or a `409`. |
| `src/App.tsx` | Router shell: nav, footer and the routes. |
| `src/pages/` | `Home`, `Intake`, `Case`, `Review`, `Sandbox`, `Docs`, `Privacy`, `NotFound`. |
| `src/case/` | The case pages' parts: `SafetyQuestions.tsx` (age, country, threats, and the under-18 help page), `BeforeYouBegin.tsx` (the terms in step 1), `ImagesStep.tsx` (with `VideoFrames.tsx` and `useFingerprints.ts`), `DetailsStep.tsx`, `CheckStep.tsx` and `KeyStep.tsx` (steps 2 to 5), `useIntakeDraft.ts` (what was entered so far), `CaseSession.tsx` (in-memory session), `SignIn.tsx`, `Dashboard.tsx`, `ComplaintFields.tsx` (the incident details form, shared by both pages), `ComplaintSection.tsx` (the same on `/case`), `DossierPanel.tsx` (filing dossier), `DossierPrint.tsx` (the same on paper, using `@media print` in `app.css`), `TakedownTab.tsx` (adults only), `PlatformChecklist.tsx`, `NoticePanel.tsx` and `NoticePrint.tsx` (reporting links and takedown notices), `TrackerPanel.tsx` and `useReports.ts` (the takedown tracker), `PinCard.tsx`. |
| `src/review/` | The reviewer console: `ReviewerSession.tsx` (in-memory session), `ReviewerSignIn.tsx`, `Console.tsx` (queue), `CasePanel.tsx` (one case, approve and reject). |
| `src/sandbox/` | The live demo: `Sandbox.tsx` (tabs, pick, fingerprint, check/protect), `DemoPanel.tsx` (protect, watch the webhook, check edited copies), `Withdraw.tsx`, `Compare.tsx`. |
| `src/docs/spec.ts` | The small OpenAPI 3.1 reader behind `/docs`: `$ref`s, type labels, example bodies, curl. |
| `src/components/` | Logo, nav, Quick exit button and safety note, footer, social button, offline state, accordion, tabs, hero backdrop, reveal animation. |
| `src/contact.ts` | The author's profile links shown in the footer. |
| `src/assets/hero-unseen.webp` | The landing page's hero picture. Optional: without it, `HeroBackdrop.tsx` draws the eclipse texture instead. |
| `src/styles/tokens.css` | Colour, type and spacing tokens (monochrome: `#FFFFFF`, `#F5F5F4`, `#141414`). |
| `src/lib/pdq.test.ts` | Tests, including one that the hash equals Meta's reference PDQ code exactly. |
| `vite.config.ts` | Dev server on port 5173 that forwards `/api` and `/health` to the API. |

Fonts (Plus Jakarta Sans) are bundled from `@fontsource-variable`, not loaded
from Google, so the page looks the same offline and no visitor IP goes to a
third party. Animations use `motion` and turn off under the system's
"reduce motion" setting.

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
- Video is **experimental**. Up to 30 moments are looked at, and up to 10 frames kept.
  With a made-up 24-second clip in Chrome, re-encoding (VP9) and halving the size kept
  all 10 frames within 31 bits when the copy was sampled at the same moments. Trimming
  1.7 seconds, cropping 20% or mirroring left none. Matching video properly needs more
  hashes per case and a different rule on the server, like Meta's vPDQ.
- Which videos open depends on the browser. HEVC (many iPhone `.mov` files) often
  doesn't, and the page then suggests screenshots.

Demo only. Use test images. MIT licence.
