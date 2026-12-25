import { Reveal } from "../components/Reveal";
import { useHealth } from "../health";
import { usePageMeta } from "../meta";
import { Sandbox as SandboxTabs } from "../sandbox/Sandbox";

export default function Sandbox() {
  usePageMeta(
    "Sandbox · Unseen",
    "Try the hashing and webhook pipeline with a test image: fingerprint it on your device, watch a platform block copies, then withdraw it.",
  );
  const { online, apiUp } = useHealth();

  return (
    <>
      <header className="page-head">
        <div className="container">
          <Reveal className="sandbox-head">
            <div>
              <div className="eyebrow">Live sandbox</div>
              <h1 className="display">Try it with a test image.</h1>
              <p className="lede">
                Everything below talks to the real API. Use test images only, never a real intimate image. Sandbox
                cases expire automatically.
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
