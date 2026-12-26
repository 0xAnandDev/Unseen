/**
 * Quick Exit: leave this site at once. Pressing Esc twice within a second does the same
 * as the button. One press isn't enough, because Esc also closes menus and pickers, and
 * leaving throws away a recovery PIN that is only ever shown once.
 */

/** Never personalised, unlike a search or video site, which could show recent activity. */
export const EXIT_URL = "https://www.bbc.co.uk/weather";

export const DOUBLE_PRESS_MS = 1000;

type EscapeKey = Pick<KeyboardEvent, "key" | "repeat" | "isComposing" | "timeStamp">;

/** Decides for each key press: nothing, the first Esc, or the second one in time. */
export function escapeCounter() {
  let first: number | null = null;
  /** `busy`: this press closes something (a menu, a picker), so it isn't about leaving. */
  return (e: EscapeKey, busy = false): "none" | "first" | "leave" => {
    if (e.repeat) return "none"; // held down: neither a second press nor a new first one
    if (e.key !== "Escape" || e.isComposing || busy) {
      first = null;
      return "none";
    }
    if (first !== null && e.timeStamp - first <= DOUBLE_PRESS_MS) {
      first = null;
      return "leave";
    }
    first = e.timeStamp;
    return "first";
  };
}

/** Is a menu, dropdown list or date picker open that this Esc is going to close? */
export function escapeIsTaken(doc: Document): boolean {
  if (doc.querySelector('.nav-menu[aria-expanded="true"]')) return true;
  try {
    return doc.querySelector("select:open, input:open") !== null;
  } catch {
    return false; // older browsers don't know :open
  }
}

/**
 * Blank the page, forget everything, then go. In this order, so nothing stays on screen
 * while the next page loads. `forget` must also switch off any "leave this page?" question.
 */
export function leaveNow(forget: () => void, win: Window = window) {
  win.document.documentElement.classList.add("exiting");
  win.document.title = "Loading…";
  // Back can bring a page out of the browser's memory as it was. Start again instead.
  win.addEventListener("pageshow", (e) => {
    if (e.persisted) win.location.reload();
  });
  try {
    forget();
  } finally {
    // Replaces this page in the tab's Back list. Earlier pages stay in it: a website can't remove those.
    win.location.replace(EXIT_URL);
  }
}
