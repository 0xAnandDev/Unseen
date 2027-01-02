import { Link } from "react-router";
import { Reveal } from "../components/Reveal";
import { usePageMeta } from "../meta";

const ext = { target: "_blank", rel: "noopener noreferrer" } as const;

export default function Privacy() {
  usePageMeta(
    "Privacy policy · Unseen",
    "Unseen never receives your images. Plain-English explanation of what is stored, for how long and why.",
  );
  return (
    <>
      <header className="page-head">
        <div className="container">
          <Reveal>
            <div className="eyebrow">Privacy policy</div>
            <h1 className="display" style={{ maxWidth: "16ch" }}>
              Zero images. Only the words you choose.
            </h1>
            <p className="lede">
              This is a plain-English description of what Unseen does with data, written from what the code actually
              does. Last updated 27 December 2026.
            </p>
          </Reveal>
        </div>
      </header>

      <section className="section" style={{ paddingTop: 72 }}>
        <div className="container">
          <Reveal className="prose">
            <div className="summary-card">
              <div>
                <strong>0</strong>
                <span>images received or stored</span>
              </div>
              <div>
                <strong>0</strong>
                <span>names, emails or phone numbers of yours asked for</span>
              </div>
              <div>
                <strong>0</strong>
                <span>IP addresses written to the database</span>
              </div>
            </div>

            <h2>The short version</h2>
            <p>
              Your browser turns a picture into a fingerprint (a 256-bit PDQ perceptual hash, written as 64 characters).
              Only that fingerprint is sent to our server. The picture itself never leaves your device, and we have no
              way to receive it even if we wanted to: there is no upload endpoint.
            </p>
            <p>
              Video support is experimental and works the same way. Your browser opens the video on your device, takes up
              to 10 still frames from it and turns those into fingerprints. The video, its sound and the frames are never
              sent. The frames are kept only in the memory of the open tab until you open your case, remove them, close or
              reload the tab, or use Quick exit.
            </p>
            <p>
              Unseen is a portfolio demo. It is not connected to any real social network, and it should only be used
              with test images.
            </p>

            <h2>What we never receive</h2>
            <ul>
              <li>Images, videos, video frames, thumbnails or any pixels of them</li>
              <li>
                Your name, email address or phone number, unless you write them into your incident details yourself. We
                never ask for them, and there are no accounts.
              </li>
              <li>Your IP address in readable form</li>
            </ul>

            <h2>What stays in your browser</h2>
            <p>
              On your case page you can write a takedown notice to a platform. The name, email, signature and anything
              else you type into it stay in that browser tab. They are never sent to us and are gone when you sign out,
              reload or use Quick exit. You send the notice yourself, and then the platform has what is in it. If you log it in your takedown tracker, only what you enter in the tracker is sent to us. The links
              to platforms and official sites open those sites, which have their own privacy policies.
            </p>

            <h2>What we store, and why</h2>
            <ul>
              <li>
                <strong>The fingerprint</strong>, so that platforms can match uploads against it.
              </li>
              <li>
                <strong>Your answers on the intake form</strong>, if you file a case: the statements you confirm, whether
                the images were shared, that everyone shown was 18 or older, and whether someone was threatening you when
                you opened the case. They show that the report was made in good faith. The yes or no about threats is
                stored without the extra encryption that your incident details get, so that urgent cases can be put
                first without anyone reading those details.
              </li>
              <li>
                <strong>Your incident details</strong>, only if you add them to a case: what happened and when, where,
                the platforms and links, and anything you choose to say about the person who did it. They are encrypted
                with AES-256-GCM before they are stored and never written to our logs. They are decrypted
                only when you open your case or prepare your filing dossier, or when a reviewer opens a case you have sent
                for review. The reviewer sees a summary: the kind of incident, when it happened, the platforms and links,
                and what you wrote about what happened. It leaves out your location, your reason for any delay and what
                you wrote about the person who did it. Every sign-in to your case, every dossier you prepare and every
                time a reviewer opens your case is recorded in the audit log.
              </li>
              <li>
                <strong>Your takedown tracker</strong>, only if you use it: the platforms you wrote to, under which law,
                when, any reference number, and what came of it. The whole list is encrypted with AES-256-GCM before it is
                stored, and never written to our logs. It is decrypted only when someone signs in to your case. Reviewers
                don't see it, and platforms never get it. The audit log records that you saved it, not what it says.
              </li>
              <li>
                <strong>A reviewer's decision</strong>, if you send your case for review: reviewers use individual
                authenticated accounts (with assigned roles, optional authenticator-app MFA, and two-person approval
                for high-risk cases involving active threats). We record who decided, when, and if it was rejected, why.
                You see the reason on your case page. The reviewer can also write an internal note, which is stored
                without the extra encryption and which your case page doesn't show. Auditors can view read-only audit
                metadata only — never your complaint summary or fingerprints.
              </li>
              <li>
                <strong>A case ID and timestamps</strong>, so a case can be found, expired and withdrawn.
              </li>
              <li>
                <strong>A one-way hash of your secret key</strong> (SHA-256) for sandbox cases, or{" "}
                <strong>of your recovery PIN</strong> (Argon2id) for full cases. We can check a key or PIN you give us,
                but we can never read it back or show it again.
              </li>
              <li>
                <strong>A delivery log</strong> of the webhooks sent to the demo platform for each case, so you can see
                what happened.
              </li>
              <li>
                <strong>An audit log</strong> of actions on cases. It is append-only and each entry is chained to the
                one before it with SHA-256, so any edit or deletion is detectable. Where it records who made a request,
                it stores a keyed hash (HMAC) of the IP address, never the address itself. That lets abuse be spotted
                without being able to tell who you are.
              </li>
            </ul>

            <h2>If someone in the images was under 18</h2>
            <p>
              We ask this before you choose any image. If the answer is yes or not sure, we don't open a case: the page
              shows services made for this instead, and neither your answers nor a fingerprint is sent to us. The country
              you pick is only used to show the right help, and is never sent.
            </p>

            <h2>When you leave quickly</h2>
            <p>
              <strong>Quick exit</strong>, or pressing Esc twice, on the pages for filing and checking a case clears what
              the tab holds and opens a weather site (BBC Weather), which isn't told that you came from here. It can't
              remove Unseen from your browsing history, and it can't hide your visit from monitoring software or from
              whoever runs your network.
            </p>

            <h2>When you sign in to a case</h2>
            <p>
              Signing in with your case number and recovery PIN gives your browser a pass that lasts 15 minutes. It is
              kept only in the memory of the open tab, never in cookies or browser storage, so reloading or closing the
              tab signs you out. Incident details you are still typing are kept the same way until you save them.
            </p>

            <h2>How long we keep it</h2>
            <p>We delete what we no longer need:</p>
            <ul>
              <li>
                <strong>Cases opened but never sent for review:</strong> the whole case is deleted 30 days after it was
                opened.
              </li>
              <li>
                <strong>Withdrawn or rejected cases:</strong> the incident details, takedown tracker and fingerprints are
                deleted 30 days after the case ended. A tracker you change after that date is kept for 30 days from your
                last change.
              </li>
              <li>
                <strong>Cases waiting for review, and approved cases:</strong> kept until you withdraw them or a reviewer
                rejects them. An approved case needs its fingerprints so that platforms can keep blocking the images.
              </li>
            </ul>
            <p>
              This automatic deletion was added on 27 December 2026. We check its first run by hand before we switch it on,
              so until then some data may stay longer than 30 days.
            </p>
            <p>
              <strong>You don't have to wait.</strong> Sign in to your case and choose{" "}
              <strong>Delete my details now</strong>. Your saved incident details and takedown tracker are removed from our
              database straight away, whatever the status of your case, and can't be brought back. Your case and its
              fingerprints stay; to stop platforms from blocking the images, withdraw the case as well.
            </p>
            <p>
              After either deletion we keep the rest of the case record: the case number, dates, status, the answers you
              confirmed, the hash of your PIN and any reviewer's decision and note. Only a case that was never sent for
              review is removed completely. If a message to a platform could not be delivered at all, a copy of it with the
              fingerprint stays in an internal list of failures until we clear that list.
            </p>
            <p>
              Sandbox cases created through the demo on this site expire automatically (the public demo is set to 24
              hours), and the platform is told to stop blocking them. You can also withdraw one yourself with its case ID
              and secret key; its fingerprint is then deleted after 30 days. The fingerprint of an expired sandbox case
              stays in the database, marked as expired and no longer matched.
            </p>
            <p>
              Audit log entries are always kept, because they are evidence that the system behaved correctly. They contain
              no fingerprints and nothing you wrote. When details are deleted, the log records that it happened, not what
              they said.
            </p>

            <h2>Who we share it with</h2>
            <p>
              Fingerprints are routed to eligible partner platforms over signed webhooks, each with its own encrypted
              HMAC signing key and isolated delivery queue: sandbox cases go only to sandbox partners, and real cases
              go to enabled production partners only after review approval (two distinct approvals for active-threat
              cases). For now the only partner platform is the demo platform that runs alongside this site.
            </p>
            <p>
              Partners can send signed outcome callbacks containing only the event ID, status (<code>acknowledged</code>,{" "}
              <code>matched</code>, <code>removed</code>, or <code>no_match</code>), and timestamp — no personal details
              or free text. Your case page clearly distinguishes <strong>Acknowledged (received hash)</strong> from{" "}
              <strong>Content removed</strong>. Your answers and incident details are never sent to a platform. Nothing
              is sold or shared with anyone else, and the site has no analytics or advertising trackers. Fonts are served
              from this site, not from a third party.
            </p>
            <p>
              Like any website, our hosting providers (Cloudflare for this site, Railway for the API) may keep standard
              short-lived request logs for security and reliability. We don't add to them.
            </p>

            <h2>Rate limits</h2>
            <p>
              To stop abuse, the API counts requests per IP address in memory and refuses bursts. Those counters are
              never written to disk and disappear within seconds.
            </p>

            <h2>If you need help</h2>
            <p>
              If an intimate image of you has been shared without your consent, you are not alone and it is not your
              fault. In India, call the National Cyber Crime Helpline on <a className="text-link" href="tel:1930">1930</a>{" "}
              or report at <a className="text-link" href="https://cybercrime.gov.in" {...ext}>cybercrime.gov.in</a>.
              Anywhere, <a className="text-link" href="https://stopncii.org" {...ext}>StopNCII.org</a> can help stop an
              image being shared on participating platforms.
            </p>

            <h2>Questions</h2>
            <p>
              The full technical details are in the <Link className="text-link" to="/docs">API reference</Link> and the
              project's source code, which is MIT licensed and public on{" "}
              <a className="text-link" href="https://github.com/0xAnandDev/Unseen" {...ext}>GitHub</a>.
            </p>
          </Reveal>
        </div>
      </section>
    </>
  );
}
