import { Link } from "react-router";
import { CheckIcon } from "../components/Icons";

const TERMS = [
  {
    title: "Your photo never leaves this device",
    body: "Your browser reduces each image to a 256-bit PDQ fingerprint. We have no way to receive the image itself.",
  },
  {
    title: "Only fingerprints and your answers are sent",
    body: "We store the fingerprints, the answers you give on the form, and a scrambled copy of your PIN. We don't ask for your name, email or phone number, and we don't store your IP address.",
  },
  {
    title: "Good-faith use only",
    body: "File a case only for intimate images of yourself, or of someone you're authorised to act for. Don't use it to block other people's images.",
  },
  {
    title: "Your recovery PIN is shown once",
    body: "You need it to check or withdraw your case. Nobody can show it again or reset it, so be ready to save it.",
  },
];

/** The step before the filing form. The good-faith statement itself is still answered in the form. */
export function BeforeYouBegin({ onAgree }: { onAgree: () => void }) {
  return (
    <div className="panel">
      <div className="step">Before you begin</div>
      <h2 className="panel-title">Please read this first</h2>
      <p className="panel-intro">
        Filing takes a few minutes and you don't need an account. This is what Unseen does, and doesn't do, with what you
        give it.
      </p>
      <ul className="terms">
        {TERMS.map((t) => (
          <li key={t.title}>
            <CheckIcon />
            <div>
              <h3>{t.title}</h3>
              <p>{t.body}</p>
            </div>
          </li>
        ))}
      </ul>
      <p className="notice">
        Unseen is a portfolio demo and isn't connected to real platforms, so use test images only. If you need help now,
        call <a href="tel:1930">1930</a> in India or go to{" "}
        <a href="https://stopncii.org" target="_blank" rel="noopener noreferrer">
          StopNCII.org
        </a>
        .
      </p>
      <div className="row terms-actions">
        <button type="button" className="btn primary" onClick={onAgree}>
          Agree &amp; Continue
        </button>
        <Link to="/privacy" className="text-link">
          Read the privacy policy
        </Link>
      </div>
    </div>
  );
}
