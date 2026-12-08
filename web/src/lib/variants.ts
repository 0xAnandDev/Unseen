/**
 * Edited copies of a picture, made in the browser, to show honestly what the
 * fingerprint survives and what it doesn't. On test photos, resizing, JPEG
 * re-saving, brightness, black and white and light blur change 0 to 4 of the
 * 256 bits (up to 16 on the drawn sample photo); a 2% crop changes about 44,
 * over the 31-bit threshold; mirroring or rotating changes about half the bits.
 */
import { hashCanvas, type HashedImage } from "./hashImage";

export interface Variant {
  id: string;
  label: string;
  /** What PDQ is expected to do with this edit, stated before testing it. */
  expect: "match" | "no match";
  canvas: HTMLCanvasElement;
  hash: HashedImage;
}

type Edit = (src: HTMLCanvasElement) => HTMLCanvasElement | Promise<HTMLCanvasElement>;

const EDITS: { id: string; label: string; expect: Variant["expect"]; edit: Edit }[] = [
  { id: "original", label: "Original", expect: "match", edit: (s) => s },
  { id: "smaller", label: "Resized to 50%", expect: "match", edit: (s) => draw(s, s.width / 2, s.height / 2) },
  { id: "jpeg", label: "Re-saved as low-quality JPEG", expect: "match", edit: (s) => jpeg(s, 0.4) },
  {
    id: "bw",
    label: "Black and white, brighter",
    expect: "match",
    edit: (s) => draw(s, s.width, s.height, { filter: "grayscale(1) brightness(1.2)" }),
  },
  { id: "crop", label: "Cropped 2% on each side", expect: "no match", edit: (s) => crop(s, 0.02) },
  { id: "mirror", label: "Mirrored", expect: "no match", edit: (s) => draw(s, s.width, s.height, { mirror: true }) },
];

export async function makeVariants(source: HTMLCanvasElement): Promise<Variant[]> {
  const out: Variant[] = [];
  for (const e of EDITS) {
    const canvas = await e.edit(source);
    out.push({ id: e.id, label: e.label, expect: e.expect, canvas, hash: hashCanvas(canvas) });
  }
  return out;
}

function blank(width: number, height: number) {
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(width));
  canvas.height = Math.max(1, Math.round(height));
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) throw new Error("Canvas is not available in this browser.");
  return { canvas, ctx };
}

function draw(
  src: HTMLCanvasElement,
  width: number,
  height: number,
  opts: { filter?: string; mirror?: boolean } = {},
): HTMLCanvasElement {
  const { canvas, ctx } = blank(width, height);
  ctx.imageSmoothingQuality = "high";
  if (opts.filter) ctx.filter = opts.filter;
  if (opts.mirror) {
    ctx.translate(canvas.width, 0);
    ctx.scale(-1, 1);
  }
  ctx.drawImage(src, 0, 0, canvas.width, canvas.height);
  return canvas;
}

function crop(src: HTMLCanvasElement, fraction: number): HTMLCanvasElement {
  const dx = Math.round(src.width * fraction);
  const dy = Math.round(src.height * fraction);
  const { canvas, ctx } = blank(src.width - 2 * dx, src.height - 2 * dy);
  ctx.drawImage(src, dx, dy, canvas.width, canvas.height, 0, 0, canvas.width, canvas.height);
  return canvas;
}

async function jpeg(src: HTMLCanvasElement, quality: number): Promise<HTMLCanvasElement> {
  const blob = await new Promise<Blob | null>((resolve) => src.toBlob(resolve, "image/jpeg", quality));
  if (!blob) return src;
  const bitmap = await createImageBitmap(blob);
  const { canvas, ctx } = blank(bitmap.width, bitmap.height);
  ctx.drawImage(bitmap, 0, 0);
  bitmap.close();
  return canvas;
}
