import { useEffect, useMemo, useRef, useState } from "react";
import {
  checkUploads,
  getDeliveries,
  submitHash,
  withdrawCase,
  type DeliveryEntry,
  type Submitted,
  type UploadCheck,
} from "../lib/api";
import { fileToCanvas } from "../lib/hashImage";
import { DEFAULT_MAX_DISTANCE, hammingDistance } from "../lib/pdq";
import { drawSamplePhoto } from "../lib/samplePhoto";
import { describeDelivery, finished } from "../lib/timeline";
import { makeVariants, type Variant } from "../lib/variants";

type Phase = "idle" | "protecting" | "waitBlock" | "blocked" | "withdrawing" | "waitUnblock" | "unblocked";

const POLL_MS = 1500;
const GIVE_UP_MS = 90_000;

/**
 * The whole pipeline on one card, for someone who has two minutes:
 * protect a photo, watch the signed webhook reach the platform (retries
 * included), see the platform block copies of it, withdraw, see it unblock.
 */
export function DemoPanel({ photo }: { photo: File | null }) {
  const [variants, setVariants] = useState<Variant[] | null>(null);
  const [sourceLabel, setSourceLabel] = useState("");
  const [phase, setPhase] = useState<Phase>("idle");
  const [protectedCase, setProtectedCase] = useState<Submitted | null>(null);
  const [log, setLog] = useState<DeliveryEntry[]>([]);
  const [checks, setChecks] = useState<Record<string, UploadCheck | "checking" | "error">>({});
  const [error, setError] = useState<string | null>(null);
  const waitStarted = useRef(0);

  const original = variants?.[0] ?? null;
  const thumbs = useMemo(() => variants?.map((v) => thumbnail(v.canvas)) ?? [], [variants]);

  async function load(source: "sample" | "photo") {
    setError(null);
    reset();
    try {
      const canvas = source === "photo" && photo ? await fileToCanvas(photo) : drawSamplePhoto();
      setSourceLabel(source === "photo" ? "the photo you picked" : "a sample photo drawn by this page");
      setVariants(await makeVariants(canvas));
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not prepare the picture.");
    }
  }

  function reset() {
    setPhase("idle");
    setProtectedCase(null);
    setLog([]);
    setChecks({});
  }

  async function protect() {
    if (!original) return;
    setError(null);
    setPhase("protecting");
    try {
      const created = await submitHash(original.hash.hex);
      setProtectedCase(created);
      waitStarted.current = Date.now();
      setPhase("waitBlock");
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not protect the photo.");
      setPhase("idle");
    }
  }

  async function withdraw() {
    if (!protectedCase) return;
    setError(null);
    setPhase("withdrawing");
    try {
      await withdrawCase(protectedCase.case_id, protectedCase.secret_key);
      waitStarted.current = Date.now();
      setPhase("waitUnblock");
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not withdraw.");
      setPhase("blocked");
    }
  }

  async function uploadAll(list: Variant[]) {
    setChecks(Object.fromEntries(list.map((v) => [v.id, "checking" as const])));
    try {
      const results = await checkUploads(list.map((v) => v.hash.hex));
      setChecks(Object.fromEntries(list.map((v, i) => [v.id, results[i] ?? "error"])));
    } catch (e) {
      setChecks(Object.fromEntries(list.map((v) => [v.id, "error" as const])));
      setError(e instanceof Error ? e.message : "The platform check failed.");
    }
  }

  // While a webhook is on its way, ask the API every 1.5 s what happened to it.
  useEffect(() => {
    if (!protectedCase || (phase !== "waitBlock" && phase !== "waitUnblock")) return;
    const event = phase === "waitBlock" ? "hash.added" : "hash.removed";
    let alive = true;
    const tick = async () => {
      try {
        const entries = await getDeliveries(protectedCase.case_id);
        if (!alive) return;
        setLog(entries);
        const done = finished(entries, event);
        if (done === "delivered") {
          setPhase(event === "hash.added" ? "blocked" : "unblocked");
          if (variants) void uploadAll(variants);
        } else if (done === "failed") {
          setError("The worker gave up delivering the webhook. See the timeline for why.");
          setPhase(event === "hash.added" ? "idle" : "blocked");
        } else if (Date.now() - waitStarted.current > GIVE_UP_MS) {
          setError("No delivery after 90 seconds. Is the worker running?");
        }
      } catch {
        // A missed poll is fine; the next one will catch up.
      }
    };
    void tick();
    const timer = setInterval(tick, POLL_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [phase, protectedCase]);

  const busy = phase === "protecting" || phase === "withdrawing" || phase === "waitBlock" || phase === "waitUnblock";

  return (
    <div className="panel demo">
      <div className="step">End to end</div>
      <h3>Protect a photo, then watch the platform block it</h3>
      <p className="panel-intro">
        This runs the whole system: the API saves the fingerprint, a worker sends a signed webhook to a pretend social
        network (which fails 20% of the time on purpose, so you can watch retries), and the network then checks
        uploads against its blocklist. Only fingerprints travel. Demo cases expire after 24 hours.
      </p>

      <div className="row demo-start">
        <button type="button" className="btn primary" onClick={() => load("sample")} disabled={busy}>
          Use a sample photo
        </button>
        {photo && (
          <button type="button" className="btn" onClick={() => load("photo")} disabled={busy}>
            Use the photo I picked
          </button>
        )}
      </div>

      {variants && original && (
        <>
          <ol className="demo-steps">
            <li className={phase === "idle" || phase === "protecting" ? "current" : "done"}>
              <div className="row">
                <img className="demo-thumb" src={thumbs[0]} alt={`The picture being protected: ${sourceLabel}`} />
                <div>
                  <strong>1. Protect it</strong>
                  <p className="note">
                    Using {sourceLabel}. Fingerprint <code>{original.hash.hex.slice(0, 16)}…</code>
                  </p>
                  {phase === "idle" || phase === "protecting" ? (
                    <button type="button" className="btn primary" onClick={protect} disabled={phase === "protecting"}>
                      {phase === "protecting" ? "Saving…" : "Protect this photo"}
                    </button>
                  ) : (
                    <p className="note">
                      Case <code>{protectedCase?.case_id}</code>
                    </p>
                  )}
                </div>
              </div>
            </li>

            {protectedCase && (
              <li className={phase === "waitBlock" || phase === "waitUnblock" ? "current" : "done"}>
                <strong>2. Webhook to the platform</strong>
                <ul className="timeline" aria-live="polite">
                  {log.map((e, i) => (
                    <li key={i} className={`t-${e.stage}`}>
                      <time>{new Date(e.at).toLocaleTimeString()}</time>
                      <span>{describeDelivery(e)}</span>
                    </li>
                  ))}
                  {busy && <li className="t-waiting">Waiting for the worker…</li>}
                </ul>
              </li>
            )}

            {Object.keys(checks).length > 0 && (
              <li className="done">
                <strong>3. Someone uploads copies to the platform</strong>
                <p className="note">
                  The platform blocks an upload when its fingerprint is within {DEFAULT_MAX_DISTANCE} of 256 bits of a
                  blocked one.
                </p>
                <div className="variants">
                  {variants.map((v, i) => {
                    const c = checks[v.id];
                    const distance = hammingDistance(original.hash.hex, v.hash.hex);
                    return (
                      <figure key={v.id} className="variant">
                        <img src={thumbs[i]} alt={v.label} />
                        <figcaption>
                          <span>{v.label}</span>
                          <small>{distance} bits differ</small>
                          {c === "checking" || c === undefined ? (
                            <b className="verdict">Checking…</b>
                          ) : c === "error" ? (
                            <b className="verdict bad">Check failed</b>
                          ) : (
                            <b className={`verdict ${c.blocked ? "blocked" : "allowed"}`}>
                              {c.blocked ? "Blocked" : "Allowed"}
                            </b>
                          )}
                        </figcaption>
                      </figure>
                    );
                  })}
                </div>
                {phase === "blocked" && (
                  <p className="note">
                    Crops and mirror images get through: PDQ fingerprints change too much for them. That's a known limit
                    of this kind of hashing, shown here on purpose.
                  </p>
                )}
              </li>
            )}

            {(phase === "blocked" || phase === "withdrawing") && (
              <li className="current">
                <strong>4. Changed your mind?</strong>
                <p className="note">Withdrawing sends an "unblock" webhook. Then the same uploads are allowed.</p>
                <button type="button" className="btn danger" onClick={withdraw} disabled={phase === "withdrawing"}>
                  {phase === "withdrawing" ? "Withdrawing…" : "Withdraw the case"}
                </button>
              </li>
            )}

            {phase === "unblocked" && (
              <li className="done">
                <strong>Done.</strong>
                <p className="note">The case is withdrawn and the platform has unblocked every copy.</p>
                <button type="button" className="btn" onClick={reset}>
                  Run it again
                </button>
              </li>
            )}
          </ol>
        </>
      )}
      {error && <p className="error">{error}</p>}
    </div>
  );
}

function thumbnail(canvas: HTMLCanvasElement): string {
  const size = 160;
  const scale = size / Math.max(canvas.width, canvas.height);
  const c = document.createElement("canvas");
  c.width = Math.round(canvas.width * scale);
  c.height = Math.round(canvas.height * scale);
  c.getContext("2d")?.drawImage(canvas, 0, 0, c.width, c.height);
  return c.toDataURL("image/jpeg", 0.8);
}
