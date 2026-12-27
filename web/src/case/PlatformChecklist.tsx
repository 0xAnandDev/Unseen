import { checklist, GENERIC_STEPS, type ChecklistRow, type SavedPlatform } from "../lib/platforms";

const ext = { target: "_blank", rel: "noopener noreferrer" } as const;
const day = new Intl.DateTimeFormat("en-GB", { dateStyle: "medium", timeZone: "UTC" });
export const checkedOn = (date: string) => day.format(new Date(date));

const ACCOUNT = {
  no: "Not needed",
  yes: "Needed",
  unknown: "The platform's page doesn't say",
};

/** Where to report on each platform, with the ones from the saved details on top. Nothing is sent. */
export function PlatformChecklist({ saved }: { saved: SavedPlatform[] }) {
  const rows = checklist(saved);
  const mentioned = rows.filter((r) => r.mentioned);
  const others = rows.filter((r) => !r.mentioned);
  return (
    <div className="panel">
      <div className="step">Report it</div>
      <h2 className="panel-title">Platform reporting checklist</h2>
      <p className="panel-intro">
        The platform's own report form is usually the fastest way. These links go to official pages, for images where
        everyone shown was 18 or older. Unseen doesn't send anything for you.
      </p>
      {mentioned.length > 0 && (
        <>
          <h3 className="takedown-group">In your saved details</h3>
          <ul className="platform-list">
            {mentioned.map((r) => (
              <Row key={r.name} row={r} open />
            ))}
          </ul>
        </>
      )}
      <h3 className="takedown-group">{mentioned.length > 0 ? "Other platforms" : "Platforms"}</h3>
      <ul className="platform-list">
        {others.map((r) => (
          <Row key={r.name} row={r} />
        ))}
        <li>
          <details>
            <summary>Any other website or app</summary>
            <Steps />
          </details>
        </li>
      </ul>
    </div>
  );
}

function Steps() {
  return (
    <ol className="takedown-steps">
      {GENERIC_STEPS.map((s) => (
        <li key={s}>{s}</li>
      ))}
    </ol>
  );
}

function Row({ row: { name, info }, open }: { row: ChecklistRow; open?: boolean }) {
  // Telegram and WhatsApp have no web form for this, so the general steps are shown too.
  const general = !info || info.id === "telegram" || info.id === "whatsapp";
  return (
    <li>
      <details open={open}>
        <summary>{name}</summary>
        {info ? (
          <>
            {info.routes.length > 0 && (
              <ul className="route-list">
                {info.routes.map((r) => (
                  <li key={r.href}>
                    <a className="text-link" href={r.href} {...ext}>
                      {r.label}
                    </a>
                    {r.who && <span> {r.who}.</span>}
                  </li>
                ))}
              </ul>
            )}
            <p>{info.note}</p>
            <dl className="law-facts">
              <div>
                <dt>Account</dt>
                <dd>
                  {ACCOUNT[info.account]}
                  {info.accountNote && `. ${info.accountNote}`}
                </dd>
              </div>
              <div>
                <dt>Checked</dt>
                <dd>{checkedOn(info.checked)}</dd>
              </div>
            </dl>
          </>
        ) : (
          <p>We don't have an official form for this one. These steps work on most websites and apps.</p>
        )}
        {general && <Steps />}
      </details>
    </li>
  );
}
