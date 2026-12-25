import { useState } from "react";
import { BASE } from "../lib/api";
import { CodeBlock } from "./CodeBlock";
import { curl, exampleBody, fillPath, params, type Endpoint, type Spec } from "./spec";

interface Result {
  status: number;
  statusText: string;
  ms: number;
  body: string;
}

/** Sends a real request to the API from this page (public endpoints only). */
export function TryIt({ spec, endpoint }: { spec: Spec; endpoint: Endpoint }) {
  const pathParams = params(spec, endpoint.op).filter((p) => p.in === "path");
  const [values, setValues] = useState<Record<string, string>>({});
  const initialBody = exampleBody(spec, endpoint.op);
  const [body, setBody] = useState(initialBody ?? "");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Result | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function send() {
    setBusy(true);
    setError(null);
    setResult(null);
    const started = performance.now();
    try {
      if (initialBody !== null) JSON.parse(body);
      const res = await fetch(BASE + fillPath(endpoint.path, values), {
        method: endpoint.method.toUpperCase(),
        headers: initialBody !== null ? { "content-type": "application/json" } : undefined,
        body: initialBody !== null ? body : undefined,
        cache: "no-store",
      });
      const text = await res.text();
      let pretty = text;
      try {
        pretty = JSON.stringify(JSON.parse(text), null, 2);
      } catch {
        // Not JSON: show it as it came.
      }
      setResult({ status: res.status, statusText: res.statusText, ms: performance.now() - started, body: pretty || "(empty body)" });
    } catch (e) {
      setError(
        e instanceof SyntaxError
          ? "The request body isn't valid JSON."
          : "Couldn't reach the API. Is it running, and does it allow this site (ALLOWED_ORIGINS)?",
      );
    } finally {
      setBusy(false);
    }
  }

  const missing = pathParams.some((p) => !values[p.name]?.trim());

  return (
    <div className="tryit">
      <div className="tryit-head">
        <strong>Try it</strong>
        <span className="muted" style={{ fontSize: 13 }}>
          Sends a real request to {BASE || "this site's API"}
        </span>
      </div>
      {pathParams.map((p) => (
        <label key={p.name} className="field">
          <span>{p.name}</span>
          <input
            value={values[p.name] ?? ""}
            placeholder={p.description ?? p.name}
            spellCheck={false}
            onChange={(e) => setValues((v) => ({ ...v, [p.name]: e.target.value }))}
          />
        </label>
      ))}
      {initialBody !== null && (
        <label className="field">
          <span>Request body (JSON)</span>
          <textarea value={body} spellCheck={false} onChange={(e) => setBody(e.target.value)} />
        </label>
      )}
      <div className="row">
        <button type="button" className="btn primary small" onClick={send} disabled={busy || missing}>
          {busy ? "Sending…" : "Send request"}
        </button>
        {initialBody !== null && body !== initialBody && (
          <button type="button" className="btn small" onClick={() => setBody(initialBody)}>
            Reset body
          </button>
        )}
      </div>
      {error && <p className="error">{error}</p>}
      {result && (
        <div className="tryit-result" aria-live="polite">
          <div className="tryit-status">
            <b>
              {result.status} {result.statusText}
            </b>{" "}
            in {result.ms.toFixed(0)} ms
          </div>
          <CodeBlock code={result.body} label="Response" />
        </div>
      )}
      <div style={{ marginTop: 16 }}>
        <CodeBlock code={curl(spec, endpoint, BASE || window.location.origin, initialBody !== null ? body : null, values)} label="curl" />
      </div>
    </div>
  );
}
