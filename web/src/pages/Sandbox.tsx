import { Link } from "react-router";
import { Reveal } from "../components/Reveal";
import { useHealth } from "../health";
import { usePageMeta } from "../meta";
import { Sandbox as SandboxTabs } from "../sandbox/Sandbox";

export default function Sandbox() {
  usePageMeta(
    "Developer sandbox · Unseen",
    "Developer and webhook pipeline demo. Try the hashing and webhook pipeline with a test image: fingerprint it on your device, watch a platform block copies, then withdraw it.",
  );
  const { online, apiUp } = useHealth();

  return (
    <>
      <header className="page-head">
        <div className="container">
          <Reveal className="sandbox-head">
            <div>
              <div className="eyebrow">Developer &amp; webhook pipeline demo</div>
              <h1 className="display">Try it with a test image.</h1>
              <p className="lede">
                A 24-hour test environment for the hashing and webhook pipeline. Use test images only,
                never a real intimate image. Nothing here is reviewed or filed, and sandbox cases expire automatically.
              </p>
              <p className="note">
                Reporting a real image?{" "}
                <Link className="text-link" to="/intake">
                  File a case
                </Link>{" "}
                instead.
              </p>
            </div>
            <div className="status-pills" role="status">
              <span className={`pill ${online ? "ok" : "warn"}`}>
                <i aria-hidden="true" />
                {online ? "Online" : "Offline: hashing still works"}
              </span>
              <span className={`pill ${apiUp ? "ok" : apiUp === null ? "" : "bad"}`}>
                <i aria-hidden="true" />
                {apiUp === null ? "Checking API…" : apiUp ? "API connected" : "API not reachable"}
              </span>
            </div>
          </Reveal>
        </div>
      </header>
      <section className="section band sandbox-section">
        <div className="container">
          <h2 className="sr-only">Sandbox tools</h2>
          <SandboxTabs />
        </div>
      </section>
    </>
  );
}
