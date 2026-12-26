import { useEffect, useId, useMemo, useRef, useState, type FormEvent, type ReactNode } from "react";
import { ApiError, saveMyComplaint, type Complaint, type ComplaintCategory, type SavedComplaint } from "../lib/api";
import { isFinal } from "../lib/caseInfo";
import {
  CATEGORIES,
  categoryLabel,
  charCount,
  check,
  MAX_ITEMS,
  MAX_NARRATIVE,
  MIN_PORTAL_NARRATIVE,
  newPlatform,
  newUrl,
  sameContent,
  toForm,
  type ComplaintForm,
  type PlatformRow,
} from "../lib/complaint";
import { CopyButton } from "../sandbox/CopyButton";
import { errorText, useCaseSession } from "./CaseSession";
import type { ComplaintState } from "./useComplaint";

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function ComplaintSection({
  caseId,
  status,
  complaint,
  onEnded,
}: {
  caseId: string;
  status: string;
  complaint: ComplaintState;
  /** The API says the case can't be changed any more. */
  onEnded: () => void;
}) {
  const { complaintDraft, setComplaintDraft } = useCaseSession();
  const { saved, loading, error, reload } = complaint;
  const final = isFinal(status);
  const draft = complaintDraft?.caseId === caseId ? complaintDraft : null;

  // Someone signed in to a different case: what was typed for the other one goes.
  useEffect(() => {
    if (complaintDraft && complaintDraft.caseId !== caseId) setComplaintDraft(null);
  }, [complaintDraft, caseId, setComplaintDraft]);

  return (
    <div className="panel">
      <div className="step">Your complaint</div>
      <h2 className="panel-title">Incident &amp; complaint details</h2>
      <p className="panel-intro">
        {final
          ? "This case has ended, so its details can be read but not changed."
          : "Write down what happened, in your own words and at your own pace. You can change it until the case ends."}
      </p>
      <p className="notice">
        Encrypted with AES-256-GCM before storage. Never logged in plaintext.
        {!final && " Saved details stay stored in this encrypted form, even if you withdraw the case."}
      </p>
      {loading && !saved ? (
        <p className="muted complaint-state" role="status">
          Loading your details…
        </p>
      ) : error && !saved ? (
        <>
          <p className="error" role="alert">
            {error}
          </p>
          <div className="row complaint-state">
            <button type="button" className="btn" onClick={reload}>
              Try again
            </button>
          </div>
        </>
      ) : final ? (
        <>
          {draft?.dirty && (
            <div className="notice bad">
              <p>The case ended before your last changes were saved, so they aren't part of it.</p>
              {draft.form.narrative.trim() && (
                <div className="row complaint-state">
                  <CopyButton text={draft.form.narrative} label="Copy the unsaved text" />
                </div>
              )}
            </div>
          )}
          {saved ? <ReadOnly saved={saved} /> : <p className="muted complaint-state">No details were saved for this case.</p>}
        </>
      ) : (
        <Editor caseId={caseId} complaint={complaint} onEnded={onEnded} />
      )}
    </div>
  );
}

function Editor({ caseId, complaint, onEnded }: { caseId: string; complaint: ComplaintState; onEnded: () => void }) {
  const { withToken, complaintDraft, setComplaintDraft } = useCaseSession();
  const { saved, setSaved } = complaint;
  const baseline = useMemo(() => toForm(saved?.complaint ?? null), [saved]);
  const draft = complaintDraft?.caseId === caseId ? complaintDraft : null;
  const form = draft?.form ?? baseline;
  const dirty = draft?.dirty === true;

  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  // Mistakes are pointed out from the first try at saving, and then as they are fixed.
  const [attempts, setAttempts] = useState(0);
  const errors = attempts > 0 ? (check(form).errors ?? {}) : {};
  const formRef = useRef<HTMLFormElement>(null);
  useEffect(() => {
    if (attempts > 0) formRef.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus();
  }, [attempts]);

  function change(next: Partial<ComplaintForm>) {
    const merged = { ...form, ...next };
    setMsg(null);
    setComplaintDraft({ caseId, form: merged, dirty: !sameContent(merged, baseline) });
  }
  const setPlatform = (id: number, next: Partial<PlatformRow>) =>
    change({ platforms: form.platforms.map((p) => (p.id === id ? { ...p, ...next } : p)) });

  async function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (busy) return;
    const result = check(form);
    if (!result.complaint) {
      setAttempts((n) => n + 1);
      setMsg(null);
      return;
    }
    const sent = result.complaint;
    setBusy(true);
    setMsg(null);
    try {
      const receipt = await withToken((token) => saveMyComplaint(token, sent));
      setSaved({ complaint: sent, created_at: receipt.created_at, updated_at: receipt.updated_at });
      setComplaintDraft(null);
      setAttempts(0);
      setMsg({ ok: true, text: "Saved and encrypted. Your filing dossier can use it now." });
    } catch (err) {
      setMsg({ ok: false, text: errorText(err) });
      if (err instanceof ApiError && err.status === 409) onEnded();
    } finally {
      setBusy(false);
    }
  }

  const length = charCount(form.narrative);
  const tooLong = length > MAX_NARRATIVE;
  const problems = Object.keys(errors).length;

  return (
    <form ref={formRef} className="complaint" onSubmit={onSubmit} noValidate autoComplete="off">
      <fieldset className="plain" disabled={busy}>
        <section>
          <h3>What happened</h3>
          <Field label="Category" error={errors.category}>
            {(a) => (
              <select
                {...a}
                required
                value={form.category}
                onChange={(e) => change({ category: e.target.value as ComplaintCategory | "" })}
              >
                <option value="">Choose one</option>
                {CATEGORIES.map((c) => (
                  <option key={c.value} value={c.value}>
                    {c.label}
                  </option>
                ))}
              </select>
            )}
          </Field>
          <Text
            label="Sub-category"
            optional
            hint="More detail in a few words, for example “threats over chat”."
            value={form.subCategory}
            onChange={(subCategory) => change({ subCategory })}
            error={errors.subCategory}
          />
          <Text
            label="Approximate date and time"
            type="datetime-local"
            required
            hint="Your best guess is fine. It uses the time zone of this device."
            value={form.incidentAt}
            onChange={(incidentAt) => change({ incidentAt })}
            error={errors.incidentAt}
          />
          <Text
            label="Reason for a delay in reporting"
            optional
            rows={2}
            hint="Only if some time has passed. Up to 500 characters."
            value={form.delayReason}
            onChange={(delayReason) => change({ delayReason })}
            error={errors.delayReason}
          />
          <Field
            label="What happened, in your own words"
            hint={
              length > 0 && length < MIN_PORTAL_NARRATIVE
                ? `Under ${MIN_PORTAL_NARRATIVE} characters, the filing dossier adds sentences with facts from your case.`
                : "Any language. Say what happened, in what order, and what was asked of you."
            }
            error={
              errors.narrative ??
              (tooLong ? `That's ${length - MAX_NARRATIVE} characters too many. Nothing is cut; please shorten it.` : undefined)
            }
            aside={
              <span className={`counter${tooLong ? " over" : ""}`}>
                {length} / {MAX_NARRATIVE}
              </span>
            }
          >
            {(a) => (
              <textarea
                {...a}
                required
                rows={10}
                value={form.narrative}
                onChange={(e) => change({ narrative: e.target.value })}
              />
            )}
          </Field>
        </section>

        <section>
          <h3>Where it happened online</h3>
          <p className="note">Optional. The apps or websites, and links to the profiles or posts if you have them.</p>
          {form.platforms.map((p, i) => (
            <fieldset key={p.id} className="platform">
              <legend className="sr-only">Platform {i + 1}</legend>
              <Text
                label={`Platform ${i + 1}`}
                placeholder="Instagram, WhatsApp, a website…"
                value={p.name}
                onChange={(name) => setPlatform(p.id, { name })}
                error={errors[`platform-${p.id}`]}
              />
              {p.urls.map((u, j) => (
                <div className="url-row" key={u.id}>
                  <Text
                    label={`Link ${j + 1}`}
                    type="url"
                    placeholder="https://"
                    value={u.value}
                    onChange={(value) =>
                      setPlatform(p.id, { urls: p.urls.map((x) => (x.id === u.id ? { ...x, value } : x)) })
                    }
                    error={errors[`url-${u.id}`]}
                  />
                  <button
                    type="button"
                    className="btn small"
                    aria-label={`Remove link ${j + 1} of platform ${i + 1}`}
                    onClick={() => setPlatform(p.id, { urls: p.urls.filter((x) => x.id !== u.id) })}
                  >
                    Remove
                  </button>
                </div>
              ))}
              <div className="row">
                {p.urls.length < MAX_ITEMS && (
                  <button
                    type="button"
                    className="btn small"
                    aria-label={`Add a link to platform ${i + 1}`}
                    onClick={() => setPlatform(p.id, { urls: [...p.urls, newUrl()] })}
                  >
                    Add a link
                  </button>
                )}
                <button
                  type="button"
                  className="btn small danger"
                  aria-label={`Remove platform ${i + 1}`}
                  onClick={() => change({ platforms: form.platforms.filter((x) => x.id !== p.id) })}
                >
                  Remove platform
                </button>
              </div>
            </fieldset>
          ))}
          {errors.platforms && <p className="error">{errors.platforms}</p>}
          {form.platforms.length < MAX_ITEMS && (
            <div className="row complaint-state">
              <button
                type="button"
                className="btn"
                onClick={() => change({ platforms: [...form.platforms, newPlatform()] })}
              >
                Add a platform
              </button>
            </div>
          )}
        </section>

        <section>
          <h3>Where to handle it</h3>
          <label className="choice">
            <input
              type="checkbox"
              checked={form.anonymous}
              onChange={(e) => change({ anonymous: e.target.checked })}
            />
            <span>I want to report without giving my name. The location below is then optional.</span>
          </label>
          <div className="field-pair">
            <Text
              label="State or union territory"
              optional={form.anonymous}
              required={!form.anonymous}
              value={form.state}
              onChange={(state) => change({ state })}
              error={errors.state}
            />
            <Text
              label="District"
              optional={form.anonymous}
              required={!form.anonymous}
              value={form.district}
              onChange={(district) => change({ district })}
              error={errors.district}
            />
          </div>
          <Text
            label="Police station"
            optional
            value={form.policeStation}
            onChange={(policeStation) => change({ policeStation })}
            error={errors.policeStation}
          />
        </section>

        <section>
          <h3>Who did it</h3>
          <p className="note">Optional. Add only what you already know; there's no need to look for more.</p>
          <div className="field-pair">
            <Text
              label="Name"
              optional
              value={form.suspectName}
              onChange={(suspectName) => change({ suspectName })}
              error={errors.suspectName}
            />
            <Text
              label="Usernames"
              optional
              hint="Separate several with commas."
              value={form.suspectHandles}
              onChange={(suspectHandles) => change({ suspectHandles })}
              error={errors.suspectHandles}
            />
            <Text
              label="Phone"
              type="tel"
              optional
              value={form.suspectPhone}
              onChange={(suspectPhone) => change({ suspectPhone })}
              error={errors.suspectPhone}
            />
            <Text
              label="Email"
              optional
              value={form.suspectEmail}
              onChange={(suspectEmail) => change({ suspectEmail })}
              error={errors.suspectEmail}
            />
          </div>
          <Text
            label="Anything else about them"
            optional
            rows={3}
            hint="Up to 500 characters."
            value={form.suspectNotes}
            onChange={(suspectNotes) => change({ suspectNotes })}
            error={errors.suspectNotes}
          />
        </section>

        <div className="row complaint-save">
          <button type="submit" className="btn primary">
            {busy ? "Saving…" : saved ? "Save changes" : "Save details"}
          </button>
          <span className="muted">
            {dirty
              ? "Not saved yet. Your text is only in this tab."
              : saved
                ? `Last saved ${when.format(new Date(saved.updated_at))}`
                : "Nothing saved yet."}
          </span>
        </div>
      </fieldset>
      {problems > 0 && (
        <p className="error" role="alert">
          {problems === 1 ? "One field needs" : `${problems} fields need`} a change before this can be saved.
        </p>
      )}
      {msg && (
        <p className={msg.ok ? "success" : "error"} role={msg.ok ? "status" : "alert"}>
          {msg.text}
        </p>
      )}
    </form>
  );
}

/** What every control gets: labelled by its field, described by hint and error, and kept out of browser helpers. */
interface ControlProps {
  id: string;
  "aria-invalid": boolean;
  "aria-describedby": string | undefined;
  autoComplete: "off";
  /** Some browsers send text to an online spell checker, so it is off. */
  spellCheck: false;
}

function Field({
  label,
  hint,
  error,
  optional,
  aside,
  children,
}: {
  label: string;
  hint?: string;
  error?: string;
  optional?: boolean;
  aside?: ReactNode;
  children: (attributes: ControlProps) => ReactNode;
}) {
  const id = useId();
  const described = [hint && `${id}-hint`, error && `${id}-error`].filter(Boolean).join(" ");
  return (
    <div className="field">
      <div className="field-head">
        <label htmlFor={id}>
          {label}
          {optional && <span className="optional"> (optional)</span>}
        </label>
        {aside}
      </div>
      {children({
        id,
        "aria-invalid": error !== undefined,
        "aria-describedby": described || undefined,
        autoComplete: "off",
        spellCheck: false,
      })}
      {hint && <small id={`${id}-hint`}>{hint}</small>}
      {error && (
        <small id={`${id}-error`} className="field-error">
          {error}
        </small>
      )}
    </div>
  );
}

function Text({
  value,
  onChange,
  type = "text",
  rows,
  placeholder,
  required,
  ...field
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  type?: "text" | "url" | "tel" | "datetime-local";
  /** Set = several lines. */
  rows?: number;
  placeholder?: string;
  required?: boolean;
  hint?: string;
  error?: string;
  optional?: boolean;
}) {
  return (
    <Field {...field}>
      {(a) =>
        rows ? (
          <textarea {...a} rows={rows} value={value} onChange={(e) => onChange(e.target.value)} />
        ) : (
          <input
            {...a}
            type={type}
            value={value}
            placeholder={placeholder}
            required={required}
            onChange={(e) => onChange(e.target.value)}
          />
        )
      }
    </Field>
  );
}

/** The details of a case that has ended. Links are plain text, so nobody opens one by accident. */
function ReadOnly({ saved }: { saved: SavedComplaint }) {
  const c: Complaint = saved.complaint;
  const s = c.suspect;
  return (
    <dl className="complaint-read">
      <Row term="Category">{categoryLabel(c.category)}</Row>
      <Row term="Sub-category">{c.sub_category}</Row>
      <Row term="Date and time">{when.format(new Date(c.incident_at))}</Row>
      <Row term="Reason for the delay">{c.delay_reason}</Row>
      <Row term="What happened">{c.narrative}</Row>
      {c.platforms.map((p, i) => (
        <Row key={i} term={`Platform ${i + 1}`}>
          {[p.platform_name, ...p.profile_or_post_urls].join("\n")}
        </Row>
      ))}
      <Row term="Reported anonymously">{c.anonymous ? "Yes" : "No"}</Row>
      <Row term="Location">
        {c.location && [c.location.police_station, c.location.district, c.location.state].filter(Boolean).join(", ")}
      </Row>
      <Row term="Who did it">
        {s && [s.name, s.handles.join(", "), s.phone, s.email, s.notes].filter(Boolean).join("\n")}
      </Row>
      <Row term="Last saved">{when.format(new Date(saved.updated_at))}</Row>
    </dl>
  );
}

function Row({ term, children }: { term: string; children: ReactNode }) {
  if (!children) return null;
  return (
    <div>
      <dt>{term}</dt>
      <dd>{children}</dd>
    </div>
  );
}
