/**
 * Which moments of a video to look at, which of those frames to keep, and what to say
 * about it. Experimental. No video and no DOM in here: `video.ts` does the decoding.
 */
import { MAX_HASHES_PER_CASE } from "./api";
import { DEFAULT_MAX_DISTANCE, hammingDistance, type PdqResult } from "./pdq";

/**
 * Frames below this are dropped, as Meta's PDQ guide advises. One matching frame is enough
 * to block an upload, so a black screen or a title card could block an unrelated video.
 */
export const MIN_FRAME_QUALITY = 50;

/** Frames looked at per video: about one a second for a short clip, spread out in a longer one. */
const MIN_SAMPLES = 3;
const MAX_SAMPLES = 30;

/** Evenly spread, in seconds. Never the very first or last moment, which are often black. */
export function sampleTimes(duration: number): number[] {
  if (!(duration > 0) || !Number.isFinite(duration)) return [];
  const count = Math.min(MAX_SAMPLES, Math.max(MIN_SAMPLES, Math.ceil(duration)));
  return Array.from({ length: count }, (_, i) => ((i + 0.5) * duration) / count);
}

export interface ChosenFrames<T> {
  kept: T[];
  /** Dropped for having too little detail. */
  plain: number;
  /** Dropped because an earlier frame already matches the same picture. */
  similar: number;
  /** Good frames that didn't fit in the case. */
  noRoom: number;
}

/** Drops plain frames and near-repeats, then spreads what is left over the places in the case. */
export function chooseFrames<T extends PdqResult>(frames: T[], room: number): ChosenFrames<T> {
  const detailed = frames.filter((f) => f.quality >= MIN_FRAME_QUALITY);
  const distinct: T[] = [];
  for (const f of detailed) {
    if (distinct.every((d) => hammingDistance(d.hex, f.hex) > DEFAULT_MAX_DISTANCE)) distinct.push(f);
  }
  const places = Math.min(Math.max(0, room), distinct.length);
  const kept = Array.from({ length: places }, (_, i) => distinct[Math.floor(((i + 0.5) * distinct.length) / places)]);
  return {
    kept,
    plain: frames.length - detailed.length,
    similar: detailed.length - distinct.length,
    noRoom: distinct.length - places,
  };
}

/** What became of the frames that aren't in the case, or null when there is nothing to say. */
export function skippedText({ plain, similar, noRoom }: Omit<ChosenFrames<unknown>, "kept">): string | null {
  const parts = [
    plain > 0 && `${plain} with too little detail`,
    similar > 0 && `${similar} nearly the same as another`,
    noRoom > 0 && `${noRoom} over the limit of ${MAX_HASHES_PER_CASE}`,
  ].filter(Boolean);
  return parts.length > 0 ? `Frames left out: ${parts.join(", ")}.` : null;
}

export const UNSUPPORTED_VIDEO =
  "This browser can't open this video. That is common with iPhone .mov files, which often use a format called HEVC.";
export const ONLY_PLAIN_FRAMES =
  "Every frame we looked at was blank or had too little detail to fingerprint safely, so none were added.";
export const NO_ROOM_FOR_VIDEO = `This case already has ${MAX_HASHES_PER_CASE} images and video frames. Remove one to make room for frames from this video.`;

const VIDEO_NAME = /\.(mp4|m4v|mov|webm|mkv|avi|3gp|ogv)$/i;

/** By type, or by name when the system doesn't know the type (then it is empty). */
export function isVideo(file: Pick<File, "name" | "type">): boolean {
  return file.type ? file.type.startsWith("video/") : VIDEO_NAME.test(file.name);
}

/** 75.4 -> "1:15" */
export function clockTime(seconds: number): string {
  const s = Math.floor(seconds);
  const pad = (n: number) => String(n).padStart(2, "0");
  const h = Math.floor(s / 3600);
  const m = Math.floor(s / 60) % 60;
  return h > 0 ? `${h}:${pad(m)}:${pad(s % 60)}` : `${m}:${pad(s % 60)}`;
}
