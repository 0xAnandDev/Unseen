// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { UNSUPPORTED_VIDEO } from "./frames";
import { readFrames } from "./video";

/** Stands in for the browser's decoder, which happy-dom doesn't have. */
let decoder: { opens: "ok" | "error" | "sound only"; stuck: boolean };
let video: HTMLVideoElement;
const file = new File(["bytes"], "IMG_0001.MOV", { type: "video/quicktime" });

beforeEach(() => {
  decoder = { opens: "ok", stuck: false };
  vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:video");
  vi.spyOn(URL, "revokeObjectURL").mockReturnValue();
  const pixels = { getImageData: (_x: number, _y: number, w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }) };
  const context = { ...pixels, fillRect() {}, drawImage() {} };
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(context as never);
  vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((done) => done(new Blob(["jpeg"])));

  const create = document.createElement.bind(document);
  vi.spyOn(document, "createElement").mockImplementation(((tag: string) => {
    const el = create(tag);
    if (tag !== "video") return el;
    video = el as HTMLVideoElement;
    const say = (event: string) => queueMicrotask(() => video.dispatchEvent(new Event(event)));
    const side = decoder.opens === "sound only" ? 0 : 64;
    Object.defineProperties(video, {
      videoWidth: { value: side },
      videoHeight: { value: side },
      duration: { value: 4 },
      currentTime: { set: () => !decoder.stuck && say("seeked") },
      pause: { value: vi.fn() },
      load: { value: vi.fn(() => video.hasAttribute("src") && say(decoder.opens === "error" ? "error" : "loadeddata")) },
    });
    return video;
  }) as typeof document.createElement);
});

afterEach(() => vi.restoreAllMocks());

const letGo = () => {
  expect(video.hasAttribute("src")).toBe(false);
  expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:video");
};

it("reads frames from the file on this device, then lets go of it", async () => {
  const progress: number[] = [];
  const frames = await readFrames(file, new AbortController().signal, (done) => progress.push(done));
  expect(frames.map((f) => f.time)).toEqual([0.5, 1.5, 2.5, 3.5]);
  expect(progress).toEqual([1, 2, 3, 4]);
  expect(video.muted).toBe(true);
  expect(video.isConnected).toBe(false);
  letGo();
});

it("explains a video the browser can't decode, such as HEVC", async () => {
  decoder.opens = "error";
  await expect(readFrames(file, new AbortController().signal)).rejects.toThrow(UNSUPPORTED_VIDEO);
  letGo();
});

it("doesn't mistake a video that only opens its sound for a readable one", async () => {
  decoder.opens = "sound only";
  await expect(readFrames(file, new AbortController().signal)).rejects.toThrow(UNSUPPORTED_VIDEO);
  letGo();
});

it("lets go of the video in the same tick when it is stopped", async () => {
  decoder.stuck = true;
  const abort = new AbortController();
  const result = readFrames(file, abort.signal);
  const failed = expect(result).rejects.toMatchObject({ name: "AbortError" });
  await new Promise((r) => setTimeout(r, 5));
  abort.abort();
  letGo();
  await failed;
});
