/**
 * Browser side of video frames: open the picked file in a <video> that is never put on the
 * page, jump to a few moments, and draw each on a canvas. The video is read from this device
 * through a blob: address. Nothing here uses the network.
 */
import { sampleTimes, UNSUPPORTED_VIDEO } from "./frames";
import { drawScaled, hashCanvas, type HashedImage } from "./hashImage";

export interface VideoFrame extends HashedImage {
  /** Seconds from the start. */
  time: number;
  /** A small JPEG, so the person can see what they are adding. */
  preview: Blob;
}

const OPEN_MS = 20_000;
const SEEK_MS = 8_000;
/** How long to wait for a frame after a jump, in browsers that say when it is ready. */
const FRAME_MS = 250;

/**
 * Frames spread over the video, with their fingerprints. Aborting `signal` lets go of the
 * video and blanks the frame being read at once, in the same tick.
 */
export async function readFrames(
  file: File,
  signal: AbortSignal,
  onProgress: (done: number, total: number) => void = () => {},
): Promise<VideoFrame[]> {
  signal.throwIfAborted();
  const video = document.createElement("video");
  const url = URL.createObjectURL(file);
  const frames: VideoFrame[] = [];
  let canvas: HTMLCanvasElement | null = null;
  const release = () => {
    video.pause();
    video.removeAttribute("src");
    video.load(); // without a source, this frees the decoder and what it had read
    URL.revokeObjectURL(url);
    // Free the pixels now, rather than whenever the browser gets round to it.
    if (canvas) canvas.width = canvas.height = 0;
  };
  signal.addEventListener("abort", release, { once: true });

  try {
    video.muted = true;
    video.playsInline = true;
    video.preload = "auto";
    const opened = happens(video, "loadeddata", OPEN_MS, signal);
    video.src = url;
    video.load();
    await opened;
    // With a picture format it doesn't know, a browser may still open the sound alone.
    if (video.videoWidth === 0 || video.videoHeight === 0) throw new Error(UNSUPPORTED_VIDEO);

    const times = sampleTimes(await findDuration(video, signal));
    for (const [i, time] of times.entries()) {
      try {
        await jump(video, time, signal);
      } catch {
        signal.throwIfAborted();
        if (video.error) break; // broken from here on. Keep what was read.
        continue; // only this moment couldn't be read
      }
      canvas = drawScaled(video, video.videoWidth, video.videoHeight);
      const hashed = hashCanvas(canvas);
      const preview = await toJpeg(canvas);
      signal.throwIfAborted();
      canvas.width = canvas.height = 0;
      // Without a preview nobody can check it, so it can't be part of a case.
      if (preview) frames.push({ ...hashed, time, preview });
      onProgress(i + 1, times.length);
    }
    if (frames.length === 0) throw new Error(UNSUPPORTED_VIDEO);
    return frames;
  } finally {
    signal.removeEventListener("abort", release);
    if (!signal.aborted) release();
  }
}

function toJpeg(canvas: HTMLCanvasElement): Promise<Blob | null> {
  return new Promise((resolve) => canvas.toBlob(resolve, "image/jpeg", 0.8));
}

/** Recordings made in a browser don't say how long they are until you jump past the end. */
async function findDuration(video: HTMLVideoElement, signal: AbortSignal): Promise<number> {
  if (video.duration === Infinity) {
    const known = happens(video, "durationchange", SEEK_MS, signal);
    video.currentTime = Number.MAX_SAFE_INTEGER;
    await known;
  }
  return video.duration;
}

async function jump(video: HTMLVideoElement, time: number, signal: AbortSignal): Promise<void> {
  // Safari can say "seeked" before the new frame can be drawn. Asked before the jump, so it isn't missed.
  const ready = "requestVideoFrameCallback" in video ? new Promise<void>((r) => video.requestVideoFrameCallback(() => r())) : null;
  const seeked = happens(video, "seeked", SEEK_MS, signal);
  video.currentTime = time;
  await seeked;
  // Not for ever: there is no new frame in a hidden tab, or when both moments show the same one.
  if (ready) await Promise.race([ready, new Promise((r) => setTimeout(r, FRAME_MS))]);
  signal.throwIfAborted();
}

/** Waits for an event. Fails when the video can't be read, takes too long, or is no longer wanted. */
function happens(video: HTMLVideoElement, event: string, ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    const settle = (finish: () => void) => () => {
      clearTimeout(timer);
      video.removeEventListener(event, onEvent);
      video.removeEventListener("error", onFail);
      signal.removeEventListener("abort", onAbort);
      finish();
    };
    const onEvent = settle(resolve);
    const onFail = settle(() => reject(new Error(UNSUPPORTED_VIDEO)));
    const onAbort = settle(() => reject(signal.reason));
    const timer = setTimeout(onFail, ms);
    video.addEventListener(event, onEvent);
    video.addEventListener("error", onFail);
    signal.addEventListener("abort", onAbort);
  });
}
