import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { Choice } from "../components/Choice";
import type { ComplaintSuspect } from "../lib/api";
import {
  buildNotice,
  checkNotice,
  ESAFETY,
  lawsFor,
  MAX_DESCRIPTION,
  NOTICE_COUNTRIES,
  noticeFile,
  noticeText,
  type Law,
  type LawChoice,
  type LawId,
  type Notice,
  type NoticeCountry,
  type NoticeForm,
} from "../lib/notices";
import { PLATFORMS, type SavedPlatform } from "../lib/platforms";
import { saveFile } from "../lib/saveFile";
import { Field, Text } from "./ComplaintFields";
import { NoticePrint } from "./NoticePrint";
import { checkedOn } from "./PlatformChecklist";

const ext = { target: "_blank", rel: "noopener noreferrer" } as const;

/** A saved platform we don't know is listed by its name, because it has no id. */
const optionOf = (s: SavedPlatform) => s.known?.id ?? `saved:${s.name}`;

/**
 * Writes a takedown notice in the browser. This component is given everything it needs and has
 * no way to call the API, so what is typed here can't be sent to Unseen.
 */
export function NoticePanel({
  form,
  onChange,
  saved,
  suspect,
  onLog,
}: {
  form: NoticeForm;
  onChange: (next: NoticeForm) => void;
  saved: SavedPlatform[];
  /** Only to keep these details out of the notice. */
  suspect: ComplaintSuspect | null;
  /** Opens the tracker's form. It gets the platform and the law, and nothing about the person. */
  onLog?: (sent: { platform: string; law: LawId }) => void;
}) {
  // Mistakes are pointed out from the first try, and then as they are fixed.
  const [attempts, setAttempts] = useState(0);
  const formRef = useRef<HTMLFormElement>(null);
  useEffect(() => {
    if (attempts === 0) return;
    const wrong = formRef.current?.querySelector<HTMLElement>('[aria-invalid="true"], .needs-answer input');
    (wrong ?? document.getElementById("notice-ready-title"))?.focus();
  }, [attempts]);

  // Any other change means the text has to be read again.
  const set = (change: Partial<NoticeForm>) => onChange({ ...form, confirmed: false, ...change });

  const info = PLATFORMS.find((p) => p.id === form.platform) ?? null;
  const platform =
    info?.name ?? (form.platform === "other" ? form.platformName : form.platform.replace(/^saved:/, ""));
  const linksOf = (option: string) => saved.find((s) => optionOf(s) === option)?.urls.join("\n") ?? "";

  function pickPlatform(option: string) {
    // Fill in the saved links, unless the person typed or changed them.
    const untouched = !form.links.trim() || form.links === linksOf(form.platform);
    set({ platform: option, ...(untouched && { links: linksOf(option) }) });
  }

  const ready = form.country !== "" && form.platform !== "";
  const laws = form.country && ready ? lawsFor(form.country, info, form.tookIt) : [];
  const chosen = laws.find((l) => l.law.id === form.law) ?? laws[0];
  const errors = chosen ? checkNotice(form, chosen.law.id, platform, suspect) : {};
  const problems = Object.keys(errors).length;
  const shown = attempts > 0 ? errors : {};

  function onSubmit(e: FormEvent) {
    e.preventDefault();
    setAttempts((n) => n + 1);
  }

  return (
    <div className="panel">
      <div className="step">Write to the platform</div>
      <h2 className="panel-title">Legal notice generator</h2>
      <p className="panel-intro">
        Some laws give platforms a deadline once they get a proper notice. Answer the questions, then copy, print or
        download the text and send it yourself.
      </p>
      <p className="notice">
        <b>Informational drafts, not legal advice.</b> The laws are summarised and can change. If a lot depends on it, ask
        a lawyer or a helpline to read the notice first.
      </p>
      <p className="note">
        What you type here stays in this tab. It is never sent to Unseen or saved, so signing out or reloading the page
        clears it. If you log a notice in the tracker, only what you enter there is saved.
      </p>

      <form ref={formRef} className="complaint" onSubmit={onSubmit} noValidate autoComplete="off">
        <section>
          <h3>Where and what</h3>
          <Field label="Which country are you in?">
            {(a) => (
              <select {...a} value={form.country} onChange={(e) => set({ country: e.target.value as NoticeCountry | "" })}>
                <option value="">Choose a country</option>
                {NOTICE_COUNTRIES.map((c) => (
                  <option key={c.value} value={c.value}>
                    {c.label}
                  </option>
                ))}
              </select>
            )}
          </Field>
          <Field label="Which platform is the notice for?" error={shown.platform}>
            {(a) => (
              <select {...a} value={form.platform} onChange={(e) => pickPlatform(e.target.value)}>
                <option value="">Choose a platform</option>
                {saved.length > 0 && (
                  <optgroup label="In your saved details">
                    {saved.map((s) => (
                      <option key={optionOf(s)} value={optionOf(s)}>
                        {s.name}
                      </option>
                    ))}
                  </optgroup>
                )}
                <optgroup label={saved.length > 0 ? "Other platforms" : "Platforms"}>
                  {PLATFORMS.filter((p) => !saved.some((s) => s.known === p)).map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.name}
                    </option>
                  ))}
                  <option value="other">Another website or app</option>
                </optgroup>
              </select>
            )}
          </Field>
          {form.platform === "other" && (
            <Text
              label="Name of the website or app"
              value={form.platformName}
              onChange={(platformName) => set({ platformName })}
              error={shown.platformName}
            />
          )}
          <fieldset className="choices">
            <legend>Did you take this photo or video yourself?</legend>
            <Choice type="radio" name="took-it" checked={form.tookIt === "yes"} onChange={() => set({ tookIt: "yes" })}>
              Yes, for example a selfie
            </Choice>
            <Choice type="radio" name="took-it" checked={form.tookIt === "no"} onChange={() => set({ tookIt: "no" })}>
              No, or I'm not sure
            </Choice>
          </fieldset>
        </section>

        {form.country === "au" && <EsafetyGuide />}

        {ready && (
          <section>
            <h3>{form.country === "au" ? "You can also write to the platform" : "Which law to use"}</h3>
            {laws.length > 1 && (
              <p className="note">
                More than one law can apply. Each has its own wording, so choose one at a time. You can send several
                notices about the same content, and sending one doesn't stop you from sending another.
              </p>
            )}
            {laws.length === 0 && (
              <p className="notice">
                None of our notices fit a search engine in your case. Use Google's own removal form in the checklist
                above, and write to the website that hosts the content.
              </p>
            )}
            {form.country === "other" && (
              <p className="note">
                We don't have a notice for your own country's law. Your local police or a helpline may know what applies.
              </p>
            )}
            {chosen && <LawPicker laws={laws} chosen={chosen.law} onPick={(law) => set({ law })} />}
            {chosen?.law.id === "dmca" && <DmcaWarning />}
          </section>
        )}

        {chosen && (
          <>
            <section>
              <h3>The content</h3>
              <Field
                label="Links to the content"
                hint="One per line. Direct links to each post, image or video work best."
                error={shown.links}
              >
                {(a) => <textarea {...a} rows={4} value={form.links} onChange={(e) => set({ links: e.target.value })} />}
              </Field>
              <Text
                label={chosen.law.id === "dmca" ? "Describe the photo or video you took" : "What the links show"}
                optional={chosen.law.id !== "dmca"}
                rows={3}
                hint={`A few plain words, for example “a photo of me taken in 2024, posted from an account I don't know”. Leave out who did it, your PIN and your fingerprints. Up to ${MAX_DESCRIPTION} characters.`}
                value={form.description}
                onChange={(description) => set({ description })}
                error={shown.description}
              />
            </section>

            <section>
              <h3>About you</h3>
              <p className="note">
                These laws ask for a real name and a way to reach you. Only the platform sees them, once you send the
                notice. An email address that the other person doesn't know is safest.
              </p>
              <fieldset className={`choices${shown.role ? " needs-answer" : ""}`}>
                <legend>Who are you?</legend>
                <Choice type="radio" name="role" checked={form.role === "self"} onChange={() => set({ role: "self" })}>
                  I'm the person shown
                </Choice>
                <Choice
                  type="radio"
                  name="role"
                  checked={form.role === "representative"}
                  onChange={() => set({ role: "representative" })}
                >
                  I'm authorised to act for the person shown
                </Choice>
                {shown.role && <small className="field-error">{shown.role}</small>}
              </fieldset>
              <Text label="Your full name" value={form.name} onChange={(name) => set({ name })} error={shown.name} />
              <Text
                label="Your email address"
                type="email"
                value={form.email}
                onChange={(email) => set({ email })}
                error={shown.email}
              />
              <Text
                label="Phone number or postal address"
                optional
                hint={
                  chosen.law.id === "dmca"
                    ? "Copyright notices often need one. It may be passed on to the person who posted the content."
                    : "Only if you want to be reached this way."
                }
                value={form.contact}
                onChange={(contact) => set({ contact })}
                error={shown.contact}
              />
              <Text
                label="Signature"
                hint="Type your full name. This counts as your electronic signature."
                value={form.signature}
                onChange={(signature) => set({ signature })}
                error={shown.signature}
              />
            </section>

            {(attempts === 0 || problems > 0) && (
              <div className="row complaint-save">
                <button type="submit" className="btn primary">
                  Show my notice
                </button>
              </div>
            )}
            {attempts > 0 && problems > 0 && (
              <p className="error" role="alert">
                {problems === 1 ? "One answer needs" : `${problems} answers need`} a change before the notice is ready.
              </p>
            )}
          </>
        )}
      </form>

      {chosen && attempts > 0 && problems === 0 && (
        <Ready
          notice={buildNotice(form, chosen.law.id, platform)}
          law={chosen.law}
          confirmed={form.confirmed}
          onConfirm={(confirmed) => onChange({ ...form, confirmed })}
          onLog={onLog && (() => onLog({ platform: platform.trim(), law: chosen.law.id }))}
        />
      )}
    </div>
  );
}

function LawPicker({ laws, chosen, onPick }: { laws: LawChoice[]; chosen: Law; onPick: (id: LawId) => void }) {
  return (
    <>
      <fieldset className="choices">
        <legend className="sr-only">Law for this notice</legend>
        {laws.map(({ law, why }) => (
          <Choice key={law.id} type="radio" name="law" checked={law === chosen} onChange={() => onPick(law.id)}>
            <b>{law.name}</b>
            <span className="law-why">{why}</span>
          </Choice>
        ))}
      </fieldset>
      <dl className="law-facts">
        <Fact term="Deadline">{chosen.deadline}</Fact>
        <Fact term="Legal source">
          <a className="text-link" href={chosen.source.href} {...ext}>
            {chosen.source.label}
          </a>
        </Fact>
        <Fact term="Template">
          Version {chosen.version}, last checked {checkedOn(chosen.checked)}
        </Fact>
      </dl>
    </>
  );
}

function Fact({ term, children }: { term: string; children: ReactNode }) {
  return (
    <div>
      <dt>{term}</dt>
      <dd>{children}</dd>
    </div>
  );
}

function DmcaWarning() {
  return (
    <div className="notice bad">
      <p>
        <b>Read this before you use a copyright notice.</b>
      </p>
      <ul>
        <li>
          Only the copyright owner can send it, or someone they authorise. That is usually whoever took the photo, not
          whoever is shown in it.
        </li>
        <li>
          You state this under penalty of perjury. Someone who knowingly makes a false claim can have to pay damages and
          legal costs.
        </li>
        <li>
          The person who posted it may receive your notice, with your name and contact details. If that could put you in
          danger, use another notice.
        </li>
        <li>
          They can send a counter-notice. The platform can then put the content back after 10 to 14 business days, unless
          you go to court.
        </li>
      </ul>
    </div>
  );
}

function EsafetyGuide() {
  return (
    <section>
      <h3>Report it to eSafety</h3>
      <p className="note">
        Under Australia's Online Safety Act 2021 you complain to the regulator, eSafety, instead of sending a legal notice
        to the platform. eSafety can then order the content to be removed.
      </p>
      <ol className="takedown-steps">
        {ESAFETY.steps.map((s) => (
          <li key={s}>{s}</li>
        ))}
      </ol>
      <p>
        <a className="text-link" href={ESAFETY.form.href} {...ext}>
          {ESAFETY.form.label}
        </a>
      </p>
      <p className="note">If you're in immediate danger, call 000.</p>
      <dl className="law-facts">
        <Fact term="Source">
          <a className="text-link" href={ESAFETY.source.href} {...ext}>
            {ESAFETY.source.label}
          </a>
        </Fact>
        <Fact term="Guide">
          Version {ESAFETY.version}, last checked {checkedOn(ESAFETY.checked)}
        </Fact>
      </dl>
    </section>
  );
}

function Ready({
  notice,
  law,
  confirmed,
  onConfirm,
  onLog,
}: {
  notice: Notice;
  law: Law;
  confirmed: boolean;
  onConfirm: (confirmed: boolean) => void;
  onLog?: () => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const text = noticeText(notice);
  // Which text the answer is about, so an old "Copied" doesn't stay next to a changed notice.
  const [copied, setCopied] = useState<{ text: string; ok: boolean } | null>(null);
  const [printing, setPrinting] = useState(false);
  const printed = useCallback(() => setPrinting(false), []);

  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setCopied({ text, ok: true });
    } catch {
      // The browser refused: select the text, so the person can copy it by hand.
      if (box.current) window.getSelection()?.selectAllChildren(box.current);
      setCopied({ text, ok: false });
    }
  }

  return (
    <section className="notice-ready" aria-labelledby="notice-ready-title">
      <h3 id="notice-ready-title" tabIndex={-1}>Your notice</h3>
      <div className="ncrp-text notice-text" ref={box} role="group" aria-labelledby="notice-ready-title" tabIndex={0}>
        {text}
      </div>
      <div className="notice-confirm">
        <Choice type="checkbox" checked={confirmed} onChange={onConfirm}>
          I've read this notice, and what it says is true
        </Choice>
      </div>
      <div className="row dossier-actions">
        <button type="button" className="btn primary" onClick={copy} disabled={!confirmed}>
          Copy
        </button>
        <button type="button" className="btn" onClick={() => setPrinting(true)} disabled={!confirmed || printing}>
          Print
        </button>
        <button
          type="button"
          className="btn"
          onClick={() => saveFile("notice.txt", noticeFile(notice), "text/plain;charset=utf-8")}
          disabled={!confirmed}
        >
          Download (.txt)
        </button>
      </div>
      <p className={copied?.ok === false ? "error" : "success"} role="status">
        {copied?.text === text &&
          (copied.ok
            ? "Copied. Paste it into the platform's form or an email."
            : "Your browser blocked copying. The text is selected, so copy it with Ctrl+C or a long press.")}
      </p>
      <h4>What happens next</h4>
      <p>
        Send it through the platform's report form, or to its legal or abuse contact. Then log it, so you can see when its
        time is up.
      </p>
      {onLog && (
        <div className="row">
          <button type="button" className="btn" onClick={onLog} disabled={!confirmed}>
            I sent it: add it to my tracker
          </button>
        </div>
      )}
      <p>{law.next}</p>
      <ul className="route-list">
        {law.nextLinks.map((l) => (
          <li key={l.href}>
            <a className="text-link" href={l.href} {...(l.href.startsWith("https:") ? ext : {})}>
              {l.label}
            </a>
          </li>
        ))}
      </ul>
      <p className="note">
        The copy, printout or file has your name and the links in it. Keep it somewhere only you can reach, and don't leave
        it on a shared device. If the printout shows this site's address, turn off headers and footers in the print window.
      </p>
      {printing && <NoticePrint notice={notice} onDone={printed} />}
    </section>
  );
}
