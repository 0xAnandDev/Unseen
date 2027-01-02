import type { PartnerCaseStatus, PartnerDeliveryState } from "../lib/api";

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function describePartnerState(state: PartnerDeliveryState): { label: string; detail: string; tone: string } {
  switch (state) {
    case "queued":
      return {
        label: "Queued",
        detail: "Waiting to be sent to this partner.",
        tone: "wait",
      };
    case "sent":
      return {
        label: "Sent",
        detail: "Delivered to the partner. Waiting for confirmation that they received it.",
        tone: "wait",
      };
    case "acknowledged":
      return {
        label: "Acknowledged (received hash)",
        detail: "The partner confirmed they received the fingerprint. This does not mean a post has been removed.",
        tone: "ok",
      };
    case "matched":
      return {
        label: "Matched",
        detail: "The partner reported finding a matching copy.",
        tone: "ok",
      };
    case "removed":
      return {
        label: "Content removed",
        detail: "The partner reported that matching content has been removed.",
        tone: "ok",
      };
    case "failed":
      return {
        label: "Delivery failed",
        detail: "We could not reach this partner yet. We will keep retrying or review it.",
        tone: "bad",
      };
  }
}

export function PartnerStatus({ partners }: { partners: PartnerCaseStatus[] }) {
  if (partners.length === 0) return null;
  return (
    <section className="review-block" aria-labelledby="partner-status-heading">
      <h3 id="partner-status-heading">Partner delivery status</h3>
      <p className="note">
        <strong>Acknowledged (received hash)</strong> means the partner received your fingerprint to block future
        uploads; only <strong>Content removed</strong> means they reported taking down a matching copy.
      </p>
      <dl className="complaint-read">
        {partners.map((p) => {
          const info = describePartnerState(p.state);
          return (
            <div key={p.partner_name}>
              <dt>{p.partner_name}</dt>
              <dd>
                <strong>{info.label}</strong> — {info.detail}{" "}
                <time dateTime={p.updated_at}>({when.format(new Date(p.updated_at))})</time>
              </dd>
            </div>
          );
        })}
      </dl>
    </section>
  );
}
