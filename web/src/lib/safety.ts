/**
 * The questions before anything else on /intake, and where each answer leads. Country is
 * asked, never guessed from an IP address, and is used only on this page: it isn't sent.
 */

export type Country = "in" | "gb" | "us" | "au" | "other";
export type Under18 = "yes" | "no" | "unsure";

export const COUNTRIES: { value: Country; label: string }[] = [
  { value: "in", label: "India" },
  { value: "gb", label: "United Kingdom" },
  { value: "us", label: "United States" },
  { value: "au", label: "Australia" },
  { value: "other", label: "Somewhere else" },
];

export interface SafetyAnswers {
  under18: Under18 | "";
  country: Country | "";
  threat: "yes" | "no" | "";
}

export const NO_ANSWERS: SafetyAnswers = { under18: "", country: "", threat: "" };

/** Where the answers lead: anything but a clear "no" to under-18 stops here. */
export function nextStep(a: SafetyAnswers): "unanswered" | "under-18-help" | "continue" {
  if (!a.country || !a.under18) return "unanswered";
  if (a.under18 !== "no") return "under-18-help";
  return a.threat ? "continue" : "unanswered";
}

export interface HelpLink {
  name: string;
  /** https: or tel: */
  href: string;
  /** The words of the link. */
  link: string;
  detail: string;
}

/** For every country, and also for adults whose images were taken when they were under 18. */
export const TAKE_IT_DOWN: HelpLink = {
  name: "Take It Down",
  href: "https://takeitdown.ncmec.org",
  link: "takeitdown.ncmec.org",
  detail:
    "Free and anonymous, from any country, for images taken when you were under 18, even if you're older now. The image stays on your device: only its fingerprint is shared with platforms.",
};

const UNDER_18: Record<Country, HelpLink[]> = {
  in: [
    {
      name: "Child Helpline",
      href: "tel:1098",
      link: "Call 1098",
      detail: "For anyone under 18 who needs help. In an emergency call 112.",
    },
    {
      name: "Cyber crime helpline",
      href: "tel:1930",
      link: "Call 1930",
      detail: "The national helpline for online crime.",
    },
    {
      name: "National Cyber Crime Reporting Portal",
      href: "https://cybercrime.gov.in",
      link: "cybercrime.gov.in",
      detail: "Sexual images of anyone under 18 can be reported here without giving your name.",
    },
  ],
  gb: [
    {
      name: "Report Remove, from Childline and the IWF",
      href: "https://www.childline.org.uk/info-advice/bullying-abuse-safety/online-mobile-safety/report-remove/",
      link: "Childline: Report Remove",
      detail:
        "For people under 18 in the UK. Unlike Take It Down, you send them the image itself, and illegal images are passed to the police.",
    },
  ],
  us: [
    {
      name: "NCMEC CyberTipline",
      href: "https://report.cybertip.org",
      link: "report.cybertip.org",
      detail: "Report it here if the image is already online or someone is threatening you.",
    },
    {
      name: "NCMEC by phone",
      href: "tel:+18008435678",
      link: "Call 1-800-843-5678",
      detail: "1-800-THE-LOST.",
    },
  ],
  au: [
    {
      name: "Australian Centre to Counter Child Exploitation",
      href: "https://www.accce.gov.au/report",
      link: "accce.gov.au/report",
      detail: "Report threats or blackmail here. If you're in immediate danger call 000.",
    },
    {
      name: "Kids Helpline",
      href: "tel:1800551800",
      link: "Call 1800 55 1800",
      detail: "Free support, day and night, for people aged 5 to 25.",
    },
  ],
  other: [],
};

export const under18Help = (country: Country): HelpLink[] => [TAKE_IT_DOWN, ...UNDER_18[country]];

/** Who an adult can tell about threats. */
export const THREAT_HELP: Record<Country, HelpLink | null> = {
  in: {
    name: "Cyber crime helpline",
    href: "tel:1930",
    link: "Call 1930",
    detail: "or report at cybercrime.gov.in.",
  },
  gb: {
    name: "Revenge Porn Helpline",
    href: "tel:+443456000459",
    link: "Call 0345 6000 459",
    detail: "for adults in the UK, Monday to Friday, 10am to 4pm.",
  },
  us: {
    name: "FBI",
    href: "https://tips.fbi.gov",
    link: "tips.fbi.gov",
    detail: "or your local police.",
  },
  au: {
    name: "eSafety Commissioner",
    href: "https://www.esafety.gov.au/report",
    link: "esafety.gov.au/report",
    detail: "if the image has been shared, or the platform doesn't help.",
  },
  other: null,
};
