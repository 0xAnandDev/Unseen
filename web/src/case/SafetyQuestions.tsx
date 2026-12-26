import { useEffect, useRef, type FormEvent } from "react";
import { Choice } from "../components/Choice";
import { COUNTRIES, nextStep, THREAT_HELP, under18Help, type Country, type HelpLink, type SafetyAnswers } from "../lib/safety";

const ext = { target: "_blank", rel: "noopener noreferrer" } as const;

export function HelpAnchor({ help }: { help: HelpLink }) {
  return (
    <a href={help.href} {...(help.href.startsWith("https:") ? ext : {})}>
      {help.link}
    </a>
  );
}

/** The first thing on /intake, before the terms and long before any image. Nothing here is sent. */
export function SafetyQuestions({
  answers,
  onChange,
  onContinue,
}: {
  answers: SafetyAnswers;
  onChange: (answers: SafetyAnswers) => void;
  onContinue: () => void;
}) {
  const { under18, country, threat } = answers;
  const set = (change: Partial<SafetyAnswers>) => onChange({ ...answers, ...change });

  function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (nextStep(answers) !== "unanswered") onContinue();
  }

  return (
    <form className="panel" onSubmit={onSubmit}>
      <div className="step">Before you begin</div>
      <h2 className="panel-title">First, three quick questions</h2>
      <p className="panel-intro">
        They make sure you get the right help. Your answers stay on this page until you choose to open a case, and your
        country is never sent.
      </p>
      <fieldset className="choices">
        <legend>Were you, or the person shown, under 18 in any of these images?</legend>
        <Choice type="radio" name="under18" checked={under18 === "yes"} onChange={() => set({ under18: "yes" })} required>
          Yes
        </Choice>
        <Choice type="radio" name="under18" checked={under18 === "no"} onChange={() => set({ under18: "no" })} required>
          No, everyone was 18 or older
        </Choice>
        <Choice type="radio" name="under18" checked={under18 === "unsure"} onChange={() => set({ under18: "unsure" })} required>
          Not sure
        </Choice>
      </fieldset>
      <div className="field safety-country">
        <label htmlFor="safety-country">Which country are you in?</label>
        <select
          id="safety-country"
          value={country}
          onChange={(e) => set({ country: e.target.value as Country | "" })}
          required
        >
          <option value="">Choose a country</option>
          {COUNTRIES.map((c) => (
            <option key={c.value} value={c.value}>
              {c.label}
            </option>
          ))}
        </select>
      </div>
      <fieldset className="choices">
        <legend>Is someone threatening you or demanding something right now?</legend>
        <Choice type="radio" name="threat" checked={threat === "yes"} onChange={() => set({ threat: "yes" })} required>
          Yes
        </Choice>
        <Choice type="radio" name="threat" checked={threat === "no"} onChange={() => set({ threat: "no" })} required>
          No
        </Choice>
      </fieldset>
      <div role="status">{threat === "yes" && <ThreatAdvice answers={answers} />}</div>
      <div className="row intake-submit">
        <button type="submit" className="btn primary">
          Continue
        </button>
      </div>
    </form>
  );
}

function ThreatAdvice({ answers: { country, under18 } }: { answers: SafetyAnswers }) {
  // Adult services only once we know this isn't about someone under 18.
  const help = country && under18 === "no" ? THREAT_HELP[country] : null;
  return (
    <div className="notice">
      <p>
        <b>This isn't your fault, and you can stop replying.</b>
      </p>
      <ul>
        <li>Don't pay and don't send anything more. Paying usually leads to more demands.</li>
        <li>Save the evidence first: screenshots of the threats, usernames, links, dates and times.</li>
        <li>Then block them, and tell someone you trust.</li>
        {help && (
          <li>
            {help.name}: <HelpAnchor help={help} /> {help.detail}
          </li>
        )}
        <li>If you're in danger, call your local emergency number.</li>
      </ul>
    </div>
  );
}

/** Where the flow ends when someone shown was, or may have been, under 18. */
export function Under18Help({ answers, onBack }: { answers: SafetyAnswers; onBack: () => void }) {
  const title = useRef<HTMLHeadingElement>(null);
  useEffect(() => title.current?.focus({ preventScroll: true }), []);
  const { country, threat } = answers;
  if (!country) return null;
  return (
    <div className="panel">
      <div className="step">The right help for this</div>
      <h2 className="panel-title" ref={title} tabIndex={-1}>
        These services can help you better than we can
      </h2>
      <p className="panel-intro">
        Images of anyone under 18 need a specialist service, so Unseen can't open a case for them.
        {answers.under18 === "unsure" && " If you're not sure, start here too."} No image was opened and none of your
        answers were sent to us. This isn't your fault, and asking for help is the right thing to do.
      </p>
      <ul className="help-list">
        {under18Help(country).map((h) => (
          <li key={h.name}>
            <h3>{h.name}</h3>
            <p>{h.detail}</p>
            <HelpAnchor help={h} />
          </li>
        ))}
      </ul>
      {country === "other" && (
        <p className="note">Your local police or a children's helpline in your country can help too.</p>
      )}
      {threat === "yes" && <ThreatAdvice answers={answers} />}
      <p className="notice">
        Please don't send, post or make extra copies of the images, even as evidence. If you can, talk to an adult you
        trust.
      </p>
      <div className="row intake-submit">
        <button type="button" className="btn" onClick={onBack}>
          Back to the questions
        </button>
      </div>
    </div>
  );
}
