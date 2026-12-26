import { NetworkOnly } from "../components/OfflineState";
import { SafetyNote } from "../components/QuickExit";
import { Reveal } from "../components/Reveal";
import { Dashboard } from "../case/Dashboard";
import { PinCard } from "../case/PinCard";
import { SignIn } from "../case/SignIn";
import { useCaseSession } from "../case/CaseSession";
import { usePageMeta } from "../meta";

export default function Case() {
  usePageMeta("Check a case · Unseen", "Sign in with your case number and recovery PIN to check, submit or withdraw a case.");
  const { session, oneTimePin } = useCaseSession();
  return (
    <>
      <header className="page-head">
        <div className="container">
          <Reveal>
            <div className="eyebrow">Check a case</div>
            <h1 className="display">Your case, only for you.</h1>
            <p className="lede">
              There's no account and no email. Your case number and recovery PIN are the only way in.
            </p>
          </Reveal>
        </div>
      </header>
      <section className="section band case-section">
        <div className="container narrow">
          <SafetyNote />
          {oneTimePin && (
            <div className="panel">
              <PinCard />
            </div>
          )}
          <NetworkOnly>{session ? <Dashboard session={session} /> : <SignIn />}</NetworkOnly>
        </div>
      </section>
    </>
  );
}
