import { useState, type FormEvent } from "react";
import { Link } from "react-router";
import { Choice } from "../components/Choice";
import { BeforeYouBegin } from "./BeforeYouBegin";
import { StepHead } from "./StepHead";
import {
  COUNTRIES,
  nextStep,
  TAKE_IT_DOWN,
  THREAT_HELP,
  under18Help,
  type Country,
  type HelpLink,
  type SafetyAnswers,
} from "../lib/safety";

const ext = { target: "_blank", rel: "noopener noreferrer" } as const;

function CountrySelect({
  id,
  label,
  value,
  onChange,
  required,
}: {
  id: string;
  label: string;
  value: Country | "";
  onChange: (country: Country | "") => void;
  required?: boolean;
}) {
  return (
    <div className="field safety-country">
      <label htmlFor={id}>{label}</label>
      <select id={id} value={value} onChange={(e) => onChange(e.target.value as Country | "")} required={required}>
        <option value="">Choose a country</option>
        {COUNTRIES.map((c) => (
          <option key={c.value} value={c.value}>
            {c.label}
          </option>
        ))}
      </select>
    </div>
  );
}

export function HelpAnchor({ help }: { help: HelpLink }) {
  return (
    <a href={help.href} {...(help.href.startsWith("https:") ? ext : {})}>
      {help.link}
    </a>
  );
}

/** The first step of /intake: the questions, then the terms, before any image. Nothing here is sent. */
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

  // The terms are for opening a case, so they go away when these answers lead to other help.
  const elsewhere = under18 === "yes" || under18 === "unsure";

  return (
    <form className="panel" onSubmit={onSubmit}>
      <StepHead step="safety">First, three quick questions</StepHead>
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
      <CountrySelect
        id="safety-country"
        label="Which country are you in?"
        value={country}
        onChange={(country) => set({ country })}
        required
      />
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
      {!elsewhere && <BeforeYouBegin />}
      <div className="row intake-submit">
        <button type="submit" className="btn primary">
          {elsewhere ? "Continue" : "Agree & continue"}
        </button>
        {!elsewhere && (
          <Link to="/privacy" className="text-link">
            Read the privacy policy
          </Link>
        )}
      </div>
      <p className="note">
        Already have a case? <Link to="/case">Check it here</Link>.
      </p>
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

function HelpList({ help }: { help: HelpLink[] }) {
  return (
    <ul className="help-list">
      {help.map((h) => (
        <li key={h.name}>
          <h3>{h.name}</h3>
          <p>{h.detail}</p>
          <HelpAnchor help={h} />
        </li>
      ))}
    </ul>
  );
}

const ELSEWHERE = "Your local police or a children's helpline in your country can help too.";
const NO_COPIES =
  "Please don't send, post or make extra copies of the images, even as evidence. If you can, talk to an adult you trust.";

/**
 * The same help on /case, when a reviewer rejected the case as possibly showing someone under
 * 18. The case doesn't hold a country, so it is asked here, and again not sent.
 */
export function Under18Referral() {
  const [country, setCountry] = useState<Country | "">("");
  return (
    <div className="panel">
      <div className="step">The right help for this</div>
      <h2 className="panel-title">These services can help you better than we can</h2>
      <p className="panel-intro">
        They are made for images of anyone who was under 18, also if that was years ago. Asking for help is the right
        thing to do.
      </p>
      <HelpList help={[TAKE_IT_DOWN]} />
      <CountrySelect
        id="referral-country"
        label="Show help in your country too"
        value={country}
        onChange={setCountry}
      />
      <p className="note">Your country stays on this page. It isn't sent to us.</p>
      <div aria-live="polite">
        {country === "other" ? (
          <p className="notice">{ELSEWHERE}</p>
        ) : (
          country && <HelpList help={under18Help(country).filter((h) => h !== TAKE_IT_DOWN)} />
        )}
      </div>
      <p className="notice">{NO_COPIES}</p>
    </div>
  );
}

/** Where the flow ends when someone shown was, or may have been, under 18. */
export function Under18Help({ answers, onBack }: { answers: SafetyAnswers; onBack: () => void }) {
  const { country, threat } = answers;
  if (!country) return null;
  return (
    <div className="panel">
      <div className="step">The right help for this</div>
      <h2 className="panel-title" data-step-title tabIndex={-1}>
        These services can help you better than we can
      </h2>
      <p className="panel-intro">
        Images of anyone under 18 need a specialist service, so Unseen can't open a case for them.
        {answers.under18 === "unsure" && " If you're not sure, start here too."} None of your images or answers
        were sent to us. This isn't your fault, and asking for help is the right thing to do.
      </p>
      <HelpList help={under18Help(country)} />
      {country === "other" && <p className="note">{ELSEWHERE}</p>}
      {threat === "yes" && <ThreatAdvice answers={answers} />}
      <p className="notice">{NO_COPIES}</p>
      <div className="row intake-submit">
        <button type="button" className="btn" onClick={onBack}>
          Back to the questions
        </button>
      </div>
    </div>
  );
}
