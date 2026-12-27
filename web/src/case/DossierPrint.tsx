import { useEffect, type ReactNode } from "react";
import { createPortal } from "react-dom";
import type { NcrpDossier } from "../lib/api";
import { attestationRows } from "../lib/attestation";
import { describeStatus } from "../lib/caseInfo";
import { categoryLabel } from "../lib/complaint";

/** Indian time whatever the device is set to, like the portal's own date and time fields. */
const ist = new Intl.DateTimeFormat("en-IN", { dateStyle: "long", timeStyle: "short", timeZone: "Asia/Kolkata" });
const at = (iso: string) => `${ist.format(new Date(iso))} IST`;

/**
 * The dossier as a paper document, straight under <body> and hidden on screen. While it is
 * there, printing the page prints only this (see "Printed dossier" in app.css).
 */
export function DossierPrint({ dossier }: { dossier: NcrpDossier }) {
  const name = `unseen-dossier-${dossier.case.case_number}`;
  // Browsers offer the page title as the name of the PDF.
  useEffect(() => {
    let title: string | null = null;
    const before = () => {
      if (document.querySelector(".print-notice")) return; // a takedown notice is being printed instead
      title ??= document.title;
      document.title = name;
    };
    const after = () => {
      if (title !== null) document.title = title;
      title = null;
    };
    window.addEventListener("beforeprint", before);
    window.addEventListener("afterprint", after);
    return () => {
      after();
      window.removeEventListener("beforeprint", before);
      window.removeEventListener("afterprint", after);
    };
  }, [name]);
  return createPortal(<DossierDocument dossier={dossier} />, document.body);
}

export function DossierDocument({ dossier }: { dossier: NcrpDossier }) {
  const { complaint: c, ncrp, ncrp_safe_narrative: portalText } = dossier;
  const s = c.suspect;
  return (
    <article className="print-dossier">
      <header>
        <p>Unseen · Filing dossier for the National Cyber Crime Reporting Portal (cybercrime.gov.in)</p>
        <h1>Case {dossier.case.case_number}</h1>
        <p>Prepared {at(dossier.generated_at)}</p>
      </header>

      <Section title="Incident">
        <Row term="Category">{categoryLabel(c.category)}</Row>
        <Row term="Sub-category">{c.sub_category}</Row>
        <Row term="Date and time">
          {ncrp.incident_date}, {ncrp.incident_time} IST
        </Row>
        <Row term="Reason for the delay">{c.delay_reason}</Row>
        <Row term="Location">
          {c.location && [c.location.district, c.location.state].filter(Boolean).join(", ")}
        </Row>
        <Row term="Police station">{c.location?.police_station}</Row>
        <Row term="Report anonymously">{c.anonymous ? "Yes" : "No"}</Row>
      </Section>

      <section>
        <h2>What happened, in the person's own words</h2>
        <p className="print-text">{c.narrative}</p>
      </section>
      {portalText !== c.narrative && (
        <section>
          <h2>Incident description for the portal form</h2>
          <p className="print-text">{portalText}</p>
          <p className="print-small">
            {ncrp.narrative_check.characters} characters. Adapted by Unseen from the text above to fit the portal's rules
            on length and symbols
            {ncrp.narrative_check.case_facts_added && ", with facts saved in the case added at the end"}.
          </p>
        </section>
      )}

      {c.platforms.length > 0 && (
        <Section title="Where it happened online">
          {c.platforms.map((p, i) => (
            <Row key={i} term={p.platform_name}>
              {p.profile_or_post_urls.join("\n") || "No links given"}
            </Row>
          ))}
        </Section>
      )}

      {s && (
        <Section title="Suspect">
          <Row term="Name">{s.name}</Row>
          <Row term="Usernames">{s.handles.join(", ")}</Row>
          <Row term="Phone">{s.phone}</Row>
          <Row term="Email">{s.email}</Row>
          <Row term="Notes">{s.notes}</Row>
        </Section>
      )}

      <section>
        <h2>Evidence hashes</h2>
        <p className="print-small">
          Each line is the PDQ perceptual hash of one image. Unseen never received the images.
        </p>
        <ol className="print-hashes">
          {dossier.evidence_hashes.map((h) => (
            <li key={h.pdq}>
              <code>{h.pdq}</code>
              <span>Recorded {at(h.recorded_at)}</span>
            </li>
          ))}
        </ol>
      </section>

      <Section title="Statement made when the case was opened">
        {attestationRows(dossier.attestation).map((r) => (
          <Row key={r.question} term={r.question}>
            {r.answer}
          </Row>
        ))}
        <Row term="Confirmed">{at(dossier.attestation.attested_at)}</Row>
      </Section>

      <Section title="Case record">
        <Row term="Status">{describeStatus(dossier.case.status).label}</Row>
        <Row term="Case opened">{at(dossier.case.created_at)}</Row>
        <Row term="Details last saved">{at(dossier.complaint_updated_at)}</Row>
      </Section>

      <footer>
        The details above are as given by the person who filed the case. This document was not sent to the police or the
        portal by Unseen.
      </footer>
    </article>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section>
      <h2>{title}</h2>
      <table>
        <tbody>{children}</tbody>
      </table>
    </section>
  );
}

function Row({ term, children }: { term: string; children: ReactNode }) {
  if (!children) return null;
  return (
    <tr>
      <th scope="row">{term}</th>
      <td>{children}</td>
    </tr>
  );
}
