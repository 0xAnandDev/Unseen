/**
 * Browser side of hashing: read the picked file, draw it on an invisible
 * canvas, and read back its pixels. All of this happens in memory on this
 * device. Nothing here uses the network.
 */
import { pdqFromLuma, rgbaToLuma, type PdqResult } from "./pdq";

/** Big photos are shrunk to at most this many pixels per side first. It makes hashing fast and barely changes the hash. */
const MAX_SIDE = 512;

export interface HashedImage extends PdqResult {
  /** Time spent hashing, in milliseconds. */
  ms: number;
  width: number;
  height: number;
}

export async function hashImageFile(file: File): Promise<HashedImage> {
  if (!file.type.startsWith("image/")) {
    throw new Error("That file is not an image.");
  }
  const started = performance.now();
  const canvas = await fileToCanvas(file);
  return { ...hashCanvas(canvas), ms: performance.now() - started };
}

/** Decode an image file into a canvas, at most MAX_SIDE pixels per side, on white. */
export async function fileToCanvas(file: File): Promise<HTMLCanvasElement> {
  // Decode the image (JPEG, PNG, WebP...). Phone photos are turned the right way up.
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file, { imageOrientation: "from-image" });
  } catch {
    throw new Error("This browser could not open that image. Try a JPEG or PNG.");
  }
  const canvas = drawScaled(bitmap, bitmap.width, bitmap.height);
  bitmap.close();
  return canvas;
}

/** Hash whatever is on a canvas (shrunk to MAX_SIDE first if bigger). */
export function hashCanvas(source: HTMLCanvasElement): HashedImage {
  const started = performance.now();
  const canvas =
    Math.max(source.width, source.height) > MAX_SIDE ? drawScaled(source, source.width, source.height) : source;
  const ctx = context(canvas);
  const { width, height } = canvas;
  const { data } = ctx.getImageData(0, 0, width, height);
  const result = pdqFromLuma(rgbaToLuma(data, width, height), width, height);
  return { ...result, ms: performance.now() - started, width, height };
}

/** A copy at most MAX_SIDE pixels per side, on white. */
export function drawScaled(source: CanvasImageSource, srcWidth: number, srcHeight: number): HTMLCanvasElement {
  const scale = Math.min(1, MAX_SIDE / Math.max(srcWidth, srcHeight));
  const width = Math.max(1, Math.round(srcWidth * scale));
  const height = Math.max(1, Math.round(srcHeight * scale));

  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = context(canvas);
  // Transparent areas count as white, so a PNG with a see-through
  // background hashes the same as the same picture on white.
  ctx.fillStyle = "#fff";
  ctx.fillRect(0, 0, width, height);
  ctx.imageSmoothingQuality = "high";
  ctx.drawImage(source, 0, 0, width, height);
  return canvas;
}

function context(canvas: HTMLCanvasElement): CanvasRenderingContext2D {
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) throw new Error("Canvas is not available in this browser.");
  return ctx;
}
