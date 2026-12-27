import { useId, type ReactNode } from "react";
import type { Complaint, ComplaintCategory } from "../lib/api";
import {
  CATEGORIES,
  categoryLabel,
  charCount,
  MAX_ITEMS,
  MAX_NARRATIVE,
  MIN_PORTAL_NARRATIVE,
  newPlatform,
  newUrl,
  type ComplaintForm,
  type FormErrors,
  type PlatformRow,
} from "../lib/complaint";

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

/** The incident details, on /intake and on /case. Goes inside a `form.complaint`, which has the buttons. */
export function ComplaintFields({
  form,
  errors,
  onChange: change,
}: {
  form: ComplaintForm;
  errors: FormErrors;
  onChange: (next: Partial<ComplaintForm>) => void;
}) {
  const setPlatform = (id: number, next: Partial<PlatformRow>) =>
    change({ platforms: form.platforms.map((p) => (p.id === id ? { ...p, ...next } : p)) });
  const length = charCount(form.narrative);
  const tooLong = length > MAX_NARRATIVE;

  return (
    <>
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
    </>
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

export function Field({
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

export function Text({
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
  type?: "text" | "email" | "url" | "tel" | "datetime-local";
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

/** Saved or typed details, to read. Links are plain text, so nobody opens one by accident. */
export function ComplaintRead({ complaint: c, savedAt }: { complaint: Complaint; savedAt?: string }) {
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
      <Row term="Last saved">{savedAt && when.format(new Date(savedAt))}</Row>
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
