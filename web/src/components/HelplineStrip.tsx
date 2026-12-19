const ext = { target: "_blank", rel: "noopener noreferrer" } as const;

/** Calm, always-visible routes to real help. No alarm colours. */
export function HelplineStrip() {
  return (
    <aside className="helpline" aria-label="Get help now">
      <div className="container helpline-inner">
        <span className="helpline-label">If you need help now</span>
        <ul>
          <li>
            National Cyber Crime Helpline (India) <a href="tel:1930">1930</a>
          </li>
          <li>
            Report online at <a href="https://cybercrime.gov.in" {...ext}>cybercrime.gov.in</a>
          </li>
          <li>
            Protect an image at <a href="https://stopncii.org" {...ext}>StopNCII.org</a>
          </li>
        </ul>
      </div>
    </aside>
  );
}
