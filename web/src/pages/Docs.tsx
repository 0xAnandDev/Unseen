import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { OfflineState } from "../components/OfflineState";
import { useHealth } from "../health";
import { CodeBlock } from "../docs/CodeBlock";
import { Inline, Prose } from "../docs/Prose";
import { SchemaTable, TypeRef } from "../docs/SchemaTable";
import { TryIt } from "../docs/TryIt";
import {
  authHeaders,
  canTry,
  constraints,
  curl,
  deref,
  describeTier,
  endpoints,
  groupByTag,
  params,
  requestSchema,
  type Endpoint,
  type Response,
  type Spec,
} from "../docs/spec";
import { BASE } from "../lib/api";
import { usePageMeta } from "../meta";

const SPEC_URL = `${BASE}/api/openapi.json`;

type State = { kind: "loading" } | { kind: "unreachable" } | { kind: "error"; message: string } | { kind: "ready"; spec: Spec };

export default function Docs() {
  usePageMeta("API reference · Unseen", "Interactive reference for the Unseen API, generated from its live OpenAPI document.");
  const [state, setState] = useState<State>({ kind: "loading" });
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    let alive = true;
    setState({ kind: "loading" });
    fetch(SPEC_URL, { cache: "no-store" })
      .then(async (res) => {
        // A 5xx without JSON comes from a proxy in front of an API that is down.
        if (res.status >= 500 && !res.headers.get("content-type")?.includes("json")) throw new TypeError();
        if (!res.ok) throw new Error(`The API answered HTTP ${res.status}.`);
        const spec = (await res.json()) as Spec;
        if (!spec?.paths) throw new Error("That isn't an OpenAPI document.");
        if (alive) setState({ kind: "ready", spec });
      })
      .catch((e: unknown) => {
        if (!alive) return;
        // fetch() throws a TypeError when no answer arrives.
        if (e instanceof TypeError) setState({ kind: "unreachable" });
        else setState({ kind: "error", message: e instanceof Error ? e.message : "Could not load the API description." });
      });
    return () => {
      alive = false;
    };
  }, [attempt]);

  // Load by itself when the connection comes back.
  const { online, apiUp } = useHealth();
  const unreachable = useRef(false);
  unreachable.current = state.kind === "unreachable";
  useEffect(() => {
    if (online && apiUp && unreachable.current) setAttempt((n) => n + 1);
  }, [online, apiUp]);

  // Jump to #anchor once the spec has rendered (a deep link arrives before the content).
  useEffect(() => {
    if (state.kind !== "ready" || !window.location.hash) return;
    requestAnimationFrame(() => document.getElementById(decodeURIComponent(window.location.hash.slice(1)))?.scrollIntoView());
  }, [state.kind]);

  return (
    <>
      <header className="page-head">
        <div className="container">
          <div className="eyebrow">API reference</div>
          <h1 className="display">{state.kind === "ready" ? state.spec.info.title : "Unseen API"}</h1>
          <div className="docs-meta">
            {state.kind === "ready" && (
              <span>
                Version <code>{state.spec.info.version}</code> · OpenAPI <code>{state.spec.openapi}</code>
              </span>
            )}
            <span>
              Base URL <code>{BASE || window.location.origin}</code>
            </span>
            <a className="text-link" href={SPEC_URL} target="_blank" rel="noopener noreferrer">
              Download openapi.json
            </a>
          </div>
          {state.kind === "ready" && <Prose className="docs-intro" text={state.spec.info.description} />}
        </div>
      </header>

      <div className="container">
        {state.kind === "loading" && <p className="docs-state">Loading the live API description…</p>}
        {state.kind === "unreachable" && (
          <OfflineState onRetry={() => setAttempt((n) => n + 1)}>
            This page is built from the live API, so it needs a connection.
          </OfflineState>
        )}
        {state.kind === "error" && (
          <div className="docs-state">
            <p className="error" style={{ marginTop: 0 }}>
              {state.message}
            </p>
            <p className="note">
              This page reads <code>{SPEC_URL}</code> from the running API, so it is always current.
            </p>
            <button type="button" className="btn" style={{ marginTop: 20 }} onClick={() => setAttempt((n) => n + 1)}>
              Try again
            </button>
          </div>
        )}
        {state.kind === "ready" && <Reference spec={state.spec} />}
      </div>
    </>
  );
}

function Reference({ spec }: { spec: Spec }) {
  const all = useMemo(() => endpoints(spec), [spec]);
  const groups = useMemo(() => groupByTag(spec, all), [spec, all]);
  const schemas = Object.entries(spec.components?.schemas ?? {});

  return (
    <div className="docs-layout">
      <aside className="docs-nav" aria-label="Endpoints">
        {groups.map((g) => (
          <div key={g.name}>
            <h4>{g.name}</h4>
            <ul>
              {g.endpoints.map((e) => (
                <li key={e.id}>
                  <a href={`#${e.id}`}>
                    <span className={`method ${e.method}`}>{e.method.toUpperCase()}</span>
                    <code>
                      <WrappablePath path={e.path} />
                    </code>
                  </a>
                </li>
              ))}
            </ul>
          </div>
        ))}
        {schemas.length > 0 && (
          <div>
            <h4>Schemas</h4>
            <ul>
              <li>
                <a href="#schemas">All schemas</a>
              </li>
            </ul>
          </div>
        )}
      </aside>

      <div>
        <label className="docs-mobile-nav">
          <span className="sr-only">Jump to an endpoint</span>
          <select
            defaultValue=""
            onChange={(e) => {
              if (e.target.value) document.getElementById(e.target.value)?.scrollIntoView();
            }}
          >
            <option value="" disabled>
              Jump to an endpoint…
            </option>
            {all.map((e) => (
              <option key={e.id} value={e.id}>
                {e.method.toUpperCase()} {e.path}
              </option>
            ))}
          </select>
        </label>

        {groups.map((g) => (
          <section key={g.name}>
            <header className="tag-head" id={`tag-${g.name}`}>
              <h2>{g.name}</h2>
              {g.description && (
                <p>
                  <Inline text={g.description} />
                </p>
              )}
            </header>
            {g.endpoints.map((e) => (
              <Operation key={e.id} spec={spec} endpoint={e} />
            ))}
          </section>
        ))}

        {schemas.length > 0 && (
          <section>
            <header className="tag-head" id="schemas">
              <h2>Schemas</h2>
              <p>The shapes of request and response bodies.</p>
            </header>
            {schemas.map(([name, schema]) => (
              <article key={name} className="schema" id={`schema-${name}`}>
                <h3>{name}</h3>
                {schema.description && <Prose text={schema.description} />}
                <SchemaTable spec={spec} schema={schema} />
              </article>
            ))}
          </section>
        )}
      </div>
    </div>
  );
}

/** A path that may break onto a second line before a slash, so the sidebar never cuts it off. */
function WrappablePath({ path }: { path: string }) {
  return path.split(/(?=\/)/).map((part, i) => (
    <Fragment key={i}>
      {i > 0 && <wbr />}
      {part}
    </Fragment>
  ));
}

function Operation({ spec, endpoint }: { spec: Spec; endpoint: Endpoint }) {
  const { op, method, path } = endpoint;
  const ps = params(spec, op);
  const body = requestSchema(spec, op);
  const responses = Object.entries(op.responses ?? {});
  const tier = op["x-rate-limit-tier"];
  const auth = authHeaders(spec, op);
  const scopes = (op.security ?? []).flatMap((r) => Object.values(r).flat());

  return (
    <article className="op" id={endpoint.id}>
      <div className="op-title">
        <span className={`method ${method}`}>{method.toUpperCase()}</span>
        <h3>{path}</h3>
      </div>
      {op.summary && <Prose className="op-summary" text={op.summary} />}
      {op.description && <Prose className="op-desc" text={op.description} />}
      <div className="op-badges">
        {auth.length === 0 ? (
          <span className="op-badge">No authentication</span>
        ) : (
          auth.map((h) => (
            <span key={h} className="op-badge">
              Header <code>{h.split(":")[0]}</code>
            </span>
          ))
        )}
        {scopes.length > 0 && <span className="op-badge">Scope {scopes.join(", ")}</span>}
        {tier && <span className="op-badge">{describeTier(tier)}</span>}
        {op.deprecated && <span className="op-badge">Deprecated</span>}
      </div>

      <div className="op-cols">
        <div>
          {ps.length > 0 && (
            <>
              <h4>Parameters</h4>
              <table className="ptable">
                <thead>
                  <tr>
                    <th scope="col">Name</th>
                    <th scope="col">In</th>
                    <th scope="col">Description</th>
                  </tr>
                </thead>
                <tbody>
                  {ps.map((p) => (
                    <tr key={`${p.in}-${p.name}`}>
                      <td>
                        <code>{p.name}</code>
                        {p.required && <span className="req">required</span>}
                      </td>
                      <td>
                        {p.in}
                        <br />
                        <TypeRef schema={p.schema} />
                      </td>
                      <td>
                        {p.description && <Inline text={p.description} />}
                        {constraints(p.schema).map((c) => (
                          <span key={c} className="constraint">
                            {c}
                          </span>
                        ))}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </>
          )}

          {body && (
            <>
              <h4>Request body</h4>
              <SchemaTable spec={spec} schema={body} />
            </>
          )}

          <h4>Responses</h4>
          <ul className="responses">
            {responses.map(([code, raw]) => {
              const r = deref<Response>(spec, raw);
              const schema = r?.content?.["application/json"]?.schema;
              return (
                <li key={code}>
                  <span className={`code${code.startsWith("2") ? "" : " err"}`}>{code}</span>
                  <span>
                    {r?.description && <Inline text={r.description} />}
                    {schema && (
                      <>
                        {" "}
                        · <TypeRef schema={schema} />
                      </>
                    )}
                  </span>
                </li>
              );
            })}
          </ul>
        </div>

        <div>
          {canTry(endpoint) ? (
            <TryIt spec={spec} endpoint={endpoint} />
          ) : (
            <>
              <h4>Example</h4>
              <CodeBlock code={curl(spec, endpoint, BASE || window.location.origin)} label="curl" />
              <p className="note">
                {endpoint.tag === "cases"
                  ? "Real-case endpoints can't be called from this page, so no test reports are created by accident."
                  : "Needs a credential, so it can't be called from this page."}
              </p>
            </>
          )}
        </div>
      </div>
    </article>
  );
}
