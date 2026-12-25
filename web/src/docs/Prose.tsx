import { Fragment } from "react";

/** Inline `code` spans and **bold**; everything else is plain text. */
export function Inline({ text }: { text: string }) {
  const parts = text.split(/(`[^`]+`|\*\*[^*]+\*\*)/g);
  return (
    <>
      {parts.map((p, i) =>
        p.startsWith("`") && p.endsWith("`") && p.length > 1 ? (
          <code key={i}>{p.slice(1, -1)}</code>
        ) : p.startsWith("**") && p.endsWith("**") && p.length > 3 ? (
          <strong key={i}>{p.slice(2, -2)}</strong>
        ) : (
          <Fragment key={i}>{p}</Fragment>
        ),
      )}
    </>
  );
}

/** The small subset of Markdown our OpenAPI descriptions use: paragraphs and inline code. */
export function Prose({ text, className }: { text?: string; className?: string }) {
  if (!text) return null;
  const paras = text.trim().split(/\n{2,}/);
  return (
    <div className={className}>
      {paras.map((p, i) => (
        <p key={i}>
          <Inline text={p.replace(/\s*\n\s*/g, " ")} />
        </p>
      ))}
    </div>
  );
}
