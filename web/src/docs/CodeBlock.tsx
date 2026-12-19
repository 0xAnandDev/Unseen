import { CopyButton } from "../sandbox/CopyButton";

export function CodeBlock({ code, label }: { code: string; label: string }) {
  return (
    <div className="codeblock">
      <div className="codeblock-bar">
        <span>{label}</span>
        <CopyButton text={code} />
      </div>
      <pre>
        <code>{code}</code>
      </pre>
    </div>
  );
}
