import { motion } from "motion/react";
import { useState, type ReactNode } from "react";
import { panelId, tabId, Tabs, type TabDef } from "../components/Tabs";
import { useHealth } from "../health";
import { useObjectUrl } from "../hooks";
import { searchHash, submitHash, type SearchResult, type Submitted } from "../lib/api";
import { hashImageFile, type HashedImage } from "../lib/hashImage";
import { DEFAULT_MAX_DISTANCE } from "../lib/pdq";
import { Compare } from "./Compare";
import { CopyButton } from "./CopyButton";
import { DemoPanel } from "./DemoPanel";
import { ImagePicker } from "./ImagePicker";
import { Withdraw } from "./Withdraw";

type Busy = null | "search" | "submit" | "withdraw";
type TabKey = "protect" | "pipeline" | "withdraw" | "compare";

const TABS: TabDef<TabKey>[] = [
  { id: "protect", label: "Fingerprint & protect" },
  { id: "pipeline", label: "See it work" },
  { id: "withdraw", label: "Withdraw" },
  { id: "compare", label: "Compare offline" },
];
const BASE_ID = "sandbox";

/**
 * The live demo. Every panel stays mounted (inactive ones are hidden), so the picked
 * photo, a new case and a running webhook timeline survive switching tabs.
 * The logic and API calls are the same as the previous single-page app.
 */
export function Sandbox() {
  const { online, apiUp } = useHealth();
  const [tab, setTab] = useState<TabKey>("protect");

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

  const panel = (key: TabKey, children: ReactNode) => (
    <div
      key={key}
      id={panelId(BASE_ID, key)}
      role="tabpanel"
      aria-labelledby={tabId(BASE_ID, key)}
      hidden={tab !== key}
      className="tab-panel"
      tabIndex={0}
    >
      <motion.div initial={false} animate={{ opacity: tab === key ? 1 : 0 }} transition={{ duration: 0.2 }}>
        {children}
      </motion.div>
    </div>
  );

  return (
    <>
      <div className="sandbox-head">
        <div>
          <div className="eyebrow">Live sandbox</div>
          <h2 className="h2">Try it with a test image</h2>
          <p className="lede">
            Everything below talks to the real API. Use test images only, never a real intimate image. Sandbox cases
            expire automatically.
          </p>
        </div>
        <div className="status-pills" role="status">
          <span className={`pill ${online ? "ok" : "warn"}`}>
            <i aria-hidden="true" />
            {online ? "Online" : "Offline: hashing still works"}
          </span>
          <span className={`pill ${apiUp ? "ok" : apiUp === null ? "" : "bad"}`}>
            <i aria-hidden="true" />
            {apiUp === null ? "Checking API…" : apiUp ? "API connected" : "API not reachable"}
          </span>
        </div>
      </div>

      <Tabs base={BASE_ID} label="Sandbox" tabs={TABS} active={tab} onChange={setTab} />

      {panel(
        "protect",
        <div className="panel">
          <div className="step">Fingerprint &amp; protect</div>
          <h3>Protect a photo without sharing it</h3>
          <p className="panel-intro">
            Pick a picture. Your browser turns it into a 64-character fingerprint right here on your device. Only that
            fingerprint is sent to the server, never the photo.
          </p>

          <div className="panel-grid">
            <div>
              <div className="step">Step 1 · Pick a photo</div>
              <ImagePicker
                label={file ? "Pick a different photo" : "Choose or drop a photo"}
                hint="JPEG, PNG or WebP. Test images only."
                previewUrl={previewUrl}
                busy={hashing}
                onPick={pick}
              />
              {hashError && <p className="error">{hashError}</p>}
            </div>

            <div>
              <div className="step">Step 2 · Its fingerprint</div>
              {hashed ? (
                <div className="fingerprint">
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
                      <dd className={hashed.quality < 50 ? "warn-text" : undefined}>{hashed.quality} / 100</dd>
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
              ) : (
                <div className="fingerprint-empty">
                  <span>{hashing ? "Making the fingerprint…" : "The fingerprint appears here."}</span>
                  <small>It's made in your browser. Nothing is uploaded.</small>
                </div>
              )}
            </div>
          </div>

          {hashed && (
            <div style={{ marginTop: 36, borderTop: "1px solid var(--line)", paddingTop: 28 }}>
              <div className="step">Step 3 · Check it or protect it</div>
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
                        Found {search.matches.length} saved{" "}
                        {search.matches.length === 1 ? "fingerprint" : "fingerprints"} that look the same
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
                  <div className="row" style={{ marginTop: 16 }}>
                    <button type="button" className="btn small" onClick={() => setTab("withdraw")}>
                      Withdraw it later
                    </button>
                    <button type="button" className="btn small" onClick={() => setTab("pipeline")}>
                      Watch a platform block it
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}
        </div>,
      )}

      {panel("pipeline", <DemoPanel photo={hashed ? file : null} />)}

      {panel(
        "withdraw",
        <Withdraw initialCase={submitted} onWithdrawn={(id) => submitted?.case_id === id && setSubmitted(null)} />,
      )}

      {panel("compare", <Compare />)}
    </>
  );
}
