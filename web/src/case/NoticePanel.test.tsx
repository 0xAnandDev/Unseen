// @vitest-environment happy-dom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { EMPTY_NOTICE } from "../lib/notices";
import { savedPlatforms } from "../lib/platforms";
import { NoticePanel } from "./NoticePanel";
import { PlatformChecklist } from "./PlatformChecklist";

/** Every way a page can send something. Any use is written down here. */
const sent: string[] = [];
let root: Root;
let host: HTMLElement;

beforeEach(() => {
  sent.length = 0;
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const trap = (name: string) =>
    function (...args: unknown[]) {
      sent.push(`${name} ${String(args[0])}`);
      throw new Error(`${name} was called`);
    };
  vi.stubGlobal("fetch", trap("fetch"));
  for (const name of ["XMLHttpRequest", "WebSocket", "EventSource", "Image", "Worker"]) vi.stubGlobal(name, trap(name));
  Object.defineProperty(navigator, "sendBeacon", { value: trap("sendBeacon"), configurable: true });
  vi.spyOn(HTMLFormElement.prototype, "submit").mockImplementation(trap("form"));
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const saved = savedPlatforms([{ platform_name: "Twitter", profile_or_post_urls: ["https://x.com/a/status/1"] }]);

function Harness() {
  const [form, setForm] = useState(EMPTY_NOTICE);
  return (
    <>
      <PlatformChecklist saved={saved} />
      <NoticePanel form={form} onChange={setForm} saved={saved} suspect={null} />
    </>
  );
}

type Control = HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement;

function control(label: string): Control {
  const found = [...host.querySelectorAll("label")].find((l) => l.textContent!.includes(label));
  if (!found) throw new Error(`No field "${label}"`);
  return found.htmlFor ? (document.getElementById(found.htmlFor) as Control) : found.querySelector("input")!;
}

function type(label: string, value: string) {
  const el = control(label);
  // The browser's own setter, because React replaces it on the element.
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value")!.set!.call(el, value);
  act(() => void el.dispatchEvent(new Event(el instanceof HTMLSelectElement ? "change" : "input", { bubbles: true })));
}
const tick = (label: string) => act(() => control(label).click());
const button = (name: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === name)!;
const press = (name: string) => act(async () => button(name).click());

it("writes, copies, prints and downloads a notice without a single network request", async () => {
  const copied: string[] = [];
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText: async (t: string) => void copied.push(t) },
    configurable: true,
  });
  const files: Blob[] = [];
  vi.spyOn(URL, "createObjectURL").mockImplementation((b) => (files.push(b as Blob), "blob:test"));
  vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
  const names: string[] = [];
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
    names.push(`${this.download} ${this.href}`);
  });
  const paper: string[] = [];
  window.print = () => {
    paper.push(document.querySelector(".print-notice")!.textContent!);
    window.dispatchEvent(new Event("afterprint"));
  };

  act(() => root.render(<Harness />));
  type("Which country", "in");
  type("Which platform", "x");
  expect(control("Links to the content").value).toBe("https://x.com/a/status/1"); // from the saved details
  expect(host.textContent).not.toContain("DMCA");
  await press("Show my notice");
  expect(host.textContent).toContain("4 answers need a change");

  tick("I'm the person shown");
  type("Your full name", "Asha Example");
  type("Your email address", "asha@example.org");
  type("Signature", "Asha E.");
  expect(button("Copy").disabled).toBe(true);
  tick("I've read this notice");
  await press("Copy");
  expect(copied[0]).toContain("rule 3(2)(b)");
  expect(host.textContent).toContain("Copied.");

  await press("Download (.txt)");
  expect(names).toEqual(["notice.txt blob:test"]);
  expect(await files[0].text()).toBe(copied[0].replace(/\n/g, "\r\n"));

  await press("Print");
  await act(async () => void (await vi.waitFor(() => expect(paper).toHaveLength(1))));
  expect(paper[0]).toContain("Signature: Asha E.");
  expect(document.querySelector(".print-notice")).toBeNull();

  // A change has to be read again, and copyright appears only after "Yes".
  tick("Yes, for example a selfie");
  expect(button("Copy").disabled).toBe(true);
  tick("Copyright: DMCA");
  expect(host.textContent).toContain("counter-notice");
  expect(host.textContent).toContain("Describe the photo or video you took.");
  tick("No, or I'm not sure");
  expect(host.textContent).not.toContain("DMCA");

  expect(sent).toEqual([]);
});

it("shows the eSafety guide for Australia", () => {
  act(() => root.render(<Harness />));
  type("Which country", "au");
  expect(host.textContent).toContain("Report it to eSafety");
  expect(host.querySelector('a[href="https://www.esafety.gov.au/report/forms"]')).not.toBeNull();
});

it("the notice code can't reach the API client", () => {
  const sources = import.meta.glob<string>(["./NoticePanel.tsx", "./NoticePrint.tsx", "./PlatformChecklist.tsx", "./TakedownTab.tsx", "../lib/notices.ts", "../lib/platforms.ts", "../lib/saveFile.ts"], {
    query: "?raw",
    import: "default",
    eager: true,
  });
  expect(Object.keys(sources)).toHaveLength(7);
  for (const [file, code] of Object.entries(sources)) {
    // Types vanish when the site is built; anything else from api.ts could send.
    expect(code.match(/^import (?!type ).*lib\/api"|^import (?!type ).*"\.\/api"/m), file).toBeNull();
    expect(code, file).not.toMatch(/\bfetch\(|XMLHttpRequest|sendBeacon|WebSocket|localStorage|sessionStorage|withToken/);
  }
});
