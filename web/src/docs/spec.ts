/**
 * Just enough of OpenAPI 3.1 to render our own API reference: types for the parts we
 * read, $ref resolution, readable type labels, example bodies and curl commands.
 */

export interface Schema {
  $ref?: string;
  type?: string | string[];
  title?: string;
  description?: string;
  format?: string;
  properties?: Record<string, Schema>;
  required?: string[];
  items?: Schema;
  allOf?: Schema[];
  oneOf?: Schema[];
  anyOf?: Schema[];
  enum?: unknown[];
  const?: unknown;
  example?: unknown;
  examples?: unknown[];
  default?: unknown;
  minimum?: number;
  maximum?: number;
  minLength?: number;
  maxLength?: number;
  minItems?: number;
  maxItems?: number;
  pattern?: string;
}

export interface Parameter {
  $ref?: string;
  name: string;
  in: "path" | "query" | "header" | "cookie";
  required?: boolean;
  description?: string;
  schema?: Schema;
  example?: unknown;
}

export interface MediaType {
  schema?: Schema;
  example?: unknown;
}

export interface Response {
  $ref?: string;
  description?: string;
  headers?: Record<string, { description?: string; schema?: Schema }>;
  content?: Record<string, MediaType>;
}

export interface RateTier {
  name: string;
  burst: number;
  replenish_every_ms: number;
}

export interface Operation {
  tags?: string[];
  summary?: string;
  description?: string;
  operationId?: string;
  parameters?: Parameter[];
  requestBody?: { $ref?: string; required?: boolean; description?: string; content?: Record<string, MediaType> };
  responses?: Record<string, Response>;
  security?: Record<string, string[]>[];
  deprecated?: boolean;
  "x-rate-limit-tier"?: RateTier;
}

export interface SecurityScheme {
  type: string;
  scheme?: string;
  bearerFormat?: string;
  in?: string;
  name?: string;
  description?: string;
}

export interface Spec {
  openapi: string;
  info: { title: string; description?: string; version: string; license?: { name: string } };
  servers?: { url: string; description?: string }[];
  tags?: { name: string; description?: string }[];
  paths: Record<string, Record<string, Operation>>;
  components?: {
    schemas?: Record<string, Schema>;
    responses?: Record<string, Response>;
    parameters?: Record<string, Parameter>;
    securitySchemes?: Record<string, SecurityScheme>;
  };
}

export const METHODS = ["get", "post", "put", "patch", "delete"] as const;

export interface Endpoint {
  /** Used for the anchor: the operationId, or method + path. */
  id: string;
  method: (typeof METHODS)[number];
  path: string;
  op: Operation;
  tag: string;
}

/** The last part of a "#/components/schemas/Name" reference. */
export const refName = (ref: string) => ref.split("/").pop() ?? ref;

/** Follow a local "#/..." reference. Unknown references resolve to undefined. */
export function lookup<T>(spec: Spec, ref: string): T | undefined {
  if (!ref.startsWith("#/")) return undefined;
  let node: unknown = spec;
  for (const raw of ref.slice(2).split("/")) {
    const key = raw.replace(/~1/g, "/").replace(/~0/g, "~");
    if (node === null || typeof node !== "object") return undefined;
    node = (node as Record<string, unknown>)[key];
  }
  return node as T | undefined;
}

/** Follow $ref chains (bounded, so a cycle can't hang the page). */
export function deref<T extends { $ref?: string }>(spec: Spec, obj: T | undefined): T | undefined {
  let cur = obj;
  for (let i = 0; i < 16 && cur?.$ref; i++) cur = lookup<T>(spec, cur.$ref);
  return cur;
}

/** Every operation, in document order, with the tag it is listed under. */
export function endpoints(spec: Spec): Endpoint[] {
  const out: Endpoint[] = [];
  for (const [path, item] of Object.entries(spec.paths ?? {})) {
    for (const method of METHODS) {
      const op = item[method];
      if (!op) continue;
      out.push({
        id: op.operationId ?? `${method}-${path.replace(/[^a-z0-9]+/gi, "-")}`,
        method,
        path,
        op,
        tag: op.tags?.[0] ?? "other",
      });
    }
  }
  return out;
}

/** Endpoints grouped by tag, in the order the spec's tag list gives (then any others). */
export function groupByTag(spec: Spec, list: Endpoint[]) {
  const order = (spec.tags ?? []).map((t) => t.name);
  for (const e of list) if (!order.includes(e.tag)) order.push(e.tag);
  return order
    .map((name) => ({
      name,
      description: spec.tags?.find((t) => t.name === name)?.description,
      endpoints: list.filter((e) => e.tag === name),
    }))
    .filter((g) => g.endpoints.length > 0);
}

/** "string", "integer | null", "array of Match", "Name" (for a reference), "a | b" for enums. */
export function typeLabel(s: Schema | undefined): string {
  if (!s) return "any";
  if (s.$ref) return refName(s.$ref);
  if (s.allOf?.length === 1) return typeLabel(s.allOf[0]);
  const alts = s.oneOf ?? s.anyOf;
  if (alts) return alts.map(typeLabel).join(" | ");
  if (s.enum) return s.enum.map((v) => JSON.stringify(v)).join(" | ");
  const types = Array.isArray(s.type) ? s.type : s.type ? [s.type] : [];
  const nullable = types.includes("null");
  const main = types.filter((t) => t !== "null");
  let label = main.length ? main.join(" | ") : s.properties ? "object" : "any";
  if (main.includes("array")) label = `array of ${typeLabel(s.items)}`;
  if (s.format && main.length === 1 && main[0] !== "array") label += ` (${s.format})`;
  return nullable ? `${label} | null` : label;
}

/** Plain-English limits: "0 to 128", "at least 1 item", "pattern …". */
export function constraints(s: Schema | undefined): string[] {
  if (!s) return [];
  const out: string[] = [];
  if (s.minimum !== undefined && s.maximum !== undefined) out.push(`${s.minimum} to ${s.maximum}`);
  else if (s.minimum !== undefined) out.push(`at least ${s.minimum}`);
  else if (s.maximum !== undefined) out.push(`at most ${s.maximum}`);
  if (s.minLength !== undefined || s.maxLength !== undefined) {
    out.push(s.minLength === s.maxLength ? `exactly ${s.minLength} characters` : `${s.minLength ?? 0} to ${s.maxLength ?? "∞"} characters`);
  }
  if (s.minItems !== undefined || s.maxItems !== undefined) out.push(`${s.minItems ?? 0} to ${s.maxItems ?? "∞"} items`);
  if (s.pattern) out.push(`pattern ${s.pattern}`);
  if (s.default !== undefined) out.push(`default ${JSON.stringify(s.default)}`);
  return out;
}

/** Merge allOf parts into one object schema (references resolved). */
export function flatten(spec: Spec, s: Schema | undefined): Schema | undefined {
  const r = deref(spec, s);
  if (!r?.allOf) return r;
  const merged: Schema = { ...r, allOf: undefined, properties: { ...r.properties }, required: [...(r.required ?? [])] };
  for (const part of r.allOf) {
    const p = flatten(spec, part);
    if (!p) continue;
    Object.assign(merged.properties!, p.properties);
    merged.required!.push(...(p.required ?? []));
    merged.description ??= p.description;
    merged.type ??= p.type;
  }
  return merged;
}

const FORMAT_EXAMPLES: Record<string, unknown> = {
  uuid: "3f6c1a52-8d0e-4b8e-9a4f-2f1c9a7d5e10",
  "date-time": "2026-12-20T10:00:00Z",
  date: "2026-12-20",
  email: "name@example.com",
  uri: "https://example.com",
};

/** A plausible example value, preferring the spec's own examples. */
export function exampleFor(spec: Spec, schema: Schema | undefined, depth = 0): unknown {
  if (!schema || depth > 8) return null;
  if (schema.example !== undefined) return schema.example;
  if (schema.examples?.length) return schema.examples[0];
  if (schema.$ref) return exampleFor(spec, lookup<Schema>(spec, schema.$ref), depth + 1);
  if (schema.allOf) return exampleFor(spec, flatten(spec, schema), depth + 1);
  const alts = schema.oneOf ?? schema.anyOf;
  if (alts?.length) return exampleFor(spec, alts[0], depth + 1);
  if (schema.const !== undefined) return schema.const;
  if (schema.enum?.length) return schema.enum[0];
  if (schema.default !== undefined) return schema.default;

  const types = Array.isArray(schema.type) ? schema.type : schema.type ? [schema.type] : [];
  const type = types.find((t) => t !== "null") ?? (schema.properties ? "object" : undefined);
  switch (type) {
    case "object": {
      const out: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(schema.properties ?? {})) out[k] = exampleFor(spec, v, depth + 1);
      return out;
    }
    case "array": {
      const n = Math.max(1, schema.minItems ?? 1);
      return Array.from({ length: Math.min(n, 3) }, () => exampleFor(spec, schema.items, depth + 1));
    }
    case "string":
      return (schema.format && FORMAT_EXAMPLES[schema.format]) ?? "string";
    case "integer":
    case "number":
      return schema.minimum ?? 0;
    case "boolean":
      return true;
    default:
      return null;
  }
}

/** The JSON schema of an operation's request body, if it has one. */
export function requestSchema(spec: Spec, op: Operation): Schema | undefined {
  const body = deref(spec, op.requestBody);
  return body?.content?.["application/json"]?.schema;
}

/** Example request body text, or null when the operation takes none. */
export function exampleBody(spec: Spec, op: Operation): string | null {
  const body = deref(spec, op.requestBody);
  const media = body?.content?.["application/json"];
  if (!media) return null;
  const value = media.example ?? exampleFor(spec, media.schema);
  return JSON.stringify(value, null, 2);
}

/** Parameters with references resolved. */
export function params(spec: Spec, op: Operation): Parameter[] {
  return (op.parameters ?? []).map((p) => deref(spec, p)).filter((p): p is Parameter => !!p);
}

/** Replace {name} in a path with values (URL-encoded). Missing values keep their placeholder. */
export function fillPath(path: string, values: Record<string, string>): string {
  return path.replace(/\{([^}]+)\}/g, (m, name: string) => (values[name] ? encodeURIComponent(values[name]) : m));
}

/** Headers an operation's security needs, as curl -H placeholders. */
export function authHeaders(spec: Spec, op: Operation): string[] {
  const out: string[] = [];
  for (const req of op.security ?? []) {
    for (const name of Object.keys(req)) {
      const scheme = spec.components?.securitySchemes?.[name];
      if (!scheme) continue;
      if (scheme.type === "http" && scheme.scheme === "bearer") out.push("Authorization: Bearer <token>");
      else if (scheme.type === "apiKey" && scheme.in === "header" && scheme.name) out.push(`${scheme.name}: <${name}>`);
    }
  }
  return out;
}

/** A copy-paste curl command for an operation. */
export function curl(spec: Spec, e: Endpoint, base: string, body?: string | null, pathValues: Record<string, string> = {}): string {
  const url = (base || "https://<api-host>") + fillPath(e.path, pathValues);
  const lines = [`curl -X ${e.method.toUpperCase()} '${url}'`];
  for (const h of authHeaders(spec, e.op)) lines.push(`  -H '${h}'`);
  const b = body === undefined ? exampleBody(spec, e.op) : body;
  if (b) {
    lines.push(`  -H 'content-type: application/json'`);
    let compact = b;
    try {
      compact = JSON.stringify(JSON.parse(b));
    } catch {
      // Not valid JSON (yet): show it as typed.
    }
    lines.push(`  -d '${compact.replace(/'/g, "'\\''")}'`);
  }
  return lines.join(" \\\n");
}

/**
 * The docs page may only send real requests for public sandbox and service calls:
 * no credentials, and nothing that would open a real (intake) case.
 */
export const canTry = (e: Endpoint) => !e.op.security?.length && e.tag !== "cases";

/** "standard tier: bursts of 10, one more every 0.5 s". */
export function describeTier(t: RateTier): string {
  const secs = t.replenish_every_ms / 1000;
  return `${t.name} tier: bursts of ${t.burst}, then one more every ${secs} s`;
}
