import { describe, expect, it } from "vitest";
import { chooseFrames, clockTime, isVideo, sampleTimes, skippedText } from "./frames";

/** Frames that look nothing like each other: each differs from any other in 64 bits or more. */
const DISTINCT = ["0", "f", "5", "a", "3", "c", "6", "9"].flatMap((d) => [d.repeat(64), d.repeat(32) + flip(d).repeat(32)]);
function flip(d: string) {
  return (parseInt(d, 16) ^ 15).toString(16);
}
const frame = (n: number, quality = 90) => ({ hex: DISTINCT[n], quality, time: n });

describe("sampleTimes", () => {
  it("looks about once a second, and at most 30 times however long the video is", () => {
    expect(sampleTimes(4)).toEqual([0.5, 1.5, 2.5, 3.5]);
    expect(sampleTimes(0.6)).toHaveLength(3);
    const long = sampleTimes(3600);
    expect(long).toHaveLength(30);
    expect(long[0]).toBeGreaterThan(0);
    expect(long[29]).toBeLessThan(3600);
  });

  it("has nothing to look at without a length", () => {
    for (const d of [0, NaN, Infinity]) expect(sampleTimes(d)).toEqual([]);
  });
});

describe("chooseFrames", () => {
  it("drops every frame with a quality below 50, and keeps 50 itself", () => {
    const chosen = chooseFrames([frame(0, 0), frame(1, 49), frame(2, 50), frame(3, 100)], 10);
    expect(chosen.kept.map((f) => f.quality)).toEqual([50, 100]);
    expect(chosen.plain).toBe(2);
  });

  it("keeps nothing of a blank video, even with room to spare", () => {
    expect(chooseFrames([frame(0, 0), frame(1, 20)], 10)).toMatchObject({ kept: [], plain: 2, noRoom: 0 });
  });

  it("doesn't spend places on frames that already match each other", () => {
    const near = { ...frame(0), hex: "0".repeat(63) + "1" };
    expect(chooseFrames([frame(0), near, frame(1)], 10)).toMatchObject({ kept: [frame(0), frame(1)], similar: 1 });
  });

  it("never keeps more than there is room for, and spreads them over the video", () => {
    const all = DISTINCT.map((_, i) => frame(i));
    const chosen = chooseFrames(all, 4);
    expect(chosen.kept.map((f) => f.time)).toEqual([2, 6, 10, 14]);
    expect(chosen.noRoom).toBe(12);
    expect(chooseFrames(all, 0).kept).toEqual([]);
  });
});

it("says which frames were left out, and stays quiet when none were", () => {
  expect(skippedText({ plain: 2, similar: 0, noRoom: 3 })).toBe(
    "Frames left out: 2 with too little detail, 3 over the limit of 10.",
  );
  expect(skippedText({ plain: 0, similar: 0, noRoom: 0 })).toBeNull();
});

it("knows a video by its type, or by its name when the system gives no type", () => {
  expect(isVideo({ name: "a", type: "video/quicktime" })).toBe(true);
  expect(isVideo({ name: "IMG_1.MOV", type: "" })).toBe(true);
  expect(isVideo({ name: "a.mp4", type: "image/png" })).toBe(false);
  expect(isVideo({ name: "a.jpg", type: "" })).toBe(false);
});

it("writes times like a player does", () => {
  expect([0, 9.9, 75.4, 3661].map(clockTime)).toEqual(["0:00", "0:09", "1:15", "1:01:01"]);
});
