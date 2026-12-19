import { useId } from "react";

/**
 * The "eclipse" mark: a disc with an offset disc cut out of it, leaving a crescent.
 * Everything is drawn in currentColor, so the mark follows the text colour around it
 * (white over the hero and footer, charcoal on the white nav).
 */
export function LogoMark({ size = 22 }: { size?: number }) {
  const id = "eclipse-" + useId().replace(/[^a-zA-Z0-9_-]/g, "");
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <defs>
        <mask id={id}>
          <rect width="24" height="24" fill="#fff" />
          <circle cx="16.2" cy="7.8" r="8.2" fill="#000" />
        </mask>
      </defs>
      <circle cx="12" cy="12" r="10" fill="currentColor" mask={`url(#${id})`} />
    </svg>
  );
}

/** Mark + UNSEEN wordmark. */
export function Logo() {
  return (
    <span className="logo">
      <LogoMark />
      <span className="logo-word">UNSEEN</span>
    </span>
  );
}
