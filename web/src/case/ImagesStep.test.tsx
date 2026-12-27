// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ONLY_PLAIN_FRAMES, UNSUPPORTED_VIDEO } from "../lib/frames";
import { hashImageFile } from "../lib/hashImage";
import { readFrames, type VideoFrame } from "../lib/video";
import { CaseSessionProvider, useCaseSession } from "./CaseSession";
import { ImagesStep } from "./ImagesStep";

// The parts that need a real decoder and canvas. They are tried in a browser instead.
vi.mock("../lib/hashImage", () => ({ hashImageFile: vi.fn() }));
vi.mock("../lib/video", () => ({ readFrames: vi.fn() }));

let root: Root;
let host: HTMLElement;
let context: ReturnType<typeof useCaseSession>;
let live: Set<string>;
let seed: number;

/** A new fingerprint each time, about 128 bits from every other. */
function hashed(quality = 90) {
  let x = seed++ * 2654435761;
  const hex = Array.from({ length: 64 }, () => {
    x = (Math.imul(x ^ (x >>> 15), 2246822519) + 0x9e3779b9) >>> 0;
    return (x >>> 28).toString(16);
  }).join("");
  return { hex, quality, ms: 1, width: 64, height: 64 };
}
const frames = (...qualities: number[]): VideoFrame[] =>
  qualities.map((q, time) => ({ ...hashed(q), time, preview: new Blob(["jpeg"]) }));
const good = (n: number) => frames(...Array<number>(n).fill(90));

const photos = (n: number) => Array.from({ length: n }, (_, i) => new File([], `photo${i}.jpg`, { type: "image/jpeg" }));
const clip = (name = "clip.mp4") => new File([], name, { type: "video/mp4" });

const images = () => context.intake.images;
const add = (...files: File[]) => act(async () => images().add(files));
const shownFrames = () => [...host.querySelectorAll(".frame-list li")];
const button = (label: string) => host.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;
const click = (el: HTMLElement) => act(async () => el.click());

function Step() {
  context = useCaseSession();
  return <ImagesStep />;
}

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  seed = 1;
  live = new Set();
  let n = 0;
  vi.spyOn(URL, "createObjectURL").mockImplementation(() => {
    const url = `blob:${++n}`;
    live.add(url);
    return url;
  });
  vi.spyOn(URL, "revokeObjectURL").mockImplementation((url) => void live.delete(url));
  vi.mocked(hashImageFile).mockImplementation(async () => hashed());
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await act(async () => root.render(<CaseSessionProvider><Step /></CaseSessionProvider>));
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("labels video as experimental and says what may not match", () => {
  const text = host.querySelector(".video-part")!.textContent!;
  expect(text).toContain("Experimental");
  expect(text).toContain("re-encoded");
  expect(text).toMatch(/trimmed, cropped.*may not/);
});

it("adds the frames of a video, without the ones below quality 50", async () => {
  vi.mocked(readFrames).mockResolvedValue(frames(0, 49, 50, 90));
  await add(clip());
  expect(shownFrames()).toHaveLength(2);
  expect(images().items.map((i) => i.hashed!.quality)).toEqual([50, 90]);
  expect(images().hashes).toHaveLength(2);
  expect(host.textContent).toContain("2 with too little detail");
});

it("adds nothing when every frame is blank, and suggests screenshots", async () => {
  vi.mocked(readFrames).mockResolvedValue(frames(0, 10));
  await add(clip());
  expect(images().hashes).toEqual([]);
  expect(host.textContent).toContain(ONLY_PLAIN_FRAMES);
  expect(host.textContent).toContain("Use screenshots instead.");
});

it("shares the 10 places between photos and frames", async () => {
  vi.mocked(readFrames).mockResolvedValue(good(20));
  await add(...photos(7), clip());
  expect(images().items.filter((i) => i.frame)).toHaveLength(3);
  expect(images().hashes).toHaveLength(10);
  expect(host.textContent).toContain("17 over the limit of 10");

  await add(...photos(1));
  expect(images().hashes).toHaveLength(10);
  expect(host.textContent).toContain("1 image was not added");
});

it("counts photos added while the video is still being read", async () => {
  let finish = (_: VideoFrame[]) => {};
  vi.mocked(readFrames).mockReturnValue(new Promise((r) => (finish = r)));
  await add(clip());
  await add(...photos(8));
  await act(async () => finish(good(10)));
  expect(images().items).toHaveLength(10);
  expect(images().items.filter((i) => i.frame)).toHaveLength(2);
});

it("doesn't open a video for a full case, and doesn't suggest screenshots either", async () => {
  await add(...photos(10));
  await add(clip());
  expect(readFrames).not.toHaveBeenCalled();
  expect(host.textContent).toContain("Remove one to make room");
  expect(host.textContent).not.toContain("Use screenshots instead.");
});

it("removes one frame and gives its place back", async () => {
  vi.mocked(readFrames).mockResolvedValue(good(10));
  await add(clip());
  const [, second] = images().items;
  await click(button("Remove the frame at 0:01 of clip.mp4"));
  expect(shownFrames()).toHaveLength(9);
  expect(images().hashes).not.toContain(second.hashed!.hex);
  expect(live.has(second.url)).toBe(false);

  await add(...photos(2));
  expect(images().items).toHaveLength(10);
});

it("forgets a video when its last frame goes, or all at once", async () => {
  vi.mocked(readFrames).mockResolvedValueOnce(good(1)).mockResolvedValueOnce(good(3));
  await add(clip("a.mp4"), clip("b.mp4"));
  await click(button("Remove the frame at 0:00 of a.mp4"));
  expect(images().videos.map((v) => v.name)).toEqual(["b.mp4"]);
  await click(button("Remove b.mp4"));
  expect(images()).toMatchObject({ items: [], videos: [] });
  expect(live.size).toBe(0);
});

it("explains a video this browser can't open, and still takes screenshots", async () => {
  vi.mocked(readFrames).mockRejectedValue(new Error(UNSUPPORTED_VIDEO));
  await add(clip("IMG_0001.MOV"));
  const alert = host.querySelector('.video-part [role="alert"]')!.textContent!;
  expect(alert).toContain("HEVC");
  expect(alert).toContain("Use screenshots instead.");
  expect(images().hashing).toBe(false);

  await add(...photos(1));
  expect(images().hashes).toHaveLength(1);
});

it("Quick exit drops the frames, and stops a video that is still being read", async () => {
  vi.mocked(readFrames).mockResolvedValueOnce(good(3));
  let finish = (_: VideoFrame[]) => {};
  vi.mocked(readFrames).mockReturnValueOnce(new Promise((r) => (finish = r)));
  await add(clip("a.mp4"), clip("b.mp4"));
  const signal = vi.mocked(readFrames).mock.lastCall![1];

  await act(async () => {
    context.forgetEverything();
    // Both now, not after the next render: the page is about to be replaced.
    expect(signal.aborted).toBe(true);
    expect(live.size).toBe(0);
  });
  await act(async () => finish(good(5))); // a late answer must not bring anything back
  expect(images()).toMatchObject({ items: [], videos: [], hashes: [] });
  expect(live.size).toBe(0);
});
