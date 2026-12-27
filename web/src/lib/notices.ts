/**
 * Takedown notices, written entirely in the browser. Nothing in this file, or in the
 * components that use it, calls the API: names, emails and signatures never leave the tab.
 *
 * The templates are drafts for information, not legal advice. When a law or a template
 * changes, raise its `version` and `checked` date together with the tests.
 */
import type { ComplaintSuspect } from "./api";
import { charCount } from "./complaint";
import type { PlatformInfo } from "./platforms";

export type NoticeCountry = "in" | "us" | "gb" | "eu" | "au" | "other";

export const NOTICE_COUNTRIES: { value: NoticeCountry; label: string }[] = [
  { value: "in", label: "India" },
  { value: "gb", label: "United Kingdom" },
  { value: "us", label: "United States" },
  { value: "eu", label: "A country in the European Union" },
  { value: "au", label: "Australia" },
  { value: "other", label: "Somewhere else" },
];

export type LawId = "in" | "us" | "gb" | "eu" | "dmca";

interface Link {
  label: string;
  href: string;
}

export interface Law {
  id: LawId;
  name: string;
  /** How long the platform has. */
  deadline: string;
  source: Link;
  version: string;
  checked: string;
  /** What to do when the platform doesn't act. */
  next: string;
  nextLinks: Link[];
}

const CHECKED = "2026-12-27";

export const LAWS: Record<LawId, Law> = {
  in: {
    id: "in",
    name: "India: IT Rules 2021, rule 3(2)(b)",
    deadline: "2 hours from when the platform receives your complaint",
    source: {
      label: "IT Rules 2021, as updated on 10 February 2026 (MeitY)",
      href: "https://www.meity.gov.in/static/uploads/2026/02/550681ab908f8afb135b0ad42816a1c9.pdf",
    },
    version: "1",
    checked: CHECKED,
    next: "Send it to the platform's Grievance Officer. If they refuse or don't answer, you can appeal to the Grievance Appellate Committee, within 30 days of the officer's reply. You can also report to the police at cybercrime.gov.in or on 1930 at any time.",
    nextLinks: [
      { label: "Grievance Appellate Committee", href: "https://gac.gov.in" },
      { label: "cybercrime.gov.in", href: "https://cybercrime.gov.in" },
      { label: "Call 1930", href: "tel:1930" },
    ],
  },
  us: {
    id: "us",
    name: "US: TAKE IT DOWN Act, 47 U.S.C. 223a",
    deadline: "48 hours from when the platform receives a valid request",
    source: { label: "47 U.S.C. 223a (Cornell Law School)", href: "https://www.law.cornell.edu/uscode/text/47/223a" },
    version: "1",
    checked: CHECKED,
    next: "If the platform hasn't removed it or answered after 48 hours, report the platform to the Federal Trade Commission.",
    nextLinks: [{ label: "TakeItDown.ftc.gov", href: "https://takeitdown.ftc.gov/" }],
  },
  gb: {
    id: "gb",
    name: "UK: Crime and Policing Act 2026, section 100",
    deadline: "48 hours from when the platform receives your report",
    source: {
      label: "Crime and Policing Act 2026, section 100 (legislation.gov.uk)",
      href: "https://www.legislation.gov.uk/ukpga/2026/20/section/100",
    },
    version: "1",
    checked: CHECKED,
    next: "If the platform doesn't act, the Revenge Porn Helpline can help adults in the UK: 0345 6000 459, Monday to Friday, 10am to 4pm.",
    nextLinks: [
      { label: "Revenge Porn Helpline", href: "https://revengepornhelpline.org.uk/" },
      { label: "Call 0345 6000 459", href: "tel:+443456000459" },
    ],
  },
  eu: {
    id: "eu",
    name: "EU: Digital Services Act, Article 16",
    deadline: "No fixed number of hours. The platform must decide in a timely, diligent, non-arbitrary and objective way",
    source: {
      label: "Regulation (EU) 2022/2065 (EUR-Lex)",
      href: "https://eur-lex.europa.eu/eli/reg/2022/2065/oj/eng",
    },
    version: "1",
    checked: CHECKED,
    next: "The platform must tell you its decision and how to challenge it. You can also complain to the Digital Services Coordinator of the country you are in.",
    nextLinks: [
      { label: "Find your coordinator", href: "https://digital-strategy.ec.europa.eu/en/policies/dsa-dscs" },
    ],
  },
  dmca: {
    id: "dmca",
    name: "Copyright: DMCA, 17 U.S.C. 512(c)(3)",
    deadline: "No fixed number of hours. The law says “expeditiously”",
    source: { label: "17 U.S.C. 512 (Cornell Law School)", href: "https://www.law.cornell.edu/uscode/text/17/512" },
    version: "1",
    checked: CHECKED,
    next: "If the person who posted it sends a counter-notice, the platform can put the content back after 10 to 14 business days unless you go to court. Get legal advice before you answer one.",
    nextLinks: [{ label: "US Copyright Office on section 512", href: "https://www.copyright.gov/512/" }],
  },
};

export const EMPTY_NOTICE = {
  /** Only asked for older cases, see `adultCheck`. */
  adult: "" as "" | "yes" | "no",
  country: "" as NoticeCountry | "",
  /** A known platform's id, `saved:<name>` for another one in the saved details, or "other". */
  platform: "",
  /** The name typed for "other". */
  platformName: "",
  /** One per line. */
  links: "",
  role: "" as "" | "self" | "representative",
  tookIt: "" as "" | "yes" | "no",
  law: "" as LawId | "",
  description: "",
  name: "",
  email: "",
  /** Phone number or postal address. */
  contact: "",
  signature: "",
  confirmed: false,
};
export type NoticeForm = typeof EMPTY_NOTICE;

/**
 * May this case use the adult templates? Since 2027-01-v1 a case can only be opened when
 * everyone shown was 18 or older. Older cases may say otherwise, so they are asked again.
 */
export function adultCheck(c: { attestation_version: string | null; rejection_code: string | null }): "adult" | "ask" | "no" {
  if (c.rejection_code === "possible_minor") return "no";
  return c.attestation_version !== null && c.attestation_version >= "2027-01-v1" ? "adult" : "ask";
}

export interface LawChoice {
  law: Law;
  why: string;
}

/** The notices that fit, best first, and why each one is offered. */
export function lawsFor(country: NoticeCountry, platform: PlatformInfo | null, tookIt: NoticeForm["tookIt"]): LawChoice[] {
  const search = platform?.id === "google";
  const choices: LawChoice[] = [];
  if (country === "in") {
    choices.push({
      law: LAWS.in,
      why: "You are in India. It covers online platforms and search engines that people in India use.",
    });
  }
  if (country === "gb") {
    choices.push({
      law: LAWS.gb,
      why: "You are in the UK. It covers search engines and services where people share content with each other.",
    });
  }
  // These two are about places where content is hosted or posted, not search results.
  if (country === "eu" && !search) {
    choices.push({ law: LAWS.eu, why: "You are in the EU. It covers services that store what people post." });
  }
  if (!search) {
    choices.push({
      law: LAWS.us,
      why:
        country === "us"
          ? "You are in the US. It covers websites and apps where people post content, but not email."
          : "It covers websites and apps where people post content, and many of them are American. Its list of what a request needs doesn't mention where you live, but some platforms only accept these requests from people in the US.",
    });
  }
  if (tookIt === "yes") {
    choices.push({
      law: LAWS.dmca,
      why: "You took the photo or video yourself, so you probably own the copyright. Many platforms outside the US accept these notices too.",
    });
  }
  return choices;
}

export const ESAFETY = {
  source: {
    label: "eSafety: image-based abuse scheme guidance",
    href: "https://www.esafety.gov.au/sites/default/files/2024-02/Image-Based-Abuse-Scheme-Regulatory-Guidance-Feb2024.pdf",
  } satisfies Link,
  form: { label: "Start a report at esafety.gov.au", href: "https://www.esafety.gov.au/report/forms" } satisfies Link,
  version: "1",
  checked: CHECKED,
  steps: [
    "Check that it fits: you, or the person who shared the image, usually live in Australia, or the image is hosted there. Someone you authorise can report for you.",
    "Save the evidence first: the web address of each post, the other person's profile, and dates and times.",
    "Open eSafety's form and choose image-based abuse. You don't have to report to the platform first.",
    "Leave contact details if you want an answer. You can stay anonymous, but then eSafety can't ask you questions or tell you the outcome.",
    "Stop contact with the person, but don't block them until eSafety or the police say so.",
    "eSafety says it normally answers within two business days. If it decides to send a removal notice, the platform or person usually has 24 hours to act.",
  ],
};

export const MAX_DESCRIPTION = 500;
export const MAX_LINKS = 20;

export const splitLinks = (text: string) => [
  ...new Set(
    text
      .split(/\s+/)
      .map((l) => l.trim())
      .filter(Boolean),
  ),
];

const isLink = (s: string) => /^https?:\/\/[^/?#\s]+\S*$/i.test(s) && URL.canParse(s);
const digits = (s: string) => s.replace(/\D/g, "");

/** Something typed that must never be in a notice, in words, or null. */
export function mustNotSend(text: string, suspect: ComplaintSuspect | null): string | null {
  if (/data:\w+\/|base64,/i.test(text)) return "Take out the image. A notice only needs links.";
  if (/(?<![0-9a-f])[0-9a-f]{64}(?![0-9a-f])/i.test(text)) return "Take out the fingerprint. The platform doesn't need it.";
  if (/\bUNS-[0-9A-Z]{4}-/i.test(text)) return "Take out your case number. The platform doesn't need it.";
  const pin = /(?<![0-9A-Z-])[0-9A-HJKMNP-TV-Z]{4}(-[0-9A-HJKMNP-TV-Z]{4}){3}(?![0-9A-Z-])/i;
  const joined = /\b(?=[A-Z]*\d)[0-9A-HJKMNP-TV-Z]{16}\b/;
  if (pin.test(text) || joined.test(text)) return "This looks like your recovery PIN. Take it out: anyone who has it can open your case.";
  if (suspect) {
    const words = ` ${text.toLowerCase().replace(/[^\p{L}\p{M}\p{N}_.@-]+/gu, " ")} `;
    const named = [suspect.name, suspect.email, ...suspect.handles]
      .map((s) => (s ?? "").toLowerCase().trim().replace(/^@/, "").replace(/[^\p{L}\p{M}\p{N}_.@-]+/gu, " "))
      .filter((s) => s.length >= 3)
      .some((s) => new RegExp(`[ @.-]${s.replace(/[.*+?^${}()|[\]\\-]/g, "\\$&")}[ .-]`, "u").test(words));
    const phone = digits(suspect.phone ?? "");
    if (named || (phone.length >= 7 && digits(text).includes(phone))) {
      return "Take out what you saved about the person who did it. The platform only needs to find the content.";
    }
  }
  return null;
}

export type NoticeErrors = Partial<Record<keyof NoticeForm, string>>;

/** What still has to be filled in or corrected. Empty = the notice is complete. */
export function checkNotice(f: NoticeForm, law: LawId, platform: string, suspect: ComplaintSuspect | null): NoticeErrors {
  const errors: NoticeErrors = {};
  if (!platform.trim()) errors[f.platform === "other" ? "platformName" : "platform"] = "Name the platform.";
  const links = splitLinks(f.links);
  const wrong = links.find((l) => !isLink(l));
  if (links.length === 0) errors.links = "Add at least one link, so the platform can find the content.";
  else if (wrong) errors.links = `This isn't a full web address: ${wrong.slice(0, 60)}. It should start with https://`;
  else if (links.length > MAX_LINKS) errors.links = `Up to ${MAX_LINKS} links fit in one notice.`;
  if (!f.role) errors.role = "Choose who you are.";
  if (!f.name.trim()) errors.name = "The platform needs a name to contact.";
  if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(f.email.trim())) errors.email = "Enter an email address the platform can answer.";
  if (!f.signature.trim()) errors.signature = "Type your name as your signature.";
  if (law === "dmca" && !f.description.trim()) errors.description = "Describe the photo or video you took.";
  if (charCount(f.description) > MAX_DESCRIPTION) errors.description = `The most is ${MAX_DESCRIPTION} characters.`;
  for (const field of ["platformName", "description", "name", "contact", "signature"] as const) {
    // Their own name may match the other person's, for example in a family.
    const problem = mustNotSend(f[field], field === "name" || field === "signature" ? null : suspect);
    if (problem) errors[field] = problem;
  }
  return errors;
}

export interface Notice {
  subject: string;
  body: string;
}

const line = (s: string) => s.replace(/\s+/g, " ").trim();
const day = new Intl.DateTimeFormat("en-GB", { dateStyle: "long" });

/** Only for a form that `checkNotice` accepts. */
export function buildNotice(f: NoticeForm, law: LawId, platform: string, now = new Date()): Notice {
  const self = f.role === "self";
  const links = splitLinks(f.links).map((l, i) => `${i + 1}. ${l}`);
  const about = f.description.trim() ? ["", "What it shows:", f.description.trim()] : [];
  const contact = [`Name: ${line(f.name)}`, `Email: ${line(f.email)}`];
  if (f.contact.trim()) contact.push(`Phone or address: ${line(f.contact)}`);
  const shown = self
    ? "I am the person shown in this content."
    : "I am authorised to act on behalf of the person shown in this content.";
  const noConsent = self
    ? "I did not consent to it being published or shared."
    : "The person shown did not consent to it being published or shared.";
  const where = ["Where the content is", ...links, ...about];
  const contactPart = ["How to contact me", ...contact];

  let subject: string;
  let parts: string[][];
  switch (law) {
    case "in":
      subject = "Complaint under rule 3(2)(b) of the IT Rules 2021: remove intimate content within 2 hours";
      parts = [
        [
          "To the Grievance Officer,",
        ],
        [
          "This is a complaint under rule 3(2)(b) of the Information Technology (Intermediary Guidelines and Digital Media Ethics Code) Rules, 2021, as amended in February 2026.",
        ],
        [
          "Who is complaining",
          self
            ? "I am the individual shown in this content."
            : "I am making this complaint on behalf of the individual shown in this content, with their authority.",
        ],
        [
          "What the content is",
          "The content is prima facie material that exposes the private area of the individual, shows them in full or partial nudity, or shows or depicts them in a sexual act or conduct. This includes artificially morphed images.",
          noConsent,
        ],
        where,
        [
          "What you must do",
          "Take all reasonable and practicable measures to remove or disable access to this content within 2 hours of receiving this complaint. Please confirm in writing when this is done, or give the reasons for your decision.",
        ],
        contactPart,
      ];
      break;
    case "us":
      subject = "Request to remove an intimate visual depiction under the TAKE IT DOWN Act, 47 U.S.C. 223a";
      parts = [
        [`To ${line(platform)},`],
        ["This is a written request for removal under section 3 of the TAKE IT DOWN Act, 47 U.S.C. 223a."],
        [
          "Who is asking",
          self
            ? "I am the identifiable individual shown in this intimate visual depiction."
            : "I am authorized to act on behalf of the identifiable individual shown in this intimate visual depiction.",
        ],
        where,
        [
          "Statement of good faith",
          self
            ? "I have a good faith belief that this intimate visual depiction of me was published without my consent."
            : "The identifiable individual has a good faith belief that this intimate visual depiction of them was published without their consent.",
          noConsent,
        ],
        [
          "What you must do",
          "Remove the depiction as soon as possible, and not later than 48 hours after receiving this request, and make reasonable efforts to identify and remove any known identical copies.",
        ],
        contactPart,
      ];
      break;
    case "gb":
      subject = "Intimate image content report under section 20A of the Online Safety Act 2023";
      parts = [
        [`To ${line(platform)},`],
        [
          "This is an intimate image content report under section 20A of the Online Safety Act 2023, added by section 100 of the Crime and Policing Act 2026.",
        ],
        [
          "Declarations",
          "I declare that the content at the links below, which is present on your service, is intimate image content.",
          self
            ? "I declare that I am the subject of the content."
            : "I declare that I am acting on behalf of the subject of the content.",
          "I declare that this report is made in good faith and is true to the best of my knowledge and belief.",
          noConsent,
        ],
        where,
        [
          "What you must do",
          "Take down this content, and any content you identify as the same or substantially the same, as soon as reasonably practicable and no later than 48 hours after receiving this report.",
        ],
        contactPart,
      ];
      break;
    case "eu":
      subject = "Notice of illegal content under Article 16 of the Digital Services Act";
      parts = [
        [`To ${line(platform)},`],
        ["This is a notice under Article 16 of Regulation (EU) 2022/2065 (Digital Services Act)."],
        [
          "Why the content is illegal",
          `The content is an intimate image or video shared without consent. ${shown} ${noConsent}`,
          "Publishing it violates the right to private life and the protection of personal data under Regulation (EU) 2016/679 (GDPR). Article 5 of Directive (EU) 2024/1385 also requires Member States to make sharing intimate material without consent a criminal offence.",
        ],
        where,
        [
          "Statement of good faith",
          "I have a good faith belief that the information and allegations in this notice are accurate and complete.",
        ],
        [
          "What you must do",
          "Please confirm that you received this notice, and process it in a timely, diligent, non-arbitrary and objective manner. Remove the content or disable access to it. Tell me your decision without undue delay, and how I can challenge it.",
        ],
        contactPart,
      ];
      break;
    case "dmca":
      subject = "DMCA notice of claimed infringement, 17 U.S.C. 512(c)(3)";
      parts = [
        [`To the Designated Agent of ${line(platform)},`],
        ["This is a notification of claimed infringement under 17 U.S.C. 512(c)(3)."],
        [
          "The copyrighted work",
          "An original photo or video that I took myself, and for which I own the copyright:",
          f.description.trim(),
        ],
        ["The infringing material to remove", ...links],
        contactPart,
        [
          "Statements",
          "I have a good faith belief that the use of the material in the manner complained of is not authorized by the copyright owner, its agent, or the law.",
          "The information in this notification is accurate, and under penalty of perjury, I am the owner of the exclusive right that is allegedly infringed, or authorized to act on the owner's behalf.",
        ],
        ["What you must do", "Please act expeditiously to remove the material or disable access to it."],
      ];
      break;
  }
  parts.push([`Signature: ${line(f.signature)}`, `Date: ${day.format(now)}`]);
  return { subject, body: parts.map((p) => p.join("\n")).join("\n\n") };
}

/** As one text, for the clipboard and the file. */
export const noticeText = (n: Notice) => `Subject: ${n.subject}\n\n${n.body}\n`;

/** Windows line ends, so Notepad shows the file properly everywhere. */
export const noticeFile = (n: Notice) => noticeText(n).replace(/\n/g, "\r\n");
