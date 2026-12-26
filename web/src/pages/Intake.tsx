import { useEffect, useRef, useState, type FormEvent } from "react";
import { Link, useNavigate } from "react-router";
import { errorText, useCaseSession } from "../case/CaseSession";
import { BeforeYouBegin } from "../case/BeforeYouBegin";
import { PinCard } from "../case/PinCard";
import { SafetyQuestions, Under18Help } from "../case/SafetyQuestions";
import { Choice } from "../components/Choice";
import { HelplineStrip } from "../components/HelplineStrip";
import { NetworkOnly } from "../components/OfflineState";
import { SafetyNote } from "../components/QuickExit";
import { Reveal } from "../components/Reveal";
import {
  ATTESTATION_VERSION,
  MAX_HASHES_PER_CASE,
  openCase,
  startCaseSession,
  type NewCase,
} from "../lib/api";
import { hashImageFile, type HashedImage } from "../lib/hashImage";
import { NO_ANSWERS, nextStep, type SafetyAnswers } from "../lib/safety";
import { usePageMeta } from "../meta";
import { ImagePicker } from "../sandbox/ImagePicker";

interface Item {
  id: number;
  name: string;
  /** A blob: URL for the thumbnail, only readable on this device. */
  url: string;
  hashed: HashedImage | null;
  error: string | null;
}

type Shared = "yes" | "no" | "";
type Step = "questions" | "under-18-help" | "terms" | "form";

export default function Intake() {
  usePageMeta(
    "File a case · Unseen",
    "Open a case without uploading anything. Your images are fingerprinted on your device and only the fingerprints are sent.",
  );
  const { oneTimePin } = useCaseSession();
  // Asked on every visit. Kept in memory like everything else on this page, and not in
  // the address or the browser's history, so there are no extra steps to go Back to.
  const [step, setStep] = useState<Step>("questions");
  const [answers, setAnswers] = useState<SafetyAnswers>(NO_ANSWERS);
  const section = useRef<HTMLElement>(null);
  // The button that was pressed is gone, so move focus and view to the new step.
  const shown = useRef(step);
  useEffect(() => {
    if (shown.current === step) return;
    shown.current = step;
    if (step !== "under-18-help") section.current?.focus({ preventScroll: true }); // that one focuses its heading
    section.current?.scrollIntoView({ block: "start" });
  }, [step]);
  return (
    <>
      <header className="page-head">
        <div className="container">
          <Reveal>
            <div className="eyebrow">File a case</div>
            <h1 className="display">Open a case. Keep your photos.</h1>
            <p className="lede">
              Your browser turns each image into a fingerprint on this device. We receive the fingerprints and your
              answers below, never the images, your name or your email.
            </p>
          </Reveal>
        </div>
      </header>
      <HelplineStrip />
      <section className="section band case-section" ref={section} tabIndex={-1} aria-label="File a case">
        <div className="container narrow">
          <SafetyNote />
          {oneTimePin ? (
            <Opened />
          ) : step === "questions" ? (
            <SafetyQuestions
              answers={answers}
              onChange={setAnswers}
              onContinue={() => setStep(nextStep(answers) === "continue" ? "terms" : "under-18-help")}
            />
          ) : step === "under-18-help" ? (
            <Under18Help answers={answers} onBack={() => setStep("questions")} />
          ) : (
            <NetworkOnly>
              {step === "form" ? (
                <IntakeForm threat={answers.threat === "yes"} />
              ) : (
                <BeforeYouBegin onAgree={() => setStep("form")} />
              )}
            </NetworkOnly>
          )}
        </div>
      </section>
    </>
  );
}

/** After opening a case (or changing a PIN): the one-time values and a way straight in. */
function Opened() {
  const { oneTimePin, session, start } = useCaseSession();
  const navigate = useNavigate();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!oneTimePin) return null;

  async function signIn(caseNumber: string, pin: string) {
    setBusy(true);
    setError(null);
    try {
      start(await startCaseSession(caseNumber, pin));
      navigate("/case", { replace: true }); // one Back step less, for Quick exit
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  }

  return (
    <div className="panel">
      <PinCard>
        {oneTimePin.kind === "rotated" && session ? (
          <Link to="/case" className="btn primary">
            Back to my case
          </Link>
        ) : (
          <button
            type="button"
            className="btn primary"
            disabled={busy}
            onClick={() => signIn(oneTimePin.caseNumber, oneTimePin.pin)}
          >
            {busy ? "Signing in…" : "Sign in to my case"}
          </button>
        )}
      </PinCard>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {oneTimePin.kind === "opened" && (
        <p className="note">
          One step is left: nobody reviews your case until you sign in and choose <b>Submit for review</b>.
        </p>
      )}
    </div>
  );
}

/** Only reached after a clear "no" to the under-18 question. */
function IntakeForm({ threat }: { threat: boolean }) {
  const { setOneTimePin } = useCaseSession();
  const { items, add, remove, notice, hashing } = useFingerprints();

  const [depicted, setDepicted] = useState(false);
  const [intimate, setIntimate] = useState(false);
  const [goodFaith, setGoodFaith] = useState(false);
  const [shared, setShared] = useState<Shared>("");

  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Two pictures can have the same fingerprint, for example a photo and its copy.
  const hashes = [...new Set(items.flatMap((i) => (i.hashed ? [i.hashed.hex] : [])))];
  const failed = items.filter((i) => i.error).length;

  const request: NewCase = {
    attestation: {
      version: ATTESTATION_VERSION,
      is_depicted_or_authorized: depicted,
      is_over_18_when_taken: true,
      content_is_intimate: intimate,
      shared_without_consent: shared === "yes",
      active_threat: threat,
      good_faith: goodFaith,
    },
    hashes,
  };

  async function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (busy || hashing || hashes.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      const created = await openCase(request);
      setOneTimePin({ kind: "opened", caseNumber: created.case_number, pin: created.recovery_pin });
    } catch (err) {
      setError(errorText(err));
      setBusy(false);
    }
  }

  return (
    <form onSubmit={onSubmit}>
      <div className="panel">
        <div className="step">Step 1 · Your images</div>
        <h2 className="panel-title">Fingerprint your images on this device</h2>
        <p className="panel-intro">
          Add up to {MAX_HASHES_PER_CASE} images. This site is a demo, so use test images only, never a real intimate
          image.
        </p>
        <div className="intake-picker">
          <ImagePicker
            label={items.length > 0 ? "Add more images" : "Choose or drop images"}
            hint="JPEG, PNG or WebP. They stay on your device."
            previewUrl={null}
            busy={hashing}
            multiple
            onPick={add}
          />
        </div>
        {notice && (
          <p className="error" role="alert">
            {notice}
          </p>
        )}
        {items.length > 0 && (
          <ul className="fp-list" aria-label="Your images">
            {items.map((item) => (
              <li key={item.id}>
                <img src={item.url} alt="" />
                <div className="fp-body">
                  <strong>{item.name}</strong>
                  {item.hashed ? (
                    <code title={item.hashed.hex}>{item.hashed.hex}</code>
                  ) : item.error ? (
                    <span className="error">{item.error} It won't be part of the case.</span>
                  ) : (
                    <span className="muted">Making the fingerprint…</span>
                  )}
                  {item.hashed && item.hashed.quality < 50 && (
                    <span className="warn-text">Very little detail in this image, so matches may be less reliable.</span>
                  )}
                </div>
                <button
                  type="button"
                  className="btn small"
                  onClick={() => remove(item.id)}
                  aria-label={`Remove ${item.name}`}
                >
                  Remove
                </button>
              </li>
            ))}
          </ul>
        )}
        {items.length > 0 && !hashing && (
          <p className="note" role="status">
            {hashes.length === 1 ? "1 fingerprint is" : `${hashes.length} fingerprints are`} ready.
            {items.length - failed > hashes.length && " Images with the same fingerprint count once."} Image bytes
            uploaded: 0.
          </p>
        )}
      </div>

      <div className="panel">
        <div className="step">Step 2 · Your answers</div>
        <h2 className="panel-title">Tell us what happened</h2>
        <fieldset className="choices">
          <legend>Have the images been shared without your consent?</legend>
          <Choice type="radio" name="shared" checked={shared === "yes"} onChange={() => setShared("yes")} required>
            Yes, they have been shared
          </Choice>
          <Choice type="radio" name="shared" checked={shared === "no"} onChange={() => setShared("no")} required>
            Not yet, but someone is threatening to, or I'm worried they will
          </Choice>
        </fieldset>
      </div>

      <div className="panel">
        <div className="step">Step 3 · Good-faith statement</div>
        <h2 className="panel-title">Confirm and open your case</h2>
        <div className="choices">
          <Choice type="checkbox" checked={depicted} onChange={setDepicted} required>
            I am the person shown in these images, or I'm authorised to act for them.
          </Choice>
          <Choice type="checkbox" checked={intimate} onChange={setIntimate} required>
            The images are intimate, and everyone in them was 18 or older when they were taken.
          </Choice>
          <Choice type="checkbox" checked={goodFaith} onChange={setGoodFaith} required>
            I'm reporting in good faith and what I've said here is true.
          </Choice>
        </div>
        <details className="payload">
          <summary>What leaves your device</summary>
          <pre>{JSON.stringify(request, null, 2)}</pre>
          <p className="note">
            That is the whole request body. Open your browser's DevTools, Network tab, to check it yourself.
          </p>
        </details>
        <div className="row intake-submit">
          <button type="submit" className="btn primary" disabled={busy || hashing || hashes.length === 0}>
            {busy
              ? "Opening your case…"
              : hashes.length > 1
                ? `Open a case with ${hashes.length} fingerprints`
                : "Open a case"}
          </button>
          {hashes.length === 0 && <span className="muted">Add at least one image first.</span>}
        </div>
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
        <p className="note">
          Already have a case? <Link to="/case">Check it here</Link>.
        </p>
      </div>
    </form>
  );
}

/** The picked images and their fingerprints. Hashed one at a time, so ten big photos don't fill the memory. */
function useFingerprints() {
  const [items, setItems] = useState<Item[]>([]);
  const [notice, setNotice] = useState<string | null>(null);
  const nextId = useRef(1);
  const queue = useRef<Promise<void>>(Promise.resolve());
  const urls = useRef(new Map<number, string>());

  // Free the thumbnails when leaving the page.
  useEffect(() => {
    const all = urls.current;
    return () => {
      all.forEach((url) => URL.revokeObjectURL(url));
      all.clear();
    };
  }, []);

  function add(files: File[]) {
    // `urls` holds exactly the images in the list, and is current even between renders.
    const room = MAX_HASHES_PER_CASE - urls.current.size;
    const taken = files.slice(0, Math.max(0, room));
    const skipped = files.length - taken.length;
    setNotice(
      skipped > 0
        ? `A case holds up to ${MAX_HASHES_PER_CASE} images, so ${skipped} ${skipped === 1 ? "was" : "were"} not added.`
        : null,
    );
    for (const file of taken) {
      const id = nextId.current++;
      const url = URL.createObjectURL(file);
      urls.current.set(id, url);
      setItems((list) => [...list, { id, name: file.name, url, hashed: null, error: null }]);
      queue.current = queue.current.then(async () => {
        if (!urls.current.has(id)) return; // removed while waiting
        let result: Partial<Item>;
        try {
          result = { hashed: await hashImageFile(file) };
        } catch (e) {
          result = { error: e instanceof Error ? e.message : "Could not fingerprint that image." };
        }
        setItems((list) => list.map((i) => (i.id === id ? { ...i, ...result } : i)));
      });
    }
  }

  function remove(id: number) {
    const url = urls.current.get(id);
    if (url) URL.revokeObjectURL(url);
    urls.current.delete(id);
    setNotice(null);
    setItems((list) => list.filter((i) => i.id !== id));
  }

  return { items, add, remove, notice, hashing: items.some((i) => !i.hashed && !i.error) };
}
