import { describe, expect, it, vi } from "vitest";
import { escapeCounter, EXIT_URL, leaveNow } from "./quickExit";

const press = (timeStamp: number, more: Partial<KeyboardEvent> = {}) => ({
  key: "Escape",
  repeat: false,
  isComposing: false,
  timeStamp,
  ...more,
});

describe("Esc twice", () => {
  it("leaves on the second press within a second", () => {
    const on = escapeCounter();
    expect(on(press(5000))).toBe("first");
    expect(on(press(6000))).toBe("leave");
  });

  it("starts again when the second press is too late", () => {
    const on = escapeCounter();
    on(press(5000));
    expect(on(press(6001))).toBe("first");
    expect(on(press(6500))).toBe("leave");
  });

  it("ignores a held key, typing, and text input that uses Esc itself", () => {
    const on = escapeCounter();
    on(press(5000));
    expect(on(press(5100, { repeat: true }))).toBe("none");
    expect(on(press(5200, { key: "a" }))).toBe("none");
    expect(on(press(5300))).toBe("first");
    expect(on(press(5400, { isComposing: true }))).toBe("none");
    expect(on(press(5500))).toBe("first");
  });

  it("doesn't count a press that closes a menu", () => {
    const on = escapeCounter();
    expect(on(press(5000), true)).toBe("none");
    expect(on(press(5300))).toBe("first");
  });
});

describe("leaving", () => {
  function fakeWindow(steps: string[]) {
    return {
      document: { title: "File a case", documentElement: { classList: { add: (c: string) => steps.push(c) } } },
      addEventListener: vi.fn(),
      location: { replace: (url: string) => steps.push(url), reload: vi.fn() },
    } as unknown as Window;
  }

  it("blanks the page, forgets, then replaces it", () => {
    const steps: string[] = [];
    leaveNow(() => steps.push("forget"), fakeWindow(steps));
    expect(steps).toEqual(["exiting", "forget", EXIT_URL]);
  });

  it("still leaves when forgetting fails", () => {
    const steps: string[] = [];
    const broken = () => {
      throw new Error("x");
    };
    expect(() => leaveNow(broken, fakeWindow(steps))).toThrow();
    expect(steps).toEqual(["exiting", EXIT_URL]);
  });
});
