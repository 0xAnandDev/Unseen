import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { useCaseSession } from "../case/CaseSession";
import { CheckStep } from "../case/CheckStep";
import { DetailsStep } from "../case/DetailsStep";
import { ImagesStep } from "../case/ImagesStep";
import { KeyStep, Sent } from "../case/KeyStep";
import { PinCard } from "../case/PinCard";
import { SafetyQuestions, Under18Help } from "../case/SafetyQuestions";
import { HelplineStrip } from "../components/HelplineStrip";
import { NetworkOnly } from "../components/OfflineState";
import { SafetyNote } from "../components/QuickExit";
import { Reveal } from "../components/Reveal";
import { nextStep } from "../lib/safety";
import { usePageMeta } from "../meta";

export default function Intake() {
  usePageMeta(
    "File a case · Unseen",
    "Open a case without uploading anything. Your images are fingerprinted on your device and only the fingerprints are sent.",
  );
  const { oneTimePin, intake } = useCaseSession();
  const [sent, setSent] = useState<string | null>(null);
  const section = useRef<HTMLElement>(null);

  // The steps are not in the address or the browser's history: Quick exit can only replace
  // the current entry, so every extra one would be a way back to this page.
  const showing = oneTimePin ? "key" : sent ? "sent" : intake.step;
  // The button that was pressed is gone, so move focus and view to the new step.
  const shown = useRef(showing);
  useEffect(() => {
    if (shown.current === showing) return;
    shown.current = showing;
    if (showing === "key") return; // PinCard brings itself into view
    section.current?.querySelector<HTMLElement>("[data-step-title]")?.focus({ preventScroll: true });
    section.current?.scrollIntoView({ block: "start" });
  }, [showing]);

  function leaveSafety() {
    if (nextStep(intake.answers) === "continue") return intake.setStep("images");
    // Only when they came back and changed their answer: we keep no fingerprint of these.
    intake.images.clear();
    intake.setStep("under-18-help");
  }

  return (
    <>
      <header className="page-head">
        <div className="container">
          <Reveal>
            <div className="eyebrow">File a case</div>
            <h1 className="display">Open a case. Keep your photos.</h1>
            <p className="lede">
              Your browser turns each image into a fingerprint on this device. We receive the fingerprints and the
              answers you choose to send, never the images. We don't ask for your name or your email.
            </p>
          </Reveal>
        </div>
      </header>
      <HelplineStrip />
      <section className="section band case-section" ref={section} aria-label="File a case">
        <div className="container narrow">
          <SafetyNote />
          {oneTimePin?.kind === "opened" ? (
            <KeyStep opened={oneTimePin} onSent={setSent} />
          ) : oneTimePin ? (
            <div className="panel">
              <PinCard />
              <p className="note">
                <Link to="/case">Back to my case</Link>
              </p>
            </div>
          ) : sent ? (
            <Sent caseNumber={sent} />
          ) : intake.step === "safety" ? (
            <SafetyQuestions answers={intake.answers} onChange={intake.setAnswers} onContinue={leaveSafety} />
          ) : intake.step === "under-18-help" ? (
            <Under18Help answers={intake.answers} onBack={() => intake.setStep("safety")} />
          ) : (
            <NetworkOnly>
              {intake.step === "images" ? <ImagesStep /> : intake.step === "details" ? <DetailsStep /> : <CheckStep />}
            </NetworkOnly>
          )}
        </div>
      </section>
    </>
  );
}
