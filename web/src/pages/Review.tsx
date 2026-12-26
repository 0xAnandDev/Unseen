import { NetworkOnly } from "../components/OfflineState";
import { Reveal } from "../components/Reveal";
import { usePageMeta } from "../meta";
import { Console } from "../review/Console";
import { ReviewerSessionProvider, useReviewerSession } from "../review/ReviewerSession";
import { ReviewerSignIn } from "../review/ReviewerSignIn";

export default function Review() {
  usePageMeta("Reviewer portal · Unseen", "For Unseen reviewers: check cases waiting for review and decide on them.");
  return (
    <>
      <header className="page-head">
        <div className="container">
          <Reveal>
            <div className="eyebrow">Reviewer portal</div>
            <h1 className="display">Decide without seeing.</h1>
            <p className="lede">
              For Unseen reviewers. You see answers, fingerprints and a short complaint summary, never an image.
            </p>
          </Reveal>
        </div>
      </header>
      <section className="section band case-section">
        <div className="container narrow">
          <NetworkOnly>
            <ReviewerSessionProvider>
              <Desk />
            </ReviewerSessionProvider>
          </NetworkOnly>
        </div>
      </section>
    </>
  );
}

function Desk() {
  const { session } = useReviewerSession();
  return session ? <Console session={session} /> : <ReviewerSignIn />;
}
