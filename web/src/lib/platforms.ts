/**
 * Where to report an intimate image on each platform. Every link was read on the platform's own
 * page on the `checked` date. Forms move: check them again now and then.
 */
import type { ComplaintPlatform } from "./api";

export type PlatformId =
  | "x"
  | "facebook"
  | "instagram"
  | "threads"
  | "google"
  | "tiktok"
  | "snapchat"
  | "reddit"
  | "discord"
  | "telegram"
  | "whatsapp";

export interface ReportRoute {
  label: string;
  href: string;
  /** Who it is for, when it isn't for everyone. */
  who?: string;
}

export interface PlatformInfo {
  id: PlatformId;
  name: string;
  /** Other names people type. */
  aliases: string[];
  hosts: string[];
  /** Empty = no form was confirmed, so the general steps are shown. */
  routes: ReportRoute[];
  /** "unknown" = the platform's page doesn't say. */
  account: "no" | "yes" | "unknown";
  accountNote?: string;
  note: string;
  checked: string;
}

const META = "https://www.meta.com/help/policies/1437976901029950/";
const metaRoutes = (help: string): ReportRoute[] => [
  { label: "How to report it in the app", href: help },
  { label: "Meta's intimate image report", href: META, who: "Meta offers this form to people in the US" },
];

export const PLATFORMS: PlatformInfo[] = [
  {
    id: "x",
    name: "X (Twitter)",
    aliases: ["x", "twitter", "x.com", "x twitter"],
    hosts: ["x.com", "twitter.com"],
    routes: [
      { label: "X's intimate image form", href: "https://help.x.com/forms/safety-and-sensitive-content/take-it-down" },
      { label: "How X handles these reports", href: "https://help.x.com/en/rules-and-policies/us-tida" },
    ],
    account: "no",
    note: "X describes this form for the US law. Outside the US you can also use Report in the menu on the post.",
    checked: "2026-12-25",
  },
  {
    id: "facebook",
    name: "Facebook",
    aliases: ["facebook", "fb", "messenger", "facebook messenger"],
    hosts: ["facebook.com", "fb.com", "fb.watch", "messenger.com"],
    routes: metaRoutes("https://www.facebook.com/help/189722821075378"),
    account: "unknown",
    note: "Report the post itself first, then use the form if it applies to you.",
    checked: "2026-12-27",
  },
  {
    id: "instagram",
    name: "Instagram",
    aliases: ["instagram", "insta", "ig"],
    hosts: ["instagram.com"],
    routes: metaRoutes("https://help.instagram.com/2922067214679225"),
    account: "unknown",
    note: "Report the post, story or message itself first, then use the form if it applies to you.",
    checked: "2026-12-27",
  },
  {
    id: "threads",
    name: "Threads",
    aliases: ["threads", "threads.net"],
    hosts: ["threads.net", "threads.com"],
    routes: metaRoutes("https://help.instagram.com/6602413966453273/"),
    account: "unknown",
    note: "Report the post itself first, then use the form if it applies to you.",
    checked: "2026-12-27",
  },
  {
    id: "google",
    name: "Google Search",
    aliases: ["google", "google search", "google images"],
    hosts: ["google.com", "google.co.in", "google.co.uk", "google.com.au"],
    routes: [
      { label: "Google's removal form", href: "https://support.google.com/websearch/contact/content_removal_form" },
      { label: "What Google removes", href: "https://support.google.com/websearch/answer/6302812?hl=en" },
    ],
    account: "unknown",
    note: "This takes pages out of Google's results. The page itself stays online, so report it to that website too.",
    checked: "2026-12-27",
  },
  {
    id: "tiktok",
    name: "TikTok",
    aliases: ["tiktok", "tik tok"],
    hosts: ["tiktok.com"],
    routes: [
      {
        label: "TikTok's sexual abuse and intimate image form",
        href: "https://report-sexual-exploitation-abuse-tiktok-us.zendesk.com/hc/en-us/requests/new",
        who: "TikTok's US form",
      },
      {
        label: "How to report illegal content",
        href: "https://www.tiktok.com/legal/page/global/reporting-illegal-content/en",
        who: "For other countries",
      },
    ],
    account: "unknown",
    note: "On the video, choose Report, then Report illegal content, then the option for sharing private or intimate images.",
    checked: "2026-12-27",
  },
  {
    id: "snapchat",
    name: "Snapchat",
    aliases: ["snapchat", "snap"],
    hosts: ["snapchat.com"],
    routes: [
      {
        label: "Snapchat's intimate image form",
        href: "https://help.snapchat.com/hc/requests/new?co=true&tf_23701027754644=cf_report_violation_nudity_sexual_content_leak&ticket_form_id=17471023300884",
      },
    ],
    account: "unknown",
    note: "Snapchat asks you to report it in the app as well: press and hold the Snap or message, then choose Report.",
    checked: "2026-12-27",
  },
  {
    id: "reddit",
    name: "Reddit",
    aliases: ["reddit"],
    hosts: ["reddit.com", "redd.it"],
    routes: [
      {
        label: "Reddit's TAKE IT DOWN Act form",
        href: "https://support.reddithelp.com/hc/en-us/requests/new?ticket_form_id=46148295367060",
        who: "Only for people in the US",
      },
      {
        label: "How to report intimate images",
        href: "https://support.reddithelp.com/hc/en-us/articles/360043513951-What-should-I-do-if-someone-has-shared-or-threatened-to-share-intimate-images-of-me-or-somebody-I-know",
        who: "For everyone",
      },
    ],
    account: "unknown",
    note: "In the menu on the post or comment, choose Report, then Non-Consensual Intimate Media.",
    checked: "2026-12-27",
  },
  {
    id: "discord",
    name: "Discord",
    aliases: ["discord"],
    hosts: ["discord.com", "discord.gg", "discordapp.com"],
    routes: [
      { label: "Discord's report form", href: "https://discord.com/report", who: "For people in the US, UK and Brazil" },
      {
        label: "What Discord's form asks for",
        href: "https://support.discord.com/hc/en-us/articles/38675715591831-How-to-Report-Non-Consensual-Intimate-Imagery-Under-The-Take-It-Down-Act",
      },
    ],
    account: "unknown",
    accountNote: "You need to be able to copy the link to the message.",
    note: "Send one report for each image or video. In other countries, use Report in the menu on the message.",
    checked: "2026-12-26",
  },
  {
    id: "telegram",
    name: "Telegram",
    aliases: ["telegram", "tg"],
    hosts: ["t.me", "telegram.org", "telegram.me"],
    routes: [
      { label: "Telegram's @TIDABot", href: "https://t.me/TIDABot", who: "For intimate images of you, or of someone you represent" },
      { label: "Telegram's reporting help", href: "https://telegram.org/faq" },
    ],
    account: "yes",
    accountNote: "For the bot. You can write to abuse@telegram.org without one.",
    note: "Include the t.me link to the message, channel or group. The general steps below apply too.",
    checked: "2026-12-27",
  },
  {
    id: "whatsapp",
    name: "WhatsApp",
    aliases: ["whatsapp", "whats app", "wa"],
    hosts: ["whatsapp.com", "wa.me"],
    routes: [],
    account: "unknown",
    note: "We couldn't confirm a form for intimate images, so use Report in the app. WhatsApp can't take back copies people already saved.",
    checked: "2026-12-27",
  },
];

export const GENERIC_STEPS = [
  "Save the links, usernames, dates and times first. They may be gone after the removal.",
  "Use Report on the post, message or profile, and pick the option for intimate images, nudity or privacy.",
  "Look in the site's help pages, or at the bottom of its home page, for “report”, “legal”, “abuse” or “grievance officer”.",
  "If there's a contact but no form, send the notice you can write below.",
  "Log when you sent it and any reference number in the tracker above.",
];

const simple = (s: string) =>
  s
    .toLowerCase()
    .replace(/[^a-z0-9.]+/g, " ")
    .trim();

function hostOf(url: string): string {
  try {
    return new URL(url).hostname.toLowerCase();
  } catch {
    return "";
  }
}

/** The platform someone means, from the name they typed or else from the links. */
export function findPlatform(name: string, urls: string[] = []): PlatformInfo | null {
  const typed = simple(name);
  const byName = PLATFORMS.find((p) => simple(p.name) === typed || p.aliases.includes(typed));
  if (byName) return byName;
  return (
    PLATFORMS.find((p) =>
      urls.some((u) => p.hosts.some((h) => hostOf(u) === h || hostOf(u).endsWith(`.${h}`))),
    ) ?? null
  );
}

export interface SavedPlatform {
  name: string;
  urls: string[];
  known: PlatformInfo | null;
}

/** The platforms in the saved complaint, with the same one named twice joined together. */
export function savedPlatforms(platforms: ComplaintPlatform[]): SavedPlatform[] {
  const found = new Map<string, SavedPlatform>();
  for (const p of platforms) {
    const known = findPlatform(p.platform_name, p.profile_or_post_urls);
    const key = known?.id ?? `other:${simple(p.platform_name) || p.platform_name}`;
    const seen = found.get(key);
    if (seen) seen.urls = [...new Set([...seen.urls, ...p.profile_or_post_urls])];
    else found.set(key, { name: known?.name ?? p.platform_name, urls: [...p.profile_or_post_urls], known });
  }
  return [...found.values()];
}

export interface ChecklistRow {
  name: string;
  info: PlatformInfo | null;
  /** In the person's saved details. */
  mentioned: boolean;
}

/** The ones in the saved details first, then the rest in their usual order. */
export function checklist(saved: SavedPlatform[]): ChecklistRow[] {
  const mentioned = saved.map((s) => ({ name: s.name, info: s.known, mentioned: true }));
  const rest = PLATFORMS.filter((p) => !saved.some((s) => s.known === p));
  return [...mentioned, ...rest.map((p) => ({ name: p.name, info: p, mentioned: false }))];
}
