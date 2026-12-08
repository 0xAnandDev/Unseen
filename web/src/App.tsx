import { useState, type FormEvent } from "react";
import { CopyButton } from "./components/CopyButton";
import { DemoPanel } from "./components/DemoPanel";
import { ImagePicker } from "./components/ImagePicker";
import { useApiHealth, useObjectUrl, useOnline } from "./hooks";
import { searchHash, submitHash, withdrawCase, type SearchResult, type Submitted } from "./lib/api";
import { hashImageFile, type HashedImage } from "./lib/hashImage";
import { DEFAULT_MAX_DISTANCE, hammingDistance } from "./lib/pdq";

type Busy = null | "search" | "submit" | "withdraw";

export default function App() {
  const online = useOnline();
  const apiUp = useApiHealth();

  const [file, setFile] = useState<File | null>(null);
  const previewUrl = useObjectUrl(file);
  const [hashing, setHashing] = useState(false);
  const [hashed, setHashed] = useState<HashedImage | null>(null);
  const [hashError, setHashError] = useState<string | null>(null);

  const [maxDistance, setMaxDistance] = useState(DEFAULT_MAX_DISTANCE);
  const [busy, setBusy] = useState<Busy>(null);
  const [apiError, setApiError] = useState<string | null>(null);
  const [search, setSearch] = useState<SearchResult | null>(null);
  const [submitted, setSubmitted] = useState<Submitted | null>(null);

  async function pick(f: File) {
    setFile(f);
    setHashed(null);
    setHashError(null);
    setSearch(null);
    setSubmitted(null);
    setApiError(null);
    setHashing(true);
    try {
      setHashed(await hashImageFile(f));
    } catch (e) {
      setHashError(e instanceof Error ? e.message : "Could not hash that image.");
    } finally {
      setHashing(false);
    }
  }

  async function run(kind: Exclude<Busy, null>, action: () => Promise<void>) {
    setBusy(kind);
    setApiError(null);
    try {
      await action();
    } catch (e) {
      setApiError(e instanceof Error ? e.message : "Something went wrong.");
    } finally {
      setBusy(null);
    }
  }

  const onSearch = () =>
    hashed && run("search", async () => setSearch(await searchHash(hashed.hex, maxDistance)));

  const onSubmit = () =>
    hashed &&
    run("submit", async () => {
      setSubmitted(await submitHash(hashed.hex));
      setSearch(null);
    });

  return (
    <div className="wrap">
      <header>
        <div className="logo">UNSEEN ⌀</div>
        <h1>Protect a photo without sharing it</h1>
        <p className="lede">
          Pick a picture. Your browser turns it into a 64-character fingerprint right here on your device.
          Only that fingerprint is sent to the server, never the photo.
        </p>
        <div className="pills" role="status">
          <span className={`pill ${online ? "ok" : "warn"}`}>
            {online ? "Online" : "Offline: hashing still works"}
          </span>
          <span className={`pill ${apiUp ? "ok" : apiUp === null ? "" : "bad"}`}>
            {apiUp === null ? "Checking API…" : apiUp ? "API connected" : "API not reachable"}
          </span>
        </div>
      </header>

      {/* ---------- Step 1 + 2: pick and hash ---------- */}
      <section>
        <div className="step">Step 1</div>
        <h2>Pick a photo</h2>
        <ImagePicker
          label={file ? "Pick a different photo" : "Choose or drop a photo"}
          hint="JPEG, PNG or WebP. Use test images only: this is a demo."
          previewUrl={previewUrl}
          busy={hashing}
          onPick={pick}
        />
        {hashError && <p className="error">{hashError}</p>}

        {hashed && (
          <div className="fingerprint">
            <div className="step">Step 2</div>
            <h2>Its fingerprint</h2>
            <code className="hash" aria-label="Perceptual hash">
              {hashed.hex.match(/.{16}/g)?.map((chunk, i) => (
                <span key={i}>{chunk}</span>
              ))}
            </code>
            <div className="hash-actions">
              <CopyButton text={hashed.hex} label="Copy hash" />
            </div>
            <dl className="facts">
              <div>
                <dt>Made on this device in</dt>
                <dd>{hashed.ms.toFixed(0)} ms</dd>
              </div>
              <div>
                <dt>Photo bytes uploaded</dt>
                <dd>0</dd>
              </div>
              <div>
                <dt>Quality</dt>
                <dd className={hashed.quality < 50 ? "warn-text" : undefined}>
                  {hashed.quality} / 100
                </dd>
              </div>
            </dl>
            {hashed.quality < 50 && (
              <p className="note">
                This picture has very little detail (it may be mostly one colour), so its fingerprint is less
                reliable. Matches may be wrong.
              </p>
            )}
            <details className="payload">
              <summary>What leaves your device</summary>
              <pre>{JSON.stringify({ hash: hashed.hex }, null, 2)}</pre>
              <p className="note">
                That is the whole request body. Open your browser's DevTools, Network tab, to check it yourself.
              </p>
            </details>
          </div>
        )}
      </section>

      {/* ---------- Step 3: talk to the API ---------- */}
      {hashed && (
        <section>
          <div className="step">Step 3</div>
          <h2>Check it or protect it</h2>
          <label className="slider">
            <span>
              Match if at most <b>{maxDistance}</b> of 256 bits differ
              {maxDistance === DEFAULT_MAX_DISTANCE && <small> (recommended)</small>}
            </span>
            <input
              type="range"
              min={0}
              max={64}
              value={maxDistance}
              onChange={(e) => setMaxDistance(Number(e.target.value))}
            />
          </label>
          <div className="row">
            <button type="button" className="btn" onClick={onSearch} disabled={busy !== null}>
              {busy === "search" ? "Checking…" : "Check for matches"}
            </button>
            <button type="button" className="btn primary" onClick={onSubmit} disabled={busy !== null}>
              {busy === "submit" ? "Saving…" : "Protect this photo"}
            </button>
          </div>
          {apiError && <p className="error">{apiError}</p>}

          {search && (
            <div className={`result ${search.matched ? "match" : "nomatch"}`}>
              {search.matched ? (
                <>
                  <strong>
                    Found {search.matches.length} saved {search.matches.length === 1 ? "fingerprint" : "fingerprints"}{" "}
                    that look the same
                  </strong>
                  <ul>
                    {search.matches.map((m) => (
                      <li key={m.case_id}>
                        <code>{m.case_id}</code>
                        <span>{m.distance === 0 ? "identical" : `${m.distance} bits differ`}</span>
                      </li>
                    ))}
                  </ul>
                </>
              ) : (
                <strong>No saved fingerprint is within {search.max_distance} bits of this one.</strong>
              )}
            </div>
          )}

          {submitted && (
            <div className="case">
              <strong>Your photo is protected. Save these two values now.</strong>
              <p className="note">
                The secret key is shown only once. The server keeps only a scrambled copy of it, so it can't show it
                again. You need both to withdraw the case.
              </p>
              <div className="kv">
                <span>Case ID</span>
                <code>{submitted.case_id}</code>
                <CopyButton text={submitted.case_id} />
              </div>
              <div className="kv">
                <span>Secret key</span>
                <code>{submitted.secret_key}</code>
                <CopyButton text={submitted.secret_key} />
              </div>
            </div>
          )}
        </section>
      )}

      <DemoPanel photo={hashed ? file : null} />

      <Withdraw initialCase={submitted} onWithdrawn={(id) => submitted?.case_id === id && setSubmitted(null)} />
      <Compare />

      <footer>
        Portfolio demo of privacy-preserving image matching. Not connected to any real platform. Use test images only. MIT licence.
      </footer>
    </div>
  );
}

/** Withdraw a case with its ID and secret key (DELETE /api/hashes/{case_id}). */
function Withdraw({
  initialCase,
  onWithdrawn,
}: {
  initialCase: Submitted | null;
  onWithdrawn: (caseId: string) => void;
}) {
  const [caseId, setCaseId] = useState("");
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  async function onSubmit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setMsg(null);
    try {
      await withdrawCase(caseId, key);
      onWithdrawn(caseId.trim());
      setMsg({ ok: true, text: "Case withdrawn. Its fingerprint has been deleted from the server." });
      setCaseId("");
      setKey("");
    } catch (err) {
      setMsg({ ok: false, text: err instanceof Error ? err.message : "Could not withdraw the case." });
    } finally {
      setBusy(false);
    }
  }

  return (
    <section>
      <div className="step">Changed your mind?</div>
      <h2>Withdraw a case</h2>
      <form className="withdraw" onSubmit={onSubmit}>
        <label>
          <span>Case ID</span>
          <input value={caseId} onChange={(e) => setCaseId(e.target.value)} required spellCheck={false} />
        </label>
        <label>
          <span>Secret key</span>
          <input
            value={key}
            onChange={(e) => setKey(e.target.value)}
            required
            spellCheck={false}
            autoComplete="off"
          />
        </label>
        <div className="row">
          <button type="submit" className="btn danger" disabled={busy}>
            {busy ? "Withdrawing…" : "Withdraw"}
          </button>
          {initialCase && (
            <button
              type="button"
              className="btn ghost"
              onClick={() => {
                setCaseId(initialCase.case_id);
                setKey(initialCase.secret_key);
              }}
            >
              Fill in the case I just made
            </button>
          )}
        </div>
      </form>
      {msg && <p className={msg.ok ? "success" : "error"}>{msg.text}</p>}
    </section>
  );
}

/** Hash two photos locally and show how far apart they are. No server involved. */
function Compare() {
  const [a, setA] = useState<{ file: File; hash: HashedImage } | null>(null);
  const [b, setB] = useState<{ file: File; hash: HashedImage } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const urlA = useObjectUrl(a?.file ?? null);
  const urlB = useObjectUrl(b?.file ?? null);

  const load = (set: typeof setA) => async (file: File) => {
    setError(null);
    try {
      set({ file, hash: await hashImageFile(file) });
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not hash that image.");
    }
  };

  const distance = a && b ? hammingDistance(a.hash.hex, b.hash.hex) : null;

  return (
    <section>
      <div className="step">Try it offline</div>
      <h2>Compare two photos</h2>
      <p className="note">
        Turn off Wi-Fi, then pick a photo and an edited copy (smaller, re-saved as JPEG, brighter, black and white).
        The fingerprints are still made and compared, which shows the work happens on your device. Crops, mirroring
        and rotation change the fingerprint a lot, so those copies won't match.
      </p>
      <div className="compare">
        <ImagePicker compact label="Photo A" previewUrl={urlA} onPick={load(setA)} />
        <ImagePicker compact label="Photo B" previewUrl={urlB} onPick={load(setB)} />
      </div>
      {error && <p className="error">{error}</p>}
      {distance !== null && (
        <div className={`result ${distance <= DEFAULT_MAX_DISTANCE ? "match" : "nomatch"}`}>
          <strong>
            {distance} of 256 bits differ:{" "}
            {distance <= DEFAULT_MAX_DISTANCE ? "same picture" : distance < 90 ? "probably different" : "different pictures"}
          </strong>
          <div className="meter" aria-hidden="true">
            <i style={{ width: `${Math.min(100, (distance / 128) * 100)}%` }} />
            <b style={{ left: `${(DEFAULT_MAX_DISTANCE / 128) * 100}%` }} />
          </div>
          <small>Unrelated photos usually land near 128. The line marks the match threshold ({DEFAULT_MAX_DISTANCE}).</small>
        </div>
      )}
    </section>
  );
}
