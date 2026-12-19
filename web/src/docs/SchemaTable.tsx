import { constraints, flatten, refName, typeLabel, type Schema, type Spec } from "./spec";
import { Inline } from "./Prose";

/** A schema's type, with a link to its definition when it is a named schema. */
export function TypeRef({ schema }: { schema?: Schema }) {
  const target = schema?.$ref ?? (schema?.allOf?.length === 1 ? schema.allOf[0].$ref : undefined) ?? schema?.items?.$ref;
  const label = typeLabel(schema);
  if (!target) return <span className="type">{label}</span>;
  const name = refName(target);
  const [before, after] = label.split(name);
  return (
    <span className="type">
      {before}
      <a href={`#schema-${name}`}>{name}</a>
      {after}
    </span>
  );
}

/** The fields of an object schema as a table. Non-object schemas show their type. */
export function SchemaTable({ spec, schema }: { spec: Spec; schema?: Schema }) {
  const s = flatten(spec, schema);
  if (!s) return null;
  if (!s.properties) {
    return (
      <p className="op-desc">
        <TypeRef schema={schema} />
        {s.enum && (
          <span className="enum-list">
            {s.enum.map((v) => (
              <code key={String(v)}>{JSON.stringify(v)}</code>
            ))}
          </span>
        )}
      </p>
    );
  }
  const required = new Set(s.required ?? []);
  return (
    <table className="ptable">
      <thead>
        <tr>
          <th scope="col">Field</th>
          <th scope="col">Type</th>
          <th scope="col">Description</th>
        </tr>
      </thead>
      <tbody>
        {Object.entries(s.properties).map(([name, prop]) => (
          <tr key={name}>
            <td>
              <code>{name}</code>
              {required.has(name) && <span className="req">required</span>}
            </td>
            <td>
              <TypeRef schema={prop} />
            </td>
            <td>
              {prop.description && <Inline text={prop.description.replace(/\s*\n\s*/g, " ")} />}
              {constraints(prop).map((c) => (
                <span key={c} className="constraint">
                  {c}
                </span>
              ))}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
