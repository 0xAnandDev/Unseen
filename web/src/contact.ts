/** The author's public profiles, as listed on the portfolio site. Used in the footer. */
export const CONTACT = [
  { id: "github", label: "GitHub", href: "https://github.com/0xAnandDev" },
  { id: "x", label: "X (Twitter)", href: "https://x.com/AnandBlockchain" },
  { id: "linkedin", label: "LinkedIn", href: "https://linkedin.com/in/anand-blockchain" },
  { id: "email", label: "Email", href: "mailto:anand.doddi.dev@gmail.com" },
  { id: "portfolio", label: "Portfolio", href: "https://0xanandportfolio.vercel.app/" },
] as const;

export type ContactId = (typeof CONTACT)[number]["id"];

/** Web links open in a new tab; a mailto: link must not. */
export const linkProps = (href: string) =>
  href.startsWith("http") ? ({ target: "_blank", rel: "noopener noreferrer" } as const) : {};
