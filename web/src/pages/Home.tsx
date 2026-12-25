import { motion } from "motion/react";
import { Link, Navigate, useLocation } from "react-router";
import { Accordion } from "../components/Accordion";
import { CountUp } from "../components/CountUp";
import { HelplineStrip } from "../components/HelplineStrip";
import { HeroBackdrop } from "../components/HeroBackdrop";
import { ArrowDown, ArrowRight, CaseIcon, CheckIcon, DeviceIcon, HashIcon, ShieldIcon } from "../components/Icons";
import { Reveal } from "../components/Reveal";
import { usePageMeta } from "../meta";
import { EASE } from "../motion";

const heroItem = {
  hidden: { opacity: 0, y: 24 },
  show: { opacity: 1, y: 0, transition: { duration: 0.7, ease: EASE } },
};

const STEPS = [
  {
    icon: <DeviceIcon />,
    title: "Fingerprint on your device",
    body: "Your browser reduces the image to a 256-bit PDQ perceptual hash, the open algorithm Meta published for this job. It takes a few milliseconds and works offline.",
  },
  {
    icon: <HashIcon />,
    title: "Only the hash is sent",
    body: "The request body is 64 hexadecimal characters. The photo never leaves the page, and you can confirm that in your browser's network tab.",
  },
  {
    icon: <ShieldIcon />,
    title: "Platforms block matching uploads",
    body: "Partner platforms receive the hash through signed webhooks and refuse uploads whose fingerprint is close to it, even after resizing or re-saving.",
  },
];

const ACTIONS = [
  {
    to: "/intake",
    icon: <ShieldIcon />,
    title: "Protect an image & file a case",
    body: "Zero-upload perceptual hashing, good-faith attestation, and anonymous recovery PIN.",
    cta: "File a case",
  },
  {
    to: "/case",
    icon: <CaseIcon />,
    title: "Manage or track a case",
    body: "Check status, submit for review, rotate your PIN, or withdraw anytime.",
    cta: "Check a case",
  },
];

const FAQ = [
  {
    q: "Does my photo ever leave my device?",
    a: (
      <p>
        No. The picture is read into an invisible canvas in your browser and reduced to a fingerprint there. The only
        thing sent to the server is that 64-character fingerprint. You can watch the request in your browser's
        developer tools to check.
      </p>
    ),
  },
  {
    q: "What is a perceptual hash?",
    a: (
      <p>
        A short summary of what an image looks like, rather than of its exact bytes. Two copies of the same picture,
        one resized or re-saved, get fingerprints that differ in only a few of their 256 bits, so they can be matched
        without anyone looking at either image.
      </p>
    ),
  },
  {
    q: "Can someone rebuild my photo from the fingerprint?",
    a: (
      <>
        <p>
          Not in any useful way. A PDQ fingerprint is 256 bits describing the broad pattern of light and dark in the
          picture. That is far too little information to recreate the image.
        </p>
        <p>We still treat fingerprints as sensitive: they are only ever sent to partner platforms, and only while a case is active.</p>
      </>
    ),
  },
  {
    q: "What if the image is edited before it's shared?",
    a: (
      <p>
        Resizing, re-saving as JPEG, brightness and colour changes, black and white and light blur all still match.
        Crops, mirroring and rotation change the fingerprint too much and usually don't. The{" "}
        <Link className="text-link" to="/sandbox">sandbox</Link> shows both cases on purpose.
      </p>
    ),
  },
  {
    q: "How do I withdraw a case?",
    a: (
      <p>
        If you filed a case, sign in on the <Link className="text-link" to="/case">Check a case</Link> page with your
        case number and recovery PIN. For a photo you protected in the{" "}
        <Link className="text-link" to="/sandbox">sandbox</Link>, enter its case ID and secret key in the Withdraw tab. The case stops matching and partner platforms are told to stop blocking it.
      </p>
    ),
  },
  {
    q: "Is this connected to real platforms?",
    a: (
      <p>
        No. Unseen is a portfolio demo that talks to a pretend platform. If an intimate image of you has been shared
        without your consent, use <a className="text-link" href="https://stopncii.org" target="_blank" rel="noopener noreferrer">StopNCII.org</a>{" "}
        and, in India, call 1930 or report at{" "}
        <a className="text-link" href="https://cybercrime.gov.in" target="_blank" rel="noopener noreferrer">cybercrime.gov.in</a>.
      </p>
    ),
  },
];

export default function Home() {
  const { hash } = useLocation();
  usePageMeta(
    "Unseen: protect an image without ever sharing it",
    "Zero-upload protection against non-consensual intimate image sharing. Your browser makes a fingerprint of the photo; only the fingerprint is sent.",
  );

  // The sandbox used to be a section here. Keep old links to it working.
  if (hash === "#sandbox") return <Navigate to="/sandbox" replace />;

  return (
    <>
      {/* ---------- Hero ---------- */}
      <section className="hero hero-home on-dark" data-hero>
        <HeroBackdrop photo />
        <motion.div
          className="container hero-content"
          initial="hidden"
          animate="show"
          transition={{ staggerChildren: 0.08, delayChildren: 0.15 }}
        >
          <motion.div variants={heroItem} className="eyebrow">
            Zero-upload NCII protection
          </motion.div>
          <motion.h1 variants={heroItem} className="display">
            Protect an image without ever sharing it.
          </motion.h1>
          <motion.p variants={heroItem} className="lede">
            Unseen turns a photo into a fingerprint on your own device. Only the fingerprint is sent, so platforms can
            block copies of an image they never see.
          </motion.p>
          <motion.div variants={heroItem} className="row">
            <Link to="/intake" className="btn light">
              Protect an image
            </Link>
            <Link to="/sandbox" className="btn glass">
              Try the live sandbox
            </Link>
          </motion.div>
          <motion.ul variants={heroItem} className="hero-proof">
            <li>0 images stored</li>
            <li>On-device PDQ hashing</li>
            <li>Anonymous recovery PIN</li>
          </motion.ul>
        </motion.div>
        <Link to="/#how" className="scroll-cue" aria-label="Scroll to how it works">
          <ArrowDown />
          Scroll
        </Link>
      </section>

      <HelplineStrip />

      {/* ---------- Metrics ---------- */}
      <section className="section">
        <div className="container">
          <Reveal className="center">
            <h2 className="h2">Built so there's nothing to leak</h2>
            <p className="lede" style={{ marginTop: 18 }}>
              The safest image store is the one that never receives the image.
            </p>
          </Reveal>
          <div className="metrics">
            <Reveal className="metric" delay={0}>
              <div className="metric-value">
                <CountUp to={0} />
              </div>
              <div className="metric-label">Images uploaded, ever</div>
            </Reveal>
            <Reveal className="metric" delay={0.09}>
              <div className="metric-value">
                <CountUp to={100} suffix="%" />
              </div>
              <div className="metric-label">Hashing done on your device</div>
            </Reveal>
            <Reveal className="metric" delay={0.18}>
              <div className="metric-value">SHA-256</div>
              <div className="metric-label">Chained, tamper-evident audit log</div>
            </Reveal>
          </div>
        </div>
      </section>

      {/* ---------- How it works ---------- */}
      <section className="section tight" id="how">
        <div className="container">
          <Reveal className="section-head">
            <div>
              <div className="eyebrow">How it works</div>
              <h2 className="h2">Three steps. One fingerprint. No photo.</h2>
              <p className="lede">
                Matching happens on fingerprints alone, so no person and no server ever needs to hold the image.
              </p>
            </div>
            <Link to="/sandbox" className="btn primary">
              Try the live sandbox
            </Link>
          </Reveal>
          <div className="cards">
            {STEPS.map((s, i) => (
              <Reveal key={s.title} delay={i * 0.09}>
                <article className="card">
                  <div className="card-icon">{s.icon}</div>
                  <div className="card-num">0{i + 1}</div>
                  <h3 className="h3">{s.title}</h3>
                  <p>{s.body}</p>
                </article>
              </Reveal>
            ))}
          </div>
        </div>
      </section>

      {/* ---------- Take action ---------- */}
      <section className="section band" id="action">
        <div className="container">
          <Reveal>
            <div className="eyebrow">Take action</div>
            <h2 className="h2">What do you need to do?</h2>
          </Reveal>
          <div className="actions">
            {ACTIONS.map((a, i) => (
              <Reveal key={a.to} delay={i * 0.09}>
                <Link to={a.to} className={`action-card ${i === 0 ? "dark on-dark" : ""}`}>
                  <span className="action-icon">{a.icon}</span>
                  <h3>{a.title}</h3>
                  <p>{a.body}</p>
                  <span className="action-go">
                    {a.cta} <ArrowRight />
                  </span>
                </Link>
              </Reveal>
            ))}
          </div>
          <p className="actions-note">
            Just exploring? Test the hashing and webhook pipeline in the live{" "}
            <Link className="text-link" to="/sandbox">
              sandbox
            </Link>
            .
          </p>
        </div>
      </section>

      {/* ---------- Privacy by design ---------- */}
      <section className="section">
        <div className="container split">
          <Reveal>
            <div className="eyebrow">Privacy by design</div>
            <h2 className="h2">The whole request fits on one line.</h2>
            <p className="lede">
              There's no account to create and nothing personal to type. What reaches the server is a fingerprint, and
              the secrets that prove a case is yours are stored only as hashes.
            </p>
            <ul className="checklist">
              <li>
                <CheckIcon />
                No photos, names, emails or phone numbers
              </li>
              <li>
                <CheckIcon />
                Secret keys and PINs stored only as one-way hashes
              </li>
              <li>
                <CheckIcon />
                IP addresses never written to the database
              </li>
            </ul>
            <div className="row" style={{ marginTop: 32 }}>
              <Link to="/privacy" className="btn">
                Read the privacy policy <ArrowRight />
              </Link>
            </div>
          </Reveal>
          <Reveal delay={0.1}>
            <figure className="request-card" style={{ margin: 0 }}>
              <pre>
                <b>POST</b> /api/hashes{"\n"}content-type: application/json{"\n\n"}
                {"{"}
                {"\n"}  <b>"hash"</b>: "f8f8f0cee0f4a84f06370a32038f67f0{"\n"}           b36e2ed596623e1d33e6339c4e9c9b22"{"\n"}
                {"}"}
              </pre>
              <figcaption>That's everything that leaves your device.</figcaption>
            </figure>
          </Reveal>
        </div>
      </section>

      {/* ---------- FAQ ---------- */}
      <section className="section tight" id="faq">
        <div className="container faq">
          <Reveal>
            <div className="eyebrow">FAQ</div>
            <h2 className="h2">Questions, answered plainly</h2>
            <p className="lede">
              Something missing? The <Link className="text-link" to="/docs">API reference</Link> covers the details.
            </p>
          </Reveal>
          <Reveal delay={0.1}>
            <Accordion items={FAQ} />
          </Reveal>
        </div>
      </section>

      {/* ---------- Closing CTA ---------- */}
      <section className="section closing">
        <div className="container">
          <Reveal>
            <h2 className="h2">See it for yourself.</h2>
            <p className="lede">Pick a test image, watch the fingerprint appear, and check that nothing else leaves.</p>
            <div className="row">
              <Link to="/sandbox" className="btn primary">
                Open the sandbox
              </Link>
              <Link to="/docs" className="text-link">
                Read the API docs
              </Link>
            </div>
          </Reveal>
        </div>
      </section>
    </>
  );
}
