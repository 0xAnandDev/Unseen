import { CheckIcon } from "../components/Icons";

const TERMS = [
  {
    title: "Your photos and videos never leave this device",
    body: "Your browser reduces each image to a 256-bit PDQ fingerprint, and does the same with a few frames of a video. We have no way to receive the image or video itself.",
  },
  {
    title: "Only fingerprints and your answers are sent",
    body: "We store the fingerprints, the answers you confirm, any incident details you add (encrypted), and a scrambled copy of your PIN. We don't ask for your name, email or phone number, and we don't store your IP address.",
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

/** What someone agrees to with "Agree & continue". The good-faith statement comes later, in its own step. */
export function BeforeYouBegin() {
  return (
    <section className="intake-terms" aria-labelledby="terms-title">
      <h3 id="terms-title">What you agree to</h3>
      <ul className="terms">
        {TERMS.map((t) => (
          <li key={t.title}>
            <CheckIcon />
            <div>
              <h4>{t.title}</h4>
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
    </section>
  );
}
